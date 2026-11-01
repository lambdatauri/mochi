//! The image encoder behind a small trait, so the request loop can be tested
//! without ONNX Runtime.

use std::path::Path;

use mochi_core::vision::{
    VISION_EMBEDDING_DIMS, VISION_IMAGE_SIZE, VisionErrorKind, VisionFailure,
};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;

/// Input and output names of onnx-community's export of the image encoder
/// (`onnx/vision_model.onnx`). Its pooled output is not normalized.
const INPUT: &str = "pixel_values";
const OUTPUT: &str = "pooler_output";

/// Embeds one preprocessed image.
pub trait Embedder {
    /// `pixels` is planar RGB from [`crate::preprocess::pixels`]. Returns an
    /// L2-normalized embedding of [`VISION_EMBEDDING_DIMS`] values.
    fn embed(&mut self, pixels: Vec<f32>) -> Result<Vec<f32>, VisionFailure>;
}

/// Why the runtime or model could not be loaded. Messages carry no paths.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("ONNX Runtime could not be loaded")]
    Runtime,
    #[error("the scene model could not be loaded")]
    Model,
    #[error("the animal detector could not be loaded")]
    Detector,
    #[error("the animal classifier could not be loaded")]
    Classifier,
    #[error("the species table could not be loaded")]
    SpeciesTable,
}

/// The SigLIP 2 image encoder in ONNX Runtime on the CPU.
pub struct OnnxEmbedder {
    session: Session,
    // Sessions are created from the environment; keep it alive with them.
    _environment: Environment,
}

impl OnnxEmbedder {
    /// Load ONNX Runtime from `runtime` (the shared library) and the model
    /// from `model`, running inference on `threads` CPU threads.
    pub fn load(runtime: &Path, model: &Path, threads: usize) -> Result<Self, LoadError> {
        let environment = ort::init_from(runtime)
            .map_err(|_| LoadError::Runtime)?
            .build()
            .map_err(|_| LoadError::Runtime)?;
        let session = open_session(&environment, model, threads).ok_or(LoadError::Model)?;
        Ok(Self {
            session,
            _environment: environment,
        })
    }
}

/// Each builder step has its own error type; none of their messages are
/// passed on, because they can name the model's path.
pub(crate) fn open_session(
    environment: &Environment,
    model: &Path,
    threads: usize,
) -> Option<Session> {
    let builder = Session::builder(environment).ok()?;
    let builder = builder.with_intra_threads(threads.max(1)).ok()?;
    let mut builder = builder.with_inter_threads(1).ok()?;
    builder.commit_from_file(model).ok()
}

impl Embedder for OnnxEmbedder {
    fn embed(&mut self, pixels: Vec<f32>) -> Result<Vec<f32>, VisionFailure> {
        let side = VISION_IMAGE_SIZE as usize;
        let input = Tensor::from_array(([1_usize, 3, side, side], pixels))
            .map_err(|_| inference("the image could not be passed to the model"))?;
        let outputs = self
            .session
            .run(ort::inputs![INPUT => input])
            .map_err(|_| inference("the scene model failed"))?;
        let (_, values) = outputs[OUTPUT]
            .try_extract_tensor::<f32>()
            .map_err(|_| inference("the scene model returned an unexpected output"))?;
        normalized(values)
    }
}

pub(crate) fn inference(message: &str) -> VisionFailure {
    VisionFailure {
        kind: VisionErrorKind::Inference,
        message: message.to_owned(),
    }
}

/// Check the embedding's length and scale it to unit length, as open_clip
/// does; the exported model returns the pooled output unscaled.
fn normalized(values: &[f32]) -> Result<Vec<f32>, VisionFailure> {
    if values.len() != VISION_EMBEDDING_DIMS || values.iter().any(|value| !value.is_finite()) {
        return Err(inference("the scene model returned an unexpected output"));
    }
    let norm = values.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm == 0.0 {
        return Err(inference("the scene model returned an empty embedding"));
    }
    Ok(values.iter().map(|value| value / norm).collect())
}

#[cfg(test)]
mod tests {
    use mochi_core::vision::{VISION_EMBEDDING_DIMS, VisionErrorKind};

    use super::normalized;

    #[test]
    fn embeddings_are_scaled_to_unit_length() {
        let values = vec![2.0; VISION_EMBEDDING_DIMS];
        let unit = normalized(&values).unwrap();
        let norm = unit.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
    }

    #[test]
    fn wrong_lengths_and_non_finite_values_are_inference_failures() {
        for values in [
            vec![1.0; VISION_EMBEDDING_DIMS - 1],
            vec![0.0; VISION_EMBEDDING_DIMS],
            {
                let mut v = vec![1.0; VISION_EMBEDDING_DIMS];
                v[3] = f32::NAN;
                v
            },
        ] {
            assert_eq!(
                normalized(&values).unwrap_err().kind,
                VisionErrorKind::Inference
            );
        }
    }
}
