//! The vision worker supervisor for the scene pack (implementation plan
//! §6.7, ADR 0029).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mochi_core::vision::{
    EmbedRequest, EmbedResponse, EmbedResult, VisionEmbedder, VisionWorkerFailure,
};

use crate::worker_process::{Message, ProcessFailure, WorkerCommand, WorkerPool};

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
