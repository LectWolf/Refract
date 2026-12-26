use std::collections::{HashMap, HashSet};

use bytes::{BufMut, Bytes, BytesMut};
use refract_ir::{
    BlockKind, CacheConfig, CanonicalError, CanonicalRequest, CanonicalResponse, CapabilityFlags,
    ContentPart, DegradePolicy, DegradeWarning, GenerationParams, IrStreamEvent, Message,
    NormalizedUsage, OpaqueReasoning, Protocol, ReasoningBlock, ReasoningConfig, ReasoningMode,
    Role, StopReason, StreamStateMachine, SystemBlock, ToolChoice, ToolResultContent, ToolSpec,
    UsageUpdateMode,
};
use serde_json::{Map, Value, json};

use crate::{
    DecodeContext, EncodedRequest, InboundCodec, OutboundCodec, PassthroughTap, StreamDecoder,
    StreamEncoder, TapSummary,
    common::{
        ReasoningProjection, encode_openai_response_format, media_source_to_url,
        parse_image_url_source, parse_json_error_payload, project_reasoning, to_json_bytes,
    },
    openai_chat::{collect_extra, effort_to_str, parse_openai_response_format, parse_reasoning_effort},
    schema::normalize_tool_call_id,
    sse::{SseEvent, SseParser},
};

/// Codec for OpenAI Responses API (`POST /v1/responses`).
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiResponsesCodec;

pub fn developer_message(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": text}],
    })
}

impl InboundCodec for OpenAiResponsesCodec {
    fn protocol(&self) -> Protocol {
        Protocol::OpenAiResponses
    }

    fn decode_request(
        &self,
        raw: &[u8],
        ctx: &DecodeContext,
    ) -> Result<CanonicalRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid Responses JSON body: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = ctx
            .request_model_override
            .clone()
            .or_else(|| obj.get("model").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| CanonicalError::bad_request("missing 'model' field"))?;

        let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

        let mut system = Vec::new();
        if let Some(instr) = obj.get("instructions").and_then(Value::as_str)
            && !instr.is_empty()
        {
            system.push(SystemBlock {
                text: instr.to_string(),
                cache_hint: None,
            });
        }

        let mut messages = Vec::new();
        if let Some(input) = obj.get("input") {
            match input {
                Value::String(s) => {
                    messages.push(Message {
                        role: Role::User,
                        parts: vec![ContentPart::Text {
                            text: s.clone(),
                            cache_hint: None,
                        }],
                    });
                }
                Value::Array(items) => {
                    for item in items {
                        decode_input_item(item, &mut messages)?;
                    }
                }
                _ => {
                    return Err(CanonicalError::bad_request(
                        "Responses 'input' must be string or array",
                    ));
                }
            }
        }

        let tools = parse_responses_tools(obj.get("tools"))?;
        let tool_choice = parse_responses_tool_choice(obj.get("tool_choice"))?;
        let parallel_tool_calls = obj.get("parallel_tool_calls").and_then(Value::as_bool);

        let include_encrypted = obj
            .get("include")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|v| v.as_str() == Some("reasoning.encrypted_content"))
            });

        let reasoning = obj
            .get("reasoning")
            .and_then(Value::as_object)
            .map(|r| ReasoningConfig {
                mode: ReasoningMode::Enabled,
                effort: r
                    .get("effort")
                    .and_then(Value::as_str)
                    .and_then(parse_reasoning_effort),
                budget_tokens: None,
                include_encrypted,
            });

        let response_format = obj
            .get("text")
            .and_then(|t| t.get("format"))
            .and_then(|f| parse_openai_response_format(Some(f)));

        let generation = GenerationParams {
            max_tokens: obj
                .get("max_output_tokens")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            temperature: obj.get("temperature").and_then(Value::as_f64),
            top_p: obj.get("top_p").and_then(Value::as_f64),
            top_k: None,
            stop_sequences: Vec::new(),
            response_format,
            seed: None,
            service_tier: obj
                .get("service_tier")
                .and_then(Value::as_str)
                .map(str::to_string),
        };

        let cache = CacheConfig {
            prompt_cache_key: obj
                .get("prompt_cache_key")
                .and_then(Value::as_str)
                .map(str::to_string),
            cached_content_id: None,
        };

        let extra = collect_extra(obj, KNOWN_RESPONSES_REQUEST_KEYS);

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
        let mut output = Vec::new();
        let mut text_parts = Vec::new();
        let mut idx = 0usize;

        for part in &resp.parts {
            match part {
                ContentPart::Reasoning(rb) => {
                    let mut item = Map::new();
                    item.insert("id".to_string(), json!(format!("rs_{idx}")));
                    item.insert("type".to_string(), json!("reasoning"));
                    item.insert("status".to_string(), json!("completed"));
                    let summary = rb
                        .text
                        .as_deref()
                        .filter(|t| !t.is_empty())
                        .map(|t| vec![json!({ "type": "summary_text", "text": t })])
                        .unwrap_or_default();
                    item.insert("summary".to_string(), Value::Array(summary));
                    if let Some(OpaqueReasoning::OpenAiEncrypted(enc)) = &rb.opaque {
                        item.insert("encrypted_content".to_string(), json!(enc));
                    }
                    output.push(Value::Object(item));
                    idx += 1;
                }
                ContentPart::Text { text, .. } => {
                    text_parts.push(json!({
                        "type": "output_text",
                        "text": text,
                        "annotations": [],
                    }));
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments_json,
                    ..
                } => {
                    if !text_parts.is_empty() {
                        output.push(json!({
                            "id": format!("msg_{idx}"),
                            "type": "message",
                            "status": "completed",
                            "role": "assistant",
                            "content": std::mem::take(&mut text_parts),
                        }));
                        idx += 1;
                    }
                    output.push(json!({
                        "id": format!("fc_{idx}"),
                        "type": "function_call",
                        "status": "completed",
                        "call_id": normalize_tool_call_id(id, Protocol::OpenAiResponses),
                        "name": name,
                        "arguments": arguments_json,
                    }));
                    idx += 1;
                }
                _ => {}
            }
        }

        if !text_parts.is_empty() {
            output.push(json!({
                "id": format!("msg_{idx}"),
                "type": "message",
                "status": "completed",
                "role": "assistant",
                "content": text_parts,
            }));
        }

        let status = match resp.stop_reason {
            StopReason::MaxTokens | StopReason::ContentFilter => "incomplete",
            _ => "completed",
        };

        let payload = json!({
            "id": resp.id,
            "object": "response",
            "model": resp.model,
            "status": status,
            "output": output,
            "usage": encode_responses_usage(&resp.usage),
        });
        to_json_bytes(&payload)
    }

    fn new_stream_encoder(&self) -> Box<dyn StreamEncoder> {
        Box::new(OpenAiResponsesStreamEncoder::default())
    }
}

impl OutboundCodec for OpenAiResponsesCodec {
    fn protocol(&self) -> Protocol {
        Protocol::OpenAiResponses
    }

    fn encode_request(
        &self,
        req: &CanonicalRequest,
        caps: &CapabilityFlags,
    ) -> Result<EncodedRequest, CanonicalError> {
        let mut warnings = Vec::new();
        let mut input = Vec::new();

        for msg in &req.messages {
            match msg.role {
                Role::System | Role::Developer => {
                    let content = msg.parts.iter().filter_map(|part| match part {
                        ContentPart::Text { text, .. } => Some(json!({"type": "input_text", "text": text})),
                        _ => None,
                    }).collect::<Vec<_>>();
                    let role = if msg.role == Role::System { "system" } else { "developer" };
                    input.push(json!({"type": "message", "role": role, "content": content}));
                }
                Role::User => {
                    let mut content = Vec::new();
                    for part in &msg.parts {
                        match part {
                            ContentPart::Text { text, .. } => {
                                content.push(json!({ "type": "input_text", "text": text }));
                            }
                            ContentPart::Image { source, detail, .. } => {
                                if let Some(url) = media_source_to_url(source) {
                                    let mut obj = Map::new();
                                    obj.insert("type".to_string(), json!("input_image"));
                                    obj.insert("image_url".to_string(), json!(url));
                                    if let Some(d) = detail {
                                        obj.insert(
                                            "detail".to_string(),
                                            json!(format!("{d:?}").to_lowercase()),
                                        );
                                    }
                                    content.push(Value::Object(obj));
                                }
                            }
                            ContentPart::Document { source, filename, .. } => {
                                content.push(crate::common::encode_openai_file(source, filename.as_deref(), true)?);
                            }
                            _ => {}
                        }
                    }
                    input.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": content,
                    }));
                }
                Role::Assistant => {
                    let mut text_items = Vec::new();
                    let flush_text = |items: &mut Vec<Value>, out: &mut Vec<Value>| {
                        if !items.is_empty() {
                            out.push(json!({
                                "type": "message",
                                "role": "assistant",
                                "content": std::mem::take(items),
                            }));
                        }
                    };

                    for part in &msg.parts {
                        match part {
                            ContentPart::Reasoning(rb) => {
                                match project_reasoning(
                                    rb,
                                    Protocol::OpenAiResponses,
                                    req.reasoning_roundtrip,
                                ) {
                                    ReasoningProjection::SameOrigin(b) => {
                                        if let Some(OpaqueReasoning::OpenAiEncrypted(enc)) =
                                            &b.opaque
                                        {
                                            flush_text(&mut text_items, &mut input);
                                            let summary = b
                                                .text
                                                .as_deref()
                                                .filter(|t| !t.is_empty())
                                                .map(|t| {
                                                    vec![json!({
                                                        "type": "summary_text",
                                                        "text": t,
                                                    })]
                                                })
                                                .unwrap_or_default();
                                            input.push(json!({
                                                "type": "reasoning",
                                                "summary": summary,
                                                "encrypted_content": enc,
                                            }));
                                        }
                                    }
                                    ReasoningProjection::TextFallback(t) => {
                                        text_items.push(json!({
                                            "type": "output_text",
                                            "text": format!("<thinking>\n{t}\n</thinking>"),
                                        }));
                                    }
                                    ReasoningProjection::Skip => {}
                                }
                            }
                            ContentPart::Text { text, .. } => {
                                text_items.push(json!({
                                    "type": "output_text",
                                    "text": text,
                                }));
                            }
                            ContentPart::ToolCall {
                                id,
                                name,
                                arguments_json,
                                ..
                            } => {
                                flush_text(&mut text_items, &mut input);
                                input.push(json!({
                                    "type": "function_call",
                                    "call_id": normalize_tool_call_id(
                                        id,
                                        Protocol::OpenAiResponses,
                                    ),
                                    "name": name,
                                    "arguments": arguments_json,
                                }));
                            }
                            _ => {}
                        }
                    }
                    flush_text(&mut text_items, &mut input);
                }
                Role::Tool => {
                    for part in &msg.parts {
                        if let ContentPart::ToolResult {
                            tool_call_id,
                            content,
                            ..
                        } = part
                        {
                            let output = content
                                .iter()
                                .filter_map(|c| match c {
                                    ToolResultContent::Text { text } => Some(text.as_str()),
                                    ToolResultContent::Image { .. } => None,
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            input.push(json!({
                                "type": "function_call_output",
                                "call_id": normalize_tool_call_id(
                                    tool_call_id,
                                    Protocol::OpenAiResponses,
                                ),
                                "output": output,
                            }));
                        }
                    }
                }
            }
        }

        let mut root = Map::new();
        root.insert("model".to_string(), json!(req.model));
        root.insert("stream".to_string(), json!(req.stream));
        if !req.system.is_empty() {
            let joined = req
                .system
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            root.insert("instructions".to_string(), json!(joined));
        }
        root.insert("input".to_string(), Value::Array(input));

        if !req.tools.is_empty() {
            let mut tools = Vec::new();
            for tool in &req.tools {
                match tool {
                    ToolSpec::Function {
                        name,
                        description,
                        parameters_schema,
                        strict,
                        ..
                    } => {
                        let mut obj = Map::new();
                        obj.insert("type".to_string(), json!("function"));
                        obj.insert("name".to_string(), json!(name));
                        if let Some(d) = description {
                            obj.insert("description".to_string(), json!(d));
                        }
                        obj.insert("parameters".to_string(), parameters_schema.clone());
                        if let Some(s) = strict
                            && caps.strict_tool_schema
                        {
                            obj.insert("strict".to_string(), json!(s));
                        }
                        tools.push(Value::Object(obj));
                    }
                    ToolSpec::ProviderNative { protocol, raw } => {
                        if *protocol == Protocol::OpenAiResponses {
                            tools.push(raw.clone());
                        } else if req.degrade_policy == DegradePolicy::Strict {
                            return Err(CanonicalError::capability_unsupported(
                                "provider native tool is incompatible with OpenAI Responses",
                            ));
                        } else {
                            warnings.push(DegradeWarning::new(
                                "native_tool_dropped",
                                "tools",
                                "dropped incompatible provider-native tool for OpenAI Responses",
                            ));
                        }
                    }
                }
            }
            if !tools.is_empty() {
                root.insert("tools".to_string(), Value::Array(tools));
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
                            json!({ "type": "function", "name": name }),
                        );
                    }
                }
            }
        }

        if let Some(ptc) = req.parallel_tool_calls {
            root.insert("parallel_tool_calls".to_string(), json!(ptc));
        }

        if let Some(rc) = &req.reasoning
            && !matches!(rc.mode, ReasoningMode::Disabled)
        {
            let mut r_obj = Map::new();
            if let Some(effort) = rc.effort {
                r_obj.insert("effort".to_string(), json!(effort_to_str(effort)));
            }
            r_obj.insert("summary".to_string(), json!("auto"));
            root.insert("reasoning".to_string(), Value::Object(r_obj));
            if rc.include_encrypted {
                root.insert(
                    "include".to_string(),
                    json!(["reasoning.encrypted_content"]),
                );
            }
        }

        if let Some(max_tokens) = req.generation.max_tokens {
            root.insert("max_output_tokens".to_string(), json!(max_tokens));
        }
        if let Some(temp) = req.generation.temperature {
            root.insert("temperature".to_string(), json!(temp));
        }
        if let Some(top_p) = req.generation.top_p {
            root.insert("top_p".to_string(), json!(top_p));
        }
        if let Some(fmt) = &req.generation.response_format {
            root.insert(
                "text".to_string(),
                json!({ "format": encode_openai_response_format(fmt) }),
            );
        }
        if let Some(tier) = &req.generation.service_tier {
            root.insert("service_tier".to_string(), json!(tier));
        }
        if let Some(key) = &req.cache.prompt_cache_key {
            root.insert("prompt_cache_key".to_string(), json!(key));
        }
        if let Some(retention) = req.extra.get("prompt_cache_retention").and_then(Value::as_str) {
            root.insert("prompt_cache_retention".to_string(), json!(retention));
        }

        Ok(EncodedRequest {
            body: to_json_bytes(&Value::Object(root))?,
            path_suffix: Some("/v1/responses".to_string()),
            extra_headers: Vec::new(),
            warnings,
        })
    }

    fn decode_response(&self, raw: &[u8]) -> Result<CanonicalResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid Responses JSON: {e}")))?;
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
        let mut has_tool_call = false;
        if let Some(output) = root.get("output").and_then(Value::as_array) {
            for item in output {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
                match kind {
                    "reasoning" => {
                        let text = extract_reasoning_summary(item);
                        let opaque = item
                            .get("encrypted_content")
                            .and_then(Value::as_str)
                            .map(|s| OpaqueReasoning::OpenAiEncrypted(s.to_string()));
                        if text.is_some() || opaque.is_some() {
                            parts.push(ContentPart::Reasoning(ReasoningBlock {
                                origin: Protocol::OpenAiResponses,
                                text,
                                opaque,
                            }));
                        }
                    }
                    "message" => {
                        if let Some(content) = item.get("content").and_then(Value::as_array) {
                            for c in content {
                                if let Some(t) = c.get("text").and_then(Value::as_str)
                                    && !t.is_empty()
                                {
                                    parts.push(ContentPart::Text {
                                        text: t.to_string(),
                                        cache_hint: None,
                                    });
                                }
                            }
                        }
                    }
                    "function_call" => {
                        has_tool_call = true;
                        let call_id = item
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
                        parts.push(ContentPart::ToolCall {
                            id: call_id,
                            name,
                            arguments_json: args,
                            thought_signature: None,
                            cache_hint: None,
                        });
                    }
                    _ => {}
                }
            }
        }

        let stop_reason = derive_responses_stop_reason(&root, has_tool_call);
        let mut usage = root
            .get("usage")
            .map(decode_responses_usage)
            .unwrap_or_default();
        let mut seen_search = HashSet::new();
        usage.web_search_calls = count_responses_output_web_searches(
            root.get("output").and_then(Value::as_array),
            &mut seen_search,
        );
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
        Box::new(OpenAiResponsesStreamDecoder::default())
    }
}

/// Incremental SSE decoder for OpenAI Responses API streams (works with or without SSE `event:` headers).
#[derive(Debug, Default)]
pub struct OpenAiResponsesStreamDecoder {
    sse: SseParser,
    sm: StreamStateMachine,
    output_to_block: HashMap<u64, (u32, BlockKind)>,
    next_block_index: u32,
    has_tool_call: bool,
    seen_web_searches: HashSet<String>,
    web_search_calls: u32,
}

impl OpenAiResponsesStreamDecoder {
    fn handle_events(&mut self, sse_events: Vec<SseEvent>) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let mut out = Vec::new();
        for ev in sse_events {
            match ev {
                SseEvent::Comment(_) => {
                    out.extend(self.sm.push(IrStreamEvent::KeepAlive)?);
                }
                SseEvent::Frame(frame) => {
                    let data = frame.data.trim();
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    let val: Value = serde_json::from_str(data).map_err(|e| {
                        CanonicalError::codec(format!("invalid Responses SSE JSON frame: {e}"))
                    })?;

                    if let Some(err) = parse_json_error_payload(&val) {
                        out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                        continue;
                    }

                    let ev_type = val
                        .get("type")
                        .and_then(Value::as_str)
                        .or(frame.event.as_deref())
                        .unwrap_or_default();

                    match ev_type {
                        "response.created" => {
                            let resp = val.get("response").unwrap_or(&val);
                            let response_id = resp
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let model = resp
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
                        "response.output_item.added" => {
                            let output_idx =
                                val.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(item) = val.get("item") {
                                let item_type =
                                    item.get("type").and_then(Value::as_str).unwrap_or_default();
                                let kind = match item_type {
                                    "reasoning" => Some(BlockKind::Reasoning),
                                    "message" => Some(BlockKind::Text),
                                    "function_call" => {
                                        self.has_tool_call = true;
                                        let call_id = item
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
                                        Some(BlockKind::ToolCall { id: call_id, name })
                                    }
                                    _ => None,
                                };
                                if let Some(k) = kind {
                                    let block_idx = self.next_block_index;
                                    self.next_block_index += 1;
                                    self.output_to_block
                                        .insert(output_idx, (block_idx, k.clone()));
                                    out.extend(self.sm.push(IrStreamEvent::BlockStart {
                                        index: block_idx,
                                        kind: k,
                                    })?);
                                }
                            }
                        }
                        "response.reasoning_summary_text.delta" => {
                            let output_idx =
                                val.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(delta) = val.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                let block_idx = self.ensure_block(
                                    output_idx,
                                    BlockKind::Reasoning,
                                );
                                out.extend(self.sm.push(IrStreamEvent::ReasoningDelta {
                                    index: block_idx,
                                    delta: delta.to_string(),
                                })?);
                            }
                        }
                        "response.output_text.delta" => {
                            let output_idx =
                                val.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(delta) = val.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                let block_idx = self.ensure_block(output_idx, BlockKind::Text);
                                out.extend(self.sm.push(IrStreamEvent::TextDelta {
                                    index: block_idx,
                                    delta: delta.to_string(),
                                })?);
                            }
                        }
                        "response.function_call_arguments.delta" => {
                            let output_idx =
                                val.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(delta) = val.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                                && let Some((block_idx, _)) = self.output_to_block.get(&output_idx)
                            {
                                out.extend(self.sm.push(IrStreamEvent::ToolCallArgsDelta {
                                    index: *block_idx,
                                    arguments_delta: delta.to_string(),
                                })?);
                            }
                        }
                        "response.output_item.done" => {
                            let output_idx =
                                val.get("output_index").and_then(Value::as_u64).unwrap_or(0);
                            if let Some(item) = val.get("item") {
                                self.web_search_calls = self.web_search_calls.saturating_add(
                                    record_web_search_item(
                                        item,
                                        output_idx as usize,
                                        &mut self.seen_web_searches,
                                    ),
                                );
                            }
                            // Opening the next item can already have closed this block in the IR.
                            if let Some((block_idx, kind)) = self.output_to_block.remove(&output_idx)
                                && self.sm.active_block_index() == Some(block_idx)
                            {
                                if matches!(kind, BlockKind::Reasoning)
                                    && let Some(enc) = val
                                        .get("item")
                                        .and_then(|i| i.get("encrypted_content"))
                                        .and_then(Value::as_str)
                                {
                                    out.extend(self.sm.push(
                                        IrStreamEvent::ReasoningOpaqueDelta {
                                            index: block_idx,
                                            opaque: OpaqueReasoning::OpenAiEncrypted(
                                                enc.to_string(),
                                            ),
                                        },
                                    )?);
                                }
                                out.extend(self.sm.push(IrStreamEvent::BlockStop {
                                    index: block_idx,
                                })?);
                            }
                        }
                        "response.completed" | "response.done" | "response.incomplete" => {
                            if self.sm.is_finished() {
                                continue;
                            }
                            let resp = val.get("response").unwrap_or(&val);
                            if let Some(err) = parse_json_error_payload(resp) {
                                out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                                continue;
                            }
                            self.web_search_calls = self.web_search_calls.saturating_add(
                                count_responses_output_web_searches(
                                    resp.get("output").and_then(Value::as_array),
                                    &mut self.seen_web_searches,
                                ),
                            );
                            if let Some(u) = resp.get("usage").filter(|v| !v.is_null()) {
                                let mut parsed = decode_responses_usage(u);
                                parsed.web_search_calls =
                                    parsed.web_search_calls.max(self.web_search_calls);
                                parsed.service_tier = resp
                                    .get("service_tier")
                                    .and_then(Value::as_str)
                                    .map(str::to_string);
                                out.extend(self.sm.push(IrStreamEvent::UsageUpdate {
                                    mode: UsageUpdateMode::Cumulative,
                                    usage: parsed,
                                })?);
                            } else if self.web_search_calls > 0 {
                                out.extend(self.sm.push(IrStreamEvent::UsageUpdate {
                                    mode: UsageUpdateMode::Cumulative,
                                    usage: NormalizedUsage {
                                        web_search_calls: self.web_search_calls,
                                        ..NormalizedUsage::default()
                                    },
                                })?);
                            }
                            let stop_reason = derive_responses_stop_reason(resp, self.has_tool_call);
                            if !self.sm.is_finished() {
                                out.extend(
                                    self.sm.push(IrStreamEvent::MessageStop { stop_reason })?,
                                );
                            }
                        }
                        "response.failed" => {
                            let resp = val.get("response").unwrap_or(&val);
                            let err = parse_json_error_payload(resp).unwrap_or_else(|| {
                                CanonicalError::new(
                                    refract_ir::ErrorKind::UpstreamUnavailable,
                                    502,
                                    "upstream response failed",
                                )
                            });
                            out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(out)
    }

    fn ensure_block(&mut self, output_idx: u64, kind: BlockKind) -> u32 {
        if let Some((idx, _)) = self.output_to_block.get(&output_idx) {
            *idx
        } else {
            let idx = self.next_block_index;
            self.next_block_index += 1;
            self.output_to_block.insert(output_idx, (idx, kind));
            idx
        }
    }
}

impl StreamDecoder for OpenAiResponsesStreamDecoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.feed(chunk);
        self.handle_events(events)
    }

    fn finish(&mut self) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.finish();
        self.handle_events(events)
    }
}

/// Incremental SSE encoder emitting OpenAI Responses API events.
#[derive(Debug, Default)]
pub struct OpenAiResponsesStreamEncoder {
    response_id: String,
    model: String,
    seq: u64,
    next_output_index: u32,
    block_meta: HashMap<u32, (u32, String, BlockKind, String)>,
    completed_items: Vec<Value>,
    usage: Option<NormalizedUsage>,
    sent_done: bool,
}

impl OpenAiResponsesStreamEncoder {
    fn emit(&mut self, event_type: &str, mut payload: Map<String, Value>) -> Result<Bytes, CanonicalError> {
        let seq = self.seq;
        self.seq += 1;
        payload.insert("type".to_string(), json!(event_type));
        payload.insert("sequence_number".to_string(), json!(seq));
        let json_str = serde_json::to_string(&Value::Object(payload))
            .map_err(|e| CanonicalError::codec(format!("Responses SSE encode error: {e}")))?;
        let mut buf = BytesMut::with_capacity(event_type.len() + json_str.len() + 20);
        buf.put_slice(b"event: ");
        buf.put_slice(event_type.as_bytes());
        buf.put_slice(b"\ndata: ");
        buf.put_slice(json_str.as_bytes());
        buf.put_slice(b"\n\n");
        Ok(buf.freeze())
    }
}

impl StreamEncoder for OpenAiResponsesStreamEncoder {
    fn encode_event(&mut self, event: &IrStreamEvent) -> Result<Bytes, CanonicalError> {
        match event {
            IrStreamEvent::MessageStart {
                response_id,
                model,
                initial_usage,
            } => {
                self.response_id = if response_id.is_empty() {
                    "resp_refract".to_string()
                } else {
                    response_id.clone()
                };
                self.model = model.clone();
                if let Some(u) = initial_usage {
                    self.usage = Some(u.clone());
                }
                let mut payload = Map::new();
                payload.insert(
                    "response".to_string(),
                    json!({
                        "id": self.response_id,
                        "object": "response",
                        "status": "in_progress",
                        "model": self.model,
                        "output": [],
                    }),
                );
                self.emit("response.created", payload)
            }
            IrStreamEvent::BlockStart { index, kind } => {
                let output_index = self.next_output_index;
                self.next_output_index += 1;
                let item_id = format!("item_{output_index}");
                self.block_meta
                    .insert(*index, (output_index, item_id.clone(), kind.clone(), String::new()));

                let mut out = BytesMut::new();
                let item = match kind {
                    BlockKind::Text => json!({
                        "id": item_id,
                        "type": "message",
                        "status": "in_progress",
                        "role": "assistant",
                        "content": [],
                    }),
                    BlockKind::Reasoning | BlockKind::RedactedReasoning { .. } => json!({
                        "id": item_id,
                        "type": "reasoning",
                        "status": "in_progress",
                        "summary": [],
                    }),
                    BlockKind::ToolCall { id, name } => json!({
                        "id": item_id,
                        "type": "function_call",
                        "status": "in_progress",
                        "call_id": normalize_tool_call_id(id, Protocol::OpenAiResponses),
                        "name": name,
                        "arguments": "",
                    }),
                };
                let mut added = Map::new();
                added.insert("output_index".to_string(), json!(output_index));
                added.insert("item".to_string(), item);
                out.put_slice(&self.emit("response.output_item.added", added)?);

                if matches!(kind, BlockKind::Text) {
                    let mut cp = Map::new();
                    cp.insert("output_index".to_string(), json!(output_index));
                    cp.insert("content_index".to_string(), json!(0));
                    cp.insert("item_id".to_string(), json!(item_id));
                    cp.insert(
                        "part".to_string(),
                        json!({ "type": "output_text", "text": "", "annotations": [] }),
                    );
                    out.put_slice(&self.emit("response.content_part.added", cp)?);
                }
                Ok(out.freeze())
            }
            IrStreamEvent::TextDelta { index, delta } => {
                let Some((output_index, item_id, _, buf)) = self.block_meta.get_mut(index) else {
                    return Ok(Bytes::new());
                };
                let oi = *output_index;
                let iid = item_id.clone();
                buf.push_str(delta);
                let mut payload = Map::new();
                payload.insert("output_index".to_string(), json!(oi));
                payload.insert("content_index".to_string(), json!(0));
                payload.insert("item_id".to_string(), json!(iid));
                payload.insert("delta".to_string(), json!(delta));
                self.emit("response.output_text.delta", payload)
            }
            IrStreamEvent::ReasoningDelta { index, delta } => {
                let Some((output_index, item_id, _, buf)) = self.block_meta.get_mut(index) else {
                    return Ok(Bytes::new());
                };
                let oi = *output_index;
                let iid = item_id.clone();
                buf.push_str(delta);
                let mut payload = Map::new();
                payload.insert("output_index".to_string(), json!(oi));
                payload.insert("summary_index".to_string(), json!(0));
                payload.insert("item_id".to_string(), json!(iid));
                payload.insert("delta".to_string(), json!(delta));
                self.emit("response.reasoning_summary_text.delta", payload)
            }
            IrStreamEvent::ToolCallArgsDelta {
                index,
                arguments_delta,
            } => {
                let Some((output_index, item_id, _, buf)) = self.block_meta.get_mut(index) else {
                    return Ok(Bytes::new());
                };
                let oi = *output_index;
                let iid = item_id.clone();
                buf.push_str(arguments_delta);
                let mut payload = Map::new();
                payload.insert("output_index".to_string(), json!(oi));
                payload.insert("item_id".to_string(), json!(iid));
                payload.insert("delta".to_string(), json!(arguments_delta));
                self.emit("response.function_call_arguments.delta", payload)
            }
            IrStreamEvent::BlockStop { index } => {
                let Some((output_index, item_id, kind, buf)) = self.block_meta.remove(index) else {
                    return Ok(Bytes::new());
                };
                let item = match kind {
                    BlockKind::Text => json!({
                        "id": item_id,
                        "type": "message",
                        "status": "completed",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": buf, "annotations": [] }],
                    }),
                    BlockKind::Reasoning | BlockKind::RedactedReasoning { .. } => json!({
                        "id": item_id,
                        "type": "reasoning",
                        "status": "completed",
                        "summary": if buf.is_empty() {
                            json!([])
                        } else {
                            json!([{ "type": "summary_text", "text": buf }])
                        },
                    }),
                    BlockKind::ToolCall { id, name } => json!({
                        "id": item_id,
                        "type": "function_call",
                        "status": "completed",
                        "call_id": normalize_tool_call_id(&id, Protocol::OpenAiResponses),
                        "name": name,
                        "arguments": buf,
                    }),
                };
                self.completed_items.push(item.clone());
                let mut payload = Map::new();
                payload.insert("output_index".to_string(), json!(output_index));
                payload.insert("item".to_string(), item);
                self.emit("response.output_item.done", payload)
            }
            IrStreamEvent::ReasoningOpaqueDelta { .. } => Ok(Bytes::new()),
            IrStreamEvent::UsageUpdate { mode, usage } => {
                match &mut self.usage {
                    Some(existing) => existing.merge(*mode, usage),
                    None => self.usage = Some(usage.clone()),
                }
                Ok(Bytes::new())
            }
            IrStreamEvent::MessageStop { stop_reason } => {
                let status = match stop_reason {
                    StopReason::MaxTokens | StopReason::ContentFilter => "incomplete",
                    _ => "completed",
                };
                let mut payload = Map::new();
                payload.insert(
                    "response".to_string(),
                    json!({
                        "id": self.response_id,
                        "object": "response",
                        "status": status,
                        "model": self.model,
                        "output": self.completed_items,
                        "usage": self.usage.as_ref().map(encode_responses_usage),
                    }),
                );
                let mut out = BytesMut::new();
                out.put_slice(&self.emit("response.completed", payload)?);
                out.put_slice(b"data: [DONE]\n\n");
                self.sent_done = true;
                Ok(out.freeze())
            }
            IrStreamEvent::KeepAlive => Ok(Bytes::from_static(b": ping\n\n")),
            IrStreamEvent::Error(err) => {
                let created_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let resp_id = if self.response_id.is_empty() {
                    "resp_refract_failed".to_string()
                } else {
                    self.response_id.clone()
                };
                let mut error = json!({
                    "code": err.upstream_code.as_deref().unwrap_or("api_error"),
                    "message": err.message,
                });
                if let Some(error_type) = &err.upstream_type {
                    error["type"] = json!(error_type);
                }
                if let Some(param) = &err.upstream_param {
                    error["param"] = json!(param);
                }
                let mut payload = Map::new();
                payload.insert(
                    "response".to_string(),
                    json!({
                        "id": resp_id,
                        "object": "response",
                        "created_at": created_at,
                        "status": "failed",
                        "model": self.model,
                        "error": error,
                        "output": [],
                    }),
                );
                let mut out = BytesMut::new();
                out.put_slice(&self.emit("response.failed", payload)?);
                out.put_slice(b"data: [DONE]\n\n");
                self.sent_done = true;
                Ok(out.freeze())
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

/// Zero-copy Fast-Path tap for OpenAI Responses API streams.
#[derive(Debug, Default)]
pub struct OpenAiResponsesTap {
    sse: SseParser,
    summary: TapSummary,
    has_tool_call: bool,
    seen_web_searches: HashSet<String>,
    web_search_calls: u32,
}

impl OpenAiResponsesTap {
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
                let ev_type = val
                    .get("type")
                    .and_then(Value::as_str)
                    .or(frame.event.as_deref())
                    .unwrap_or_default();

                match ev_type {
                    "response.created" => {
                        let resp = val.get("response").unwrap_or(&val);
                        self.summary.response_id =
                            resp.get("id").and_then(Value::as_str).map(str::to_string);
                        self.summary.model =
                            resp.get("model").and_then(Value::as_str).map(str::to_string);
                    }
                    "response.output_item.added" => {
                        if val
                            .get("item")
                            .and_then(|i| i.get("type"))
                            .and_then(Value::as_str)
                            == Some("function_call")
                        {
                            self.has_tool_call = true;
                        }
                    }
                    "response.output_item.done" => {
                        let idx = val.get("output_index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if let Some(item) = val.get("item") {
                            self.web_search_calls = self.web_search_calls.saturating_add(
                                record_web_search_item(item, idx, &mut self.seen_web_searches),
                            );
                            self.summary.usage.web_search_calls =
                                self.summary.usage.web_search_calls.max(self.web_search_calls);
                        }
                    }
                    "response.completed" | "response.done" | "response.incomplete" => {
                        let resp = val.get("response").unwrap_or(&val);
                        if let Some(err) = parse_json_error_payload(resp) {
                            self.summary.error = Some(err);
                            continue;
                        }
                        self.web_search_calls = self.web_search_calls.saturating_add(
                            count_responses_output_web_searches(
                                resp.get("output").and_then(Value::as_array),
                                &mut self.seen_web_searches,
                            ),
                        );
                        if let Some(u) = resp.get("usage").filter(|v| !v.is_null()) {
                            let mut parsed = decode_responses_usage(u);
                            parsed.web_search_calls = parsed.web_search_calls.max(self.web_search_calls);
                            parsed.service_tier = resp
                                .get("service_tier")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .or_else(|| self.summary.usage.service_tier.clone());
                            self.summary.usage = parsed;
                        } else {
                            self.summary.usage.web_search_calls =
                                self.summary.usage.web_search_calls.max(self.web_search_calls);
                        }
                        self.summary.stop_reason =
                            Some(derive_responses_stop_reason(resp, self.has_tool_call));
                    }
                    "response.failed" => {
                        let resp = val.get("response").unwrap_or(&val);
                        self.summary.error = parse_json_error_payload(resp);
                    }
                    _ => {}
                }
            }
        }
    }
}

impl PassthroughTap for OpenAiResponsesTap {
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

const KNOWN_RESPONSES_REQUEST_KEYS: &[&str] = &[
    "model",
    "stream",
    "instructions",
    "input",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning",
    "include",
    "max_output_tokens",
    "temperature",
    "top_p",
    "text",
    "service_tier",
    "prompt_cache_key",
];

fn decode_input_item(
    item: &Value,
    messages: &mut Vec<Message>,
) -> Result<(), CanonicalError> {
    let obj = item
        .as_object()
        .ok_or_else(|| CanonicalError::bad_request("Responses input item must be an object"))?;
    let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("message");

    match item_type {
        "message" => {
            let role = obj.get("role").and_then(Value::as_str).unwrap_or("user");
            match role {
                "system" | "developer" => {
                    let content = &obj["content"];
                    let texts = if let Some(text) = content.as_str() {
                        vec![text]
                    } else {
                        content.as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()).collect()
                    };
                    let role = if role == "system" { Role::System } else { Role::Developer };
                    messages.push(Message {
                        role,
                        parts: texts.into_iter().map(|text| ContentPart::Text {
                            text: text.to_owned(), cache_hint: None,
                        }).collect(),
                    });
                }
                "user" | "assistant" => {
                    let parsed_role = if role == "user" {
                        Role::User
                    } else {
                        Role::Assistant
                    };
                    let mut parts = Vec::new();
                    match obj.get("content") {
                        Some(Value::String(s)) => {
                            parts.push(ContentPart::Text {
                                text: s.clone(),
                                cache_hint: None,
                            });
                        }
                        Some(Value::Array(arr)) => {
                            for c in arr {
                                let ctype = c.get("type").and_then(Value::as_str).unwrap_or("text");
                                match ctype {
                                    "input_text" | "output_text" | "text" => {
                                        if let Some(t) = c.get("text").and_then(Value::as_str) {
                                            parts.push(ContentPart::Text {
                                                text: t.to_string(),
                                                cache_hint: None,
                                            });
                                        }
                                    }
                                    "input_file" => parts.push(crate::common::openai_file_part(c)?),
                                    "input_image" => {
                                        if let Some(url) = c.get("image_url").and_then(Value::as_str)
                                        {
                                            parts.push(ContentPart::Image {
                                                source: parse_image_url_source(url),
                                                detail: c.get("detail").and_then(|d| serde_json::from_value(d.clone()).ok()),
                                                cache_hint: None,
                                            });
                                        } else {
                                            return Err(CanonicalError::capability_unsupported("图片转换需要 image_url"));
                                        }
                                    }
                                    _ => return Err(CanonicalError::capability_unsupported(
                                        format!("跨协议转换无法保留内容类型 {ctype}"),
                                    )),
                                }
                            }
                        }
                        _ => {}
                    }
                    messages.push(Message {
                        role: parsed_role,
                        parts,
                    });
                }
                _ => {}
            }
        }
        "reasoning" => {
            let text = extract_reasoning_summary(item);
            let opaque = obj
                .get("encrypted_content")
                .and_then(Value::as_str)
                .map(|s| OpaqueReasoning::OpenAiEncrypted(s.to_string()));
            if text.is_some() || opaque.is_some() {
                let part = ContentPart::Reasoning(ReasoningBlock {
                    origin: Protocol::OpenAiResponses,
                    text,
                    opaque,
                });
                push_or_append_role(messages, Role::Assistant, part);
            }
        }
        "function_call" => {
            let call_id = obj
                .get("call_id")
                .or_else(|| obj.get("id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("function_call missing 'name'"))?
                .to_string();
            let arguments_json = obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_string();
            push_or_append_role(
                messages,
                Role::Assistant,
                ContentPart::ToolCall {
                    id: call_id,
                    name,
                    arguments_json,
                    thought_signature: None,
                    cache_hint: None,
                },
            );
        }
        "function_call_output" => {
            let call_id = obj
                .get("call_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CanonicalError::bad_request("function_call_output missing 'call_id'")
                })?
                .to_string();
            let output_text = match obj.get("output") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            push_or_append_role(
                messages,
                Role::Tool,
                ContentPart::ToolResult {
                    tool_call_id: call_id,
                    name: None,
                    content: vec![ToolResultContent::Text { text: output_text }],
                    is_error: false,
                    cache_hint: None,
                },
            );
        }
        "web_search_call" => {}
        _ => return Err(CanonicalError::capability_unsupported(
            format!("该输入项需要 Responses 直连：{item_type}"),
        )),
    }
    Ok(())
}

fn push_or_append_role(messages: &mut Vec<Message>, role: Role, part: ContentPart) {
    if let Some(last) = messages.last_mut()
        && last.role == role
    {
        last.parts.push(part);
        return;
    }
    messages.push(Message {
        role,
        parts: vec![part],
    });
}

fn parse_responses_tools(val: Option<&Value>) -> Result<Vec<ToolSpec>, CanonicalError> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if item.get("type").and_then(Value::as_str) == Some("function") {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("Responses function tool missing 'name'"))?
                .to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            let parameters_schema = item
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let strict = item.get("strict").and_then(Value::as_bool);
            out.push(ToolSpec::Function {
                name,
                description,
                parameters_schema,
                strict,
                cache_hint: None,
            });
        } else {
            out.push(ToolSpec::ProviderNative {
                protocol: Protocol::OpenAiResponses,
                raw: item.clone(),
            });
        }
    }
    Ok(out)
}

fn parse_responses_tool_choice(val: Option<&Value>) -> Result<ToolChoice, CanonicalError> {
    let Some(v) = val else {
        return Ok(ToolChoice::Auto);
    };
    match v {
        Value::String(s) => match s.as_str() {
            "auto" => Ok(ToolChoice::Auto),
            "none" => Ok(ToolChoice::None),
            "required" => Ok(ToolChoice::Required),
            _ => Ok(ToolChoice::Auto),
        },
        Value::Object(obj) => {
            if let Some(name) = obj.get("name").and_then(Value::as_str) {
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

fn extract_reasoning_summary(item: &Value) -> Option<String> {
    let arr = item.get("summary")?.as_array()?;
    let joined = arr
        .iter()
        .filter_map(|s| s.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn decode_responses_usage(val: &Value) -> NormalizedUsage {
    let input_tokens = val.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cached_tokens = val
        .get("input_tokens_details")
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
    let output_tokens = val
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = val
        .get("output_tokens_details")
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    NormalizedUsage::from_openai(input_tokens, cached_tokens, output_tokens, reasoning_tokens)
}

fn encode_responses_usage(usage: &NormalizedUsage) -> Value {
    let input_tokens = usage.uncached_input_tokens.saturating_add(usage.cache_read_tokens);
    let output_tokens = usage.billable_output_tokens();
    json!({
        "input_tokens": input_tokens,
        "input_tokens_details": {
            "cached_tokens": usage.cache_read_tokens
        },
        "output_tokens": output_tokens,
        "output_tokens_details": {
            "reasoning_tokens": usage.reasoning_tokens
        },
        "total_tokens": input_tokens.saturating_add(output_tokens)
    })
}

fn derive_responses_stop_reason(resp: &Value, has_tool_call: bool) -> StopReason {
    if has_tool_call {
        return StopReason::ToolUse;
    }
    if let Some(reason) = resp
        .get("incomplete_details")
        .and_then(|d| d.get("reason"))
        .and_then(Value::as_str)
    {
        return match reason {
            "max_output_tokens" => StopReason::MaxTokens,
            "content_filter" => StopReason::ContentFilter,
            _ => StopReason::Unknown,
        };
    }
    if resp.get("status").and_then(Value::as_str) == Some("incomplete") {
        StopReason::MaxTokens
    } else {
        StopReason::EndTurn
    }
}

fn record_web_search_item(
    item: &Value,
    fallback_index: usize,
    seen: &mut HashSet<String>,
) -> u32 {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
    if item_type != "web_search_call" && item_type != "x_search_call" {
        return 0;
    }
    let key = item
        .get("call_id")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{item_type}:{s}"))
        .unwrap_or_else(|| format!("{item_type}#idx:{fallback_index}"));
    if seen.insert(key) { 1 } else { 0 }
}

fn count_responses_output_web_searches(
    output: Option<&Vec<Value>>,
    seen: &mut HashSet<String>,
) -> u32 {
    let Some(items) = output else {
        return 0;
    };
    let mut total = 0u32;
    let mut no_id_seq = 0usize;
    for item in items {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if item_type == "web_search_call" || item_type == "x_search_call" {
            total = total.saturating_add(record_web_search_item(item, no_id_seq, seen));
            no_id_seq += 1;
        }
    }
    total
}

#[cfg(test)]
mod web_search_tests {
    use super::*;

    #[test]
    fn responses_late_item_stop_preserves_text_and_usage() {
        let sse = concat!(
            r#"data: {"type":"response.created","response":{"id":"r1"}}"#, "\n\n",
            r#"data: {"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning"}}"#, "\n\n",
            r#"data: {"type":"response.output_item.added","output_index":1,"item":{"type":"message"}}"#, "\n\n",
            r#"data: {"type":"response.output_text.delta","output_index":1,"delta":"184, 77, "}"#, "\n\n",
            r#"data: {"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","encrypted_content":"fixture"}}"#, "\n\n",
            r#"data: {"type":"response.output_text.delta","output_index":1,"delta":"312"}"#, "\n\n",
            r#"data: {"type":"response.output_item.done","output_index":1}"#, "\n\n",
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":120,"output_tokens":20}}}"#, "\n\n",
        );
        let mut decoder = OpenAiResponsesCodec.new_stream_decoder();
        let events = decoder.feed(sse.as_bytes()).unwrap();
        let text: String = events.iter().filter_map(|event| match event {
            IrStreamEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        }).collect();
        assert_eq!(text, "184, 77, 312");
        assert_eq!(events.iter().filter(|event| matches!(event, IrStreamEvent::BlockStop { index: 0 })).count(), 1);
        assert!(events.iter().any(|event| matches!(event,
            IrStreamEvent::UsageUpdate { usage, .. } if usage.uncached_input_tokens == 120 && usage.output_tokens == 20
        )));
        assert!(matches!(events.last(), Some(IrStreamEvent::MessageStop { .. })));
    }

    #[test]
    fn responses_done_preserves_usage_for_passthrough_and_conversion() {
        let event = b"event: response.done\ndata: {\"type\":\"response.done\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":120,\"output_tokens\":20}}}\n\n";
        let mut tap = Box::new(OpenAiResponsesTap::default());
        tap.on_chunk(event);
        let usage = tap.finish().usage;
        assert_eq!(usage.uncached_input_tokens, 120);
        assert_eq!(usage.output_tokens, 20);

        let mut decoder = OpenAiResponsesCodec.new_stream_decoder();
        let events = decoder.feed(event).unwrap();
        assert!(events.iter().any(|event| matches!(event,
            IrStreamEvent::UsageUpdate { usage, .. }
                if usage.uncached_input_tokens == 120 && usage.output_tokens == 20
        )));
        let duplicate = String::from_utf8_lossy(event).replace("response.done", "response.completed");
        assert!(decoder.feed(duplicate.as_bytes()).unwrap().is_empty());
    }

    #[test]
    fn responses_tap_and_decode_deduplicate_web_search_calls() {
        let sse = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"gpt-5.2\"}}\n\n",
            "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"id\":\"ws_1\",\"call_id\":\"c_1\",\"status\":\"completed\"}}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"gpt-5.2\",\"service_tier\":\"priority\",\"output\":[{\"type\":\"web_search_call\",\"id\":\"ws_1\",\"call_id\":\"c_1\"},{\"type\":\"x_search_call\",\"id\":\"xs_1\",\"call_id\":\"c_2\"}],\"usage\":{\"input_tokens\":100,\"output_tokens\":20}}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut tap = Box::new(OpenAiResponsesTap::default());
        tap.on_chunk(sse.as_bytes());
        let summary = tap.finish();
        assert_eq!(summary.usage.web_search_calls, 2);
        assert_eq!(summary.usage.service_tier.as_deref(), Some("priority"));

        let sync_body = br#"{"id":"r2","model":"gpt-5.2","output":[{"type":"web_search_call","id":"w1"},{"type":"message","content":[{"type":"output_text","text":"ok"}]}],"usage":{"input_tokens":10,"output_tokens":5}}"#;
        let resp = OpenAiResponsesCodec.decode_response(sync_body).unwrap();
        assert_eq!(resp.usage.web_search_calls, 1);
    }

    #[test]
    fn responses_failed_context_length_exceeded_maps_to_bad_request() {
        let sse = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"Input is too long: the request exceeds the model's token context limit. Compact the conversation and retry.\"}}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut tap = Box::new(OpenAiResponsesTap::default());
        tap.on_chunk(sse.as_bytes());
        let summary = tap.finish();
        let err = summary.error.expect("should parse error");
        assert_eq!(err.kind, refract_ir::ErrorKind::BadRequest);
        assert_eq!(err.http_status, 400);
        assert_eq!(err.upstream_code.as_deref(), Some("context_length_exceeded"));
    }

    #[test]
    fn responses_encoder_emits_response_failed_sse_on_error() {
        let mut enc = OpenAiResponsesStreamEncoder::default();
        let err = CanonicalError::new(refract_ir::ErrorKind::RateLimited, 429, "rate limit exceeded")
            .with_upstream_meta(Some("rate_limit_exceeded".into()), None, None);
        let bytes = enc.encode_event(&IrStreamEvent::Error(err)).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("event: response.failed\n"));
        assert!(text.contains("\"status\":\"failed\""));
        assert!(text.contains("\"output\":[]"));
        assert!(text.contains("\"sequence_number\":0"));
        assert!(text.ends_with("data: [DONE]\n\n"));
    }
}
