//! The scene pack (implementation plan §6.7, ADR 0029): the vision worker
//! supervisor and the `vision_embedding` job handler.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mochi_cache::PreviewCache;
use mochi_core::vision::{
    EmbedRequest, EmbedResponse, EmbedResult, SCENE_MODEL_IDENTITY, VISION_PREPROCESS_VERSION,
    VisionEmbedder, VisionErrorKind, VisionWorkerFailure,
};
use mochi_db::{
    DatabaseWriter, DbError, EmbeddingModel, NewEmbedding, PreviewRecord, vision_job_from_payload,
};
use mochi_jobs::{JobContext, JobHandler, JobOutcome};
use mochi_platform::path_key;

use crate::analysis::retry_or_fail;
use crate::worker_process::{Message, ProcessFailure, WorkerCommand, WorkerPool};

/// The embeddings this build computes and reads.
pub const SCENE_MODEL: EmbeddingModel<'static> = EmbeddingModel {
    identity: SCENE_MODEL_IDENTITY,
    preprocess_version: VISION_PREPROCESS_VERSION,
};

/// Runs the SigLIP 2 image encoder in one `mochi-vision-worker` process.
/// ONNX Runtime parallelizes inside that process, so one worker is enough;
/// its thread count is fixed when it starts.
pub struct ProcessVisionEmbedder {
    pool: WorkerPool,
}

impl ProcessVisionEmbedder {
    /// `worker` is the `mochi-vision-worker` executable; `runtime` is the
    /// ONNX Runtime shared library and `model` the image encoder, both
    /// verified artifacts.
    #[must_use]
    pub fn new(
        worker: &Path,
        runtime: &Path,
        model: &Path,
        threads: usize,
        timeout: Duration,
    ) -> Self {
        let mut command = WorkerCommand::new(worker);
        command.args = vec![
            OsString::from("--runtime"),
            runtime.as_os_str().to_owned(),
            OsString::from("--model"),
            model.as_os_str().to_owned(),
            OsString::from("--threads"),
            OsString::from(threads.max(1).to_string()),
        ];
        Self::with_command(command, timeout)
    }

    /// Supervise an arbitrary command speaking the vision protocol.
    #[must_use]
    pub fn with_command(command: WorkerCommand, timeout: Duration) -> Self {
        Self {
            pool: WorkerPool::new(command, timeout, 1, "mochi-vision-reader"),
        }
    }
}

impl VisionEmbedder for ProcessVisionEmbedder {
    fn embed(&self, request: &EmbedRequest) -> Result<EmbedResult, VisionWorkerFailure> {
        self.pool
            .run::<_, EmbedResponse>(request)
            .map(|response| response.result)
            .map_err(worker_failure)
    }
}

impl Message for EmbedRequest {
    fn id(&self) -> u64 {
        self.id
    }
}

impl Message for EmbedResponse {
    fn id(&self) -> u64 {
        self.id
    }
}

const fn worker_failure(failure: ProcessFailure) -> VisionWorkerFailure {
    match failure {
        ProcessFailure::TimedOut => VisionWorkerFailure::TimedOut,
        ProcessFailure::Crashed => VisionWorkerFailure::Crashed,
        ProcessFailure::Unavailable => VisionWorkerFailure::Unavailable,
        ProcessFailure::Protocol => VisionWorkerFailure::Protocol,
    }
}

/// The vision worker ships beside the application executable, like the
/// preview worker.
#[must_use]
pub fn vision_worker_path() -> PathBuf {
    let name = format!("mochi-vision-worker{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|directory| directory.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Embeds one asset's cached preview and stores the vector. Idempotent: an
/// asset that already has an embedding for [`SCENE_MODEL`] completes at once.
pub struct VisionEmbeddingJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    embedder: Arc<dyn VisionEmbedder>,
    next_request: AtomicU64,
}

impl VisionEmbeddingJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        embedder: Arc<dyn VisionEmbedder>,
    ) -> Self {
        Self {
            writer,
            cache,
            embedder,
            next_request: AtomicU64::new(1),
        }
    }
}

impl JobHandler for VisionEmbeddingJobHandler {
    fn run(&self, context: &JobContext) -> JobOutcome {
        let Ok(asset_id) = vision_job_from_payload(&context.claim().payload_json) else {
            return JobOutcome::Failed("invalid embedding job".to_owned());
        };
        let prepared = self.writer.call_blocking(move |db| {
            Ok::<_, DbError>((
                db.has_embedding(asset_id, SCENE_MODEL)?,
                db.preview(asset_id)?,
            ))
        });
        let (done, preview) = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(DbError::UnknownAsset)) => return JobOutcome::Completed,
            _ => return JobOutcome::Retry("could not read the asset".to_owned()),
        };
        if done {
            return JobOutcome::Completed;
        }
        let Some(PreviewRecord::Ready { preview, .. }) = preview else {
            return retry_or_fail(context, "the image has no preview yet");
        };
        if !self.cache.verify(&preview.path, &preview.image) {
            return retry_or_fail(context, "the cached preview is missing or changed");
        }
        let request = EmbedRequest {
            id: self.next_request.fetch_add(1, Ordering::Relaxed),
            preview: path_key(&self.cache.resolve(&preview.path)),
        };
        if context.is_cancelled() {
            return JobOutcome::Interrupted;
        }
        let started = Instant::now();
        let vector = match self.embedder.embed(&request) {
            Ok(EmbedResult::Embedded(vector)) => vector,
            Ok(EmbedResult::Failed(failure)) => {
                return match failure.kind {
                    // Retrying cannot help until the setup or request changes.
                    VisionErrorKind::RuntimeUnavailable | VisionErrorKind::InvalidRequest => {
                        JobOutcome::Failed(failure.message)
                    }
                    VisionErrorKind::Io
                    | VisionErrorKind::UnreadableImage
                    | VisionErrorKind::Inference => retry_or_fail(context, &failure.message),
                };
            }
            Err(failure) => {
                tracing::warn!(%failure, "scene embedding failed");
                return retry_or_fail(context, &failure.to_string());
            }
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let sha256 = preview.image.sha256;
        let stored = self.writer.call_blocking(move |db| {
            db.record_embedding(
                asset_id,
                &NewEmbedding {
                    model: SCENE_MODEL,
                    vector: &vector,
                    preview_sha256: Some(&sha256),
                    duration_ms,
                },
            )
        });
        match stored {
            Ok(Ok(())) | Ok(Err(DbError::UnknownAsset)) => JobOutcome::Completed,
            Ok(Err(DbError::InvalidStoredValue(_))) => {
                JobOutcome::Failed("the scene model returned an unusable embedding".to_owned())
            }
            _ => JobOutcome::Retry("could not store the embedding".to_owned()),
        }
    }
}

/// ONNX Runtime threads for the vision worker: a quarter of the logical
/// CPUs, at least one and at most four, so hashing and previews keep most
/// of the machine.
#[must_use]
pub fn vision_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).clamp(1, 4))
}

/// Debug builds only: `MOCHI_DEV_VISION_RUNTIME` (the ONNX Runtime library)
/// and `MOCHI_DEV_VISION_MODEL` (the image encoder) stand in for the scene
/// pack's verified download until it exists. Release builds ignore them.
#[cfg(debug_assertions)]
#[must_use]
pub fn dev_scene_pack() -> Option<(PathBuf, PathBuf)> {
    let runtime = std::env::var_os("MOCHI_DEV_VISION_RUNTIME")?;
    let model = std::env::var_os("MOCHI_DEV_VISION_MODEL")?;
    Some((PathBuf::from(runtime), PathBuf::from(model)))
}
