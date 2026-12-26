use std::collections::{HashMap, VecDeque};

use bytes::{BufMut, Bytes, BytesMut};
use refract_ir::{
    BlockKind, CacheConfig, CanonicalError, CanonicalRequest, CanonicalResponse, CapabilityFlags,
    ContentPart, DegradePolicy, DegradeWarning, GenerationParams, IrStreamEvent, MediaSource,
    Message, NormalizedUsage, OpaqueReasoning, Protocol, ReasoningBlock, ReasoningConfig,
    ReasoningEffort, ReasoningMode, ResponseFormat, Role, StopReason, StreamStateMachine,
    SystemBlock, ToolChoice, ToolResultContent, ToolSpec, UsageUpdateMode,
};
use serde_json::{Map, Value, json};

use crate::{
    DecodeContext, EncodedRequest, InboundCodec, OutboundCodec, PassthroughTap, StreamDecoder,
    StreamEncoder, TapSummary,
    common::{ReasoningProjection, parse_json_error_payload, project_reasoning, to_json_bytes},
    openai_chat::collect_extra,
    schema::sanitize_schema_for_gemini,
    sse::{SseEvent, SseParser},
};

/// Codec for Google Gemini GenAI (`generateContent` / `streamGenerateContent`).
#[derive(Debug, Default, Clone, Copy)]
pub struct GeminiCodec;

impl InboundCodec for GeminiCodec {
    fn protocol(&self) -> Protocol {
        Protocol::GeminiGenAi
    }

    fn decode_request(
        &self,
        raw: &[u8],
        ctx: &DecodeContext,
    ) -> Result<CanonicalRequest, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::bad_request(format!("invalid Gemini JSON: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| CanonicalError::bad_request("request body must be a JSON object"))?;

        let model = ctx
            .request_model_override
            .clone()
            .or_else(|| obj.get("model").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "gemini-2.5-pro".to_string());

        let mut system = Vec::new();
        if let Some(sys) = obj
            .get("systemInstruction")
            .or_else(|| obj.get("system_instruction"))
            && let Some(parts) = sys.get("parts").and_then(Value::as_array)
        {
            for p in parts {
                if let Some(t) = p.get("text").and_then(Value::as_str) {
                    system.push(SystemBlock {
                        text: t.to_string(),
                        cache_hint: None,
                    });
                }
            }
        }

        let raw_contents = obj
            .get("contents")
            .and_then(Value::as_array)
            .ok_or_else(|| CanonicalError::bad_request("Gemini request missing 'contents' array"))?;

        let mut messages = Vec::with_capacity(raw_contents.len());
        let mut fc_counter = 0usize;
        let mut pending_calls: HashMap<String, VecDeque<String>> = HashMap::new();

        for turn in raw_contents {
            let role_str = turn.get("role").and_then(Value::as_str).unwrap_or("user");
            let parts_arr = turn
                .get("parts")
                .and_then(Value::as_array)
                .ok_or_else(|| CanonicalError::bad_request("Gemini content missing 'parts'"))?;

            if role_str == "model" {
                let mut model_parts = Vec::new();
                for p in parts_arr {
                    if let Some(part) =
                        decode_gemini_part(p, &mut fc_counter, &mut pending_calls)
                    {
                        model_parts.push(part);
                    }
                }
                messages.push(Message {
                    role: Role::Assistant,
                    parts: model_parts,
                });
            } else {
                let mut tool_parts = Vec::new();
                let mut user_parts = Vec::new();
                for p in parts_arr {
                    if let Some(fr) = p
                        .get("functionResponse")
                        .or_else(|| p.get("function_response"))
                    {
                        let fn_name = fr
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown_tool")
                            .to_string();
                        let pending = pending_calls.entry(fn_name.clone()).or_default();
                        let call_id = if let Some(id) = fr.get("id").and_then(Value::as_str) {
                            pending.retain(|candidate| candidate != id);
                            id.to_owned()
                        } else {
                            pending.pop_front().unwrap_or_else(|| format!("call_{fn_name}"))
                        };
                        let resp_text = fr
                            .get("response")
                            .map(|r| {
                                r.get("result")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| r.to_string())
                            })
                            .unwrap_or_default();
                        tool_parts.push(ContentPart::ToolResult {
                            tool_call_id: call_id,
                            name: Some(fn_name),
                            content: vec![ToolResultContent::Text { text: resp_text }],
                            is_error: false,
                            cache_hint: None,
                        });
                    } else if let Some(part) =
                        decode_gemini_part(p, &mut fc_counter, &mut pending_calls)
                    {
                        user_parts.push(part);
                    }
                }
                if !tool_parts.is_empty() {
                    messages.push(Message {
                        role: Role::Tool,
                        parts: tool_parts,
                    });
                }
                if !user_parts.is_empty() {
                    messages.push(Message {
                        role: Role::User,
                        parts: user_parts,
                    });
                }
            }
        }

        let tools = parse_gemini_tools(obj.get("tools"))?;
        let tool_choice = parse_gemini_tool_choice(
            obj.get("toolConfig").or_else(|| obj.get("tool_config")),
        );

        let gen_cfg = obj
            .get("generationConfig")
            .or_else(|| obj.get("generation_config"));
        let (generation, reasoning) = parse_gemini_generation_and_reasoning(gen_cfg);

        let cache = CacheConfig {
            prompt_cache_key: None,
            cached_content_id: obj
                .get("cachedContent")
                .or_else(|| obj.get("cached_content"))
                .and_then(Value::as_str)
                .map(str::to_string),
        };

        let extra = collect_extra(obj, KNOWN_GEMINI_REQUEST_KEYS);

        Ok(CanonicalRequest {
            model,
            stream: false,
            system,
            messages,
            tools,
            tool_choice,
            parallel_tool_calls: None,
            reasoning,
            generation,
            cache,
            degrade_policy: ctx.default_degrade_policy,
            reasoning_roundtrip: ctx.default_reasoning_roundtrip,
            extra,
        })
    }

    fn encode_response(&self, resp: &CanonicalResponse) -> Result<Bytes, CanonicalError> {
        let mut parts = Vec::new();
        for part in &resp.parts {
            match part {
                ContentPart::Reasoning(rb) => {
                    let mut obj = Map::new();
                    obj.insert("thought".to_string(), json!(true));
                    obj.insert(
                        "text".to_string(),
                        json!(rb.text.clone().unwrap_or_default()),
                    );
                    if let Some(OpaqueReasoning::GeminiThoughtSignature(sig)) = &rb.opaque {
                        obj.insert("thoughtSignature".to_string(), json!(sig));
                    }
                    parts.push(Value::Object(obj));
                }
                ContentPart::Text { text, .. } => {
                    parts.push(json!({ "text": text }));
                }
                ContentPart::ToolCall {
                    id,
                    name,
                    arguments_json,
                    thought_signature,
                    ..
                } => {
                    let args: Value =
                        serde_json::from_str(arguments_json).unwrap_or_else(|_| json!({}));
                    let mut obj = Map::new();
                    obj.insert(
                        "functionCall".to_string(),
                        json!({ "id": id, "name": name, "args": args }),
                    );
                    if let Some(sig) = thought_signature {
                        obj.insert("thoughtSignature".to_string(), json!(sig));
                    }
                    parts.push(Value::Object(obj));
                }
                _ => {}
            }
        }

        let payload = json!({
            "responseId": resp.id,
            "modelVersion": resp.model,
            "candidates": [{
                "index": 0,
                "content": {
                    "role": "model",
                    "parts": parts,
                },
                "finishReason": stop_reason_to_gemini_str(resp.stop_reason),
            }],
            "usageMetadata": encode_gemini_usage(&resp.usage),
        });
        to_json_bytes(&payload)
    }

    fn new_stream_encoder(&self) -> Box<dyn StreamEncoder> {
        Box::new(GeminiStreamEncoder::default())
    }
}

impl OutboundCodec for GeminiCodec {
    fn protocol(&self) -> Protocol {
        Protocol::GeminiGenAi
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

        // Pre-index tool_call_id -> function name so cross-protocol ToolResults always carry `name`.
        let mut call_id_to_name: HashMap<String, String> = HashMap::new();
        for msg in &req.messages {
            for part in &msg.parts {
                if let ContentPart::ToolCall { id, name, .. } = part {
                    call_id_to_name.insert(id.clone(), name.clone());
                }
            }
        }

        if !req.system.is_empty() {
            let sys_parts: Vec<Value> = req
                .system
                .iter()
                .map(|b| json!({ "text": b.text }))
                .collect();
            root.insert(
                "systemInstruction".to_string(),
                json!({ "parts": sys_parts }),
            );
        }

        // Group consecutive User/Tool turns into one `role: "user"` turn for Gemini alternation.
        let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
        for msg in &req.messages {
            let wire_role = match msg.role {
                Role::User | Role::Tool | Role::System | Role::Developer => "user",
                Role::Assistant => "model",
            };
            let parts = encode_gemini_message_parts(
                msg,
                &call_id_to_name,
                req.degrade_policy,
                req.reasoning_roundtrip,
                &mut warnings,
            )?;
            if parts.is_empty() {
                continue;
            }
            if let Some((last_role, last_parts)) = contents.last_mut()
                && last_role == wire_role
            {
                last_parts.extend(parts);
            } else {
                contents.push((wire_role.to_string(), parts));
            }
        }

        let contents_json: Vec<Value> = contents
            .into_iter()
            .map(|(role, parts)| json!({ "role": role, "parts": parts }))
            .collect();
        root.insert("contents".to_string(), Value::Array(contents_json));

        if !req.tools.is_empty() {
            let mut fn_decls = Vec::new();
            let mut native_tools = Vec::new();
            for tool in &req.tools {
                match tool {
                    ToolSpec::Function {
                        name,
                        description,
                        parameters_schema,
                        ..
                    } => {
                        let (cleaned_schema, schema_warnings) =
                            sanitize_schema_for_gemini(parameters_schema, req.degrade_policy)?;
                        warnings.extend(schema_warnings);

                        let mut decl = Map::new();
                        decl.insert("name".to_string(), json!(name));
                        if let Some(d) = description {
                            decl.insert("description".to_string(), json!(d));
                        }
                        decl.insert("parameters".to_string(), cleaned_schema);
                        fn_decls.push(Value::Object(decl));
                    }
                    ToolSpec::ProviderNative { protocol, raw } => {
                        if *protocol == Protocol::GeminiGenAi {
                            native_tools.push(raw.clone());
                        } else if req.degrade_policy == DegradePolicy::Strict {
                            return Err(CanonicalError::capability_unsupported(
                                "provider native tool is incompatible with Gemini GenAI",
                            ));
                        } else {
                            warnings.push(DegradeWarning::new(
                                "native_tool_dropped",
                                "tools",
                                "dropped incompatible provider-native tool for Gemini GenAI",
                            ));
                        }
                    }
                }
            }

            let mut tools_arr = Vec::new();
            if !fn_decls.is_empty() {
                tools_arr.push(json!({ "functionDeclarations": fn_decls }));
            }
            tools_arr.extend(native_tools);

            if !tools_arr.is_empty() {
                root.insert("tools".to_string(), Value::Array(tools_arr));
                let fcc = match &req.tool_choice {
                    ToolChoice::Auto => json!({ "mode": "AUTO" }),
                    ToolChoice::None => json!({ "mode": "NONE" }),
                    ToolChoice::Required => json!({ "mode": "ANY" }),
                    ToolChoice::Specific { name } => json!({
                        "mode": "ANY",
                        "allowedFunctionNames": [name],
                    }),
                };
                root.insert(
                    "toolConfig".to_string(),
                    json!({ "functionCallingConfig": fcc }),
                );
            }
        }

        let mut gen_cfg = Map::new();
        if let Some(max_tokens) = req.generation.max_tokens {
            gen_cfg.insert("maxOutputTokens".to_string(), json!(max_tokens));
        }
        if let Some(temp) = req.generation.temperature {
            gen_cfg.insert("temperature".to_string(), json!(temp));
        }
        if let Some(top_p) = req.generation.top_p {
            gen_cfg.insert("topP".to_string(), json!(top_p));
        }
        if let Some(top_k) = req.generation.top_k {
            gen_cfg.insert("topK".to_string(), json!(top_k));
        }
        if !req.generation.stop_sequences.is_empty() {
            gen_cfg.insert(
                "stopSequences".to_string(),
                json!(req.generation.stop_sequences),
            );
        }
        if let Some(fmt) = &req.generation.response_format {
            match fmt {
                ResponseFormat::Text => {
                    gen_cfg.insert("responseMimeType".to_string(), json!("text/plain"));
                }
                ResponseFormat::JsonObject => {
                    gen_cfg.insert("responseMimeType".to_string(), json!("application/json"));
                }
                ResponseFormat::JsonSchema { schema, .. } => {
                    let (cleaned, w) = sanitize_schema_for_gemini(schema, req.degrade_policy)?;
                    warnings.extend(w);
                    gen_cfg.insert("responseMimeType".to_string(), json!("application/json"));
                    gen_cfg.insert("responseSchema".to_string(), cleaned);
                }
            }
        }
        if let Some(rc) = &req.reasoning
            && !matches!(rc.mode, ReasoningMode::Disabled)
        {
            let mut tc = Map::new();
            tc.insert("includeThoughts".to_string(), json!(true));
            if let Some(budget) = rc.budget_tokens {
                tc.insert("thinkingBudget".to_string(), json!(budget));
            } else if let Some(effort) = rc.effort {
                let budget = match effort {
                    ReasoningEffort::Minimal => 512,
                    ReasoningEffort::Low => 1024,
                    ReasoningEffort::Medium => 4096,
                    ReasoningEffort::High => 16384,
                    ReasoningEffort::XHigh => 24576,
                };
                tc.insert("thinkingBudget".to_string(), json!(budget));
            }
            gen_cfg.insert("thinkingConfig".to_string(), Value::Object(tc));
        }
        if !gen_cfg.is_empty() {
            root.insert("generationConfig".to_string(), Value::Object(gen_cfg));
        }

        if let Some(cid) = &req.cache.cached_content_id {
            root.insert("cachedContent".to_string(), json!(cid));
        }

        let action = if req.stream {
            "streamGenerateContent?alt=sse"
        } else {
            "generateContent"
        };

        Ok(EncodedRequest {
            body: to_json_bytes(&Value::Object(root))?,
            path_suffix: Some(format!("/v1beta/models/{}:{action}", req.model)),
            extra_headers: Vec::new(),
            warnings,
        })
    }

    fn decode_response(&self, raw: &[u8]) -> Result<CanonicalResponse, CanonicalError> {
        let root: Value = serde_json::from_slice(raw)
            .map_err(|e| CanonicalError::codec(format!("invalid Gemini response JSON: {e}")))?;
        if let Some(err) = parse_json_error_payload(&root) {
            return Err(err);
        }

        let id = root
            .get("responseId")
            .and_then(Value::as_str)
            .unwrap_or("gemini_resp")
            .to_string();
        let model = root
            .get("modelVersion")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let candidate = root
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .ok_or_else(|| CanonicalError::codec("Gemini response missing candidates[0]"))?;

        let mut parts = Vec::new();
        let mut has_tool_call = false;
        let mut fc_counter = 0usize;
        let mut dummy_map = HashMap::new();

        if let Some(raw_parts) = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for p in raw_parts {
                if let Some(decoded) = decode_gemini_part(p, &mut fc_counter, &mut dummy_map) {
                    if matches!(decoded, ContentPart::ToolCall { .. }) {
                        has_tool_call = true;
                    }
                    parts.push(decoded);
                }
            }
        }

        let stop_reason = if has_tool_call {
            StopReason::ToolUse
        } else {
            candidate
                .get("finishReason")
                .and_then(Value::as_str)
                .map(gemini_str_to_stop_reason)
                .unwrap_or(StopReason::EndTurn)
        };

        let usage = root
            .get("usageMetadata")
            .map(decode_gemini_usage)
            .unwrap_or_default();

        Ok(CanonicalResponse {
            id,
            model,
            parts,
            stop_reason,
            usage,
        })
    }

    fn new_stream_decoder(&self) -> Box<dyn StreamDecoder> {
        Box::new(GeminiStreamDecoder::default())
    }
}

/// Incremental SSE decoder for Google Gemini `streamGenerateContent?alt=sse`.
#[derive(Debug, Default)]
pub struct GeminiStreamDecoder {
    sse: SseParser,
    sm: StreamStateMachine,
    started: bool,
    next_block_index: u32,
    reasoning_block: Option<u32>,
    text_block: Option<u32>,
    has_tool_call: bool,
    pending_stop_reason: Option<StopReason>,
    fc_counter: usize,
}

impl GeminiStreamDecoder {
    fn handle_events(&mut self, events: Vec<SseEvent>) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let mut out = Vec::new();
        for ev in events {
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
                        CanonicalError::codec(format!("invalid Gemini SSE JSON: {e}"))
                    })?;

                    if let Some(err) = parse_json_error_payload(&val) {
                        out.extend(self.sm.push(IrStreamEvent::Error(err))?);
                        continue;
                    }

                    if !self.started {
                        self.started = true;
                        let response_id = val
                            .get("responseId")
                            .and_then(Value::as_str)
                            .unwrap_or("gemini_stream")
                            .to_string();
                        let model = val
                            .get("modelVersion")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        out.extend(self.sm.push(IrStreamEvent::MessageStart {
                            response_id,
                            model,
                            initial_usage: None,
                        })?);
                    }

                    if let Some(candidate) = val
                        .get("candidates")
                        .and_then(Value::as_array)
                        .and_then(|c| c.first())
                    {
                        if let Some(parts) = candidate
                            .get("content")
                            .and_then(|c| c.get("parts"))
                            .and_then(Value::as_array)
                        {
                            for p in parts {
                                let is_thought =
                                    p.get("thought").and_then(Value::as_bool).unwrap_or(false);
                                if let Some(text) = p.get("text").and_then(Value::as_str)
                                    && !text.is_empty()
                                {
                                    if is_thought {
                                        let idx = *self.reasoning_block.get_or_insert_with(|| {
                                            let i = self.next_block_index;
                                            self.next_block_index += 1;
                                            i
                                        });
                                        out.extend(self.sm.push(IrStreamEvent::ReasoningDelta {
                                            index: idx,
                                            delta: text.to_string(),
                                        })?);
                                        if let Some(sig) =
                                            p.get("thoughtSignature").and_then(Value::as_str)
                                        {
                                            out.extend(self.sm.push(
                                                IrStreamEvent::ReasoningOpaqueDelta {
                                                    index: idx,
                                                    opaque: OpaqueReasoning::GeminiThoughtSignature(
                                                        sig.to_string(),
                                                    ),
                                                },
                                            )?);
                                        }
                                    } else {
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
                                }

                                if let Some(fc) =
                                    p.get("functionCall").or_else(|| p.get("function_call"))
                                {
                                    self.has_tool_call = true;
                                    let name = fc
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string();
                                    let id = fc
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .map(str::to_string)
                                        .unwrap_or_else(|| {
                                            let i = self.fc_counter;
                                            self.fc_counter += 1;
                                            format!("call_{name}_{i}")
                                        });
                                    let args = fc
                                        .get("args")
                                        .map(|a| a.to_string())
                                        .unwrap_or_else(|| "{}".to_string());
                                    let idx = self.next_block_index;
                                    self.next_block_index += 1;
                                    out.extend(self.sm.push(IrStreamEvent::BlockStart {
                                        index: idx,
                                        kind: BlockKind::ToolCall { id, name },
                                    })?);
                                    out.extend(self.sm.push(IrStreamEvent::ToolCallArgsDelta {
                                        index: idx,
                                        arguments_delta: args,
                                    })?);
                                    out.extend(self.sm.push(IrStreamEvent::BlockStop {
                                        index: idx,
                                    })?);
                                }
                            }
                        }

                        if let Some(fr) = candidate.get("finishReason").and_then(Value::as_str)
                            && !fr.is_empty()
                        {
                            self.pending_stop_reason = Some(if self.has_tool_call {
                                StopReason::ToolUse
                            } else {
                                gemini_str_to_stop_reason(fr)
                            });
                        }
                    }

                    if let Some(um) = val.get("usageMetadata").filter(|v| !v.is_null()) {
                        out.extend(self.sm.push(IrStreamEvent::UsageUpdate {
                            mode: UsageUpdateMode::Cumulative,
                            usage: decode_gemini_usage(um),
                        })?);
                    }
                }
            }
        }
        Ok(out)
    }
}

impl StreamDecoder for GeminiStreamDecoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.feed(chunk);
        self.handle_events(events)
    }

    fn finish(&mut self) -> Result<Vec<IrStreamEvent>, CanonicalError> {
        let events = self.sse.finish();
        let mut out = self.handle_events(events)?;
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

/// Incremental SSE encoder emitting Gemini `streamGenerateContent?alt=sse` chunks.
#[derive(Debug, Default)]
pub struct GeminiStreamEncoder {
    response_id: String,
    model: String,
    tool_buffers: HashMap<u32, (String, String, String)>,
    pending_thought_sig: Option<String>,
    usage: NormalizedUsage,
    sent_stop: bool,
}

impl GeminiStreamEncoder {
    fn emit_chunk(&self, parts: Vec<Value>, finish_reason: Option<&str>, usage: Option<&NormalizedUsage>) -> Result<Bytes, CanonicalError> {
        let mut cand = Map::new();
        cand.insert("index".to_string(), json!(0));
        cand.insert(
            "content".to_string(),
            json!({ "role": "model", "parts": parts }),
        );
        if let Some(fr) = finish_reason {
            cand.insert("finishReason".to_string(), json!(fr));
        }

        let mut payload = Map::new();
        payload.insert("responseId".to_string(), json!(self.response_id));
        payload.insert("modelVersion".to_string(), json!(self.model));
        payload.insert("candidates".to_string(), json!([Value::Object(cand)]));
        if let Some(u) = usage {
            payload.insert("usageMetadata".to_string(), encode_gemini_usage(u));
        }

        let json_str = serde_json::to_string(&Value::Object(payload))
            .map_err(|e| CanonicalError::codec(format!("Gemini SSE encode error: {e}")))?;
        let mut buf = BytesMut::with_capacity(json_str.len() + 10);
        buf.put_slice(b"data: ");
        buf.put_slice(json_str.as_bytes());
        buf.put_slice(b"\n\n");
        Ok(buf.freeze())
    }
}

impl StreamEncoder for GeminiStreamEncoder {
    fn encode_event(&mut self, event: &IrStreamEvent) -> Result<Bytes, CanonicalError> {
        match event {
            IrStreamEvent::MessageStart {
                response_id,
                model,
                initial_usage,
            } => {
                self.response_id = if response_id.is_empty() {
                    "gemini_refract".to_string()
                } else {
                    response_id.clone()
                };
                self.model = model.clone();
                if let Some(u) = initial_usage {
                    self.usage.merge(UsageUpdateMode::MergeDelta, u);
                }
                Ok(Bytes::new())
            }
            IrStreamEvent::BlockStart { index, kind } => {
                if let BlockKind::ToolCall { id, name } = kind {
                    self.tool_buffers.insert(*index, (id.clone(), name.clone(), String::new()));
                }
                Ok(Bytes::new())
            }
            IrStreamEvent::TextDelta { delta, .. } => {
                self.emit_chunk(vec![json!({ "text": delta })], None, None)
            }
            IrStreamEvent::ReasoningDelta { delta, .. } => {
                self.emit_chunk(vec![json!({ "text": delta, "thought": true })], None, None)
            }
            IrStreamEvent::ReasoningOpaqueDelta { opaque, .. } => {
                if let OpaqueReasoning::GeminiThoughtSignature(sig) = opaque {
                    self.pending_thought_sig = Some(sig.clone());
                }
                Ok(Bytes::new())
            }
            IrStreamEvent::ToolCallArgsDelta {
                index,
                arguments_delta,
            } => {
                if let Some((_, _, buf)) = self.tool_buffers.get_mut(index) {
                    buf.push_str(arguments_delta);
                }
                Ok(Bytes::new())
            }
            IrStreamEvent::BlockStop { index } => {
                if let Some((id, name, args_raw)) = self.tool_buffers.remove(index) {
                    let args: Value =
                        serde_json::from_str(&args_raw).unwrap_or_else(|_| json!({}));
                    let mut part = Map::new();
                    part.insert(
                        "functionCall".to_string(),
                        json!({ "id": id, "name": name, "args": args }),
                    );
                    if let Some(sig) = self.pending_thought_sig.take() {
                        part.insert("thoughtSignature".to_string(), json!(sig));
                    }
                    self.emit_chunk(vec![Value::Object(part)], None, None)
                } else {
                    Ok(Bytes::new())
                }
            }
            IrStreamEvent::UsageUpdate { mode, usage } => {
                self.usage.merge(*mode, usage);
                Ok(Bytes::new())
            }
            IrStreamEvent::MessageStop { stop_reason } => {
                self.sent_stop = true;
                self.emit_chunk(
                    Vec::new(),
                    Some(stop_reason_to_gemini_str(*stop_reason)),
                    Some(&self.usage),
                )
            }
            IrStreamEvent::KeepAlive => Ok(Bytes::from_static(b": ping\n\n")),
            IrStreamEvent::Error(err) => {
                let payload = json!({
                    "error": {
                        "code": err.http_status,
                        "message": err.message,
                        "status": err.upstream_type.clone().unwrap_or_else(|| "UNAVAILABLE".to_string()),
                    }
                });
                let s = serde_json::to_string(&payload).unwrap_or_default();
                Ok(Bytes::from(format!("data: {s}\n\n")))
            }
        }
    }

    fn finish(&mut self) -> Result<Bytes, CanonicalError> {
        if self.sent_stop {
            Ok(Bytes::new())
        } else {
            self.sent_stop = true;
            self.emit_chunk(Vec::new(), Some("STOP"), Some(&self.usage))
        }
    }
}

/// Zero-copy Fast-Path tap for Google Gemini GenAI streams.
#[derive(Debug, Default)]
pub struct GeminiTap {
    sse: SseParser,
    summary: TapSummary,
    has_tool_call: bool,
}

impl GeminiTap {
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
                    self.summary.response_id = val
                        .get("responseId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                if self.summary.model.is_none() {
                    self.summary.model = val
                        .get("modelVersion")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                if let Some(cand) = val
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                {
                    if let Some(parts) = cand
                        .get("content")
                        .and_then(|c| c.get("parts"))
                        .and_then(Value::as_array)
                        && parts.iter().any(|p| {
                            p.get("functionCall").is_some() || p.get("function_call").is_some()
                        })
                    {
                        self.has_tool_call = true;
                    }
                    if let Some(fr) = cand.get("finishReason").and_then(Value::as_str)
                        && !fr.is_empty()
                    {
                        self.summary.stop_reason = Some(if self.has_tool_call {
                            StopReason::ToolUse
                        } else {
                            gemini_str_to_stop_reason(fr)
                        });
                    }
                }
                if let Some(um) = val.get("usageMetadata").filter(|v| !v.is_null()) {
                    self.summary.usage = decode_gemini_usage(um);
                }
            }
        }
    }
}

impl PassthroughTap for GeminiTap {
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

const KNOWN_GEMINI_REQUEST_KEYS: &[&str] = &[
    "model",
    "systemInstruction",
    "system_instruction",
    "contents",
    "tools",
    "toolConfig",
    "tool_config",
    "generationConfig",
    "generation_config",
    "cachedContent",
    "cached_content",
];

fn decode_gemini_part(
    p: &Value,
    fc_counter: &mut usize,
    pending_calls: &mut HashMap<String, VecDeque<String>>,
) -> Option<ContentPart> {
    if let Some(text) = p.get("text").and_then(Value::as_str) {
        let is_thought = p.get("thought").and_then(Value::as_bool).unwrap_or(false);
        if is_thought {
            let opaque = p
                .get("thoughtSignature")
                .and_then(Value::as_str)
                .map(|s| OpaqueReasoning::GeminiThoughtSignature(s.to_string()));
            return Some(ContentPart::Reasoning(ReasoningBlock {
                origin: Protocol::GeminiGenAi,
                text: Some(text.to_string()),
                opaque,
            }));
        }
        return Some(ContentPart::Text {
            text: text.to_string(),
            cache_hint: None,
        });
    }

    if let Some(inline) = p.get("inlineData").or_else(|| p.get("inline_data")) {
        let mime = inline
            .get("mimeType")
            .or_else(|| inline.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or("application/octet-stream");
        let data = inline
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let source = MediaSource::Base64 {
            media_type: mime.to_string(),
            data,
        };
        if mime.starts_with("image/") {
            return Some(ContentPart::Image {
                source,
                detail: None,
                cache_hint: None,
            });
        }
        return Some(ContentPart::Document {
            source,
            media_type: mime.to_string(),
            filename: None,
            cache_hint: None,
        });
    }

    if let Some(file_data) = p.get("fileData").or_else(|| p.get("file_data")) {
        let uri = file_data
            .get("fileUri")
            .or_else(|| file_data.get("file_uri"))
            .and_then(Value::as_str)?
            .to_string();
        let mime = file_data
            .get("mimeType")
            .or_else(|| file_data.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or("application/octet-stream");
        let source = MediaSource::Url { url: uri };
        if mime.starts_with("image/") {
            return Some(ContentPart::Image {
                source,
                detail: None,
                cache_hint: None,
            });
        }
        return Some(ContentPart::Document {
            source,
            media_type: mime.to_string(),
            filename: None,
            cache_hint: None,
        });
    }

    if let Some(fc) = p.get("functionCall").or_else(|| p.get("function_call")) {
        let name = fc
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let id = fc
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                let idx = *fc_counter;
                *fc_counter += 1;
                format!("call_{name}_{idx}")
            });
        pending_calls.entry(name.clone()).or_default().push_back(id.clone());
        let arguments_json = fc
            .get("args")
            .map(|a| a.to_string())
            .unwrap_or_else(|| "{}".to_string());
        let thought_signature = p
            .get("thoughtSignature")
            .and_then(Value::as_str)
            .map(str::to_string);
        return Some(ContentPart::ToolCall {
            id,
            name,
            arguments_json,
            thought_signature,
            cache_hint: None,
        });
    }

    None
}

fn encode_gemini_message_parts(
    msg: &Message,
    call_id_to_name: &HashMap<String, String>,
    policy: DegradePolicy,
    roundtrip: refract_ir::ReasoningRoundtripPolicy,
    warnings: &mut Vec<DegradeWarning>,
) -> Result<Vec<Value>, CanonicalError> {
    let mut parts = Vec::new();
    for part in &msg.parts {
        match part {
            ContentPart::Text { text, .. } => {
                parts.push(json!({ "text": text }));
            }
            ContentPart::Image { source, .. } => {
                encode_gemini_media(source, "image/png", &mut parts);
            }
            ContentPart::Document {
                source, media_type, ..
            } => {
                encode_gemini_media(source, media_type, &mut parts);
            }
            ContentPart::Reasoning(rb) => {
                match project_reasoning(rb, Protocol::GeminiGenAi, roundtrip) {
                    ReasoningProjection::SameOrigin(b) => {
                        let mut obj = Map::new();
                        obj.insert("thought".to_string(), json!(true));
                        obj.insert(
                            "text".to_string(),
                            json!(b.text.clone().unwrap_or_default()),
                        );
                        if let Some(OpaqueReasoning::GeminiThoughtSignature(sig)) = &b.opaque {
                            obj.insert("thoughtSignature".to_string(), json!(sig));
                        }
                        parts.push(Value::Object(obj));
                    }
                    ReasoningProjection::TextFallback(t) => {
                        parts.push(json!({ "text": format!("<thinking>\n{t}\n</thinking>") }));
                    }
                    ReasoningProjection::Skip => {}
                }
            }
            ContentPart::ToolCall {
                id,
                name,
                arguments_json,
                thought_signature,
                ..
            } => {
                let args: Value = match serde_json::from_str::<Value>(arguments_json) {
                    Ok(v) if v.is_object() => v,
                    _ => {
                        if policy == DegradePolicy::Strict {
                            return Err(CanonicalError::bad_request(
                                "functionCall.args must be a valid JSON object for Gemini",
                            ));
                        }
                        warnings.push(DegradeWarning::new(
                            "tool_args_fallback_empty_object",
                            "functionCall.args",
                            "replaced non-object tool arguments with empty object for Gemini",
                        ));
                        json!({})
                    }
                };
                let mut obj = Map::new();
                obj.insert(
                    "functionCall".to_string(),
                    json!({ "id": id, "name": name, "args": args }),
                );
                if let Some(sig) = thought_signature {
                    obj.insert("thoughtSignature".to_string(), json!(sig));
                }
                parts.push(Value::Object(obj));
            }
            ContentPart::ToolResult {
                tool_call_id,
                name,
                content,
                ..
            } => {
                let fn_name = name
                    .clone()
                    .or_else(|| call_id_to_name.get(tool_call_id).cloned())
                    .unwrap_or_else(|| {
                        warnings.push(DegradeWarning::new(
                            "gemini_tool_result_missing_name",
                            "functionResponse.name",
                            format!("could not resolve tool name for '{tool_call_id}', used 'unknown_tool'"),
                        ));
                        "unknown_tool".to_string()
                    });
                let text = content
                    .iter()
                    .filter_map(|c| match c {
                        ToolResultContent::Text { text } => Some(text.as_str()),
                        ToolResultContent::Image { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(json!({
                    "functionResponse": {
                        "id": tool_call_id,
                        "name": fn_name,
                        "response": { "result": text },
                    }
                }));
            }
        }
    }
    Ok(parts)
}

fn encode_gemini_media(source: &MediaSource, fallback_mime: &str, out: &mut Vec<Value>) {
    match source {
        MediaSource::Base64 { media_type, data } => {
            out.push(json!({
                "inlineData": {
                    "mimeType": if media_type.is_empty() { fallback_mime } else { media_type.as_str() },
                    "data": data,
                }
            }));
        }
        MediaSource::Url { url } => {
            out.push(json!({
                "fileData": {
                    "mimeType": fallback_mime,
                    "fileUri": url,
                }
            }));
        }
        MediaSource::FileId { .. } => {}
    }
}

fn parse_gemini_tools(val: Option<&Value>) -> Result<Vec<ToolSpec>, CanonicalError> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in arr {
        if let Some(decls) = entry
            .get("functionDeclarations")
            .or_else(|| entry.get("function_declarations"))
            .and_then(Value::as_array)
        {
            for d in decls {
                let name = d
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        CanonicalError::bad_request("Gemini functionDeclaration missing 'name'")
                    })?
                    .to_string();
                let description = d
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let parameters_schema = d
                    .get("parameters")
                    .or_else(|| d.get("parametersJsonSchema"))
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                out.push(ToolSpec::Function {
                    name,
                    description,
                    parameters_schema,
                    strict: None,
                    cache_hint: None,
                });
            }
        } else {
            out.push(ToolSpec::ProviderNative {
                protocol: Protocol::GeminiGenAi,
                raw: entry.clone(),
            });
        }
    }
    Ok(out)
}

fn parse_gemini_tool_choice(val: Option<&Value>) -> ToolChoice {
    let Some(fcc) = val.and_then(|v| {
        v.get("functionCallingConfig")
            .or_else(|| v.get("function_calling_config"))
    }) else {
        return ToolChoice::Auto;
    };
    match fcc.get("mode").and_then(Value::as_str) {
        Some("NONE") => ToolChoice::None,
        Some("ANY") => {
            if let Some(names) = fcc
                .get("allowedFunctionNames")
                .or_else(|| fcc.get("allowed_function_names"))
                .and_then(Value::as_array)
                && names.len() == 1
                && let Some(n) = names[0].as_str()
            {
                return ToolChoice::Specific {
                    name: n.to_string(),
                };
            }
            ToolChoice::Required
        }
        _ => ToolChoice::Auto,
    }
}

fn parse_gemini_generation_and_reasoning(
    val: Option<&Value>,
) -> (GenerationParams, Option<ReasoningConfig>) {
    let Some(obj) = val.and_then(Value::as_object) else {
        return (GenerationParams::default(), None);
    };
    let response_format = match (
        obj.get("responseMimeType").and_then(Value::as_str),
        obj.get("responseSchema")
            .or_else(|| obj.get("responseJsonSchema")),
    ) {
        (Some("application/json"), Some(schema)) => Some(ResponseFormat::JsonSchema {
            name: "response".to_string(),
            schema: schema.clone(),
            strict: None,
        }),
        (Some("application/json"), None) => Some(ResponseFormat::JsonObject),
        (Some("text/plain"), _) => Some(ResponseFormat::Text),
        _ => None,
    };

    let generation = GenerationParams {
        max_tokens: obj
            .get("maxOutputTokens")
            .or_else(|| obj.get("max_output_tokens"))
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        temperature: obj.get("temperature").and_then(Value::as_f64),
        top_p: obj.get("topP").or_else(|| obj.get("top_p")).and_then(Value::as_f64),
        top_k: obj
            .get("topK")
            .or_else(|| obj.get("top_k"))
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        stop_sequences: obj
            .get("stopSequences")
            .or_else(|| obj.get("stop_sequences"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        response_format,
        seed: obj.get("seed").and_then(Value::as_i64),
        service_tier: None,
    };

    let reasoning = obj
        .get("thinkingConfig")
        .or_else(|| obj.get("thinking_config"))
        .and_then(Value::as_object)
        .map(|tc| {
            let budget = tc
                .get("thinkingBudget")
                .or_else(|| tc.get("thinking_budget"))
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let mode = if budget == Some(0) {
                ReasoningMode::Disabled
            } else {
                ReasoningMode::Enabled
            };
            ReasoningConfig {
                mode,
                effort: None,
                budget_tokens: budget,
                include_encrypted: false,
            }
        });

    (generation, reasoning)
}

pub(crate) fn decode_gemini_usage(val: &Value) -> NormalizedUsage {
    let prompt_tokens = val
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = val
        .get("cachedContentTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let candidates_tokens = val
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thoughts_tokens = val
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    NormalizedUsage::from_gemini(
        prompt_tokens,
        cached_tokens,
        candidates_tokens,
        thoughts_tokens,
    )
}

pub(crate) fn encode_gemini_usage(usage: &NormalizedUsage) -> Value {
    let prompt_tokens = usage.uncached_input_tokens.saturating_add(usage.cache_read_tokens);
    let total = prompt_tokens
        .saturating_add(usage.output_tokens)
        .saturating_add(usage.reasoning_tokens);
    json!({
        "promptTokenCount": prompt_tokens,
        "cachedContentTokenCount": usage.cache_read_tokens,
        "candidatesTokenCount": usage.output_tokens,
        "thoughtsTokenCount": usage.reasoning_tokens,
        "totalTokenCount": total,
    })
}

fn gemini_str_to_stop_reason(s: &str) -> StopReason {
    match s {
        "STOP" => StopReason::EndTurn,
        "MAX_TOKENS" => StopReason::MaxTokens,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
            StopReason::ContentFilter
        }
        _ => StopReason::Unknown,
    }
}

fn stop_reason_to_gemini_str(r: StopReason) -> &'static str {
    match r {
        StopReason::EndTurn | StopReason::ToolUse | StopReason::StopSequence | StopReason::Unknown => {
            "STOP"
        }
        StopReason::MaxTokens => "MAX_TOKENS",
        StopReason::ContentFilter => "SAFETY",
    }
}

/// Strips account-specific `thoughtSignature` / `thought_signature` fields from Gemini request
/// `contents[*].parts[*]` so cross-account failover retries do not get rejected by Google.
pub fn clean_gemini_thought_signatures(raw: &Bytes) -> Bytes {
    let Ok(mut val) = serde_json::from_slice::<Value>(raw) else {
        return raw.clone();
    };
    let mut modified = false;
    if let Some(contents) = val.get_mut("contents").and_then(Value::as_array_mut) {
        for item in contents {
            if let Some(parts) = item.get_mut("parts").and_then(Value::as_array_mut) {
                for p in parts {
                    if let Some(obj) = p.as_object_mut() {
                        if obj.remove("thoughtSignature").is_some() {
                            modified = true;
                        }
                        if obj.remove("thought_signature").is_some() {
                            modified = true;
                        }
                    }
                }
            }
        }
    }
    if !modified {
        return raw.clone();
    }
    serde_json::to_vec(&val)
        .map(Bytes::from)
        .unwrap_or_else(|_| raw.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_gemini_thought_signatures_for_cross_account_failover() {
        let raw = Bytes::from_static(
            br#"{"contents":[{"role":"model","parts":[{"thought":true,"text":"think","thoughtSignature":"sig_a"},{"text":"ans","thought_signature":"sig_b"}]}]}"#,
        );
        let cleaned = clean_gemini_thought_signatures(&raw);
        let parsed: Value = serde_json::from_slice(&cleaned).unwrap();
        let parts = parsed["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(parts[0]["thought"], true);
        assert_eq!(parts[0]["text"], "think");
        assert!(parts[0].get("thoughtSignature").is_none());
        assert_eq!(parts[1]["text"], "ans");
        assert!(parts[1].get("thought_signature").is_none());
    }
}
