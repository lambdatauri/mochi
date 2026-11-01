//! The scene pack's real setup path, end to end (ADR 0029): download the
//! pinned files with Mochi's downloader, install the runtime the way Settings
//! does, and run the built worker on the parity fixtures. It needs the
//! network, so it is ignored by default:
//!
//! ```sh
//! MOCHI_SCENE_DOWNLOADS=/some/folder \
//! cargo test -p mochi-vision-worker --release --test scene_pack -- --ignored --nocapture
//! ```
//!
//! Files already in the folder are verified and reused, not fetched again.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochi_core::vision::{EmbedRequest, EmbedResponse, EmbedResult};
use mochi_inference::Downloader;
use mochi_inference::artifacts::{
    ArtifactKind, RuntimeTarget, install_scene_runtime, scene_catalog_for,
    scene_runtime_library_file,
};
use mochi_platform::path_key;

/// Lowest cosine accepted against open_clip with PyTorch, as in `parity.rs`.
const MIN_COSINE: f64 = 0.999;
/// Timed passes over the fixtures after the first, which loads the model.
const TIMED_PASSES: usize = 5;

#[test]
#[ignore = "downloads the pinned scene pack; set MOCHI_SCENE_DOWNLOADS"]
fn the_pinned_scene_pack_embeds_like_open_clip() {
    let downloads = PathBuf::from(
        std::env::var_os("MOCHI_SCENE_DOWNLOADS").expect("set MOCHI_SCENE_DOWNLOADS"),
    );
    let target = RuntimeTarget::current().expect("the scene pack is pinned for this target");
    let downloader = Downloader::new("Mochi-vision-gate").unwrap();
    let cancel = AtomicBool::new(false);
    let installed = tempfile::tempdir().unwrap();
    let (mut model, mut library) = (None, None);
    for artifact in scene_catalog_for(Some(target)) {
        let started = Instant::now();
        let path = downloader
            .fetch(artifact, &downloads, &cancel, &mut |_, _| {})
            .unwrap_or_else(|error| panic!("{}: {error}", artifact.id));
        eprintln!(
            "GATE fetched {} in {:.1} s",
            artifact.id,
            started.elapsed().as_secs_f64()
        );
        match artifact.kind {
            ArtifactKind::Model => model = Some(path),
            ArtifactKind::Runtime => {
                let destination = installed.path().join(artifact.id);
                install_scene_runtime(&path, target, &destination).unwrap();
                library = Some(destination.join(scene_runtime_library_file(target)));
            }
            other => panic!("unexpected scene artifact kind {other:?}"),
        }
    }
    let (model, library) = (model.unwrap(), library.unwrap());

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let reference: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixtures.join("reference.json")).unwrap())
            .unwrap();
    let expected = reference["embeddings"].as_object().unwrap();
    let names: Vec<&String> = expected.keys().collect();

    let mut worker = Command::new(env!("CARGO_BIN_EXE_mochi-vision-worker"))
        .arg("--runtime")
        .arg(&library)
        .arg("--model")
        .arg(&model)
        .args(["--threads", "4"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = worker.stdin.take().unwrap();
    let mut lines = BufReader::new(worker.stdout.take().unwrap()).lines();
    let mut next_id = 0_u64;
    let mut embed = |name: &str| -> Vec<f32> {
        next_id += 1;
        let request = EmbedRequest {
            id: next_id,
            preview: path_key(&fixtures.join(format!("{name}.webp"))),
        };
        writeln!(stdin, "{}", serde_json::to_string(&request).unwrap()).unwrap();
        stdin.flush().unwrap();
        let response: EmbedResponse =
            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response.id, next_id);
        match response.result {
            EmbedResult::Embedded(vector) => vector,
            EmbedResult::Failed(failure) => panic!("{name}: {failure:?}"),
        }
    };

    let started = Instant::now();
    for name in &names {
        let vector = embed(name);
        let cosine: f64 = vector
            .iter()
            .zip(expected[name.as_str()].as_array().unwrap())
            .map(|(a, b)| f64::from(*a) * b.as_f64().unwrap())
            .sum();
        eprintln!("GATE {name}: cosine {cosine:.5}");
        assert!(
            cosine >= MIN_COSINE,
            "{name}: cosine {cosine:.5} below {MIN_COSINE}"
        );
    }
    eprintln!(
        "GATE first pass (model load + {} images) {:.2} s",
        names.len(),
        started.elapsed().as_secs_f64()
    );
    let started = Instant::now();
    for _ in 0..TIMED_PASSES {
        for name in &names {
            embed(name);
        }
    }
    let per_image = started.elapsed().as_secs_f64() * 1000.0 / (TIMED_PASSES * names.len()) as f64;
    eprintln!("GATE worker {per_image:.0} ms per 512 px fixture at 4 threads");
    drop(stdin);
    assert!(worker.wait().unwrap().success());
}
