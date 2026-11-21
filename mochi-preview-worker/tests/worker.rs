//! Worker behavior through its public request API.
//!
//! RAW fixtures are not committed. Set `MOCHI_RAW_SAMPLES` to a
//! newline-separated list of licensed RAW files to also exercise LibRaw on
//! real images; those files are only opened for reading.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage, codecs::tiff::TiffEncoder};
use mochi_core::MediaKind;
use mochi_core::preview::{
    PREVIEW_MAX_EDGE, PreviewErrorKind, PreviewOrigin, PreviewRequest, PreviewResponse,
    PreviewResult, THUMBNAIL_MAX_EDGE, TranscodeRequest, WorkerRequest,
};
use mochi_platform::path_key;
use mochi_preview_worker::{WorkerOptions, handle, handle_with, render, serve, transcode};

fn request(id: u64, source: &Path, outputs: &Path) -> PreviewRequest {
    PreviewRequest {
        id,
        source: path_key(source),
        kind: MediaKind::Raw,
        preview_output: path_key(&outputs.join(format!("{id}-preview.webp"))),
        thumbnail_output: path_key(&outputs.join(format!("{id}-thumbnail.webp"))),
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
        PreviewResult::Generated(_) | PreviewResult::Transcoded(_) => {
            panic!("expected a failure")
        }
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
    let Ok(samples) = std::env::var("MOCHI_RAW_SAMPLES") else {
        eprintln!("MOCHI_RAW_SAMPLES is not set; skipping real RAW decoding");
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
            let written = fs::read(directory.path().join(format!("{id}-preview.webp"))).unwrap();
            assert_eq!(&written[8..12], b"WEBP");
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

fn transcode_request(id: u64, directory: &Path) -> TranscodeRequest {
    TranscodeRequest {
        id,
        preview_input: path_key(&directory.join("preview.jpg")),
        thumbnail_input: path_key(&directory.join("thumb.jpg")),
        preview_output: path_key(&directory.join(format!("{id}.webp"))),
        thumbnail_output: path_key(&directory.join(format!("{id}.thumb.webp"))),
    }
}

#[test]
fn cached_jpegs_are_transcoded_to_webp_with_their_dimensions() {
    let directory = tempfile::tempdir().unwrap();
    let image = RgbImage::from_fn(300, 200, |x, y| Rgb([x as u8, y as u8, 90]));
    let thumb = RgbImage::from_fn(60, 40, |x, y| Rgb([y as u8, x as u8, 30]));
    fs::write(
        directory.path().join("preview.jpg"),
        render::encode_jpeg(&image, 85).unwrap(),
    )
    .unwrap();
    fs::write(
        directory.path().join("thumb.jpg"),
        render::encode_jpeg(&thumb, 85).unwrap(),
    )
    .unwrap();

    let line = serde_json::to_string(&WorkerRequest::Transcode(transcode_request(
        4,
        directory.path(),
    )))
    .unwrap();
    let mut output = Vec::new();
    serve(
        &mut Cursor::new(format!("{line}\n").into_bytes()),
        &mut output,
    )
    .unwrap();
    let response: PreviewResponse = serde_json::from_slice(&output).unwrap();
    let PreviewResult::Transcoded(transcoded) = response.result else {
        panic!("transcode failed: {:?}", response.result);
    };
    assert_eq!(
        (transcoded.preview.width, transcoded.preview.height),
        (300, 200)
    );
    assert_eq!(
        (transcoded.thumbnail.width, transcoded.thumbnail.height),
        (60, 40)
    );
    let written = fs::read(directory.path().join("4.webp")).unwrap();
    assert_eq!(&written[8..12], b"WEBP");
    assert_eq!(render::sha256_hex(&written), transcoded.preview.sha256);
    assert!(
        directory.path().join("preview.jpg").exists(),
        "inputs are left to the supervisor"
    );
}

#[test]
fn a_broken_cached_jpeg_fails_without_leaving_outputs() {
    let directory = tempfile::tempdir().unwrap();
    let image = RgbImage::from_fn(30, 20, |_, _| Rgb([1, 2, 3]));
    fs::write(
        directory.path().join("preview.jpg"),
        render::encode_jpeg(&image, 85).unwrap(),
    )
    .unwrap();
    fs::write(directory.path().join("thumb.jpg"), b"not a jpeg").unwrap();
    let response = transcode(&transcode_request(5, directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::Corrupt);
    assert!(!directory.path().join("5.webp").exists());
    assert!(!directory.path().join("5.thumb.webp").exists());
}

fn processed_request(id: u64, source: &Path, outputs: &Path) -> PreviewRequest {
    PreviewRequest {
        kind: MediaKind::Processed,
        ..request(id, source, outputs)
    }
}

#[test]
fn tiff_sample_layouts_produce_previews_and_thumbnails() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("export.tiff");
    for (id, color) in [
        (1, ExtendedColorType::Rgb8),
        (2, ExtendedColorType::Rgb16),
        (3, ExtendedColorType::L8),
        (4, ExtendedColorType::Rgba8),
        (5, ExtendedColorType::Rgb32F),
    ] {
        let pixels = vec![0; usize::from(color.bits_per_pixel() / 8) * 6];
        TiffEncoder::new(fs::File::create(&source).unwrap())
            .write_image(&pixels, 3, 2, color)
            .unwrap();

        let response = handle(&processed_request(id, &source, directory.path()));
        let PreviewResult::Generated(generated) = response.result else {
            panic!("{color:?}: {:?}", response.result);
        };
        assert_eq!(generated.origin, PreviewOrigin::Decoded);
        assert_eq!(
            generated.generator_version,
            mochi_core::preview::PREVIEW_GENERATOR_VERSION
        );
        assert_eq!((generated.preview.width, generated.preview.height), (3, 2));
        assert_eq!(
            (generated.thumbnail.width, generated.thumbnail.height),
            (3, 2)
        );
        assert_eq!(
            (generated.metadata.raw_width, generated.metadata.raw_height),
            (3, 2)
        );
        assert_eq!(generated.metadata.captured_at, None);
        for output in ["preview", "thumbnail"] {
            let bytes = fs::read(directory.path().join(format!("{id}-{output}.webp"))).unwrap();
            assert_eq!(&bytes[8..12], b"WEBP");
        }
    }
}

#[test]
fn invalid_tiffs_fail_without_leaving_outputs() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("private-source.tif");
    let jpeg = render::encode_jpeg(&RgbImage::new(3, 2), 85).unwrap();
    for bytes in [b"not a TIFF".as_slice(), b"II\x2a\0\x08\0\0\0", &jpeg] {
        fs::write(&source, bytes).unwrap();
        let response = handle(&processed_request(1, &source, directory.path()));
        assert!(matches!(
            failure_kind(&response.result),
            PreviewErrorKind::Corrupt | PreviewErrorKind::Unsupported
        ));
        let PreviewResult::Failed(failure) = response.result else {
            unreachable!();
        };
        assert!(!failure.message.contains("private-source.tif"));
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
    fs::remove_file(&source).unwrap();
    let response = handle(&processed_request(1, &source, directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::Io);
    let response = handle(&processed_request(1, directory.path(), directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::Io);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

fn oriented_tiff() -> Vec<u8> {
    fn ifd(bytes: &mut Vec<u8>, entries: &[(u16, u16, u32, u32)]) {
        bytes.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
        for &(tag, field_type, count, value) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(field_type.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(0_u32.to_le_bytes()); // No next IFD.
    }

    const BITS_OFFSET: u32 = 8 + 2 + 11 * 12 + 4;
    const PIXELS_OFFSET: u32 = BITS_OFFSET + 6;
    const EXIF_OFFSET: u32 = PIXELS_OFFSET + 6;
    const DATE_OFFSET: u32 = EXIF_OFFSET + 2 + 12 + 4;
    let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
    ifd(
        &mut bytes,
        &[
            (256, 4, 1, 2),             // ImageWidth
            (257, 4, 1, 1),             // ImageLength
            (258, 3, 3, BITS_OFFSET),   // BitsPerSample
            (259, 3, 1, 1),             // Compression = none
            (262, 3, 1, 2),             // PhotometricInterpretation = RGB
            (273, 4, 1, PIXELS_OFFSET), // StripOffsets
            (274, 3, 1, 6),             // Orientation = 90° clockwise
            (277, 3, 1, 3),             // SamplesPerPixel
            (278, 4, 1, 1),             // RowsPerStrip
            (279, 4, 1, 6),             // StripByteCounts
            (34665, 4, 1, EXIF_OFFSET), // ExifIFDPointer
        ],
    );
    bytes.extend([8, 0, 8, 0, 8, 0]); // BitsPerSample
    bytes.extend([255, 0, 0, 0, 0, 255]); // Two RGB pixels.
    ifd(&mut bytes, &[(36867, 2, 20, DATE_OFFSET)]); // DateTimeOriginal
    bytes.extend(b"2024:01:02 03:04:05\0");
    bytes
}

#[test]
fn tiff_orientation_and_capture_time_are_read_from_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("oriented.tif");
    let bytes = oriented_tiff();
    fs::write(&source, &bytes).unwrap();
    let response = handle(&processed_request(1, &source, directory.path()));
    let PreviewResult::Generated(generated) = response.result else {
        panic!("{:?}", response.result);
    };
    assert_eq!((generated.preview.width, generated.preview.height), (1, 2));
    assert_eq!(
        (generated.thumbnail.width, generated.thumbnail.height),
        (1, 2)
    );
    assert_eq!(
        (generated.metadata.raw_width, generated.metadata.raw_height),
        (2, 1)
    );
    assert_eq!(generated.metadata.captured_at, Some(1_704_164_645));
    assert_eq!(fs::read(&source).unwrap(), bytes);
}

#[test]
fn tiff_thumbnail_write_failure_removes_the_new_preview() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("export.tif");
    fs::write(&source, oriented_tiff()).unwrap();
    let preview = directory.path().join("1-preview.webp");
    let thumbnail = directory.path().join("1-thumbnail.webp");
    fs::write(&thumbnail, b"existing output").unwrap();

    let response = handle(&processed_request(1, &source, directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::Io);
    assert!(!preview.exists());
    assert_eq!(fs::read(thumbnail).unwrap(), b"existing output");
}

#[test]
fn tiff_dimensions_are_limited_and_outputs_are_resized() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("wide.tif");
    let encode = |width| {
        TiffEncoder::new(fs::File::create(&source).unwrap())
            .write_image(&vec![0; width as usize], width, 1, ExtendedColorType::L8)
            .unwrap();
    };

    encode(2_000);
    let response = handle(&processed_request(1, &source, directory.path()));
    let PreviewResult::Generated(generated) = response.result else {
        panic!("{:?}", response.result);
    };
    assert_eq!(
        (generated.preview.width, generated.preview.height),
        (PREVIEW_MAX_EDGE, 1)
    );
    assert_eq!(
        (generated.thumbnail.width, generated.thumbnail.height),
        (THUMBNAIL_MAX_EDGE, 1)
    );

    encode(20_001);
    let response = handle(&processed_request(2, &source, directory.path()));
    assert_eq!(failure_kind(&response.result), PreviewErrorKind::TooLarge);
    assert!(!directory.path().join("2-preview.webp").exists());
    assert!(!directory.path().join("2-thumbnail.webp").exists());
}
