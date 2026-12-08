use std::{fs, path::Path};

use bytes::BytesMut;
use refract_codec::{
    DecodeContext,
    registry::{image_codec, inbound_codec, outbound_codec, passthrough_tap, translate_request},
};
use refract_ir::{
    CapabilityFlags, DegradePolicy, IrStreamEvent, NormalizedUsage, Protocol, StopReason,
    UsageUpdateMode,
};
use serde_json::{Value, json};

fn fixture_path(rel: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("golden")
        .join("fixtures")
        .join(rel)
}

fn run_decoder_chunked(
    protocol: Protocol,
    raw: &[u8],
    chunk_size: usize,
) -> (Vec<IrStreamEvent>, NormalizedUsage, Option<StopReason>) {
    let codec = outbound_codec(protocol).unwrap();
    let mut decoder = codec.new_stream_decoder();
    let mut events = Vec::new();
    for chunk in raw.chunks(chunk_size) {
        events.extend(decoder.feed(chunk).unwrap());
    }
    events.extend(decoder.finish().unwrap());

    let mut usage = NormalizedUsage::default();
    let mut stop_reason = None;
    for ev in &events {
        match ev {
            IrStreamEvent::MessageStart {
                initial_usage: Some(u),
                ..
            } => usage.merge(UsageUpdateMode::MergeDelta, u),
            IrStreamEvent::UsageUpdate { mode, usage: u } => usage.merge(*mode, u),
            IrStreamEvent::MessageStop { stop_reason: sr } => stop_reason = Some(*sr),
            _ => {}
        }
    }
    (events, usage, stop_reason)
}

fn run_tap_chunked(protocol: Protocol, raw: &[u8], chunk_size: usize) -> refract_codec::TapSummary {
    let mut tap = passthrough_tap(protocol).unwrap();
    for chunk in raw.chunks(chunk_size) {
        tap.on_chunk(chunk);
    }
    tap.finish()
}

#[test]
fn four_by_four_request_and_response_translation_matrix() {
    let chat_req = serde_json::to_vec(&json!({
        "model": "gpt-6-luna",
        "stream": true,
        "max_tokens": 128,
        "reasoning_effort": "medium",
        "messages": [
            { "role": "system", "content": "Be concise." },
            { "role": "user", "content": "Ping?" }
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "get_time",
                "description": "Get time",
                "parameters": { "type": "object", "properties": {} }
            }
        }]
    }))
    .unwrap();

    let responses_req = serde_json::to_vec(&json!({
        "model": "gpt-6-luna",
        "stream": true,
        "instructions": "Be concise.",
        "max_output_tokens": 128,
        "reasoning": { "effort": "medium" },
        "input": [{ "type": "message", "role": "user", "content": "Ping?" }],
        "tools": [{
            "type": "function",
            "name": "get_time",
            "description": "Get time",
            "parameters": { "type": "object", "properties": {} }
        }]
    }))
    .unwrap();

    let anthropic_req = serde_json::to_vec(&json!({
        "model": "claude-haiku-5.5",
        "stream": true,
        "max_tokens": 128,
        "system": [{ "type": "text", "text": "Be concise.", "cache_control": { "type": "ephemeral", "ttl": "1h" } }],
        "messages": [{ "role": "user", "content": "Ping?" }],
        "thinking": { "type": "enabled", "budget_tokens": 2048 },
        "tools": [{
            "name": "get_time",
            "description": "Get time",
            "input_schema": { "type": "object", "properties": {} }
        }]
    }))
    .unwrap();

    let gemini_req = serde_json::to_vec(&json!({
        "model": "gemini-2.5-pro",
        "systemInstruction": { "parts": [{ "text": "Be concise." }] },
        "contents": [{ "role": "user", "parts": [{ "text": "Ping?" }] }],
        "generationConfig": {
            "maxOutputTokens": 128,
            "thinkingConfig": { "thinkingBudget": 1024, "includeThoughts": true }
        },
        "tools": [{
            "functionDeclarations": [{
                "name": "get_time",
                "description": "Get time",
                "parameters": { "type": "object", "properties": {} }
            }]
        }]
    }))
    .unwrap();

    let samples = [
        (Protocol::OpenAiChat, chat_req),
        (Protocol::OpenAiResponses, responses_req),
        (Protocol::AnthropicMessages, anthropic_req),
        (Protocol::GeminiGenAi, gemini_req),
    ];
    let targets = [
        Protocol::OpenAiChat,
        Protocol::OpenAiResponses,
        Protocol::AnthropicMessages,
        Protocol::GeminiGenAi,
    ];
    let ctx = DecodeContext::default();
    let caps = CapabilityFlags::default();

    for (ingress, raw) in &samples {
        for &upstream in &targets {
            let (ir, encoded) = translate_request(*ingress, upstream, raw, &ctx, &caps).unwrap();
            assert!(!ir.messages.is_empty());
            let parsed: Value = serde_json::from_slice(&encoded.body).unwrap();
            if upstream == Protocol::GeminiGenAi {
                assert!(parsed.get("contents").is_some());
                assert!(encoded.path_suffix.as_deref().unwrap().contains("models/"));
            } else {
                assert!(parsed.get("model").is_some());
            }

            let sample_resp = refract_ir::CanonicalResponse {
                id: "resp_matrix".into(),
                model: ir.model.clone(),
                parts: vec![
                    refract_ir::ContentPart::Reasoning(refract_ir::ReasoningBlock {
                        origin: upstream,
                        text: Some("step 1".into()),
                        opaque: None,
                    }),
                    refract_ir::ContentPart::Text {
                        text: "hello".into(),
                        cache_hint: None,
                    },
                ],
                stop_reason: StopReason::EndTurn,
                usage: NormalizedUsage::from_openai(100, 40, 20, 5),
            };
            let inbound = inbound_codec(*ingress).unwrap();
            let out_bytes = inbound.encode_response(&sample_resp).unwrap();
            let outbound = outbound_codec(*ingress).unwrap();
            let decoded_back = outbound.decode_response(&out_bytes).unwrap();
            assert_eq!(decoded_back.stop_reason, StopReason::EndTurn);
        }
    }
}

#[test]
fn real_stream_fixtures_match_ir_and_fast_path_tap_usage() {
    let chat_raw = fs::read(fixture_path("01_basic_text/chat_reasoning_stream.sse.raw")).unwrap();
    let (_, chat_ir_usage, chat_stop) = run_decoder_chunked(Protocol::OpenAiChat, &chat_raw, 3);
    let chat_tap = run_tap_chunked(Protocol::OpenAiChat, &chat_raw, 3);
    assert_eq!(chat_ir_usage, chat_tap.usage);
    assert_eq!(chat_ir_usage.uncached_input_tokens, 34);
    assert_eq!(chat_ir_usage.output_tokens, 9);
    assert_eq!(chat_ir_usage.reasoning_tokens, 7);
    assert_eq!(chat_stop, Some(StopReason::EndTurn));
    assert_eq!(chat_tap.stop_reason, Some(StopReason::EndTurn));

    let resp_raw = fs::read(fixture_path("01_basic_text/responses_stream.sse.raw")).unwrap();
    let (_, resp_ir_usage, resp_stop) =
        run_decoder_chunked(Protocol::OpenAiResponses, &resp_raw, 3);
    let resp_tap = run_tap_chunked(Protocol::OpenAiResponses, &resp_raw, 3);
    assert_eq!(resp_ir_usage, resp_tap.usage);
    assert_eq!(resp_ir_usage.uncached_input_tokens, 10);
    assert_eq!(resp_ir_usage.output_tokens, 5);
    assert_eq!(resp_stop, Some(StopReason::EndTurn));
    assert_eq!(resp_tap.stop_reason, Some(StopReason::EndTurn));

    let anth_raw = fs::read(fixture_path("01_basic_text/anthropic_stream.sse.raw")).unwrap();
    let (_, anth_ir_usage, anth_stop) =
        run_decoder_chunked(Protocol::AnthropicMessages, &anth_raw, 3);
    let anth_tap = run_tap_chunked(Protocol::AnthropicMessages, &anth_raw, 3);
    assert_eq!(anth_ir_usage, anth_tap.usage);
    assert_eq!(anth_ir_usage.uncached_input_tokens, 15);
    assert_eq!(anth_ir_usage.output_tokens, 4);
    assert_eq!(anth_stop, Some(StopReason::EndTurn));
    assert_eq!(anth_tap.stop_reason, Some(StopReason::EndTurn));

    let gem_raw = fs::read(fixture_path(
        "05_usage_normalization/gemini_thoughts_and_cache.sse.raw",
    ))
    .unwrap();
    let (_, gem_ir_usage, gem_stop) = run_decoder_chunked(Protocol::GeminiGenAi, &gem_raw, 3);
    let gem_tap = run_tap_chunked(Protocol::GeminiGenAi, &gem_raw, 3);
    assert_eq!(gem_ir_usage, gem_tap.usage);
    assert_eq!(gem_ir_usage.uncached_input_tokens, 300);
    assert_eq!(gem_ir_usage.cache_read_tokens, 200);
    assert_eq!(gem_ir_usage.output_tokens, 40);
    assert_eq!(gem_ir_usage.reasoning_tokens, 60);
    assert!(!gem_ir_usage.output_includes_reasoning);
    assert_eq!(gem_ir_usage.billable_output_tokens(), 100);
    assert_eq!(gem_stop, Some(StopReason::EndTurn));
    assert_eq!(gem_tap.stop_reason, Some(StopReason::EndTurn));
}

#[test]
fn cross_protocol_streaming_transcodes_cleanly_end_to_end() {
    let chat_raw = fs::read(fixture_path("01_basic_text/chat_reasoning_stream.sse.raw")).unwrap();
    let (events, _, _) = run_decoder_chunked(Protocol::OpenAiChat, &chat_raw, 5);

    let mut anth_enc = inbound_codec(Protocol::AnthropicMessages)
        .unwrap()
        .new_stream_encoder();
    let mut wire = BytesMut::new();
    for ev in &events {
        wire.extend_from_slice(&anth_enc.encode_event(ev).unwrap());
    }
    wire.extend_from_slice(&anth_enc.finish().unwrap());

    let (_, transcoded_usage, transcoded_stop) =
        run_decoder_chunked(Protocol::AnthropicMessages, &wire, 7);
    assert_eq!(transcoded_stop, Some(StopReason::EndTurn));
    assert_eq!(transcoded_usage.uncached_input_tokens, 34);
    assert_eq!(transcoded_usage.output_tokens, 9);

    // Transcode Gemini thought+text stream -> OpenAI Chat SSE -> decode back into IR.
    let gem_raw = fs::read(fixture_path(
        "05_usage_normalization/gemini_thoughts_and_cache.sse.raw",
    ))
    .unwrap();
    let (gem_events, _, _) = run_decoder_chunked(Protocol::GeminiGenAi, &gem_raw, 4);
    let mut chat_enc = inbound_codec(Protocol::OpenAiChat)
        .unwrap()
        .new_stream_encoder();
    let mut chat_wire = BytesMut::new();
    for ev in &gem_events {
        chat_wire.extend_from_slice(&chat_enc.encode_event(ev).unwrap());
    }
    chat_wire.extend_from_slice(&chat_enc.finish().unwrap());

    let (redecoded, _, redecoded_stop) = run_decoder_chunked(Protocol::OpenAiChat, &chat_wire, 5);
    let text: String = redecoded
        .iter()
        .filter_map(|e| match e {
            IrStreamEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    let reasoning: String = redecoded
        .iter()
        .filter_map(|e| match e {
            IrStreamEvent::ReasoningDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "OK");
    assert_eq!(reasoning, "Checking constraints...");
    assert_eq!(redecoded_stop, Some(StopReason::EndTurn));
}

#[test]
fn redlines_thinking_roundtrip_tool_merge_and_gemini_schema_sanitization() {
    let ctx = DecodeContext::default();
    let caps = CapabilityFlags::default();

    // Redline 1 + Redline 3: Anthropic thinking+signature & 5m/1h cache_control.
    let anth_raw = serde_json::to_vec(&json!({
        "model": "claude-haiku-5.5",
        "max_tokens": 1024,
        "system": [{ "type": "text", "text": "sys", "cache_control": { "type": "ephemeral", "ttl": "5m" } }],
        "messages": [
            { "role": "user", "content": "hi" },
            {
                "role": "assistant",
                "content": [
                    { "type": "thinking", "thinking": "secret thought", "signature": "sig_abc_123" },
                    { "type": "text", "text": "answer" }
                ]
            },
            { "role": "user", "content": "next" }
        ]
    }))
    .unwrap();

    let (_, same_enc) = translate_request(
        Protocol::AnthropicMessages,
        Protocol::AnthropicMessages,
        &anth_raw,
        &ctx,
        &caps,
    )
    .unwrap();
    let same_json: Value = serde_json::from_slice(&same_enc.body).unwrap();
    assert_eq!(same_json["system"][0]["cache_control"]["ttl"], "5m");
    assert_eq!(same_json["messages"][1]["content"][0]["signature"], "sig_abc_123");

    // Redline 2: OpenAI Chat tool_calls + Schema keywords + nameless tool results -> Gemini.
    let chat_with_tools = serde_json::to_vec(&json!({
        "model": "gemini-2.5-pro",
        "messages": [
            { "role": "user", "content": "search docs" },
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_search_1",
                    "type": "function",
                    "function": { "name": "search_docs", "arguments": "{\"q\":\"refract\"}" }
                }]
            },
            { "role": "tool", "tool_call_id": "call_search_1", "content": "found 3 hits" }
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "search_docs",
                "parameters": {
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "q": { "type": ["string", "null"] }
                    }
                }
            }
        }]
    }))
    .unwrap();

    let (_, gem_enc) = translate_request(
        Protocol::OpenAiChat,
        Protocol::GeminiGenAi,
        &chat_with_tools,
        &ctx,
        &caps,
    )
    .unwrap();
    assert!(!gem_enc.warnings.is_empty());
    let gem_json: Value = serde_json::from_slice(&gem_enc.body).unwrap();
    let decl_params = &gem_json["tools"][0]["functionDeclarations"][0]["parameters"];
    assert!(decl_params.get("$schema").is_none());
    assert!(decl_params.get("additionalProperties").is_none());
    assert_eq!(decl_params["properties"]["q"]["nullable"], true);
    // Backfilled functionResponse.name from matching ToolCall!
    assert_eq!(
        gem_json["contents"][2]["parts"][0]["functionResponse"]["name"],
        "search_docs"
    );

    // Strict mode rejects unsupported Gemini JSON Schema keywords with 400.
    let strict_ctx = DecodeContext {
        default_degrade_policy: DegradePolicy::Strict,
        ..DecodeContext::default()
    };
    assert!(
        translate_request(
            Protocol::OpenAiChat,
            Protocol::GeminiGenAi,
            &chat_with_tools,
            &strict_ctx,
            &caps,
        )
        .is_err()
    );
}

#[test]
fn image_codecs_translate_and_track_per_image_billing_count() {
    let openai_img = image_codec(Protocol::OpenAiImage).unwrap();
    let gemini_img = image_codec(Protocol::GeminiImage).unwrap();

    let raw_req = serde_json::to_vec(&json!({
        "model": "gpt-image-1",
        "prompt": "A refractive glass prism on dark desk",
        "n": 2,
        "size": "1536x1024",
        "quality": "high"
    }))
    .unwrap();

    let ir_req = openai_img.decode_image_request(&raw_req).unwrap();
    assert_eq!(ir_req.n, Some(2));

    let gem_req = gemini_img.encode_image_request(&ir_req).unwrap();
    let gem_json: Value = serde_json::from_slice(&gem_req.body).unwrap();
    assert_eq!(
        gem_json["generationConfig"]["imageConfig"]["aspectRatio"],
        "3:2"
    );

    let resp_bytes = fs::read(fixture_path("07_image_generation/gpt_image_response.json")).unwrap();
    let ir_resp = openai_img.decode_image_response(&resp_bytes).unwrap();
    assert_eq!(ir_resp.images.len(), 2);
    assert_eq!(ir_resp.usage.image_count, 2);
    assert_eq!(ir_resp.usage.uncached_input_tokens, 120);
    assert_eq!(ir_resp.usage.output_tokens, 4160);

    let gem_resp_bytes = gemini_img.encode_image_response(&ir_resp).unwrap();
    let gem_decoded = gemini_img.decode_image_response(&gem_resp_bytes).unwrap();
    assert_eq!(gem_decoded.images.len(), 2);
    assert_eq!(gem_decoded.usage.image_count, 2);
}
