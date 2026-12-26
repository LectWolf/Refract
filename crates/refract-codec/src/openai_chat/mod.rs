use std::collections::HashMap;

use bytes::{BufMut, Bytes, BytesMut};
use refract_ir::{
    BlockKind, CacheConfig, CanonicalError, CanonicalRequest, CanonicalResponse, CapabilityFlags,
    ContentPart, DegradePolicy, DegradeWarning, ErrorKind, GenerationParams, ImageDetail,
    IrStreamEvent,
    Message, NormalizedUsage, Protocol, ReasoningBlock, ReasoningConfig, ReasoningEffort,
    ReasoningMode, ResponseFormat, Role, StopReason, StreamStateMachine, SystemBlock, ToolChoice,
    ToolResultContent, ToolSpec, UsageUpdateMode,
};
use serde_json::{Map, Value, json};

use crate::{
    DecodeContext, EncodedRequest, InboundCodec, OutboundCodec, PassthroughTap, StreamDecoder,
    StreamEncoder, TapSummary,
    common::{
        ReasoningProjection, encode_openai_response_format, media_source_to_url,
        parse_image_url_source, parse_json_error_payload, project_reasoning, to_json_bytes,
    },
    schema::normalize_tool_call_id,
    sse::{SseEvent, SseParser},
};

/// Codec for OpenAI Chat Completions (`POST /v1/chat/completions`).
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiChatCodec;

impl InboundCodec for OpenAiChatCodec {
    fn protocol(&self) -> Protocol {
        Protocol::OpenAiChat
    }

    fn decode_request(
        &self,
        raw: &[u8],
        ctx: &DecodeContext,
    ) -> Result<CanonicalRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid JSON body: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = ctx
            .request_model_override
            .clone()
            .or_else(|| obj.get("model").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| CanonicalError::bad_request("missing 'model' field"))?;

        let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

        let raw_messages = obj
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| CanonicalError::bad_request("missing 'messages' array"))?;

        let mut system = Vec::new();
        let mut messages = Vec::with_capacity(raw_messages.len());
        let mut seen_reply = false;

        for msg_val in raw_messages {
            let msg_obj = msg_val.as_object().ok_or_else(|| {
                CanonicalError::bad_request("each message in 'messages' must be an object")
            })?;
            let role_str = msg_obj
                .get("role")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("message missing 'role'"))?;

            match role_str {
                "system" | "developer" => {
                    if seen_reply {
                        let mut blocks = Vec::new();
                        extract_system_blocks(msg_obj.get("content"), &mut blocks)?;
                        messages.push(Message {
                            role: if role_str == "system" { Role::System } else { Role::Developer },
                            parts: blocks.into_iter().map(|block| ContentPart::Text {
                                text: block.text, cache_hint: block.cache_hint,
                            }).collect(),
                        });
                    } else {
                        extract_system_blocks(msg_obj.get("content"), &mut system)?;
                    }
                }
                "user" => {
                    let parts = parse_user_content(msg_obj.get("content"))?;
                    messages.push(Message {
                        role: Role::User,
                        parts,
                    });
                }
                "assistant" => {
                    seen_reply = true;
                    let mut parts = Vec::new();
                    let reasoning_str = msg_obj
                        .get("reasoning_content")
                        .and_then(Value::as_str)
                        .or_else(|| msg_obj.get("reasoning").and_then(Value::as_str));
                    if let Some(r) = reasoning_str
                        && !r.is_empty()
                    {
                        parts.push(ContentPart::Reasoning(ReasoningBlock {
                            origin: Protocol::OpenAiChat,
                            text: Some(r.to_string()),
                            opaque: None,
                        }));
                    }

                    if let Some(content_val) = msg_obj.get("content") {
                        parts.extend(parse_assistant_content(content_val)?);
                    }

                    if let Some(tcs) = msg_obj.get("tool_calls").and_then(Value::as_array) {
                        for tc in tcs {
                            let tc_obj = tc.as_object().ok_or_else(|| {
                                CanonicalError::bad_request("tool_calls entry must be an object")
                            })?;
                            let id = tc_obj
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let func = tc_obj
                                .get("function")
                                .and_then(Value::as_object)
                                .ok_or_else(|| {
                                    CanonicalError::bad_request("tool_call missing 'function'")
                                })?;
                            let name = func
                                .get("name")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    CanonicalError::bad_request("tool_call.function missing 'name'")
                                })?
                                .to_string();
                            let arguments_json = func
                                .get("arguments")
                                .and_then(Value::as_str)
                                .unwrap_or("{}")
                                .to_string();
                            parts.push(ContentPart::ToolCall {
                                id,
                                name,
                                arguments_json,
                                thought_signature: None,
                                cache_hint: None,
                            });
                        }
                    }

                    messages.push(Message {
                        role: Role::Assistant,
                        parts,
                    });
                }
                "tool" => {
                    seen_reply = true;
                    let tool_call_id = msg_obj
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            CanonicalError::bad_request("tool message missing 'tool_call_id'")
                        })?
                        .to_string();
                    let name = msg_obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let content = parse_tool_result_content(msg_obj.get("content"))?;
                    messages.push(Message {
                        role: Role::Tool,
                        parts: vec![ContentPart::ToolResult {
                            tool_call_id,
                            name,
                            content,
                            is_error: false,
                            cache_hint: None,
                        }],
                    });
                }
                other => {
                    return Err(CanonicalError::bad_request(format!(
                        "unsupported Chat Completions role '{other}'"
                    )));
                }
            }
        }

        let tools = parse_chat_tools(obj.get("tools"))?;
        let tool_choice = parse_chat_tool_choice(obj.get("tool_choice"))?;
        let parallel_tool_calls = obj.get("parallel_tool_calls").and_then(Value::as_bool);

        let reasoning = obj
            .get("reasoning_effort")
            .and_then(Value::as_str)
            .and_then(parse_reasoning_effort)
            .map(|effort| ReasoningConfig {
                mode: ReasoningMode::Enabled,
                effort: Some(effort),
                budget_tokens: None,
                include_encrypted: false,
            });

        let generation = parse_chat_generation(obj)?;
        let cache = CacheConfig {
            prompt_cache_key: obj
                .get("prompt_cache_key")
                .and_then(Value::as_str)
                .map(str::to_string),
            cached_content_id: None,
        };

        if let Some(instructions) = obj.get("instructions").and_then(Value::as_str)
            && !instructions.trim().is_empty()
        {
            system.push(SystemBlock {
                text: instructions.to_owned(),
                cache_hint: None,
            });
        }
        let extra = collect_extra(obj, KNOWN_CHAT_REQUEST_KEYS);

        Ok(CanonicalRequest {
            model,
            stream,
            system,
            messages,
            tools,
            tool_choice,
            parallel_tool_calls,
            reasoning,
            generation,
            cache,
            degrade_policy: ctx.default_degrade_policy,
            reasoning_roundtrip: ctx.default_reasoning_roundtrip,
            extra,
        })
    }

    fn encode_response(&self, resp: &CanonicalResponse) -> Result<Bytes, CanonicalError> {
        let mut content_text = String::new();
        let mut reasoning_text = String::new();
        let mut tool_calls = Vec::new();

        for part in &resp.parts {
            match part {
                ContentPart::Text { text, .. } => content_text.push_str(text),
                ContentPart::Reasoning(rb) => {
                    if let Some(t) = &rb.text {
                        reasoning_text.push_str(t);
                    }
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments_json,
                    ..
                } => {
                    tool_calls.push(json!({
                        "id": normalize_tool_call_id(id, Protocol::OpenAiChat),
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": arguments_json,
                        }
                    }));
                }
                _ => {}
            }
        }

        let mut msg = Map::new();
        msg.insert("role".to_string(), json!("assistant"));
        if content_text.is_empty() && !tool_calls.is_empty() {
            msg.insert("content".to_string(), Value::Null);
        } else {
            msg.insert("content".to_string(), json!(content_text));
        }
        if !reasoning_text.is_empty() {
            msg.insert("reasoning_content".to_string(), json!(reasoning_text));
        }
        if !tool_calls.is_empty() {
            msg.insert("tool_calls".to_string(), Value::Array(tool_calls));
        }

        let finish_reason = stop_reason_to_chat_str(resp.stop_reason);
        let usage = encode_chat_usage(&resp.usage);

        let payload = json!({
            "id": resp.id,
            "object": "chat.completion",
            "model": resp.model,
            "choices": [{
                "index": 0,
                "message": Value::Object(msg),
                "finish_reason": finish_reason,
            }],
            "usage": usage,
        });
        to_json_bytes(&payload)
    }

    fn new_stream_encoder(&self) -> Box<dyn StreamEncoder> {
        Box::new(OpenAiChatStreamEncoder::default())
    }
}

impl OutboundCodec for OpenAiChatCodec {
    fn protocol(&self) -> Protocol {
        Protocol::OpenAiChat
    }

    fn encode_request(
        &self,
        req: &CanonicalRequest,
        caps: &CapabilityFlags,
    ) -> Result<EncodedRequest, CanonicalError> {
        let request = crate::fold_instruction_turns(req);
        let req = request.as_ref();
        let mut warnings = Vec::new();
        let mut wire_messages = Vec::new();

        if !req.system.is_empty() {
            let joined = req
                .system
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            wire_messages.push(json!({
                "role": "system",
                "content": joined,
            }));
        }

        for msg in &req.messages {
            match msg.role {
                Role::User | Role::System | Role::Developer => {
                    let content = encode_user_parts(&msg.parts)?;
                    wire_messages.push(json!({
                        "role": "user",
                        "content": content,
                    }));
                }
                Role::Assistant => {
                    let mut text_buf = String::new();
                    let mut reasoning_buf = String::new();
                    let mut tool_calls = Vec::new();

                    for part in &msg.parts {
                        match part {
                            ContentPart::Text { text, .. } => text_buf.push_str(text),
                            ContentPart::Reasoning(rb) => {
                                match project_reasoning(
                                    rb,
                                    Protocol::OpenAiChat,
                                    req.reasoning_roundtrip,
                                ) {
                                    ReasoningProjection::SameOrigin(b) => {
                                        if let Some(t) = &b.text {
                                            reasoning_buf.push_str(t);
                                        }
                                    }
                                    ReasoningProjection::TextFallback(t) => {
                                        text_buf.push_str("<thinking>\n");
                                        text_buf.push_str(t);
                                        text_buf.push_str("\n</thinking>\n");
                                    }
                                    ReasoningProjection::Skip => {}
                                }
                            }
                            ContentPart::ToolCall {
                                id,
                                name,
                                arguments_json,
                                ..
                            } => {
                                tool_calls.push(json!({
                                    "id": normalize_tool_call_id(id, Protocol::OpenAiChat),
                                    "type": "function",
                                    "function": {
                                        "name": name,
                                        "arguments": arguments_json,
                                    }
                                }));
                            }
                            _ => {}
                        }
                    }

                    let mut obj = Map::new();
                    obj.insert("role".to_string(), json!("assistant"));
                    if text_buf.is_empty() && !tool_calls.is_empty() {
                        obj.insert("content".to_string(), Value::Null);
                    } else {
                        obj.insert("content".to_string(), json!(text_buf));
                    }
                    if !reasoning_buf.is_empty() {
                        obj.insert("reasoning_content".to_string(), json!(reasoning_buf));
                    }
                    if !tool_calls.is_empty() {
                        obj.insert("tool_calls".to_string(), Value::Array(tool_calls));
                    }
                    wire_messages.push(Value::Object(obj));
                }
                Role::Tool => {
                    for part in &msg.parts {
                        if let ContentPart::ToolResult {
                            tool_call_id,
                            name,
                            content,
                            ..
                        } = part
                        {
                            let text = content
                                .iter()
                                .filter_map(|c| match c {
                                    ToolResultContent::Text { text } => Some(text.as_str()),
                                    ToolResultContent::Image { .. } => None,
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            let mut obj = Map::new();
                            obj.insert("role".to_string(), json!("tool"));
                            obj.insert(
                                "tool_call_id".to_string(),
                                json!(normalize_tool_call_id(tool_call_id, Protocol::OpenAiChat)),
                            );
                            if let Some(n) = name {
                                obj.insert("name".to_string(), json!(n));
                            }
                            obj.insert("content".to_string(), json!(text));
                            wire_messages.push(Value::Object(obj));
                        }
                    }
                }
            }
        }

        let mut root = Map::new();
        root.insert("model".to_string(), json!(req.model));
        root.insert("messages".to_string(), Value::Array(wire_messages));
        root.insert("stream".to_string(), json!(req.stream));
        if req.stream {
            root.insert("stream_options".to_string(), json!({ "include_usage": true }));
        }

        if !req.tools.is_empty() {
            let mut encoded_tools = Vec::new();
            for tool in &req.tools {
                match tool {
                    ToolSpec::Function {
                        name,
                        description,
                        parameters_schema,
                        strict,
                        ..
                    } => {
                        let mut func = Map::new();
                        func.insert("name".to_string(), json!(name));
                        if let Some(desc) = description {
                            func.insert("description".to_string(), json!(desc));
                        }
                        func.insert("parameters".to_string(), parameters_schema.clone());
                        if let Some(s) = strict
                            && caps.strict_tool_schema
                        {
                            func.insert("strict".to_string(), json!(s));
                        }
                        encoded_tools.push(json!({
                            "type": "function",
                            "function": Value::Object(func),
                        }));
                    }
                    ToolSpec::ProviderNative { protocol, raw } => {
                        if *protocol == Protocol::OpenAiChat {
                            encoded_tools.push(raw.clone());
                        } else if req.degrade_policy == DegradePolicy::Strict {
                            return Err(CanonicalError::capability_unsupported(
                                "provider native tool is incompatible with OpenAI Chat",
                            ));
                        } else {
                            warnings.push(DegradeWarning::new(
                                "native_tool_dropped",
                                "tools",
                                "dropped incompatible provider-native tool for OpenAI Chat",
                            ));
                        }
                    }
                }
            }
            if !encoded_tools.is_empty() {
                root.insert("tools".to_string(), Value::Array(encoded_tools));
                match &req.tool_choice {
                    ToolChoice::Auto => {
                        root.insert("tool_choice".to_string(), json!("auto"));
                    }
                    ToolChoice::None => {
                        root.insert("tool_choice".to_string(), json!("none"));
                    }
                    ToolChoice::Required => {
                        root.insert("tool_choice".to_string(), json!("required"));
                    }
                    ToolChoice::Specific { name } => {
                        root.insert(
                            "tool_choice".to_string(),
                            json!({ "type": "function", "function": { "name": name } }),
                        );
                    }
                }
            }
        }

        if let Some(ptc) = req.parallel_tool_calls {
            root.insert("parallel_tool_calls".to_string(), json!(ptc));
        }

        if let Some(rc) = &req.reasoning {
            match rc.mode {
                ReasoningMode::Disabled => {}
                ReasoningMode::Enabled | ReasoningMode::Adaptive => {
                    if let Some(effort) = rc.effort {
                        root.insert("reasoning_effort".to_string(), json!(effort_to_str(effort)));
                    } else if rc.budget_tokens.is_some() {
                        root.insert("reasoning_effort".to_string(), json!("medium"));
                    }
                }
            }
        }

        if let Some(max_tokens) = req.generation.max_tokens {
            root.insert("max_tokens".to_string(), json!(max_tokens));
        }
        if let Some(temp) = req.generation.temperature {
            root.insert("temperature".to_string(), json!(temp));
        }
        if let Some(top_p) = req.generation.top_p {
            root.insert("top_p".to_string(), json!(top_p));
        }
        if !req.generation.stop_sequences.is_empty() {
            root.insert("stop".to_string(), json!(req.generation.stop_sequences));
        }
        if let Some(seed) = req.generation.seed {
            root.insert("seed".to_string(), json!(seed));
        }
        if let Some(tier) = &req.generation.service_tier {
            root.insert("service_tier".to_string(), json!(tier));
        }
        if let Some(fmt) = &req.generation.response_format {
            root.insert("response_format".to_string(), encode_openai_response_format(fmt));
        }
        if let Some(key) = &req.cache.prompt_cache_key {
            root.insert("prompt_cache_key".to_string(), json!(key));
        }
        if let Some(retention) = req.extra.get("prompt_cache_retention").and_then(Value::as_str) {
            root.insert("prompt_cache_retention".to_string(), json!(retention));
        }

        Ok(EncodedRequest {
            body: to_json_bytes(&Value::Object(root))?,
            path_suffix: Some("/v1/chat/completions".to_string()),
            extra_headers: Vec::new(),
            warnings,
        })
    }

    fn decode_response(&self, raw: &[u8]) -> Result<CanonicalResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid Chat response JSON: {e}")))?;
        if let Some(err) = parse_json_error_payload(&root) {
            return Err(err);
        }

        let id = root
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let model = root
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mut parts = Vec::new();
        let mut saw_tool_calls = false;
        let mut last_stop_reason: Option<StopReason> = None;

        if let Some(choices) = root.get("choices").and_then(Value::as_array) {
            if choices.is_empty() {
                return Err(CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    "上游模型返回空响应（choices 为空，可能触发内容过滤或上游波动），请重试",
                ));
            }
            for choice in choices {
                let Some(msg) = choice
                    .get("message")
                    .or_else(|| choice.get("delta"))
                    .and_then(Value::as_object)
                else {
                    continue;
                };

                let reasoning_text = msg
                    .get("reasoning_content")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        msg.get("reasoning")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| {
                        msg.get("reasoning_details")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| {
                                        item.get("summary")
                                            .or_else(|| item.get("text"))
                                            .and_then(Value::as_str)
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .filter(|s| !s.is_empty())
                    });
                if let Some(r) = reasoning_text
                    && !r.is_empty()
                {
                    parts.push(ContentPart::Reasoning(ReasoningBlock {
                        origin: Protocol::OpenAiChat,
                        text: Some(r),
                        opaque: None,
                    }));
                }

                if let Some(content_val) = msg.get("content") {
                    for text in extract_chat_text_segments(content_val) {
                        parts.push(ContentPart::Text {
                            text,
                            cache_hint: None,
                        });
                    }
                }

                if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        if let Some(tc_obj) = tc.as_object() {
                            let tc_id = tc_obj
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            if let Some(func) = tc_obj.get("function").and_then(Value::as_object) {
                                let name = func
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                let args = func
                                    .get("arguments")
                                    .and_then(Value::as_str)
                                    .unwrap_or("{}")
                                    .to_string();
                                if !name.is_empty() {
                                    saw_tool_calls = true;
                                    parts.push(ContentPart::ToolCall {
                                        id: tc_id,
                                        name,
                                        arguments_json: args,
                                        thought_signature: None,
                                        cache_hint: None,
                                    });
                                }
                            }
                        }
                    }
                } else if let Some(fc) = msg.get("function_call").and_then(Value::as_object) {
                    let name = fc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let args = fc
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_string();
                    if !name.is_empty() {
                        saw_tool_calls = true;
                        parts.push(ContentPart::ToolCall {
                            id: format!("call_{}", parts.len()),
                            name,
                            arguments_json: args,
                            thought_signature: None,
                            cache_hint: None,
                        });
                    }
                }

                if let Some(reason) = choice
                    .get("finish_reason")
                    .and_then(Value::as_str)
                    .map(chat_str_to_stop_reason)
                {
                    if reason == StopReason::ToolUse {
                        saw_tool_calls = true;
                    }
                    last_stop_reason = Some(reason);
                }
            }
        } else if let Some(output_items) = root.get("output").and_then(Value::as_array) {
            for item in output_items {
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                if item_type == "message"
                    && let Some(content_val) = item.get("content")
                {
                    for text in extract_chat_text_segments(content_val) {
                        parts.push(ContentPart::Text {
                            text,
                            cache_hint: None,
                        });
                    }
                } else if item_type == "function_call" {
                    let tc_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let args = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_string();
                    if !name.is_empty() {
                        saw_tool_calls = true;
                        parts.push(ContentPart::ToolCall {
                            id: tc_id,
                            name,
                            arguments_json: args,
                            thought_signature: None,
                            cache_hint: None,
                        });
                    }
                }
            }
            if parts.is_empty()
                && let Some(ot) = root.get("output_text").and_then(Value::as_str)
                && !ot.is_empty()
            {
                parts.push(ContentPart::Text {
                    text: ot.to_string(),
                    cache_hint: None,
                });
            }
        } else {
            let raw_text = String::from_utf8_lossy(raw);
            let snippet: String = raw_text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            return Err(CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("上游响应缺少 choices 字段（{snippet}）"),
            ));
        }

        let stop_reason = if saw_tool_calls {
            StopReason::ToolUse
        } else {
            last_stop_reason.unwrap_or(StopReason::EndTurn)
        };

        let mut usage = root
            .get("usage")
            .map(decode_chat_usage)
            .unwrap_or_default();
        usage.service_tier = root
            .get("service_tier")
            .and_then(Value::as_str)
            .map(str::to_string);

        Ok(CanonicalResponse {
            id,
            model,
            parts,
            stop_reason,
            usage,
        })
    }

    fn new_stream_decoder(&self) -> Box<dyn StreamDecoder> {
        Box::new(OpenAiChatStreamDecoder::default())
    }
}

/// Incremental SSE decoder for OpenAI Chat Completions streams.
#[derive(Debug, Default)]
pub struct OpenAiChatStreamDecoder {
    sse: SseParser,
    sm: StreamStateMachine,
    started: bool,
    next_block_index: u32,
    reasoning_block: Option<u32>,
    text_block: Option<u32>,
    tool_blocks: HashMap<u32, u32>,
    pending_stop_reason: Option<StopReason>,
}

impl OpenAiChatStreamDecoder {
    fn handle_sse_events(&mut self, sse_events: Vec<SseEvent>) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let mut out = Vec::new();
        for ev in sse_events {
            match ev {
                SseEvent::Comment(_) => {
                    out.extend(self.sm.push(IrStreamEvent::KeepAlive)?);
                }
                SseEvent::Frame(frame) => {
                    let data = frame.data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        if let Some(reason) = self.pending_stop_reason.take()
                            && !self.sm.is_finished()
                        {
                            out.extend(self.sm.push(IrStreamEvent::MessageStop {
                                stop_reason: reason,
                            })?);
                        }
                        continue;
                    }

                    let val: Value = serde_json::from_str(data).map_err(|e| {
                        CanonicalError::codec(format!("invalid Chat SSE JSON frame: {e}"))
                    })?;

                    if let Some(err) = parse_json_error_payload(&val) {
                        out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                        continue;
                    }

                    if !self.started {
                        self.started = true;
                        let response_id = val
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let model = val
                            .get("model")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        out.extend(self.sm.push(IrStreamEvent::MessageStart {
                            response_id,
                            model,
                            initial_usage: None,
                        })?);
                    }

                    if let Some(choices) = val.get("choices").and_then(Value::as_array)
                        && let Some(choice) = choices.first()
                    {
                        if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
                            let reasoning = delta
                                .get("reasoning_content")
                                .and_then(Value::as_str)
                                .or_else(|| delta.get("reasoning").and_then(Value::as_str));
                            if let Some(r) = reasoning
                                && !r.is_empty()
                            {
                                let idx = *self.reasoning_block.get_or_insert_with(|| {
                                    let i = self.next_block_index;
                                    self.next_block_index += 1;
                                    i
                                });
                                out.extend(self.sm.push(IrStreamEvent::ReasoningDelta {
                                    index: idx,
                                    delta: r.to_string(),
                                })?);
                            }

                            if let Some(text) = delta.get("content").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                let idx = *self.text_block.get_or_insert_with(|| {
                                    let i = self.next_block_index;
                                    self.next_block_index += 1;
                                    i
                                });
                                out.extend(self.sm.push(IrStreamEvent::TextDelta {
                                    index: idx,
                                    delta: text.to_string(),
                                })?);
                            }

                            if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                                for tc in tcs {
                                    let tc_idx = tc
                                        .get("index")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0) as u32;
                                    let block_idx = if let Some(&existing) = self.tool_blocks.get(&tc_idx) {
                                        existing
                                    } else {
                                        let i = self.next_block_index;
                                        self.next_block_index += 1;
                                        self.tool_blocks.insert(tc_idx, i);
                                        let id = tc
                                            .get("id")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string();
                                        let name = tc
                                            .get("function")
                                            .and_then(|f| f.get("name"))
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string();
                                        out.extend(self.sm.push(IrStreamEvent::BlockStart {
                                            index: i,
                                            kind: BlockKind::ToolCall { id, name },
                                        })?);
                                        i
                                    };
                                    if let Some(args) = tc
                                        .get("function")
                                        .and_then(|f| f.get("arguments"))
                                        .and_then(Value::as_str)
                                        && !args.is_empty()
                                    {
                                        out.extend(self.sm.push(
                                            IrStreamEvent::ToolCallArgsDelta {
                                                index: block_idx,
                                                arguments_delta: args.to_string(),
                                            },
                                        )?);
                                    }
                                }
                            }
                        }

                        if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
                            self.pending_stop_reason = Some(chat_str_to_stop_reason(fr));
                        }
                    }

                    if let Some(usage_val) = val.get("usage").filter(|v| !v.is_null()) {
                        let mut usage = decode_chat_usage(usage_val);
                        usage.service_tier = val
                            .get("service_tier")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        out.extend(self.sm.push(IrStreamEvent::UsageUpdate {
                            mode: UsageUpdateMode::Cumulative,
                            usage,
                        })?);
                    }
                }
            }
        }
        Ok(out)
    }
}

impl StreamDecoder for OpenAiChatStreamDecoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let sse_events = self.sse.feed(chunk);
        self.handle_sse_events(sse_events)
    }

    fn finish(&mut self) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let sse_events = self.sse.finish();
        let mut out = self.handle_sse_events(sse_events)?;
        if !self.sm.is_finished()
            && let Some(reason) = self.pending_stop_reason.take()
        {
            out.extend(self.sm.push(IrStreamEvent::MessageStop {
                stop_reason: reason,
            })?);
        }
        Ok(out)
    }
}

/// Incremental SSE encoder emitting OpenAI Chat Completions chunks.
#[derive(Debug, Default)]
pub struct OpenAiChatStreamEncoder {
    response_id: String,
    model: String,
    tool_indices: HashMap<u32, u32>,
    next_tool_index: u32,
    pending_usage: Option<NormalizedUsage>,
    sent_done: bool,
}

impl OpenAiChatStreamEncoder {
    fn format_chunk(&self, choices: Value, usage: Option<Value>) -> Result<Bytes, CanonicalError> {
        let mut obj = Map::new();
        obj.insert("id".to_string(), json!(self.response_id));
        obj.insert("object".to_string(), json!("chat.completion.chunk"));
        obj.insert("model".to_string(), json!(self.model));
        obj.insert("choices".to_string(), choices);
        if let Some(u) = usage {
            obj.insert("usage".to_string(), u);
        }
        let json_str = serde_json::to_string(&Value::Object(obj))
            .map_err(|e| CanonicalError::codec(format!("failed to encode Chat SSE chunk: {e}")))?;
        let mut buf = BytesMut::with_capacity(json_str.len() + 10);
        buf.put_slice(b"data: ");
        buf.put_slice(json_str.as_bytes());
        buf.put_slice(b"\n\n");
        Ok(buf.freeze())
    }
}

impl StreamEncoder for OpenAiChatStreamEncoder {
    fn encode_event(&mut self, event: &IrStreamEvent) -> Result<Bytes, CanonicalError> {
        match event {
            IrStreamEvent::MessageStart {
                response_id,
                model,
                initial_usage,
            } => {
                self.response_id = if response_id.is_empty() {
                    "chatcmpl_refract".to_string()
                } else {
                    response_id.clone()
                };
                self.model = model.clone();
                if let Some(u) = initial_usage {
                    self.pending_usage = Some(u.clone());
                }
                self.format_chunk(
                    json!([{ "index": 0, "delta": { "role": "assistant" }, "finish_reason": null }]),
                    None,
                )
            }
            IrStreamEvent::BlockStart { index, kind } => match kind {
                BlockKind::ToolCall { id, name } => {
                    let tool_idx = self.next_tool_index;
                    self.next_tool_index += 1;
                    self.tool_indices.insert(*index, tool_idx);
                    self.format_chunk(
                        json!([{
                            "index": 0,
                            "delta": {
                                "tool_calls": [{
                                    "index": tool_idx,
                                    "id": normalize_tool_call_id(id, Protocol::OpenAiChat),
                                    "type": "function",
                                    "function": { "name": name, "arguments": "" }
                                }]
                            },
                            "finish_reason": null
                        }]),
                        None,
                    )
                }
                _ => Ok(Bytes::new()),
            },
            IrStreamEvent::TextDelta { delta, .. } => self.format_chunk(
                json!([{ "index": 0, "delta": { "content": delta }, "finish_reason": null }]),
                None,
            ),
            IrStreamEvent::ReasoningDelta { delta, .. } => self.format_chunk(
                json!([{ "index": 0, "delta": { "reasoning_content": delta }, "finish_reason": null }]),
                None,
            ),
            IrStreamEvent::ReasoningOpaqueDelta { .. } | IrStreamEvent::BlockStop { .. } => {
                Ok(Bytes::new())
            }
            IrStreamEvent::ToolCallArgsDelta {
                index,
                arguments_delta,
            } => {
                let tool_idx = self.tool_indices.get(index).copied().unwrap_or(0);
                self.format_chunk(
                    json!([{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": tool_idx,
                                "function": { "arguments": arguments_delta }
                            }]
                        },
                        "finish_reason": null
                    }]),
                    None,
                )
            }
            IrStreamEvent::UsageUpdate { mode, usage } => {
                let merged = match &mut self.pending_usage {
                    Some(existing) => {
                        existing.merge(*mode, usage);
                        existing.clone()
                    }
                    None => {
                        self.pending_usage = Some(usage.clone());
                        usage.clone()
                    }
                };
                self.format_chunk(json!([]), Some(encode_chat_usage(&merged)))
            }
            IrStreamEvent::MessageStop { stop_reason } => {
                let mut out = BytesMut::new();
                let finish_bytes = self.format_chunk(
                    json!([{
                        "index": 0,
                        "delta": {},
                        "finish_reason": stop_reason_to_chat_str(*stop_reason)
                    }]),
                    self.pending_usage.as_ref().map(encode_chat_usage),
                )?;
                out.put_slice(&finish_bytes);
                out.put_slice(b"data: [DONE]\n\n");
                self.sent_done = true;
                Ok(out.freeze())
            }
            IrStreamEvent::KeepAlive => Ok(Bytes::from_static(b": ping\n\n")),
            IrStreamEvent::Error(err) => {
                let mut payload = json!({
                    "error": {
                        "message": err.message,
                        "type": err.upstream_type.clone().unwrap_or_else(|| "api_error".to_string()),
                        "code": err.upstream_code,
                    }
                });
                if let Some(param) = &err.upstream_param {
                    payload["error"]["param"] = json!(param);
                }
                let s = serde_json::to_string(&payload).unwrap_or_default();
                Ok(Bytes::from(format!("data: {s}\n\n")))
            }
        }
    }

    fn finish(&mut self) -> Result<Bytes, CanonicalError> {
        if self.sent_done {
            Ok(Bytes::new())
        } else {
            self.sent_done = true;
            Ok(Bytes::from_static(b"data: [DONE]\n\n"))
        }
    }
}

/// Zero-copy Fast-Path tap for OpenAI Chat Completions streams.
#[derive(Debug, Default)]
pub struct OpenAiChatTap {
    sse: SseParser,
    summary: TapSummary,
}

impl OpenAiChatTap {
    fn consume(&mut self, events: Vec<SseEvent>) {
        for ev in events {
            if let SseEvent::Frame(frame) = ev {
                let data = frame.data.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if let Some(err) = parse_json_error_payload(&val) {
                    self.summary.error = Some(err);
                    continue;
                }
                if self.summary.response_id.is_none() {
                    self.summary.response_id =
                        val.get("id").and_then(Value::as_str).map(str::to_string);
                }
                if self.summary.model.is_none() {
                    self.summary.model =
                        val.get("model").and_then(Value::as_str).map(str::to_string);
                }
                if let Some(fr) = val
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("finish_reason"))
                    .and_then(Value::as_str)
                {
                    self.summary.stop_reason = Some(chat_str_to_stop_reason(fr));
                }
                if let Some(u) = val.get("usage").filter(|v| !v.is_null()) {
                    let mut usage = decode_chat_usage(u);
                    usage.service_tier = val
                        .get("service_tier")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| self.summary.usage.service_tier.clone());
                    self.summary.usage = usage;
                } else if let Some(tier) = val.get("service_tier").and_then(Value::as_str) {
                    self.summary.usage.service_tier = Some(tier.to_string());
                }
            }
        }
    }
}

impl PassthroughTap for OpenAiChatTap {
    fn on_chunk(&mut self, chunk: &[u8]) {
        let events = self.sse.feed(chunk);
        self.consume(events);
    }

    fn has_stop_reason(&self) -> bool {
        self.summary.stop_reason.is_some()
    }

    fn finish(mut self: Box<Self>) -> TapSummary {
        let events = self.sse.finish();
        self.consume(events);
        self.summary
    }
}

const KNOWN_CHAT_REQUEST_KEYS: &[&str] = &[
    "model",
    "stream",
    "stream_options",
    "messages",
    "instructions",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning_effort",
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "stop",
    "seed",
    "service_tier",
    "response_format",
    "prompt_cache_key",
];

pub(crate) fn collect_extra(obj: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    let mut extra = Map::new();
    for (k, v) in obj {
        if !known.contains(&k.as_str()) {
            extra.insert(k.clone(), v.clone());
        }
    }
    extra
}

fn extract_system_blocks(
    content: Option<&Value>,
    out: &mut Vec<SystemBlock>,
) -> Result<(), CanonicalError> {
    let Some(val) = content else {
        return Ok(());
    };
    match val {
        Value::String(s) => out.push(SystemBlock {
            text: s.clone(),
            cache_hint: None,
        }),
        Value::Array(arr) => {
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    out.push(SystemBlock {
                        text: t.to_string(),
                        cache_hint: None,
                    });
                }
            }
        }
        Value::Null => {}
        _ => {
            return Err(CanonicalError::bad_request(
                "system message content must be string or array",
            ));
        }
    }
    Ok(())
}

fn parse_user_content(content: Option<&Value>) -> Result<Vec<ContentPart>, CanonicalError> {
    let Some(val) = content else {
        return Ok(Vec::new());
    };
    match val {
        Value::String(s) => Ok(vec![ContentPart::Text {
            text: s.clone(),
            cache_hint: None,
        }]),
        Value::Array(arr) => {
            let mut parts = Vec::with_capacity(arr.len());
            for item in arr {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("text");
                match kind {
                    "text" | "input_text" => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            parts.push(ContentPart::Text {
                                text: t.to_string(),
                                cache_hint: None,
                            });
                        }
                    }
                    "file" => parts.push(crate::common::openai_file_part(&item["file"])?),
                    "image_url" => {
                        let url_obj = item.get("image_url").ok_or_else(|| {
                            CanonicalError::bad_request("image_url part missing 'image_url'")
                        })?;
                        let url = match url_obj {
                            Value::String(s) => s.as_str(),
                            Value::Object(o) => o
                                .get("url")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    CanonicalError::bad_request("image_url object missing 'url'")
                                })?,
                            _ => {
                                return Err(CanonicalError::bad_request(
                                    "invalid image_url structure",
                                ));
                            }
                        };
                        let detail = url_obj
                            .get("detail")
                            .and_then(Value::as_str)
                            .and_then(|d| match d {
                                "low" => Some(ImageDetail::Low),
                                "high" => Some(ImageDetail::High),
                                "auto" => Some(ImageDetail::Auto),
                                _ => None,
                            });
                        parts.push(ContentPart::Image {
                            source: parse_image_url_source(url),
                            detail,
                            cache_hint: None,
                        });
                    }
                    _ => {}
                }
            }
            Ok(parts)
        }
        _ => Err(CanonicalError::bad_request(
            "user message content must be string or array",
        )),
    }
}

fn parse_assistant_content(val: &Value) -> Result<Vec<ContentPart>, CanonicalError> {
    match val {
        Value::Null => Ok(Vec::new()),
        Value::String(s) => {
            if s.is_empty() {
                Ok(Vec::new())
            } else {
                Ok(vec![ContentPart::Text {
                    text: s.clone(),
                    cache_hint: None,
                }])
            }
        }
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    parts.push(ContentPart::Text {
                        text: t.to_string(),
                        cache_hint: None,
                    });
                }
            }
            Ok(parts)
        }
        _ => Err(CanonicalError::bad_request(
            "assistant content must be string, array, or null",
        )),
    }
}

fn parse_tool_result_content(
    content: Option<&Value>,
) -> Result<Vec<ToolResultContent>, CanonicalError> {
    let Some(val) = content else {
        return Ok(Vec::new());
    };
    match val {
        Value::String(s) => Ok(vec![ToolResultContent::Text { text: s.clone() }]),
        Value::Array(arr) => {
            let mut out = Vec::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    out.push(ToolResultContent::Text {
                        text: t.to_string(),
                    });
                }
            }
            Ok(out)
        }
        other => Ok(vec![ToolResultContent::Text {
            text: other.to_string(),
        }]),
    }
}

fn parse_chat_tools(val: Option<&Value>) -> Result<Vec<ToolSpec>, CanonicalError> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut tools = Vec::with_capacity(arr.len());
    for item in arr {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind == "function" {
            let func = item
                .get("function")
                .and_then(Value::as_object)
                .ok_or_else(|| CanonicalError::bad_request("tool missing 'function' object"))?;
            let name = func
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("tool.function missing 'name'"))?
                .to_string();
            let description = func
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            let parameters_schema = func
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let strict = func.get("strict").and_then(Value::as_bool);
            tools.push(ToolSpec::Function {
                name,
                description,
                parameters_schema,
                strict,
                cache_hint: None,
            });
        } else {
            tools.push(ToolSpec::ProviderNative {
                protocol: Protocol::OpenAiChat,
                raw: item.clone(),
            });
        }
    }
    Ok(tools)
}

fn parse_chat_tool_choice(val: Option<&Value>) -> Result<ToolChoice, CanonicalError> {
    let Some(v) = val else {
        return Ok(ToolChoice::Auto);
    };
    match v {
        Value::String(s) => match s.as_str() {
            "auto" => Ok(ToolChoice::Auto),
            "none" => Ok(ToolChoice::None),
            "required" => Ok(ToolChoice::Required),
            _ => Err(CanonicalError::bad_request(format!(
                "unsupported tool_choice '{s}'"
            ))),
        },
        Value::Object(obj) => {
            if let Some(name) = obj
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
            {
                Ok(ToolChoice::Specific {
                    name: name.to_string(),
                })
            } else {
                Ok(ToolChoice::Auto)
            }
        }
        _ => Ok(ToolChoice::Auto),
    }
}

pub(crate) fn parse_reasoning_effort(s: &str) -> Option<ReasoningEffort> {
    match s {
        "minimal" => Some(ReasoningEffort::Minimal),
        "low" => Some(ReasoningEffort::Low),
        "medium" => Some(ReasoningEffort::Medium),
        "high" => Some(ReasoningEffort::High),
        "xhigh" => Some(ReasoningEffort::XHigh),
        _ => None,
    }
}

pub(crate) fn effort_to_str(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
    }
}

fn parse_chat_generation(obj: &Map<String, Value>) -> Result<GenerationParams, CanonicalError> {
    let max_tokens = obj
        .get("max_completion_tokens")
        .or_else(|| obj.get("max_tokens"))
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let temperature = obj.get("temperature").and_then(Value::as_f64);
    let top_p = obj.get("top_p").and_then(Value::as_f64);
    let stop_sequences = match obj.get("stop") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let seed = obj.get("seed").and_then(Value::as_i64);
    let service_tier = obj
        .get("service_tier")
        .and_then(Value::as_str)
        .map(str::to_string);
    let response_format = parse_openai_response_format(obj.get("response_format"));

    Ok(GenerationParams {
        max_tokens,
        temperature,
        top_p,
        top_k: None,
        stop_sequences,
        response_format,
        seed,
        service_tier,
    })
}

pub(crate) fn parse_openai_response_format(val: Option<&Value>) -> Option<ResponseFormat> {
    let obj = val?.as_object()?;
    let kind = obj.get("type").and_then(Value::as_str)?;
    match kind {
        "text" => Some(ResponseFormat::Text),
        "json_object" => Some(ResponseFormat::JsonObject),
        "json_schema" => {
            let js = obj.get("json_schema").and_then(Value::as_object).unwrap_or(obj);
            let name = js
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("response")
                .to_string();
            let schema = js.get("schema").cloned().unwrap_or_else(|| json!({}));
            let strict = js.get("strict").and_then(Value::as_bool);
            Some(ResponseFormat::JsonSchema {
                name,
                schema,
                strict,
            })
        }
        _ => None,
    }
}

fn encode_user_parts(parts: &[ContentPart]) -> Result<Value, CanonicalError> {
    let all_text = parts
        .iter()
        .all(|p| matches!(p, ContentPart::Text { .. }));
    if all_text {
        let joined = parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        return Ok(json!(joined));
    }

    let mut arr = Vec::new();
    for p in parts {
        match p {
            ContentPart::Text { text, .. } => {
                arr.push(json!({ "type": "text", "text": text }));
            }
            ContentPart::Image { source, detail, .. } => {
                if let Some(url) = media_source_to_url(source) {
                    let mut img_obj = Map::new();
                    img_obj.insert("url".to_string(), json!(url));
                    if let Some(d) = detail {
                        let d_str = match d {
                            ImageDetail::Auto => "auto",
                            ImageDetail::Low => "low",
                            ImageDetail::High => "high",
                        };
                        img_obj.insert("detail".to_string(), json!(d_str));
                    }
                    arr.push(json!({ "type": "image_url", "image_url": Value::Object(img_obj) }));
                }
            }
            ContentPart::Document { source, filename, .. } => {
                arr.push(crate::common::encode_openai_file(source, filename.as_deref(), false)?);
            }
            _ => {}
        }
    }
    Ok(Value::Array(arr))
}

fn decode_chat_usage(val: &Value) -> NormalizedUsage {
    let prompt_tokens = val
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = val
        .get("prompt_tokens_details")
        .and_then(Value::as_object)
        .map(|d| {
            let a = d.get("cached_tokens").and_then(Value::as_u64).unwrap_or(0);
            let b = d
                .get("cached_read_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            a.max(b)
        })
        .unwrap_or(0);
    let cached_tokens = match (
        val.get("prompt_cache_hit_tokens").and_then(Value::as_u64),
        val.get("prompt_cache_miss_tokens").and_then(Value::as_u64),
    ) {
        (Some(hit), Some(miss)) if hit.checked_add(miss) == Some(prompt_tokens) => hit,
        _ => cached_tokens,
    };
    let completion_tokens = val
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = val
        .get("completion_tokens_details")
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    NormalizedUsage::from_openai(
        prompt_tokens,
        cached_tokens,
        completion_tokens,
        reasoning_tokens,
    )
}

fn encode_chat_usage(usage: &NormalizedUsage) -> Value {
    let prompt_tokens = usage.uncached_input_tokens.saturating_add(usage.cache_read_tokens);
    let completion_tokens = usage.billable_output_tokens();
    json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": prompt_tokens.saturating_add(completion_tokens),
        "prompt_tokens_details": {
            "cached_tokens": usage.cache_read_tokens
        },
        "completion_tokens_details": {
            "reasoning_tokens": usage.reasoning_tokens
        }
    })
}

fn chat_str_to_stop_reason(s: &str) -> StopReason {
    match s {
        "stop" => StopReason::EndTurn,
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    }
}

fn extract_chat_text_segments(val: &Value) -> Vec<String> {
    if let Some(text) = val.as_str() {
        if !text.is_empty() {
            return vec![text.to_string()];
        }
        return Vec::new();
    }
    if let Some(arr) = val.as_array() {
        let mut out = Vec::new();
        for block in arr {
            if let Some(s) = block.as_str() {
                if !s.is_empty() {
                    out.push(s.to_string());
                }
                continue;
            }
            if let Some(obj) = block.as_object() {
                let kind = obj.get("type").and_then(Value::as_str).unwrap_or("text");
                if (kind == "text" || kind == "output_text" || kind == "input_text")
                    && let Some(t) = obj.get("text").and_then(Value::as_str)
                    && !t.is_empty()
                {
                    out.push(t.to_string());
                }
            }
        }
        return out;
    }
    Vec::new()
}

fn stop_reason_to_chat_str(r: StopReason) -> &'static str {
    match r {
        StopReason::EndTurn | StopReason::StopSequence | StopReason::Unknown => "stop",
        StopReason::MaxTokens => "length",
        StopReason::ToolUse => "tool_calls",
        StopReason::ContentFilter => "content_filter",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converted_responses_keeps_later_developer_guidance_after_the_reply() {
        let incoming = json!({
            "model":"example","instructions":"Base","input":[
                {"role":"developer","content":"Early note"},
                {"role":"user","content":"Question"},{"role":"assistant","content":"Answer"},
                {"role":"developer","content":"Late note"},{"role":"user","content":"Follow-up"},
            ],
        });
        let request = crate::openai_responses::OpenAiResponsesCodec
            .decode_request(&serde_json::to_vec(&incoming).unwrap(), &DecodeContext::default()).unwrap();
        let encoded = OpenAiChatCodec.encode_request(&request, &CapabilityFlags::default()).unwrap();
        let output: Value = serde_json::from_slice(&encoded.body).unwrap();
        assert_eq!(output["messages"][0], json!({"role":"system","content":"Base\n\nEarly note"}));
        assert_eq!(output["messages"][2]["role"], "assistant");
        assert_eq!(output["messages"][3], json!({"role":"user","content":"<system-reminder>\nLate note\n</system-reminder>"}));
        assert_eq!(output["messages"][4]["content"], "Follow-up");
    }

    #[test]
    fn decode_response_merges_multi_choice_text_and_tool_calls() {
        let codec = OpenAiChatCodec;
        let payload = serde_json::json!({
            "id": "resp_split_1",
            "model": "deepseek-v4.1-flash",
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "让我先确认你的需求：",
                        "reasoning_details": [
                            { "index": 0, "type": "reasoning.summary", "summary": "Need clarification" }
                        ]
                    }
                },
                {
                    "index": 1,
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "tool_calls": [
                            {
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "ask_user_questions",
                                    "arguments": "{\"questions\":[]}"
                                }
                            }
                        ]
                    }
                }
            ],
            "usage": { "prompt_tokens": 10, "completion_tokens": 20 }
        });

        let ir = codec
            .decode_response(payload.to_string().as_bytes())
            .expect("multi-choice response should decode cleanly");
        assert_eq!(ir.stop_reason, StopReason::ToolUse);
        assert!(ir.parts.iter().any(|p| matches!(p, ContentPart::Text { text, .. } if text.contains("确认你的需求"))));
        assert!(ir.parts.iter().any(|p| matches!(p, ContentPart::ToolCall { name, .. } if name == "ask_user_questions")));
    }

    #[test]
    fn decode_response_handles_string_error_and_responses_fallback() {
        let codec = OpenAiChatCodec;
        let err_payload = serde_json::json!({ "error": "upstream overloaded" });
        let err = codec
            .decode_response(err_payload.to_string().as_bytes())
            .expect_err("string error payload should map to CanonicalError");
        assert!(err.message.contains("upstream overloaded"));

        let resp_payload = serde_json::json!({
            "id": "resp_fb_1",
            "model": "gpt-6.1-sol",
            "output": [
                {
                    "type": "message",
                    "content": [{ "type": "output_text", "text": "已规划参数" }]
                },
                {
                    "type": "function_call",
                    "call_id": "call_fb_1",
                    "name": "generate_images",
                    "arguments": "{\"tasks\":[]}"
                }
            ]
        });
        let ir = codec
            .decode_response(resp_payload.to_string().as_bytes())
            .expect("responses fallback shape should decode cleanly");
        assert_eq!(ir.stop_reason, StopReason::ToolUse);
        assert!(ir.parts.iter().any(|p| matches!(p, ContentPart::Text { text, .. } if text == "已规划参数")));
        assert!(ir.parts.iter().any(|p| matches!(p, ContentPart::ToolCall { name, .. } if name == "generate_images")));
    }
}
