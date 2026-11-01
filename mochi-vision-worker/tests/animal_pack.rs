//! Pinned animal pack parity with the Python reference through the built worker.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochi_core::vision::{DetectRequest, DetectResponse, DetectResult};
use mochi_inference::Downloader;
use mochi_inference::artifacts::{
    ANIMAL_CATALOG, ArtifactKind, RuntimeTarget, install_scene_runtime, scene_catalog_for,
    scene_runtime_library_file,
};
use mochi_platform::path_key;

fn iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let area = |b: [f32; 4]| (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let intersection = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    intersection / (area(a) + area(b) - intersection)
}

#[test]
#[ignore = "verifies the pinned pack; set MOCHI_SCENE_DOWNLOADS and MOCHI_ANIMAL_DOWNLOADS"]
fn the_pinned_animal_pack_matches_python() {
    let scene = PathBuf::from(
        std::env::var_os("MOCHI_SCENE_DOWNLOADS").expect("set MOCHI_SCENE_DOWNLOADS"),
    );
    let animals = PathBuf::from(
        std::env::var_os("MOCHI_ANIMAL_DOWNLOADS").expect("set MOCHI_ANIMAL_DOWNLOADS"),
    );
    let target = RuntimeTarget::current().expect("runtime pinned for this target");
    let downloader = Downloader::new("Mochi-animal-gate").unwrap();
    let cancel = AtomicBool::new(false);
    let installed = tempfile::tempdir().unwrap();
    let runtime = scene_catalog_for(Some(target))
        .find(|a| a.kind == ArtifactKind::Runtime)
        .unwrap();
    let archive = downloader
        .fetch(runtime, &scene, &cancel, &mut |_, _| {})
        .unwrap();
    let destination = installed.path().join(runtime.id);
    install_scene_runtime(&archive, target, &destination).unwrap();
    let library = destination.join(scene_runtime_library_file(target));
    let mut files = HashMap::new();
    for artifact in &ANIMAL_CATALOG {
        let started = Instant::now();
        let path = downloader
            .fetch(artifact, &animals, &cancel, &mut |_, _| {})
            .unwrap();
        eprintln!(
            "GATE verified {} in {:.2} s",
            artifact.id,
            started.elapsed().as_secs_f64()
        );
        files.insert(artifact.id, path);
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let reference: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures.join("animal-reference.json")).unwrap(),
    )
    .unwrap();
    let mut worker = Command::new(env!("CARGO_BIN_EXE_mochi-vision-worker"))
        .arg("--runtime")
        .arg(library)
        .arg("--detector")
        .arg(&files["megadetector-v6-apa-rtdetr-c-onnx"])
        .arg("--classifier")
        .arg(&files["bioclip-2-image-f16-onnx"])
        .arg("--species-names")
        .arg(&files["animal-species-v1-names"])
        .arg("--species-vectors")
        .arg(&files["animal-species-v1-vectors"])
        .args(["--threads", "4"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = worker.stdin.take().unwrap();
    let mut lines = BufReader::new(worker.stdout.take().unwrap()).lines();
    let mut paths: Vec<_> = std::fs::read_dir(&fixtures)
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "webp"))
        .collect();
    paths.sort();
    for (id, path) in paths.iter().enumerate() {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let expected = reference["images"][name]
            .as_array()
            .expect("fixture reference");
        let started = Instant::now();
        let request = DetectRequest {
            id: id as u64,
            preview: path_key(path),
        };
        writeln!(stdin, "{}", serde_json::to_string(&request).unwrap()).unwrap();
        stdin.flush().unwrap();
        let response: DetectResponse =
            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response.id, id as u64);
        let DetectResult::Detected(detections) = response.result else {
            panic!("{name}: {:?}", response.result);
        };
        eprintln!(
            "GATE {name}: {} detections in {:.0} ms",
            detections.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(detections.len(), expected.len(), "{name}");
        for (actual, expected) in detections.iter().zip(expected) {
            let bbox = std::array::from_fn(|i| {
                (expected["bbox"][i].as_f64().unwrap() as f32).clamp(0.0, 1.0)
            });
            assert!(
                iou(actual.bbox, bbox) >= 0.95,
                "{name}: box {:?} vs {bbox:?}",
                actual.bbox
            );
            assert!(
                (actual.confidence - expected["confidence"].as_f64().unwrap() as f32).abs() <= 0.02,
                "{name}: confidence"
            );
            assert_eq!(
                actual.species[0].binomial,
                expected["top_species"].as_str().unwrap(),
                "{name}"
            );
            assert!(
                (actual.species[0].probability
                    - expected["top_probability"].as_f64().unwrap() as f32)
                    .abs()
                    <= 0.05,
                "{name}: probability {}",
                actual.species[0].probability
            );
            assert_eq!(
                serde_json::to_value(&actual.tags).unwrap(),
                expected["tags"],
                "{name}"
            );
        }
    }
    drop(stdin);
    assert!(worker.wait().unwrap().success());
}
