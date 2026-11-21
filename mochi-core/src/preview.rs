//! Protocol between the preview supervisor and the isolated LibRaw worker
//! (implementation plan §5.1). One JSON object per line in each direction.

use serde::{Deserialize, Serialize};

use crate::{MediaKind, PathKey};

/// Bump whenever preview bytes for the same RAW could change, so cached
/// previews are regenerated under a new key.
pub const PREVIEW_GENERATOR_VERSION: &str = "loupe-preview-1+libraw-0.22.2";

/// Longest edge of the stored preview.
pub const PREVIEW_MAX_EDGE: u32 = 1536;
/// Longest edge of the grid thumbnail.
pub const THUMBNAIL_MAX_EDGE: u32 = 320;
/// Embedded previews shorter than this on their long edge are replaced by a
/// half-size demosaic.
pub const EMBEDDED_PREVIEW_MIN_EDGE: u32 = 1024;
/// Lossy WebP quality for new previews and thumbnails (ADR 0011).
pub const PREVIEW_WEBP_QUALITY: f32 = 80.0;

/// How a stored preview is encoded, known from its cache path. Previews made
/// before ADR 0011 are JPEG and are converted to WebP in the background.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewFormat {
    Jpeg,
    Webp,
}

impl PreviewFormat {
    #[must_use]
    pub fn of_path(path: &str) -> Option<Self> {
        if path.ends_with(".webp") {
            Some(Self::Webp)
        } else if path.ends_with(".jpg") {
            Some(Self::Jpeg)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    #[must_use]
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub id: u64,
    /// The original, opened read-only.
    pub source: PathKey,
    /// How to decode the original: LibRaw for RAW files, a direct decoder
    /// for processed images (ADR 0034). Absent means RAW.
    #[serde(default)]
    pub kind: MediaKind,
    /// Temporary files the worker creates; they must not exist yet. The
    /// supervisor verifies them and moves them into the cache.
    pub preview_output: PathKey,
    pub thumbnail_output: PathKey,
}

/// Re-encode an existing JPEG preview and thumbnail as WebP. Inputs are
/// cache files; outputs must not exist yet.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeRequest {
    pub id: u64,
    pub preview_input: PathKey,
    pub thumbnail_input: PathKey,
    pub preview_output: PathKey,
    pub thumbnail_output: PathKey,
}

/// One request line. The two shapes share no field names, so a line is
/// recognized by its fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkerRequest {
    Generate(PreviewRequest),
    Transcode(TranscodeRequest),
}

impl WorkerRequest {
    #[must_use]
    pub const fn id(&self) -> u64 {
        match self {
            Self::Generate(request) => request.id,
            Self::Transcode(request) => request.id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewResponse {
    pub id: u64,
    pub result: PreviewResult,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewResult {
    Generated(Box<GeneratedPreview>),
    Transcoded(TranscodedPreview),
    Failed(PreviewFailure),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodedPreview {
    pub preview: EncodedImage,
    pub thumbnail: EncodedImage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratedPreview {
    pub generator_version: String,
    pub origin: PreviewOrigin,
    pub preview: EncodedImage,
    pub thumbnail: EncodedImage,
    pub metadata: RawMetadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewOrigin {
    /// The largest embedded preview, oriented and resized.
    Embedded,
    /// Half-resolution demosaic with camera white balance.
    HalfSizeDemosaic,
    /// The full image of a processed file, decoded directly (ADR 0034).
    Decoded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncodedImage {
    pub width: u32,
    pub height: u32,
    pub byte_length: u64,
    /// Lowercase hex SHA-256 of the written file.
    pub sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawMetadata {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Capture time as the camera recorded it, seconds since the Unix epoch.
    /// Cameras rarely record a zone, so this is not necessarily UTC.
    pub captured_at: Option<i64>,
    pub iso: Option<f32>,
    pub shutter_seconds: Option<f32>,
    pub aperture: Option<f32>,
    pub focal_length_mm: Option<f32>,
    pub raw_width: u32,
    pub raw_height: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewFailure {
    pub kind: PreviewErrorKind,
    /// Never contains a path; safe to persist and show.
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewErrorKind {
    /// LibRaw does not recognize the file or camera.
    Unsupported,
    /// The file is recognized but damaged or truncated.
    Corrupt,
    /// The file could not be read, or an output could not be written.
    Io,
    /// Decoding would exceed the worker's memory limits.
    TooLarge,
    /// The request itself is invalid.
    InvalidRequest,
    Internal,
}

impl PreviewErrorKind {
    /// Whether another location with the same content might succeed.
    #[must_use]
    pub const fn try_other_location(self) -> bool {
        matches!(self, Self::Io | Self::Corrupt)
    }
}

/// Why a generator produced no response for a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum GeneratorFailure {
    #[error("the preview worker exceeded its time limit")]
    TimedOut,
    #[error("the preview worker stopped unexpectedly")]
    Crashed,
    #[error("the preview worker could not be started")]
    Unavailable,
    #[error("the preview worker broke the protocol")]
    Protocol,
}

/// Produces previews for one request at a time per call; implementations
/// bound their own concurrency. The production implementation supervises
/// isolated worker processes.
pub trait PreviewGenerator: Send + Sync {
    fn generate(&self, request: &PreviewRequest) -> Result<PreviewResult, GeneratorFailure>;

    /// Convert a cached JPEG preview to WebP.
    fn transcode(&self, _request: &TranscodeRequest) -> Result<PreviewResult, GeneratorFailure> {
        Err(GeneratorFailure::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EncodedImage, GeneratedPreview, PREVIEW_GENERATOR_VERSION, PreviewFormat, PreviewOrigin,
        PreviewRequest, PreviewResponse, PreviewResult, RawMetadata, TranscodeRequest,
        WorkerRequest,
    };
    use crate::{MediaKind, PathKey};

    #[test]
    fn protocol_messages_round_trip_as_single_json_lines() {
        let request = PreviewRequest {
            id: 7,
            source: PathKey::from_bytes(b"/photos/a.tif".to_vec()),
            kind: MediaKind::Processed,
            preview_output: PathKey::from_bytes(b"/cache/tmp/p".to_vec()),
            thumbnail_output: PathKey::from_bytes(b"/cache/tmp/t".to_vec()),
        };
        let line = serde_json::to_string(&request).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(
            serde_json::from_str::<PreviewRequest>(&line).unwrap(),
            request
        );

        let image = EncodedImage {
            width: 1536,
            height: 1024,
            byte_length: 1,
            sha256: "00".repeat(32),
        };
        let response = PreviewResponse {
            id: 7,
            result: PreviewResult::Generated(Box::new(GeneratedPreview {
                generator_version: PREVIEW_GENERATOR_VERSION.to_owned(),
                origin: PreviewOrigin::Embedded,
                preview: image.clone(),
                thumbnail: image,
                metadata: RawMetadata::default(),
            })),
        };
        let line = serde_json::to_string(&response).unwrap();
        assert!(line.contains("\"generated\""));
        assert_eq!(
            serde_json::from_str::<PreviewResponse>(&line).unwrap(),
            response
        );
        assert!(serde_json::from_str::<PreviewRequest>(r#"{"id":1,"extra":true}"#).is_err());
        // Requests from before ADR 0034 carry no kind and mean RAW.
        let mut value = serde_json::to_value(&request).unwrap();
        value.as_object_mut().unwrap().remove("kind");
        let legacy: PreviewRequest = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.kind, MediaKind::Raw);
    }

    #[test]
    fn worker_lines_are_told_apart_by_their_fields() {
        let key = |value: &str| PathKey::from_bytes(value.as_bytes().to_vec());
        let generate = WorkerRequest::Generate(PreviewRequest {
            id: 1,
            source: key("/a.cr3"),
            kind: MediaKind::Raw,
            preview_output: key("/p"),
            thumbnail_output: key("/t"),
        });
        let transcode = WorkerRequest::Transcode(TranscodeRequest {
            id: 2,
            preview_input: key("/p.jpg"),
            thumbnail_input: key("/t.jpg"),
            preview_output: key("/p.webp"),
            thumbnail_output: key("/t.webp"),
        });
        for request in [generate, transcode] {
            let line = serde_json::to_string(&request).unwrap();
            assert_eq!(
                serde_json::from_str::<WorkerRequest>(&line).unwrap(),
                request
            );
        }
        assert!(serde_json::from_str::<WorkerRequest>(r#"{"id":1}"#).is_err());
        assert_eq!(
            PreviewFormat::of_path("a/b.thumb.webp"),
            Some(PreviewFormat::Webp)
        );
        assert_eq!(PreviewFormat::of_path("a/b.jpg"), Some(PreviewFormat::Jpeg));
        assert_eq!(PreviewFormat::of_path("a/b.png"), None);
    }
}
