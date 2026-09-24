//! Protocol between the preview supervisor and the isolated LibRaw worker
//! (implementation plan §5.1). One JSON object per line in each direction.

use serde::{Deserialize, Serialize};

use crate::PathKey;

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
pub const PREVIEW_JPEG_QUALITY: u8 = 85;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub id: u64,
    /// The original RAW, opened read-only.
    pub source: PathKey,
    /// Temporary files the worker creates; they must not exist yet. The
    /// supervisor verifies them and moves them into the cache.
    pub preview_output: PathKey,
    pub thumbnail_output: PathKey,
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
    Failed(PreviewFailure),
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
}

#[cfg(test)]
mod tests {
    use super::{
        EncodedImage, GeneratedPreview, PREVIEW_GENERATOR_VERSION, PreviewOrigin, PreviewRequest,
        PreviewResponse, PreviewResult, RawMetadata,
    };
    use crate::PathKey;

    #[test]
    fn protocol_messages_round_trip_as_single_json_lines() {
        let request = PreviewRequest {
            id: 7,
            source: PathKey::from_bytes(b"/photos/a.cr3".to_vec()),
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
    }
}
