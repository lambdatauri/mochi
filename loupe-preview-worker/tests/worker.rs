//! Worker behavior through its public request API.
//!
//! RAW fixtures are not committed. Set `LOUPE_RAW_SAMPLES` to a
//! newline-separated list of licensed RAW files to also exercise LibRaw on
//! real images; those files are only opened for reading.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use loupe_core::preview::{
    PREVIEW_MAX_EDGE, PreviewErrorKind, PreviewOrigin, PreviewRequest, PreviewResponse,
    PreviewResult, THUMBNAIL_MAX_EDGE,
};
use loupe_platform::path_key;
use loupe_preview_worker::{WorkerOptions, handle, handle_with, render, serve};

fn request(id: u64, source: &Path, outputs: &Path) -> PreviewRequest {
    PreviewRequest {
        id,
        source: path_key(source),
        preview_output: path_key(&outputs.join(format!("{id}-preview.jpg"))),
        thumbnail_output: path_key(&outputs.join(format!("{id}-thumbnail.jpg"))),
    }
}

fn failure_kind(result: &PreviewResult) -> PreviewErrorKind {
    match result {
        PreviewResult::Failed(failure) => {
            assert!(
                !failure.message.contains("tmp"),
                "failure messages must not contain paths: {}",
                failure.message
            );
            failure.kind
        }
        PreviewResult::Generated(_) => panic!("expected a failure"),
    }
}

#[test]
fn non_raw_and_missing_files_fail_without_outputs() {
    let directory = tempfile::tempdir().unwrap();
    let text = directory.path().join("notes.cr3");
    fs::write(&text, b"this is not a raw file").unwrap();
    let response = handle(&request(1, &text, directory.path()));
    assert_eq!(response.id, 1);
    assert_eq!(
        failure_kind(&response.result),
        PreviewErrorKind::Unsupported
    );

    // Non-ASCII names must reach LibRaw intact on every platform.
    let unicode = directory.path().join("café-東京.nef");
    fs::write(&unicode, b"also not a raw file").unwrap();
    let response = handle(&request(3, &unicode, directory.path()));
    assert_eq!(
        failure_kind(&response.result),
        PreviewErrorKind::Unsupported
    );

    let missing = directory.path().join("missing.cr3");
    let response = handle(&request(2, &missing, directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::Io);

    let remaining = fs::read_dir(directory.path()).unwrap().count();
    assert_eq!(remaining, 2, "only the input files remain");
}

#[test]
fn serve_answers_each_line_including_invalid_ones() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing.nef");
    let valid = serde_json::to_string(&request(9, &missing, directory.path())).unwrap();
    let oversized = "x".repeat(70 * 1024);
    let input = format!("{valid}\nnot json\n{oversized}\n");
    let mut output = Vec::new();
    serve(&mut Cursor::new(input.into_bytes()), &mut output).unwrap();
    let responses: Vec<PreviewResponse> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0].id, 9);
    assert_eq!(
        failure_kind(&responses[0].result),
        PreviewErrorKind::Io,
        "{:?}",
        responses[0]
    );
    assert_eq!(
        failure_kind(&responses[1].result),
        PreviewErrorKind::InvalidRequest
    );
    assert_eq!(
        failure_kind(&responses[2].result),
        PreviewErrorKind::InvalidRequest
    );
}

#[test]
fn licensed_samples_produce_oriented_previews_both_ways() {
    let Ok(samples) = std::env::var("LOUPE_RAW_SAMPLES") else {
        eprintln!("LOUPE_RAW_SAMPLES is not set; skipping real RAW decoding");
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    for (index, sample) in samples.lines().filter(|line| !line.is_empty()).enumerate() {
        let source = Path::new(sample);
        let before = fs::read(source).unwrap();
        let mut landscape = Vec::new();
        for (offset, force_demosaic) in [(0, false), (1, true)] {
            let id = u64::try_from(index * 2 + offset).unwrap();
            let response = handle_with(
                &request(id, source, directory.path()),
                WorkerOptions { force_demosaic },
            );
            let PreviewResult::Generated(generated) = response.result else {
                panic!("sample {index} failed: {:?}", response.result);
            };
            if force_demosaic {
                assert_eq!(generated.origin, PreviewOrigin::HalfSizeDemosaic);
            }
            let (preview, thumbnail) = (&generated.preview, &generated.thumbnail);
            assert!(preview.width.max(preview.height) <= PREVIEW_MAX_EDGE);
            assert!(thumbnail.width.max(thumbnail.height) <= THUMBNAIL_MAX_EDGE);
            let written = fs::read(directory.path().join(format!("{id}-preview.jpg"))).unwrap();
            assert_eq!(u64::try_from(written.len()).unwrap(), preview.byte_length);
            assert_eq!(render::sha256_hex(&written), preview.sha256);
            landscape.push(preview.width > preview.height);
        }
        assert_eq!(
            landscape[0], landscape[1],
            "sample {index}: embedded and demosaiced orientation differ"
        );
        assert_eq!(
            fs::read(source).unwrap(),
            before,
            "original must be unchanged"
        );
    }
}
