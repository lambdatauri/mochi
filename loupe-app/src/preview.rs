//! Preview generation: the worker-process supervisor and the
//! `preview_generation` job handler (implementation plan §5.1).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use loupe_cache::{CacheError, PreviewCache, TemporaryOutputs};
use loupe_core::PathCodec;
use loupe_core::preview::{
    GeneratorFailure, PREVIEW_GENERATOR_VERSION, PreviewErrorKind, PreviewFailure,
    PreviewGenerator, PreviewRequest, PreviewResponse, PreviewResult,
};
use loupe_db::{
    DatabaseWriter, DbError, MAX_JOB_ATTEMPTS, PreviewRecord, StoredPreviewImage,
    preview_asset_from_payload,
};
use loupe_jobs::{JobContext, JobHandler, JobOutcome};
use loupe_platform::{NativePathCodec, path_from_key, path_key};

/// Longest response line accepted from a worker.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// How to start a worker process.
#[derive(Clone, Debug)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl WorkerCommand {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }
}

/// Supervises up to `max_workers` preview worker processes. A worker that
/// times out, crashes, or breaks the protocol is killed and replaced on the
/// next request, so one bad file cannot stall or crash the application.
pub struct ProcessPreviewGenerator {
    command: WorkerCommand,
    timeout: Duration,
    max_workers: usize,
    idle: Mutex<Vec<WorkerProcess>>,
    busy: Mutex<usize>,
    released: Condvar,
}

impl ProcessPreviewGenerator {
    #[must_use]
    pub fn new(command: WorkerCommand, timeout: Duration, max_workers: usize) -> Self {
        Self {
            command,
            timeout,
            max_workers: max_workers.max(1),
            idle: Mutex::new(Vec::new()),
            busy: Mutex::new(0),
            released: Condvar::new(),
        }
    }

    fn acquire_slot(&self) {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= self.max_workers {
            busy = self
                .released
                .wait(busy)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *busy += 1;
    }

    fn release_slot(&self) {
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.released.notify_one();
    }

    fn checkout(&self) -> Result<WorkerProcess, GeneratorFailure> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        match idle {
            Some(worker) => Ok(worker),
            None => WorkerProcess::spawn(&self.command),
        }
    }
}

impl PreviewGenerator for ProcessPreviewGenerator {
    fn generate(&self, request: &PreviewRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.acquire_slot();
        let outcome = self.checkout().and_then(|mut worker| {
            let response = worker.exchange(request, self.timeout);
            match response {
                Ok(response) if response.id == request.id => {
                    self.idle
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(worker);
                    Ok(response.result)
                }
                // Dropping the worker kills it.
                Ok(_) => Err(GeneratorFailure::Protocol),
                Err(failure) => Err(failure),
            }
        });
        self.release_slot();
        outcome
    }
}

struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Option<String>>,
}

impl WorkerProcess {
    fn spawn(command: &WorkerCommand) -> Result<Self, GeneratorFailure> {
        let mut child = loupe_platform::background_command(&command.program)
            .args(&command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| GeneratorFailure::Unavailable)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GeneratorFailure::Unavailable);
        };
        let (sender, lines) = mpsc::channel();
        std::thread::Builder::new()
            .name("loupe-preview-reader".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = Vec::new();
                    let read = std::io::Read::take(&mut reader, MAX_RESPONSE_BYTES as u64 + 1)
                        .read_until(b'\n', &mut line);
                    let message = match read {
                        Ok(0) | Err(_) => None,
                        Ok(_) if line.len() > MAX_RESPONSE_BYTES => None,
                        Ok(_) => String::from_utf8(line).ok(),
                    };
                    let stop = message.is_none();
                    if sender.send(message).is_err() || stop {
                        return;
                    }
                }
            })
            .map_err(|_| GeneratorFailure::Unavailable)?;
        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    fn exchange(
        &mut self,
        request: &PreviewRequest,
        timeout: Duration,
    ) -> Result<PreviewResponse, GeneratorFailure> {
        let mut line = serde_json::to_vec(request).map_err(|_| GeneratorFailure::Protocol)?;
        line.push(b'\n');
        self.stdin
            .write_all(&line)
            .and_then(|()| self.stdin.flush())
            .map_err(|_| GeneratorFailure::Crashed)?;
        match self.lines.recv_timeout(timeout) {
            Ok(Some(line)) => serde_json::from_str(&line).map_err(|_| GeneratorFailure::Protocol),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Err(GeneratorFailure::Crashed),
            Err(RecvTimeoutError::Timeout) => Err(GeneratorFailure::TimedOut),
        }
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Generates the preview and thumbnail for one logical asset, trying each
/// online copy until one succeeds.
pub struct PreviewJobHandler {
    writer: DatabaseWriter,
    cache: PreviewCache,
    generator: Arc<dyn PreviewGenerator>,
    next_request: AtomicU64,
}

impl PreviewJobHandler {
    #[must_use]
    pub fn new(
        writer: DatabaseWriter,
        cache: PreviewCache,
        generator: Arc<dyn PreviewGenerator>,
    ) -> Self {
        Self {
            writer,
            cache,
            generator,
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
            Ok::<_, loupe_db::DbError>((db.preview(asset_id)?, db.preview_candidates(asset_id)?))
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
            match self.attempt(asset_id, &root.join(relative), &paths) {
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
        asset_id: uuid::Uuid,
        source: &Path,
        paths: &loupe_cache::PreviewPaths,
    ) -> Attempt {
        let Ok(outputs) = self.cache.temporary_outputs() else {
            return Attempt::Done(JobOutcome::Retry(
                "the preview cache is unavailable".to_owned(),
            ));
        };
        let request = PreviewRequest {
            id: self.next_request.fetch_add(1, Ordering::Relaxed),
            source: path_key(source),
            preview_output: path_key(&outputs.preview),
            thumbnail_output: path_key(&outputs.thumbnail),
        };
        let result = self.generator.generate(&request);
        let generated = match result {
            Ok(PreviewResult::Generated(generated)) => generated,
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
