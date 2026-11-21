//! Preview generation: the worker-process supervisor, the
//! `preview_generation` job handler (implementation plan §5.1), and the
//! `preview_conversion` handler that re-encodes older JPEG previews as WebP
//! (ADR 0011).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use mochi_cache::{CacheError, PreviewCache, TemporaryOutputs};
use mochi_core::PathCodec;
use mochi_core::preview::{
    GeneratorFailure, PREVIEW_GENERATOR_VERSION, PreviewErrorKind, PreviewFailure,
    PreviewGenerator, PreviewRequest, PreviewResponse, PreviewResult, TranscodeRequest,
    WorkerRequest,
};
use mochi_db::{
    DatabaseWriter, DbError, MAX_JOB_ATTEMPTS, PreviewRecord, StoredPreviewImage,
    preview_asset_from_payload,
};
use mochi_indexer::{Work, WorkLimiter};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::{NativePathCodec, path_from_key, path_key};

use crate::volumes::VolumeMedia;
pub use crate::worker_process::WorkerCommand;
use crate::worker_process::{Message, ProcessFailure, WorkerPool};

/// Supervises up to `max_workers` preview worker processes. A worker that
/// times out, crashes, or breaks the protocol is killed and replaced on the
/// next request, so one bad file cannot stall or crash the application.
pub struct ProcessPreviewGenerator {
    pool: WorkerPool,
}

impl ProcessPreviewGenerator {
    #[must_use]
    pub fn new(command: WorkerCommand, timeout: Duration, max_workers: usize) -> Self {
        Self {
            pool: WorkerPool::new(command, timeout, max_workers, "mochi-preview-reader"),
        }
    }

    fn run(&self, request: &WorkerRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.pool
            .run::<_, PreviewResponse>(request)
            .map(|response| response.result)
            .map_err(generator_failure)
    }
}

impl PreviewGenerator for ProcessPreviewGenerator {
    fn generate(&self, request: &PreviewRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.run(&WorkerRequest::Generate(request.clone()))
    }

    fn transcode(&self, request: &TranscodeRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.run(&WorkerRequest::Transcode(request.clone()))
    }
}

impl Message for WorkerRequest {
    fn id(&self) -> u64 {
        WorkerRequest::id(self)
    }
}

impl Message for PreviewResponse {
    fn id(&self) -> u64 {
        self.id
    }
}

const fn generator_failure(failure: ProcessFailure) -> GeneratorFailure {
    match failure {
        ProcessFailure::TimedOut => GeneratorFailure::TimedOut,
        ProcessFailure::Crashed => GeneratorFailure::Crashed,
        ProcessFailure::Unavailable => GeneratorFailure::Unavailable,
        ProcessFailure::Protocol => GeneratorFailure::Protocol,
    }
}

/// Generates the preview and thumbnail for one logical asset, trying each
/// online copy until one succeeds.
pub struct PreviewJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    generator: Arc<dyn PreviewGenerator>,
    /// Shared with hashing: one budget, and per-volume limits on reads.
    limiter: Arc<WorkLimiter>,
    media: VolumeMedia,
    next_request: AtomicU64,
}

impl PreviewJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        generator: Arc<dyn PreviewGenerator>,
        limiter: Arc<WorkLimiter>,
    ) -> Self {
        Self {
            writer,
            cache,
            generator,
            limiter,
            media: VolumeMedia::default(),
            next_request: AtomicU64::new(1),
        }
    }

    fn record_failure(&self, asset_id: uuid::Uuid, failure: PreviewFailure) -> JobOutcome {
        match self
            .writer
            .call_blocking(move |db| db.record_preview_failure(asset_id, &failure))
        {
            Ok(Ok(())) => JobOutcome::Completed,
            Ok(Err(DbError::UnknownAsset)) => JobOutcome::Completed,
            _ => JobOutcome::Retry("could not record the preview failure".to_owned()),
        }
    }
}

/// What trying one copy produced.
enum Attempt {
    Done(JobOutcome),
    /// Try the next copy; remember why this one failed.
    Next(PreviewFailure, bool),
}

impl JobHandler for PreviewJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(asset_id) = preview_asset_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid preview job".to_owned());
        };
        let lookup = self.writer.call_blocking(move |db| {
            Ok::<_, mochi_db::DbError>((db.preview(asset_id)?, db.preview_candidates(asset_id)?))
        });
        let (existing, candidates) = match lookup {
            Ok(Ok(found)) => found,
            _ => return JobOutcome::Retry("could not read the asset".to_owned()),
        };
        // Idempotent: a verified preview from an earlier run is kept.
        let cached = matches!(&existing, Some(PreviewRecord::Ready { preview, thumbnail, .. })
            if self.cache.verify(&preview.path, &preview.image)
                && self.cache.verify(&thumbnail.path, &thumbnail.image));
        if cached {
            return JobOutcome::Completed;
        }
        // The asset is gone, or every copy is offline; registering a copy
        // again requeues the job.
        let Some((hash, candidates)) = candidates else {
            return JobOutcome::Completed;
        };
        let Ok(paths) = self.cache.paths(&hash, PREVIEW_GENERATOR_VERSION) else {
            return JobOutcome::Failed("invalid preview cache path".to_owned());
        };

        let mut last_failure = None;
        let mut worker_trouble = false;
        for candidate in candidates {
            if context.is_cancelled() {
                return JobOutcome::Interrupted;
            }
            let (Ok(root), Ok(relative)) = (
                path_from_key(&candidate.source_root),
                NativePathCodec.decode(&candidate.relative_path),
            ) else {
                continue;
            };
            match self.attempt(context, asset_id, &root.join(relative), &paths) {
                Attempt::Done(outcome) => return outcome,
                Attempt::Next(failure, trouble) => {
                    worker_trouble |= trouble;
                    last_failure = Some(failure);
                }
            }
        }
        let Some(failure) = last_failure else {
            return JobOutcome::Completed;
        };
        // I/O and worker failures may be transient; record them only when
        // the job is out of retries, so the asset is not retried every scan.
        let transient = worker_trouble || failure.kind == PreviewErrorKind::Io;
        if transient && context.claim().attempt < MAX_JOB_ATTEMPTS {
            return JobOutcome::Retry(failure.message);
        }
        self.record_failure(asset_id, failure)
    }
}

impl PreviewJobHandler {
    fn attempt(
        &self,
        context: &JobContext,
        asset_id: uuid::Uuid,
        source: &Path,
        paths: &mochi_cache::PreviewPaths,
    ) -> Attempt {
        let Ok((volume, medium)) = self.media.locate(source) else {
            // This copy is unreachable; try another.
            return Attempt::Next(
                PreviewFailure {
                    kind: PreviewErrorKind::Io,
                    message: "the original could not be read".to_owned(),
                },
                false,
            );
        };
        let Some(_permit) =
            self.limiter
                .acquire(Work::Preview, volume, medium, context.cancel_flag())
        else {
            return Attempt::Done(JobOutcome::Interrupted);
        };
        let Ok(outputs) = self.cache.temporary_outputs() else {
            return Attempt::Done(JobOutcome::Retry(
                "the preview cache is unavailable".to_owned(),
            ));
        };
        let request = PreviewRequest {
            id: self.next_request.fetch_add(1, Ordering::Relaxed),
            source: path_key(source),
            // Each copy is decoded as its own extension says (ADR 0034).
            kind: source
                .file_name()
                .and_then(mochi_core::MediaKind::of_file_name)
                .unwrap_or_default(),
            preview_output: path_key(&outputs.preview),
            thumbnail_output: path_key(&outputs.thumbnail),
        };
        let result = self.generator.generate(&request);
        let generated = match result {
            Ok(PreviewResult::Generated(generated)) => generated,
            Ok(PreviewResult::Transcoded(_)) => {
                discard(&outputs);
                return Attempt::Next(
                    PreviewFailure {
                        kind: PreviewErrorKind::Internal,
                        message: "the worker answered with the wrong result".to_owned(),
                    },
                    true,
                );
            }
            Ok(PreviewResult::Failed(failure)) => {
                discard(&outputs);
                if failure.kind.try_other_location() {
                    return Attempt::Next(failure, false);
                }
                return Attempt::Done(self.record_failure(asset_id, failure));
            }
            Err(GeneratorFailure::Unavailable) => {
                discard(&outputs);
                return Attempt::Done(JobOutcome::Retry(
                    "the preview worker could not be started".to_owned(),
                ));
            }
            Err(failure) => {
                discard(&outputs);
                return Attempt::Next(
                    PreviewFailure {
                        kind: PreviewErrorKind::Internal,
                        message: failure.to_string(),
                    },
                    true,
                );
            }
        };
        let installed = self
            .cache
            .install(&outputs.preview, &generated.preview, &paths.preview)
            .and_then(|()| {
                self.cache
                    .install(&outputs.thumbnail, &generated.thumbnail, &paths.thumbnail)
            });
        match installed {
            Ok(()) => {}
            Err(CacheError::Mismatch) => {
                discard(&outputs);
                return Attempt::Next(
                    PreviewFailure {
                        kind: PreviewErrorKind::Internal,
                        message: "the worker's output did not match its report".to_owned(),
                    },
                    true,
                );
            }
            Err(_) => {
                discard(&outputs);
                return Attempt::Done(JobOutcome::Retry(
                    "could not write to the preview cache".to_owned(),
                ));
            }
        }
        let preview = StoredPreviewImage {
            path: paths.preview.clone(),
            image: generated.preview.clone(),
        };
        let thumbnail = StoredPreviewImage {
            path: paths.thumbnail.clone(),
            image: generated.thumbnail.clone(),
        };
        let origin = generated.origin;
        let metadata = generated.metadata.clone();
        let recorded = self.writer.call_blocking(move |db| {
            db.record_preview(asset_id, origin, &preview, &thumbnail, &metadata)
        });
        Attempt::Done(match recorded {
            Ok(Ok(())) => JobOutcome::Completed,
            Ok(Err(DbError::UnknownAsset)) => {
                let _ = std::fs::remove_file(self.cache.resolve(&paths.preview));
                let _ = std::fs::remove_file(self.cache.resolve(&paths.thumbnail));
                JobOutcome::Completed
            }
            _ => JobOutcome::Retry("could not record the preview".to_owned()),
        })
    }
}

fn discard(outputs: &TemporaryOutputs) {
    let _ = std::fs::remove_file(&outputs.preview);
    let _ = std::fs::remove_file(&outputs.thumbnail);
}

/// Re-encodes one asset's cached JPEG preview and thumbnail as WebP. The
/// JPEG stays in use until the WebP files are verified, installed, and
/// recorded; only then is it deleted. Works for offline images, since it
/// reads only the cache.
pub struct ConversionJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    generator: Arc<dyn PreviewGenerator>,
    limiter: Arc<WorkLimiter>,
    media: VolumeMedia,
    next_request: AtomicU64,
}

impl ConversionJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        generator: Arc<dyn PreviewGenerator>,
        limiter: Arc<WorkLimiter>,
    ) -> Self {
        Self {
            writer,
            cache,
            generator,
            limiter,
            media: VolumeMedia::default(),
            // Apart from generation requests, for readable worker logs.
            next_request: AtomicU64::new(1 << 32),
        }
    }
}

impl JobHandler for ConversionJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(asset_id) = preview_asset_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid preview conversion job".to_owned());
        };
        let Ok(Ok(existing)) = self.writer.call_blocking(move |db| db.preview(asset_id)) else {
            return JobOutcome::Retry("could not read the asset".to_owned());
        };
        // Gone, failed, regenerated, or already converted: nothing to do.
        let Some(PreviewRecord::Ready {
            preview, thumbnail, ..
        }) = existing
        else {
            return JobOutcome::Completed;
        };
        let (Some(preview_target), Some(thumbnail_target)) = (
            PreviewCache::converted_path(&preview.path),
            PreviewCache::converted_path(&thumbnail.path),
        ) else {
            return JobOutcome::Completed;
        };
        // A missing or changed JPEG is left for preview regeneration.
        if !self.cache.verify(&preview.path, &preview.image)
            || !self.cache.verify(&thumbnail.path, &thumbnail.image)
        {
            return JobOutcome::Completed;
        }
        if context.is_cancelled() {
            return JobOutcome::Interrupted;
        }
        let input = self.cache.resolve(&preview.path);
        let Ok((volume, medium)) = self.media.locate(&input) else {
            return JobOutcome::Retry("the preview cache is unavailable".to_owned());
        };
        let Some(_permit) =
            self.limiter
                .acquire(Work::Preview, volume, medium, context.cancel_flag())
        else {
            return JobOutcome::Interrupted;
        };
        let Ok(outputs) = self.cache.temporary_outputs() else {
            return JobOutcome::Retry("the preview cache is unavailable".to_owned());
        };
        let request = TranscodeRequest {
            id: self.next_request.fetch_add(1, Ordering::Relaxed),
            preview_input: path_key(&self.cache.resolve(&preview.path)),
            thumbnail_input: path_key(&self.cache.resolve(&thumbnail.path)),
            preview_output: path_key(&outputs.preview),
            thumbnail_output: path_key(&outputs.thumbnail),
        };
        let transcoded = match self.generator.transcode(&request) {
            Ok(PreviewResult::Transcoded(transcoded)) => transcoded,
            Ok(PreviewResult::Failed(failure)) => {
                discard(&outputs);
                // The JPEG keeps working; a damaged one is not retried.
                return if failure.kind == PreviewErrorKind::Io {
                    JobOutcome::Retry(failure.message)
                } else {
                    JobOutcome::Failed(failure.message)
                };
            }
            Ok(PreviewResult::Generated(_)) => {
                discard(&outputs);
                return JobOutcome::Retry("the worker answered with the wrong result".to_owned());
            }
            Err(failure) => {
                discard(&outputs);
                return JobOutcome::Retry(failure.to_string());
            }
        };
        let installed = self
            .cache
            .install(&outputs.preview, &transcoded.preview, &preview_target)
            .and_then(|()| {
                self.cache
                    .install(&outputs.thumbnail, &transcoded.thumbnail, &thumbnail_target)
            });
        if installed.is_err() {
            discard(&outputs);
            self.remove(&[&preview_target, &thumbnail_target]);
            return JobOutcome::Retry("could not write to the preview cache".to_owned());
        }
        let jpeg = preview.path.clone();
        let new_preview = StoredPreviewImage {
            path: preview_target.clone(),
            image: transcoded.preview,
        };
        let new_thumbnail = StoredPreviewImage {
            path: thumbnail_target.clone(),
            image: transcoded.thumbnail,
        };
        let replaced = self.writer.call_blocking(move |db| {
            db.replace_preview_images(asset_id, &jpeg, &new_preview, &new_thumbnail)
        });
        match replaced {
            Ok(Ok(true)) => {
                self.remove(&[&preview.path, &thumbnail.path]);
                JobOutcome::Completed
            }
            // The preview changed meanwhile; the converted files are unused.
            Ok(Ok(false)) => {
                self.remove(&[&preview_target, &thumbnail_target]);
                JobOutcome::Completed
            }
            _ => {
                self.remove(&[&preview_target, &thumbnail_target]);
                JobOutcome::Retry("could not record the converted preview".to_owned())
            }
        }
    }
}

impl ConversionJobHandler {
    fn remove(&self, paths: &[&mochi_core::CacheRelativePath]) {
        for path in paths {
            let _ = std::fs::remove_file(self.cache.resolve(path));
        }
    }
}
