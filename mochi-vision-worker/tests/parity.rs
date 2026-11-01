//! Parity with the embeddings the scene-pack cutoffs were measured on
//! (ADR 0029). Needs the real model and runtime, so it is ignored by default:
//!
//! ```sh
//! ORT_DYLIB_PATH=/path/to/libonnxruntime.so.1.31.1 \
//! MOCHI_VISION_MODEL=/path/to/vision_model.onnx \
//! cargo test -p mochi-vision-worker --test parity -- --ignored
//! ```
//!
//! `vision_model.onnx` is the pinned scene-pack model
//! (`mochi_inference::artifacts::SCENE_CATALOG`).

use std::path::{Path, PathBuf};

use mochi_vision_worker::{Embedder, OnnxEmbedder, preprocess};

/// Lowest cosine accepted against open_clip with PyTorch. The cutoffs sit
/// far enough from typical scores that a 0.001 drift does not move tags.
const MIN_COSINE: f64 = 0.999;

fn required(variable: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {variable} to run the parity test"))
}

#[test]
#[ignore = "needs ORT_DYLIB_PATH and MOCHI_VISION_MODEL"]
fn embeddings_match_open_clip() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let reference: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixtures.join("reference.json")).unwrap())
            .unwrap();
    let mut embedder = OnnxEmbedder::load(
        &required("ORT_DYLIB_PATH"),
        &required("MOCHI_VISION_MODEL"),
        4,
    )
    .unwrap();
    let embeddings = reference["embeddings"].as_object().unwrap();
    assert!(!embeddings.is_empty());
    for (name, expected) in embeddings {
        let bytes = std::fs::read(fixtures.join(format!("{name}.webp"))).unwrap();
        let actual = embedder.embed(preprocess::pixels(&bytes).unwrap()).unwrap();
        let expected: Vec<f64> = expected
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(actual.len(), expected.len());
        let cosine: f64 = actual
            .iter()
            .zip(&expected)
            .map(|(a, b)| f64::from(*a) * b)
            .sum();
        assert!(
            cosine >= MIN_COSINE,
            "{name}: cosine {cosine:.5} below {MIN_COSINE}"
        );
    }
}
