use std::collections::{HashMap, HashSet};

use bytes::{BufMut, Bytes, BytesMut};
use refract_ir::{
    BlockKind, CacheConfig, CacheHint, CacheTtl, CanonicalError, CanonicalRequest,
    CanonicalResponse, CapabilityFlags, ContentPart, DegradePolicy, DegradeWarning,
    GenerationParams, IrStreamEvent, MediaSource, Message, NormalizedUsage, OpaqueReasoning,
    Protocol, ReasoningBlock, ReasoningConfig, ReasoningMode, Role, StopReason, StreamStateMachine,
    SystemBlock, ToolChoice, ToolResultContent, ToolSpec, UsageUpdateMode,
};
use serde_json::{Map, Value, json};

use crate::{
    DecodeContext, EncodedRequest, InboundCodec, OutboundCodec, PassthroughTap, StreamDecoder,
    StreamEncoder, TapSummary,
    common::{ReasoningProjection, parse_json_error_payload, project_reasoning, to_json_bytes},
    openai_chat::collect_extra,
    schema::normalize_tool_call_id,
    sse::{SseEvent, SseParser},
};

/// Codec for Anthropic Messages API (`POST /v1/messages`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AnthropicCodec;

impl InboundCodec for AnthropicCodec {
    fn protocol(&self) -> Protocol {
        Protocol::AnthropicMessages
    }

    fn decode_request(
        &self,
        raw: &[u8],
        ctx: &DecodeContext,
    ) -> Result<CanonicalRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid Anthropic JSON: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = ctx
            .request_model_override
            .clone()
            .or_else(|| obj.get("model").and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| CanonicalError::bad_request("missing 'model' field"))?;

        let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

        let system = decode_system_blocks(obj.get("system"))?;

        let raw_messages = obj
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| CanonicalError::bad_request("missing 'messages' array"))?;

        let mut messages = Vec::with_capacity(raw_messages.len());
        for msg_val in raw_messages {
            let msg_obj = msg_val.as_object().ok_or_else(|| {
                CanonicalError::bad_request("message in 'messages' must be an object")
            })?;
            let role_str = msg_obj
                .get("role")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("message missing 'role'"))?;

            match role_str {
                "system" | "developer" => {
                    let role = if role_str == "system" { Role::System } else { Role::Developer };
                    messages.push(Message {
                        role,
                        parts: decode_system_blocks(msg_obj.get("content"))?.into_iter()
                            .map(|block| ContentPart::Text { text: block.text, cache_hint: block.cache_hint })
                            .collect(),
                    });
                }
                "user" => decode_anthropic_user_message(msg_obj.get("content"), &mut messages)?,
                "assistant" => {
                    let parts = decode_anthropic_assistant_content(msg_obj.get("content"))?;
                    messages.push(Message {
                        role: Role::Assistant,
                        parts,
                    });
                }
                other => {
                    return Err(CanonicalError::bad_request(format!(
                        "unsupported Anthropic role '{other}'"
                    )));
                }
            }
        }

        let tools = parse_anthropic_tools(obj.get("tools"))?;
        let tool_choice = parse_anthropic_tool_choice(obj.get("tool_choice"))?;

        let reasoning = obj
            .get("thinking")
            .and_then(Value::as_object)
            .map(|t| {
                let kind = t.get("type").and_then(Value::as_str).unwrap_or("disabled");
                let mode = match kind {
                    "enabled" => ReasoningMode::Enabled,
                    "adaptive" => ReasoningMode::Adaptive,
                    _ => ReasoningMode::Disabled,
                };
                ReasoningConfig {
                    mode,
                    effort: None,
                    budget_tokens: t
                        .get("budget_tokens")
                        .and_then(Value::as_u64)
                        .map(|v| v as u32),
                    include_encrypted: false,
                }
            });

        let generation = GenerationParams {
            max_tokens: obj
                .get("max_tokens")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            temperature: obj.get("temperature").and_then(Value::as_f64),
            top_p: obj.get("top_p").and_then(Value::as_f64),
            top_k: obj.get("top_k").and_then(Value::as_u64).map(|v| v as u32),
            stop_sequences: obj
                .get("stop_sequences")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            response_format: None,
            seed: None,
            service_tier: obj
                .get("service_tier")
                .and_then(Value::as_str)
                .map(str::to_string),
        };

        let extra = collect_extra(obj, KNOWN_ANTHROPIC_REQUEST_KEYS);

        Ok(CanonicalRequest {
            model,
            stream,
            system,
            messages,
            tools,
            tool_choice,
            parallel_tool_calls: None,
            reasoning,
            generation,
            cache: CacheConfig::default(),
            degrade_policy: ctx.default_degrade_policy,
            reasoning_roundtrip: ctx.default_reasoning_roundtrip,
            extra,
        })
    }

    fn encode_response(&self, resp: &CanonicalResponse) -> Result<Bytes, CanonicalError> {
        let mut content = Vec::new();
        for part in &resp.parts {
            match part {
                ContentPart::Reasoning(rb) => match &rb.opaque {
                    Some(OpaqueReasoning::AnthropicRedacted(data)) => {
                        content.push(json!({ "type": "redacted_thinking", "data": data }));
                    }
                    Some(OpaqueReasoning::AnthropicSignature(sig)) => {
                        content.push(json!({
                            "type": "thinking",
                            "thinking": rb.text.clone().unwrap_or_default(),
                            "signature": sig,
                        }));
                    }
                    _ => {
                        if let Some(text) = &rb.text {
                            content.push(json!({ "type": "thinking", "thinking": text }));
                        }
                    }
                },
                ContentPart::Text { text, .. } => {
                    content.push(json!({ "type": "text", "text": text }));
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments_json,
                    ..
                } => {
                    let input: Value =
                        serde_json::from_str(arguments_json).unwrap_or_else(|_| json!({}));
                    content.push(json!({
                        "type": "tool_use",
                        "id": normalize_tool_call_id(id, Protocol::AnthropicMessages),
                        "name": name,
                        "input": input,
                    }));
                }
                _ => {}
            }
        }

        let payload = json!({
            "id": resp.id,
            "type": "message",
            "role": "assistant",
            "model": resp.model,
            "content": content,
            "stop_reason": stop_reason_to_anthropic_str(resp.stop_reason),
            "stop_sequence": null,
            "usage": encode_anthropic_usage(&resp.usage),
        });
        to_json_bytes(&payload)
    }

    fn new_stream_encoder(&self) -> Box<dyn StreamEncoder> {
        Box::new(AnthropicStreamEncoder::default())
    }
}

impl OutboundCodec for AnthropicCodec {
    fn protocol(&self) -> Protocol {
        Protocol::AnthropicMessages
    }

    fn encode_request(
        &self,
        req: &CanonicalRequest,
        _caps: &CapabilityFlags,
    ) -> Result<EncodedRequest, CanonicalError> {
        let request = crate::fold_instruction_turns(req);
        let req = request.as_ref();
        let mut warnings = Vec::new();
        let mut root = Map::new();
        root.insert("model".to_string(), json!(req.model));
        root.insert("stream".to_string(), json!(req.stream));

        let max_tokens = match req.generation.max_tokens {
            Some(m) => m,
            None => {
                warnings.push(DegradeWarning::new(
                    "anthropic_default_max_tokens",
                    "max_tokens",
                    "Anthropic requires max_tokens; defaulted to 8192",
                ));
                8192
            }
        };
        root.insert("max_tokens".to_string(), json!(max_tokens));

        if !req.system.is_empty() {
            let sys_blocks: Vec<Value> = req
                .system
                .iter()
                .map(|b| {
                    let mut obj = Map::new();
                    obj.insert("type".to_string(), json!("text"));
                    obj.insert("text".to_string(), json!(b.text));
                    if let Some(hint) = &b.cache_hint {
                        obj.insert("cache_control".to_string(), encode_cache_control(hint));
                    }
                    Value::Object(obj)
                })
                .collect();
            root.insert("system".to_string(), Value::Array(sys_blocks));
        }

        // Enforce Anthropic's strict alternating user/assistant turns by merging consecutive
        // Tool + User messages into a single `role: "user"` content array.
        let mut wire_messages: Vec<(String, Vec<Value>)> = Vec::new();
        for msg in &req.messages {
            let wire_role = match msg.role {
                Role::User | Role::Tool | Role::System | Role::Developer => "user",
                Role::Assistant => "assistant",
            };
            let encoded_blocks =
                encode_anthropic_parts(msg, req.degrade_policy, req.reasoning_roundtrip, &mut warnings)?;
            if encoded_blocks.is_empty() {
                continue;
            }
            if let Some((last_role, last_blocks)) = wire_messages.last_mut()
                && last_role == wire_role
            {
                last_blocks.extend(encoded_blocks);
            } else {
                wire_messages.push((wire_role.to_string(), encoded_blocks));
            }
        }

        let msgs_json: Vec<Value> = wire_messages
            .into_iter()
            .map(|(role, blocks)| json!({ "role": role, "content": blocks }))
            .collect();
        root.insert("messages".to_string(), Value::Array(msgs_json));

        if !req.tools.is_empty() {
            let mut tools = Vec::new();
            for tool in &req.tools {
                match tool {
                    ToolSpec::Function {
                        name,
                        description,
                        parameters_schema,
                        cache_hint,
                        ..
                    } => {
                        let mut obj = Map::new();
                        obj.insert("name".to_string(), json!(name));
                        if let Some(d) = description {
                            obj.insert("description".to_string(), json!(d));
                        }
                        obj.insert("input_schema".to_string(), parameters_schema.clone());
                        if let Some(hint) = cache_hint {
                            obj.insert("cache_control".to_string(), encode_cache_control(hint));
                        }
                        tools.push(Value::Object(obj));
                    }
                    ToolSpec::ProviderNative { protocol, raw } => {
                        if *protocol == Protocol::AnthropicMessages {
                            tools.push(raw.clone());
                        } else if req.degrade_policy == DegradePolicy::Strict {
                            return Err(CanonicalError::capability_unsupported(
                                "provider native tool is incompatible with Anthropic Messages",
                            ));
                        } else {
                            warnings.push(DegradeWarning::new(
                                "native_tool_dropped",
                                "tools",
                                "dropped incompatible provider-native tool for Anthropic",
                            ));
                        }
                    }
                }
            }
            if !tools.is_empty() {
                root.insert("tools".to_string(), Value::Array(tools));
                let tc = match &req.tool_choice {
                    ToolChoice::Auto => Some(json!({ "type": "auto" })),
                    ToolChoice::Required => Some(json!({ "type": "any" })),
                    ToolChoice::None => None,
                    ToolChoice::Specific { name } => Some(json!({ "type": "tool", "name": name })),
                };
                if let Some(tc_val) = tc {
                    root.insert("tool_choice".to_string(), tc_val);
                }
            }
        }

        if let Some(rc) = &req.reasoning {
            match rc.mode {
                ReasoningMode::Disabled => {
                    root.insert("thinking".to_string(), json!({ "type": "disabled" }));
                }
                ReasoningMode::Adaptive => {
                    root.insert("thinking".to_string(), json!({ "type": "adaptive" }));
                }
                ReasoningMode::Enabled => {
                    let budget = rc.budget_tokens.unwrap_or_else(|| {
                        let default_b = match rc.effort {
                            Some(refract_ir::ReasoningEffort::Minimal) => 1024,
                            Some(refract_ir::ReasoningEffort::Low) => 2048,
                            Some(refract_ir::ReasoningEffort::Medium) => 8192,
                            Some(refract_ir::ReasoningEffort::High) => 16384,
                            Some(refract_ir::ReasoningEffort::XHigh) => 32768,
                            None => 4096,
                        };
                        default_b.min(max_tokens.saturating_sub(1).max(1024))
                    });
                    root.insert(
                        "thinking".to_string(),
                        json!({ "type": "enabled", "budget_tokens": budget }),
                    );
                }
            }
        }

        if let Some(temp) = req.generation.temperature {
            root.insert("temperature".to_string(), json!(temp));
        }
        if let Some(top_p) = req.generation.top_p {
            root.insert("top_p".to_string(), json!(top_p));
        }
        if let Some(top_k) = req.generation.top_k {
            root.insert("top_k".to_string(), json!(top_k));
        }
        if !req.generation.stop_sequences.is_empty() {
            root.insert(
                "stop_sequences".to_string(),
                json!(req.generation.stop_sequences),
            );
        }

        Ok(EncodedRequest {
            body: to_json_bytes(&Value::Object(root))?,
            path_suffix: Some("/v1/messages".to_string()),
            extra_headers: vec![("anthropic-version".to_string(), "2023-06-01".to_string())],
            warnings,
        })
    }

    fn decode_response(&self, raw: &[u8]) -> Result<CanonicalResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid Anthropic response JSON: {e}")))?;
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

        let parts = decode_anthropic_assistant_content(root.get("content"))?;
        let stop_reason = root
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(anthropic_str_to_stop_reason)
            .unwrap_or(StopReason::EndTurn);

        let mut usage = root
            .get("usage")
            .map(decode_anthropic_usage)
            .unwrap_or_default();
        if let Some(arr) = root.get("content").and_then(Value::as_array) {
            let calls = arr
                .iter()
                .filter(|b| {
                    b.get("type").and_then(Value::as_str) == Some("server_tool_use")
                        && b.get("name").and_then(Value::as_str) == Some("web_search")
                })
                .count() as u32;
            usage.web_search_calls = calls;
        }

        Ok(CanonicalResponse {
            id,
            model,
            parts,
            stop_reason,
            usage,
        })
    }

    fn new_stream_decoder(&self) -> Box<dyn StreamDecoder> {
        Box::new(AnthropicStreamDecoder::default())
    }
}

/// Incremental SSE decoder for Anthropic Messages API streams.
#[derive(Debug, Default)]
pub struct AnthropicStreamDecoder {
    sse: SseParser,
    sm: StreamStateMachine,
    closed_blocks: HashSet<u32>,
    pending_stop_reason: StopReason,
    web_search_calls: u32,
}

impl AnthropicStreamDecoder {
    fn handle_events(&mut self, events: Vec<SseEvent>) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let mut out = Vec::new();
        for ev in events {
            match ev {
                SseEvent::Comment(_) => {
                    out.extend(self.sm.push(IrStreamEvent::KeepAlive)?);
                }
                SseEvent::Frame(frame) => {
                    let data = frame.data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    let val: Value = serde_json::from_str(data).map_err(|e| {
                        CanonicalError::codec(format!("invalid Anthropic SSE JSON: {e}"))
                    })?;

                    if let Some(err) = parse_json_error_payload(&val) {
                        out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                        continue;
                    }

                    let ev_type = frame
                        .event
                        .as_deref()
                        .or_else(|| val.get("type").and_then(Value::as_str))
                        .unwrap_or_default();

                    let frame_start = out.len();
                    match ev_type {
                        "ping" => {
                            out.extend(self.sm.push(IrStreamEvent::KeepAlive)?);
                        }
                        "message_start" => {
                            let msg = val.get("message").unwrap_or(&val);
                            let response_id = msg
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let model = msg
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let initial_usage = msg.get("usage").map(decode_anthropic_usage);
                            out.extend(self.sm.push(IrStreamEvent::MessageStart {
                                response_id,
                                model,
                                initial_usage,
                            })?);
                        }
                        "content_block_start" => {
                            let index = val.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                            if let Some(cb) = val.get("content_block") {
                                let cb_type =
                                    cb.get("type").and_then(Value::as_str).unwrap_or_default();
                                if cb_type == "server_tool_use"
                                    && cb.get("name").and_then(Value::as_str) == Some("web_search")
                                {
                                    self.web_search_calls =
                                        self.web_search_calls.saturating_add(1);
                                }
                                let kind = match cb_type {
                                    "text" => Some(BlockKind::Text),
                                    "thinking" => Some(BlockKind::Reasoning),
                                    "redacted_thinking" => Some(BlockKind::RedactedReasoning {
                                        data: cb
                                            .get("data")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                    }),
                                    "tool_use" => Some(BlockKind::ToolCall {
                                        id: cb
                                            .get("id")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                        name: cb
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                    }),
                                    _ => None,
                                };
                                if let Some(k) = kind {
                                    out.extend(
                                        self.sm.push(IrStreamEvent::BlockStart { index, kind: k })?,
                                    );
                                } else {
                                    // The converted stream has no IR block for this upstream item.
                                    self.closed_blocks.insert(index);
                                }
                            }
                        }
                        "content_block_delta" => {
                            let index = val.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                            if let Some(delta) = val.get("delta") {
                                let d_type =
                                    delta.get("type").and_then(Value::as_str).unwrap_or_default();
                                match d_type {
                                    "text_delta" => {
                                        if let Some(t) = delta.get("text").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            out.extend(self.sm.push(IrStreamEvent::TextDelta {
                                                index,
                                                delta: t.to_string(),
                                            })?);
                                        }
                                    }
                                    "thinking_delta" => {
                                        if let Some(t) =
                                            delta.get("thinking").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            out.extend(self.sm.push(
                                                IrStreamEvent::ReasoningDelta {
                                                    index,
                                                    delta: t.to_string(),
                                                },
                                            )?);
                                        }
                                    }
                                    "signature_delta" => {
                                        if let Some(sig) =
                                            delta.get("signature").and_then(Value::as_str)
                                            && !sig.is_empty()
                                        {
                                            out.extend(self.sm.push(
                                                IrStreamEvent::ReasoningOpaqueDelta {
                                                    index,
                                                    opaque: OpaqueReasoning::AnthropicSignature(
                                                        sig.to_string(),
                                                    ),
                                                },
                                            )?);
                                        }
                                    }
                                    "input_json_delta" => {
                                        if let Some(pj) =
                                            delta.get("partial_json").and_then(Value::as_str)
                                            && !pj.is_empty()
                                        {
                                            out.extend(self.sm.push(
                                                IrStreamEvent::ToolCallArgsDelta {
                                                    index,
                                                    arguments_delta: pj.to_string(),
                                                },
                                            )?);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "content_block_stop" => {
                            let index = val.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                            // An upstream may close a block after starting the next one.
                            // The IR state machine has already emitted that block's stop.
                            if !self.closed_blocks.contains(&index) {
                                out.extend(self.sm.push(IrStreamEvent::BlockStop { index })?);
                            }
                        }
                        "message_delta" => {
                            if let Some(sr) = val
                                .get("delta")
                                .and_then(|d| d.get("stop_reason"))
                                .and_then(Value::as_str)
                            {
                                self.pending_stop_reason = anthropic_str_to_stop_reason(sr);
                            }
                            if let Some(u) = val.get("usage") {
                                let mut parsed = decode_anthropic_usage(u);
                                parsed.web_search_calls =
                                    parsed.web_search_calls.max(self.web_search_calls);
                                out.extend(self.sm.push(IrStreamEvent::UsageUpdate {
                                    mode: UsageUpdateMode::MergeDelta,
                                    usage: parsed,
                                })?);
                            }
                        }
                        "message_stop" if !self.sm.is_finished() => {
                            out.extend(self.sm.push(IrStreamEvent::MessageStop {
                                stop_reason: self.pending_stop_reason,
                            })?);
                        }
                        _ => {}
                    }
                    for event in &out[frame_start..] {
                        match event {
                            IrStreamEvent::BlockStart { index, .. } => {
                                self.closed_blocks.remove(index);
                            }
                            IrStreamEvent::BlockStop { index } => {
                                self.closed_blocks.insert(*index);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

impl StreamDecoder for AnthropicStreamDecoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.feed(chunk);
        self.handle_events(events)
    }

    fn finish(&mut self) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.finish();
        self.handle_events(events)
    }
}

/// Incremental SSE encoder emitting Anthropic Messages API frames.
#[derive(Debug, Default)]
pub struct AnthropicStreamEncoder {
    usage: NormalizedUsage,
    block_kinds: HashMap<u32, BlockKind>,
    sent_stop: bool,
}

impl AnthropicStreamEncoder {
    fn frame(event_type: &str, payload: &Value) -> Result<Bytes, CanonicalError> {
        let json_str = serde_json::to_string(payload)
            .map_err(|e| CanonicalError::codec(format!("Anthropic SSE encode error: {e}")))?;
        let mut buf = BytesMut::with_capacity(event_type.len() + json_str.len() + 20);
        buf.put_slice(b"event: ");
        buf.put_slice(event_type.as_bytes());
        buf.put_slice(b"\ndata: ");
        buf.put_slice(json_str.as_bytes());
        buf.put_slice(b"\n\n");
        Ok(buf.freeze())
    }
}

impl StreamEncoder for AnthropicStreamEncoder {
    fn encode_event(&mut self, event: &IrStreamEvent) -> Result<Bytes, CanonicalError> {
        match event {
            IrStreamEvent::MessageStart {
                response_id,
                model,
                initial_usage,
            } => {
                if let Some(u) = initial_usage {
                    self.usage.merge(UsageUpdateMode::MergeDelta, u);
                }
                let id = if response_id.is_empty() {
                    "msg_refract"
                } else {
                    response_id.as_str()
                };
                Self::frame(
                    "message_start",
                    &json!({
                        "type": "message_start",
                        "message": {
                            "id": id,
                            "type": "message",
                            "role": "assistant",
                            "model": model,
                            "content": [],
                            "stop_reason": null,
                            "stop_sequence": null,
                            "usage": encode_anthropic_usage(&self.usage),
                        }
                    }),
                )
            }
            IrStreamEvent::BlockStart { index, kind } => {
                self.block_kinds.insert(*index, kind.clone());
                let content_block = match kind {
                    BlockKind::Text => json!({ "type": "text", "text": "" }),
                    BlockKind::Reasoning => json!({ "type": "thinking", "thinking": "" }),
                    BlockKind::RedactedReasoning { data } => {
                        json!({ "type": "redacted_thinking", "data": data })
                    }
                    BlockKind::ToolCall { id, name } => json!({
                        "type": "tool_use",
                        "id": normalize_tool_call_id(id, Protocol::AnthropicMessages),
                        "name": name,
                        "input": {}
                    }),
                };
                Self::frame(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": content_block,
                    }),
                )
            }
            IrStreamEvent::TextDelta { index, delta } => Self::frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": { "type": "text_delta", "text": delta },
                }),
            ),
            IrStreamEvent::ReasoningDelta { index, delta } => Self::frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": { "type": "thinking_delta", "thinking": delta },
                }),
            ),
            IrStreamEvent::ReasoningOpaqueDelta { index, opaque } => match opaque {
                OpaqueReasoning::AnthropicSignature(sig) => Self::frame(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": index,
                        "delta": { "type": "signature_delta", "signature": sig },
                    }),
                ),
                _ => Ok(Bytes::new()),
            },
            IrStreamEvent::ToolCallArgsDelta {
                index,
                arguments_delta,
            } => Self::frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": { "type": "input_json_delta", "partial_json": arguments_delta },
                }),
            ),
            IrStreamEvent::BlockStop { index } => {
                self.block_kinds.remove(index);
                Self::frame(
                    "content_block_stop",
                    &json!({ "type": "content_block_stop", "index": index }),
                )
            }
            IrStreamEvent::UsageUpdate { mode, usage } => {
                self.usage.merge(*mode, usage);
                Ok(Bytes::new())
            }
            IrStreamEvent::MessageStop { stop_reason } => {
                let mut out = BytesMut::new();
                out.put_slice(&Self::frame(
                    "message_delta",
                    &json!({
                        "type": "message_delta",
                        "delta": {
                            "stop_reason": stop_reason_to_anthropic_str(*stop_reason),
                            "stop_sequence": null,
                        },
                        "usage": encode_anthropic_usage(&self.usage),
                    }),
                )?);
                out.put_slice(&Self::frame(
                    "message_stop",
                    &json!({ "type": "message_stop" }),
                )?);
                self.sent_stop = true;
                Ok(out.freeze())
            }
            IrStreamEvent::KeepAlive => Self::frame("ping", &json!({ "type": "ping" })),
            IrStreamEvent::Error(err) => Self::frame(
                "error",
                &json!({
                    "type": "error",
                    "error": {
                        "type": err.upstream_type.clone().unwrap_or_else(|| "api_error".to_string()),
                        "message": err.message,
                    }
                }),
            ),
        }
    }

    fn finish(&mut self) -> Result<Bytes, CanonicalError> {
        if self.sent_stop {
            Ok(Bytes::new())
        } else {
            self.sent_stop = true;
            Self::frame("message_stop", &json!({ "type": "message_stop" }))
        }
    }
}

/// Zero-copy Fast-Path tap for Anthropic Messages API streams.
#[derive(Debug, Default)]
pub struct AnthropicTap {
    sse: SseParser,
    summary: TapSummary,
}

impl AnthropicTap {
    fn consume(&mut self, events: Vec<SseEvent>) {
        for ev in events {
            if let SseEvent::Frame(frame) = ev {
                let data = frame.data.trim();
                if data.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if let Some(err) = parse_json_error_payload(&val) {
                    self.summary.error = Some(err);
                    continue;
                }
                let ev_type = frame
                    .event
                    .as_deref()
                    .or_else(|| val.get("type").and_then(Value::as_str))
                    .unwrap_or_default();

                match ev_type {
                    "message_start" => {
                        let msg = val.get("message").unwrap_or(&val);
                        self.summary.response_id =
                            msg.get("id").and_then(Value::as_str).map(str::to_string);
                        self.summary.model =
                            msg.get("model").and_then(Value::as_str).map(str::to_string);
                        if let Some(u) = msg.get("usage") {
                            self.summary
                                .usage
                                .merge(UsageUpdateMode::MergeDelta, &decode_anthropic_usage(u));
                        }
                    }
                    "content_block_start" => {
                        if let Some(cb) = val.get("content_block")
                            && cb.get("type").and_then(Value::as_str) == Some("server_tool_use")
                            && cb.get("name").and_then(Value::as_str) == Some("web_search")
                        {
                            self.summary.usage.web_search_calls =
                                self.summary.usage.web_search_calls.saturating_add(1);
                        }
                    }
                    "message_delta" => {
                        if let Some(sr) = val
                            .get("delta")
                            .and_then(|d| d.get("stop_reason"))
                            .and_then(Value::as_str)
                        {
                            self.summary.stop_reason = Some(anthropic_str_to_stop_reason(sr));
                        }
                        if let Some(u) = val.get("usage") {
                            self.summary
                                .usage
                                .merge(UsageUpdateMode::MergeDelta, &decode_anthropic_usage(u));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

impl PassthroughTap for AnthropicTap {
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

const KNOWN_ANTHROPIC_REQUEST_KEYS: &[&str] = &[
    "model",
    "stream",
    "max_tokens",
    "system",
    "messages",
    "tools",
    "tool_choice",
    "thinking",
    "temperature",
    "top_p",
    "top_k",
    "stop_sequences",
    "service_tier",
];

fn parse_cache_control(val: Option<&Value>) -> Option<CacheHint> {
    let obj = val?.as_object()?;
    let ttl = match obj.get("ttl").and_then(Value::as_str) {
        Some("1h") => Some(CacheTtl::Ephemeral1h),
        Some("5m") => Some(CacheTtl::Ephemeral5m),
        _ => None,
    };
    Some(CacheHint { ttl })
}

fn encode_cache_control(hint: &CacheHint) -> Value {
    match hint.ttl {
        Some(CacheTtl::Ephemeral1h) => json!({ "type": "ephemeral", "ttl": "1h" }),
        Some(CacheTtl::Ephemeral5m) => json!({ "type": "ephemeral", "ttl": "5m" }),
        None => json!({ "type": "ephemeral" }),
    }
}

fn decode_system_blocks(content: Option<&Value>) -> Result<Vec<SystemBlock>, CanonicalError> {
    match content {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(vec![SystemBlock { text: text.clone(), cache_hint: None }]),
        Some(Value::Array(parts)) => Ok(parts.iter().filter_map(|part| {
            Some(SystemBlock {
                text: part["text"].as_str()?.to_owned(),
                cache_hint: parse_cache_control(part.get("cache_control")),
            })
        }).collect()),
        _ => Err(CanonicalError::bad_request("Anthropic 'system' must be string or array")),
    }
}

fn decode_anthropic_user_message(
    content: Option<&Value>,
    out_messages: &mut Vec<Message>,
) -> Result<(), CanonicalError> {
    let Some(val) = content else {
        return Ok(());
    };
    match val {
        Value::String(s) => {
            out_messages.push(Message {
                role: Role::User,
                parts: vec![ContentPart::Text {
                    text: s.clone(),
                    cache_hint: None,
                }],
            });
        }
        Value::Array(arr) => {
            let mut tool_results = Vec::new();
            let mut user_parts = Vec::new();
            for block in arr {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("text");
                let cache_hint = parse_cache_control(block.get("cache_control"));
                match kind {
                    "text" => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            user_parts.push(ContentPart::Text {
                                text: t.to_string(),
                                cache_hint,
                            });
                        }
                    }
                    "image" => {
                        if let Some(source) = parse_anthropic_source(block.get("source")) {
                            user_parts.push(ContentPart::Image {
                                source,
                                detail: None,
                                cache_hint,
                            });
                        }
                    }
                    "document" => {
                        if let Some(source) = parse_anthropic_source(block.get("source")) {
                            let media_type = block
                                .get("source")
                                .and_then(|s| s.get("media_type"))
                                .and_then(Value::as_str)
                                .unwrap_or("application/pdf")
                                .to_string();
                            let filename = block
                                .get("title")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            user_parts.push(ContentPart::Document {
                                source,
                                media_type,
                                filename,
                                cache_hint,
                            });
                        }
                    }
                    "tool_result" => {
                        let tool_call_id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                CanonicalError::bad_request("tool_result missing 'tool_use_id'")
                            })?
                            .to_string();
                        let is_error = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let content = match block.get("content") {
                            Some(Value::String(s)) => {
                                vec![ToolResultContent::Text { text: s.clone() }]
                            }
                            Some(Value::Array(items)) => items
                                .iter()
                                .filter_map(|i| {
                                    if i.get("type").and_then(Value::as_str) == Some("text") {
                                        i.get("text").and_then(Value::as_str).map(|t| {
                                            ToolResultContent::Text {
                                                text: t.to_string(),
                                            }
                                        })
                                    } else {
                                        None
                                    }
                                })
                                .collect(),
                            _ => Vec::new(),
                        };
                        tool_results.push(ContentPart::ToolResult {
                            tool_call_id,
                            name: None,
                            content,
                            is_error,
                            cache_hint,
                        });
                    }
                    _ => {}
                }
            }
            if !tool_results.is_empty() {
                out_messages.push(Message {
                    role: Role::Tool,
                    parts: tool_results,
                });
            }
            if !user_parts.is_empty() {
                out_messages.push(Message {
                    role: Role::User,
                    parts: user_parts,
                });
            }
        }
        _ => {
            return Err(CanonicalError::bad_request(
                "Anthropic user content must be string or array",
            ));
        }
    }
    Ok(())
}

fn decode_anthropic_assistant_content(
    content: Option<&Value>,
) -> Result<Vec<ContentPart>, CanonicalError> {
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
            for block in arr {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("text");
                let cache_hint = parse_cache_control(block.get("cache_control"));
                match kind {
                    "text" => {
                        if let Some(t) = block.get("text").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            parts.push(ContentPart::Text {
                                text: t.to_string(),
                                cache_hint,
                            });
                        }
                    }
                    "thinking" => {
                        let text = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let opaque = block
                            .get("signature")
                            .and_then(Value::as_str)
                            .map(|s| OpaqueReasoning::AnthropicSignature(s.to_string()));
                        parts.push(ContentPart::Reasoning(ReasoningBlock {
                            origin: Protocol::AnthropicMessages,
                            text,
                            opaque,
                        }));
                    }
                    "redacted_thinking" => {
                        if let Some(data) = block.get("data").and_then(Value::as_str) {
                            parts.push(ContentPart::Reasoning(ReasoningBlock {
                                origin: Protocol::AnthropicMessages,
                                text: None,
                                opaque: Some(OpaqueReasoning::AnthropicRedacted(data.to_string())),
                            }));
                        }
                    }
                    "tool_use" => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let arguments_json = block
                            .get("input")
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "{}".to_string());
                        parts.push(ContentPart::ToolCall {
                            id,
                            name,
                            arguments_json,
                            thought_signature: None,
                            cache_hint,
                        });
                    }
                    _ => {}
                }
            }
            Ok(parts)
        }
        _ => Err(CanonicalError::bad_request(
            "Anthropic assistant content must be string or array",
        )),
    }
}

fn parse_anthropic_source(source: Option<&Value>) -> Option<MediaSource> {
    let obj = source?.as_object()?;
    match obj.get("type").and_then(Value::as_str)? {
        "base64" => Some(MediaSource::Base64 {
            media_type: obj
                .get("media_type")
                .and_then(Value::as_str)
                .unwrap_or("image/png")
                .to_string(),
            data: obj
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        }),
        "url" => Some(MediaSource::Url {
            url: obj
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        }),
        _ => None,
    }
}

fn parse_anthropic_tools(val: Option<&Value>) -> Result<Vec<ToolSpec>, CanonicalError> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if item.get("input_schema").is_some() {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("Anthropic tool missing 'name'"))?
                .to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            let parameters_schema = item
                .get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            out.push(ToolSpec::Function {
                name,
                description,
                parameters_schema,
                strict: None,
                cache_hint: parse_cache_control(item.get("cache_control")),
            });
        } else {
            out.push(ToolSpec::ProviderNative {
                protocol: Protocol::AnthropicMessages,
                raw: item.clone(),
            });
        }
    }
    Ok(out)
}

fn parse_anthropic_tool_choice(val: Option<&Value>) -> Result<ToolChoice, CanonicalError> {
    let Some(obj) = val.and_then(Value::as_object) else {
        return Ok(ToolChoice::Auto);
    };
    match obj.get("type").and_then(Value::as_str) {
        Some("auto") => Ok(ToolChoice::Auto),
        Some("any") => Ok(ToolChoice::Required),
        Some("none") => Ok(ToolChoice::None),
        Some("tool") => {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| CanonicalError::bad_request("tool_choice 'tool' missing 'name'"))?
                .to_string();
            Ok(ToolChoice::Specific { name })
        }
        _ => Ok(ToolChoice::Auto),
    }
}

fn encode_anthropic_parts(
    msg: &Message,
    policy: DegradePolicy,
    roundtrip: refract_ir::ReasoningRoundtripPolicy,
    warnings: &mut Vec<DegradeWarning>,
) -> Result<Vec<Value>, CanonicalError> {
    let mut blocks = Vec::new();
    for part in &msg.parts {
        match part {
            ContentPart::Text { text, cache_hint } => {
                let mut obj = Map::new();
                obj.insert("type".to_string(), json!("text"));
                obj.insert("text".to_string(), json!(text));
                if let Some(hint) = cache_hint {
                    obj.insert("cache_control".to_string(), encode_cache_control(hint));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::Image {
                source, cache_hint, ..
            } => {
                if let Some(src_json) = encode_anthropic_source(source, None) {
                    let mut obj = Map::new();
                    obj.insert("type".to_string(), json!("image"));
                    obj.insert("source".to_string(), src_json);
                    if let Some(hint) = cache_hint {
                        obj.insert("cache_control".to_string(), encode_cache_control(hint));
                    }
                    blocks.push(Value::Object(obj));
                }
            }
            ContentPart::Document {
                source,
                media_type,
                cache_hint,
                ..
            } => {
                if let Some(src_json) = encode_anthropic_source(source, Some(media_type)) {
                    let mut obj = Map::new();
                    obj.insert("type".to_string(), json!("document"));
                    obj.insert("source".to_string(), src_json);
                    if let Some(hint) = cache_hint {
                        obj.insert("cache_control".to_string(), encode_cache_control(hint));
                    }
                    blocks.push(Value::Object(obj));
                }
            }
            ContentPart::Reasoning(rb) => {
                match project_reasoning(rb, Protocol::AnthropicMessages, roundtrip) {
                    ReasoningProjection::SameOrigin(b) => match &b.opaque {
                        Some(OpaqueReasoning::AnthropicRedacted(data)) => {
                            blocks.push(json!({ "type": "redacted_thinking", "data": data }));
                        }
                        Some(OpaqueReasoning::AnthropicSignature(sig)) => {
                            blocks.push(json!({
                                "type": "thinking",
                                "thinking": b.text.clone().unwrap_or_default(),
                                "signature": sig,
                            }));
                        }
                        _ => {}
                    },
                    ReasoningProjection::TextFallback(t) => {
                        blocks.push(json!({
                            "type": "text",
                            "text": format!("<thinking>\n{t}\n</thinking>"),
                        }));
                    }
                    ReasoningProjection::Skip => {}
                }
            }
            ContentPart::ToolCall {
                id,
                name,
                arguments_json,
                cache_hint,
                ..
            } => {
                let input: Value = match serde_json::from_str::<Value>(arguments_json) {
                    Ok(v) if v.is_object() => v,
                    _ => {
                        if policy == DegradePolicy::Strict {
                            return Err(CanonicalError::bad_request(
                                "tool call arguments must be valid JSON object for Anthropic",
                            ));
                        }
                        warnings.push(DegradeWarning::new(
                            "tool_args_fallback_empty_object",
                            "tool_use.input",
                            "replaced non-object tool arguments with empty object for Anthropic",
                        ));
                        json!({})
                    }
                };
                let mut obj = Map::new();
                obj.insert("type".to_string(), json!("tool_use"));
                obj.insert(
                    "id".to_string(),
                    json!(normalize_tool_call_id(id, Protocol::AnthropicMessages)),
                );
                obj.insert("name".to_string(), json!(name));
                obj.insert("input".to_string(), input);
                if let Some(hint) = cache_hint {
                    obj.insert("cache_control".to_string(), encode_cache_control(hint));
                }
                blocks.push(Value::Object(obj));
            }
            ContentPart::ToolResult {
                tool_call_id,
                content,
                is_error,
                cache_hint,
                ..
            } => {
                let text = content
                    .iter()
                    .filter_map(|c| match c {
                        ToolResultContent::Text { text } => Some(text.as_str()),
                        ToolResultContent::Image { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut obj = Map::new();
                obj.insert("type".to_string(), json!("tool_result"));
                obj.insert(
                    "tool_use_id".to_string(),
                    json!(normalize_tool_call_id(
                        tool_call_id,
                        Protocol::AnthropicMessages
                    )),
                );
                obj.insert("content".to_string(), json!(text));
                if *is_error {
                    obj.insert("is_error".to_string(), json!(true));
                }
                if let Some(hint) = cache_hint {
                    obj.insert("cache_control".to_string(), encode_cache_control(hint));
                }
                blocks.push(Value::Object(obj));
            }
        }
    }
    Ok(blocks)
}

fn encode_anthropic_source(source: &MediaSource, fallback_mime: Option<&str>) -> Option<Value> {
    match source {
        MediaSource::Base64 { media_type, data } => Some(json!({
            "type": "base64",
            "media_type": if media_type.is_empty() {
                fallback_mime.unwrap_or("image/png")
            } else {
                media_type.as_str()
            },
            "data": data,
        })),
        MediaSource::Url { url } => Some(json!({ "type": "url", "url": url })),
        MediaSource::FileId { .. } => None,
    }
}

fn decode_anthropic_usage(val: &Value) -> NormalizedUsage {
    let input_tokens = val.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cache_read = val
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_total = val
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_creation = val.get("cache_creation").and_then(Value::as_object);
    let cache_write_5m = cache_creation
        .and_then(|c| c.get("ephemeral_5m_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_1h = cache_creation
        .and_then(|c| c.get("ephemeral_1h_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = val.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);

    NormalizedUsage::from_anthropic(
        input_tokens,
        cache_read,
        cache_write_total,
        cache_write_5m,
        cache_write_1h,
        output_tokens,
    )
}

fn encode_anthropic_usage(usage: &NormalizedUsage) -> Value {
    json!({
        "input_tokens": usage.uncached_input_tokens,
        "cache_read_input_tokens": usage.cache_read_tokens,
        "cache_creation_input_tokens": usage.cache_write_tokens,
        "cache_creation": {
            "ephemeral_5m_input_tokens": usage.cache_write_5m_tokens,
            "ephemeral_1h_input_tokens": usage.cache_write_1h_tokens,
        },
        "output_tokens": usage.billable_output_tokens(),
    })
}

fn anthropic_str_to_stop_reason(s: &str) -> StopReason {
    match s {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "tool_use" => StopReason::ToolUse,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    }
}

fn stop_reason_to_anthropic_str(r: StopReason) -> &'static str {
    match r {
        StopReason::EndTurn | StopReason::Unknown => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::ToolUse => "tool_use",
        StopReason::StopSequence => "stop_sequence",
        StopReason::ContentFilter => "refusal",
    }
}
