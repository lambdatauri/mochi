//! Animal detection and BioCLIP naming, isolated from the request protocol.
use std::path::Path;

use image::RgbImage;
use mochi_core::animals::{SpeciesTable, animal_tags, broad_names, species_curation};
use mochi_core::vision::{
    ANIMAL_BOX_MIN, AnimalDetection, MAX_ANIMALS_PER_IMAGE, SpeciesGuess, VisionFailure,
};
use ort::{environment::Environment, session::Session, value::Tensor};

use crate::model::{LoadError, inference, open_session};
use crate::preprocess;

/// Detect and name animals in an already decoded preview.
pub trait AnimalDetector {
    fn detect(&mut self, image: &RgbImage) -> Result<Vec<AnimalDetection>, VisionFailure>;
}

/// CPU sessions and the pinned species table.
pub struct AnimalModels {
    detector: Session,
    classifier: Session,
    table: SpeciesTable,
    _environment: Environment,
}

impl AnimalModels {
    pub fn load(
        runtime: &Path,
        detector: &Path,
        classifier: &Path,
        names: &Path,
        vectors: &Path,
        threads: usize,
    ) -> Result<Self, LoadError> {
        let environment = ort::init_from(runtime)
            .map_err(|_| LoadError::Runtime)?
            .build()
            .map_err(|_| LoadError::Runtime)?;
        let detector = open_session(&environment, detector, threads).ok_or(LoadError::Detector)?;
        let classifier =
            open_session(&environment, classifier, threads).ok_or(LoadError::Classifier)?;
        let names = std::fs::read_to_string(names).map_err(|_| LoadError::SpeciesTable)?;
        let vectors = std::fs::read(vectors).map_err(|_| LoadError::SpeciesTable)?;
        let table = SpeciesTable::parse(&names, &vectors)
            .map_err(|_| LoadError::SpeciesTable)?
            .curated(species_curation());
        if table.dims() != 768 || table.is_empty() {
            return Err(LoadError::SpeciesTable);
        }
        Ok(Self {
            detector,
            classifier,
            table,
            _environment: environment,
        })
    }
}

fn unexpected() -> VisionFailure {
    inference("the animal model returned an unexpected output")
}

/// Validate before selecting, so malformed output never reaches crops or sorting.
fn select_boxes(
    labels: &[i64],
    boxes: &[f32],
    scores: &[f32],
) -> Result<Vec<([f32; 4], f32)>, VisionFailure> {
    if labels.len() != 300
        || boxes.len() != 1200
        || scores.len() != 300
        || boxes.iter().chain(scores).any(|v| !v.is_finite())
    {
        return Err(unexpected());
    }
    let mut selected: Vec<_> = labels
        .iter()
        .zip(boxes.chunks_exact(4))
        .zip(scores)
        .filter(|((label, _), score)| **label == 0 && **score >= ANIMAL_BOX_MIN)
        .map(|((_, bbox), score)| ([bbox[0], bbox[1], bbox[2], bbox[3]], *score))
        .collect();
    selected.sort_by(|a, b| b.1.total_cmp(&a.1));
    selected.truncate(MAX_ANIMALS_PER_IMAGE);
    Ok(selected)
}

impl AnimalDetector for AnimalModels {
    fn detect(&mut self, image: &RgbImage) -> Result<Vec<AnimalDetection>, VisionFailure> {
        let pixels = preprocess::detector_pixels(image).map_err(|_| unexpected())?;
        let input =
            Tensor::from_array(([1_usize, 3, 640, 640], pixels)).map_err(|_| unexpected())?;
        let sizes = Tensor::from_array((
            [1_usize, 2],
            vec![i64::from(image.width()), i64::from(image.height())],
        ))
        .map_err(|_| unexpected())?;
        let outputs = self
            .detector
            .run(ort::inputs!["images" => input, "orig_target_sizes" => sizes])
            .map_err(|_| inference("the animal detector failed"))?;
        let (ls, labels) = outputs
            .get("labels")
            .ok_or_else(unexpected)?
            .try_extract_tensor::<i64>()
            .map_err(|_| unexpected())?;
        let (bs, boxes) = outputs
            .get("boxes")
            .ok_or_else(unexpected)?
            .try_extract_tensor::<f32>()
            .map_err(|_| unexpected())?;
        let (ss, scores) = outputs
            .get("scores")
            .ok_or_else(unexpected)?
            .try_extract_tensor::<f32>()
            .map_err(|_| unexpected())?;
        if ls.as_ref() != [1, 300] || bs.as_ref() != [1, 300, 4] || ss.as_ref() != [1, 300] {
            return Err(unexpected());
        }
        let selected = select_boxes(labels, boxes, scores)?;
        let mut detections = Vec::new();
        for (bbox, confidence) in selected {
            let Some(pixels) =
                preprocess::classifier_pixels(image, bbox).map_err(|_| unexpected())?
            else {
                continue;
            };
            let input =
                Tensor::from_array(([1_usize, 3, 224, 224], pixels)).map_err(|_| unexpected())?;
            let outputs = self
                .classifier
                .run(ort::inputs!["pixels" => input])
                .map_err(|_| inference("the animal classifier failed"))?;
            let (shape, embedding) = outputs
                .get("embedding")
                .ok_or_else(unexpected)?
                .try_extract_tensor::<f32>()
                .map_err(|_| unexpected())?;
            if shape.as_ref() != [1, 768]
                || embedding.len() != 768
                || embedding.iter().any(|v| !v.is_finite())
            {
                return Err(unexpected());
            }
            let probs = self.table.probabilities(embedding).ok_or_else(unexpected)?;
            let mut order: Vec<_> = (0..probs.len()).collect();
            order.sort_by(|&a, &b| probs[b].total_cmp(&probs[a]));
            let species = order
                .into_iter()
                .take(3)
                .map(|i| SpeciesGuess {
                    binomial: self.table.taxon(i).binomial(),
                    common_name: self.table.taxon(i).common_name.clone(),
                    probability: probs[i],
                })
                .collect();
            let scales = [image.width(), image.height(), image.width(), image.height()];
            detections.push(AnimalDetection {
                bbox: std::array::from_fn(|i| (bbox[i] / scales[i] as f32).clamp(0.0, 1.0)),
                confidence,
                species,
                tags: animal_tags(&self.table, broad_names(), &probs),
            });
        }
        Ok(detections)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_filters_sorts_and_caps_without_nms() {
        let mut labels = vec![0; 300];
        let mut scores = vec![0.1; 300];
        for (i, score) in scores.iter_mut().enumerate().take(20) {
            *score = 0.5 + i as f32 / 100.0;
        }
        labels[19] = 1;
        let selected = select_boxes(&labels, &vec![1.0; 1200], &scores).unwrap();
        assert_eq!(selected.len(), 10);
        assert_eq!(selected[0].1, scores[18]);
        assert!(selected.windows(2).all(|w| w[0].1 >= w[1].1));
        scores[0] = f32::NAN;
        assert!(select_boxes(&labels, &vec![1.0; 1200], &scores).is_err());
        assert!(select_boxes(&[], &[], &[]).is_err());
    }
}
