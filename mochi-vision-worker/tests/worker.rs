//! The request loop with a fake model: no ONNX Runtime needed.

use std::io::Cursor;
use std::path::Path;

use mochi_core::vision::{
    EmbedRequest, EmbedResponse, EmbedResult, VISION_EMBEDDING_DIMS, VISION_IMAGE_SIZE,
    VisionErrorKind, VisionFailure,
};
use mochi_platform::path_key;
use mochi_vision_worker::{Embedder, LoadError, serve};

/// Returns a fixed unit vector and records what it was given.
#[derive(Default)]
struct Fake {
    calls: usize,
    fail: bool,
}

impl Embedder for Fake {
    fn embed(&mut self, pixels: Vec<f32>) -> Result<Vec<f32>, VisionFailure> {
        let side = VISION_IMAGE_SIZE as usize;
        assert_eq!(pixels.len(), 3 * side * side);
        self.calls += 1;
        if self.fail {
            return Err(VisionFailure {
                kind: VisionErrorKind::Inference,
                message: "the scene model failed".to_owned(),
            });
        }
        let mut vector = vec![0.0; VISION_EMBEDDING_DIMS];
        vector[0] = 1.0;
        Ok(vector)
    }
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn request_line(id: u64, path: &Path) -> String {
    let request = EmbedRequest {
        id,
        preview: path_key(path),
    };
    format!("{}\n", serde_json::to_string(&request).unwrap())
}

fn run<E: Embedder>(input: &str, embedder: &mut Result<E, LoadError>) -> Vec<EmbedResponse> {
    let mut output = Vec::new();
    serve(&mut Cursor::new(input.as_bytes()), &mut output, embedder).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn failure(response: &EmbedResponse) -> VisionErrorKind {
    match &response.result {
        EmbedResult::Failed(failure) => {
            assert!(!failure.message.contains('/'), "messages never carry paths");
            failure.kind
        }
        EmbedResult::Embedded(_) => panic!("expected a failure"),
    }
}

#[test]
fn embeds_each_preview_and_echoes_ids() {
    let mut embedder = Ok(Fake::default());
    let input =
        request_line(4, &fixture("coffee.webp")) + &request_line(9, &fixture("rocket.webp"));
    let responses = run(&input, &mut embedder);
    assert_eq!(responses.iter().map(|r| r.id).collect::<Vec<_>>(), [4, 9]);
    for response in &responses {
        assert!(
            matches!(&response.result, EmbedResult::Embedded(v) if v.len() == VISION_EMBEDDING_DIMS)
        );
    }
    assert_eq!(embedder.unwrap().calls, 2);
}

#[test]
fn bad_requests_are_answered_and_the_loop_continues() {
    let mut embedder = Ok(Fake::default());
    let oversized = format!("{}\n", "x".repeat(70 * 1024));
    let input =
        String::from("not json\n") + &oversized + &request_line(2, &fixture("chelsea.webp"));
    let responses = run(&input, &mut embedder);
    assert_eq!(failure(&responses[0]), VisionErrorKind::InvalidRequest);
    assert_eq!(failure(&responses[1]), VisionErrorKind::InvalidRequest);
    assert!(matches!(responses[2].result, EmbedResult::Embedded(_)));
}

#[test]
fn missing_and_damaged_previews_are_reported() {
    let folder = tempfile::tempdir().unwrap();
    let garbage = folder.path().join("garbage.webp");
    std::fs::write(&garbage, b"RIFF\0\0\0\0WEBPnot really").unwrap();
    let mut embedder = Ok(Fake::default());
    let input = request_line(1, &folder.path().join("missing.webp")) + &request_line(2, &garbage);
    let responses = run(&input, &mut embedder);
    assert_eq!(failure(&responses[0]), VisionErrorKind::Io);
    assert_eq!(failure(&responses[1]), VisionErrorKind::UnreadableImage);
    assert_eq!(embedder.unwrap().calls, 0);
}

#[test]
fn model_failures_pass_through() {
    let mut embedder = Ok(Fake {
        fail: true,
        ..Fake::default()
    });
    let responses = run(&request_line(5, &fixture("astronaut.webp")), &mut embedder);
    assert_eq!(failure(&responses[0]), VisionErrorKind::Inference);
}

#[test]
fn a_worker_without_a_runtime_says_so_for_every_request() {
    let mut embedder: Result<Fake, LoadError> = Err(LoadError::Runtime);
    let input =
        request_line(1, &fixture("coffee.webp")) + &request_line(2, &fixture("rocket.webp"));
    let responses = run(&input, &mut embedder);
    assert_eq!(responses.len(), 2);
    assert!(
        responses
            .iter()
            .all(|r| failure(r) == VisionErrorKind::RuntimeUnavailable)
    );
}
