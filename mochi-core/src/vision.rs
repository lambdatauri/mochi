//! Protocol between the vision supervisor and the isolated ONNX Runtime
//! worker (implementation plan §6.7, ADR 0029). One JSON object per line in
//! each direction.

use serde::{Deserialize, Serialize};

use crate::PathKey;

/// Bump whenever embeddings for the same preview and model could change, so
/// stored embeddings are recomputed under a new key. Version 1 reproduces
/// open_clip's SigLIP 2 transform: the whole preview squashed to the model's
/// square input with a Catmull-Rom (PIL bicubic) filter, then each channel
/// mapped from 0–255 to −1–1.
pub const VISION_PREPROCESS_VERSION: u32 = 1;

/// Side of the square image the scene model reads.
pub const VISION_IMAGE_SIZE: u32 = 256;

/// Length of one image embedding.
pub const VISION_EMBEDDING_DIMS: usize = 768;

/// The scene model: SigLIP 2 ViT-B/16 at 256 pixels, Google's Apache-2.0
/// weights as onnx-community's single-precision ONNX export at a pinned
/// revision. It reproduces open_clip's `webli` embeddings, on which the
/// cutoffs were measured (ADR 0029). Part of every stored embedding's key.
pub const SCENE_MODEL_IDENTITY: &str = "onnx-community/siglip2-base-patch16-256-ONNX@d1114256522a37ffa257a0a58017348ab0058db2:onnx/vision_model.onnx";

/// Embed one cached preview. The input is read-only; the worker writes
/// nothing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbedRequest {
    pub id: u64,
    pub preview: PathKey,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbedResponse {
    pub id: u64,
    pub result: EmbedResult,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbedResult {
    /// The L2-normalized image embedding, [`VISION_EMBEDDING_DIMS`] long.
    Embedded(Vec<f32>),
    Failed(VisionFailure),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionFailure {
    pub kind: VisionErrorKind,
    /// Never contains a path; safe to persist and show.
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionErrorKind {
    /// The preview could not be read.
    Io,
    /// The preview is not an image the worker can decode.
    UnreadableImage,
    /// ONNX Runtime or the model could not be loaded; every request fails
    /// until the worker is started with a working setup.
    RuntimeUnavailable,
    /// The model ran but failed, or returned an unexpected shape.
    Inference,
    /// The request itself is invalid.
    InvalidRequest,
}

impl VisionErrorKind {
    /// Whether a fresh preview of the same asset might succeed.
    #[must_use]
    pub const fn regenerate_preview(self) -> bool {
        matches!(self, Self::Io | Self::UnreadableImage)
    }
}

/// Why the supervisor got no response for a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum VisionWorkerFailure {
    #[error("the vision worker exceeded its time limit")]
    TimedOut,
    #[error("the vision worker stopped unexpectedly")]
    Crashed,
    #[error("the vision worker could not be started")]
    Unavailable,
    #[error("the vision worker broke the protocol")]
    Protocol,
}

/// Embeds one preview per call; implementations bound their own
/// concurrency. The production implementation supervises an isolated
/// worker process.
pub trait VisionEmbedder: Send + Sync {
    fn embed(&self, request: &EmbedRequest) -> Result<EmbedResult, VisionWorkerFailure>;
}

#[cfg(test)]
mod tests {
    use super::{EmbedRequest, EmbedResponse, EmbedResult, VisionErrorKind, VisionFailure};
    use crate::PathKey;

    #[test]
    fn requests_round_trip_with_hex_paths() {
        let request = EmbedRequest {
            id: 7,
            preview: PathKey::from_bytes(b"/cache/a.webp".to_vec()),
        };
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(line, r#"{"id":7,"preview":"2f63616368652f612e77656270"}"#);
        assert_eq!(
            serde_json::from_str::<EmbedRequest>(&line).unwrap(),
            request
        );
    }

    #[test]
    fn unknown_request_fields_are_rejected() {
        assert!(
            serde_json::from_str::<EmbedRequest>(r#"{"id":1,"preview":"00","extra":1}"#).is_err()
        );
    }

    #[test]
    fn responses_round_trip() {
        for result in [
            EmbedResult::Embedded(vec![0.5, -0.25]),
            EmbedResult::Failed(VisionFailure {
                kind: VisionErrorKind::RuntimeUnavailable,
                message: "ONNX Runtime could not be loaded".to_owned(),
            }),
        ] {
            let response = EmbedResponse { id: 3, result };
            let line = serde_json::to_string(&response).unwrap();
            assert_eq!(
                serde_json::from_str::<EmbedResponse>(&line).unwrap(),
                response
            );
        }
    }

    #[test]
    fn only_preview_problems_suggest_a_new_preview() {
        assert!(VisionErrorKind::Io.regenerate_preview());
        assert!(VisionErrorKind::UnreadableImage.regenerate_preview());
        assert!(!VisionErrorKind::Inference.regenerate_preview());
        assert!(!VisionErrorKind::RuntimeUnavailable.regenerate_preview());
    }
}
