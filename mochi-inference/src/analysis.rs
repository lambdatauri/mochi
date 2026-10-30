//! The `loupe-photo-v3` analysis contract (implementation plan §6.4).
//!
//! The prompt, schema, and normalization are a port of the frozen gate
//! harness (`scripts/feasibility_gate.py`); a fixture test keeps the prompt
//! byte-identical to what the gate measured.

use serde_json::{Value, json};

pub const PROMPT_VERSION: &str = "loupe-photo-v3";
pub const MIN_TAGS: usize = 5;
pub const MAX_TAGS: usize = 12;
pub const MAX_CATEGORIES: usize = 3;
pub const TEMPERATURE: f64 = 0.1;
pub const MAX_OUTPUT_TOKENS: u32 = 256;
pub const SEED: u64 = 1234;

/// Controlled categories and the one-line meaning the model is given.
pub const CATEGORIES: [(&str, &str); 16] = [
    ("people", "people are a main subject"),
    ("animals", "animals are a main subject"),
    (
        "nature",
        "natural scenery or plants; the sky counts only as the main subject",
    ),
    (
        "landscape",
        "a wide outdoor view of land, water, or terrain",
    ),
    (
        "architecture",
        "buildings or structures, including cityscapes",
    ),
    (
        "interiors",
        "indoor rooms and spaces only, never an outdoor view",
    ),
    ("street", "everyday life in a public street"),
    (
        "travel",
        "tourism, such as landmarks, luggage, or transport hubs",
    ),
    ("events", "a gathering, ceremony, concert, or party"),
    ("sports", "athletic activity"),
    ("food", "food or drink as a main subject"),
    ("product", "an object photographed as a product"),
    (
        "vehicles",
        "cars, boats, aircraft, or other vehicles as a main subject",
    ),
    (
        "art-abstract",
        "abstract patterns, light trails, or artwork",
    ),
    (
        "documents",
        "text, paper, screens, or signs as a main subject",
    ),
    ("other", "only when no other category applies"),
];

/// A validated, normalized analysis ready to store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Analysis {
    pub description: String,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
}

#[must_use]
pub fn prompt() -> String {
    let categories = CATEGORIES
        .iter()
        .map(|(name, meaning)| format!("{name} = {meaning}"))
        .collect::<Vec<_>>()
        .join("; ");
    format!(
        "Describe the photograph in one or two objective sentences. Return only JSON with \
         description, tags, and categories. Tags: {MIN_TAGS} to {MAX_TAGS} lowercase searchable \
         tags, each naming one distinct thing, quality, or scene visible in the photograph; never \
         repeat a concept with small wording changes, and never tag objects, people, equipment, \
         or seasons that are not visible. Name a species, celestial object, or season only when \
         it is unmistakable. Categories: 1 to {MAX_CATEGORIES} IDs that clearly apply, chosen \
         from: {categories}. Never combine other with another category. Do not speculate about \
         identity, location, or unseen events."
    )
}

#[must_use]
pub fn schema() -> Value {
    let mut names: Vec<&str> = CATEGORIES.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    json!({
        "type": "object",
        "properties": {
            "description": {"type": "string"},
            "tags": {
                "type": "array",
                "items": {"type": "string"},
                "minItems": MIN_TAGS,
                "maxItems": MAX_TAGS,
            },
            "categories": {
                "type": "array",
                "items": {"type": "string", "enum": names},
                "minItems": 1,
                "maxItems": MAX_CATEGORIES,
            },
        },
        "required": ["description", "tags", "categories"],
        "additionalProperties": false,
    })
}

/// The media type of an image `llama-server` can read: PNG by its
/// signature, otherwise JPEG. WebP previews are decoded to PNG first
/// because the runtime's image loader cannot read WebP (ADR 0011).
pub(crate) fn media_type(image: &[u8]) -> &'static str {
    if image.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// The OpenAI-compatible chat request for one preview, JPEG or PNG.
#[must_use]
pub fn request_body(image_bytes: &[u8], model_alias: &str) -> Value {
    use base64::Engine;
    let media_type = media_type(image_bytes);
    let image = base64::engine::general_purpose::STANDARD.encode(image_bytes);
    json!({
        "model": model_alias,
        "messages": [
            {"role": "system", "content": "Return only JSON. Do not include reasoning."},
            {"role": "user", "content": [
                {"type": "text", "text": prompt()},
                {"type": "image_url", "image_url": {"url": format!("data:{media_type};base64,{image}")}},
            ]},
        ],
        "response_format": {"type": "json_object", "schema": schema()},
        "temperature": TEMPERATURE,
        "seed": SEED,
        "max_tokens": MAX_OUTPUT_TOKENS,
        "chat_template_kwargs": {"enable_thinking": false},
        "stream": false,
    })
}

/// Validate and normalize model output. Errors describe the problem without
/// echoing the model's text.
pub fn normalize(content: &str) -> Result<Analysis, Vec<String>> {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(content) else {
        return Err(vec!["response is not a JSON object".to_owned()]);
    };
    let keys: Vec<&str> = object.keys().map(String::as_str).collect();
    let mut expected = ["categories", "description", "tags"];
    expected.sort_unstable();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    if sorted != expected {
        return Err(vec![
            "response must contain exactly description, tags, categories".to_owned(),
        ]);
    }
    let mut errors = Vec::new();
    let description = match object.get("description").and_then(Value::as_str) {
        Some(text) if !text.trim().is_empty() => text.trim().to_owned(),
        _ => {
            errors.push("description is empty or not a string".to_owned());
            String::new()
        }
    };
    let tags = match object.get("tags").and_then(Value::as_array) {
        Some(values)
            if values
                .iter()
                .all(|value| value.as_str().is_some_and(|text| !text.trim().is_empty())) =>
        {
            let mut seen = Vec::new();
            for value in values {
                let tag = value
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase()
                    .replace('_', " ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !tag.is_empty() && !seen.contains(&tag) {
                    seen.push(tag);
                }
            }
            if !(MIN_TAGS..=MAX_TAGS).contains(&seen.len()) {
                errors.push(format!(
                    "normalized tag count is outside {MIN_TAGS}..{MAX_TAGS}"
                ));
            }
            seen
        }
        _ => {
            errors.push("tags must be a list of non-empty strings".to_owned());
            Vec::new()
        }
    };
    let known = |name: &str| CATEGORIES.iter().any(|(category, _)| *category == name);
    let categories = match object.get("categories").and_then(Value::as_array) {
        Some(values) if values.iter().all(|value| value.as_str().is_some_and(known)) => {
            let mut unique: Vec<String> = Vec::new();
            for value in values {
                let name = value.as_str().unwrap_or_default().to_owned();
                if !unique.contains(&name) {
                    unique.push(name);
                }
            }
            // `other` means "nothing else applies".
            if unique.len() > 1 {
                unique.retain(|name| name != "other");
            }
            if !(1..=MAX_CATEGORIES).contains(&unique.len()) {
                errors.push(format!("category count is outside 1..{MAX_CATEGORIES}"));
            }
            unique
        }
        _ => {
            errors.push("categories contain unknown IDs or are not a list".to_owned());
            Vec::new()
        }
    };
    if errors.is_empty() {
        Ok(Analysis {
            description,
            tags,
            categories,
        })
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{normalize, prompt, request_body, schema};

    #[test]
    fn prompt_matches_the_frozen_gate_prompt() {
        let frozen = include_str!("../tests/fixtures/prompt-loupe-photo-v3.txt");
        assert_eq!(prompt(), frozen);
    }

    #[test]
    fn request_carries_schema_image_and_settings() {
        let body = request_body(b"\xff\xd8\xff", "mochi");
        assert_eq!(body["temperature"], 0.1);
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["seed"], 1234);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(body["response_format"]["schema"], schema());
        assert_eq!(schema()["properties"]["tags"]["maxItems"], 12);
        let url = body["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert_eq!(url, "data:image/jpeg;base64,/9j/");
        let png = request_body(b"\x89PNG\r\n\x1a\n", "mochi");
        let url = png["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn normalization_matches_the_gate_rules() {
        let content = json!({
            "description": "  Stars over mountains. ",
            "tags": ["Mountain_Range", "mountain range", "night  sky", "stars", "valley", "peaks"],
            "categories": ["nature", "other", "nature"],
        })
        .to_string();
        let analysis = normalize(&content).unwrap();
        assert_eq!(analysis.description, "Stars over mountains.");
        assert_eq!(
            analysis.tags,
            ["mountain range", "night sky", "stars", "valley", "peaks"]
        );
        assert_eq!(analysis.categories, ["nature"]);

        let only_other = json!({
            "description": "x", "tags": ["a", "b", "c", "d", "e"], "categories": ["other"],
        });
        assert_eq!(
            normalize(&only_other.to_string()).unwrap().categories,
            ["other"]
        );
    }

    #[test]
    fn malformed_output_is_rejected_without_echoing_it() {
        assert!(normalize("not json").is_err());
        assert!(normalize("[]").is_err());
        let extra = json!({"description": "x", "tags": [], "categories": [], "secret": "y"});
        assert!(normalize(&extra.to_string()).is_err());
        let bad = json!({
            "description": " ", "tags": vec!["a"; 13], "categories": ["zzz-private"],
        });
        let errors = normalize(&bad.to_string()).unwrap_err();
        assert_eq!(errors.len(), 3);
        assert!(errors.iter().all(|error| !error.contains("zzz-private")));
        let too_many = json!({
            "description": "x",
            "tags": (0..13).map(|i| format!("t{i}")).collect::<Vec<_>>(),
            "categories": ["nature"],
        });
        assert!(normalize(&too_many.to_string()).is_err());
    }
}
