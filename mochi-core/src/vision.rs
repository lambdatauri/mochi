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

/// The animal pack's files: the detector, the BioCLIP 2 image encoder, and
/// the species table, as one published release (ADR 0029). Part of every
/// stored detection's key.
pub const ANIMAL_MODEL_IDENTITY: &str = "lambdatauri/mochi-models@animal-pack-v1";

/// Bump whenever detections for the same preview and files could change.
/// Version 1: the preview squashed to 640×640 (bilinear, antialiased) with
/// values in 0–1 for the detector; each animal box with confidence of at
/// least [`ANIMAL_BOX_MIN`], grown by 10% of its size on every side and
/// clamped to the image, squashed to 224×224 (bilinear, antialiased) and
/// normalised with the CLIP mean and deviation for BioCLIP 2, as pybioclip
/// does.
/// Version 2: the same transforms, with the species table curated
/// ([`crate::animals::SPECIES_CURATION_VERSION`] 1) before naming.
pub const ANIMAL_PREPROCESS_VERSION: u32 = 2;

/// Side of the square image the animal detector reads.
pub const DETECTOR_IMAGE_SIZE: u32 = 640;

/// Side of the square crop BioCLIP 2 reads.
pub const CLASSIFIER_IMAGE_SIZE: u32 = 224;

/// Lowest detector confidence for an animal box to be named (plan §6.7).
pub const ANIMAL_BOX_MIN: f32 = 0.5;

/// Most animals named in one image, most confident first.
pub const MAX_ANIMALS_PER_IMAGE: usize = 10;

/// Find and name the animals in one cached preview.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectRequest {
    pub id: u64,
    pub preview: PathKey,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectResponse {
    pub id: u64,
    pub result: DetectResult,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectResult {
    /// Every animal box of at least [`ANIMAL_BOX_MIN`], most confident
    /// first, at most [`MAX_ANIMALS_PER_IMAGE`]. Empty when none was found.
    Detected(Vec<AnimalDetection>),
    Failed(VisionFailure),
}

/// One animal: where it is and what it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalDetection {
    /// Left, top, right, bottom as fractions of the preview's width and
    /// height, so the box applies to any rendition of the image.
    pub bbox: [f32; 4],
    /// The detector's confidence.
    pub confidence: f32,
    /// The most likely species, most likely first, at most three.
    pub species: Vec<SpeciesGuess>,
    /// Tags from `mochi_core::animals::animal_tags`, most specific first.
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesGuess {
    /// Genus and species epithet, such as "Branta canadensis".
    pub binomial: String,
    /// The common name, when the table has one.
    pub common_name: Option<String>,
    pub probability: f32,
}

/// Detects and names animals in one preview per call; the production
/// implementation supervises an isolated worker process.
pub trait AnimalDetector: Send + Sync {
    fn detect(&self, request: &DetectRequest) -> Result<DetectResult, VisionWorkerFailure>;
}

#[cfg(test)]
mod tests {
    use super::{
        AnimalDetection, DetectRequest, DetectResponse, DetectResult, EmbedRequest, EmbedResponse,
        EmbedResult, SpeciesGuess, VisionErrorKind, VisionFailure,
    };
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
    fn detections_round_trip() {
        let response = DetectResponse {
            id: 9,
            result: DetectResult::Detected(vec![AnimalDetection {
                bbox: [0.1, 0.2, 0.6, 0.9],
                confidence: 0.92,
                species: vec![SpeciesGuess {
                    binomial: "Felis catus".to_owned(),
                    common_name: Some("Cat".to_owned()),
                    probability: 0.5,
                }],
                tags: vec!["cat".to_owned(), "mammal".to_owned()],
            }]),
        };
        let line = serde_json::to_string(&response).unwrap();
        assert_eq!(
            serde_json::from_str::<DetectResponse>(&line).unwrap(),
            response
        );
        let request = DetectRequest {
            id: 1,
            preview: PathKey::from_bytes(b"/a.webp".to_vec()),
        };
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<DetectRequest>(&line).unwrap(),
            request
        );
    }

    #[test]
    fn only_preview_problems_suggest_a_new_preview() {
        assert!(VisionErrorKind::Io.regenerate_preview());
        assert!(VisionErrorKind::UnreadableImage.regenerate_preview());
        assert!(!VisionErrorKind::Inference.regenerate_preview());
        assert!(!VisionErrorKind::RuntimeUnavailable.regenerate_preview());
    }
}
