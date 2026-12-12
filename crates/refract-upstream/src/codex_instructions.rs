use refract_ir::Protocol;
use serde_json::{Map, Value, json};

const GPT_5_5: &str = include_str!("codex_prompts/gpt-5.5.txt");
const GPT_6_ASTRA: &str = include_str!("codex_prompts/gpt-6-astra.txt");
const GPT_6_2: &str = include_str!("codex_prompts/gpt-6.2-sol.txt");
const SPARK_IMAGE_LIMIT: &str = "The current gpt-5.3-codex-spark model does not support image input, generation, editing, or image generation tools. For image requests, explain the model limitation and suggest switching to a different Codex model that supports images.";
const EFFORT_SUFFIXES: &[&str] = &[
    "none",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "openai-compact",
];

fn default_instructions(model: &str) -> &'static str {
    let model = model
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let model = model.replace('_', "-");
    let model = model
        .split(|ch: char| ch.is_whitespace() || ch == '-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let model = match model.strip_prefix("gpt5") {
        Some(suffix) => format!("gpt-5{suffix}"),
        None => model,
    };

    let instructions = match model.as_str() {
        model if matches_model_alias(model, "gpt-6.3-astra") => {
            include_str!("codex_prompts/gpt-6.3-astra.txt")
        }
        model
            if matches_model_alias(model, "gpt-6.2-sol")
                || matches_model_alias(model, "gpt-6.2-astra") =>
        {
            GPT_6_2
        }
        model if matches_model_alias(model, "gpt-6.1-sol") => {
            include_str!("codex_prompts/gpt-6.1-sol.txt")
        }
        model if matches_model_alias(model, "gpt-6.1-terra") => GPT_6_ASTRA,
        model if matches_model_alias(model, "gpt-6-sol") => {
            include_str!("codex_prompts/gpt-6-sol.txt")
        }
        model if matches_model_alias(model, "gpt-6-luna") => {
            include_str!("codex_prompts/gpt-6-luna.txt")
        }
        "gpt-6" | "gpt-6-astra" => GPT_6_ASTRA,
        model if model.starts_with("gpt-6-astra-") => GPT_6_ASTRA,
        model if model.contains("codex") => include_str!("codex_prompts/gpt-5-codex.txt"),
        model if model.starts_with("gpt-5.6") => include_str!("codex_prompts/gpt-5.6.txt"),
        model if model.starts_with("gpt-5.2") => include_str!("codex_prompts/gpt-5.2.txt"),
        model if model.starts_with("gpt-5.1") => include_str!("codex_prompts/gpt-5.1.txt"),
        _ => GPT_5_5,
    };
    instructions.trim()
}

fn matches_model_alias(model: &str, base: &str) -> bool {
    if model == base {
        return true;
    }
    let Some(suffix) = model
        .strip_prefix(base)
        .and_then(|suffix| suffix.strip_prefix('-'))
    else {
        return false;
    };
    if EFFORT_SUFFIXES.contains(&suffix) {
        return suffix != "minimal" || !matches!(base, "gpt-6-sol" | "gpt-6-luna");
    }
    base == "gpt-6.3-astra"
        && suffix.len() == 10
        && suffix.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 4 | 7) {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
}

/// Apply the Codex Responses instruction policy according to the original API protocol.
pub fn apply_codex_instructions(body: &mut Map<String, Value>, ingress: Protocol) -> bool {
    let native_responses = ingress == Protocol::OpenAiResponses;
    let instructions = body.get("instructions").and_then(Value::as_str);
    let mut changed = false;
    if native_responses && instructions.is_none_or(|text| text.trim().is_empty()) {
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let instructions = default_instructions(model);
        body.insert("instructions".into(), Value::String(instructions.into()));
        changed = true;
    }

    // Direct Responses callers can supply system messages in addition to top-level instructions.
    // Codex expects that text in instructions and JSON object mode also needs it in the input.
    let json_object = body
        .get("text")
        .and_then(|text| text.pointer("/format/type"))
        .and_then(Value::as_str)
        .is_some_and(|format| format.trim().eq_ignore_ascii_case("json_object"));
    // The Chat codec has already put its system messages in instructions.
    let chat_json_instructions = (ingress == Protocol::OpenAiChat && json_object)
        .then(|| body["instructions"].as_str())
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let mut system = Vec::new();
    if let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) {
        input.retain_mut(|item| {
            if item.get("role").and_then(Value::as_str) != Some("system") {
                return true;
            }
            changed = true;
            let content = &item["content"];
            let (text, lossless) = match content {
                Value::String(text) => (text.trim().to_owned(), true),
                Value::Array(parts) => {
                    let mut lossless = true;
                    let mut text = String::new();
                    for part in parts {
                        match (part["type"].as_str(), part["text"].as_str()) {
                            (Some("input_text" | "output_text" | "text"), Some(value)) => {
                                text.push_str(value);
                            }
                            _ => lossless = false,
                        }
                    }
                    (text.trim().to_owned(), lossless)
                }
                _ => (String::new(), false),
            };
            if !text.is_empty() {
                system.push(text);
            }
            if lossless && !json_object {
                return false;
            }
            item["role"] = Value::String("developer".into());
            true
        });
        if let Some(text) = chat_json_instructions {
            input.insert(
                0,
                json!({
                    "role": "developer",
                    "content": [{"type": "input_text", "text": text}],
                }),
            );
            changed = true;
        }
    }
    let instructions = body.get("instructions").and_then(Value::as_str);
    if !system.is_empty() {
        if let Some(text) = instructions.filter(|text| !text.trim().is_empty()) {
            system.push(text.to_owned());
        }
        body.insert("instructions".into(), Value::String(system.join("\n\n")));
    } else if instructions.is_none() {
        body.insert("instructions".into(), Value::String(String::new()));
        changed = true;
    }

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let model = model
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if matches_model_alias(&model, "gpt-5.3-codex-spark") {
        let instructions = body["instructions"].as_str().unwrap_or_default();
        if !instructions.contains(SPARK_IMAGE_LIMIT) {
            let instructions = if instructions.trim().is_empty() {
                SPARK_IMAGE_LIMIT.to_owned()
            } else {
                format!("{}\n\n{SPARK_IMAGE_LIMIT}", instructions.trim_end())
            };
            body.insert("instructions".into(), Value::String(instructions));
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_responses_fills_empty_instructions_with_mapped_model_template() {
        let template = include_str!("codex_prompts/gpt-6.2-sol.txt").trim();
        for instructions in [Value::Null, json!(""), json!(" \n"), json!(false)] {
            let mut body = json!({
                "model": "openai/GPT-6.2_SOL-high",
                "instructions": instructions,
                "input": [{"role": "user", "content": "sample"}],
            });
            assert!(apply_codex_instructions(
                body.as_object_mut().unwrap(),
                Protocol::OpenAiResponses
            ));
            assert_eq!(body["instructions"], template);
            assert_eq!(body["input"][0]["role"], "user");
        }
        assert_eq!(default_instructions("unknown"), GPT_5_5.trim());
        assert_eq!(
            default_instructions("gpt-6.3-astra-2026-12-10"),
            include_str!("codex_prompts/gpt-6.3-astra.txt").trim(),
        );
    }

    #[test]
    fn compatibility_requests_get_empty_instructions_and_keep_supplied_text() {
        for ingress in [Protocol::OpenAiChat, Protocol::AnthropicMessages] {
            let mut body = json!({"model": "gpt-6.2-sol"});
            assert!(apply_codex_instructions(
                body.as_object_mut().unwrap(),
                ingress
            ));
            assert_eq!(body["instructions"], "");
            body["instructions"] = json!("Caller guidance");
            assert!(!apply_codex_instructions(
                body.as_object_mut().unwrap(),
                ingress
            ));
            assert_eq!(body["instructions"], "Caller guidance");
        }
    }

    #[test]
    fn responses_preserves_explicit_instructions_and_promotes_system_text() {
        let mut body = json!({
            "model": "gpt-6.2-sol", "instructions": "Caller guidance",
            "input": [
                {"role": "system", "content": "Use JSON"},
                {"role": "user", "content": "sample"},
            ],
        });
        let mut json_body = body.clone();
        json_body["text"] = json!({"format": {"type": "json_object"}});
        apply_codex_instructions(body.as_object_mut().unwrap(), Protocol::OpenAiResponses);
        assert_eq!(body["instructions"], "Use JSON\n\nCaller guidance");
        assert_eq!(
            body["input"],
            json!([{"role": "user", "content": "sample"}])
        );
        apply_codex_instructions(
            json_body.as_object_mut().unwrap(),
            Protocol::OpenAiResponses,
        );
        assert_eq!(json_body["instructions"], body["instructions"]);
        assert_eq!(json_body["input"][0]["role"], "developer");
    }
}
