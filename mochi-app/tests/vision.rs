//! The vision worker supervisor (plan §6.7) against the real worker and
//! against workers that hang, crash, or break the protocol.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mochi_app::ProcessVisionEmbedder;
use mochi_core::vision::{
    EmbedRequest, EmbedResult, VISION_EMBEDDING_DIMS, VisionEmbedder, VisionErrorKind,
};
use mochi_platform::path_key;

/// The worker built alongside these tests, when the workspace built it.
fn real_worker() -> Option<PathBuf> {
    let deps = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let name = format!("mochi-vision-worker{}", std::env::consts::EXE_SUFFIX);
    let worker = deps.parent()?.join(name);
    worker.is_file().then_some(worker)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../mochi-vision-worker/tests/fixtures")
        .join(name)
}

fn request(id: u64, preview: &Path) -> EmbedRequest {
    EmbedRequest {
        id,
        preview: path_key(preview),
    }
}

#[test]
fn the_real_worker_reports_a_missing_runtime_for_each_request() {
    let Some(worker) = real_worker() else {
        eprintln!("mochi-vision-worker is not built; run the workspace tests");
        return;
    };
    let missing = Path::new("/definitely/not/onnxruntime");
    let embedder = ProcessVisionEmbedder::new(
        &worker,
        missing,
        Path::new("/definitely/not/model.onnx"),
        2,
        Duration::from_secs(30),
    );
    // The same process answers both requests: it stays up and explains.
    for id in 1..=2 {
        match embedder.embed(&request(id, &fixture("coffee.webp"))) {
            Ok(EmbedResult::Failed(failure)) => {
                assert_eq!(failure.kind, VisionErrorKind::RuntimeUnavailable);
                assert!(
                    !failure.message.contains("definitely"),
                    "no paths in messages"
                );
            }
            other => panic!("expected runtime_unavailable, got {other:?}"),
        }
    }
}

/// Needs the real runtime and model, like the worker's parity test.
#[test]
#[ignore = "needs ORT_DYLIB_PATH and MOCHI_VISION_MODEL"]
fn the_real_worker_embeds_a_preview() {
    let worker = real_worker().expect("mochi-vision-worker must be built for this test");
    let variable =
        |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    let embedder = ProcessVisionEmbedder::new(
        &worker,
        &variable("ORT_DYLIB_PATH"),
        &variable("MOCHI_VISION_MODEL"),
        4,
        Duration::from_secs(60),
    );
    match embedder
        .embed(&request(7, &fixture("chelsea.webp")))
        .unwrap()
    {
        EmbedResult::Embedded(vector) => assert_eq!(vector.len(), VISION_EMBEDDING_DIMS),
        EmbedResult::Failed(failure) => panic!("{failure:?}"),
    }
}

#[cfg(unix)]
mod faulty_workers {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use mochi_app::{ProcessVisionEmbedder, WorkerCommand};
    use mochi_core::vision::{VisionEmbedder, VisionWorkerFailure};

    use super::request;

    fn shell(script: &str, timeout: Duration) -> ProcessVisionEmbedder {
        let mut command = WorkerCommand::new("/bin/sh");
        command.args = vec!["-c".into(), script.into()];
        ProcessVisionEmbedder::with_command(command, timeout)
    }

    #[test]
    fn a_hung_worker_is_killed_at_the_time_limit_and_replaced() {
        let embedder = shell("read line; sleep 30", Duration::from_millis(200));
        for id in 1..=2 {
            let started = Instant::now();
            assert_eq!(
                embedder.embed(&request(id, Path::new("/nowhere"))),
                Err(VisionWorkerFailure::TimedOut)
            );
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn crashes_and_protocol_violations_are_reported() {
        let timeout = Duration::from_secs(5);
        let preview = Path::new("/nowhere");
        assert_eq!(
            shell("read line; exit 3", timeout).embed(&request(1, preview)),
            Err(VisionWorkerFailure::Crashed)
        );
        assert_eq!(
            shell("read line; echo not-json; sleep 5", timeout).embed(&request(1, preview)),
            Err(VisionWorkerFailure::Protocol)
        );
        let wrong_id = r#"read line; echo '{"id":99,"result":{"embedded":[1.0]}}'; sleep 5"#;
        assert_eq!(
            shell(wrong_id, timeout).embed(&request(1, preview)),
            Err(VisionWorkerFailure::Protocol)
        );
        let missing = WorkerCommand::new("/definitely/not/a/worker");
        assert_eq!(
            ProcessVisionEmbedder::with_command(missing, timeout).embed(&request(1, preview)),
            Err(VisionWorkerFailure::Unavailable)
        );
    }
}
