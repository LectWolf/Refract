use refract_codec::openai_responses::developer_message;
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

/// Add the model's Codex baseline for fingerprint samples.
pub fn apply_codex_instructions(body: &mut Map<String, Value>) -> bool {
    let mut changed = body.get("input").is_none_or(|value| !value.is_array());
    let Some(mut input) = take_input(body) else {
        return false;
    };
    changed |= normalize_system_roles(&mut input);

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let caller = body
        .get("instructions")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let codex_client = body
        .get("client_metadata")
        .and_then(|metadata| metadata.get("x-codex-installation-id"))
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty());
    let continuation = is_continuation(body);
    let lite = caller.is_none() && is_lite_request(body, &input);
    let baseline = default_instructions(model);
    let mut prompt = None;
    if let Some(caller) = caller {
        if codex_client || first_line(&caller) == first_line(baseline) || continuation {
            prompt = Some(caller);
        } else {
            input.insert(0, developer_message(&caller));
            changed = true;
            prompt = Some(baseline.to_owned());
        }
    } else if !continuation && !lite && !has_codex_prompt(body, &input, baseline, codex_client) {
        prompt = Some(baseline.to_owned());
    }

    if !continuation && is_spark(model) {
        append_spark_limit(prompt.get_or_insert_with(String::new));
    }

    if let Some(prompt) = prompt {
        if instructions_after_input(model) {
            input.insert(0, developer_message(&prompt));
            body.remove("instructions");
            changed = true;
        } else if body.get("instructions").and_then(Value::as_str) != Some(&prompt) {
            body.insert("instructions".into(), json!(prompt));
            changed = true;
        }
    }
    body.insert("input".into(), Value::Array(input));
    changed
}

/// Normalize live traffic without adding prompt text.
pub(crate) fn prepare_codex_instructions(body: &mut Map<String, Value>) -> bool {
    let mut changed = normalize_codex_input(body);
    if move_responses_instructions(body) {
        return true;
    }
    let input = body
        .get("input")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if body.get("instructions").is_none_or(Value::is_null)
        && !is_continuation(body)
        && !is_lite_request(body, input)
    {
        // Keep the OAuth compatibility field present without adding prompt content.
        body.insert("instructions".into(), json!(""));
        changed = true;
    }
    changed
}

fn is_continuation(body: &Map<String, Value>) -> bool {
    body.get("previous_response_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
}

fn is_lite_request(body: &Map<String, Value>, input: &[Value]) -> bool {
    body.get("reasoning")
        .and_then(|reasoning| reasoning.get("context"))
        .is_some_and(|context| context == "all_turns")
        || input.iter().any(|item| item["type"] == "additional_tools")
}

fn normalize_codex_input(body: &mut Map<String, Value>) -> bool {
    let Some(input) = body.get_mut("input") else {
        return false;
    };
    if let Some(items) = input.as_array_mut() {
        return normalize_system_roles(items);
    }
    if let Some(text) = input.as_str() {
        *input = Value::Array(vec![user_message(text)]);
        return true;
    }
    false
}

fn normalize_system_roles(input: &mut [Value]) -> bool {
    let mut changed = false;
    for item in input {
        if item.get("role").is_some_and(|role| role == "system")
            && item.get("type").is_none_or(|kind| kind == "message")
        {
            item["role"] = json!("developer");
            changed = true;
        }
    }
    changed
}

fn user_message(text: &str) -> Value {
    json!({"type":"message", "role":"user", "content":[{"type":"input_text", "text":text}]})
}

/// GPT-6.2 and later can cache instructions as the first developer input item.
pub(crate) fn move_responses_instructions(body: &mut Map<String, Value>) -> bool {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !instructions_after_input(model) {
        return false;
    }
    let Some(text) = body
        .get("instructions")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
    else {
        return false;
    };
    let Some(mut input) = take_input(body) else {
        return false;
    };
    input.insert(0, developer_message(&text));
    body.remove("instructions");
    body.insert("input".into(), Value::Array(input));
    true
}

fn take_input(body: &mut Map<String, Value>) -> Option<Vec<Value>> {
    match body.remove("input") {
        Some(Value::Array(items)) => Some(items),
        Some(Value::String(text)) => Some(vec![user_message(&text)]),
        None | Some(Value::Null) => Some(Vec::new()),
        Some(input) => {
            body.insert("input".into(), input);
            None
        }
    }
}

fn instructions_after_input(model: &str) -> bool {
    let model = model
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let Some(version) = model
        .strip_prefix("gpt-")
        .and_then(|suffix| suffix.split('-').next())
    else {
        return false;
    };
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    matches!(
        (major.parse::<u32>(), minor.parse::<u32>()),
        (Ok(7..), Ok(_)) | (Ok(6), Ok(2..))
    )
}

fn first_line(text: &str) -> &str {
    text.trim().split('\n').next().unwrap_or_default()
}

fn has_codex_prompt(
    body: &Map<String, Value>,
    input: &[Value],
    baseline: &str,
    codex_client: bool,
) -> bool {
    let thread_namespace = body
        .get("client_metadata")
        .and_then(|meta| meta.get("thread_id"))
        .and_then(Value::as_str)
        .filter(|thread| !thread.is_empty())
        .map(|thread| uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, thread.as_bytes()));
    input
        .iter()
        .filter(|item| {
            item.get("type")
                .is_none_or(|kind| kind != "additional_tools")
        })
        .take_while(|item| item.get("role").is_some_and(|role| role == "developer"))
        .any(|item| {
            let content = &item["content"];
            let text = content.as_str().or_else(|| {
                let parts = content.as_array()?;
                let [part] = parts.as_slice() else {
                    return None;
                };
                part["text"].as_str()
            });
            let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
                return false;
            };
            if first_line(text) == first_line(baseline) {
                return true;
            }
            codex_client
                && (item
                    .pointer("/internal_chat_message_metadata_passthrough/content_item_kinds")
                    .and_then(Value::as_array)
                    .is_some_and(|kinds| {
                        kinds.iter().any(|kind| kind == "model.base_instructions")
                    })
                    || thread_namespace.is_some_and(|namespace| {
                        let id = uuid::Uuid::new_v5(&namespace, text.as_bytes());
                        item["id"]
                            .as_str()
                            .is_some_and(|actual| actual == format!("msg_{id}"))
                    }))
        })
}

fn is_spark(model: &str) -> bool {
    let model = model
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches_model_alias(&model, "gpt-5.3-codex-spark")
}

fn append_spark_limit(prompt: &mut String) {
    if !prompt.contains(SPARK_IMAGE_LIMIT) {
        prompt.truncate(prompt.trim_end().len());
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(SPARK_IMAGE_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_models_put_base_instructions_before_the_conversation() {
        for model in ["gpt-6.2-sol", "openai/gpt-6.3-astra", "gpt-7"] {
            let mut body = json!({
                "model": model, "instructions": "",
                "input": [{"role":"user","content":"example"}],
            });
            assert!(apply_codex_instructions(body.as_object_mut().unwrap()));
            assert!(body.get("instructions").is_none());
            assert_eq!(
                body["input"][0],
                developer_message(default_instructions(model))
            );
            assert_eq!(body["input"][1]["role"], "user");
        }
        let mut older = json!({"model": "gpt-5.5", "input": "example"});
        assert!(apply_codex_instructions(older.as_object_mut().unwrap()));
        assert_eq!(older["instructions"], default_instructions("gpt-5.5"));
        assert_eq!(older["input"][0]["role"], "user");
    }

    #[test]
    fn caller_and_turn_instructions_keep_their_own_positions() {
        let mut body = json!({
            "model": "gpt-6.2-sol", "instructions": "Caller guidance",
            "input": [{"role":"user","content":"request"},{"role":"assistant","content":"reply"},
                      {"role":"system","content":"Update for this turn"}],
        });
        apply_codex_instructions(body.as_object_mut().unwrap());
        assert!(body.get("instructions").is_none());
        assert_eq!(
            body["input"][0],
            developer_message(default_instructions("gpt-6.2-sol"))
        );
        assert_eq!(body["input"][1], developer_message("Caller guidance"));
        assert_eq!(
            body["input"][4],
            json!({"role":"developer","content":"Update for this turn"})
        );

        let mut native = json!({
            "model":"gpt-6.2-sol","instructions":"Original Codex guidance",
            "client_metadata":{"x-codex-installation-id":"test"},
            "input":[{"role":"user","content":"sample"}],
        });
        apply_codex_instructions(native.as_object_mut().unwrap());
        assert_eq!(native["input"].as_array().unwrap().len(), 2);
        assert_eq!(
            native["input"][0],
            developer_message("Original Codex guidance")
        );
    }

    #[test]
    fn skips_existing_codex_prefix_lite_and_stored_continuations() {
        let mut prefixed = json!({
            "model":"gpt-6.3-astra",
            "input":[developer_message(default_instructions("gpt-6.3-astra")), {"role":"user","content":"example"}],
        });
        let orig = prefixed.clone();
        assert!(!apply_codex_instructions(prefixed.as_object_mut().unwrap()));
        assert_eq!(prefixed, orig);

        let mut marked = json!({
            "model":"gpt-6.3-astra", "client_metadata":{"x-codex-installation-id":"test"},
            "input":[{"role":"developer","content":"Custom base","internal_chat_message_metadata_passthrough":{
                "content_item_kinds":["model.base_instructions"]
            }},{"role":"user","content":"example"}],
        });
        assert!(!apply_codex_instructions(marked.as_object_mut().unwrap()));

        let mut lite = json!({
            "model":"gpt-6.3-astra",
            "input":[{"type":"additional_tools"},{"role":"developer","content":"Custom base"}],
        });
        assert!(!apply_codex_instructions(lite.as_object_mut().unwrap()));

        let mut continuation = json!({
            "model":"gpt-6.3-astra","previous_response_id":"resp_example",
            "input":[{"role":"user","content":"example"}],
        });
        assert!(!apply_codex_instructions(
            continuation.as_object_mut().unwrap()
        ));
    }
}
