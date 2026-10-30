//! Yes/no questions for analysis plugins (ADR 0025): one request per image,
//! and the probability of `true` for each question read from the token
//! log-probabilities where its JSON value starts.
//!
//! The prompt and request match the experiment that measured the cutoffs;
//! a fixture test keeps the aurora prompt byte-identical.

use mochi_core::plugins::{QuestionSet, Scores};
use serde_json::Value;

use crate::analysis::{SEED, TEMPERATURE, media_type};

/// Alternatives read at each answer position.
const TOP_LOGPROBS: u32 = 10;

#[must_use]
pub fn prompt(set: &QuestionSet) -> String {
    let questions = set
        .questions
        .iter()
        .map(|question| format!("{}: {}", question.key, question.text))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{} {} Return only JSON with these fields. {questions}",
        set.lead, set.rules
    )
}

fn text(value: &str) -> String {
    serde_json::to_string(value).expect("strings serialize")
}

/// The JSON schema with properties in question order. `llama-server`
/// generates fields in schema order, and each probability depends on the
/// answers before it, so the order is written out rather than left to a map.
fn schema(set: &QuestionSet) -> String {
    let properties = set
        .questions
        .iter()
        .map(|question| format!("{}:{{\"type\":\"boolean\"}}", text(question.key)))
        .collect::<Vec<_>>()
        .join(",");
    let required = set
        .questions
        .iter()
        .map(|question| text(question.key))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"type\":\"object\",\"properties\":{{{properties}}},\"required\":[{required}],\
         \"additionalProperties\":false}}"
    )
}

/// The OpenAI-compatible chat request, as JSON text.
#[must_use]
pub fn request_body(image_bytes: &[u8], model_alias: &str, set: &QuestionSet) -> String {
    use base64::Engine;
    let image = base64::engine::general_purpose::STANDARD.encode(image_bytes);
    let url = format!("data:{};base64,{image}", media_type(image_bytes));
    let max_tokens = 32 + 12 * set.questions.len();
    format!(
        "{{\"model\":{model},\"messages\":[\
         {{\"role\":\"system\",\"content\":\"Return only JSON. Do not include reasoning.\"}},\
         {{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":{prompt}}},\
         {{\"type\":\"image_url\",\"image_url\":{{\"url\":{url}}}}}]}}],\
         \"response_format\":{{\"type\":\"json_object\",\"schema\":{schema}}},\
         \"temperature\":{TEMPERATURE},\"seed\":{SEED},\"max_tokens\":{max_tokens},\
         \"chat_template_kwargs\":{{\"enable_thinking\":false}},\"stream\":false,\
         \"logprobs\":true,\"top_logprobs\":{TOP_LOGPROBS}}}",
        model = text(model_alias),
        prompt = text(&prompt(set)),
        url = text(&url),
        schema = schema(set),
    )
}

/// The key of a JSON field whose value starts next, when `text` ends with
/// `"key":` and optional whitespace.
fn pending_key(text: &str) -> Option<&str> {
    let before = text
        .trim_end()
        .strip_suffix(':')?
        .trim_end()
        .strip_suffix('"')?;
    let start = before.rfind('"')?;
    let key = &before[start + 1..];
    (!key.is_empty() && key.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(key)
}

/// The probability of `true` for every question, from a chat completion
/// requested with log-probabilities, or `None` when any question is missing.
#[must_use]
pub fn probabilities(response: &Value, set: &QuestionSet) -> Option<Scores> {
    let steps = response["choices"][0]["logprobs"]["content"].as_array()?;
    let mut text = String::new();
    let mut scores = Scores::new();
    for step in steps {
        let token = step["token"].as_str()?;
        let first = token.trim().chars().next();
        if let Some(key) = pending_key(&text)
            && matches!(first, Some('t' | 'f'))
        {
            let (mut yes, mut no) = (0.0_f64, 0.0_f64);
            for alternative in step["top_logprobs"].as_array().into_iter().flatten() {
                let (Some(token), Some(logprob)) = (
                    alternative["token"].as_str(),
                    alternative["logprob"].as_f64(),
                ) else {
                    continue;
                };
                match token.trim().chars().next() {
                    Some('t') => yes += logprob.exp(),
                    Some('f') => no += logprob.exp(),
                    _ => {}
                }
            }
            let probability = if yes + no > 0.0 {
                yes / (yes + no)
            } else if first == Some('t') {
                1.0
            } else {
                0.0
            };
            scores.insert(key.to_owned(), probability);
        }
        text.push_str(token);
    }
    if set
        .questions
        .iter()
        .all(|question| scores.contains_key(question.key))
    {
        scores.retain(|key, _| set.questions.iter().any(|question| question.key == key));
        Some(scores)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::plugins::{AURORA, PluginKind, QuestionSet};
    use serde_json::{Value, json};

    use super::{pending_key, probabilities, prompt, request_body};

    fn aurora() -> &'static QuestionSet {
        match &AURORA.kind {
            PluginKind::Questions(set) => set,
            PluginKind::MoonPhase => unreachable!(),
        }
    }

    #[test]
    fn aurora_prompt_matches_the_experiment() {
        let frozen = include_str!("../tests/fixtures/prompt-mochi-aurora-v1.txt");
        assert_eq!(prompt(aurora()), frozen);
    }

    #[test]
    fn request_keeps_question_order_and_asks_for_logprobs() {
        let body = request_body(b"\x89PNG\r\n\x1a\n", "mochi", aurora());
        let keys: Vec<&str> = aurora().questions.iter().map(|q| q.key).collect();
        let properties = body.split("\"properties\":{").nth(1).unwrap();
        let mut last = 0;
        for key in &keys {
            let at = properties.find(&format!("\"{key}\":")).unwrap();
            assert!(at >= last, "{key} out of order");
            last = at;
        }
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["logprobs"], true);
        assert_eq!(value["top_logprobs"], 10);
        assert_eq!(value["max_tokens"], 32 + 12 * 10);
        assert_eq!(value["temperature"], 0.1);
        assert_eq!(value["seed"], 1234);
        assert_eq!(value["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(value["response_format"]["schema"]["required"], json!(keys));
        assert_eq!(value["messages"][1]["content"][0]["text"], prompt(aurora()));
        assert!(
            value["messages"][1]["content"][1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
    }

    #[test]
    fn keys_are_found_where_a_value_starts() {
        assert_eq!(pending_key("{\"aurora\":"), Some("aurora"));
        assert_eq!(pending_key("{\"aurora\": true, \"red\" : "), Some("red"));
        assert_eq!(pending_key("{\"aurora\": true"), None);
        assert_eq!(pending_key("{\"a b\":"), None);
    }

    fn step(token: &str, alternatives: &[(&str, f64)]) -> Value {
        json!({
            "token": token,
            "top_logprobs": alternatives
                .iter()
                .map(|(t, p)| json!({"token": t, "logprob": p.ln()}))
                .collect::<Vec<_>>(),
        })
    }

    #[test]
    fn probabilities_come_from_true_and_false_alternatives() {
        let set = aurora();
        let mut steps = vec![step("{", &[])];
        for (index, question) in set.questions.iter().enumerate() {
            let separator = if index == 0 { "\"" } else { ",\"" };
            steps.push(step(&format!("{separator}{}\":", question.key), &[]));
            steps.push(match question.key {
                "red" => step(" true", &[(" true", 0.3), (" false", 0.6), ("x", 0.1)]),
                "green" => step("true", &[("true", 0.9)]),
                _ => step("false", &[("false", 0.8), ("true", 0.2)]),
            });
        }
        steps.push(step("}", &[]));
        let response = json!({"choices": [{"logprobs": {"content": steps}}]});
        let scores = probabilities(&response, set).unwrap();
        assert_eq!(scores.len(), 10);
        assert!((scores["red"] - 1.0 / 3.0).abs() < 1e-9);
        assert!((scores["green"] - 1.0).abs() < 1e-9);
        assert!((scores["aurora"] - 0.2).abs() < 1e-9);
    }

    #[test]
    fn missing_answers_or_logprobs_are_malformed() {
        let set = aurora();
        let partial = json!({"choices": [{"logprobs": {"content": [
            step("{\"aurora\":", &[]),
            step("true", &[("true", 0.9)]),
            step("}", &[]),
        ]}}]});
        assert!(probabilities(&partial, set).is_none());
        assert!(probabilities(&json!({"choices": [{}]}), set).is_none());
    }
}
