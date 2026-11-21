//! One preview request: open the RAW, pick a source image, and write the
//! preview and thumbnail as WebP; or convert a cached JPEG preview to WebP.

use std::fs;
use std::io::{self, BufRead, BufReader, Seek, Write};
use std::path::Path;

use image::RgbImage;
use mochi_core::MediaKind;
use mochi_core::preview::{
    EMBEDDED_PREVIEW_MIN_EDGE, EncodedImage, GeneratedPreview, PREVIEW_GENERATOR_VERSION,
    PREVIEW_MAX_EDGE, PREVIEW_WEBP_QUALITY, PreviewErrorKind, PreviewFailure, PreviewOrigin,
    PreviewRequest, PreviewResponse, PreviewResult, RawMetadata, THUMBNAIL_MAX_EDGE,
    TranscodeRequest, TranscodedPreview, WorkerRequest,
};
use mochi_platform::path_from_key;

use crate::ffi::{BufferContents, DecodedBuffer, Metadata, RawError, RawErrorClass, RawFile};
use crate::processed::tiff_metadata;
use crate::render::{
    RenderError, decode_jpeg, decode_tiff, encode_webp, fit, long_edge, orient, pixels_to_rgb,
    write_new,
};

/// Bound on LibRaw's raw data buffer.
const MAX_RAW_MEMORY_MB: u32 = 2048;
/// Longest accepted request line; paths are hex-encoded.
const MAX_REQUEST_BYTES: u64 = 64 * 1024;

/// Serve requests from `input` until end of input. Each response is one line.
pub fn serve<R: BufRead, W: Write>(input: &mut R, output: &mut W) -> io::Result<()> {
    loop {
        let mut line = Vec::new();
        let read = <&mut R as io::Read>::take(&mut *input, MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let response = if u64::try_from(line.len()).unwrap_or(u64::MAX) > MAX_REQUEST_BYTES {
            // Drain the rest of the oversized line before answering.
            input.skip_until(b'\n')?;
            invalid(0, "request is too long")
        } else {
            match serde_json::from_slice::<WorkerRequest>(&line) {
                Ok(WorkerRequest::Generate(request)) => handle(&request),
                Ok(WorkerRequest::Transcode(request)) => transcode(&request),
                Err(_) => invalid(0, "request is not valid JSON"),
            }
        };
        serde_json::to_writer(&mut *output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

fn invalid(id: u64, message: &str) -> PreviewResponse {
    PreviewResponse {
        id,
        result: PreviewResult::Failed(PreviewFailure {
            kind: PreviewErrorKind::InvalidRequest,
            message: message.to_owned(),
        }),
    }
}

/// Behavior switches for tests; the executable always uses the defaults.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkerOptions {
    /// Skip embedded previews and always demosaic.
    pub force_demosaic: bool,
}

pub fn handle(request: &PreviewRequest) -> PreviewResponse {
    handle_with(request, WorkerOptions::default())
}

pub fn handle_with(request: &PreviewRequest, options: WorkerOptions) -> PreviewResponse {
    let paths = (
        path_from_key(&request.source),
        path_from_key(&request.preview_output),
        path_from_key(&request.thumbnail_output),
    );
    let (Ok(source), Ok(preview), Ok(thumbnail)) = paths else {
        return invalid(request.id, "a path cannot be represented on this platform");
    };
    let result = match generate(&source, &preview, &thumbnail, request.kind, options) {
        Ok(generated) => PreviewResult::Generated(Box::new(generated)),
        Err(failure) => PreviewResult::Failed(failure),
    };
    PreviewResponse {
        id: request.id,
        result,
    }
}

/// Re-encode a cached JPEG preview and thumbnail as WebP. Pixels and
/// dimensions are kept; only the encoding changes.
pub fn transcode(request: &TranscodeRequest) -> PreviewResponse {
    let paths = (
        path_from_key(&request.preview_input),
        path_from_key(&request.thumbnail_input),
        path_from_key(&request.preview_output),
        path_from_key(&request.thumbnail_output),
    );
    let (Ok(preview_input), Ok(thumbnail_input), Ok(preview), Ok(thumbnail)) = paths else {
        return invalid(request.id, "a path cannot be represented on this platform");
    };
    let convert = |input: &Path, output: &Path| {
        let bytes = fs::read(input).map_err(|error| {
            io_failure(&format!(
                "could not read the cached preview ({:?})",
                error.kind()
            ))
        })?;
        let image = decode_jpeg(&bytes).map_err(|_| PreviewFailure {
            kind: PreviewErrorKind::Corrupt,
            message: "the cached preview is not a readable JPEG".to_owned(),
        })?;
        write_image(&image, output)
    };
    let result = convert(&preview_input, &preview).and_then(|preview_image| {
        convert(&thumbnail_input, &thumbnail)
            .map(|thumbnail_image| TranscodedPreview {
                preview: preview_image,
                thumbnail: thumbnail_image,
            })
            .inspect_err(|_| {
                // Never leave half of a result for the supervisor to trust.
                let _ = fs::remove_file(&preview);
            })
    });
    PreviewResponse {
        id: request.id,
        result: match result {
            Ok(transcoded) => PreviewResult::Transcoded(transcoded),
            Err(failure) => PreviewResult::Failed(failure),
        },
    }
}

fn generate(
    source: &Path,
    preview_path: &Path,
    thumbnail_path: &Path,
    kind: MediaKind,
    options: WorkerOptions,
) -> Result<GeneratedPreview, PreviewFailure> {
    // LibRaw reports a missing file inconsistently, so check it first.
    match fs::metadata(source) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(io_failure("the source is not a regular file")),
        Err(error) => {
            return Err(io_failure(&format!(
                "could not read the source ({:?})",
                error.kind()
            )));
        }
    }
    let (origin, image, metadata) = match kind {
        MediaKind::Raw => decode_raw(source, options)?,
        MediaKind::Processed => {
            let mut file = fs::File::open(source).map_err(|error| {
                io_failure(&format!("could not read the source ({:?})", error.kind()))
            })?;
            // EXIF parsing holds the file's bytes in memory; read it before
            // decoding so those bytes are freed before the pixels are allocated.
            let mut metadata = tiff_metadata(&mut file);
            file.rewind().map_err(|error| {
                io_failure(&format!("could not read the source ({:?})", error.kind()))
            })?;
            let (image, (width, height)) =
                decode_tiff(BufReader::new(&mut file)).map_err(|error| match error {
                    RenderError::TooLarge => PreviewFailure {
                        kind: PreviewErrorKind::TooLarge,
                        message: "the TIFF exceeds decoding limits".to_owned(),
                    },
                    other => render_failure(other),
                })?;
            metadata.raw_width = width;
            metadata.raw_height = height;
            (PreviewOrigin::Decoded, image, metadata)
        }
    };

    let preview_image = fit(&image, PREVIEW_MAX_EDGE);
    let thumbnail_image = fit(&image, THUMBNAIL_MAX_EDGE);
    let preview = write_image(&preview_image, preview_path)?;
    let thumbnail = match write_image(&thumbnail_image, thumbnail_path) {
        Ok(thumbnail) => thumbnail,
        Err(failure) => {
            // Never leave half of a result for the supervisor to trust.
            let _ = fs::remove_file(preview_path);
            return Err(failure);
        }
    };
    Ok(GeneratedPreview {
        generator_version: PREVIEW_GENERATOR_VERSION.to_owned(),
        origin,
        preview,
        thumbnail,
        metadata,
    })
}

fn decode_raw(
    source: &Path,
    options: WorkerOptions,
) -> Result<(PreviewOrigin, RgbImage, RawMetadata), PreviewFailure> {
    let mut raw = RawFile::open(source, MAX_RAW_MEMORY_MB).map_err(|error| {
        // The file exists and is readable, so a read failure while
        // identifying it means it is not a RAW LibRaw understands.
        if error.class == RawErrorClass::Io {
            PreviewFailure {
                kind: PreviewErrorKind::Unsupported,
                message: "not a readable RAW file".to_owned(),
            }
        } else {
            raw_failure(error)
        }
    })?;
    let metadata = raw.metadata().map_err(raw_failure)?;
    let (origin, image) = select_image(&mut raw, options)?;
    Ok((origin, image, raw_metadata(metadata)))
}

/// The largest embedded preview when it is large enough, otherwise a
/// half-size demosaic.
fn select_image(
    raw: &mut RawFile,
    options: WorkerOptions,
) -> Result<(PreviewOrigin, RgbImage), PreviewFailure> {
    let thumbnail = if options.force_demosaic {
        None
    } else {
        raw.largest_thumbnail().ok()
    };
    let embedded = thumbnail.and_then(|buffer| {
        to_rgb(&buffer)
            .ok()
            .map(|image| orient(&image, buffer.flip()))
    });
    if let Some(image) = embedded.filter(|image| long_edge(image) >= EMBEDDED_PREVIEW_MIN_EDGE) {
        return Ok((PreviewOrigin::Embedded, image));
    }
    let buffer = raw.half_size_image().map_err(raw_failure)?;
    let image = to_rgb(&buffer).map_err(render_failure)?;
    Ok((PreviewOrigin::HalfSizeDemosaic, image))
}

fn to_rgb(buffer: &DecodedBuffer) -> Result<RgbImage, RenderError> {
    match buffer.contents() {
        BufferContents::Jpeg(bytes) => decode_jpeg(bytes),
        BufferContents::Pixels {
            data,
            width,
            height,
            colors,
            bits,
        } => pixels_to_rgb(data, width, height, colors, bits),
    }
}

fn write_image(image: &RgbImage, path: &Path) -> Result<EncodedImage, PreviewFailure> {
    let bytes = encode_webp(image, PREVIEW_WEBP_QUALITY).map_err(render_failure)?;
    let sha256 = write_new(path, &bytes).map_err(render_failure)?;
    Ok(EncodedImage {
        width: image.width(),
        height: image.height(),
        byte_length: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        sha256,
    })
}

fn io_failure(message: &str) -> PreviewFailure {
    PreviewFailure {
        kind: PreviewErrorKind::Io,
        message: message.to_owned(),
    }
}

fn raw_failure(error: RawError) -> PreviewFailure {
    let kind = match error.class {
        RawErrorClass::Unsupported => PreviewErrorKind::Unsupported,
        RawErrorClass::Corrupt | RawErrorClass::NoThumbnail => PreviewErrorKind::Corrupt,
        RawErrorClass::Io => PreviewErrorKind::Io,
        RawErrorClass::TooLarge => PreviewErrorKind::TooLarge,
        RawErrorClass::Internal => PreviewErrorKind::Internal,
    };
    PreviewFailure {
        kind,
        message: format!("LibRaw: {} ({})", error.message, error.code),
    }
}

fn render_failure(error: RenderError) -> PreviewFailure {
    let kind = match error {
        RenderError::InvalidImage | RenderError::InvalidTiff => PreviewErrorKind::Corrupt,
        RenderError::TooLarge => PreviewErrorKind::TooLarge,
        RenderError::UnsupportedLayout | RenderError::UnsupportedTiff => {
            PreviewErrorKind::Unsupported
        }
        RenderError::Encode => PreviewErrorKind::Internal,
        RenderError::Write(_) => PreviewErrorKind::Io,
    };
    // The I/O error text can include a path, so only the kind is reported.
    let message = match &error {
        RenderError::Write(io) => format!("could not write an output file ({:?})", io.kind()),
        other => other.to_string(),
    };
    PreviewFailure { kind, message }
}

fn raw_metadata(metadata: Metadata) -> RawMetadata {
    let text = |value: String| (!value.is_empty()).then_some(value);
    let positive = |value: f32| (value.is_finite() && value > 0.0).then_some(value);
    RawMetadata {
        make: text(metadata.make),
        model: text(metadata.model),
        lens: text(metadata.lens),
        captured_at: (metadata.timestamp > 0).then_some(metadata.timestamp),
        iso: positive(metadata.iso),
        shutter_seconds: positive(metadata.shutter),
        aperture: positive(metadata.aperture),
        focal_length_mm: positive(metadata.focal_length),
        raw_width: metadata.raw_width,
        raw_height: metadata.raw_height,
    }
}
