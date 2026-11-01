//! The scene pack's concept set (implementation plan §6.7, ADR 0029): which
//! tags an image embedding earns. Prompt vectors come from the SigLIP 2
//! text encoder (`scripts/export_scene_concepts.py`), so tags need no text
//! model at run time. Cutoffs are the owner-labelled ones recorded in
//! ADR 0029.

use std::sync::OnceLock;

use crate::vision::VISION_EMBEDDING_DIMS;

/// Bump when a prompt, cutoff, or rule changes, so projections are rebuilt.
pub const SCENE_CONCEPT_SET_VERSION: u32 = 1;

/// The scene model's learned logit scale (already exponentiated) and bias:
/// a prompt's probability is `sigmoid(scale · cosine + bias)`.
pub const LOGIT_SCALE: f32 = 112.901_18;
pub const LOGIT_BIAS: f32 = -16.771_803;

/// Prompts in the row order of `scene/prompts-v1.f32`.
pub const PROMPTS: [&str; 18] = [
    "a photo of the milky way.",
    "a photo of the moon.",
    "a photo of a waterfall.",
    "a photo of a lake.",
    "a photo of fireworks.",
    "a photo of a city skyline at night.",
    "a photo of construction cranes.",
    "a photo of a baseball game.",
    "a photo of a bird.",
    "a photo of a mammal.",
    "a photo of the northern lights.",
    "a photo of a green aurora.",
    "a photo of a red aurora.",
    "a photo of a total solar eclipse with the corona.",
    "a photo of a crescent moon.",
    "a photo of a full moon.",
    "a photo of the sun.",
    "a photo of the moon behind clouds.",
];

static PROMPT_VECTORS: &[u8] = include_bytes!("scene/prompts-v1.f32");

/// How a concept's score is computed from the image embedding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Score {
    /// The prompt's own probability.
    Probability { prompt: usize },
    /// The prompt's softmax share against look-alike prompts, so that, for
    /// example, a crescent moon does not pass for a solar eclipse.
    ShareAgainst {
        prompt: usize,
        look_alikes: &'static [usize],
    },
}

/// One tag of the concept set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Concept {
    pub tag: &'static str,
    pub score: Score,
    /// The tag is added when the score reaches this value.
    pub cutoff: f32,
    /// Only tagged when this other concept's tag is also present.
    pub requires: Option<&'static str>,
}

const fn probability(tag: &'static str, prompt: usize, cutoff: f32) -> Concept {
    Concept {
        tag,
        score: Score::Probability { prompt },
        cutoff,
        requires: None,
    }
}

/// The first concept set: eleven scene tags and three aurora tags, with
/// precision-first cutoffs (estimated precision at least 0.90).
pub const CONCEPTS: [Concept; 14] = [
    probability("milky way", 0, 0.060_53),
    probability("moon", 1, 0.310_46),
    probability("waterfall", 2, 0.062_97),
    probability("lake", 3, 0.025_77),
    probability("fireworks", 4, 0.012_25),
    probability("city skyline at night", 5, 0.022_85),
    probability("construction cranes", 6, 0.002_52),
    probability("baseball", 7, 0.001_67),
    probability("bird", 8, 0.000_28),
    probability("mammal", 9, 0.017_18),
    probability("aurora", 10, 0.021),
    Concept {
        requires: Some("aurora"),
        ..probability("green aurora", 11, 0.036)
    },
    Concept {
        requires: Some("aurora"),
        ..probability("red aurora", 12, 0.16)
    },
    Concept {
        tag: "solar eclipse",
        score: Score::ShareAgainst {
            prompt: 13,
            look_alikes: &[14, 15, 16, 17],
        },
        cutoff: 0.373_22,
        requires: None,
    },
];

/// Prompts of the animal pack's trigger, in the row order of
/// `scene/animal-trigger-v1.f32`.
pub const ANIMAL_TRIGGER_PROMPTS: [&str; 23] = [
    "a photo of an animal.",
    "a photo of a bird.",
    "a photo of a mammal.",
    "a photo of a dog.",
    "a photo of a cat.",
    "a photo of a deer.",
    "a photo of a horse.",
    "a photo of a cow.",
    "a photo of a squirrel.",
    "a photo of a bear.",
    "a photo of a monkey.",
    "a photo of a snake.",
    "a photo of a lizard.",
    "a photo of a turtle.",
    "a photo of a frog.",
    "a photo of an insect.",
    "a photo of a butterfly.",
    "a photo of a spider.",
    "a photo of a fish.",
    "a photo of a duck.",
    "a photo of a wild animal.",
    "a photo of a zoo animal.",
    "a photo of a pet.",
];

/// An image goes to the animal detector when any trigger prompt's
/// probability reaches this. Recall-oriented, unlike the tag cutoffs: on
/// the owner's library it selects about 5% of images and 98% of those the
/// detector confirmed as animals (ADR 0029).
pub const ANIMAL_TRIGGER_MIN: f32 = 0.005;

static TRIGGER_VECTORS: &[u8] = include_bytes!("scene/animal-trigger-v1.f32");

/// Whether the animal pack should look at an image, from its scene
/// embedding.
#[must_use]
pub fn animal_candidate(embedding: &[f32]) -> bool {
    if embedding.len() != VISION_EMBEDDING_DIMS {
        return false;
    }
    TRIGGER_VECTORS
        .chunks_exact(VISION_EMBEDDING_DIMS * 4)
        .any(|row| {
            let cosine: f32 = row
                .chunks_exact(4)
                .zip(embedding)
                .map(|(bytes, value)| {
                    f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) * value
                })
                .sum();
            let probability = 1.0 / (1.0 + (-(LOGIT_SCALE * cosine + LOGIT_BIAS)).exp());
            probability >= ANIMAL_TRIGGER_MIN
        })
}

fn prompt_vectors() -> &'static [Vec<f32>] {
    static VECTORS: OnceLock<Vec<Vec<f32>>> = OnceLock::new();
    VECTORS.get_or_init(|| {
        PROMPT_VECTORS
            .chunks_exact(VISION_EMBEDDING_DIMS * 4)
            .map(|row| {
                row.chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    .collect()
            })
            .collect()
    })
}

fn logit(embedding: &[f32], prompt: usize) -> f32 {
    let vector = &prompt_vectors()[prompt];
    let cosine: f32 = vector.iter().zip(embedding).map(|(a, b)| a * b).sum();
    LOGIT_SCALE * cosine
}

/// A concept's score for an L2-normalized image embedding.
#[must_use]
pub fn score(embedding: &[f32], concept: &Concept) -> f32 {
    match concept.score {
        Score::Probability { prompt } => {
            1.0 / (1.0 + (-(logit(embedding, prompt) + LOGIT_BIAS)).exp())
        }
        Score::ShareAgainst {
            prompt,
            look_alikes,
        } => {
            let own = logit(embedding, prompt);
            let others: Vec<f32> = look_alikes.iter().map(|&p| logit(embedding, p)).collect();
            let top = others.iter().copied().fold(own, f32::max);
            let own = (own - top).exp();
            own / (own + others.iter().map(|value| (value - top).exp()).sum::<f32>())
        }
    }
}

/// The scene tags an embedding earns, in concept-set order. Embeddings of
/// the wrong length earn none.
#[must_use]
pub fn scene_tags(embedding: &[f32]) -> Vec<&'static str> {
    if embedding.len() != VISION_EMBEDDING_DIMS {
        return Vec::new();
    }
    let passed: Vec<&'static str> = CONCEPTS
        .iter()
        .filter(|concept| score(embedding, concept) >= concept.cutoff)
        .map(|concept| concept.tag)
        .collect();
    CONCEPTS
        .iter()
        .filter(|concept| passed.contains(&concept.tag))
        .filter(|concept| concept.requires.is_none_or(|tag| passed.contains(&tag)))
        .map(|concept| concept.tag)
        .collect()
}

/// Every tag the concept set can add.
#[must_use]
pub fn possible_tags() -> Vec<&'static str> {
    CONCEPTS.iter().map(|concept| concept.tag).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ANIMAL_TRIGGER_PROMPTS, CONCEPTS, PROMPTS, Score, TRIGGER_VECTORS, animal_candidate,
        prompt_vectors, scene_tags, score,
    };
    use crate::vision::VISION_EMBEDDING_DIMS;

    fn fixture(name: &str) -> Vec<f32> {
        let reference: serde_json::Value = serde_json::from_str(include_str!(
            "../../mochi-vision-worker/tests/fixtures/reference.json"
        ))
        .unwrap();
        reference["embeddings"][name]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_f64().unwrap() as f32)
            .collect()
    }

    #[test]
    fn every_prompt_has_a_unit_vector() {
        let vectors = prompt_vectors();
        assert_eq!(vectors.len(), PROMPTS.len());
        for vector in vectors {
            assert_eq!(vector.len(), VISION_EMBEDDING_DIMS);
            let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn concepts_point_at_existing_prompts_and_tags() {
        for concept in CONCEPTS {
            let prompts = match concept.score {
                Score::Probability { prompt } => vec![prompt],
                Score::ShareAgainst {
                    prompt,
                    look_alikes,
                } => std::iter::once(prompt)
                    .chain(look_alikes.iter().copied())
                    .collect(),
            };
            assert!(
                prompts.iter().all(|&p| p < PROMPTS.len()),
                "{}",
                concept.tag
            );
            if let Some(required) = concept.requires {
                assert!(CONCEPTS.iter().any(|other| other.tag == required));
            }
        }
    }

    /// Probabilities from Python with the same vectors, for the worker's
    /// fixture embeddings (chelsea: a cat; rocket: a launch).
    #[test]
    fn scores_match_the_python_reference() {
        let expected = [
            ("chelsea", "mammal", 0.000_461_438),
            ("chelsea", "bird", 3.547_45e-5),
            ("rocket", "moon", 0.000_115_863),
            ("rocket", "milky way", 0.000_102_99),
            ("rocket", "solar eclipse", 0.004_241_32),
            ("chelsea", "solar eclipse", 0.001_334_62),
        ];
        for (image, tag, want) in expected {
            let concept = CONCEPTS.iter().find(|c| c.tag == tag).unwrap();
            let got = score(&fixture(image), concept);
            assert!(
                (got - want).abs() <= want * 1e-3,
                "{image} {tag}: {got} vs {want}"
            );
        }
    }

    #[test]
    fn colour_tags_need_the_aurora_tag() {
        let concept = |tag: &str| CONCEPTS.iter().find(|c| c.tag == tag).unwrap();
        assert_eq!(concept("green aurora").requires, Some("aurora"));
        assert_eq!(concept("red aurora").requires, Some("aurora"));
        assert!(scene_tags(&fixture("rocket")).is_empty());
        assert!(scene_tags(&fixture("chelsea")).is_empty());
    }

    #[test]
    fn wrong_lengths_earn_no_tags() {
        assert!(scene_tags(&[1.0; 3]).is_empty());
        assert!(!animal_candidate(&[1.0; 3]));
    }

    /// Python with the same vectors: chelsea (a cat) scores 0.140 on "a
    /// photo of a cat."; the others stay below 0.0001.
    #[test]
    fn only_the_cat_reaches_the_animal_detector() {
        assert_eq!(
            ANIMAL_TRIGGER_PROMPTS.len() * VISION_EMBEDDING_DIMS * 4,
            TRIGGER_VECTORS.len()
        );
        assert!(animal_candidate(&fixture("chelsea")));
        for image in ["astronaut", "rocket", "coffee"] {
            assert!(!animal_candidate(&fixture(image)), "{image}");
        }
    }
}
