use bytes::Bytes;
use refract_codec::sse::{SseEvent, SseParser};
use refract_ir::CanonicalError;
use serde_json::{Value, json};

const TOOL_ALIAS_PREFIX: &str = "call_00_RfG1";

pub(crate) fn valid_reference_fingerprint(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(crate) fn prepare_request(body: &Bytes) -> Result<Bytes, CanonicalError> {
    let mut data: Value = serde_json::from_slice(body)
        .map_err(|_| CanonicalError::bad_request("请求体须为 JSON 对象"))?;
    let request = data
        .as_object_mut()
        .ok_or_else(|| CanonicalError::bad_request("请求体须为 JSON 对象"))?;
    for (field, max) in [("temperature", 2.0), ("top_p", 1.0)] {
        if request
            .get(field)
            .filter(|value| !value.is_null())
            .is_some_and(|value| {
                !value
                    .as_f64()
                    .is_some_and(|number| (0.0..=max).contains(&number))
            })
        {
            return Err(invalid_parameter(
                field,
                &format!("{field} 必须介于 0 和 {max} 之间"),
            ));
        }
    }
    if request
        .get("n")
        .filter(|value| !value.is_null())
        .is_some_and(|value| value.as_u64() != Some(1))
    {
        return Err(invalid_parameter("n", "n 只支持 1"));
    }
    if request
        .get("max_tokens")
        .filter(|value| !value.is_null())
        .is_some_and(|value| value.as_u64().unwrap_or(0) == 0)
    {
        return Err(invalid_parameter("max_tokens", "max_tokens 必须为正整数"));
    }

    let mut changed = false;
    if let Some(messages) = request.get_mut("messages").and_then(Value::as_array_mut) {
        for message in messages {
            match message.get("role").and_then(Value::as_str) {
                Some("assistant") => changed |= map_tool_ids(message, original_tool_id),
                Some("tool") => changed |= map_id(message, "tool_call_id", original_tool_id),
                _ => {}
            }
        }
    }
    Ok(if changed {
        Bytes::from(data.to_string())
    } else {
        body.clone()
    })
}

fn invalid_parameter(field: &str, message: &str) -> CanonicalError {
    let mut error = CanonicalError::bad_request(message);
    error.upstream_type = Some("invalid_request_error".to_string());
    error.upstream_param = Some(field.to_string());
    error
}

fn compatible_tool_id(id: &str) -> Option<String> {
    let has_expected_format = id.strip_prefix("call_00_").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    });
    if id.is_empty() || has_expected_format && !id.starts_with(TOOL_ALIAS_PREFIX) {
        return None;
    }
    // Hex is a subset of Base62. A reversible alias survives retries and gateway restarts.
    Some(format!("{TOOL_ALIAS_PREFIX}{}", hex::encode(id)))
}

fn original_tool_id(id: &str) -> Option<String> {
    let suffix = id.strip_prefix(TOOL_ALIAS_PREFIX)?;
    let original = String::from_utf8(hex::decode(suffix).ok()?).ok()?;
    (compatible_tool_id(&original).as_deref() == Some(id)).then_some(original)
}

fn map_id(item: &mut Value, field: &str, map: fn(&str) -> Option<String>) -> bool {
    let Some(id) = item.get(field).and_then(Value::as_str).and_then(map) else {
        return false;
    };
    item[field] = Value::String(id);
    true
}

fn map_tool_ids(message: &mut Value, map: fn(&str) -> Option<String>) -> bool {
    let mut changed = false;
    if let Some(tools) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
        for tool in tools {
            changed |= map_id(tool, "id", map);
        }
    }
    changed
}

fn complete_cache_usage(usage: &mut Value) -> bool {
    let Some(total) = usage.get("prompt_tokens").and_then(Value::as_u64) else {
        return false;
    };
    let Some(hit) = usage
        .get("prompt_cache_hit_tokens")
        .and_then(Value::as_u64)
        .or_else(|| {
            usage
                .pointer("/prompt_tokens_details/cached_tokens")
                .and_then(Value::as_u64)
        })
        .or_else(|| total.checked_sub(usage.get("prompt_cache_miss_tokens")?.as_u64()?))
    else {
        return false;
    };
    let Some(miss) = total.checked_sub(hit) else {
        return false;
    };
    if usage
        .get("prompt_cache_miss_tokens")
        .and_then(Value::as_u64)
        .is_some_and(|native| native != miss)
    {
        return false;
    }
    let mut changed = false;
    for (key, tokens) in [
        ("prompt_cache_hit_tokens", hit),
        ("prompt_cache_miss_tokens", miss),
    ] {
        if usage.get(key).is_none_or(Value::is_null) {
            usage[key] = json!(tokens);
            changed = true;
        }
    }
    changed
}

fn normalize(value: &mut Value, reference: Option<&str>, stream: bool) -> (bool, bool) {
    if !value.get("choices").is_some_and(Value::is_array)
        || value.get("error").is_some_and(|error| !error.is_null())
    {
        return (false, false);
    }
    let inserted_reference = if let Some(reference) = reference
        && value
            .get("system_fingerprint")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    {
        value["system_fingerprint"] = json!(reference);
        true
    } else {
        false
    };
    let mut changed = inserted_reference;
    if let Some(usage) = value.get_mut("usage") {
        changed |= complete_cache_usage(usage);
    }
    if let Some(choices) = value["choices"].as_array_mut() {
        for choice in choices.iter_mut().filter(|choice| choice.is_object()) {
            let payload = if stream { "delta" } else { "message" };
            if let Some(message) = choice.get_mut(payload) {
                changed |= map_tool_ids(message, compatible_tool_id);
            }
            if stream && choice.get("logprobs").is_none() {
                choice["logprobs"] = Value::Null;
                changed = true;
            }
        }
    }
    (changed, inserted_reference)
}

pub(crate) fn normalize_response(body: Bytes, reference: Option<&str>) -> (Bytes, bool) {
    let Ok(mut value) = serde_json::from_slice(&body) else {
        return (body, false);
    };
    let (changed, inserted_reference) = normalize(&mut value, reference, false);
    (
        if changed {
            Bytes::from(value.to_string())
        } else {
            body
        },
        inserted_reference,
    )
}

pub(crate) fn normalize_frame(frame: Bytes, reference: Option<&str>) -> Bytes {
    let mut parser = SseParser::new();
    let events = parser.feed(&frame);
    let event = events
        .into_iter()
        .chain(parser.finish())
        .find_map(|event| match event {
            SseEvent::Frame(frame) => Some(frame),
            SseEvent::Comment(_) => None,
        });
    let Some(event) = event else {
        return frame;
    };
    let Ok(mut value) = serde_json::from_str(&event.data) else {
        return frame;
    };
    if !normalize(&mut value, reference, true).0 {
        return frame;
    }

    // Preserve SSE framing and metadata. Replace only the data lines.
    let mut output = Vec::with_capacity(frame.len() + 128);
    let mut wrote_data = false;
    for line in frame.split_inclusive(|&byte| byte == b'\n') {
        if line.starts_with(b"data:") || line == b"data\n" || line == b"data\r\n" {
            if !wrote_data {
                output.extend_from_slice(b"data: ");
                output.extend_from_slice(value.to_string().as_bytes());
                if line.ends_with(b"\r\n") {
                    output.extend_from_slice(b"\r\n");
                } else if line.ends_with(b"\n") {
                    output.push(b'\n');
                }
                wrote_data = true;
            }
        } else {
            output.extend_from_slice(line);
        }
    }
    if wrote_data {
        Bytes::from(output)
    } else {
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_cache_and_reference_without_replacing_native_data() {
        let body = json!({"choices": [],"usage":{"prompt_tokens":441,"prompt_tokens_details":{"cached_tokens":384}}});
        let (body, reference) =
            normalize_response(Bytes::from(body.to_string()), Some("official_fixture"));
        let result: Value = serde_json::from_slice(&body).unwrap();
        assert!(reference);
        assert_eq!(result["usage"]["prompt_cache_hit_tokens"], 384);
        assert_eq!(result["usage"]["prompt_cache_miss_tokens"], 57);
        assert_eq!(result["system_fingerprint"], "official_fixture");

        for usage in [
            json!({"prompt_tokens":9}),
            json!({"prompt_tokens":9,"prompt_tokens_details":{"cached_tokens":10}}),
        ] {
            let body = Bytes::from(
                json!({"choices":[],"system_fingerprint":"upstream","usage":usage}).to_string(),
            );
            assert_eq!(
                normalize_response(body.clone(), Some("reference")),
                (body, false)
            );
        }
    }

    #[test]
    fn tool_alias_round_trips_in_chat_history() {
        let original = "call_2429549619106287_0";
        let native = "call_00_ExampleA1";
        let response =
            json!({"choices":[{"message":{"tool_calls":[{"id":original},{"id":native}]}}]});
        let (response, _) = normalize_response(Bytes::from(response.to_string()), None);
        let response: Value = serde_json::from_slice(&response).unwrap();
        let assistant = &response["choices"][0]["message"];
        let alias = &assistant["tool_calls"][0]["id"];
        assert!(alias.as_str().unwrap().starts_with("call_00_"));
        assert_eq!(assistant["tool_calls"][1]["id"], native);
        let body = Bytes::from(
            json!({"messages":[{"role":"assistant","tool_calls":assistant["tool_calls"]},
            {"role":"tool","tool_call_id":alias}]})
            .to_string(),
        );
        let restored: Value = serde_json::from_slice(&prepare_request(&body).unwrap()).unwrap();
        assert_eq!(restored["messages"][0]["tool_calls"][0]["id"], original);
        assert_eq!(restored["messages"][1]["tool_call_id"], original);
    }

    #[test]
    fn invalid_parameters_return_a_field_but_optional_nulls_pass() {
        for (field, value) in [
            ("temperature", 11),
            ("top_p", 5),
            ("n", 2),
            ("max_tokens", 0),
        ] {
            let body = Bytes::from(json!({field:value}).to_string());
            let error = prepare_request(&body).unwrap_err();
            assert_eq!(error.http_status, 400);
            assert_eq!(error.upstream_param.as_deref(), Some(field));
        }
        let body = Bytes::from_static(br#"{"temperature":null,"top_p":1,"n":1,"max_tokens":128}"#);
        assert_eq!(prepare_request(&body).unwrap(), body);
    }

    #[test]
    fn preserves_sse_metadata_and_real_logprobs() {
        let frame = Bytes::from_static(b"id: 7\r\nevent: message\r\ndata: {\"choices\":[{\"delta\":{},\"logprobs\":{\"content\":[{\"bytes\":[65]}]}}]}\r\n\r\n");
        let reference = normalize_frame(frame, Some("ref"));
        let mut parser = SseParser::new();
        let events = parser.feed(&reference);
        let [SseEvent::Frame(event)] = events.as_slice() else {
            panic!("expected one frame")
        };
        assert_eq!(event.id.as_deref(), Some("7"));
        assert_eq!(event.event.as_deref(), Some("message"));
        let body: Value = serde_json::from_str(&event.data).unwrap();
        assert_eq!(body["choices"][0]["logprobs"]["content"][0]["bytes"][0], 65);
        assert_eq!(body["system_fingerprint"], "ref");
        let done = Bytes::from_static(b"data: [DONE]\n\n");
        assert_eq!(normalize_frame(done.clone(), Some("ref")), done);
    }
}
