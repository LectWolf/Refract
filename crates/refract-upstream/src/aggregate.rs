use std::collections::BTreeMap;

use bytes::Bytes;
use refract_codec::sse::{SseEvent, SseParser};
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use serde_json::{Value, json};

fn incomplete() -> CanonicalError {
    CanonicalError::new(ErrorKind::StreamInterrupted, 502, "上游流未返回完整的响应")
}

fn append(value: &mut Value, fragment: &str) {
    if let Value::String(text) = value {
        text.push_str(fragment);
    } else {
        *value = Value::String(fragment.into());
    }
}

fn merge_chat_choice(choice: &mut Value, chunk: &Value) -> Result<(), CanonicalError> {
    if !chunk["finish_reason"].is_null() {
        choice["finish_reason"] = chunk["finish_reason"].clone();
    }
    let message = &mut choice["message"];
    let Some(delta) = chunk["delta"].as_object() else {
        return Ok(());
    };
    for (key, value) in delta {
        match key.as_str() {
            "tool_calls" => {
                let Some(parts) = value.as_array() else {
                    continue;
                };
                if message["tool_calls"].is_null() {
                    message["tool_calls"] = json!([]);
                }
                let tools = message["tool_calls"]
                    .as_array_mut()
                    .ok_or_else(incomplete)?;
                for part in parts {
                    let idx = part["index"].as_u64().unwrap_or(0) as usize;
                    if idx == tools.len() {
                        tools.push(json!({"type":"function","function":{}}));
                    }
                    let tool = tools.get_mut(idx).ok_or_else(incomplete)?;
                    for field in ["id", "type"] {
                        if !part[field].is_null() {
                            tool[field] = part[field].clone();
                        }
                    }
                    for field in ["name", "arguments"] {
                        if let Some(fragment) = part["function"][field].as_str() {
                            append(&mut tool["function"][field], fragment);
                        }
                    }
                }
            }
            "content" | "reasoning" | "reasoning_content" | "refusal" => {
                if let Some(fragment) = value.as_str() {
                    append(&mut message[key], fragment);
                }
            }
            "function_call" => {
                for field in ["name", "arguments"] {
                    if let Some(fragment) = value[field].as_str() {
                        append(&mut message[key][field], fragment);
                    }
                }
            }
            _ if !value.is_null() => message[key] = value.clone(),
            _ => {}
        }
    }
    Ok(())
}

fn merge_gemini_frame(
    output: &mut Value,
    candidates: &mut BTreeMap<u64, Value>,
    frame: &Value,
) -> Result<(), CanonicalError> {
    for (key, value) in frame.as_object().ok_or_else(incomplete)? {
        if key != "candidates" {
            output[key] = value.clone();
        }
    }
    for chunk in frame["candidates"].as_array().into_iter().flatten() {
        let index = chunk["index"].as_u64().unwrap_or(0);
        let candidate = candidates.entry(index).or_insert_with(|| {
            json!({
                "index":index, "content":{"role":"model","parts":[]}
            })
        });
        for (key, value) in chunk.as_object().ok_or_else(incomplete)? {
            if key != "content" {
                candidate[key] = value.clone();
            }
        }
        let parts = candidate["content"]["parts"]
            .as_array_mut()
            .ok_or_else(incomplete)?;
        for part in chunk["content"]["parts"].as_array().into_iter().flatten() {
            if let Some(text) = part["text"].as_str()
                && let Some(last) = parts.last_mut()
                && last["text"].is_string()
                && last["thought"] == part["thought"]
                && last["thoughtSignature"].is_null()
                && part["thoughtSignature"].is_null()
            {
                append(&mut last["text"], text);
            } else {
                parts.push(part.clone());
            }
        }
    }
    Ok(())
}

// Keep wire metadata, finish reasons, tool IDs and the final usage-only chunk.
pub(super) fn aggregate(raw: &[u8], protocol: Protocol) -> Result<Bytes, CanonicalError> {
    if protocol == Protocol::OpenAiResponses {
        return crate::driver::extract_completed_response_from_sse(raw).ok_or_else(incomplete);
    }
    let mut parser = SseParser::new();
    let mut output = json!({});
    let mut choices = BTreeMap::new();
    let mut blocks = BTreeMap::new();
    let mut done = false;
    for event in parser.feed(raw).into_iter().chain(parser.finish()) {
        let SseEvent::Frame(frame) = event else {
            continue;
        };
        if frame.data.trim() == "[DONE]" {
            done = true;
            continue;
        }
        if frame.data.trim().is_empty() || frame.event.as_deref() == Some("ping") {
            continue;
        }
        let value: Value = serde_json::from_str(&frame.data).map_err(|_| incomplete())?;
        if let Some(error) = refract_codec::parse_json_error_payload(&value) {
            return Err(error);
        }
        if protocol == Protocol::OpenAiChat {
            for field in [
                "id",
                "created",
                "model",
                "service_tier",
                "system_fingerprint",
                "usage",
            ] {
                if !value[field].is_null() {
                    output[field] = value[field].clone();
                }
            }
            for chunk in value["choices"].as_array().into_iter().flatten() {
                let index = chunk["index"].as_u64().unwrap_or(0);
                let choice = choices.entry(index).or_insert_with(|| json!({
                    "index":index,"message":{"role":"assistant","content":null},"finish_reason":null
                }));
                merge_chat_choice(choice, chunk)?;
            }
        } else if protocol == Protocol::GeminiGenAi {
            merge_gemini_frame(&mut output, &mut choices, &value)?;
        } else if protocol == Protocol::AnthropicMessages {
            let index = value["index"].as_u64().unwrap_or(0);
            match value["type"]
                .as_str()
                .or(frame.event.as_deref())
                .unwrap_or_default()
            {
                "message_start" if value["message"].is_object() => {
                    output = value["message"].clone()
                }
                "content_block_start" => {
                    if !value["content_block"].is_object() {
                        return Err(incomplete());
                    }
                    blocks.insert(index, value["content_block"].clone());
                }
                "content_block_delta" => {
                    let block = blocks.get_mut(&index).ok_or_else(incomplete)?;
                    for field in ["text", "thinking", "signature", "partial_json"] {
                        if let Some(fragment) = value["delta"][field].as_str() {
                            append(&mut block[field], fragment);
                        }
                    }
                }
                "content_block_stop" => {
                    let block = blocks.get_mut(&index).ok_or_else(incomplete)?;
                    if let Some(data) = block.as_object_mut().and_then(|o| o.remove("partial_json"))
                    {
                        block["input"] =
                            serde_json::from_str(data.as_str().ok_or_else(incomplete)?)
                                .map_err(|_| incomplete())?;
                    }
                }
                "message_delta" => {
                    for (key, value) in value["delta"].as_object().into_iter().flatten() {
                        output[key] = value.clone();
                    }
                    if !output["usage"].is_object() {
                        output["usage"] = json!({});
                    }
                    for (key, value) in value["usage"].as_object().into_iter().flatten() {
                        output["usage"][key] = value.clone();
                    }
                }
                "message_stop" => done = true,
                _ => {}
            }
        }
    }
    match protocol {
        Protocol::OpenAiChat
            if !choices.is_empty()
                && (done || choices.values().all(|v| !v["finish_reason"].is_null())) =>
        {
            output["object"] = json!("chat.completion");
            output["choices"] = Value::Array(choices.into_values().collect());
        }
        Protocol::GeminiGenAi
            if !choices.is_empty() && choices.values().all(|v| !v["finishReason"].is_null()) =>
        {
            output["candidates"] = Value::Array(choices.into_values().collect());
        }
        Protocol::AnthropicMessages if done && output.is_object() && !blocks.is_empty() => {
            output["content"] = Value::Array(blocks.into_values().collect());
        }
        _ => return Err(incomplete()),
    }
    serde_json::to_vec(&output)
        .map(Bytes::from)
        .map_err(|_| incomplete())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_gemini_and_messages_usage_and_text() {
        let gemini = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"O\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"K\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"candidatesTokenCount\":2}}\n\n"
        );
        let bytes = aggregate(gemini.as_bytes(), Protocol::GeminiGenAi).unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["candidates"][0]["content"]["parts"][0]["text"], "OK");
        assert_eq!(body["usageMetadata"]["candidatesTokenCount"], 2);

        let messages = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let bytes = aggregate(messages.as_bytes(), Protocol::AnthropicMessages).unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["content"][0]["text"], "OK");
        assert_eq!(body["usage"], json!({"input_tokens":11,"output_tokens":1}));
    }

    #[test]
    fn merges_tools_reasoning_and_trailing_usage_without_accepting_truncated_streams() {
        let frames = [
            json!({"choices":[{"index":0,"delta":{"reasoning_content":"thinking","tool_calls":[
                {"index":0,"id":"call_x","function":{"name":"weather","arguments":"{\"city\":"}}
            ]}}]}),
            json!({"choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"function":{"arguments":"\"Tokyo\"}"}}
            ]},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"completion_tokens":5}}),
        ];
        let mut raw = String::new();
        for (index, frame) in frames.iter().enumerate() {
            raw.push_str(&format!("data: {frame}\r\n\r\n"));
            if index == 0 {
                assert!(aggregate(raw.as_bytes(), Protocol::OpenAiChat).is_err());
            }
        }
        let bytes = aggregate(raw.as_bytes(), Protocol::OpenAiChat).unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let message = &body["choices"][0]["message"];
        assert_eq!(message["reasoning_content"], "thinking");
        assert_eq!(message["tool_calls"][0]["id"], "call_x");
        assert_eq!(
            message["tool_calls"][0]["function"]["arguments"],
            "{\"city\":\"Tokyo\"}"
        );
        assert_eq!(body["usage"]["completion_tokens"], 5);
    }
}
