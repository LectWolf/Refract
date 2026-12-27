use std::{borrow::Cow, collections::HashMap, time::{Duration, Instant}};

use axum::{
    Json,
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use bytes::{Bytes, BytesMut};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use refract_codec::DecodeContext;
use refract_ir::{
    CanonicalError, ErrorKind, ExecutionPath, FirstByteBarrier, ImageBillingDetail, ImageOperation, NormalizedUsage,
    Protocol, RequestMetrics, RetryDisposition,
};
use refract_router::{AccountRole, GroupConfig, RouteDecision, RouteRequest};
use refract_store::{
    ApiKeySnapshot, CostBreakdown, PricingMode, RequestChargeEvent, nano_to_cny_string,
    pricing::{DEFAULT_NATIVE_WEB_CALL_PRICE_NANO, WebCallPrice, classify_image_resolution_tier},
};
use refract_upstream::{NativeWebTool, StreamAuditReport, UpstreamCall, UpstreamRateLimitSnapshot};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    image_form::ImageForm,
    state::{AppState, ProtocolObservation, account_supports_group_model, configured_web_tool_account, group_billing_model, is_explicit_endpoint_rejection, resolve_group_channel_mapping},
};

pub(crate) fn standalone_web_tool_price(group: Option<&GroupConfig>, tool: NativeWebTool) -> i64 {
    if let NativeWebTool::Fetch = tool
        && let Some(price) = group.and_then(|group| group.web_fetch_price_per_call_nano)
    {
        return price;
    }
    group.and_then(|group| group.web_search_price_per_call_nano)
        .unwrap_or(DEFAULT_NATIVE_WEB_CALL_PRICE_NANO)
}

fn standalone_web_tool_charge(unit_price: i64, calls: u32) -> CostBreakdown {
    let total = unit_price.saturating_mul(i64::from(calls));
    CostBreakdown {
        base_nano_cny: total, total_nano_cny: total, web_search_calls: calls, web_search_nano_cny: total,
        time_multiplier_bps: 10_000, group_multiplier_bps: 10_000, user_multiplier_bps: 10_000,
        service_tier_multiplier_bps: 10_000, ..Default::default()
    }
}

async fn finish_stream_protocol_observation(
    observation: Option<ProtocolObservation>,
    state: &AppState,
    report: &StreamAuditReport,
) {
    if let Some(observation) = observation {
        if let Some(error) = report.terminal_error.as_ref() {
            observation.finish(state, Err(error)).await;
        } else if report.barrier == FirstByteBarrier::Committed && report.stop_reason.is_some() {
            observation.finish(state, Ok(())).await;
        }
    }
}

fn response_affinity_key(key: &ApiKeySnapshot, id: &str) -> String {
    format!("response:{}:{}:{:x}", key.tenant_id, key.api_key_id, Sha256::digest(id.as_bytes()))
}

pub(crate) async fn response_destination(state: &AppState, key: &ApiKeySnapshot, id: &str) -> Option<String> {
    let key = response_affinity_key(key, id);
    match state.router.session_account(&key, Instant::now()) {
        Some(destination) => Some(destination),
        None => state.redis.as_ref()?.get_ephemeral(&key).await.ok().flatten(),
    }
}

pub(crate) fn parse_response_destination(destination: &str) -> Option<(Uuid, &str)> {
    let (group, account) = destination.split_once('/')?;
    Some((Uuid::parse_str(group).ok()?, account))
}

#[derive(Clone)]
pub(crate) struct ResponsesBillingCompletion(pub(crate) tokio::sync::watch::Receiver<()>);

async fn remember_response(state: &AppState, key: &ApiKeySnapshot, group: Uuid, account: &str, id: &str) {
    let key = response_affinity_key(key, id);
    let destination = format!("{group}/{account}");
    state.router.remember_session(key.clone(), destination.clone(), Instant::now());
    if let Some(redis) = &state.redis {
        let _ = redis.set_ephemeral(&key, &destination, 3600).await;
    }
}

const CODEX_TURN_STATE: &str = "x-codex-turn-state";

fn turn_state_key(key: &ApiKeySnapshot, value: &str) -> String {
    format!("codex-turn:{}:{}:{:x}", key.tenant_id, key.api_key_id, Sha256::digest(value.as_bytes()))
}

async fn resolve_turn_state(
    state: &AppState,
    key: &ApiKeySnapshot,
    headers: Option<&HeaderMap>,
) -> Option<(String, String)> {
    let value = headers?.get(CODEX_TURN_STATE)?.to_str().ok()?;
    if value.trim().is_empty() || value.len() > 8192 {
        return None;
    }
    let key = turn_state_key(key, value);
    let account = match state.router.session_account(&key, Instant::now()) {
        Some(account) => account,
        None => state.redis.as_ref()?.get_ephemeral(&key).await.ok().flatten()?,
    };
    Some((account, value.to_owned()))
}

fn forward_turn_state(headers: &mut Vec<(String, String)>, turn: Option<&(String, String)>, account: &str) {
    if let Some((_, value)) = turn.filter(|(origin, _)| origin == account) {
        headers.push((CODEX_TURN_STATE.to_owned(), value.clone()));
    }
}

async fn relay_turn_state(
    response: &mut Response,
    state: &AppState,
    key: &ApiKeySnapshot,
    account: &str,
    ingress: Protocol,
    value: Option<String>,
) {
    if ingress != Protocol::OpenAiResponses {
        return;
    }
    if let Some(value) = value
        && let Ok(header) = axum::http::HeaderValue::from_str(&value)
    {
        let key = turn_state_key(key, &value);
        state.router.remember_session(key.clone(), account.to_owned(), Instant::now());
        if let Some(redis) = &state.redis {
            let _ = redis.set_ephemeral(&key, account, 3600).await;
        }
        response.headers_mut().insert(CODEX_TURN_STATE, header);
    }
}

async fn remember_routed_session(
    state: &AppState,
    key: Option<&str>,
    redis_key: Option<&str>,
    expected: Option<&str>,
    account: &str,
) {
    if let Some(key) = key
        && state.router.remember_routed_session(key, expected, account)
        && let (Some(redis), Some(redis_key)) = (&state.redis, redis_key)
    {
        let _ = redis.set_ephemeral(redis_key, account,
            refract_router::scheduler::ACCOUNT_STICKY_TTL.as_secs()).await;
    }
}

fn stored_response_id(value: &Value) -> Option<&str> {
    if value["status"] != "completed" || value["store"] == false {
        return None;
    }
    value["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 512)
}

fn track_response_stream(
    stream: impl futures_util::Stream<Item = Result<Bytes, CanonicalError>>,
    binding: Option<(AppState, ApiKeySnapshot, Uuid, String, bool)>,
    websocket: Option<refract_upstream::ResponsesWebSocketSession>,
) -> impl futures_util::Stream<Item = Result<Bytes, CanonicalError>> {
    use refract_codec::sse::{SseEvent, SseParser};
    let mut parser = SseParser::new();
    let mut binding = binding;
    stream.then(move |chunk| {
        let found = if let (Some(_), Ok(bytes)) = (&binding, &chunk) {
            parser.feed(bytes).into_iter().find_map(|event| {
                let SseEvent::Frame(frame) = event else { return None; };
                if frame.event.as_deref().is_some_and(|name| name != "response.completed") {
                    return None;
                }
                let value: Value = serde_json::from_str(&frame.data).ok()?;
                (value["type"] == "response.completed").then_some(())?;
                let response = &value["response"];
                let id = response["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 512)?;
                Some((id.to_owned(), stored_response_id(response).is_some()))
            })
        } else { None };
        let completed = if found.is_some() { found.zip(binding.take()) } else { None };
        let websocket = websocket.clone();
        async move {
            if let Some(((id, stored), (state, key, group, account, track_stored))) = completed {
                if let Some(session) = websocket {
                    session.remember_response(&id, format!("{group}/{account}"));
                }
                if stored && track_stored {
                    remember_response(&state, &key, group, &account, &id).await;
                }
            }
            chunk
        }
    })
}

fn tracks_response(ingress: Protocol, upstream: Protocol, store: bool, suffix: Option<&str>) -> bool {
    ingress == Protocol::OpenAiResponses && upstream == ingress && suffix.is_none() && store
}

fn sanitize_sse_failure(frame: Bytes, ingress: Protocol) -> Bytes {
    use refract_codec::sse::{SseEvent, SseParser};
    if !frame.windows(7).any(|word| word == b"\"error\"") {
        return frame;
    }
    let mut parser = SseParser::new();
    let mut events = parser.feed(&frame);
    events.extend(parser.finish());
    let Some(event) = events.into_iter().find_map(|event| match event {
        SseEvent::Frame(frame) => Some(frame),
        _ => None,
    }) else { return frame; };
    let Ok(mut payload) = serde_json::from_str::<Value>(&event.data) else { return frame; };
    let nested_error = payload.pointer("/response/error").is_some_and(|error| !error.is_null());
    let response = if nested_error { &payload["response"] } else { &payload };
    if response.get("error").is_none_or(Value::is_null) && response["type"] != "error" {
        return frame;
    }
    let Some(mut error) = refract_codec::parse_json_error_payload(response) else { return frame; };
    if let Some(status) = payload["status_code"].as_u64().or_else(|| payload["status"].as_u64())
        .or_else(|| response.pointer("/error/code").and_then(Value::as_u64))
        .and_then(|status| u16::try_from(status).ok()).filter(|status| (400..=599).contains(status))
    {
        error.http_status = status;
    }
    let error = upstream_client_error(&error);
    let fields = match ingress {
        Protocol::AnthropicMessages => json!({"type": error.upstream_type.as_deref().unwrap_or("api_error"), "message": error.message}),
        Protocol::GeminiGenAi => json!({"code": error.http_status, "status": google_status_str(error.http_status), "message": error.message}),
        _ => openai_error_fields(&error, "api_error"),
    };
    if nested_error {
        payload["response"]["error"] = fields;
    } else if payload.get("error").is_some() {
        payload["error"] = fields;
    } else {
        let mut fields = fields;
        fields["type"] = json!("error");
        if let Some(sequence) = payload.get("sequence_number") {
            fields["sequence_number"] = sequence.clone();
        }
        payload = fields;
    }
    let mut wire = String::new();
    if let Some(name) = event.event {
        wire.push_str(&format!("event: {name}\n"));
    }
    wire.push_str(&format!("data: {payload}\n\n"));
    Bytes::from(wire)
}

fn sanitize_chat_stream(
    stream: impl futures_util::Stream<Item = Result<Bytes, CanonicalError>>,
    ingress: Protocol,
    deepseek_chat: bool,
    fingerprint_reference: Option<String>,
) -> impl futures_util::Stream<Item = Result<Bytes, CanonicalError>> {
    let format_frame = move |frame| {
        let frame = sanitize_sse_failure(frame, ingress);
        if deepseek_chat {
            crate::deepseek_chat::normalize_frame(frame, fingerprint_reference.as_deref())
        } else {
            frame
        }
    };
    futures_util::stream::unfold((Box::pin(stream), BytesMut::new(), 0, None, format_frame), |(mut stream, mut buf, mut scanned, mut line_end, format_frame)| async move {
        loop {
            for index in scanned..buf.len() {
                if buf[index] != b'\n' { continue; }
                let standalone = line_end.is_none() && (buf[0] == b':' || matches!(&buf[..index], b"" | b"\r"));
                if standalone || line_end.is_some_and(|last| matches!(&buf[last + 1..index], b"" | b"\r")) {
                    let frame = format_frame(buf.split_to(index + 1).freeze());
                    return Some((Ok(frame), (stream, buf, 0, None, format_frame)));
                }
                line_end = Some(index);
            }
            scanned = buf.len();
            match stream.next().await {
                Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                Some(Err(error)) => return Some((Err(error), (stream, BytesMut::new(), 0, None, format_frame))),
                None if buf.is_empty() => return None,
                None => return Some((Ok(format_frame(buf.split().freeze())), (stream, buf, 0, None, format_frame))),
            }
        }
    })
}

async fn billing_model_for_group(
    state: &AppState,
    catalog: &refract_store::PricingCatalog,
    group_id: &str,
    model: &str,
) -> Result<String, CanonicalError> {
    let records = state.records.read().await;
    let group = records.groups.iter().find(|group| group.id == group_id);
    group_billing_model(catalog, group, group_id, model).map(str::to_owned)
}

#[derive(Debug, Clone, Default)]
struct ImageRequestBillingMeta {
    reference_image_count: u32,
    size: Option<String>,
    quality: Option<String>,
}

impl ImageRequestBillingMeta {
    fn validate_pricing(&self, mode: &PricingMode, edit: bool) -> Result<Option<&'static str>, CanonicalError> {
        let Some(price) = mode.image_price() else { return Ok(None); };
        match price.image_operation {
            Some(ImageOperation::Generate) if edit || self.reference_image_count > 0 => {
                return Err(CanonicalError::bad_request("此模型仅支持文生图，请移除参考图并调用 /v1/images/generations"));
            }
            Some(ImageOperation::Edit) if self.reference_image_count == 0 => {
                return Err(CanonicalError::bad_request("此模型仅支持图生图，请上传参考图并调用 /v1/images/edits"));
            }
            _ => {}
        }
        if !price.strict_resolution {
            return Ok(None);
        }
        self.size.as_deref().and_then(classify_image_resolution_tier)
            .filter(|tier| price.resolution_price(tier).is_some())
            .map(Some)
            .ok_or_else(|| CanonicalError::bad_request(format!(
                "请指定此模型支持的 size（{}）",
                ["1k", "1.5k", "2k", "3k", "4k"].into_iter()
                    .filter(|tier| price.resolution_price(tier).is_some())
                    .map(str::to_uppercase).collect::<Vec<_>>().join("、")
            )))
    }

}

fn count_multipart_reference_images(raw_body: &[u8]) -> u32 {
    let mut count = 0u32;
    let mut line_start = 0usize;
    while line_start < raw_body.len() {
        let rel_end = raw_body[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(raw_body.len() - line_start);
        let line_slice = &raw_body[line_start..line_start + rel_end];
        line_start += rel_end + 1;
        if line_slice.len() > 1024 {
            continue;
        }
        let Ok(line) = std::str::from_utf8(line_slice) else {
            continue;
        };
        let lower = line.to_ascii_lowercase();
        if !lower.contains("content-disposition:") || !lower.contains("form-data") {
            continue;
        }
        if let Some(pos) = lower.find("name=") {
            let rest = lower[pos + 5..].trim_start();
            let raw_name = if let Some(quoted) = rest.strip_prefix('"') {
                quoted.split('"').next().unwrap_or("")
            } else if let Some(quoted) = rest.strip_prefix('\'') {
                quoted.split('\'').next().unwrap_or("")
            } else {
                rest.split([';', '\r', '\n', ' ']).next().unwrap_or("")
            };
            let normalized = raw_name.trim_end_matches("[]").trim();
            if matches!(
                normalized,
                "image"
                    | "images"
                    | "input_image"
                    | "input_images"
                    | "reference_image"
                    | "reference_images"
            ) {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

fn is_gemini_image_part(part: &Value) -> bool {
    let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
    if let Some(obj) = inline.and_then(Value::as_object) {
        let mime = obj
            .get("mimeType")
            .or_else(|| obj.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or("image/");
        return mime.to_ascii_lowercase().starts_with("image/");
    }
    let file = part.get("fileData").or_else(|| part.get("file_data"));
    if let Some(obj) = file.and_then(Value::as_object) {
        let mime = obj
            .get("mimeType")
            .or_else(|| obj.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or("image/");
        return mime.to_ascii_lowercase().starts_with("image/");
    }
    false
}

fn is_chat_or_responses_image_part(part: &Value) -> bool {
    let ty = part
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ty.as_str(), "image_url" | "input_image") {
        return true;
    }
    if ty == "image" {
        return part.get("source").is_some()
            || part.get("image_url").is_some()
            || part.get("url").is_some()
            || part.get("data").is_some();
    }
    false
}

/// Counts reference input images for img2img / image-edit requests across OpenAI Images
/// (JSON + multipart), Gemini `generateContent`, OpenAI Chat/Responses, and Anthropic formats.
pub fn extract_reference_image_count(raw_body: &Bytes, content_type: Option<&str>) -> u32 {
    if let Ok(val) = serde_json::from_slice::<Value>(raw_body) {
        return count_json_reference_images(&val);
    }
    let looks_multipart = content_type
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("multipart/form-data"))
        || raw_body.trim_ascii_start().starts_with(b"--");
    if looks_multipart {
        return count_multipart_reference_images(raw_body);
    }
    0
}

fn count_json_reference_images(val: &Value) -> u32 {
    let mut best = 0u32;
    for key in [
        "image",
        "images",
        "input_image",
        "input_images",
        "reference_image",
        "reference_images",
    ] {
        match val.get(key) {
            Some(Value::Array(arr)) => {
                let c = arr.iter().filter(|v| !v.is_null()).count() as u32;
                best = best.max(c);
            }
            Some(Value::String(s)) if !s.trim().is_empty() => {
                best = best.max(1);
            }
            Some(Value::Object(_)) => {
                best = best.max(1);
            }
            _ => {}
        }
    }
    if best > 0 {
        return best;
    }

    if let Some(contents) = val.get("contents").and_then(Value::as_array) {
        let mut gem_count = 0u32;
        for item in contents {
            if let Some(parts) = item.get("parts").and_then(Value::as_array) {
                gem_count = gem_count
                    .saturating_add(parts.iter().filter(|p| is_gemini_image_part(p)).count() as u32);
            }
        }
        if gem_count > 0 {
            return gem_count;
        }
    }

    let mut msg_img_count = 0u32;
    for arr_key in ["messages", "input"] {
        if let Some(items) = val.get(arr_key).and_then(Value::as_array) {
            for item in items {
                if is_chat_or_responses_image_part(item) {
                    msg_img_count = msg_img_count.saturating_add(1);
                }
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    msg_img_count = msg_img_count.saturating_add(
                        parts
                            .iter()
                            .filter(|p| is_chat_or_responses_image_part(p))
                            .count() as u32,
                    );
                }
            }
        }
    }
    msg_img_count
}

fn extract_image_request_meta(
    raw_body: &Bytes,
    content_type: Option<&str>,
) -> ImageRequestBillingMeta {
    if let Ok(val) = serde_json::from_slice::<Value>(raw_body) {
        return json_image_request_meta(&val);
    }
    ImageRequestBillingMeta {
        reference_image_count: if content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("multipart/form-data"))
            || raw_body.trim_ascii_start().starts_with(b"--")
        {
            count_multipart_reference_images(raw_body)
        } else {
            0
        },
        ..Default::default()
    }
}

fn json_image_request_meta(val: &Value) -> ImageRequestBillingMeta {
    let read_field = |key: &str| {
        val.get(key).and_then(Value::as_str).map(str::trim)
            .filter(|text| !text.is_empty()).map(str::to_owned)
    };
    ImageRequestBillingMeta {
        reference_image_count: count_json_reference_images(val),
        size: read_field("size"),
        quality: read_field("quality"),
    }
}

fn attach_image_request_billing_meta(
    usage: &mut NormalizedUsage,
    meta: &ImageRequestBillingMeta,
) {
    if let Some(detail) = usage.image_billing.as_mut() {
        detail.reference_image_count = detail.reference_image_count.max(meta.reference_image_count);
        if detail.size.is_none() {
            detail.size = meta.size.clone();
        }
        if detail.quality.is_none() {
            detail.quality = meta.quality.clone();
        }
    } else if usage.image_count > 0 {
        usage.image_billing = Some(ImageBillingDetail {
            size: meta.size.clone(),
            quality: meta.quality.clone(),
            count: usage.image_count,
            reference_image_count: meta.reference_image_count,
        });
    }
}

/// Detects thinking-block signature errors (e.g. "Invalid `signature` in `thinking` block").
pub fn is_thinking_signature_error(err_msg: &str, custom_patterns: &[String]) -> bool {
    let m = err_msg.to_ascii_lowercase();
    if m.trim().is_empty() {
        return false;
    }
    if m.contains("signature") {
        return true;
    }
    if m.contains("thinking")
        && (m.contains("cannot be modified")
            || m.contains("invalid")
            || m.contains("must be")
            || m.contains("expected"))
    {
        return true;
    }
    custom_patterns
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .any(|p| m.contains(&p.to_ascii_lowercase()))
}

/// Strips `thinking` / `redacted_thinking` blocks & invalid signatures from message history.
pub fn rectify_thinking_signature_body(raw: &Bytes) -> Option<Bytes> {
    let mut val: Value = serde_json::from_slice(raw).ok()?;
    let obj = val.as_object_mut()?;
    let mut modified = false;

    for array_key in ["messages", "input"] {
        if let Some(Value::Array(items)) = obj.get_mut(array_key) {
            let before_len = items.len();
            items.retain(|item| {
                let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
                !matches!(ty, "thinking" | "redacted_thinking")
            });
            if items.len() != before_len {
                modified = true;
            }
            for msg in items.iter_mut() {
                if let Some(mobj) = msg.as_object_mut() {
                    if mobj.remove("reasoning_content").is_some() {
                        modified = true;
                    }
                    if let Some(Value::Array(blocks)) = mobj.get_mut("content") {
                        let b_len = blocks.len();
                        blocks.retain(|b| {
                            let ty = b.get("type").and_then(Value::as_str).unwrap_or("");
                            !matches!(ty, "thinking" | "redacted_thinking")
                        });
                        if blocks.len() != b_len {
                            modified = true;
                            if blocks.is_empty() {
                                blocks.push(json!({ "type": "text", "text": "" }));
                            }
                        }
                    }
                }
            }
        }
    }

    if !modified {
        return None;
    }
    serde_json::to_vec(&val).ok().map(Bytes::from)
}

/// Detects thinking budget constraint errors (aligned with LinkSyncx `isThinkingBudgetConstraintError`).
pub fn is_thinking_budget_constraint_error(err_msg: &str) -> bool {
    let m = err_msg.to_ascii_lowercase();
    if m.contains("must be greater than 1024 to reserve tokens for a final answer")
        && m.contains("baseten reasoning is enabled")
    {
        return true;
    }
    let has_budget = m.contains("budget_tokens") || m.contains("budget tokens");
    if !has_budget || !m.contains("thinking") {
        return false;
    }
    m.contains(">= 1024")
        || m.contains("greater than or equal to 1024")
        || (m.contains("1024") && m.contains("input should be"))
}

/// Rectifies thinking.budget_tokens=32000 & max_tokens>=32001 (skips adaptive thinking).
pub fn rectify_thinking_budget_body(raw: &Bytes) -> Option<Bytes> {
    let mut val: Value = serde_json::from_slice(raw).ok()?;
    let obj = val.as_object_mut()?;
    let current_type = obj
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if current_type == "adaptive" {
        return None;
    }
    let mut modified = false;
    let thinking_obj = obj
        .entry("thinking")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    if thinking_obj.get("type").and_then(Value::as_str) != Some("enabled") {
        thinking_obj.insert("type".to_string(), Value::String("enabled".to_string()));
        modified = true;
    }
    if thinking_obj.get("budget_tokens").and_then(Value::as_i64) != Some(32000) {
        thinking_obj.insert("budget_tokens".to_string(), json!(32000));
        modified = true;
    }
    let cur_max = obj.get("max_tokens").and_then(Value::as_i64).unwrap_or(0);
    if cur_max < 32001 {
        obj.insert("max_tokens".to_string(), json!(64000));
        modified = true;
    }
    if !modified {
        return None;
    }
    serde_json::to_vec(&val).ok().map(Bytes::from)
}

pub fn detect_cyber_policy(
    err_code: Option<&str>,
    err_msg: &str,
    custom_keywords: &[String],
) -> Option<String> {
    if err_code.is_some_and(is_cyber_policy_rejection) || is_cyber_policy_rejection(err_msg) {
        return Some(if err_msg.trim().is_empty() {
            "cyber_policy".to_string()
        } else {
            err_msg.trim().to_string()
        });
    }
    let lower = err_msg.to_ascii_lowercase();
    for kw in custom_keywords {
        let t = kw.trim();
        if !t.is_empty() && lower.contains(&t.to_ascii_lowercase()) {
            return Some(format!("命中风控关键词: {t}"));
        }
    }
    None
}

fn is_cyber_policy_rejection(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["cyber_policy", "flagged for possible cybersecurity risk",
        "session is blocked by cyber-security policy", "会话已被网络安全策略屏蔽",
        "当前会话因触发网络安全策略已被临时屏蔽"]
        .iter().any(|marker| lower.contains(marker))
}

fn upstream_cyber_rejection(error: &CanonicalError) -> bool {
    error.upstream_code.as_deref().is_some_and(is_cyber_policy_rejection)
        || error.upstream_type.as_deref().is_some_and(is_cyber_policy_rejection)
        || is_cyber_policy_rejection(&error.message)
}

async fn apply_cyber_session_policy(
    state: &AppState,
    risk: &crate::state::RiskControlSettings,
    key_id: Uuid,
    keys: &[String],
    error: &CanonicalError,
) -> bool {
    let confirmed = upstream_cyber_rejection(error);
    if risk.enabled && risk.cyber_session_block_enabled
        && let Some(reason) = detect_cyber_policy(
            if confirmed { Some("cyber_policy") } else { None }, &error.message, &risk.cyber_keywords,
        )
    {
        let reason = public_upstream_message(&reason, "[upstream-url-redacted]").unwrap_or_else(|| "cyber_policy".into());
        for key in keys {
            state.mark_cyber_session_blocked(key, key_id, &reason, risk.cyber_session_block_ttl_secs).await;
        }
        return true;
    }
    confirmed
}

fn cyber_policy_response(error: &CanonicalError) -> CanonicalError {
    let mut visible = sanitized_upstream_error(error);
    visible.kind = ErrorKind::Forbidden;
    visible.http_status = 403;
    if !visible.upstream_code.as_deref().is_some_and(is_cyber_policy_rejection) {
        visible.upstream_code = Some("cyber_policy".into());
    }
    visible.upstream_type = Some("permission_error".into());
    visible
}

pub fn derive_cyber_session_keys(
    api_key_id: Uuid,
    sticky_key: Option<&str>,
    raw_body: &Bytes,
) -> Vec<String> {
    let parsed = serde_json::from_slice::<Value>(raw_body).ok();
    cyber_session_keys(api_key_id, sticky_key, parsed.as_ref())
}

fn cyber_session_keys(api_key_id: Uuid, sticky_key: Option<&str>, parsed: Option<&Value>) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(sk) = sticky_key
        && !sk.trim().is_empty()
    {
        candidates.push(format!("explicit:{}", sk.trim()));
    }
    if let Some(val) = parsed {
        for field in ["prompt_cache_key", "session_id", "conversation_id"] {
            if let Some(s) = val.get(field).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                candidates.push(format!("{field}:{}", s.trim()));
            }
        }
        if let Some(uid) = val
            .get("metadata")
            .and_then(|m| m.get("user_id"))
            .and_then(Value::as_str)
            && !uid.trim().is_empty()
        {
            candidates.push(format!("meta_uid:{}", uid.trim()));
        }
        // Fallback transcript prefix fingerprint across turns
        if let Some(input) = val["input"].as_str().filter(|input| !input.trim().is_empty()) {
            candidates.push(format!("transcript:{}", json_transcript_prefix(&json!({"role":"user","content":input}))));
        }
        for key in ["messages", "input"] {
            if let Some(Value::Array(arr)) = val.get(key)
                && let Some(first_user) = arr.iter().find(|m| {
                    m.get("role").and_then(Value::as_str) == Some("user")
                })
            {
                let snippet = json_transcript_prefix(first_user);
                if !snippet.is_empty() {
                    candidates.push(format!("transcript:{snippet}"));
                }
                break;
            }
        }
    }
    let mut out = Vec::with_capacity(candidates.len());
    for raw in candidates {
        let mut h = Sha256::new();
        h.update(b"refract:cyber:v1:");
        h.update(api_key_id.as_bytes());
        h.update(b":");
        h.update(raw.as_bytes());
        let hex_key = format!("{:x}", h.finalize());
        if !out.contains(&hex_key) {
            out.push(hex_key);
        }
    }
    out
}

fn json_transcript_prefix(value: &Value) -> String {
    struct PrefixWriter<'a>(&'a mut [u8]);
    impl std::io::Write for PrefixWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            std::io::Write::write(&mut self.0, bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    const CHARS: usize = 240;
    let mut prefix = [0; CHARS * 4];
    let mut writer = PrefixWriter(&mut prefix);
    // The writer stops once it has enough bytes for 240 UTF-8 characters.
    let _ = serde_json::to_writer(&mut writer, value);
    let length = CHARS * 4 - writer.0.len();
    String::from_utf8_lossy(&prefix[..length]).chars().take(CHARS).collect()
}

pub fn check_key_policies(key_snap: &ApiKeySnapshot, model: &str) -> Result<(), CanonicalError> {
    if let Some(exp) = key_snap.expires_at
        && exp <= Utc::now()
    {
        return Err(CanonicalError::new(
            ErrorKind::Unauthorized,
            401,
            "该 API 密钥已过期",
        ));
    }
    if !key_snap.allowed_models.is_empty()
        && !key_snap
            .allowed_models
            .iter()
            .any(|m| m == "*" || m == model)
    {
        return Err(CanonicalError::new(
            ErrorKind::Forbidden,
            403,
            format!("该 API 密钥未授权调用模型 {model}"),
        ));
    }
    Ok(())
}

fn rewrite_body_model(raw: &Bytes, mapped_model: &str) -> Bytes {
    if let Ok(mut val) = serde_json::from_slice::<Value>(raw)
        && let Some(obj) = val.as_object_mut()
    {
        obj.insert("model".to_string(), Value::String(mapped_model.to_string()));
        if let Ok(vec) = serde_json::to_vec(&val) {
            return Bytes::from(vec);
        }
    }
    raw.clone()
}

fn inject_system_prompt(raw: &Bytes, ingress: Protocol, prompt: &str) -> Bytes {
    if prompt.trim().is_empty() {
        return raw.clone();
    }
    let Ok(mut val) = serde_json::from_slice::<Value>(raw) else {
        return raw.clone();
    };
    let Some(obj) = val.as_object_mut() else {
        return raw.clone();
    };
    match ingress {
        Protocol::OpenAiChat => {
            let Some(messages) = obj.get_mut("messages").and_then(Value::as_array_mut) else {
                return raw.clone();
            };
            let leading = messages.iter().take_while(|item| is_system_instruction(item)).count();
            if leading == 0 {
                messages.insert(0, json!({ "role": "system", "content": prompt }));
            } else if let Some(content) = messages[leading - 1].get_mut("content") {
                match content {
                    Value::Array(parts) => parts.push(json!({ "type": "text", "text": format!("\n\n{prompt}") })),
                    Value::String(text) => append_system_paragraph(text, prompt),
                    Value::Null => *content = json!(prompt),
                    _ => return raw.clone(),
                }
            } else {
                return raw.clone();
            }
        }
        Protocol::OpenAiResponses => {
            if obj.get("previous_response_id").and_then(Value::as_str).is_some_and(|id| !id.is_empty()) {
                return raw.clone();
            }
            let instruction = refract_codec::openai_responses::developer_message(prompt);
            match obj.get_mut("input") {
                Some(Value::Array(items)) => {
                    let leading = items.iter().take_while(|item| {
                        is_system_instruction(item)
                            && item.get("type").is_none_or(|kind| kind == "message")
                    }).count();
                    items.insert(leading, instruction);
                }
                Some(input @ Value::String(_)) => {
                    *input = json!([instruction, {"role": "user", "content": input.as_str()}]);
                }
                _ => return raw.clone(),
            }
        }
        Protocol::AnthropicMessages => match obj.get_mut("system") {
            Some(Value::String(existing)) => append_system_paragraph(existing, prompt),
            Some(Value::Array(parts)) if !parts.is_empty() => {
                parts.push(json!({ "type": "text", "text": format!("\n\n{prompt}") }));
            }
            None | Some(Value::Null | Value::Array(_)) => {
                obj.insert("system".to_string(), Value::String(prompt.to_string()));
            }
            _ => return raw.clone(),
        },
        Protocol::GeminiGenAi => {
            let names = ["systemInstruction", "system_instruction"];
            let key = names.into_iter().find(|key| obj.get(*key).is_some_and(|value| !value.is_null()));
            if let Some(key) = key {
                let Some(parts) = obj.get_mut(key).and_then(|value| value.get_mut("parts")).and_then(Value::as_array_mut) else {
                    return raw.clone();
                };
                let text = if parts.is_empty() { prompt.to_owned() } else { format!("\n\n{prompt}") };
                parts.push(json!({ "text": text }));
            } else {
                let key = names.into_iter().find(|key| obj.contains_key(*key)).unwrap_or(names[0]);
                obj.insert(key.to_owned(), json!({ "parts": [{ "text": prompt }] }));
            }
        }
        _ => return raw.clone(),
    }
    serde_json::to_vec(&val).map(Bytes::from).unwrap_or_else(|_| raw.clone())
}

fn is_system_instruction(item: &Value) -> bool {
    matches!(item.get("role").and_then(Value::as_str), Some("system" | "developer"))
}

fn append_system_paragraph(text: &mut String, prompt: &str) {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(prompt);
}

/// Detects `compaction_trigger` items inside Responses `input[]`, deduplicates them,
/// and keeps a single `{"type":"compaction_trigger"}` as the trailing item (matching LinkSyncx v2).
pub fn normalize_compaction_trigger_order(raw: &Bytes) -> (Bytes, bool) {
    let Ok(mut val) = serde_json::from_slice::<Value>(raw) else {
        return (raw.clone(), false);
    };
    normalize_compaction_json(raw, &mut val)
}

fn normalize_compaction_json(raw: &Bytes, val: &mut Value) -> (Bytes, bool) {
    let Some(obj) = val.as_object_mut() else {
        return (raw.clone(), false);
    };
    let Some(Value::Array(items)) = obj.get_mut("input") else {
        return (raw.clone(), false);
    };
    let mut trigger_count = 0usize;
    for item in items.iter() {
        if item.get("type").and_then(Value::as_str) == Some("compaction_trigger") {
            trigger_count += 1;
        }
    }
    if trigger_count == 0 {
        return (raw.clone(), false);
    }
    let already_single_last = trigger_count == 1
        && items
            .last()
            .and_then(|v| v.get("type"))
            .and_then(Value::as_str)
            == Some("compaction_trigger");
    if already_single_last {
        return (raw.clone(), true);
    }
    let mut reordered = Vec::with_capacity(items.len() - trigger_count + 1);
    for item in items.drain(..) {
        if item.get("type").and_then(Value::as_str) == Some("compaction_trigger") {
            continue;
        }
        reordered.push(item);
    }
    reordered.push(json!({ "type": "compaction_trigger" }));
    *items = reordered;
    let encoded = serde_json::to_vec(val)
        .map(Bytes::from)
        .unwrap_or_else(|_| raw.clone());
    (encoded, true)
}

/// Forwards safe client protocol/session negotiation headers and ensures
/// `x-codex-beta-features` advertises `remote_compaction_v2` for native v2 compaction.
pub fn extract_forwarded_upstream_headers(
    headers: Option<&axum::http::HeaderMap>,
    ensure_remote_compaction_v2: bool,
) -> Vec<(String, String)> {
    const FORWARD_KEYS: &[&str] = &[
        "x-codex-beta-features",
        "openai-beta",
        "anthropic-beta",
        "originator",
        "conversation_id",
        "session_id",
        "chatgpt-account-id",
    ];
    let mut out: Vec<(String, String)> = Vec::new();
    let mut beta_tokens: Vec<String> = Vec::new();

    if let Some(hdrs) = headers {
        for &key in FORWARD_KEYS {
            if key == "x-codex-beta-features" {
                for val in hdrs.get_all(key) {
                    if let Ok(s) = val.to_str() {
                        for tok in s.split(',') {
                            let clean = tok.trim();
                            if !clean.is_empty() && !beta_tokens.iter().any(|t| t == clean) {
                                beta_tokens.push(clean.to_string());
                            }
                        }
                    }
                }
            } else if let Some(val) = hdrs.get(key).and_then(|v| v.to_str().ok()) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    out.push((key.to_string(), trimmed.to_string()));
                }
            }
        }
    }

    if ensure_remote_compaction_v2 && !beta_tokens.iter().any(|t| t == "remote_compaction_v2") {
        beta_tokens.push("remote_compaction_v2".to_string());
    }
    if !beta_tokens.is_empty() {
        out.push(("x-codex-beta-features".to_string(), beta_tokens.join(",")));
    }
    out
}

/// DeepSeek `/v1/responses` requires stateless mode (`store: false`, no `previous_response_id`)
/// and expects `function_call_output.output` items to be JSON strings rather than structured arrays.
pub fn normalize_deepseek_responses_body(raw: &Bytes) -> Bytes {
    let Ok(mut val) = serde_json::from_slice::<Value>(raw) else {
        return raw.clone();
    };
    let Some(obj) = val.as_object_mut() else {
        return raw.clone();
    };
    let mut modified = false;
    if obj.get("store").and_then(Value::as_bool) != Some(false) {
        obj.insert("store".to_string(), Value::Bool(false));
        modified = true;
    }
    if obj.remove("previous_response_id").is_some() {
        modified = true;
    }
    if let Some(Value::Array(items)) = obj.get_mut("input") {
        for item in items.iter_mut() {
            if let Some(item_obj) = item.as_object_mut()
                && item_obj.get("type").and_then(Value::as_str) == Some("function_call_output")
                && let Some(output_val) = item_obj.get_mut("output")
                && !output_val.is_string()
                && let Ok(serialized) = serde_json::to_string(output_val)
            {
                *output_val = Value::String(serialized);
                modified = true;
            }
        }
    }
    if !modified {
        return raw.clone();
    }
    serde_json::to_vec(&val).map(Bytes::from).unwrap_or_else(|_| raw.clone())
}

pub(crate) struct AccountConcGuard {
    state: AppState,
    account_id: String,
    active: bool,
}

impl AccountConcGuard {
    pub(crate) fn acquire(state: &AppState, account_id: &str, limit: Option<u32>) -> Option<Self> {
        if state.try_acquire_account_conc(account_id, limit) {
            Some(Self {
                state: state.clone(),
                account_id: account_id.to_string(),
                active: true,
            })
        } else {
            None
        }
    }

    async fn acquire_sticky(state: &AppState, account_id: &str, limit: Option<u32>) -> Option<Self> {
        if let Some(guard) = Self::acquire(state, account_id, limit) {
            return Some(guard);
        }
        const STICKY_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
        state.wait_for_account_conc(account_id, limit, STICKY_WAIT_TIMEOUT).await.then(|| Self {
            state: state.clone(),
            account_id: account_id.to_owned(),
            active: true,
        })
    }
}

impl Drop for AccountConcGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.state.release_account_conc(&self.account_id);
        }
    }
}

/// Derives account affinity from explicit client session signals or a stable prompt prefix.
pub fn extract_sticky_key_8_tier(
    api_key_id: Uuid,
    group_id: Uuid,
    headers: Option<&HeaderMap>,
    raw_body: &Bytes,
    model: &str,
    explicit_hint: Option<&str>,
) -> Option<String> {
    let parsed = serde_json::from_slice::<Value>(raw_body).ok();
    let signal = sticky_signal(headers, parsed.as_ref(), model, explicit_hint);
    scope_sticky_key(api_key_id, group_id, signal.as_deref())
}

fn sticky_signal(
    headers: Option<&HeaderMap>,
    parsed: Option<&Value>,
    model: &str,
    explicit_hint: Option<&str>,
) -> Option<String> {
    let mut raw_signal: Option<String> = explicit_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("hdr:{s}"));

    if raw_signal.is_none()
        && let Some(hdrs) = headers
    {
        for name in [
            "x-refract-session",
            "session_id",
            "x-session-id",
            "x-conversation-id",
            "conversation_id",
            "x-anthropic-session-id",
            "session-id",
            "x-session-affinity",
            "x-opencode-session",
        ] {
            if let Some(val) = hdrs.get(name).and_then(|v| v.to_str().ok())
                && !val.trim().is_empty()
            {
                raw_signal = Some(format!("hdr:{}", val.trim()));
                break;
            }
        }
    }

    if raw_signal.is_none()
        && let Some(val) = parsed
    {
        for key in ["prompt_cache_key", "previous_response_id"] {
            if let Some(s) = val.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                raw_signal = Some(format!("{key}:{}", s.trim()));
                break;
            }
        }
        if raw_signal.is_none()
            && let Some(conv) = val.get("conversation")
        {
            let cid = conv
                .as_str()
                .or_else(|| conv.get("id").and_then(Value::as_str));
            if let Some(s) = cid
                && !s.trim().is_empty()
            {
                raw_signal = Some(format!("conv:{}", s.trim()));
            }
        }
        if raw_signal.is_none()
            && let Some(uid) = val
                .get("metadata")
                .and_then(|m| m.get("user_id"))
                .and_then(Value::as_str)
            && !uid.trim().is_empty()
        {
            let trimmed = uid.trim();
            let sid = trimmed
                .find("session_")
                .map(|idx| &trimmed[idx..])
                .unwrap_or(trimmed);
            raw_signal = Some(format!("meta_uid:{sid}"));
        }
        if raw_signal.is_none() {
            let mut hasher = Sha256::new();
            let mut has_cache_prefix = false;
            if let Some(sys) = val.get("system") {
                let s = sys.to_string();
                if s.contains("cache_control") {
                    hasher.update(s.as_bytes());
                    has_cache_prefix = true;
                }
            }
            if let Some(Value::Array(msgs)) = val.get("messages") {
                for m in msgs.iter().take(6) {
                    let s = m.to_string();
                    if s.contains("cache_control") {
                        hasher.update(s.as_bytes());
                        has_cache_prefix = true;
                    }
                }
            }
            if has_cache_prefix {
                raw_signal = Some(format!("cc:{:x}", hasher.finalize()));
            }
        }
        if raw_signal.is_none() {
            raw_signal = prompt_prefix_signal(val, model);
        }
        if raw_signal.is_none()
            && let Some(u) = val.get("user").and_then(Value::as_str)
            && !u.trim().is_empty()
        {
            raw_signal = Some(format!("user:{}", u.trim()));
        }
    }

    raw_signal
}

fn prompt_prefix_signal(body: &Value, model: &str) -> Option<String> {
    let mut hasher = Sha256::new();
    if let Some(transcript) = body.get("messages").or_else(|| body.get("input")) {
        let turns = transcript.as_array()?;
        let first_user = turns.iter().find_map(|turn| {
            if turn["type"] == "input_text" {
                return turn.get("text");
            }
            if turn["role"] == "user" {
                return turn.get("content");
            }
            None
        })?;
        if first_user.is_null() {
            return None;
        }
        hasher.update(b"openai-prompt-prefix:v1:");
        hasher.update(model.as_bytes());
        for key in ["system", "instructions", "tools", "functions", "tool_choice"] {
            if let Some(value) = body.get(key) {
                hasher.update(key.as_bytes());
                hash_json(&mut hasher, value);
            }
        }
        hasher.update(b"prefix-messages:");
        for turn in turns.iter().take_while(|turn| matches!(turn["role"].as_str(), Some("system" | "developer"))) {
            hash_json(&mut hasher, turn);
        }
        hasher.update(b"first-user:");
        hash_json(&mut hasher, first_user);
    } else {
        let first_turn = body.get("contents")?.as_array()?.first()?;
        hasher.update(model.as_bytes());
        if let Some(system) = body.get("system").or_else(|| body.get("instructions")) {
            hash_json(&mut hasher, system);
        }
        hash_json(&mut hasher, first_turn);
    }
    Some(format!("turn:{:x}", hasher.finalize()))
}

fn hash_json(hasher: &mut Sha256, value: &Value) {
    struct HashWriter<'a>(&'a mut Sha256);
    impl std::io::Write for HashWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let _ = serde_json::to_writer(HashWriter(hasher), value);
}

fn scope_sticky_key(api_key_id: Uuid, group_id: Uuid, signal: Option<&str>) -> Option<String> {
    signal.map(|sig| {
        let mut h = Sha256::new();
        h.update(b"refract:sticky:v2:");
        h.update(api_key_id.as_bytes());
        h.update(b":");
        h.update(group_id.as_bytes());
        h.update(b":");
        h.update(sig.as_bytes());
        format!("{:x}", h.finalize())
    })
}

fn self_sticky_key(key: &ApiKeySnapshot, signal: Option<&str>) -> Option<String> {
    scope_sticky_key(key.api_key_id, key.tenant_id, signal).map(|key| format!("self:{key}"))
}

async fn self_sticky_account(state: &AppState, key: Option<&str>) -> Option<String> {
    let key = key?;
    if let Some(account) = state.router.session_account(key, Instant::now()) {
        return Some(account);
    }
    if let Some(redis) = &state.redis
        && let Some(account) = redis.get_ephemeral(key).await.ok().flatten()
    {
        return Some(account);
    }
    state.router.pending_session_account(key)
}

async fn clear_account_transient_strikes(state: &AppState, account_id: &str) {
    let mut guard = state.records.write().await;
    if let Some(acc) = guard.accounts.get_mut(account_id)
        && !acc.openai_403_strikes.is_empty()
    {
        acc.openai_403_strikes.clear();
    }
}

fn apply_temporary_account_rule(
    account: &mut crate::state::AccountAdminRecord,
    error: &CanonicalError,
    message: &str,
    raw: &str,
    now: DateTime<Utc>,
    keyword_only: bool,
) -> bool {
    if !account.temp_unschedulable_enabled {
        return false;
    }
    let matched = account.temp_unschedulable_rules.iter().find(|rule| {
        if keyword_only && rule.keywords.is_empty() {
            return false;
        }
        if rule.error_code != 0 && rule.error_code != error.http_status {
            return false;
        }
        (rule.error_code != 0 && rule.keywords.is_empty())
            || rule.keywords.iter().any(|keyword| {
                let keyword = keyword.trim().to_ascii_lowercase();
                !keyword.is_empty() && (message.contains(&keyword) || raw.contains(&keyword))
            })
    });
    let Some(rule) = matched else { return false; };
    let minutes = i64::from(rule.duration_minutes.max(1));
    let until = now + chrono::Duration::minutes(minutes);
    if account.temp_unschedulable_until.is_none_or(|current| until >= current) {
        account.temp_unschedulable_until = Some(until);
        account.temp_unschedulable_reason = Some(if rule.description.trim().is_empty() {
            format!("规则命中 HTTP {} ({}m)", error.http_status, minutes)
        } else {
            rule.description.clone()
        });
    }
    true
}

const POOL_OVERLOAD_KIND: &str = "PoolUpstreamOverload";
const UPSTREAM_ACCOUNT_ERROR_KIND: &str = "UpstreamAccountError";

fn overload_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    ["currently overloaded", "servers are overloaded", "server is overloaded"]
        .iter().any(|marker| message.contains(marker))
}

pub(crate) fn is_upstream_overload_response(status: u16, message: &str) -> bool {
    status == 529 || ((status == 400 || status >= 500)
        && (overload_message(message) || message.to_ascii_lowercase().contains("selected model is at capacity")))
}

pub(crate) fn is_upstream_overload(error: &CanonicalError) -> bool {
    let is_overload_code = |code: &str| {
        code.eq_ignore_ascii_case("server_is_overloaded") || code.eq_ignore_ascii_case("overloaded_error")
    };
    error.upstream_code.as_deref().is_some_and(is_overload_code)
        || error.upstream_type.as_deref().is_some_and(is_overload_code)
        || is_upstream_overload_response(error.http_status, &error.message)
}

async fn is_pool_overload(state: &AppState, account_id: &str, error: &CanonicalError) -> bool {
    is_upstream_overload(error) && state.records.read().await.accounts.get(account_id)
        .is_some_and(|account| account.pool_mode)
}

fn is_request_body_buffer_capacity_error(error: &CanonicalError) -> bool {
    error.http_status == 503
        && error.message.to_ascii_lowercase().contains("request body buffering capacity is exhausted")
}

pub(crate) fn should_fail_over(error: &CanonicalError) -> bool {
    is_upstream_overload(error)
        || error.retry_disposition(FirstByteBarrier::PreFirstByte) == RetryDisposition::FailoverNextAccount
}

fn retry_with_other_protocol(err: &CanonicalError, stream: bool, path: ExecutionPath) -> bool {
    is_explicit_endpoint_rejection(err)
        || (stream && crate::state::stream_rejected(err))
        || (path == ExecutionPath::IrPath && err.kind == ErrorKind::CapabilityUnsupported)
}

fn pool_retry_delay(
    error: &CanonicalError,
    allowed_statuses: &[u16],
    retries_done: u32,
    max_retries: u32,
) -> Option<Duration> {
    if retries_done >= max_retries
        || !allowed_statuses.contains(&error.http_status)
        || upstream_request_rejected(error)
    {
        return None;
    }

    if error.http_status == 429 && let Some(wait_ms) = error.retry_after_ms {
        return (retries_done == 0 && wait_ms <= 1_000)
            .then(|| Duration::from_millis(wait_ms.max(150)));
    }

    Some(Duration::from_millis(150))
}

async fn record_stream_account_outcome(
    state: &AppState,
    account_id: &str,
    model: &str,
    error: Option<&CanonicalError>,
    duration_ms: u64,
    rate_limits: Option<&UpstreamRateLimitSnapshot>,
) -> bool {
    if let Some(error) = error {
        apply_account_failure_policy(state, account_id, model, error, None, rate_limits, true).await;
        let pool_overload = is_pool_overload(state, account_id, error).await;
        if pool_overload || !counts_for_upstream_availability(error) {
            return pool_overload;
        }
    } else {
        if let Some(rate_limits) = rate_limits {
            state.apply_rate_limit_snapshot(account_id, rate_limits).await;
        }
        clear_account_transient_strikes(state, account_id).await;
    }
    state.record_channel_outcome(
        account_id, error.is_none(), error.map_or(200, |error| error.http_status),
        duration_ms, error.map(|error| error.message.clone()),
    ).await;
    false
}

async fn handle_upstream_account_failure(
    state: &AppState,
    account_id: &str,
    model: &str,
    err: &CanonicalError,
) -> (bool, Option<String>) {
    let rate_limits = state.driver.take_rate_limits(account_id);
    let raw_body = state.driver.take_raw_error_body(account_id);
    let isolated = apply_account_failure_policy(
        state, account_id, model, err, raw_body.as_deref(), rate_limits.as_ref(), false,
    ).await;
    (isolated, raw_body)
}

async fn apply_account_failure_policy(
    state: &AppState,
    account_id: &str,
    model: &str,
    err: &CanonicalError,
    raw_body: Option<&str>,
    rate_limits: Option<&UpstreamRateLimitSnapshot>,
    in_stream: bool,
) -> bool {
    if err.upstream_code.as_deref() == Some(refract_upstream::auth::OAUTH_REFRESH_REVOKED) {
        if state.apply_oauth_refresh_updates().await {
            state.persist_site_state().await;
        }
        return true;
    }
    if err.upstream_code.as_deref() == Some("oauth_refresh_unavailable") {
        return true;
    }
    if is_request_body_buffer_capacity_error(err) || upstream_cyber_rejection(err)
        || (upstream_request_rejected(err) && !is_upstream_account_error(err)
            && !upstream_model_unsupported(err) && !is_upstream_overload(err))
        || is_explicit_endpoint_rejection(err)
    {
        return false;
    }

    let body_lower = raw_body.unwrap_or(&err.message).to_ascii_lowercase();
    let msg_lower = err.message.to_ascii_lowercase();
    let now = Utc::now();
    let pool_mode = state.records.read().await.accounts.get(account_id).is_some_and(|account| account.pool_mode);
    if !pool_mode && err.http_status == 429 && !is_upstream_overload(err)
        && let Some(rate_limits) = rate_limits
    {
        state.apply_rate_limit_snapshot(account_id, rate_limits).await;
    }
    let has_refresh_token = err.http_status == 401 && !pool_mode
        && matches!(state.creds.get(account_id).await,
            Some(refract_upstream::AccountCredential::OAuth { state, .. }) if !state.refresh_token.trim().is_empty());

    let refresh_deadline = {
        let mut guard = state.records.write().await;
        let Some(acc) = guard.accounts.get_mut(account_id) else { return false; };
        let mut refresh_deadline = None;
        if err.http_status != 401
            && apply_temporary_account_rule(acc, err, &msg_lower, &body_lower, now, in_stream)
        {
            // Explicit channel rules also apply in pool mode.
        } else if acc.pool_mode {
            return false;
        } else if err.http_status == 529 {
            extend_account_deadline(&mut acc.overload_until, now + chrono::Duration::minutes(10));
        } else if is_upstream_overload(err) {
            return false;
        } else if upstream_model_unsupported(err) {
            if !matches!(err.http_status, 400 | 404) || model.is_empty() {
                return false;
            }
            extend_model_limit(acc, model, now + chrono::Duration::minutes(30));
        } else {
            match err.http_status {
                403 if is_proxy_block(&body_lower) => return false,
                403 if acc.platform == "openai" || acc.credential_kind == "api_key" => {
                    acc.openai_403_strikes.retain(|ts| (now - *ts).num_minutes() < 180);
                    acc.openai_403_strikes.push(now);
                    let strikes = acc.openai_403_strikes.len();
                    if strikes >= 3 {
                        acc.auth_error = Some("上游多次拒绝访问（HTTP 403），请检查上游权限".into());
                    } else if extend_account_deadline(&mut acc.temp_unschedulable_until, now + chrono::Duration::minutes(10)) {
                        acc.temp_unschedulable_reason = Some(format!("上游拒绝访问（HTTP 403，{strikes}/3）"));
                    }
                }
                403 => acc.auth_error = Some("上游拒绝访问（HTTP 403），请检查上游权限".into()),
                401 => {
                    let revoked = matches!(err.upstream_code.as_deref(), Some("token_invalidated" | "token_revoked"))
                        || (acc.platform == "openai" && raw_body.is_some_and(|raw| {
                            serde_json::from_str::<Value>(raw).ok().is_some_and(|v| v["detail"] == "Unauthorized")
                        }));
                    if has_refresh_token && !revoked {
                        let until = now + chrono::Duration::minutes(10);
                        if !acc.temp_unschedulable_until.is_some_and(|current| current > now)
                            && extend_account_deadline(&mut acc.temp_unschedulable_until, until)
                        {
                            acc.temp_unschedulable_reason = Some(crate::state::OPENAI_401_COOLDOWN.to_string());
                            refresh_deadline = Some(until);
                        }
                    } else {
                        acc.auth_error = Some("上游凭据无效（HTTP 401），请更新凭据或重新授权".into());
                    }
                }
                402 => acc.apply_billing_cooldown(now),
                400 if is_upstream_account_error(err) => {
                    acc.auth_error = Some("上游账号或计费异常（HTTP 400），请检查上游账号".into());
                }
                429 => {
                    let wait_ms = err.retry_after_ms.unwrap_or(5_000).clamp(5_000, 7 * 86_400_000) as i64;
                    let reset = now + chrono::Duration::milliseconds(wait_ms);
                    if !model.is_empty()
                        && ["model_rate_limit", "per model", "for model"].iter().any(|term| body_lower.contains(term))
                    {
                        extend_model_limit(acc, model, reset);
                    } else {
                        extend_account_deadline(&mut acc.rate_limit_reset_at, reset);
                    }
                }
                _ => return false,
            }
        }
        if acc.owner_tenant_id.is_none() {
            state.sync_account_constraints_to_router(acc);
        }
        refresh_deadline
    };

    if let Some(until) = refresh_deadline {
        let state = state.clone();
        let account_id = account_id.to_owned();
        tokio::spawn(async move {
            if state.creds.force_refresh(&account_id).await.is_ok() {
                let mut records = state.records.write().await;
                if let Some(account) = records.accounts.get_mut(&account_id)
                    && account.temp_unschedulable_reason.as_deref() == Some(crate::state::OPENAI_401_COOLDOWN)
                    && account.temp_unschedulable_until == Some(until)
                {
                    account.temp_unschedulable_until = None;
                    account.temp_unschedulable_reason = None;
                    state.sync_account_constraints_to_router(account);
                }
            }
            state.apply_oauth_refresh_updates().await;
            state.persist_site_state().await;
        });
    }
    state.persist_site_state().await;
    true
}

fn extend_account_deadline(deadline: &mut Option<DateTime<Utc>>, until: DateTime<Utc>) -> bool {
    if deadline.is_some_and(|current| current >= until) {
        return false;
    }
    *deadline = Some(until);
    true
}

fn extend_model_limit(account: &mut crate::state::AccountAdminRecord, model: &str, until: DateTime<Utc>) {
    account.model_rate_limits.entry(model.to_owned())
        .and_modify(|current| *current = (*current).max(until))
        .or_insert(until);
}

fn is_proxy_block(lower: &str) -> bool {
    lower.contains("<html") || lower.contains("<!doctype html") || lower.contains("error code: 1010")
}

fn contains_html_error(text: &str) -> bool {
    static HTML: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    HTML.get_or_init(|| regex::Regex::new(concat!(
        r"(?i)(?:<|&lt;|&#0*60;|&#x0*3c;|\\u003c)\s*/?\s*",
        r"(?:!doctype\s+html|html|head|body|title|meta|script|style|iframe|base|h[1-6]|div|p|pre|table|br)",
        r"(?:\s|/|>|&gt;|&#0*62;|&#x0*3e;|\\u003e|$)",
    )).expect("HTML error markers")).is_match(text)
}

const HTML_ERROR_MESSAGE: &str = "上游返回了异常响应，请稍后重试";

fn filtered_html_error(error: &CanonicalError) -> CanonicalError {
    CanonicalError::new(ErrorKind::UpstreamUnavailable, error.http_status, HTML_ERROR_MESSAGE)
        .with_upstream_meta(None, None, error.retry_after_ms)
}

fn is_upstream_account_error(error: &CanonicalError) -> bool {
    if matches!(error.http_status, 401 | 402) {
        return true;
    }
    let message = error.message.to_ascii_lowercase();
    error.http_status == 400 && ["organization has been disabled", "identity verification is required", "credit balance is too low"]
        .iter().any(|phrase| message.contains(phrase))
}

fn filter_blocked_beta_headers(
    headers: &[(String, String)],
    blocked_betas: &[String],
) -> Vec<(String, String)> {
    if blocked_betas.is_empty() {
        return headers.to_vec();
    }
    let blocked: Vec<String> = blocked_betas
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if blocked.is_empty() {
        return headers.to_vec();
    }
    let mut out = Vec::with_capacity(headers.len());
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("anthropic-beta") || k.eq_ignore_ascii_case("x-codex-beta-features") {
            let kept: Vec<&str> = v
                .split(',')
                .map(str::trim)
                .filter(|tok| !tok.is_empty() && !blocked.iter().any(|b| b == &tok.to_ascii_lowercase()))
                .collect();
            if !kept.is_empty() {
                out.push((k.clone(), kept.join(",")));
            }
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

fn is_warmup_request(raw_body: &Bytes) -> bool {
    let Ok(val) = serde_json::from_slice::<Value>(raw_body) else {
        return false;
    };
    let has_tools = val
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if has_tools {
        return false;
    }
    let max_tok = val
        .get("max_tokens")
        .or_else(|| val.get("max_output_tokens"))
        .and_then(Value::as_u64);
    if max_tok.is_some_and(|m| m > 32) {
        return false;
    }
    let text_opt = val
        .get("messages")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 1)
        .and_then(|a| a.first())
        .and_then(|m| {
            m.get("content").and_then(|c| {
                c.as_str().or_else(|| {
                    c.as_array()
                        .and_then(|arr| arr.first())
                        .and_then(|b| b.get("text").and_then(Value::as_str))
                })
            })
        })
        .or_else(|| val.get("input").and_then(Value::as_str));
    text_opt.is_some_and(|t| {
        let lower = t.trim().to_ascii_lowercase();
        lower == "warmup" || lower == "ping" || lower == "hi"
    })
}

fn synthetic_warmup_response(ingress: Protocol, model: &str, stream: bool, req_id: Uuid) -> Response {
    if stream {
        let sse = match ingress {
            Protocol::AnthropicMessages => format!(
                "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_{req_id}\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"{model}\",\"content\":[],\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"ok\"}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
            ),
            Protocol::OpenAiResponses => format!(
                "event: response.created\ndata: {{\"type\":\"response.created\",\"sequence_number\":0,\"response\":{{\"id\":\"resp_{req_id}\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"{model}\",\"output\":[]}}}}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"sequence_number\":1,\"response\":{{\"id\":\"resp_{req_id}\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"{model}\",\"output\":[{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"ok\"}}]}}]}}}}\n\ndata: [DONE]\n\n"
            ),
            _ => format!(
                "data: {{\"id\":\"chatcmpl-{req_id}\",\"object\":\"chat.completion.chunk\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"ok\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
            ),
        };
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(sse))
            .unwrap();
    }
    let body = match ingress {
        Protocol::AnthropicMessages => json!({
            "id": format!("msg_{req_id}"),
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [{ "type": "text", "text": "ok" }],
            "stop_reason": "end_turn",
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        }),
        Protocol::OpenAiResponses => json!({
            "id": format!("resp_{req_id}"),
            "object": "response",
            "status": "completed",
            "model": model,
            "output": [{ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "ok" }] }],
            "usage": { "input_tokens": 1, "output_tokens": 1, "total_tokens": 2 }
        }),
        Protocol::GeminiGenAi => json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "ok" }] }, "finishReason": "STOP" }],
            "usageMetadata": { "promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2 }
        }),
        _ => json!({
            "id": format!("chatcmpl-{req_id}"),
            "object": "chat.completion",
            "model": model,
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": "ok" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
        }),
    };
    (StatusCode::OK, Json(body)).into_response()
}

fn format_mid_stream_sse_error(
    err: &CanonicalError,
    ingress: Protocol,
    request_id: Uuid,
    model: &str,
) -> Bytes {
    let err = upstream_client_error(err);
    let created_at = Utc::now().timestamp();
    let payload = match ingress {
        Protocol::OpenAiResponses => {
            let ev = json!({
                "type": "response.failed",
                "sequence_number": 9999,
                "response": {
                    "id": format!("resp_{request_id}"),
                    "object": "response",
                    "created_at": created_at,
                    "status": "failed",
                    "model": model,
                    "error": openai_error_fields(&err, "api_error"),
                    "output": [],
                }
            });
            format!("event: response.failed\ndata: {ev}\n\ndata: [DONE]\n\n")
        }
        Protocol::AnthropicMessages => {
            let ev = json!({
                "type": "error",
                "error": {
                    "type": err.upstream_type.clone().unwrap_or_else(|| "api_error".to_string()),
                    "message": err.message,
                }
            });
            format!("event: error\ndata: {ev}\n\n")
        }
        Protocol::GeminiGenAi => {
            let ev = json!({
                "error": {
                    "code": err.http_status,
                    "message": err.message,
                    "status": google_status_str(err.http_status),
                }
            });
            format!("data: {ev}\n\n")
        }
        _ => {
            let ev = json!({"error": openai_error_fields(&err, "api_error")});
            format!("data: {ev}\n\ndata: [DONE]\n\n")
        }
    };
    Bytes::from(payload)
}

fn bridge_compact_json_to_sse(body: &Bytes, request_id: Uuid, model: &str) -> Bytes {
    let parsed = serde_json::from_slice::<Value>(body).unwrap_or_else(|_| {
        json!({
            "id": format!("resp_{request_id}"),
            "object": "response",
            "status": "completed",
            "model": model,
            "output": [],
        })
    });
    let created = json!({
        "type": "response.created",
        "sequence_number": 0,
        "response": {
            "id": parsed.get("id").cloned().unwrap_or_else(|| json!(format!("resp_{request_id}"))),
            "object": "response",
            "status": "in_progress",
            "model": model,
            "output": [],
        }
    });
    let completed = json!({
        "type": "response.completed",
        "sequence_number": 1,
        "response": parsed,
    });
    Bytes::from(format!(
        "event: response.created\ndata: {created}\n\nevent: response.completed\ndata: {completed}\n\ndata: [DONE]\n\n"
    ))
}

fn match_error_passthrough_rule<'a>(
    err: &CanonicalError,
    platform: &str,
    raw_body: Option<&str>,
    rules: &'a [crate::state::ErrorPassthroughRule],
) -> Option<&'a crate::state::ErrorPassthroughRule> {
    let mut active: Vec<&crate::state::ErrorPassthroughRule> =
        rules.iter().filter(|r| r.enabled).collect();
    active.sort_by_key(|r| r.priority);
    let body_lower = raw_body.unwrap_or(&err.message).to_ascii_lowercase();
    let msg_lower = err.message.to_ascii_lowercase();
    let plat_lower = platform.to_ascii_lowercase();

    for rule in active {
        if !rule.platforms.is_empty()
            && !rule
                .platforms
                .iter()
                .any(|p| p.trim().to_ascii_lowercase() == plat_lower)
        {
            continue;
        }
        if !rule.error_codes.is_empty() && !rule.error_codes.contains(&err.http_status) {
            continue;
        }
        if !rule.keywords.is_empty() {
            let kws: Vec<String> = rule
                .keywords
                .iter()
                .map(|k| k.trim().to_ascii_lowercase())
                .filter(|k| !k.is_empty())
                .collect();
            let kw_ok = if rule.match_mode == "all" {
                kws.iter()
                    .all(|k| body_lower.contains(k) || msg_lower.contains(k))
            } else {
                kws.iter()
                    .any(|k| body_lower.contains(k) || msg_lower.contains(k))
            };
            if !kw_ok {
                continue;
            }
        }
        return Some(rule);
    }
    None
}

fn error_for_passthrough_rule(err: &CanonicalError, rule: &crate::state::ErrorPassthroughRule) -> CanonicalError {
    let status = if rule.passthrough_code {
        err.http_status
    } else {
        rule.response_code.unwrap_or(err.http_status)
    };
    let mut visible = if rule.passthrough_body {
        sanitized_upstream_error(err)
    } else {
        let mut visible = upstream_client_error(err);
        if let Some(message) = rule.custom_message.as_deref().filter(|message| !message.trim().is_empty()) {
            visible.message = message.to_owned();
        }
        visible
    };
    visible.http_status = status;
    visible
}

fn platform_request_upstream_cost(
    catalog: &refract_store::PricingCatalog,
    (upstream_model, requested_model, native_web_tool): (&str, &str, bool),
    account_id: &str,
    group_id: &str,
    usage: &NormalizedUsage,
    cost: &CostBreakdown,
    multiplier_bps: u32,
) -> i64 {
    let calculate = |model: &str| {
        catalog.calculate_upstream_cost(model, usage, Some(account_id), Some(group_id), multiplier_bps, native_web_tool)
    };
    calculate(upstream_model)
        .or_else(|| calculate(requested_model))
        .unwrap_or_else(|| {
            ((i128::from(cost.base_nano_cny) * i128::from(multiplier_bps) + 5_000) / 10_000) as i64
        })
}

fn usage_for_customer_billing(
    usage: &NormalizedUsage,
    requested_tier: Option<refract_ir::OpenAiServiceTier>,
) -> Cow<'_, NormalizedUsage> {
    let tier = requested_tier.map(|tier| tier.as_str());
    if usage.service_tier.as_deref() == tier {
        return Cow::Borrowed(usage);
    }
    let mut billing_usage = usage.clone();
    billing_usage.service_tier = tier.map(str::to_owned);
    Cow::Owned(billing_usage)
}

pub fn extract_bearer_or_api_key(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer "))
    {
        return Some(token.trim().to_string());
    }
    if let Some(k) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        return Some(k.trim().to_string());
    }
    if let Some(k) = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok()) {
        return Some(k.trim().to_string());
    }
    None
}

pub fn extract_reasoning_effort(raw: &[u8]) -> Option<String> {
    let val: Value = serde_json::from_slice(raw).ok()?;
    reasoning_effort_from_json(&val)
}

fn reasoning_effort_from_json(val: &Value) -> Option<String> {
    let responses_effort = val.pointer("/reasoning/effort").and_then(Value::as_str);
    let direct = responses_effort
        .or_else(|| val.get("reasoning_effort").and_then(Value::as_str))
        .or_else(|| {
            val.get("thinking")
                .and_then(|t| t.get("effort"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            val.get("generationConfig")
                .and_then(|g| g.get("thinkingConfig"))
                .and_then(|tc| tc.get("thinkingLevel"))
                .and_then(Value::as_str)
        });
    if let Some(s) = direct {
        let lower = s.trim().to_ascii_lowercase();
        if !lower.is_empty() {
            if lower == "disabled" && responses_effort.is_some() && has_codex_persistent_mode(val) {
                return Some("persistent".to_owned());
            }
            return Some(lower);
        }
    }
    let budget = val
        .get("thinking")
        .and_then(|t| t.get("budget_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            val.get("generationConfig")
                .and_then(|g| g.get("thinkingConfig"))
                .and_then(|tc| tc.get("thinkingBudget"))
                .and_then(Value::as_u64)
        });
    budget.and_then(|b| {
        if b == 0 {
            None
        } else if b >= 16384 {
            Some("xhigh".to_string())
        } else if b >= 8192 {
            Some("high".to_string())
        } else if b >= 2048 {
            Some("medium".to_string())
        } else {
            Some("low".to_string())
        }
    })
}

fn has_codex_persistent_mode(val: &Value) -> bool {
    // Codex keeps earlier mode instructions in the input. The last block wins after a mode switch.
    let Some(items) = val["input"].as_array() else {
        return false;
    };
    items.iter()
        .rev()
        .filter(|item| item["role"] == "developer")
        .filter_map(|item| item["content"].as_array())
        .flat_map(|content| content.iter().rev())
        .filter_map(|part| part["text"].as_str())
        .find_map(|text| {
            let (_, block) = text.rsplit_once("<persistent_mode>")?;
            let (instruction, _) = block.split_once("</persistent_mode>")?;
            Some(!instruction.trim_start().starts_with(
                "The previously provided persistent-mode instructions no longer apply.",
            ))
        })
        .unwrap_or(false)
}

pub fn detect_request_mode(raw: &[u8], stream: bool, is_image: bool) -> String {
    if is_image {
        return "image".to_string();
    }
    let parsed = serde_json::from_slice::<Value>(raw).ok();
    request_mode_from_json(parsed.as_ref(), stream).to_owned()
}

fn sync_log_mode(mode: &str, aggregated: bool) -> String {
    if aggregated && mode == "sync" { "sync_aggregated".into() } else { mode.into() }
}

fn request_mode_from_json(parsed: Option<&Value>, stream: bool) -> &'static str {
    if let Some(val) = parsed {
        let has_trigger = val
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|it| it.get("type").and_then(Value::as_str) == Some("compaction_trigger"))
            });
        let is_compact = has_trigger
            || val.get("compact").and_then(Value::as_bool).unwrap_or(false)
            || val
                .get("mode")
                .and_then(Value::as_str)
                .is_some_and(|m| m.eq_ignore_ascii_case("compact"));
        if is_compact {
            return "compact";
        }
    }
    if stream {
        "stream"
    } else {
        "sync"
    }
}

/// Redacts common secret formats, upstream URLs and bearer credentials from diagnostic text.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut tokens = Vec::new();
    let mut redact_bearer = false;
    for part in input.split_whitespace() {
        if redact_bearer {
            tokens.push("***".to_owned());
            redact_bearer = false;
            continue;
        }
        let lower = part.to_ascii_lowercase();
        let url = ["http://", "https://"].iter().filter_map(|scheme| lower.find(scheme)).min();
        if let Some(start) = url {
            tokens.push(format!("{}[upstream-url-redacted]", &part[..start]));
        } else if let Some(start) = part.find("sk-") {
            tokens.push(format!("{}sk-***", &part[..start]));
        } else if let Some(start) = part.find("AIza") {
            tokens.push(format!("{}AIza***", &part[..start]));
        } else {
            tokens.push(part.to_owned());
            redact_bearer = part.trim_matches(|c: char| !c.is_ascii_alphanumeric()).eq_ignore_ascii_case("bearer");
        }
    }
    tokens.join(" ")
}

/// LinkSyncx-aligned channel error taxonomy for availability filtering & diagnostics.
pub const ROUTE_FAILOVER_KIND: &str = "RouteFailover";

fn is_content_policy_error(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    is_cyber_policy_rejection(&text) || [
        "content policy",
        "content_policy",
        "content safety review",
        "content_safety",
        "content_filter",
        "flagged as potentially violating our usage policy",
        "safety policy",
        "safety_violation",
        "image_safety",
        "moderation",
        "安全策略",
        "内容审核",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

fn upstream_request_category(error: &CanonicalError) -> Option<&'static str> {
    for detail in [
        Some(error.message.as_str()),
        error.upstream_code.as_deref(),
        error.upstream_type.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let category = classify_channel_error(0, None, Some(detail));
        if matches!(category, "content_policy" | "context_limit" | "group_access" | "client_cancelled") {
            return Some(category);
        }
    }
    if matches!(error.http_status, 400 | 413 | 422 | 499)
        || (error.http_status == 403
            && classify_channel_error(403, None, Some(&error.message)) == "invalid_request")
    {
        return Some("invalid_request");
    }
    None
}

fn upstream_request_rejected(error: &CanonicalError) -> bool {
    upstream_request_category(error).is_some()
}

fn request_log_error_kind(error: &CanonicalError, pool_overload: bool) -> String {
    if upstream_cyber_rejection(error) {
        "cyber_policy".into()
    } else if pool_overload {
        POOL_OVERLOAD_KIND.to_string()
    } else if is_upstream_account_error(error)
        || (error.http_status == 403 && !upstream_request_rejected(error) && !upstream_model_unsupported(error))
    {
        UPSTREAM_ACCOUNT_ERROR_KIND.to_string()
    } else if upstream_request_category(error) == Some("content_policy") {
        "content_policy".to_string()
    } else if upstream_model_unsupported(error) {
        format!("{:?}", ErrorKind::ModelNotFound)
    } else {
        format!("{:?}", error.kind)
    }
}

pub fn classify_channel_error(
    status_code: u16,
    error_kind: Option<&str>,
    msg: Option<&str>,
) -> &'static str {
    if error_kind == Some(ROUTE_FAILOVER_KIND) {
        return "route_failover";
    }
    let kind_l = error_kind.unwrap_or("").to_ascii_lowercase();
    let msg_l = msg.unwrap_or("").to_ascii_lowercase();

    if is_content_policy_error(&kind_l) || is_content_policy_error(&msg_l) {
        return "content_policy";
    }
    if status_code == 401
        || kind_l.contains("unauthorized")
        || msg_l.contains("invalid api key")
        || msg_l.contains("invalid_api_key")
        || msg_l.contains("密钥无效")
        || msg_l.contains("已过期")
    {
        return "authentication";
    }
    if refract_codec::is_context_limit_error(&msg_l, Some(&kind_l))
        || msg_l.contains("上下文限制")
    {
        return "context_limit";
    }
    if is_model_unsupported_error(status_code, &msg_l)
        || matches!(kind_l.as_str(), "modelnotfound" | "model_not_found"
            | "modelpricenotconfigured" | "model_price_not_configured")
    {
        return "model_unsupported";
    }
    if msg_l.contains("group access")
        || msg_l.contains("group not allowed")
        || msg_l.contains("group_not_allowed")
        || msg_l.contains("未授权访问")
        || msg_l.contains("未授权调用模型")
    {
        return "group_access";
    }
    if status_code == 402
        || kind_l.contains("insufficientbalance")
        || msg_l.contains("余额不足")
        || msg_l.contains("额度已用尽")
        || msg_l.contains("insufficient balance")
        || msg_l.contains("insufficient quota")
    {
        return "quota_or_balance";
    }
    if matches!(status_code, 400 | 413 | 422)
        || kind_l.contains("badrequest")
        || kind_l.contains("invalidrequest")
        || (status_code < 500 && msg_l.trim() == "the provider rejected this request.")
        || msg_l.contains("invalid request")
        || msg_l.contains("missing required")
    {
        return "invalid_request";
    }
    if status_code == 404 {
        return "not_found";
    }
    if status_code == 499 || msg_l.contains("client cancel") {
        return "client_cancelled";
    }
    if status_code == 429
        || kind_l.contains("ratelimit")
        || msg_l.contains("rate limit")
        || msg_l.contains("too many requests")
        || msg_l.contains("并发")
    {
        return "rate_or_capacity";
    }
    if status_code == 408
        || status_code == 504
        || msg_l.contains("timeout")
        || msg_l.contains("timed out")
    {
        return "timeout";
    }
    if status_code == 403 || kind_l.contains("forbidden") {
        return "upstream_forbidden";
    }
    if status_code >= 500 || kind_l.contains("upstream") {
        return "upstream_5xx";
    }
    "other"
}

pub fn is_model_unsupported_error(status_code: u16, msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    if m.trim_start().starts_with("unsupported value:") {
        return false;
    }
    if m.contains("is not available for this group")
        || m.contains("not available for this group")
        || m.contains("does not support the requested model")
        || m.contains("not supported by any configured account")
        || m.contains("model_not_found")
        || m.contains("model not found")
        || m.contains("unsupported model")
        || m.contains("model is not supported")
        || m.contains("requested model is unavailable")
        || m.contains("select a supported model")
        || m.contains("unknown model")
        || m.contains("暂无支持模型")
    {
        return true;
    }
    (status_code == 400 || status_code == 404)
        && m.contains("model")
        && (m.contains("not available") || m.contains("does not exist") || m.contains("not supported"))
}

pub(crate) fn upstream_model_unsupported(error: &CanonicalError) -> bool {
    if upstream_request_category(error).is_some_and(|category| category != "invalid_request") {
        return false;
    }
    let has_model_code = matches!(error.http_status, 400 | 403 | 404 | 422)
        && error.upstream_code.as_deref().is_some_and(|code| {
            matches!(code.to_ascii_lowercase().as_str(), "model_not_found" | "model_unavailable" | "model_not_supported" | "unsupported_model")
        });
    has_model_code || (error.upstream_param.is_none()
        && !error.upstream_code.as_deref().is_some_and(|code| code.eq_ignore_ascii_case("unsupported_value"))
        && is_model_unsupported_error(error.http_status, &error.message))
}

pub(crate) fn is_final_caller_error(error: &CanonicalError) -> bool {
    upstream_request_rejected(error) && !is_upstream_account_error(error)
        && !upstream_model_unsupported(error) && !is_upstream_overload(error)
        && !is_explicit_endpoint_rejection(error)
}

fn sanitized_upstream_error(error: &CanonicalError) -> CanonicalError {
    if contains_html_error(&error.message) {
        return filtered_html_error(error);
    }
    let mut visible = error.clone();
    visible.message = public_upstream_message(&error.message, "[upstream-url-redacted]")
        .unwrap_or_else(|| "上游拒绝了请求".into());
    let metadata = |field: &Option<String>| field.as_deref().map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.[]".contains(&b))
            && !public_error_redaction().is_match(s)
            && redact_sensitive_text(s) == *s).map(str::to_owned);
    visible.upstream_code = metadata(&error.upstream_code);
    visible.upstream_type = metadata(&error.upstream_type);
    visible.upstream_param = metadata(&error.upstream_param);
    visible
}

pub(crate) fn upstream_client_error(error: &CanonicalError) -> CanonicalError {
    if contains_html_error(&error.message) {
        return filtered_html_error(error);
    }
    if is_request_body_buffer_capacity_error(error) {
        return error.clone();
    }
    if upstream_cyber_rejection(error) {
        return cyber_policy_response(error);
    }
    let category = upstream_request_category(error);
    if matches!(category, Some("context_limit" | "content_policy")) || is_final_caller_error(error) {
        let mut visible = sanitized_upstream_error(error);
        if category == Some("context_limit") {
            visible.http_status = 400;
            visible.upstream_code = Some("context_length_exceeded".into());
        } else if category == Some("content_policy") && visible.http_status >= 500 {
            visible.kind = ErrorKind::BadRequest;
            visible.http_status = 400;
            visible.upstream_code.get_or_insert_with(|| "content_policy_violation".into());
            visible.upstream_type = Some("invalid_request_error".into());
        }
        if visible.http_status == 400 && visible.upstream_type.is_none() {
            visible.upstream_type = Some("invalid_request_error".into());
        }
        return visible;
    }
    let (kind, status, message, code, error_type) = if is_upstream_overload(error) {
        (ErrorKind::UpstreamUnavailable, 503, "上游服务过载，请稍后重试", "server_is_overloaded", "upstream_error")
    } else if is_upstream_account_error(error) || matches!(error.http_status, 401..=403) {
        (ErrorKind::UpstreamUnavailable, 502, "上游账号暂不可用，请稍后重试或联系管理员", "upstream_account_unavailable", "upstream_error")
    } else if upstream_model_unsupported(error) {
        (ErrorKind::ModelNotFound, 404, "当前渠道无法使用该模型，请选择其他可用模型", "model_not_found", "not_found_error")
    } else {
        match error.http_status {
            429 => (ErrorKind::RateLimited, 429, "上游请求频率受限，请稍后重试", "rate_limit_exceeded", "rate_limit_error"),
            504 => (ErrorKind::UpstreamTimeout, 504, "上游响应超时，请稍后重试", "upstream_timeout", "upstream_error"),
            _ if error.kind == ErrorKind::StreamInterrupted =>
                (ErrorKind::StreamInterrupted, 502, "上游响应流已中断，请重试", "upstream_stream_interrupted", "upstream_error"),
            _ => (ErrorKind::UpstreamUnavailable, 502, "上游服务暂不可用，请稍后重试", "upstream_unavailable", "upstream_error"),
        }
    };
    CanonicalError::new(kind, status, message).with_upstream_meta(
        Some(code.into()), Some(error_type.into()), error.retry_after_ms.filter(|_| status == 429),
    )
}

pub(crate) fn counts_for_upstream_availability(error: &CanonicalError) -> bool {
    if is_request_body_buffer_capacity_error(error) || upstream_cyber_rejection(error) {
        return false;
    }
    if is_upstream_account_error(error) || is_upstream_overload(error) {
        return true;
    }
    !upstream_request_rejected(error) && !upstream_model_unsupported(error)
        && !is_explicit_endpoint_rejection(error)
        && (matches!(error.http_status, 403 | 429)
            || !is_client_availability_ignored_error(error.http_status, None, Some(&error.message)))
}

/// Errors caused by caller input/policies (LinkSyncx defaults) do not degrade channel availability.
pub fn is_client_availability_ignored_error(
    status_code: u16,
    error_kind: Option<&str>,
    msg: Option<&str>,
) -> bool {
    if error_kind == Some(UPSTREAM_ACCOUNT_ERROR_KIND) {
        return false;
    }
    if matches!(error_kind, Some(POOL_OVERLOAD_KIND | "ApiKeyUpstreamOverload"))
        || msg.is_some_and(|message| message.contains("Request body buffering capacity is exhausted")
            || message.contains("已达到用户最大并发请求上限")
            || message.contains("WebSocket 请求等待并发名额超时"))
    {
        return true;
    }
    matches!(
        classify_channel_error(status_code, error_kind, msg),
        "authentication"
            | "client_cancelled"
            | "content_policy"
            | "context_limit"
            | "group_access"
            | "model_unsupported"
            | "not_found"
            | "quota_or_balance"
            | "invalid_request"
            | "route_failover"
    )
}

pub(crate) fn logged_failure_affects_availability(
    account_id: Option<Uuid>,
    status: u16,
    kind: Option<&str>,
    message: Option<&str>,
) -> bool {
    account_id.is_some() && kind != Some("GatewayWebSearch")
        && (matches!((status, kind), (401, Some("UpstreamAuthExpired")) | (402, Some("UpstreamUnavailable")) | (429, Some("RateLimited")))
        || !is_client_availability_ignored_error(status, kind, message))
}

pub(crate) fn request_error_source(
    account_id: Option<Uuid>,
    status: u16,
    kind: Option<&str>,
    message: Option<&str>,
) -> &'static str {
    let category = classify_channel_error(status, kind, message);
    if account_id.is_some()
        && (logged_failure_affects_availability(account_id, status, kind, message)
            || matches!(kind, Some(POOL_OVERLOAD_KIND | "ApiKeyUpstreamOverload")))
    {
        "upstream"
    } else if matches!(category, "model_unsupported" | "group_access" | "not_found") {
        "configuration"
    } else if matches!(category, "authentication" | "quota_or_balance" | "invalid_request" | "context_limit" | "content_policy" | "client_cancelled")
        || (status == 429 && account_id.is_none())
    {
        "request"
    } else {
        "gateway"
    }
}

pub(crate) fn user_error_original(event: &RequestChargeEvent) -> Option<Value> {
    let status = event.status_code;
    let kind = event.error_kind.as_deref();
    let message = event.upstream_error_message.as_deref()?.trim();
    if contains_html_error(message) || event.upstream_error_detail.as_deref().is_some_and(contains_html_error) {
        return None;
    }
    let category = classify_channel_error(status, kind, Some(message));
    let parameter_error = message.to_ascii_lowercase().starts_with("unsupported value:");
    let actionable = ((matches!(status, 400 | 413 | 422)
        && (parameter_error || matches!(category, "invalid_request" | "context_limit")))
        || ((matches!(status, 400 | 403 | 422) || status >= 500) && category == "content_policy"))
        && kind != Some(UPSTREAM_ACCOUNT_ERROR_KIND)
        && !is_upstream_account_error(&CanonicalError::bad_request(message))
        && !is_upstream_overload_response(status, message);
    let gateway_selection = event.account_id.is_none() && status == 503
        && message.starts_with("未匹配到支持模型 ")
        && message.ends_with(" 的可用自建账号，请检查「我的账号」配置");
    let upstream_status = event.upstream_status_code.unwrap_or(status);
    let detail = event.upstream_error_detail.as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let known_source_error = proxy_error_code(message).is_some()
        || detail.as_ref().and_then(|value| value["upstream_code"].as_str()).is_some_and(|code| {
            matches!(code, "origin_bad_gateway" | "rate_limit_exceeded" | "server_is_overloaded"
                | "upstream_timeout" | "service_unavailable" | "overloaded_error")
        });
    let public_upstream_failure = event.account_id.is_some()
        && matches!(upstream_status, 429 | 500..=599)
        && (known_source_error || upstream_status == 429)
        && kind != Some(UPSTREAM_ACCOUNT_ERROR_KIND)
        && !is_upstream_account_error(&CanonicalError::bad_request(message));
    if !(actionable || gateway_selection || public_upstream_failure)
    {
        return None;
    }

    let text = public_upstream_message(message, "***")?;
    let field = |name: &str| detail.as_ref().and_then(|d| d.get(name))
        .and_then(Value::as_str).filter(|value| {
            !value.is_empty() && value.len() <= 128
                && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                && !public_error_redaction().is_match(value) && redact_sensitive_text(value) == *value
        });
    Some(json!({
        "http_status": upstream_status,
        "kind": field("kind").or_else(|| parameter_error.then_some("BadRequest")),
        "message": text,
        "upstream_code": field("upstream_code").or_else(|| proxy_error_code(message)),
        "upstream_type": field("upstream_type"),
    }))
}

fn public_error_redaction() -> &'static regex::Regex {
    static SENSITIVE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    SENSITIVE.get_or_init(|| regex::Regex::new(concat!(
        r#"(?ix) (?:https?|wss?|socks5h?)://[^\s<>"'，。；、]+"#,
        r"| \b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b",
        r#"| \b(?:authorization|api[_-]?key|(?:access[_-]?|refresh[_-]?)?token|client[_-]?secret|password)\s*[:=]\s*(?:bearer\s+)?(?:"[^"]*"|'[^']*'|[^\s,;<>]+)"#,
        r"| \b(?:sk-[A-Z0-9_-]{6,}|AIza[A-Z0-9_-]{10,}|eyJ[A-Z0-9_-]{8,}\.[A-Z0-9_-]+\.[A-Z0-9_-]+)\b",
        r"| \b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b",
        r"| \b(?:\d{1,3}\.){3}\d{1,3}\b(?::\d+)?",
        r"| (?:\[?[0-9a-f]{0,4}:)(?:[0-9a-f]{0,4}:)+[0-9a-f]{0,4}\]?(?::\d+)?",
        r#"| \b(?:[A-Z0-9-]+\.)+(?:[A-Z]{2}|com|net|org|cloud|dev|app|online|site|local|localhost|internal|invalid|example|test|xyz|tech|info|biz|top|shop|link|live|store|digital|network|services|pro|vip|fun|mobi|ai|xn--[a-z0-9-]+)\b(?::\d+)?(?:/[^\s<>"'，。；、]*)?"#,
    )).expect("user error redaction pattern"))
}

fn proxy_error_code(message: &str) -> Option<&'static str> {
    let lower = message.to_ascii_lowercase();
    ["origin_bad_gateway", "origin_connection_timeout", "origin_unreachable", "origin_connection_refused"]
        .into_iter().find(|code| lower.contains(code))
}

fn public_upstream_message(message: &str, url_replacement: &str) -> Option<String> {
    let message = message.trim();
    if message.is_empty() || contains_html_error(message) || message.starts_with('<') {
        return None;
    }
    // Public errors expose one message and known codes, never the provider's problem document.
    let embedded = message.find('{').and_then(|start| serde_json::from_str::<Value>(&message[start..]).ok());
    if proxy_error_code(message) == Some("origin_bad_gateway") {
        return Some("The origin web server returned an invalid or incomplete response.".into());
    }
    let message = if let Some(value) = embedded.as_ref() {
        value.pointer("/error/message").or_else(|| value.get("detail")).or_else(|| value.get("message"))
            .and_then(Value::as_str)?
    } else if message.starts_with('{') || message.contains("\"cloudflare_error\"")
        || message.contains("\"zone\"") || message.contains("\"ray_id\"")
    {
        return None;
    } else {
        message
    };
    if message.contains('<') || contains_html_error(message) || message.trim_start().starts_with(['{', '['])
        && serde_json::from_str::<Value>(message).is_ok()
    {
        return None;
    }
    let redacted = public_error_redaction().replace_all(message, |captures: &regex::Captures<'_>| {
        let text = captures[0].to_ascii_lowercase();
        if ["http://", "https://", "ws://", "wss://", "socks5h://"]
            .iter().any(|scheme| text.starts_with(scheme))
        {
            url_replacement
        } else {
            "***"
        }
    });
    let redacted = redact_sensitive_text(&redacted);
    let mut text: String = redacted.chars().take(768).collect();
    if text.len() < redacted.len() {
        text.push('…');
    }
    (!text.is_empty()).then_some(text)
}

/// LinkSyncx-inspired error categorization and user-safe message sanitization.
pub fn sanitize_user_error(
    status_code: u16,
    error_kind: Option<&str>,
    upstream_msg: Option<&str>,
) -> (&'static str, String) {
    if upstream_msg.is_some_and(contains_html_error) {
        return ("upstream", HTML_ERROR_MESSAGE.to_owned());
    }
    if status_code == 499 || upstream_msg.is_some_and(|message| message.to_ascii_lowercase().contains("client cancel")) {
        return ("client_cancelled", "客户端已断开连接或取消生成".to_string());
    }
    if error_kind == Some(ROUTE_FAILOVER_KIND) {
        return ("route_failover", "主用渠道不可用，已尝试备用渠道".to_string());
    }
    if error_kind == Some(UPSTREAM_ACCOUNT_ERROR_KIND) {
        return ("upstream", "上游账号认证、权限或余额异常，请稍后重试".to_string());
    }
    if matches!(error_kind, Some(POOL_OVERLOAD_KIND | "ApiKeyUpstreamOverload"))
        || is_upstream_overload_response(status_code, upstream_msg.unwrap_or(""))
    {
        return ("upstream", "上游当前过载，请稍后重试".to_string());
    }
    let kind_l = error_kind.unwrap_or("").to_ascii_lowercase();
    let msg_l = upstream_msg.unwrap_or("").to_ascii_lowercase();

    if is_cyber_policy_rejection(&kind_l) || is_cyber_policy_rejection(&msg_l) {
        return ("cyber_policy", "请求触发网络安全策略，当前会话可能已被临时屏蔽".into());
    }
    if is_content_policy_error(&kind_l) || is_content_policy_error(&msg_l) {
        return (
            "invalid_request",
            "请求未通过内容安全审核，请调整提示词或参考图后重试".to_string(),
        );
    }
    if is_model_unsupported_error(status_code, &msg_l) {
        return (
            "invalid_request",
            "当前分组暂不支持该模型，请切换支持此模型的分组或检查模型名称".to_string(),
        );
    }
    if status_code == 402
        || kind_l.contains("insufficientbalance")
        || msg_l.contains("余额不足")
        || msg_l.contains("额度已用尽")
    {
        if msg_l.contains("额度") {
            return ("quota", "当前 API 密钥额度已用尽，请调整限额或更换密钥".to_string());
        }
        return ("quota", "账户余额不足，请先充值后再试".to_string());
    }
    if status_code == 401 || kind_l.contains("unauthorized") {
        return ("auth", "API 密钥无效或已过期，请检查授权配置".to_string());
    }
    if status_code == 403 || kind_l.contains("forbidden") {
        if msg_l.contains("model") || msg_l.contains("模型") {
            return ("auth", "当前分组或密钥暂不支持访问该模型".to_string());
        }
        return ("auth", "请求未获得授权访问该资源".to_string());
    }
    if status_code == 429 || kind_l.contains("ratelimit") || msg_l.contains("rate limit") || msg_l.contains("too many requests") {
        if msg_l.contains("并发") {
            return ("rate_limit", "已达到并发请求上限，请稍后重试".to_string());
        }
        return ("rate_limit", "请求频率触发限流，请稍后再试".to_string());
    }
    if status_code == 400 || status_code == 422 || kind_l.contains("badrequest") || kind_l.contains("invalidrequest") {
        if msg_l.contains("context") || (msg_l.contains("token") && msg_l.contains("limit")) {
            return ("invalid_request", "输入内容长度超出模型上下文限制，请精简后重试".to_string());
        }
        if msg_l.contains("safety") || msg_l.contains("policy") || msg_l.contains("moderation") {
            return ("invalid_request", "请求内容未通过安全策略校验，请调整提示词后重试".to_string());
        }
        if msg_l.contains("model") {
            return ("invalid_request", "指定的模型名称不受支持或参数有误".to_string());
        }
        return ("invalid_request", "请求参数格式有误，请检查请求体配置".to_string());
    }
    if status_code == 504 || status_code == 408 || msg_l.contains("timeout") || msg_l.contains("timed out") {
        return ("service_unavailable", "上游响应超时，请稍后重试".to_string());
    }
    if status_code == 503 || kind_l.contains("unavailable") {
        return ("service_unavailable", "上游服务当前繁忙或暂无可用渠道，请稍后重试".to_string());
    }
    if status_code >= 500 || kind_l.contains("upstream") {
        return ("upstream", "上游模型服务异常，本次请求未产生扣费".to_string());
    }
    ("other", "请求处理失败，本次请求未产生扣费".to_string())
}

#[allow(clippy::too_many_arguments)]
async fn enqueue_failed_charge_event(
    state: &AppState,
    request_id: Uuid,
    key_snap: &ApiKeySnapshot,
    group_id: Uuid,
    account_id: Option<Uuid>,
    model: &str,
    ingress: Protocol,
    upstream_protocol: Protocol,
    execution_path: ExecutionPath,
    request_mode: String,
    reasoning_effort: Option<String>,
    err: &CanonicalError,
    duration_ms: u64,
    is_self_account: bool,
    client_ip: Option<&str>,
) {
    let mut event = failed_charge_event(
        request_id, key_snap, group_id, account_id, model, ingress, upstream_protocol,
        execution_path, request_mode, reasoning_effort, err, duration_ms, is_self_account, client_ip,
    );
    if let Some(id) = account_id
        && is_pool_overload(state, &id.to_string(), err).await
    {
        event.error_kind = Some(POOL_OVERLOAD_KIND.to_string());
    }
    state.enqueue_charge(event).await;
}

#[allow(clippy::too_many_arguments)]
fn failed_charge_event(
    request_id: Uuid,
    key_snap: &ApiKeySnapshot,
    group_id: Uuid,
    account_id: Option<Uuid>,
    model: &str,
    ingress: Protocol,
    upstream_protocol: Protocol,
    execution_path: ExecutionPath,
    request_mode: String,
    reasoning_effort: Option<String>,
    err: &CanonicalError,
    duration_ms: u64,
    is_self_account: bool,
    client_ip: Option<&str>,
) -> RequestChargeEvent {
    let redacted_msg = redact_sensitive_text(&err.message);
    let detail_val = json!({
        "http_status": err.http_status,
        "kind": format!("{:?}", err.kind),
        "upstream_type": err.upstream_type,
        "upstream_code": err.upstream_code,
        "upstream_param": err.upstream_param.as_deref().map(redact_sensitive_text),
        "message": redacted_msg,
    });
    RequestChargeEvent {
            request_id,
            tenant_id: key_snap.tenant_id,
            api_key_id: key_snap.api_key_id,
            api_key_name: key_snap.api_key_name.clone(),
            group_id,
            account_id,
            model: model.to_string(),
            ingress_protocol: ingress,
            upstream_protocol,
            execution_path,
            status_code: err.http_status,
            usage: NormalizedUsage::default(),
            metrics: RequestMetrics {
                ttft_ms: None,
                total_duration_ms: duration_ms,
            },
            cost: CostBreakdown::default(),
            upstream_cost_nano_cny: 0,
            a6_cost_pending: false,
            failover_compensated: false,
            compensated_cost_nano_cny: 0,
            profit_nano_cny: 0,
            error_kind: Some(if account_id.is_some() || upstream_cyber_rejection(err) {
                request_log_error_kind(err, false)
            } else {
                format!("{:?}", err.kind)
            }),
            request_mode: Some(request_mode),
            reasoning_effort,
            upstream_status_code: Some(err.http_status),
            upstream_error_message: Some(redacted_msg),
            upstream_error_detail: Some(detail_val.to_string()),
            is_self_account,
            client_ip: client_ip.map(str::to_string),
    }
}

#[derive(Default)]
struct PlatformFailover {
    excluded: Vec<String>,
    rejected_protocols: HashMap<String, Vec<Protocol>>,
    primary_failures: HashMap<String, String>,
    failed_primaries: Vec<String>,
    last_upstream_failure: Option<PlatformUpstreamFailure>,
    keep_existing_sticky: bool,
    recorded: bool,
}

struct PlatformUpstreamFailure {
    decision: RouteDecision,
    error: CanonicalError,
    duration_ms: u64,
    passthrough: Option<CanonicalError>,
}

pub(crate) fn is_compensable_channel_failure(error: &CanonicalError) -> bool {
    is_upstream_account_error(error)
        || is_upstream_overload(error)
        || (counts_for_upstream_availability(error)
            && matches!(error.http_status, 403 | 408 | 429 | 500..=599))
        || is_request_body_buffer_capacity_error(error)
}

impl PlatformFailover {
    fn skip(&mut self, decision: &RouteDecision, reason: impl Into<String>) {
        if decision.role == AccountRole::Primary {
            self.primary_failures.insert(decision.account_id.clone(), reason.into());
        }
        self.excluded.push(decision.account_id.clone());
    }

    fn skip_unavailable(&mut self, decision: &RouteDecision, reason: impl Into<String>) {
        if decision.role == AccountRole::Primary {
            self.failed_primaries.push(decision.account_id.clone());
        }
        self.skip(decision, reason);
    }

    fn record_upstream_failure(&mut self, decision: &RouteDecision, error: &CanonicalError) {
        if decision.role == AccountRole::Primary && is_compensable_channel_failure(error) {
            self.failed_primaries.push(decision.account_id.clone());
        }
    }
}

struct RequestFields {
    model: String,
    stream: bool,
    requested_tier: Option<refract_ir::OpenAiServiceTier>,
}

pub fn extract_model_and_stream(
    raw: &[u8],
    model_override: Option<String>,
    stream_override: Option<bool>,
) -> Result<(String, bool), CanonicalError> {
    let val: Value = serde_json::from_slice(raw)
        .map_err(|e| CanonicalError::bad_request(format!("invalid JSON body: {e}")))?;
    let fields = extract_request_fields(&val, model_override, stream_override)?;
    Ok((fields.model, fields.stream))
}

fn extract_request_fields(
    val: &Value,
    model_override: Option<String>,
    stream_override: Option<bool>,
) -> Result<RequestFields, CanonicalError> {
    let model = model_override
        .or_else(|| val.get("model").and_then(Value::as_str).map(str::to_string))
        .ok_or_else(|| CanonicalError::bad_request("missing 'model' field"))?;
    let stream = stream_override
        .unwrap_or_else(|| val.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let requested_tier = val.get("service_tier").and_then(Value::as_str)
        .and_then(refract_ir::OpenAiServiceTier::from_request);
    Ok(RequestFields {
        model,
        stream,
        requested_tier,
    })
}

pub async fn execute_chat_request(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    model_override: Option<String>,
    stream_override: Option<bool>,
    sticky_key: Option<String>,
) -> Response {
    execute_chat_request_with_ip(
        state,
        key_snap,
        ingress,
        raw_body,
        model_override,
        stream_override,
        sticky_key,
        None,
    )
    .await
}

struct SelfAccountFailure {
    error: Box<CanonicalError>,
    account_id: Option<Uuid>,
    protocol: Protocol,
    path: ExecutionPath,
}

#[derive(Default)]
struct SelfRouteTrace {
    decisions: Vec<Value>,
    omitted: usize,
}

impl SelfRouteTrace {
    fn record(
        &mut self,
        account_id: &str,
        reason: &'static str,
        protocol: Option<Protocol>,
        error: Option<&CanonicalError>,
    ) {
        const MAX_DECISIONS: usize = 32;
        if self.decisions.len() == MAX_DECISIONS {
            self.omitted += 1;
            return;
        }
        self.decisions.push(json!({
            "account_id": account_id,
            "reason": reason,
            "upstream_protocol": protocol.map(Protocol::id),
            "status": error.map(|e| e.http_status),
            "error_kind": error.map(|e| format!("{:?}", e.kind)),
        }));
    }

    fn skipped(&mut self, account_id: &str, reason: &'static str) {
        self.record(account_id, reason, None, None);
    }

    fn log(
        &self,
        request_id: Uuid,
        key: &ApiKeySnapshot,
        model: &str,
        ingress: Protocol,
        outcome: &'static str,
    ) {
        tracing::info!(
            target: "refract::self_routing",
            %request_id,
            api_key_id = %key.api_key_id,
            group_id = %key.group_id,
            model = %redact_sensitive_text(model).chars().take(160).collect::<String>(),
            protocol = ingress.id(),
            %outcome,
            decisions = ?self.decisions,
            omitted = self.omitted,
            "自建账号选路",
        );
    }
}

pub(crate) fn self_account_available(account: &crate::state::AccountAdminRecord, model: &str, now: DateTime<Utc>) -> bool {
    self_account_unavailability(account, model, now).is_none()
}

fn self_account_unavailability(
    account: &crate::state::AccountAdminRecord,
    model: &str,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    if account.fingerprint_paused(account.upstream_model_for_group(None, model, false)) {
        return Some("model_fingerprint_paused");
    }
    if account.auth_error.is_some() {
        return Some("auth_error");
    }
    if crate::state::account_provider_quota(account).is_exhausted(now.timestamp()) {
        return Some("provider_quota_exhausted");
    }
    for (until, reason) in [
        (account.temp_unschedulable_until, "temporarily_unschedulable"),
        (account.rate_limit_reset_at, "rate_limited"),
        (account.overload_until, "overloaded"),
        (account.model_rate_limits.get(model).copied(), "model_rate_limited"),
    ] {
        if until.is_some_and(|until| until > now) {
            return Some(reason);
        }
    }
    let quota = account.oauth_quota.as_ref()?;
    let exhausted = |used: Option<u32>, resets_at: Option<DateTime<Utc>>, threshold: Option<f64>| {
        let threshold = threshold.unwrap_or(100.0);
        threshold > 0.0
            && used.is_some_and(|used| f64::from(used) >= threshold)
            && resets_at.is_none_or(|reset| reset > now)
    };
    if !quota.window_5h_absent
        && exhausted(quota.window_5h_used_pct, quota.window_5h_reset_at, account.auto_pause_5h_threshold)
    {
        return Some("quota_5h_exhausted");
    }
    exhausted(quota.window_7d_used_pct, quota.window_7d_reset_at, account.auto_pause_7d_threshold)
        .then_some("quota_7d_exhausted")
}

#[allow(clippy::too_many_arguments)]
async fn self_account_candidates(
    state: &AppState,
    key: &ApiKeySnapshot,
    model: &str,
    ingress: Protocol,
    fallback_protocols: &[Protocol],
    stream: bool,
    required_account: Option<&str>,
    trace: &mut SelfRouteTrace,
) -> Vec<(crate::state::AccountAdminRecord, Protocol, ExecutionPath)> {
    let now = Utc::now();
    let guard = state.records.read().await;
    guard.accounts.values()
        .filter(|a| a.usable_by_tenant(key.tenant_id))
        .filter_map(|a| {
            let reason = if !a.enabled {
                Some("disabled")
            } else if required_account.is_some_and(|id| id != a.id) {
                Some("different_continuation_account")
            } else if !key.self_account_ids.is_empty() && !key.self_account_ids.contains(&a.id) {
                Some("outside_key_scope")
            } else {
                self_account_unavailability(a, model, now)
                    .or_else(|| (!crate::state::account_supports_model(a, model)).then_some("model_unsupported"))
            };
            if let Some(reason) = reason {
                trace.skipped(&a.id, reason);
                return None;
            }
            let target = refract_router::resolve_wildcard_map(&a.model_mapping, model);
            let Some((protocol, path)) = a.select_available_model_protocol(
                ingress, fallback_protocols, target.map(String::as_str).unwrap_or(model), &[], stream,
            ) else {
                trace.skipped(&a.id, "protocol_unsupported");
                return None;
            };
            if required_account.is_some() && path != ExecutionPath::FastPath {
                trace.skipped(&a.id, "continuation_requires_direct_protocol");
                return None;
            }
            Some((a.clone(), protocol, path))
        })
        .collect()
}

fn sort_self_accounts(
    state: &AppState,
    candidates: Vec<(crate::state::AccountAdminRecord, Protocol, ExecutionPath)>,
    sticky: Option<&str>,
    trace: &mut SelfRouteTrace,
) -> Vec<(crate::state::AccountAdminRecord, Protocol, ExecutionPath)> {
    let mut ranked: Vec<_> = candidates.into_iter().filter_map(|candidate| {
        let account = &candidate.0;
        let weight = refract_router::load_adjusted_weight(account.weight,
            state.active_account_conc(&account.id), account.concurrency_limit.unwrap_or(0));
        let tier = (sticky != Some(account.id.as_str()),
            account.role != refract_router::AccountRole::Primary, account.priority);
        if weight == 0 && sticky != Some(account.id.as_str()) {
            trace.skipped(&account.id, "concurrency_unavailable");
            return None;
        }
        let last_used = state.router.account_last_used(&account.id);
        Some((tier, weight, last_used, candidate))
    }).collect();
    ranked.sort_unstable_by(|(a, weight_a, _, (account_a, _, _)), (b, weight_b, _, (account_b, _, _))| {
        a.cmp(b).then_with(|| weight_b.cmp(weight_a)).then_with(|| account_a.id.cmp(&account_b.id))
    });
    let sequence = state.router.next_routing_sequence();
    for tier in ranked.chunk_by_mut(|a, b| a.0 == b.0) {
        if let Some(index) = refract_router::weighted_index(tier.iter().map(|entry| entry.1), sequence) {
            let weight = tier[index].1;
            let mut chosen = index;
            for (peer, entry) in tier.iter().enumerate() {
                if entry.1 == weight && entry.2 < tier[chosen].2 {
                    chosen = peer;
                }
            }
            tier.swap(0, chosen);
        }
    }
    ranked.into_iter().map(|(_, _, _, candidate)| candidate).collect()
}

pub(crate) const SELF_CHAT_PROTOCOLS: [Protocol; 4] = [
    Protocol::OpenAiChat, Protocol::OpenAiResponses, Protocol::AnthropicMessages, Protocol::GeminiGenAi,
];
pub(crate) const SELF_IMAGE_PROTOCOLS: [Protocol; 2] = [Protocol::OpenAiImage, Protocol::GeminiImage];

#[allow(clippy::too_many_arguments)]
async fn try_self_accounts_chat(
    state: &AppState,
    key_snap: &ApiKeySnapshot,
    ingress: Protocol,
    raw_body: &Bytes,
    model: &str,
    stream: bool,
    request_mode: &str,
    reasoning_effort: Option<&str>,
    request_id: Uuid,
    risk_cfg: &crate::state::RiskControlSettings,
    rectifier_cfg: &crate::state::RectifierSettings,
    cyber_keys: &[String],
    redis_concurrency: &mut Option<RedisConcurrencyGuard>,
    client_ip: Option<&str>,
    extra_headers: &[(String, String)],
    path_suffix: Option<&str>,
    sticky_key: Option<String>,
    required_account_id: Option<&str>,
    websocket: Option<&refract_upstream::ResponsesWebSocketSession>,
    turn_state: Option<&(String, String)>,
    req_img_meta: &ImageRequestBillingMeta,
    store: bool,
    trace: &mut SelfRouteTrace,
) -> Result<Response, Option<SelfAccountFailure>> {
    let direct_only = path_suffix == Some("/compact") || required_account_id.is_some();
    let fallback = if direct_only { &[][..] } else { &SELF_CHAT_PROTOCOLS };
    let candidates = self_account_candidates(
        state, key_snap, model, ingress, fallback, stream, required_account_id, trace,
    ).await;
    let sticky_key = sticky_key.filter(|_| required_account_id.is_none());
    let sticky = self_sticky_account(state, sticky_key.as_deref()).await;
    let bound_account = required_account_id.or(sticky.as_deref());
    let candidates = sort_self_accounts(state, candidates, bound_account, trace);

    let mut last_err = None;
    let mut saw_pool_overload = false;
    let mut sticky_spillover = false;
    let mut candidates = std::collections::VecDeque::from(candidates);
    let mut rejected = HashMap::<String, Vec<Protocol>>::new();
    while let Some((acc, upstream_protocol, execution_path)) = candidates.pop_front() {
        let mapped = refract_router::resolve_wildcard_map(&acc.model_mapping, model).cloned();
        let sticky_hit = bound_account == Some(acc.id.as_str());
        let conc_guard = if sticky_hit {
            AccountConcGuard::acquire_sticky(state, &acc.id, acc.concurrency_limit).await
        } else {
            AccountConcGuard::acquire(state, &acc.id, acc.concurrency_limit)
        };
        let Some(conc_guard) = conc_guard else {
            sticky_spillover |= sticky_hit;
            trace.skipped(&acc.id, "concurrency_unavailable");
            continue;
        };
        if !state.records.read().await.accounts.get(&acc.id).is_some_and(|account| {
            account.enabled && account.usable_by_tenant(key_snap.tenant_id)
                && self_account_available(account, model, Utc::now())
        }) {
            trace.skipped(&acc.id, "account_no_longer_available");
            continue;
        }
        let mut acc_conc_guard = Some(conc_guard);

        let runtime = acc.upstream_runtime();
        let upstream_model = mapped.unwrap_or_else(|| model.to_string());
        let mut effective_body = if upstream_model != model {
            rewrite_body_model(raw_body, &upstream_model)
        } else {
            raw_body.clone()
        };
        let stateless_responses = upstream_protocol == Protocol::OpenAiResponses
            && (acc.platform == "deepseek"
                || upstream_model.to_ascii_lowercase().contains("deepseek"));
        if stateless_responses {
            effective_body = normalize_deepseek_responses_body(&effective_body);
        }
        let decode_ctx = DecodeContext {
            request_model_override: Some(upstream_model.clone()),
            ..DecodeContext::default()
        };
        let track = tracks_response(ingress, upstream_protocol, store && !stateless_responses, path_suffix);
        if required_account_id.is_some() && stateless_responses {
            trace.skipped(&acc.id, "continuation_unsupported");
            continue;
        }

        let call_started = Instant::now();
        let max_passes = if acc.pool_mode {
            1 + acc.pool_mode_retry_count
        } else {
            2
        };
        let mut did_rectify = false;
        let mut pool_retries_done = 0u32;
        for _pass in 0..max_passes {
            let mut extra_headers = extra_headers.to_vec();
            forward_turn_state(&mut extra_headers, turn_state, &acc.id);
            let call = UpstreamCall {
                receipt_hook: None,
                ingress,
                upstream: upstream_protocol,
                execution_path,
                model: upstream_model.clone(),
                raw_body: effective_body.clone(),
                extra_headers,
                path_suffix: path_suffix.map(str::to_string),
            };
            let upstream_websocket = websocket.filter(|_| acc.responses_websocket
                && ingress == Protocol::OpenAiResponses && upstream_protocol == ingress && path_suffix.is_none() && stream);
            let mut observation = if path_suffix.is_none() && upstream_websocket.is_none() {
                state.observe_model_protocol(&runtime, &upstream_model, upstream_protocol.id(), Some(stream)).await
            } else {
                None
            };
            let call_res: Result<Response, CanonicalError> = if stream {
                let session = sticky_key.clone().filter(|_| !saw_pool_overload && !sticky_spillover);
                let pending = session.as_deref().and_then(|key| state.router.hold_pending_session(key, &acc.id));
                let websocket = upstream_websocket;
                match state.driver.send_chat_stream_with_transport(&runtime, call, &decode_ctx, websocket).await {
                    Ok(outcome) => {
                        let previous_binding = sticky.clone();
                        let path_label = match outcome.execution_path {
                            ExecutionPath::FastPath => "fast_path",
                            ExecutionPath::IrPath => "ir_path",
                        };
                        let upstream_proto = outcome.upstream_protocol;
                        let exec_path = outcome.execution_path;
                        let acc_id_str = acc.id.clone();
                        let acc_uuid = Uuid::parse_str(&acc.id).ok();
                        let state_c = state.clone();
                        let key_snap_c = key_snap.clone();
                        let model_c = model.to_string();
                        let mut stream_concurrency = redis_concurrency.take();
                        let request_mode_c = request_mode.to_string();
                        let reasoning_effort_c = reasoning_effort.map(str::to_string);
                        let client_ip_c = client_ip.map(str::to_string);
                        let req_img_meta_c = req_img_meta.clone();
                        let cyber_keys_c = cyber_keys.to_vec();
                        let risk_cfg_c = risk_cfg.clone();
                        let audit_rx = outcome.audit_rx;
                        let taken_conc_guard = acc_conc_guard.take();
                        let observation = observation.take();

                        tokio::spawn(async move {
                            let _pending = pending;
                            let _keep_acc_conc = taken_conc_guard;
                            if let Ok(mut report) = audit_rx.await {
                                finish_stream_protocol_observation(observation, &state_c, &report).await;
                                attach_image_request_billing_meta(
                                    &mut report.usage,
                                    &req_img_meta_c,
                                );
                                let err_ref = report.terminal_error.as_ref();
                                if err_ref.is_none() && report.barrier == FirstByteBarrier::Committed {
                                    remember_routed_session(&state_c, session.as_deref(), session.as_deref(),
                                        previous_binding.as_deref(), &acc_id_str).await;
                                }
                                if let Some(error) = err_ref {
                                    tracing::info!(
                                        target: "refract::self_routing",
                                        %request_id,
                                        api_key_id = %key_snap_c.api_key_id,
                                        account_id = %acc_id_str,
                                        protocol = upstream_proto.id(),
                                        status = error.http_status,
                                        kind = ?error.kind,
                                        first_byte_committed = report.barrier == FirstByteBarrier::Committed,
                                        "自建账号流式请求终止",
                                    );
                                }
                                let err_status = err_ref.map(|e| e.http_status).unwrap_or(200);
                                let redacted_upstream_msg =
                                    err_ref.map(|e| redact_sensitive_text(&e.message));
                                let redacted_upstream_detail = err_ref.map(|e| {
                                    json!({
                                        "http_status": e.http_status,
                                        "kind": format!("{:?}", e.kind),
                                        "upstream_type": e.upstream_type,
                                        "upstream_code": e.upstream_code,
                                        "message": redact_sensitive_text(&e.message),
                                    })
                                    .to_string()
                                });
                                let cyber_blocked = match err_ref {
                                    Some(error) => apply_cyber_session_policy(
                                        &state_c, &risk_cfg_c, key_snap_c.api_key_id, &cyber_keys_c, error,
                                    ).await,
                                    None => false,
                                };
                                let pool_overload = !cyber_blocked && record_stream_account_outcome(
                                    &state_c, &acc_id_str, &model_c, err_ref, report.metrics.total_duration_ms,
                                    report.rate_limits.as_ref(),
                                ).await;
                                state_c
                                    .enqueue_charge(RequestChargeEvent {
                                        request_id,
                                        tenant_id: key_snap_c.tenant_id,
                                        api_key_id: key_snap_c.api_key_id,
                                        api_key_name: key_snap_c.api_key_name,
                                        group_id: key_snap_c.group_id,
                                        account_id: acc_uuid,
                                        model: model_c,
                                        ingress_protocol: ingress,
                                        upstream_protocol: upstream_proto,
                                        execution_path: exec_path,
                                        status_code: err_status,
                                        usage: report.usage,
                                        metrics: report.metrics,
                                        cost: CostBreakdown::default(),
                                        upstream_cost_nano_cny: 0,
                                        a6_cost_pending: false,
                                        failover_compensated: false,
                                        compensated_cost_nano_cny: 0,
                                        profit_nano_cny: 0,
                                        error_kind: err_ref.map(|error| if cyber_blocked { "cyber_policy".into() } else { request_log_error_kind(error, pool_overload) }),
                                        request_mode: Some(request_mode_c),
                                        reasoning_effort: reasoning_effort_c,
                                        upstream_status_code: err_ref.map(|_| err_status),
                                        upstream_error_message: redacted_upstream_msg,
                                        upstream_error_detail: redacted_upstream_detail,
                                        is_self_account: true,
                                        client_ip: client_ip_c,
                                    })
                                    .await;
                            }
                            RedisConcurrencyGuard::release(&mut stream_concurrency).await;
                        });

                        let err_stream_model = model.to_string();
                        let binding = (track || websocket.is_some()).then(|| (
                            state.clone(), key_snap.clone(), key_snap.group_id, acc.id.clone(), track,
                        ));
                        let stream = track_response_stream(outcome.stream, binding, websocket.cloned());
                        let mapped_stream = sanitize_chat_stream(stream, ingress, false, None).map(move |res| match res {
                            Ok(bytes) => Ok::<Bytes, std::io::Error>(bytes),
                            Err(e) => Ok(format_mid_stream_sse_error(
                                &e,
                                ingress,
                                request_id,
                                &err_stream_model,
                            )),
                        });
                        let mut response = Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                            .header(header::CACHE_CONTROL, "no-cache")
                            .header("x-accel-buffering", "no")
                            .header("x-refract-path", path_label)
                            .header("x-refract-request-id", request_id.to_string())
                            .header("x-refract-self-account", "true")
                            .body(Body::from_stream(mapped_stream))
                            .unwrap();
                        relay_turn_state(&mut response, state, key_snap, &acc.id, ingress,
                            outcome.codex_turn_state).await;
                        Ok(response)
                    }
                    Err(e) => Err(e),
                }
            } else {
                match state
                    .driver
                    .send_chat_sync(&runtime, call, &decode_ctx, observation.as_ref().is_some_and(ProtocolObservation::prefer_stream))
                    .await
                {
                    Ok(mut outcome) => {
                        if let Some(observation) = observation.take() {
                            observation.finish_sync(state, outcome.aggregated_stream).await;
                        }
                        if track && let Ok(value) = serde_json::from_slice::<Value>(&outcome.body)
                            && let Some(id) = stored_response_id(&value)
                        {
                            remember_response(state, key_snap, key_snap.group_id, &acc.id, id).await;
                        }
                        attach_image_request_billing_meta(&mut outcome.usage, req_img_meta);
                        let path_label = match outcome.execution_path {
                            ExecutionPath::FastPath => "fast_path",
                            ExecutionPath::IrPath => "ir_path",
                        };
                        if let Some(ref rl) = outcome.rate_limits {
                            state.apply_rate_limit_snapshot(&acc.id, rl).await;
                        }
                        state
                            .record_channel_outcome(
                                &acc.id,
                                true,
                                200,
                                outcome.metrics.total_duration_ms,
                                None,
                            )
                            .await;
                        state
                            .enqueue_charge(RequestChargeEvent {
                                request_id,
                                tenant_id: key_snap.tenant_id,
                                api_key_id: key_snap.api_key_id,
                                api_key_name: key_snap.api_key_name.clone(),
                                group_id: key_snap.group_id,
                                account_id: Uuid::parse_str(&acc.id).ok(),
                                model: model.to_string(),
                                ingress_protocol: ingress,
                                upstream_protocol: outcome.upstream_protocol,
                                execution_path: outcome.execution_path,
                                status_code: 200,
                                usage: outcome.usage,
                                metrics: outcome.metrics,
                                cost: CostBreakdown::default(),
                                upstream_cost_nano_cny: 0,
                                a6_cost_pending: false,
                                failover_compensated: false,
                                compensated_cost_nano_cny: 0,
                                profit_nano_cny: 0,
                                error_kind: None,
                                request_mode: Some(sync_log_mode(request_mode, outcome.aggregated_stream)),
                                reasoning_effort: reasoning_effort.map(str::to_string),
                                upstream_status_code: None,
                                upstream_error_message: None,
                                upstream_error_detail: None,
                                is_self_account: true,
                                client_ip: client_ip.map(str::to_string),
                            })
                            .await;
                        drop(acc_conc_guard.take());
                        RedisConcurrencyGuard::release(redis_concurrency).await;

                        let mut response = Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "application/json")
                            .header("x-refract-path", path_label)
                            .header("x-refract-request-id", request_id.to_string())
                            .header("x-refract-self-account", "true")
                            .body(Body::from(outcome.body))
                            .unwrap();
                        relay_turn_state(&mut response, state, key_snap, &acc.id, ingress,
                            outcome.codex_turn_state).await;
                        Ok(response)
                    }
                    Err(e) => Err(e),
                }
            };

            match call_res {
                Ok(resp) => {
                    trace.record(&acc.id, if sticky_hit { "selected_sticky" } else { "selected" },
                        Some(upstream_protocol), None);
                    if !stream && !saw_pool_overload && !sticky_spillover {
                        remember_routed_session(state, sticky_key.as_deref(),
                            sticky_key.as_deref(), sticky.as_deref(), &acc.id).await;
                    }
                    return Ok(resp);
                }
                Err(err) => {
                    trace.record(&acc.id, "attempt_failed", Some(upstream_protocol), Some(&err));
                    if let Some(observation) = observation {
                        observation.finish(state, Err(&err)).await;
                    }
                    if apply_cyber_session_policy(state, risk_cfg, key_snap.api_key_id, cyber_keys, &err).await {
                        RedisConcurrencyGuard::release(redis_concurrency).await;
                        enqueue_failed_charge_event(
                            state,
                            request_id,
                            key_snap,
                            key_snap.group_id,
                            Uuid::parse_str(&acc.id).ok(),
                            model,
                            ingress,
                            upstream_protocol,
                            execution_path,
                            request_mode.to_string(),
                            reasoning_effort.map(str::to_string),
                            &err,
                            call_started.elapsed().as_millis() as u64,
                            true,
                            client_ip,
                        )
                        .await;
                        return Ok(error_to_http_response(&cyber_policy_response(&err), ingress));
                    }
                    if !did_rectify && err.http_status == 400 && rectifier_cfg.enabled {
                        let rectified = if rectifier_cfg.thinking_signature_enabled
                            && is_thinking_signature_error(
                                &err.message,
                                &rectifier_cfg.custom_signature_patterns,
                            ) {
                            rectify_thinking_signature_body(&effective_body)
                        } else if rectifier_cfg.thinking_budget_enabled
                            && is_thinking_budget_constraint_error(&err.message)
                        {
                            rectify_thinking_budget_body(&effective_body)
                        } else {
                            None
                        };
                        if let Some(new_body) = rectified {
                            did_rectify = true;
                            effective_body = new_body;
                            continue;
                        }
                    }
                    if acc.pool_mode && let Some(delay) = pool_retry_delay(
                        &err, &acc.pool_mode_retry_status_codes, pool_retries_done, acc.pool_mode_retry_count,
                    )
                    {
                        pool_retries_done += 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    if required_account_id.is_none() && path_suffix.is_none() && upstream_websocket.is_none()
                        && retry_with_other_protocol(&err, stream, execution_path)
                    {
                        let rejected = rejected.entry(acc.id.clone()).or_default();
                        rejected.push(upstream_protocol);
                        if let Some((protocol, path)) = acc.select_available_model_protocol(
                            ingress, &SELF_CHAT_PROTOCOLS, &upstream_model, rejected, stream,
                        ) {
                            candidates.push_front((acc.clone(), protocol, path));
                            break;
                        }
                    }
                    let (isolated, _) = handle_upstream_account_failure(state, &acc.id, model, &err).await;
                    saw_pool_overload |= !isolated && is_upstream_overload(&err);
                    if counts_for_upstream_availability(&err) && !(acc.pool_mode && is_upstream_overload(&err)) {
                        state.record_channel_outcome(&acc.id, false, err.http_status,
                            call_started.elapsed().as_millis() as u64, Some(err.message.clone())).await;
                    }
                    last_err = Some(SelfAccountFailure {
                        error: Box::new(err),
                        account_id: Uuid::parse_str(&acc.id).ok(),
                        protocol: upstream_protocol,
                        path: execution_path,
                    });
                    if last_err.as_ref().is_some_and(|failure| is_final_caller_error(&failure.error)) {
                        return Err(last_err);
                    }
                    break;
                }
            }
        }
    }
    Err(last_err)
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_chat_request_with_ip(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    model_override: Option<String>,
    stream_override: Option<bool>,
    sticky_key: Option<String>,
    client_ip: Option<String>,
) -> Response {
    execute_chat_request_full(
        state,
        key_snap,
        ingress,
        raw_body,
        model_override,
        stream_override,
        sticky_key,
        client_ip,
        None,
        None,
    )
    .await
}

pub(crate) struct KeyConcurrencyGuard {
    state: AppState,
    id: Uuid,
}

impl KeyConcurrencyGuard {
    pub fn acquire(state: &AppState, id: Uuid) -> Self {
        *state.key_inflight.lock().expect("key inflight lock").entry(id).or_default() += 1;
        Self { state: state.clone(), id }
    }
}

impl Drop for KeyConcurrencyGuard {
    fn drop(&mut self) {
        let mut counts = self.state.key_inflight.lock().expect("key inflight lock");
        if let std::collections::hash_map::Entry::Occupied(mut entry) = counts.entry(self.id) {
            if *entry.get() <= 1 { entry.remove(); } else { *entry.get_mut() -= 1; }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_chat_request_full(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    model_override: Option<String>,
    stream_override: Option<bool>,
    sticky_key: Option<String>,
    client_ip: Option<String>,
    client_headers: Option<&axum::http::HeaderMap>,
    path_suffix: Option<String>,
) -> Response {
    execute_chat_request_with_transport(state, key_snap, ingress, raw_body, model_override,
        stream_override, sticky_key, client_ip, client_headers, path_suffix, None).await
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_chat_request_with_transport(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    model_override: Option<String>,
    stream_override: Option<bool>,
    sticky_key: Option<String>,
    client_ip: Option<String>,
    client_headers: Option<&axum::http::HeaderMap>,
    path_suffix: Option<String>,
    websocket: Option<&refract_upstream::ResponsesWebSocketSession>,
) -> Response {
    if let Err(error) = state.check_inference_rate_limit(&key_snap).await {
        return error_to_http_response(&error, ingress);
    }
    let guard = KeyConcurrencyGuard::acquire(&state, key_snap.api_key_id);
    let response = execute_chat_request_inner(state, key_snap, ingress, raw_body, model_override,
        stream_override, sticky_key, client_ip, client_headers, path_suffix, websocket).await;
    if response.headers().get(header::CONTENT_TYPE).is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream")) {
        return response.map(|body| Body::from_stream(body.into_data_stream().map(move |chunk| {
            let _guard = &guard;
            chunk
        })));
    }
    response
}

#[allow(clippy::too_many_arguments)]
async fn execute_chat_request_inner(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    model_override: Option<String>,
    stream_override: Option<bool>,
    sticky_key: Option<String>,
    client_ip: Option<String>,
    client_headers: Option<&axum::http::HeaderMap>,
    path_suffix: Option<String>,
    websocket: Option<&refract_upstream::ResponsesWebSocketSession>,
) -> Response {
    let req_started = Instant::now();
    let native_web_tool = path_suffix.as_deref().and_then(NativeWebTool::from_suffix);
    let mut parsed = match serde_json::from_slice::<Value>(&raw_body) {
        Ok(value) => value,
        Err(error) => return error_to_http_response(
            &CanonicalError::bad_request(format!("invalid JSON body: {error}")), ingress,
        ),
    };
    let (raw_body, has_compaction_trigger) = if ingress == Protocol::OpenAiResponses {
        normalize_compaction_json(&raw_body, &mut parsed)
    } else {
        (raw_body, false)
    };
    let RequestFields {
        model,
        stream,
        requested_tier,
    } = match extract_request_fields(&parsed, model_override, stream_override) {
        Ok(fields) => fields,
        Err(e) => return error_to_http_response(&e, ingress),
    };
    let requested_tier = requested_tier.filter(|_| matches!(ingress, Protocol::OpenAiChat | Protocol::OpenAiResponses));
    let request_mode = match native_web_tool {
        Some(NativeWebTool::Search) => "native_search",
        Some(NativeWebTool::Fetch) => "native_fetch",
        None if path_suffix.as_deref() == Some("/compact") || has_compaction_trigger => "compact",
        None => request_mode_from_json(Some(&parsed), stream),
    }.to_owned();
    let reasoning_effort = reasoning_effort_from_json(&parsed);
    let requested_gateway_web = ingress == Protocol::OpenAiResponses && path_suffix.is_none()
        && crate::responses_web::requested(&parsed);
    let signal = sticky_signal(client_headers, Some(&parsed), &model, sticky_key.as_deref());
    let header_session = signal.as_deref().and_then(|value| value.strip_prefix("hdr:"));
    let cyber_keys = cyber_session_keys(key_snap.api_key_id, header_session, Some(&parsed));
    let req_img_meta = json_image_request_meta(&parsed);
    let store = !key_snap.reward_key && parsed["store"] != false;
    let previous = parsed["previous_response_id"].as_str()
        .filter(|id| !id.trim().is_empty()).map(str::to_owned);
    let forwarded_headers = extract_forwarded_upstream_headers(client_headers, has_compaction_trigger);
    let turn_state = if ingress == Protocol::OpenAiResponses {
        resolve_turn_state(&state, &key_snap, client_headers).await
    } else {
        None
    };
    let request_id = Uuid::now_v7();

    // 0. Check key expiration and allowed_models policy.
    if let Err(e) = check_key_policies(&key_snap, &model) {
        enqueue_failed_charge_event(
            &state,
            request_id,
            &key_snap,
            key_snap.group_id,
            None,
            &model,
            ingress,
            ingress,
            ExecutionPath::FastPath,
            request_mode,
            reasoning_effort,
            &e,
            req_started.elapsed().as_millis() as u64,
            false,
            client_ip.as_deref(),
        )
        .await;
        return error_to_http_response(&e, ingress);
    }

    let mut reward_hold = None;
    let raw_body = if key_snap.reward_key {
        if path_suffix.is_some() || has_compaction_trigger {
            return error_to_http_response(
                &CanonicalError::bad_request("签到专用 Key 请发送完整上下文进行对话"),
                ingress,
            );
        }
        match crate::rewards::reserve(&state, &key_snap, request_id, ingress, &mut parsed).await {
            Ok(hold) => {
                reward_hold = Some(hold);
                Bytes::from(parsed.to_string())
            }
            Err(error) => return error_to_http_response(&error, ingress),
        }
    } else {
        raw_body
    };
    drop(parsed);

    // 0.5 Cyber session block pre-check (LinkSyncx-style session quarantine).
    let (risk_cfg, rectifier_cfg) = {
        let guard = state.records.read().await;
        (
            guard.site_settings.risk_control.clone(),
            guard.site_settings.rectifier.clone(),
        )
    };
    if risk_cfg.enabled
        && risk_cfg.cyber_session_block_enabled
        && !cyber_keys.is_empty()
        && let Some(_blocked) = state.find_active_cyber_block(&cyber_keys).await
    {
        let err = CanonicalError::new(ErrorKind::Forbidden, 403, "当前会话因触发网络安全策略已被临时屏蔽")
            .with_upstream_meta(Some("session_blocked_by_cyber_policy".into()), Some("permission_error".into()), None);
        enqueue_failed_charge_event(
            &state,
            request_id,
            &key_snap,
            key_snap.group_id,
            None,
            &model,
            ingress,
            ingress,
            ExecutionPath::FastPath,
            request_mode,
            reasoning_effort,
            &err,
            req_started.elapsed().as_millis() as u64,
            false,
            client_ip.as_deref(),
        )
        .await;
        return error_to_http_response(&err, ingress);
    }

    // 1. Optional Redis concurrency gate.
    let conc_scope = format!("key:{}", key_snap.api_key_id);
    let mut redis_concurrency = None;
    if let (Some(redis), Some(limit)) = (&state.redis, key_snap.concurrency_limit) {
        match RedisConcurrencyGuard::acquire_request(redis, &conc_scope, limit, websocket.is_some()).await {
            Ok(Some(guard)) => redis_concurrency = Some(guard),
            Ok(None) => {
                let err = CanonicalError::new(
                    ErrorKind::RateLimited,
                    429,
                    if websocket.is_some() {
                        "WebSocket 请求等待并发名额超时或队列已满，请稍后重试"
                    } else {
                        "已达到用户最大并发请求上限，请稍后重试"
                    },
                );
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    key_snap.group_id,
                    None,
                    &model,
                    ingress,
                    ingress,
                    ExecutionPath::FastPath,
                    request_mode,
                    reasoning_effort,
                    &err,
                    req_started.elapsed().as_millis() as u64,
                    false,
                    client_ip.as_deref(),
                )
                .await;
                return error_to_http_response(&err, ingress);
            }
            Err(_) => {}
        }
    }

    let (required_group, required_account, local_ws_continuation) = if ingress == Protocol::OpenAiResponses
        && let Some(previous) = previous.as_deref()
    {
        let local = websocket.and_then(|session| session.response_destination(previous));
        let is_local = local.is_some();
        let destination = match local {
            Some(destination) => Some(destination),
            None => response_destination(&state, &key_snap, previous).await,
        };
        match destination.as_deref().and_then(parse_response_destination) {
            Some((group, account)) => (Some(group), Some(account.to_owned()), is_local),
            None => {
                RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                return error_to_http_response(&refract_upstream::responses_continuation_error(
                    "无法找到 previous_response_id 的原渠道",
                ), ingress);
            }
        }
    } else { (None, None, false) };
    let required_is_self = if let Some(id) = &required_account {
        let (is_self, supports_ws) = state.records.read().await.accounts.get(id)
            .map(|account| (
                account.owner_tenant_id.is_some(),
                account.responses_websocket && account.runtime.endpoint.enabled_protocols.contains(&ingress),
            ))
            .unwrap_or_default();
        if local_ws_continuation && !supports_ws {
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            return error_to_http_response(&refract_upstream::responses_continuation_error(
                "原渠道已关闭 WebSocket 续接",
            ), ingress);
        }
        is_self
    } else { false };

    // 1.5 BYO Self-Account Routing (`self_only` or `self_first`): 0 CNY billing, full usage log.
    let is_self_routing = key_snap.allow_self_accounts
        && (key_snap.routing_mode == "self_only" || key_snap.routing_mode == "self_first");
    if is_self_routing && (required_account.is_none() || required_is_self) {
        let self_sticky = self_sticky_key(&key_snap, signal.as_deref());
        let mut trace = SelfRouteTrace::default();
        match try_self_accounts_chat(
            &state,
            &key_snap,
            ingress,
            &raw_body,
            &model,
            stream,
            &request_mode,
            reasoning_effort.as_deref(),
            request_id,
            &risk_cfg,
            &rectifier_cfg,
            &cyber_keys,
            &mut redis_concurrency,
            client_ip.as_deref(),
            &forwarded_headers,
            path_suffix.as_deref(),
            self_sticky,
            required_account.as_deref(),
            websocket,
            turn_state.as_ref(),
            &req_img_meta,
            store,
            &mut trace,
        )
        .await
        {
            Ok(resp) => {
                trace.log(request_id, &key_snap, &model, ingress, "self_account");
                return resp;
            }
            Err(maybe_err) if key_snap.routing_mode == "self_only" || required_is_self
                || maybe_err.as_ref().is_some_and(|failure| is_final_caller_error(&failure.error)) => {
                trace.log(request_id, &key_snap, &model, ingress, "request_failed");
                RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                let received_account_error = maybe_err.is_some();
                let failure = maybe_err.unwrap_or_else(|| SelfAccountFailure {
                    error: Box::new(CanonicalError::new(
                        ErrorKind::UpstreamUnavailable,
                        503,
                        format!("未匹配到支持模型 \"{model}\" 的可用自建账号，请检查「我的账号」配置"),
                    )),
                    account_id: None,
                    protocol: ingress,
                    path: ExecutionPath::FastPath,
                });
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    key_snap.group_id,
                    failure.account_id,
                    &model,
                    ingress,
                    failure.protocol,
                    failure.path,
                    request_mode,
                    reasoning_effort,
                    &failure.error,
                    req_started.elapsed().as_millis() as u64,
                    true,
                    client_ip.as_deref(),
                )
                .await;
                let visible = if received_account_error { upstream_client_error(&failure.error) } else { *failure.error };
                return error_to_http_response(&visible, ingress);
            }
            Err(_) => {
                trace.log(request_id, &key_snap, &model, ingress, "platform_fallback");
            }
        }
    }
    if required_account.is_some() && (required_is_self || key_snap.routing_mode == "self_only") {
        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
        return error_to_http_response(&CanonicalError::bad_request("当前密钥无法续接原渠道"), ingress);
    }

    let (eff_group_id, eff_group_bps, eff_user_bps) = if let Some(group_id) = required_group {
        let original = {
            let guard = state.records.read().await;
            let id = group_id.to_string();
            guard.groups.iter().find(|g| g.id == id && g.enabled)
                .zip(guard.tenants.get(&key_snap.tenant_id))
                .filter(|(g, tenant)| crate::state::user_can_access_group(tenant, g))
                .filter(|_| key_snap.routing_mode == "auto_best_value" || group_id == key_snap.group_id)
                .map(|(g, tenant)| (group_id, g.rate_multiplier_bps, crate::state::resolve_user_group_multiplier_bps(tenant, g)))
        };
        let Some(original) = original else {
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            return error_to_http_response(&CanonicalError::bad_request("当前密钥无法访问原分组，请发送完整上下文开启新请求"), ingress);
        };
        original
    } else if key_snap.routing_mode == "auto_best_value" {
        match state
            .select_best_value_group_for_request(key_snap.tenant_id, &model, ingress, native_web_tool)
            .await
        {
            Ok((gid, _slug, g_bps, u_bps)) => (gid, g_bps, u_bps),
            Err(e) => {
                RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    key_snap.group_id,
                    None,
                    &model,
                    ingress,
                    ingress,
                    ExecutionPath::FastPath,
                    request_mode,
                    reasoning_effort,
                    &e,
                    req_started.elapsed().as_millis() as u64,
                    false,
                    client_ip.as_deref(),
                )
                .await;
                return error_to_http_response(&e, ingress);
            }
        }
    } else {
        (
            key_snap.group_id,
            key_snap.group_multiplier_bps,
            key_snap.user_multiplier_bps,
        )
    };

    if let Err(error) = state.require_platform_group(key_snap.tenant_id, eff_group_id, key_snap.reward_key).await {
        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
        return error_to_http_response(&error, ingress);
    }
    let catalog = state.cache.pricing_snapshot().await;
    let billing_group = eff_group_id.to_string();
    let billing_model = match billing_model_for_group(&state, &catalog, &billing_group, &model).await {
        Ok(model) => model,
        Err(e) => {
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            enqueue_failed_charge_event(
                &state,
                request_id,
                &key_snap,
                key_snap.group_id,
                None,
                &model,
                ingress,
                ingress,
                ExecutionPath::FastPath,
                request_mode,
                reasoning_effort,
                &e,
                req_started.elapsed().as_millis() as u64,
                false,
                client_ip.as_deref(),
            )
            .await;
            return error_to_http_response(&e, ingress);
        }
    };

    if catalog.resolve_user_rule(&billing_model, Some(&billing_group))
        .ok()
        .and_then(|rule| rule.mode.image_price())
        .is_some_and(|price| price.image_operation.is_some() || price.strict_resolution)
    {
        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
        return error_to_http_response(
            &CanonicalError::bad_request("此图像模型请使用 /v1/images/generations 或 /v1/images/edits"),
            ingress,
        );
    }

    let native_web_unit_price = native_web_tool.map(|tool| {
        let group = state.router.group(&billing_group);
        standalone_web_tool_price(group.as_ref(), tool)
    });
    let web_group = requested_gateway_web.then(|| state.router.group(&billing_group)).flatten()
        .filter(|group| group.web_tool_channels.responses);
    if web_group.is_some() && (previous.is_some() || key_snap.reward_key) {
        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
        return error_to_http_response(&CanonicalError::bad_request(
            "网关联网搜索需要普通 API 密钥和完整的 Responses input",
        ), ingress);
    }
    let is_zero_price = native_web_unit_price.map_or_else(|| {
        eff_group_bps == 0 || eff_user_bps == 0
            || catalog.resolve_user_rule(&billing_model, Some(&billing_group))
                .is_ok_and(|rule| is_explicit_zero_price(&rule.mode))
    }, |price| price == 0);
    let has_paid_web = web_group.as_ref().is_some_and(|group| {
        standalone_web_tool_price(Some(group), NativeWebTool::Search) > 0
            || group.web_tool_channels.fetch.is_some() && standalone_web_tool_price(Some(group), NativeWebTool::Fetch) > 0
    });
    if !is_zero_price || has_paid_web {
        if key_snap.balance_nano_cny <= 0 {
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            let err = CanonicalError::new(
                ErrorKind::InsufficientBalance,
                402,
                "账户人民币余额不足，请先充值",
            );
            enqueue_failed_charge_event(
                &state,
                request_id,
                &key_snap,
                key_snap.group_id,
                None,
                &model,
                ingress,
                ingress,
                ExecutionPath::FastPath,
                request_mode,
                reasoning_effort,
                &err,
                req_started.elapsed().as_millis() as u64,
                false,
                client_ip.as_deref(),
            )
            .await;
            return error_to_http_response(&err, ingress);
        }
        if let Some(quota) = key_snap.quota_nano_cny
            && key_snap.spent_nano_cny >= quota
        {
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            let err = CanonicalError::new(
                ErrorKind::InsufficientBalance,
                402,
                "当前 API 密钥额度已用尽",
            );
            enqueue_failed_charge_event(
                &state,
                request_id,
                &key_snap,
                key_snap.group_id,
                None,
                &model,
                ingress,
                ingress,
                ExecutionPath::FastPath,
                request_mode,
                reasoning_effort,
                &err,
                req_started.elapsed().as_millis() as u64,
                false,
                client_ip.as_deref(),
            )
            .await;
            return error_to_http_response(&err, ingress);
        }
    }

    let mut failover = PlatformFailover::default();
    let mut saw_model_unsupported = false;
    let deepseek_group = (ingress == Protocol::OpenAiChat && native_web_tool.is_none())
        .then(|| state.router.group(&billing_group))
        .flatten()
        .map(|group| group.deepseek_chat_compatibility)
        .filter(|settings| settings.enabled);
    let sticky_key = if native_web_tool.is_none() {
        scope_sticky_key(key_snap.api_key_id, eff_group_id, signal.as_deref())
    } else {
        None
    };
    let redis_sticky_key = sticky_key.as_ref().map(|key| format!("sticky:{eff_group_id}:{key}"));
    let redis_sticky_account = match (&state.redis, &redis_sticky_key) {
        (Some(redis), Some(key)) => redis.get_ephemeral(key).await.ok().flatten(),
        _ => None,
    };
    let route_req = RouteRequest {
        group_id: eff_group_id.to_string(),
        ingress_protocol: ingress,
        requested_model: model.clone(),
        sticky_key: sticky_key.clone(),
        required_account_id: required_account.clone(),
        require_thinking: false,
        require_vision: false,
        require_image: false,
    };
    let session_key = sticky_key.as_deref().filter(|_| required_account.is_none());

    for attempt in 0..8 {
        let now = Instant::now();
        let previous_binding = session_key.and_then(|key| state.router.session_account(key, now)
            .or_else(|| redis_sticky_account.clone()));
        let decision = match state.select_route_account(
            &route_req, &failover.excluded, now, redis_sticky_account.as_deref(),
            path_suffix.as_deref(), Some(&failover.rejected_protocols), stream,
        ).await {
            Ok(d) => d,
            Err(_) if failover.last_upstream_failure.is_some() => break,
            Err(e) => {
                let final_err = if let Some(tool) = native_web_tool && e.kind == ErrorKind::UpstreamUnavailable {
                    let group = state.router.group(&route_req.group_id);
                    let name = group.map_or_else(|| "当前分组".to_string(), |group| format!("分组「{}」", group.name));
                    CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, format!("{name}暂无支持{}的可用渠道", tool.label()))
                } else if saw_model_unsupported {
                    CanonicalError::bad_request(format!(
                        "当前分组暂无支持模型 \"{model}\" 的可用渠道，请切换支持该模型的分组或密钥"
                    ))
                } else {
                    e
                };
                RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    eff_group_id,
                    None,
                    &model,
                    ingress,
                    ingress,
                    ExecutionPath::FastPath,
                    request_mode,
                    reasoning_effort,
                    &final_err,
                    req_started.elapsed().as_millis() as u64,
                    false,
                    client_ip.as_deref(),
                )
                .await;
                return error_to_http_response(&final_err, ingress);
            }
        };

        let (
            runtime,
            acc_enabled,
            cost_mult_bps,
            monthly_cost,
            mapped_model,
            acc_has_explicit_mapping,
            acc_supports_model_flag,
            dedicated_web_tool,
            min_margin_bps,
            acc_allowed_models,
            acc_conc_limit,
            grp_sys_prompt,
            acc_platform,
            grp_web_call_price,
            web_tool_cost_nano,
            acc_pool_mode,
            acc_pool_retry_count,
            acc_pool_retry_codes,
            acc_intercept_warmup,
            acc_blocked_betas,
            acc_responses_websocket,
            a6_receipt,
        ) = {
            let guard = state.records.read().await;
            let rt = guard.runtimes.get(&decision.account_id).cloned();
            let acc_rec = guard.accounts.get(&decision.account_id);
            let grp_rec = guard.groups.iter().find(|g| g.id == eff_group_id.to_string());
            let is_compact_req = path_suffix.as_deref() == Some("/compact");
            let acc_compact_mapped = if is_compact_req {
                acc_rec.and_then(|a| {
                    refract_router::resolve_wildcard_map(&a.compact_model_mapping, &model).cloned()
                })
            } else {
                None
            };
            let group_target = grp_rec.and_then(|group| group.mapped_model(&model));
            let acc_has_mapping = acc_compact_mapped.is_some() || acc_rec.is_some_and(|account| {
                resolve_group_channel_mapping(account, &model, group_target).is_some()
            });
            let upstream = acc_rec.map_or(group_target.unwrap_or(&model), |account| {
                account.upstream_model_for_group(grp_rec, &model, is_compact_req)
            });
            let mapped = (upstream != model).then(|| upstream.to_owned());
            let dedicated_web_tool = native_web_tool.and_then(|tool| configured_web_tool_account(grp_rec?, tool))
                .is_some_and(|id| id == decision.account_id);
            let acc_supports = dedicated_web_tool || acc_has_mapping || acc_rec.is_none_or(|account| {
                account_supports_group_model(account, &model, group_target)
            });
            let effective_cost_bps = acc_rec
                .and_then(|a| {
                    a.model_cost_multipliers_bps
                        .get(&model)
                        .copied()
                        .or_else(|| {
                            mapped
                                .as_ref()
                                .and_then(|u| a.model_cost_multipliers_bps.get(u).copied())
                        })
                })
                .unwrap_or_else(|| acc_rec.map(|a| a.cost_multiplier_bps).unwrap_or(10000));
            let sys_prompt = grp_rec.and_then(|g| {
                if g.system_prompt_enabled && !g.system_prompt.trim().is_empty() {
                    Some(g.system_prompt.clone())
                } else {
                    None
                }
            });
            (
                rt,
                acc_rec.is_some_and(|a| a.enabled && a.owner_tenant_id.is_none()
                    && (dedicated_web_tool || !a.fingerprint_paused(upstream))),
                effective_cost_bps,
                guard.subscription_cost_plans.contains_key(&decision.account_id),
                mapped,
                acc_has_mapping,
                acc_supports,
                dedicated_web_tool,
                grp_rec.map(|g| g.min_profit_margin_bps).unwrap_or(0),
                acc_rec.map(|a| a.allowed_models.clone()).unwrap_or_default(),
                acc_rec.and_then(|a| a.concurrency_limit),
                sys_prompt,
                acc_rec.map(|a| a.platform.clone()).unwrap_or_default(),
                grp_rec.and_then(|g| g.web_search_price_per_call_nano).map_or(WebCallPrice::ModelDefault, WebCallPrice::Fallback),
                native_web_tool.and_then(|tool| acc_rec.and_then(|account| account.web_tool_cost_nano(tool))),
                acc_rec.is_some_and(|a| a.pool_mode),
                acc_rec.map(|a| a.pool_mode_retry_count).unwrap_or(3),
                acc_rec
                    .map(|a| a.pool_mode_retry_status_codes.clone())
                    .unwrap_or_else(|| vec![401, 403, 429]),
                acc_rec.is_some_and(|a| a.intercept_warmup),
                acc_rec.map(|a| a.blocked_betas.clone()).unwrap_or_default(),
                acc_rec.is_some_and(|a| a.responses_websocket),
                crate::a6_reconciliation::receipt_hook(
                    &state, acc_rec, request_id, guard.subscription_cost_plans.contains_key(&decision.account_id),
                ),
            )
        };
        if !acc_enabled {
            failover.skip(&decision, "渠道已禁用");
            continue;
        }
        if !acc_supports_model_flag {
            saw_model_unsupported = true;
            failover.skip(&decision, "请求模型不在渠道配置或已同步模型范围内");
            continue;
        }
        if !dedicated_web_tool && !acc_has_explicit_mapping
            && !acc_allowed_models.is_empty()
            && !acc_allowed_models.iter().any(|m| {
                refract_router::matches_model_pattern(m, &model)
                    || mapped_model
                        .as_deref()
                        .is_some_and(|u| refract_router::matches_model_pattern(m, u))
            })
        {
            saw_model_unsupported = true;
            failover.skip(&decision, "模型不在渠道允许范围内");
            continue;
        }
        if min_margin_bps > 0 && !key_snap.reward_key {
            let margin_bps = if let Some(price) = native_web_unit_price {
                let upstream_cost = web_tool_cost_nano.unwrap_or_else(|| platform_request_upstream_cost(
                    &catalog, (mapped_model.as_deref().unwrap_or(&model), &model, true),
                    &decision.account_id, &route_req.group_id,
                    &NormalizedUsage { web_search_calls: 1, ..Default::default() },
                    &standalone_web_tool_charge(price, 1), cost_mult_bps,
                ));
                if price > 0 {
                    (i128::from(price) - i128::from(upstream_cost)) * 10_000 / i128::from(price)
                } else {
                    -10_000
                }
            } else {
                let sell_bps = (i128::from(eff_group_bps) * i128::from(eff_user_bps)) / 10_000;
                if sell_bps > 0 {
                    (sell_bps - i128::from(cost_mult_bps)) * 10_000 / sell_bps
                } else {
                    -10_000
                }
            };
            if margin_bps < i128::from(min_margin_bps) {
                failover.skip(&decision, "未达到分组最低毛利要求");
                continue;
            }
        }
        let Some(runtime) = runtime else {
            failover.skip_unavailable(&decision, "渠道连接配置不可用");
            continue;
        };
        let conc_guard_opt = if decision.sticky_hit {
            AccountConcGuard::acquire_sticky(&state, &decision.account_id, acc_conc_limit).await
        } else {
            AccountConcGuard::acquire(&state, &decision.account_id, acc_conc_limit)
        };
        let Some(conc_guard) = conc_guard_opt else {
            failover.keep_existing_sticky |= decision.sticky_hit;
            failover.skip(&decision, "渠道并发已满或排队等待超时");
            continue;
        };
        let ready = {
            let guard = state.records.read().await;
            let group = guard.groups.iter().find(|group| group.id == route_req.group_id && group.enabled);
            group.is_some_and(|group| guard.accounts.get(&decision.account_id).is_some_and(|account| {
                if !account.enabled || account.owner_tenant_id.is_some() {
                    return false;
                }
                if let Some(tool) = native_web_tool
                    && let Some(id) = configured_web_tool_account(group, tool)
                {
                    return dedicated_web_tool && id == account.id && account.can_serve_configured_web_tool(tool)
                        && state.router.get_account(id).is_some_and(|slot| slot.is_routable(Instant::now()))
                        && self_account_available(account, &model, Utc::now());
                }
                !dedicated_web_tool && (account.group_id == route_req.group_id || account.group_ids.contains(&route_req.group_id))
                    && self_account_available(account, &model, Utc::now())
                    && !account.fingerprint_paused(mapped_model.as_deref().unwrap_or(&model))
            }))
        };
        if !ready || (decision.sticky_hit && !state.router.can_dispatch(&route_req, &decision.account_id, Instant::now())) {
            failover.skip(&decision, "渠道在派发前已不可调度");
            continue;
        };
        let mut acc_conc_guard = Some(conc_guard);

        if native_web_tool.is_none() && required_account.is_none() && acc_intercept_warmup && is_warmup_request(&raw_body) {
            drop(acc_conc_guard.take());
            RedisConcurrencyGuard::release(&mut redis_concurrency).await;
            return synthetic_warmup_response(ingress, &model, stream, request_id);
        }

        let upstream_model = mapped_model.unwrap_or_else(|| model.clone());
        if web_group.is_some() && decision.upstream_protocol != Protocol::OpenAiResponses {
            failover.skip(&decision, "网关联网搜索需要支持原生 Responses 函数调用的渠道");
            continue;
        }
        let deepseek_chat = deepseek_group.as_ref().filter(|_| {
            acc_platform == "deepseek" || upstream_model.to_ascii_lowercase().starts_with("deepseek")
        });
        let compat_response = deepseek_chat.is_some() && decision.upstream_protocol == Protocol::OpenAiChat
            && decision.execution_path == ExecutionPath::FastPath;
        let fingerprint_reference = deepseek_chat.filter(|_| compat_response)
            .and_then(|settings| settings.reference_fingerprints.get(&upstream_model));
        let prepared_body = if deepseek_chat.is_some() {
            match crate::deepseek_chat::prepare_request(&raw_body) {
                Ok(body) => body,
                Err(error) => {
                    RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                    return error_to_http_response(&error, ingress);
                }
            }
        } else {
            raw_body.clone()
        };
        let mut effective_body = if native_web_tool.is_none() && upstream_model != model {
            rewrite_body_model(&prepared_body, &upstream_model)
        } else {
            prepared_body
        };
        if attempt > 0
            && (ingress == Protocol::GeminiGenAi
                || decision.upstream_protocol == Protocol::GeminiGenAi)
        {
            effective_body =
                refract_codec::gemini::clean_gemini_thought_signatures(&effective_body);
        }
        if native_web_tool.is_none() && let Some(sys_prompt) = &grp_sys_prompt {
            effective_body = inject_system_prompt(&effective_body, ingress, sys_prompt);
        }
        let stateless_responses = decision.upstream_protocol == Protocol::OpenAiResponses
            && (acc_platform == "deepseek"
                || upstream_model.to_ascii_lowercase().contains("deepseek"));
        if stateless_responses {
            effective_body = normalize_deepseek_responses_body(&effective_body);
        }
        let mut account_forwarded_headers =
            filter_blocked_beta_headers(&forwarded_headers, &acc_blocked_betas);
        forward_turn_state(&mut account_forwarded_headers, turn_state.as_ref(), &decision.account_id);
        let is_compact_stream_bridge = stream && path_suffix.as_deref() == Some("/compact");
        let decode_ctx = DecodeContext {
            request_model_override: Some(upstream_model.clone()),
            ..DecodeContext::default()
        };
        let track = web_group.is_none()
            && tracks_response(ingress, decision.upstream_protocol, store && !stateless_responses, path_suffix.as_deref());
        if required_account.is_some() && stateless_responses {
            failover.skip(&decision, "续接参数无法发送到原渠道");
            continue;
        }
        let require_low_cache = decision.role == AccountRole::Primary;
        let compensate_on_success = required_account.is_none()
            && !key_snap.reward_key && state.replaced_unavailable_primary(
                &route_req, &decision, &failover.failed_primaries, previous_binding.as_deref(), path_suffix.as_deref(), stream,
                web_group.is_some(), native_web_tool.is_none().then(|| {
                    i128::from(eff_group_bps) * i128::from(eff_user_bps) / 10_000
                }),
            ).await;
        if decision.role == AccountRole::Backup && required_account.is_none() && !failover.recorded {
            let blockers = state.router.primary_blockers(
                &route_req, &failover.primary_failures, &decision.account_id, now,
            );
            if !blockers.is_empty() {
                let attempts = blockers.into_iter().map(|(id, channel, reason)| {
                    let attempted = failover.primary_failures.get(&id).is_some_and(|detail| detail.starts_with("HTTP "));
                    (id, channel, redact_sensitive_text(&reason), attempted)
                }).collect::<Vec<_>>();
                tracing::info!(target: "refract::routing", %request_id, %eff_group_id, %model,
                    backup_account_id = %decision.account_id, primary = ?attempts, "改用备用渠道");
            }
            failover.recorded = true;
        }

        let call_started = Instant::now();
        tracing::debug!(target: "refract::routing", %request_id, account_id = %decision.account_id,
            %model, %upstream_model, ingress = ingress.id(), upstream = decision.upstream_protocol.id(),
            path = ?decision.execution_path, sticky_hit = decision.sticky_hit,
            session_source = ?signal.as_deref().and_then(|value| value.split_once(':').map(|(source, _)| source)),
            attempt, "派发上游请求");
        let max_passes = if acc_pool_mode {
            1 + acc_pool_retry_count
        } else {
            2
        };
        let mut did_rectify = false;
        let mut pool_retries_done = 0u32;
        let use_a6_cost = a6_receipt.is_some();
        for _pass in 0..max_passes {
            let call = UpstreamCall {
                receipt_hook: a6_receipt.clone(),
                ingress,
                upstream: decision.upstream_protocol,
                execution_path: decision.execution_path,
                model: upstream_model.clone(),
                raw_body: effective_body.clone(),
                extra_headers: account_forwarded_headers.clone(),
                path_suffix: if native_web_tool.is_some() || decision.upstream_protocol == Protocol::OpenAiResponses {
                    path_suffix.clone()
                } else {
                    None
                },
            };
            let upstream_websocket = websocket.filter(|_| web_group.is_none() && !key_snap.reward_key && !use_a6_cost && acc_responses_websocket
                && ingress == Protocol::OpenAiResponses && decision.upstream_protocol == ingress
                && path_suffix.is_none() && stream);
            let mut observation = if path_suffix.is_none() && upstream_websocket.is_none() && web_group.is_none() {
                state.observe_model_protocol(&runtime, &upstream_model, decision.upstream_protocol.id(), Some(stream)).await
            } else {
                None
            };
            let mut web_run = crate::responses_web::WebRun::default();
            let call_res: Result<Response, CanonicalError> = if stream && !is_compact_stream_bridge && web_group.is_none() {
                let session = session_key.filter(|_| !failover.keep_existing_sticky).map(str::to_owned);
                let pending = session.as_deref().and_then(|key| state.router.hold_pending_session(key, &decision.account_id));
                let websocket = upstream_websocket;
                match state.driver.send_chat_stream_with_transport(&runtime, call, &decode_ctx, websocket).await {
                    Ok(outcome) => {
                        let previous_binding = previous_binding.clone();
                        let redis_key = redis_sticky_key.clone();
                        let path_label = match outcome.execution_path {
                            ExecutionPath::FastPath => "fast_path",
                            ExecutionPath::IrPath => "ir_path",
                        };
                        let upstream_proto = outcome.upstream_protocol;
                        let exec_path = outcome.execution_path;
                        let acc_id_str = decision.account_id.clone();
                        let acc_uuid = Uuid::parse_str(&decision.account_id).ok();
                        let eff_group_str = eff_group_id.to_string();
                        let upstream_model_c = upstream_model.clone();

                        // Spawn async billing & concurrency release once stream terminates.
                        let state_c = state.clone();
                        let catalog_c = catalog.clone();
                        let key_snap_c = key_snap.clone();
                        let model_c = model.clone();
                        let billing_model_c = billing_model.clone();
                        let mut stream_concurrency = redis_concurrency.take();
                        let request_mode_c = request_mode.clone();
                        let reasoning_effort_c = reasoning_effort.clone();
                        let client_ip_c = client_ip.clone();
                        let req_img_meta_c = req_img_meta.clone();
                        let cyber_keys_c = cyber_keys.clone();
                        let risk_cfg_c = risk_cfg.clone();
                        let audit_rx = outcome.audit_rx;
                        let taken_conc_guard = acc_conc_guard.take();
                        let observation = observation.take();
                        let reward_hold = reward_hold.take();
                        let (billing_sender, billing_completion) = if websocket.is_some() {
                            let (sender, receiver) = tokio::sync::watch::channel(());
                            (Some(sender), Some(ResponsesBillingCompletion(receiver)))
                        } else {
                            (None, None)
                        };

                        tokio::spawn(async move {
                            let _billing_sender = billing_sender;
                            let _pending = pending;
                            let _reward_hold = reward_hold;
                            let _keep_acc_conc = taken_conc_guard;
                            if let Ok(mut report) = audit_rx.await {
                                finish_stream_protocol_observation(observation, &state_c, &report).await;
                                attach_image_request_billing_meta(
                                    &mut report.usage,
                                    &req_img_meta_c,
                                );
                                let has_err = report.terminal_error.is_some();
                                let err_ref = report.terminal_error.as_ref();
                                if err_ref.is_none() && report.barrier == FirstByteBarrier::Committed {
                                    remember_routed_session(&state_c, session.as_deref(), redis_key.as_deref(),
                                        previous_binding.as_deref(), &acc_id_str).await;
                                }
                                let err_status = err_ref.map(|e| e.http_status).unwrap_or(200);
                                let redacted_upstream_msg =
                                    err_ref.map(|e| redact_sensitive_text(&e.message));
                                let redacted_upstream_detail = err_ref.map(|e| {
                                    json!({
                                        "http_status": e.http_status,
                                        "kind": format!("{:?}", e.kind),
                                        "upstream_type": e.upstream_type,
                                        "upstream_code": e.upstream_code,
                                        "message": redact_sensitive_text(&e.message),
                                    })
                                    .to_string()
                                });

                                let billable = !has_err || err_ref.is_some_and(|error| error.http_status == 499)
                                    && (report.usage.total_input_tokens() > 0 || report.usage.billable_output_tokens() > 0
                                        || report.usage.image_count > 0 || report.usage.web_search_calls > 0);
                                let cost = if !billable {
                                    CostBreakdown::default()
                                } else {
                                    catalog_c
                                        .calculate_cost_for_group_with_web_price(
                                            &billing_model_c,
                                            &usage_for_customer_billing(
                                                &report.usage,
                                                requested_tier,
                                            ),
                                            Some(&eff_group_str),
                                            grp_web_call_price,
                                            eff_group_bps,
                                            eff_user_bps,
                                        )
                                        .unwrap_or_else(|_| CostBreakdown::default())
                                };
                                let failover_compensated = compensate_on_success
                                    && billable
                                    && err_ref.is_none()
                                    && report.barrier == FirstByteBarrier::Committed;
                                let upstream_cost_nano = if !billable || monthly_cost || use_a6_cost {
                                    0
                                } else {
                                    platform_request_upstream_cost(
                                        &catalog_c,
                                        (&upstream_model_c, &model_c, native_web_tool.is_some()),
                                        &acc_id_str,
                                        &eff_group_str,
                                        &report.usage,
                                        &cost,
                                        cost_mult_bps,
                                    )
                                };
                                let profit_nano = cost.total_nano_cny - upstream_cost_nano;

                                let cyber_blocked = match err_ref {
                                    Some(error) => apply_cyber_session_policy(
                                        &state_c, &risk_cfg_c, key_snap_c.api_key_id, &cyber_keys_c, error,
                                    ).await,
                                    None => false,
                                };
                                let pool_overload = !cyber_blocked && record_stream_account_outcome(
                                    &state_c, &acc_id_str, &model_c, err_ref, report.metrics.total_duration_ms,
                                    report.rate_limits.as_ref(),
                                ).await;

                                state_c
                                    .enqueue_charge(RequestChargeEvent {
                                        request_id,
                                        tenant_id: key_snap_c.tenant_id,
                                        api_key_id: key_snap_c.api_key_id,
                                        api_key_name: key_snap_c.api_key_name,
                                        group_id: eff_group_id,
                                        account_id: acc_uuid,
                                        model: model_c,
                                        ingress_protocol: ingress,
                                        upstream_protocol: upstream_proto,
                                        execution_path: exec_path,
                                        status_code: err_status,
                                        usage: report.usage,
                                        metrics: report.metrics,
                                        cost,
                                        upstream_cost_nano_cny: upstream_cost_nano,
                                        a6_cost_pending: use_a6_cost,
                                        failover_compensated: false,
                                        compensated_cost_nano_cny: 0,
                                        profit_nano_cny: profit_nano,
                                        error_kind: err_ref.map(|error| if cyber_blocked { "cyber_policy".into() } else { request_log_error_kind(error, pool_overload) }),
                                        request_mode: Some(request_mode_c),
                                        reasoning_effort: reasoning_effort_c,
                                        upstream_status_code: err_ref.filter(|error| error.http_status != 499).map(|error| error.http_status),
                                        upstream_error_message: redacted_upstream_msg,
                                        upstream_error_detail: redacted_upstream_detail,
                                        is_self_account: false,
                                        client_ip: client_ip_c,
                                    }.with_failover_compensation(failover_compensated, require_low_cache))
                                    .await;
                            }
                            RedisConcurrencyGuard::release(&mut stream_concurrency).await;
                        });

                        let err_stream_model = model.clone();
                        let binding = (track || websocket.is_some()).then(|| (
                            state.clone(), key_snap.clone(), eff_group_id, decision.account_id.clone(), track,
                        ));
                        let stream = track_response_stream(outcome.stream, binding, websocket.cloned());
                        let mapped_stream = sanitize_chat_stream(stream, ingress, compat_response, fingerprint_reference.cloned()).map(move |res| match res {
                            Ok(bytes) => Ok::<Bytes, std::io::Error>(bytes),
                            Err(e) => Ok(format_mid_stream_sse_error(
                                &e,
                                ingress,
                                request_id,
                                &err_stream_model,
                            )),
                        });
                        let mut response = Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                            .header(header::CACHE_CONTROL, "no-cache")
                            .header("x-accel-buffering", "no")
                            .header("x-refract-path", path_label)
                            .header("x-refract-request-id", request_id.to_string())
                            .body(Body::from_stream(mapped_stream))
                            .unwrap();
                        if let Some(completion) = billing_completion {
                            response.extensions_mut().insert(completion);
                        }
                        if fingerprint_reference.is_some() {
                            response.headers_mut().insert("x-refract-fingerprint-source", HeaderValue::from_static("reference-if-missing"));
                        }
                        relay_turn_state(&mut response, &state, &key_snap, &decision.account_id,
                            ingress, outcome.codex_turn_state).await;
                        Ok(response)
                    }
                    Err(e) => Err(e),
                }
            } else {
                let outcome = if let Some(group) = &web_group {
                    web_run.execute(&state, group, &runtime, call, &decode_ctx, false).await
                } else if let Some(tool) = native_web_tool {
                    state.driver.send_native_web_tool(&runtime, call, tool, dedicated_web_tool).await
                } else {
                    state.driver.send_chat_sync(&runtime, call, &decode_ctx,
                        observation.as_ref().is_some_and(ProtocolObservation::prefer_stream)).await
                };
                match outcome {
                    Ok(mut outcome) => {
                        if let Some(observation) = observation.take() {
                            observation.finish_sync(&state, outcome.aggregated_stream).await;
                        }
                        if track && let Ok(value) = serde_json::from_slice::<Value>(&outcome.body)
                            && let Some(id) = stored_response_id(&value)
                        {
                            remember_response(&state, &key_snap, eff_group_id, &decision.account_id, id).await;
                        }
                        attach_image_request_billing_meta(&mut outcome.usage, &req_img_meta);
                        let path_label = match outcome.execution_path {
                            ExecutionPath::FastPath => "fast_path",
                            ExecutionPath::IrPath => "ir_path",
                        };
                        let eff_group_str = eff_group_id.to_string();
                        let mut cost = if let Some(price) = native_web_unit_price {
                            standalone_web_tool_charge(price, outcome.usage.web_search_calls)
                        } else {
                            catalog
                                .calculate_cost_for_group_with_web_price(
                                    &billing_model,
                                    &usage_for_customer_billing(&outcome.usage, requested_tier),
                                    Some(&eff_group_str),
                                    grp_web_call_price,
                                    eff_group_bps,
                                    eff_user_bps,
                                )
                                .unwrap_or_default()
                        };
                        let mut upstream_cost_nano = if use_a6_cost {
                            0
                        } else if let Some(unit) = web_tool_cost_nano {
                            unit.saturating_mul(i64::from(outcome.usage.web_search_calls))
                        } else if monthly_cost {
                            0
                        } else {
                            platform_request_upstream_cost(
                                &catalog,
                                (&upstream_model, &model, native_web_tool.is_some()),
                                &decision.account_id,
                                &eff_group_str,
                                &outcome.usage,
                                &cost,
                                cost_mult_bps,
                            )
                        };
                        if web_group.is_some() {
                            for usage in &web_run.prior_usage {
                                let earlier_cost = catalog.calculate_cost_for_group_with_web_price(
                                    &billing_model, &usage_for_customer_billing(usage, requested_tier),
                                    Some(&eff_group_str), grp_web_call_price, eff_group_bps, eff_user_bps,
                                ).unwrap_or_default();
                                if !monthly_cost && !use_a6_cost {
                                    upstream_cost_nano += platform_request_upstream_cost(
                                        &catalog, (&upstream_model, &model, false), &decision.account_id,
                                        &eff_group_str, usage, &earlier_cost, cost_mult_bps,
                                    );
                                }
                                crate::responses_web::add_model_cost(&mut cost, &earlier_cost);
                            }
                            upstream_cost_nano += web_run.upstream_cost;
                            web_run.combine_usage(&mut outcome.usage);
                            web_run.add_fees(&mut cost, &mut outcome.usage);
                            outcome.body = web_run.finish_body(&outcome.body, &outcome.usage);
                            outcome.metrics.total_duration_ms = req_started.elapsed().as_millis() as u64;
                            outcome.metrics.ttft_ms = Some(outcome.metrics.total_duration_ms);
                        }
                        let profit_nano = cost.total_nano_cny - upstream_cost_nano;

                        if let Some(ref rl) = outcome.rate_limits {
                            state
                                .apply_rate_limit_snapshot(&decision.account_id, rl)
                                .await;
                        }
                        clear_account_transient_strikes(&state, &decision.account_id).await;
                        state
                            .record_channel_outcome(
                                &decision.account_id,
                                true,
                                200,
                                outcome.metrics.total_duration_ms,
                                None,
                            )
                            .await;
                        state
                            .enqueue_charge(RequestChargeEvent {
                                request_id,
                                tenant_id: key_snap.tenant_id,
                                api_key_id: key_snap.api_key_id,
                                api_key_name: key_snap.api_key_name.clone(),
                                group_id: eff_group_id,
                                account_id: Uuid::parse_str(&decision.account_id).ok(),
                                model: model.clone(),
                                ingress_protocol: ingress,
                                upstream_protocol: outcome.upstream_protocol,
                                execution_path: outcome.execution_path,
                                status_code: 200,
                                usage: outcome.usage,
                                metrics: outcome.metrics,
                                cost,
                                upstream_cost_nano_cny: upstream_cost_nano,
                                a6_cost_pending: use_a6_cost,
                                failover_compensated: false,
                                compensated_cost_nano_cny: 0,
                                profit_nano_cny: profit_nano,
                                error_kind: None,
                                request_mode: Some(sync_log_mode(&request_mode, outcome.aggregated_stream)),
                                reasoning_effort: reasoning_effort.clone(),
                                upstream_status_code: None,
                                upstream_error_message: None,
                                upstream_error_detail: None,
                                is_self_account: false,
                                client_ip: client_ip.clone(),
                            }.with_failover_compensation(compensate_on_success, require_low_cache))
                            .await;
                        drop(acc_conc_guard.take());
                        RedisConcurrencyGuard::release(&mut redis_concurrency).await;

                        let (body, inserted_reference) = if compat_response {
                            crate::deepseek_chat::normalize_response(outcome.body, fingerprint_reference.map(String::as_str))
                        } else {
                            (outcome.body, false)
                        };
                        let mut response = if is_compact_stream_bridge || (stream && web_group.is_some()) {
                            let sse_bytes = if web_group.is_some() {
                                crate::responses_web::to_sse(&body)
                            } else {
                                bridge_compact_json_to_sse(&body, request_id, &model)
                            };
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                                .header(header::CACHE_CONTROL, "no-cache")
                                .header("x-accel-buffering", "no")
                                .header("x-refract-path", path_label)
                                .header("x-refract-request-id", request_id.to_string())
                                .body(Body::from(sse_bytes))
                                .unwrap()
                        } else {
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "application/json")
                                .header("x-refract-path", path_label)
                                .header("x-refract-request-id", request_id.to_string())
                                .body(Body::from(body))
                                .unwrap()
                        };
                        if inserted_reference {
                            response.headers_mut().insert("x-refract-fingerprint-source", HeaderValue::from_static("reference"));
                        }
                        if web_group.is_some() {
                            response.headers_mut().insert("x-refract-web-search-source", HeaderValue::from_static("gateway"));
                        }
                        relay_turn_state(&mut response, &state, &key_snap, &decision.account_id,
                            ingress, outcome.codex_turn_state).await;
                        Ok(response)
                    }
                    Err(e) => Err(e),
                }
            };

            match call_res {
                Ok(resp) => {
                    if (!stream || is_compact_stream_bridge || web_group.is_some()) && !failover.keep_existing_sticky {
                        remember_routed_session(&state, session_key, redis_sticky_key.as_deref(),
                            previous_binding.as_deref(), &decision.account_id).await;
                    }
                    return resp;
                }
                Err(err) => {
                    let cyber_blocked = apply_cyber_session_policy(&state, &risk_cfg, key_snap.api_key_id, &cyber_keys, &err).await;
                    if !web_run.prior_usage.is_empty() {
                        let mut cost = CostBreakdown::default();
                        let mut usage = NormalizedUsage::default();
                        let mut upstream_cost_nano = web_run.upstream_cost;
                        for prior in &web_run.prior_usage {
                            let earlier_cost = catalog.calculate_cost_for_group_with_web_price(
                                &billing_model, &usage_for_customer_billing(prior, requested_tier),
                                Some(&billing_group), grp_web_call_price, eff_group_bps, eff_user_bps,
                            ).unwrap_or_default();
                            if !monthly_cost && !use_a6_cost {
                                upstream_cost_nano += platform_request_upstream_cost(
                                    &catalog, (&upstream_model, &model, false), &decision.account_id,
                                    &billing_group, prior, &earlier_cost, cost_mult_bps,
                                );
                            }
                            crate::responses_web::add_model_cost(&mut cost, &earlier_cost);
                        }
                        web_run.combine_usage(&mut usage);
                        web_run.add_fees(&mut cost, &mut usage);
                        state.enqueue_charge(RequestChargeEvent {
                            request_id, tenant_id: key_snap.tenant_id, api_key_id: key_snap.api_key_id,
                            api_key_name: key_snap.api_key_name.clone(), group_id: eff_group_id,
                            account_id: Uuid::parse_str(&decision.account_id).ok(), model: model.clone(),
                            ingress_protocol: ingress, upstream_protocol: decision.upstream_protocol,
                            execution_path: decision.execution_path, status_code: err.http_status,
                            usage, metrics: RequestMetrics { ttft_ms: None, total_duration_ms: req_started.elapsed().as_millis() as u64 },
                            profit_nano_cny: cost.total_nano_cny - upstream_cost_nano, cost, upstream_cost_nano_cny: upstream_cost_nano,
                            a6_cost_pending: use_a6_cost,
                            failover_compensated: false,
                            compensated_cost_nano_cny: 0,
                            error_kind: Some(if cyber_blocked { "cyber_policy" } else { "GatewayWebSearch" }.into()),
                            request_mode: Some(request_mode),
                            reasoning_effort, upstream_status_code: None, upstream_error_message: None,
                            upstream_error_detail: None, is_self_account: false, client_ip,
                        }).await;
                        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                        let visible = if cyber_blocked {
                            cyber_policy_response(&err)
                        } else if err.http_status >= 500 {
                            CanonicalError::new(err.kind, err.http_status, "网关联网搜索未完成，请稍后重试")
                        } else {
                            upstream_client_error(&err)
                        };
                        return error_to_http_response(&visible, ingress);
                    }
                    if let Some(observation) = observation {
                        observation.finish(&state, Err(&err)).await;
                    }
                    // Cyber policy session quarantine (no failover, no channel penalty, zero cost).
                    if cyber_blocked {
                        RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                        enqueue_failed_charge_event(
                            &state,
                            request_id,
                            &key_snap,
                            eff_group_id,
                            Uuid::parse_str(&decision.account_id).ok(),
                            &model,
                            ingress,
                            decision.upstream_protocol,
                            decision.execution_path,
                            request_mode.clone(),
                            reasoning_effort.clone(),
                            &err,
                            call_started.elapsed().as_millis() as u64,
                            false,
                            client_ip.as_deref(),
                        )
                        .await;
                        return error_to_http_response(&cyber_policy_response(&err), ingress);
                    }

                    // Request rectifier: attempt one self-healing retry on 400 signature or budget constraint errors.
                    if !did_rectify && err.http_status == 400 && rectifier_cfg.enabled {
                        let rectified = if rectifier_cfg.thinking_signature_enabled
                            && is_thinking_signature_error(
                                &err.message,
                                &rectifier_cfg.custom_signature_patterns,
                            ) {
                            rectify_thinking_signature_body(&effective_body)
                        } else if rectifier_cfg.thinking_budget_enabled
                            && is_thinking_budget_constraint_error(&err.message)
                        {
                            rectify_thinking_budget_body(&effective_body)
                        } else {
                            None
                        };
                        if let Some(new_body) = rectified {
                            did_rectify = true;
                            effective_body = new_body;
                            continue;
                        }
                    }

                    if let Some(tool) = native_web_tool && matches!(err.http_status, 404 | 405 | 501) {
                        let message = format!("渠道未提供{}", tool.label());
                        failover.skip(&decision, format!("HTTP {} · {message}", err.http_status));
                        let unavailable = CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, message);
                        failover.last_upstream_failure = Some(PlatformUpstreamFailure {
                            decision: decision.clone(), error: unavailable.clone(), duration_ms: call_started.elapsed().as_millis() as u64,
                            passthrough: Some(unavailable),
                        });
                        break;
                    }
                    if acc_pool_mode && let Some(delay) = pool_retry_delay(
                        &err, &acc_pool_retry_codes, pool_retries_done, acc_pool_retry_count,
                    )
                    {
                        pool_retries_done += 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }

                    if path_suffix.is_none() && upstream_websocket.is_none()
                        && required_account.is_none()
                        && retry_with_other_protocol(&err, stream, decision.execution_path)
                    {
                        failover.rejected_protocols.entry(decision.account_id.clone()).or_default()
                            .push(decision.upstream_protocol);
                        let raw = state.driver.take_raw_error_body(&decision.account_id);
                        let records = state.records.read().await;
                        let passthrough = match_error_passthrough_rule(&err, &acc_platform, raw.as_deref(), &records.error_passthrough_rules)
                            .map(|rule| error_for_passthrough_rule(&err, rule));
                        failover.last_upstream_failure = Some(PlatformUpstreamFailure {
                            decision: decision.clone(), error: err, duration_ms: call_started.elapsed().as_millis() as u64, passthrough,
                        });
                        break;
                    }
                    if upstream_model_unsupported(&err)
                        || (path_suffix.as_deref() == Some("/compact")
                            && matches!(err.http_status, 404 | 405 | 501))
                    {
                        let _ = handle_upstream_account_failure(&state, &decision.account_id, &model, &err).await;
                        if path_suffix.as_deref() != Some("/compact") {
                            saw_model_unsupported = true;
                        }
                        failover.skip(&decision, format!("HTTP {} · {}", err.http_status, err.message));
                        break;
                    }
                    let passthrough_rules = {
                        let guard = state.records.read().await;
                        guard.error_passthrough_rules.clone()
                    };
                    let (isolated, raw_err_body) = handle_upstream_account_failure(
                        &state, &decision.account_id, &model, &err,
                    ).await;
                    let pool_overload = is_pool_overload(&state, &decision.account_id, &err).await;
                    let matched_rule = match_error_passthrough_rule(
                        &err, &acc_platform, raw_err_body.as_deref(), &passthrough_rules,
                    );
                    if counts_for_upstream_availability(&err) && !pool_overload
                        && !matched_rule.is_some_and(|rule| rule.skip_monitoring)
                    {
                        state.record_channel_outcome(&decision.account_id, false, err.http_status,
                            call_started.elapsed().as_millis() as u64, Some(err.message.clone())).await;
                    }
                    if isolated || (!upstream_request_rejected(&err) || is_upstream_overload(&err)) && should_fail_over(&err) {
                        failover.keep_existing_sticky |= !isolated;
                        failover.record_upstream_failure(&decision, &err);
                        failover.skip(&decision, format!("HTTP {} · {}", err.http_status, err.message));
                        let passthrough = matched_rule.map(|rule| error_for_passthrough_rule(&err, rule));
                        failover.last_upstream_failure = Some(PlatformUpstreamFailure {
                            decision: decision.clone(), error: err, duration_ms: call_started.elapsed().as_millis() as u64, passthrough,
                        });
                        break;
                    }
                    RedisConcurrencyGuard::release(&mut redis_concurrency).await;
                    enqueue_failed_charge_event(
                        &state,
                        request_id,
                        &key_snap,
                        eff_group_id,
                        Uuid::parse_str(&decision.account_id).ok(),
                        &model,
                        ingress,
                        decision.upstream_protocol,
                        decision.execution_path,
                        request_mode.clone(),
                        reasoning_effort.clone(),
                        &err,
                        call_started.elapsed().as_millis() as u64,
                        false,
                        client_ip.as_deref(),
                    )
                    .await;
                    let visible = matched_rule.map_or_else(|| upstream_client_error(&err), |rule| error_for_passthrough_rule(&err, rule));
                    return error_to_http_response(&visible, ingress);
                }
            }
        }
    }

    RedisConcurrencyGuard::release(&mut redis_concurrency).await;
    if let Some(PlatformUpstreamFailure { decision, error, duration_ms, passthrough }) = failover.last_upstream_failure {
        enqueue_failed_charge_event(
            &state, request_id, &key_snap, eff_group_id,
            Uuid::parse_str(&decision.account_id).ok(), &model, ingress,
            decision.upstream_protocol, decision.execution_path, request_mode,
            reasoning_effort, &error, duration_ms, false, client_ip.as_deref(),
        ).await;
        let visible = passthrough.unwrap_or_else(|| upstream_client_error(&error));
        return error_to_http_response(&visible, ingress);
    }
    let exhausted = if saw_model_unsupported {
        CanonicalError::bad_request(format!(
            "当前分组暂无支持模型 \"{model}\" 的可用渠道，请切换支持该模型的分组或密钥"
        ))
    } else {
        CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            503,
            "all upstream accounts failed before first byte",
        )
    };
    enqueue_failed_charge_event(
        &state,
        request_id,
        &key_snap,
        eff_group_id,
        None,
        &model,
        ingress,
        ingress,
        ExecutionPath::FastPath,
        request_mode,
        reasoning_effort,
        &exhausted,
        req_started.elapsed().as_millis() as u64,
        false,
        client_ip.as_deref(),
    )
    .await;
    error_to_http_response(&exhausted, ingress)
}

pub async fn execute_image_request(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
) -> Response {
    execute_image_request_with_ip(state, key_snap, ingress, raw_body, None).await
}

pub async fn execute_image_request_with_ip(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    client_ip: Option<String>,
) -> Response {
    image_http_response(
        execute_image_internal_with_ip(state, key_snap, ingress, raw_body, client_ip).await,
        ingress,
    )
}

pub(crate) fn image_http_response(
    outcome: Result<(Bytes, &'static str), CanonicalError>,
    ingress: Protocol,
) -> Response {
    match outcome {
        Ok((body, path_label)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-refract-path", path_label)
            .body(Body::from(body))
            .unwrap(),
        Err(err) => error_to_http_response(&err, ingress),
    }
}

pub async fn execute_image_internal(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
) -> Result<(Bytes, &'static str), CanonicalError> {
    execute_image_internal_with_ip(state, key_snap, ingress, raw_body, None).await
}

pub(crate) struct ImageRequest {
    pub model: String,
    raw_body: Bytes,
    form: Option<ImageForm>,
    edit: bool,
    billing: ImageRequestBillingMeta,
    session_signal: Option<String>,
}

pub(crate) fn image_tier_dimensions(tier: &str) -> Option<&'static str> {
    match tier {
        "1k" => Some("1024x1024"),
        "1.5k" => Some("1536x1536"),
        "2k" => Some("2048x2048"),
        "3k" => Some("3072x3072"),
        "4k" => Some("4096x4096"),
        _ => None,
    }
}

impl ImageRequest {
    pub(crate) fn parse_gemini(model: String, raw_body: Bytes) -> Result<Self, CanonicalError> {
        let image = refract_codec::registry::image_codec(Protocol::GeminiImage)?
            .decode_image_request(&raw_body)?;
        Ok(Self {
            model,
            raw_body,
            form: None,
            edit: !image.input_images.is_empty(),
            session_signal: None,
            billing: ImageRequestBillingMeta {
                reference_image_count: image.input_images.len() as u32,
                size: image.size,
                quality: image.quality,
            },
        })
    }

    pub async fn parse(
        raw_body: Bytes,
        content_type: Option<&str>,
        edit: bool,
    ) -> Result<Self, CanonicalError> {
        if let Some(content_type) = content_type.filter(|value| ImageForm::is_multipart(value)) {
            let form = ImageForm::parse(raw_body.clone(), content_type).await?;
            let billing = ImageRequestBillingMeta {
                reference_image_count: form.reference_count(),
                size: form.text("size").map(str::to_owned),
                quality: form.text("quality").map(str::to_owned),
            };
            return Ok(Self {
                model: form.text("model").expect("validated model field").to_owned(),
                raw_body,
                form: Some(form),
                edit: edit || billing.reference_image_count > 0,
                billing,
                session_signal: None,
            });
        }

        let body: Value = serde_json::from_slice(&raw_body)
            .map_err(|_| CanonicalError::bad_request("图像请求需要有效的 JSON 或 multipart/form-data"))?;
        let obj = body.as_object().ok_or_else(|| CanonicalError::bad_request("图像请求需要 JSON 对象"))?;
        let model = match obj.get("model") {
            Some(Value::String(value)) if !value.trim().is_empty() => value.trim(),
            None if !edit => "gpt-image-1",
            _ => return Err(CanonicalError::bad_request("请指定图像模型 model")),
        };
        let billing = extract_image_request_meta(&raw_body, None);
        Ok(Self { model: model.to_owned(), raw_body, form: None, edit, billing, session_signal: None })
    }

    pub(crate) fn with_session(mut self, session: Option<String>) -> Self {
        self.session_signal = session.map(|session| format!("image:{session}"));
        self
    }

    async fn upstream_call(
        &self,
        ingress: Protocol,
        upstream: Protocol,
        execution_path: ExecutionPath,
        model: String,
        force_edit: bool,
        resolution_tier: Option<&str>,
    ) -> Result<UpstreamCall, CanonicalError> {
        let mut extra_headers = Vec::new();
        let size = resolution_tier
            .filter(|tier| self.billing.size.as_deref().is_some_and(|value| value.eq_ignore_ascii_case(tier)))
            .and_then(image_tier_dimensions);
        let raw_body = match &self.form {
            Some(form) if execution_path == ExecutionPath::IrPath => form.to_image_json(&model)?,
            Some(form) => {
                let (body, content_type) = if form.text("model") == Some(model.as_str()) && size.is_none() {
                    (self.raw_body.clone(), form.content_type.clone())
                } else {
                    form.encode_for_upstream(&model, size).await?
                };
                extra_headers.push(("Content-Type".to_owned(), content_type));
                body
            }
            None if ingress == Protocol::GeminiImage && execution_path == ExecutionPath::FastPath =>
                self.raw_body.clone(),
            None if size.is_some() => {
                let mut body: Value = serde_json::from_slice(&self.raw_body)
                    .map_err(|error| CanonicalError::bad_request(error.to_string()))?;
                body["model"] = json!(model);
                body["size"] = json!(size);
                Bytes::from(body.to_string())
            }
            None if model != self.model || ingress == Protocol::GeminiImage =>
                rewrite_body_model(&self.raw_body, &model),
            None => self.raw_body.clone(),
        };
        Ok(UpstreamCall {
            receipt_hook: None,
            ingress,
            upstream,
            execution_path,
            model,
            raw_body,
            extra_headers,
            path_suffix: ((self.edit || force_edit) && upstream == Protocol::OpenAiImage)
                .then(|| "/edits".to_owned()),
        })
    }
}

async fn try_self_accounts_image(
    state: &AppState,
    key_snap: &ApiKeySnapshot,
    ingress: Protocol,
    request: &ImageRequest,
    request_id: Uuid,
    client_ip: Option<&str>,
    trace: &mut SelfRouteTrace,
) -> Result<(Bytes, &'static str), Option<SelfAccountFailure>> {
    let model = request.model.as_str();
    let candidates = self_account_candidates(
        state, key_snap, model, ingress, &SELF_IMAGE_PROTOCOLS, false, None, trace,
    ).await;
    let sticky_key = self_sticky_key(key_snap, request.session_signal.as_deref());
    let sticky = self_sticky_account(state, sticky_key.as_deref()).await;
    let candidates = sort_self_accounts(state, candidates, sticky.as_deref(), trace);

    let mut last_err = None;
    let mut saw_pool_overload = false;
    for (acc, upstream_protocol, execution_path) in candidates {
        let sticky_hit = sticky.as_deref() == Some(acc.id.as_str());
        let conc_guard = if sticky_hit {
            AccountConcGuard::acquire_sticky(state, &acc.id, acc.concurrency_limit).await
        } else {
            AccountConcGuard::acquire(state, &acc.id, acc.concurrency_limit)
        };
        let Some(_acc_conc_guard) = conc_guard else {
            trace.skipped(&acc.id, "concurrency_unavailable");
            continue;
        };
        if !state.records.read().await.accounts.get(&acc.id).is_some_and(|account| {
                account.enabled && account.usable_by_tenant(key_snap.tenant_id)
                    && self_account_available(account, model, Utc::now())
            })
        {
            trace.skipped(&acc.id, "account_no_longer_available");
            continue;
        }
        let runtime = acc.upstream_runtime();
        let mapped = refract_router::resolve_wildcard_map(&acc.model_mapping, model).cloned();
        let upstream_model = mapped.unwrap_or_else(|| model.to_string());
        let call_started = Instant::now();
        let outcome = match request.upstream_call(ingress, upstream_protocol, execution_path, upstream_model, false, None).await {
            Ok(call) => {
                let observation = state.observe_model_protocol(&runtime, &call.model, upstream_protocol.id(), None).await;
                let outcome = state.driver.send_image(&runtime, call).await;
                if let Some(observation) = observation {
                    observation.finish(state, outcome.as_ref().map(|_| ())).await;
                }
                outcome
            }
            Err(err) => Err(err),
        };
        match outcome {
            Ok(mut outcome) => {
                trace.record(&acc.id, if sticky_hit { "selected_sticky" } else { "selected" },
                    Some(upstream_protocol), None);
                if !saw_pool_overload {
                    remember_routed_session(state, sticky_key.as_deref(), sticky_key.as_deref(),
                        sticky.as_deref(), &acc.id).await;
                }
                attach_image_request_billing_meta(&mut outcome.usage, &request.billing);
                let path_label = match outcome.execution_path {
                    ExecutionPath::FastPath => "fast_path",
                    ExecutionPath::IrPath => "ir_path",
                };
                state
                    .record_channel_outcome(
                        &acc.id,
                        true,
                        200,
                        outcome.metrics.total_duration_ms,
                        None,
                    )
                    .await;
                state
                    .enqueue_charge(RequestChargeEvent {
                        request_id,
                        tenant_id: key_snap.tenant_id,
                        api_key_id: key_snap.api_key_id,
                        api_key_name: key_snap.api_key_name.clone(),
                        group_id: key_snap.group_id,
                        account_id: Uuid::parse_str(&acc.id).ok(),
                        model: model.to_string(),
                        ingress_protocol: ingress,
                        upstream_protocol: outcome.upstream_protocol,
                        execution_path: outcome.execution_path,
                        status_code: 200,
                        usage: outcome.usage,
                        metrics: outcome.metrics,
                        cost: CostBreakdown::default(),
                        upstream_cost_nano_cny: 0,
                        a6_cost_pending: false,
                        failover_compensated: false,
                        compensated_cost_nano_cny: 0,
                        profit_nano_cny: 0,
                        error_kind: None,
                        request_mode: Some("image".to_string()),
                        reasoning_effort: None,
                        upstream_status_code: None,
                        upstream_error_message: None,
                        upstream_error_detail: None,
                        is_self_account: true,
                        client_ip: client_ip.map(str::to_string),
                    })
                    .await;
                return Ok((outcome.body, path_label));
            }
            Err(err) => {
                trace.record(&acc.id, "attempt_failed", Some(upstream_protocol), Some(&err));
                let (isolated, _) = handle_upstream_account_failure(state, &acc.id, model, &err).await;
                saw_pool_overload |= !isolated && is_upstream_overload(&err);
                if counts_for_upstream_availability(&err) && !(acc.pool_mode && is_upstream_overload(&err)) {
                    state.record_channel_outcome(&acc.id, false, err.http_status,
                        call_started.elapsed().as_millis() as u64, Some(err.message.clone())).await;
                }
                last_err = Some(SelfAccountFailure {
                    error: Box::new(err),
                    account_id: Uuid::parse_str(&acc.id).ok(),
                    protocol: upstream_protocol,
                    path: execution_path,
                });
                if last_err.as_ref().is_some_and(|failure| is_final_caller_error(&failure.error)) {
                    return Err(last_err);
                }
            }
        }
    }
    Err(last_err)
}

pub async fn execute_image_internal_with_ip(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    raw_body: Bytes,
    client_ip: Option<String>,
) -> Result<(Bytes, &'static str), CanonicalError> {
    let request = ImageRequest::parse(raw_body, None, false).await?;
    execute_prepared_image_with_ip(state, key_snap, ingress, request, client_ip).await
}

struct ImagePricing<'a> {
    group_id: Uuid,
    group_bps: u32,
    user_bps: u32,
    billing_model: String,
    rule: &'a refract_store::ModelPriceRule,
}

async fn select_image_pricing<'a>(
    state: &AppState,
    key_snap: &ApiKeySnapshot,
    ingress: Protocol,
    model: &str,
    catalog: &'a refract_store::PricingCatalog,
) -> Result<ImagePricing<'a>, CanonicalError> {
    let (eff_group_id, eff_group_bps, eff_user_bps) = if key_snap.routing_mode == "auto_best_value" {
        let (gid, _slug, g_bps, u_bps) = state
            .select_best_value_group(key_snap.tenant_id, model, ingress)
            .await?;
        (gid, g_bps, u_bps)
    } else {
        (
            key_snap.group_id,
            key_snap.group_multiplier_bps,
            key_snap.user_multiplier_bps,
        )
    };

    state.require_platform_group(key_snap.tenant_id, eff_group_id, key_snap.reward_key).await?;
    let billing_group = eff_group_id.to_string();
    let billing_model = billing_model_for_group(state, catalog, &billing_group, model).await?;
    let price_rule = catalog.resolve_user_rule(&billing_model, Some(&billing_group))?;
    Ok(ImagePricing { group_id: eff_group_id, group_bps: eff_group_bps,
        user_bps: eff_user_bps, billing_model, rule: price_rule })
}

#[derive(serde::Serialize)]
pub(crate) struct StudioImageQuote {
    estimated_nano_cny: Option<i64>,
    token_usage_extra: bool,
    may_use_self_account: bool,
}

pub(crate) async fn estimate_studio_image(
    state: &AppState,
    key: &ApiKeySnapshot,
    model: &str,
    billing: ImageBillingDetail,
) -> Result<StudioImageQuote, CanonicalError> {
    if key.reward_key {
        return Err(CanonicalError::bad_request("签到专用 Key 仅用于对话"));
    }
    check_key_policies(key, model)?;
    let may_use_self_account = key.allow_self_accounts
        && matches!(key.routing_mode.as_str(), "self_only" | "self_first");
    if may_use_self_account && key.routing_mode == "self_only" {
        return Ok(StudioImageQuote {
            estimated_nano_cny: Some(0), token_usage_extra: false, may_use_self_account,
        });
    }
    let catalog = state.cache.pricing_snapshot().await;
    let pricing = select_image_pricing(state, key, Protocol::OpenAiImage, model, &catalog).await?;
    let mode = &pricing.rule.mode;
    let meta = ImageRequestBillingMeta {
        reference_image_count: billing.reference_image_count,
        size: billing.size.clone(),
        quality: billing.quality.clone(),
    };
    let tier = meta.validate_pricing(mode, false)?;
    let mut billing = billing;
    if let Some(tier) = tier {
        billing.size = Some(tier.to_owned());
    }
    let zero = pricing.group_bps == 0 || pricing.user_bps == 0 || is_explicit_zero_price(mode);
    let estimated_nano_cny = if zero {
        Some(0)
    } else if mode.image_price().is_some() {
        let usage = NormalizedUsage { image_count: billing.count, image_billing: Some(billing), ..Default::default() };
        Some(catalog.calculate_cost_for_group(
            &pricing.billing_model, &usage, Some(&pricing.group_id.to_string()),
            pricing.group_bps, pricing.user_bps,
        )?.total_nano_cny)
    } else {
        None
    };
    Ok(StudioImageQuote {
        estimated_nano_cny,
        token_usage_extra: !zero && !matches!(mode, PricingMode::PerImage(_)),
        may_use_self_account,
    })
}

pub(crate) async fn execute_prepared_image_with_ip(
    state: AppState,
    key_snap: ApiKeySnapshot,
    ingress: Protocol,
    request: ImageRequest,
    client_ip: Option<String>,
) -> Result<(Bytes, &'static str), CanonicalError> {
    if key_snap.reward_key {
        return Err(CanonicalError::bad_request("签到专用 Key 仅用于对话"));
    }
    state.check_inference_rate_limit(&key_snap).await?;
    let _key_concurrency = KeyConcurrencyGuard::acquire(&state, key_snap.api_key_id);
    let model = request.model.clone();

    check_key_policies(&key_snap, &model)?;

    let request_id = Uuid::now_v7();
    let is_self_routing = key_snap.allow_self_accounts
        && (key_snap.routing_mode == "self_only" || key_snap.routing_mode == "self_first");
    if is_self_routing {
        let mut trace = SelfRouteTrace::default();
        match try_self_accounts_image(
            &state,
            &key_snap,
            ingress,
            &request,
            request_id,
            client_ip.as_deref(),
            &mut trace,
        )
        .await
        {
            Ok(ok) => {
                trace.log(request_id, &key_snap, &model, ingress, "self_account");
                return Ok(ok);
            }
            Err(maybe_err) if key_snap.routing_mode == "self_only"
                || maybe_err.as_ref().is_some_and(|failure| is_final_caller_error(&failure.error)) => {
                trace.log(request_id, &key_snap, &model, ingress, "request_failed");
                let received_account_error = maybe_err.is_some();
                let failure = maybe_err.unwrap_or_else(|| SelfAccountFailure {
                    error: Box::new(CanonicalError::new(
                        ErrorKind::UpstreamUnavailable,
                        503,
                        format!("未匹配到支持生图模型 \"{model}\" 的可用自建账号"),
                    )),
                    account_id: None,
                    protocol: ingress,
                    path: ExecutionPath::FastPath,
                });
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    key_snap.group_id,
                    failure.account_id,
                    &model,
                    ingress,
                    failure.protocol,
                    failure.path,
                    "image".to_string(),
                    None,
                    &failure.error,
                    0,
                    true,
                    client_ip.as_deref(),
                )
                .await;
                return Err(if received_account_error { upstream_client_error(&failure.error) } else { *failure.error });
            }
            Err(_) => trace.log(request_id, &key_snap, &model, ingress, "platform_fallback"),
        }
    }

    let catalog = state.cache.pricing_snapshot().await;
    let selection = select_image_pricing(&state, &key_snap, ingress, &model, &catalog).await?;
    let ImagePricing { group_id: eff_group_id, group_bps: eff_group_bps, user_bps: eff_user_bps, billing_model, rule: price_rule } = selection;
    let resolution_tier = request.billing.validate_pricing(&price_rule.mode, request.edit)?;
    let edit_only = price_rule.mode.image_price()
        .is_some_and(|price| price.image_operation == Some(ImageOperation::Edit));
    if !is_explicit_zero_price(&price_rule.mode)
        && eff_group_bps != 0
        && eff_user_bps != 0
        && key_snap.balance_nano_cny <= 0
    {
        return Err(CanonicalError::new(
            ErrorKind::InsufficientBalance,
            402,
            "账户人民币余额不足，请先充值",
        ));
    }

    let mut failover = PlatformFailover::default();
    let mut saw_model_unsupported = false;
    let mut last_upstream_failure = None;
    let mut saw_pool_overload = false;
    let sticky_key = scope_sticky_key(key_snap.api_key_id, eff_group_id, request.session_signal.as_deref());
    let redis_sticky_key = sticky_key.as_ref().map(|key| format!("sticky:{eff_group_id}:{key}"));
    let persisted_sticky = match (&state.redis, &redis_sticky_key) {
        (Some(redis), Some(key)) => redis.get_ephemeral(key).await.ok().flatten(),
        _ => None,
    };
    let route_req = RouteRequest {
        group_id: eff_group_id.to_string(),
        ingress_protocol: ingress,
        requested_model: model.clone(),
        sticky_key: sticky_key.clone(),
        required_account_id: None,
        require_thinking: false,
        require_vision: false,
        require_image: true,
    };

    for _ in 0..8 {
        let now = Instant::now();
        let previous_binding = sticky_key.as_deref().and_then(|key| state.router.session_account(key, now));
        let decision = match state.select_route_account(
            &route_req, &failover.excluded, now, persisted_sticky.as_deref(), None, None, false,
        ).await {
            Ok(d) => d,
            Err(e) if last_upstream_failure.is_none()
                && (!saw_model_unsupported || e.kind != ErrorKind::UpstreamUnavailable) =>
            {
                return Err(e);
            }
            Err(_) => break,
        };
        let (
            runtime,
            acc_enabled,
            cost_mult_bps,
            monthly_cost,
            mapped_model,
            acc_has_explicit_mapping,
            acc_supports_model_flag,
            acc_allowed_models,
            acc_conc_limit,
            grp_search_price_nano,
            a6_receipt,
        ) = {
            let guard = state.records.read().await;
            let rt = guard.runtimes.get(&decision.account_id).cloned();
            let acc_rec = guard.accounts.get(&decision.account_id);
            let grp_rec = guard.groups.iter().find(|g| g.id == eff_group_id.to_string());
            let group_target = grp_rec.and_then(|group| group.mapped_model(&model));
            let channel_target = acc_rec
                .and_then(|account| resolve_group_channel_mapping(account, &model, group_target));
            let channel_mapped = channel_target.is_some();
            let upstream = acc_rec.map_or(group_target.unwrap_or(&model), |account| {
                account.upstream_model_for_group(grp_rec, &model, false)
            });
            let mapped = (upstream != model).then(|| upstream.to_owned());
            let supports = acc_rec.is_none_or(|account| account_supports_group_model(account, &model, group_target));
            let effective_cost_bps = acc_rec
                .and_then(|a| a.model_cost_multipliers_bps.get(&model).copied())
                .unwrap_or_else(|| acc_rec.map(|a| a.cost_multiplier_bps).unwrap_or(10000));
            (
                rt,
                acc_rec.is_some_and(|a| a.enabled && a.owner_tenant_id.is_none() && !a.fingerprint_paused(upstream)),
                effective_cost_bps,
                guard.subscription_cost_plans.contains_key(&decision.account_id),
                mapped,
                channel_mapped,
                supports,
                acc_rec.map(|a| a.allowed_models.clone()).unwrap_or_default(),
                acc_rec.and_then(|a| a.concurrency_limit),
                grp_rec.and_then(|g| g.web_search_price_per_call_nano),
                crate::a6_reconciliation::receipt_hook(
                    &state, acc_rec, request_id, guard.subscription_cost_plans.contains_key(&decision.account_id),
                ),
            )
        };
        if !acc_enabled {
            failover.skip(&decision, "渠道已禁用");
            continue;
        }
        if !acc_supports_model_flag {
            saw_model_unsupported = true;
            failover.skip(&decision, "请求模型不在渠道配置或已同步模型范围内");
            continue;
        }
        if !acc_has_explicit_mapping && !acc_allowed_models.is_empty()
            && !acc_allowed_models.iter().any(|pattern| {
                refract_router::matches_model_pattern(pattern, &model)
                    || mapped_model.as_deref().is_some_and(|target| refract_router::matches_model_pattern(pattern, target))
            })
        {
            saw_model_unsupported = true;
            failover.skip(&decision, "模型不在渠道允许范围内");
            continue;
        }
        let Some(runtime) = runtime else {
            failover.skip_unavailable(&decision, "渠道连接配置不可用");
            continue;
        };
        let conc_guard = if decision.sticky_hit {
            AccountConcGuard::acquire_sticky(&state, &decision.account_id, acc_conc_limit).await
        } else {
            AccountConcGuard::acquire(&state, &decision.account_id, acc_conc_limit)
        };
        let Some(_acc_conc_guard) = conc_guard else {
            failover.skip(&decision, "渠道并发已满或排队等待超时");
            continue;
        };
        if !state.records.read().await.accounts.get(&decision.account_id).is_some_and(|account| {
            account.enabled && account.owner_tenant_id.is_none()
                && (account.group_id == route_req.group_id || account.group_ids.contains(&route_req.group_id))
                && self_account_available(account, &model, Utc::now())
                && !account.fingerprint_paused(mapped_model.as_deref().unwrap_or(&model))
        }) || state.router.group(&route_req.group_id).is_none_or(|group| !group.enabled)
            || (decision.sticky_hit && !state.router.can_dispatch(&route_req, &decision.account_id, Instant::now())) {
            failover.skip(&decision, "渠道在派发前已不可调度");
            continue;
        }

        let require_low_cache = decision.role == AccountRole::Primary;
        let compensate_on_success = !key_snap.reward_key
            && state.replaced_unavailable_primary(
                &route_req, &decision, &failover.failed_primaries,
                previous_binding.as_deref().or(persisted_sticky.as_deref()), None, false, false, None,
            ).await;

        let upstream_model = mapped_model.unwrap_or_else(|| model.clone());
        let mut call = request.upstream_call(
            ingress,
            decision.upstream_protocol,
            decision.execution_path,
            upstream_model.clone(),
            edit_only,
            resolution_tier,
        ).await?;
        let use_a6_cost = a6_receipt.is_some();
        call.receipt_hook = a6_receipt;

        let call_started = Instant::now();
        let upstream_model_c = upstream_model.clone();
        let eff_group_str = eff_group_id.to_string();
        let observation = state.observe_model_protocol(&runtime, &upstream_model, decision.upstream_protocol.id(), None).await;
        let outcome = state.driver.send_image(&runtime, call).await;
        if let Some(observation) = observation {
            observation.finish(&state, outcome.as_ref().map(|_| ())).await;
        }
        match outcome {
            Ok(mut outcome) => {
                if !saw_pool_overload {
                    remember_routed_session(&state, sticky_key.as_deref(), redis_sticky_key.as_deref(),
                        previous_binding.as_deref(), &decision.account_id).await;
                }
                attach_image_request_billing_meta(&mut outcome.usage, &request.billing);
                if let (Some(tier), Some(detail)) = (resolution_tier, &mut outcome.usage.image_billing) {
                    detail.size = Some(tier.to_owned());
                }
                let cost = catalog
                    .calculate_cost_for_group_with_search(
                        &billing_model,
                        &outcome.usage,
                        Some(&eff_group_str),
                        grp_search_price_nano,
                        eff_group_bps,
                        eff_user_bps,
                    )
                    .unwrap_or_default();
                let upstream_cost_nano = if monthly_cost || use_a6_cost {
                    0
                } else {
                    platform_request_upstream_cost(
                        &catalog,
                        (&upstream_model_c, &model, false),
                        &decision.account_id,
                        &eff_group_str,
                        &outcome.usage,
                        &cost,
                        cost_mult_bps,
                    )
                };
                let profit_nano = cost.total_nano_cny - upstream_cost_nano;
                let path_label = match outcome.execution_path {
                    ExecutionPath::FastPath => "fast_path",
                    ExecutionPath::IrPath => "ir_path",
                };
                state
                    .record_channel_outcome(
                        &decision.account_id,
                        true,
                        200,
                        outcome.metrics.total_duration_ms,
                        None,
                    )
                    .await;
                state
                    .enqueue_charge(RequestChargeEvent {
                        request_id,
                        tenant_id: key_snap.tenant_id,
                        api_key_id: key_snap.api_key_id,
                        api_key_name: key_snap.api_key_name,
                        group_id: eff_group_id,
                        account_id: Uuid::parse_str(&decision.account_id).ok(),
                        model,
                        ingress_protocol: ingress,
                        upstream_protocol: outcome.upstream_protocol,
                        execution_path: outcome.execution_path,
                        status_code: 200,
                        usage: outcome.usage,
                        metrics: outcome.metrics,
                        cost,
                        upstream_cost_nano_cny: upstream_cost_nano,
                        a6_cost_pending: use_a6_cost,
                        failover_compensated: false,
                        compensated_cost_nano_cny: 0,
                        profit_nano_cny: profit_nano,
                        error_kind: None,
                        request_mode: Some("image".to_string()),
                        reasoning_effort: None,
                        upstream_status_code: None,
                        upstream_error_message: None,
                        upstream_error_detail: None,
                        is_self_account: false,
                        client_ip: client_ip.clone(),
                    }.with_failover_compensation(compensate_on_success, require_low_cache))
                    .await;
                return Ok((outcome.body, path_label));
            }
            Err(err) => {
                let (isolated, _) = handle_upstream_account_failure(
                    &state, &decision.account_id, &model, &err,
                ).await;
                if upstream_model_unsupported(&err) || is_explicit_endpoint_rejection(&err) {
                    saw_model_unsupported = true;
                    failover.skip(&decision, format!("HTTP {} · {}", err.http_status, err.message));
                    continue;
                }
                let pool_overload = is_pool_overload(&state, &decision.account_id, &err).await;
                if counts_for_upstream_availability(&err) && !pool_overload {
                    state.record_channel_outcome(&decision.account_id, false, err.http_status,
                        call_started.elapsed().as_millis() as u64, Some(err.message.clone())).await;
                }
                if isolated || (!upstream_request_rejected(&err) || is_upstream_overload(&err)) && should_fail_over(&err) {
                    saw_pool_overload |= !isolated;
                    failover.record_upstream_failure(&decision, &err);
                    failover.skip(&decision, format!("HTTP {} · {}", err.http_status, err.message));
                    last_upstream_failure = Some((decision, err, call_started.elapsed().as_millis() as u64));
                    continue;
                }
                enqueue_failed_charge_event(
                    &state,
                    request_id,
                    &key_snap,
                    eff_group_id,
                    Uuid::parse_str(&decision.account_id).ok(),
                    &model,
                    ingress,
                    decision.upstream_protocol,
                    decision.execution_path,
                    "image".to_string(),
                    None,
                    &err,
                    call_started.elapsed().as_millis() as u64,
                    false,
                    client_ip.as_deref(),
                )
                .await;
                return Err(upstream_client_error(&err));
            }
        }
    }

    let received_account_error = last_upstream_failure.is_some();
    let (account_id, protocol, path, error, duration_ms) = match last_upstream_failure {
        Some((decision, error, duration_ms)) => (
            Uuid::parse_str(&decision.account_id).ok(),
            decision.upstream_protocol,
            decision.execution_path,
            error,
            duration_ms,
        ),
        None => (
            None,
            ingress,
            ExecutionPath::FastPath,
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                503,
                format!("当前分组暂无可用渠道生成 \"{model}\"，请稍后重试或选择其他生图模型"),
            ),
            0,
        ),
    };
    enqueue_failed_charge_event(
        &state,
        request_id,
        &key_snap,
        eff_group_id,
        account_id,
        &model,
        ingress,
        protocol,
        path,
        "image".to_string(),
        None,
        &error,
        duration_ms,
        false,
        client_ip.as_deref(),
    )
    .await;
    Err(if received_account_error { upstream_client_error(&error) } else { error })
}

struct RedisConcurrencyGuard {
    redis: refract_store::RedisCoordinator,
    scope: String,
}

impl RedisConcurrencyGuard {
    async fn try_acquire(
        redis: &refract_store::RedisCoordinator,
        scope: &str,
        limit: u32,
        ttl: u64,
    ) -> Result<Option<Self>, CanonicalError> {
        Ok(redis.acquire_concurrency(scope, limit, ttl).await?.then(|| Self {
            redis: redis.clone(),
            scope: scope.to_owned(),
        }))
    }

    async fn acquire_request(
        redis: &refract_store::RedisCoordinator,
        scope: &str,
        limit: u32,
        websocket: bool,
    ) -> Result<Option<Self>, CanonicalError> {
        if !websocket {
            return Self::try_acquire(redis, scope, limit, 120).await;
        }
        let slot = Self::try_acquire_for_websocket(redis, scope, limit, 120).await?;
        if slot.is_some() {
            return Ok(slot);
        }
        let waiting_scope = format!("ws-wait:{scope}");
        let Some(_waiting) = Self::try_acquire_for_websocket(redis, &waiting_scope, 16, 65).await? else {
            return Ok(None);
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        let interval = std::time::Duration::from_millis(250 + u64::from(Uuid::new_v4().as_bytes()[0]));
        loop {
            tokio::time::sleep_until((tokio::time::Instant::now() + interval).min(deadline)).await;
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            match tokio::time::timeout_at(deadline, Self::try_acquire_for_websocket(redis, scope, limit, 120)).await {
                Ok(Ok(Some(slot))) => return Ok(Some(slot)),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => return Ok(None),
            }
        }
    }

    async fn try_acquire_for_websocket(
        redis: &refract_store::RedisCoordinator,
        scope: &str,
        limit: u32,
        ttl: u64,
    ) -> Result<Option<Self>, CanonicalError> {
        // When the downstream closes during the Redis call, the detached task
        // still receives the acquired guard and drops it.
        let redis = redis.clone();
        let scope = scope.to_owned();
        tokio::spawn(async move { Self::try_acquire(&redis, &scope, limit, ttl).await })
            .await
            .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "并发名额申请失败"))?
    }

    async fn release(guard: &mut Option<Self>) {
        if let Some(mut guard) = guard.take()
            && let Some(task) = guard.start_release()
        {
            // Give the release its own task so cancellation during the Redis call is safe.
            let _ = task.await;
        }
    }

    fn start_release(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        if self.scope.is_empty() {
            return None;
        }
        let redis = self.redis.clone();
        let scope = std::mem::take(&mut self.scope);
        Some(tokio::spawn(async move {
            let _ = redis.release_concurrency(&scope).await;
        }))
    }
}

impl Drop for RedisConcurrencyGuard {
    fn drop(&mut self) {
        let _ = self.start_release();
    }
}

pub(crate) fn is_explicit_zero_price(mode: &PricingMode) -> bool {
    match mode {
        PricingMode::PerToken(tp) => {
            tp.input_per_m_nano == 0
                && tp.cache_read_per_m_nano == 0
                && tp.cache_write_5m_per_m_nano == 0
                && tp.cache_write_1h_per_m_nano == 0
                && tp.output_per_m_nano == 0
                && tp.reasoning_per_m_nano.unwrap_or(0) == 0
        }
        PricingMode::PerImage(ip) => {
            ip.default_per_image_nano == 0
                && ip.tier_overrides.values().all(|&v| v == 0)
                && ip.ref_image_overrides.values().all(|&v| v == 0)
                && ip.extra_per_ref_image_nano == 0
        }
        PricingMode::Hybrid { token, image } => {
            token.input_per_m_nano == 0
                && token.output_per_m_nano == 0
                && image.default_per_image_nano == 0
                && image.tier_overrides.values().all(|&v| v == 0)
                && image.ref_image_overrides.values().all(|&v| v == 0)
                && image.extra_per_ref_image_nano == 0
        }
    }
}

fn google_status_str(http_status: u16) -> &'static str {
    match http_status {
        400 => "INVALID_ARGUMENT",
        401 => "UNAUTHENTICATED",
        403 => "PERMISSION_DENIED",
        404 => "NOT_FOUND",
        429 => "RESOURCE_EXHAUSTED",
        501 => "UNIMPLEMENTED",
        503 => "UNAVAILABLE",
        504 => "DEADLINE_EXCEEDED",
        _ => "INTERNAL",
    }
}

pub(crate) fn openai_error_fields(err: &CanonicalError, default_type: &str) -> Value {
    let mut fields = json!({
        "message": err.message,
        "type": err.upstream_type.as_deref().unwrap_or(default_type),
        "code": err.upstream_code.clone().unwrap_or_else(|| format!("{:?}", err.kind)),
    });
    if let Some(param) = &err.upstream_param {
        fields["param"] = json!(param);
    }
    fields
}

pub fn error_to_http_response(err: &CanonicalError, ingress: Protocol) -> Response {
    let filtered = contains_html_error(&err.message).then(|| filtered_html_error(err));
    let err = filtered.as_ref().unwrap_or(err);
    let status = StatusCode::from_u16(err.http_status).unwrap_or(StatusCode::BAD_GATEWAY);
    let code_snake = format!("{:?}", err.kind);
    let body = match ingress {
        Protocol::AnthropicMessages => json!({
            "type": "error",
            "error": {
                "type": err.upstream_type.clone().unwrap_or(code_snake),
                "message": err.message,
            }
        }),
        Protocol::GeminiGenAi | Protocol::GeminiImage => json!({
            "error": {
                "code": status.as_u16(),
                "message": err.message,
                "status": google_status_str(status.as_u16()),
            }
        }),
        _ => json!({"error": openai_error_fields(err, "refract_error")}),
    };
    let mut response = (status, Json(body)).into_response();
    if status == StatusCode::TOO_MANY_REQUESTS && let Some(wait_ms) = err.retry_after_ms {
        response.headers_mut().insert(header::RETRY_AFTER, wait_ms.div_ceil(1_000).into());
    }
    response
}

/// Formats `NormalizedUsage` + `RequestMetrics` + `CostBreakdown` into user-readable summary JSON.
pub(crate) fn request_mode_for_display(ev: &RequestChargeEvent) -> (&str, bool) {
    match ev.request_mode.as_deref() {
        Some("sync_aggregated") => ("sync", true),
        Some(mode) => (mode, false),
        None if ev.usage.image_count > 0 || ev.cost.image_nano_cny > 0 => ("image", false),
        None => ("stream", false),
    }
}

pub fn summarize_charge_event(ev: &RequestChargeEvent) -> Value {
    let (request_mode, aggregated_stream) = request_mode_for_display(ev);
    let created_at = ev
        .request_id
        .get_timestamp()
        .and_then(|ts| DateTime::from_timestamp(ts.to_unix().0 as i64, 0))
        .unwrap_or_else(chrono::Utc::now);
    let mut out = json!({
        "id": ev.request_id,
        "created_at": created_at,
        "tenant_id": ev.tenant_id,
        "api_key_id": ev.api_key_id,
        "api_key_name": ev.api_key_name,
        "group_id": ev.group_id,
        "account_id": ev.account_id,
        "model": ev.model,
        "ingress_protocol": ev.ingress_protocol,
        "upstream_protocol": ev.upstream_protocol,
        "execution_path": ev.execution_path,
        "status_code": ev.status_code,
        "cost_nano_cny": ev.cost.total_nano_cny,
        "cost_cny": refract_store::nano_to_cny_string(ev.cost.total_nano_cny),
        "base_cost_nano_cny": ev.cost.base_nano_cny,
        "input_cost_nano_cny": ev.cost.input_nano_cny,
        "cache_read_cost_nano_cny": ev.cost.cache_read_nano_cny,
        "cache_write_cost_nano_cny": ev.cost.cache_write_nano_cny,
        "output_cost_nano_cny": ev.cost.output_nano_cny,
        "image_cost_nano_cny": ev.cost.image_nano_cny,
        "upstream_cost_nano_cny": ev.upstream_cost_nano_cny,
        "upstream_cost_cny": nano_to_cny_string(ev.upstream_cost_nano_cny),
        "profit_nano_cny": ev.profit_nano_cny,
        "profit_cny": nano_to_cny_string(ev.profit_nano_cny),
        "group_multiplier_bps": ev.cost.group_multiplier_bps,
        "user_multiplier_bps": ev.cost.user_multiplier_bps,
        "uncached_input_tokens": ev.usage.uncached_input_tokens,
        "cache_read_tokens": ev.usage.cache_read_tokens,
        "cache_write_5m_tokens": ev.usage.cache_write_5m_tokens,
        "cache_write_1h_tokens": ev.usage.cache_write_1h_tokens,
        "output_tokens": ev.usage.output_tokens,
        "reasoning_tokens": ev.usage.reasoning_tokens,
        "image_count": ev.usage.image_count,
        "cache_hit_rate": ev.usage.cache_hit_rate(),
        "ttft_ms": ev.metrics.ttft_ms,
        "total_duration_ms": ev.metrics.total_duration_ms,
        "tps": ev.metrics.tps(&ev.usage),
        "error_kind": ev.error_kind,
        "request_mode": request_mode,
        "aggregated_stream": aggregated_stream,
        "reasoning_effort": ev.reasoning_effort,
    });
    if let Some(map) = out.as_object_mut() {
        map.insert("failover_compensated".to_string(), json!(ev.failover_compensated));
        map.insert("compensated_cost_nano_cny".to_string(), json!(ev.compensated_cost_nano_cny));
        map.insert("web_search_calls".to_string(), json!(ev.usage.web_search_calls));
        map.insert("web_search_cost_nano_cny".to_string(), json!(ev.cost.web_search_nano_cny));
        map.insert("web_fetch_calls".to_string(), json!(ev.cost.web_fetch_calls));
        map.insert("web_fetch_cost_nano_cny".to_string(), json!(ev.cost.web_fetch_nano_cny));
        map.insert("service_tier".to_string(), json!(ev.usage.service_tier));
        map.insert("is_self_account".to_string(), json!(ev.is_self_account));
        map.insert("client_ip".to_string(), json!(ev.client_ip));
    }
    out
}

pub fn flatten_usage_preview(usage: &NormalizedUsage) -> Value {
    json!({
        "uncached_input_tokens": usage.uncached_input_tokens,
        "cache_read_tokens": usage.cache_read_tokens,
        "output_tokens": usage.output_tokens,
        "reasoning_tokens": usage.reasoning_tokens,
        "image_count": usage.image_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_system_prompt_stays_after_the_callers_prefix() {
        let inject = |protocol, body: Value| {
            serde_json::from_slice::<Value>(&inject_system_prompt(
                &Bytes::from(body.to_string()), protocol, "Group note",
            )).unwrap()
        };
        let chat = inject(Protocol::OpenAiChat, json!({"messages": [
            {"role":"system","content":"Identity"}, {"role":"developer","content":"Guide"},
            {"role":"user","content":"Question"}, {"role":"system","content":"Late note"},
        ]}));
        assert_eq!(chat["messages"][0]["content"], "Identity");
        assert_eq!(chat["messages"][1]["content"], "Guide\n\nGroup note");
        assert_eq!(chat["messages"][3]["content"], "Late note");
        let responses = inject(Protocol::OpenAiResponses, json!({
            "instructions":"Base","input":[{"role":"developer","content":"Guide"},{"role":"user","content":"Question"}],
        }));
        assert_eq!(responses["instructions"], "Base");
        assert_eq!(responses["input"][0]["content"], "Guide");
        assert_eq!(responses["input"][1], refract_codec::openai_responses::developer_message("Group note"));
        assert_eq!(responses["input"][2]["role"], "user");
        let string_input = inject(Protocol::OpenAiResponses, json!({"input":"Question"}));
        assert_eq!(string_input["input"][1], json!({"role":"user","content":"Question"}));
        let continuation = Bytes::from_static(br#"{"previous_response_id":"resp_1","input":"Question"}"#);
        assert_eq!(inject_system_prompt(&continuation, Protocol::OpenAiResponses, "Group note"), continuation);

        let anthropic = inject(Protocol::AnthropicMessages, json!({"system":[
            {"type":"text","text":"Identity","cache_control":{"type":"ephemeral"}},
        ]}));
        assert_eq!(anthropic["system"][0]["text"], "Identity");
        assert_eq!(anthropic["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(anthropic["system"][1]["text"], "\n\nGroup note");
        let gemini = inject(Protocol::GeminiGenAi, json!({"system_instruction":{"parts":[{"text":"Identity"}]}}));
        assert_eq!(gemini["system_instruction"]["parts"], json!([{"text":"Identity"},{"text":"\n\nGroup note"}]));
        assert!(gemini.get("systemInstruction").is_none());
    }

    #[test]
    fn standalone_web_tools_use_the_final_unit_price() {
        for (price, calls, total) in [(10_000_000, 1, 10_000_000), (10_000_000, 0, 0), (0, 1, 0)] {
            let cost = standalone_web_tool_charge(price, calls);
            assert_eq!(cost.total_nano_cny, total);
            assert_eq!(cost.web_search_nano_cny, total);
            assert_eq!(cost.web_search_calls, calls);
            assert_eq!(cost.input_nano_cny + cost.output_nano_cny, 0);
            assert_eq!((cost.group_multiplier_bps, cost.user_multiplier_bps), (10_000, 10_000));
        }
    }

    #[test]
    fn billing_uses_callers_tier_independently_of_upstream_fast() {
        use refract_ir::OpenAiServiceTier;
        let usage = NormalizedUsage { service_tier: Some("ultrafast".into()), ..Default::default() };
        assert_eq!(usage_for_customer_billing(&usage, None).service_tier, None);
        assert_eq!(usage_for_customer_billing(&usage, Some(OpenAiServiceTier::Priority)).service_tier.as_deref(), Some("priority"));
        assert_eq!(usage_for_customer_billing(&usage, Some(OpenAiServiceTier::Ultrafast)).service_tier.as_deref(), Some("ultrafast"));
        for (name, expected) in [("fast", OpenAiServiceTier::Priority), ("PRIORITY", OpenAiServiceTier::Priority), ("ultrafast", OpenAiServiceTier::Ultrafast)] {
            let fields = extract_request_fields(&json!({"model":"gpt-test", "service_tier":name}), None, None).unwrap();
            assert_eq!(fields.requested_tier, Some(expected));
        }
    }

    #[test]
    fn client_disconnect_is_request_attributed_and_does_not_degrade_channel() {
        let error = CanonicalError::new(ErrorKind::StreamInterrupted, 499, "client cancelled the response stream");
        assert!(!counts_for_upstream_availability(&error));
        assert_eq!(sanitize_user_error(499, Some("StreamInterrupted"), Some(&error.message)).0, "client_cancelled");
        assert_eq!(request_error_source(Some(Uuid::now_v7()), 499, Some("StreamInterrupted"), Some(&error.message)), "request");
    }

    #[test]
    fn long_transcript_fingerprint_preserves_existing_json_prefix_and_hash() {
        let input = json!({"role":"user","content":"测试🧪\n\"".repeat(2048)});
        let serialized = input.to_string();
        assert_eq!(json_transcript_prefix(&input), serialized.chars().take(240).collect::<String>());
        let mut streamed = Sha256::new();
        hash_json(&mut streamed, &input);
        assert_eq!(streamed.finalize(), Sha256::digest(serialized.as_bytes()));
    }

    #[tokio::test]
    async fn codex_turn_state_is_forwarded_only_to_its_origin_for_the_same_key() {
        let state = AppState::new_local("test-admin");
        let key = state.authenticate_api_key(crate::state::DEFAULT_LOCAL_DEV_KEY).await.unwrap();
        let mut response = Response::new(Body::empty());
        relay_turn_state(
            &mut response, &state, &key, "codex-original", Protocol::OpenAiResponses,
            Some("opaque-turn-state".to_owned()),
        ).await;
        assert_eq!(response.headers()[CODEX_TURN_STATE], "opaque-turn-state");

        let turn = resolve_turn_state(&state, &key, Some(response.headers())).await;
        let mut forwarded = Vec::new();
        forward_turn_state(&mut forwarded, turn.as_ref(), "codex-replacement");
        assert!(forwarded.is_empty());
        forward_turn_state(&mut forwarded, turn.as_ref(), "codex-original");
        assert_eq!(forwarded, vec![(CODEX_TURN_STATE.to_owned(), "opaque-turn-state".to_owned())]);

        let mut other = key;
        other.api_key_id = Uuid::now_v7();
        assert!(resolve_turn_state(&state, &other, Some(response.headers())).await.is_none());
    }

    #[test]
    fn request_rectifier_handles_signature_budget_and_cyber() {
        assert!(is_thinking_signature_error(
            "messages.1.content.0: Invalid `signature` in `thinking` block",
            &[]
        ));
        let sig_body = Bytes::from_static(
            br#"{"model":"claude-opus-4-6","messages":[{"role":"assistant","content":[{"type":"thinking","thinking":"..."},{"type":"text","text":"ok"}]}]}"#,
        );
        let rectified = rectify_thinking_signature_body(&sig_body).expect("should strip thinking");
        let parsed: Value = serde_json::from_slice(&rectified).unwrap();
        assert_eq!(parsed["messages"][0]["content"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["messages"][0]["content"][0]["type"], "text");

        assert!(is_thinking_budget_constraint_error(
            "thinking.budget_tokens: Input should be greater than or equal to 1024"
        ));
        let budget_body =
            Bytes::from_static(br#"{"model":"claude","max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":512}}"#);
        let rect_budget = rectify_thinking_budget_body(&budget_body).expect("should bump budget");
        let pb: Value = serde_json::from_slice(&rect_budget).unwrap();
        assert_eq!(pb["thinking"]["budget_tokens"], 32000);
        assert_eq!(pb["max_tokens"], 64000);

        assert!(detect_cyber_policy(Some("cyber_policy"), "blocked", &[]).is_some());
        assert!(detect_cyber_policy(None, "normal error", &[]).is_none());
        let text = "This content was flagged for possible cybersecurity risk. Apply for Daybreak access via https://provider.example.com.";
        let error = CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, text);
        assert!(detect_cyber_policy(None, text, &[]).is_some());
        assert!(detect_cyber_policy(Some("session_blocked_by_cyber_policy"), "blocked", &[]).is_some());
        assert!(detect_cyber_policy(None, "A routine cybersecurity discussion", &[]).is_none());
        assert!(!counts_for_upstream_availability(&error));
        assert!(!logged_failure_affects_availability(Some(Uuid::nil()), 502, Some("UpstreamUnavailable"), Some(text)));
        assert_eq!(request_log_error_kind(&error, false), "cyber_policy");
        let visible = upstream_client_error(&error);
        assert_eq!(visible.http_status, 403);
        assert!(!visible.message.contains("provider.example.com"));

        let compact_raw = Bytes::from_static(
            br#"{"model":"gpt-5.4","stream":true,"input":[{"type":"compaction_trigger"},{"role":"user","content":"hi"}]}"#,
        );
        let (norm, has_trig) = normalize_compaction_trigger_order(&compact_raw);
        assert!(has_trig);
        let v: Value = serde_json::from_slice(&norm).unwrap();
        assert_eq!(v["input"].as_array().unwrap().len(), 2);
        assert_eq!(v["input"][1]["type"], "compaction_trigger");

        let mut hdrs = axum::http::HeaderMap::new();
        hdrs.insert("x-codex-beta-features", "responses_websockets_v2".parse().unwrap());
        let fwd = extract_forwarded_upstream_headers(Some(&hdrs), true);
        let beta = fwd
            .iter()
            .find(|(k, _)| k == "x-codex-beta-features")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(beta.contains("responses_websockets_v2"));
        assert!(beta.contains("remote_compaction_v2"));
    }

    #[tokio::test]
    async fn gemini_error_schema_and_error_passthrough_rules() {
        let err = CanonicalError::new(ErrorKind::RateLimited, 429, "quota exceeded");
        let resp = error_to_http_response(&err, Protocol::GeminiGenAi);
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        let bytes = axum::body::to_bytes(resp.into_body(), 8192).await.unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["error"]["code"], 429);
        assert_eq!(val["error"]["status"], "RESOURCE_EXHAUSTED");

        let rules = vec![
            crate::state::ErrorPassthroughRule {
                id: "r1".into(),
                name: "all-match".into(),
                enabled: true,
                priority: 1,
                error_codes: vec![400],
                keywords: vec!["context".into(), "overflow".into()],
                match_mode: "all".into(),
                platforms: vec!["openai".into()],
                passthrough_code: false,
                response_code: Some(413),
                passthrough_body: false,
                custom_message: Some("too big".into()),
                skip_monitoring: true,
            },
            crate::state::ErrorPassthroughRule {
                id: "r2".into(),
                name: "raw-body".into(),
                enabled: true,
                priority: 5,
                error_codes: vec![429],
                keywords: vec!["quota".into()],
                match_mode: "any".into(),
                platforms: vec![],
                passthrough_code: true,
                response_code: None,
                passthrough_body: true,
                custom_message: None,
                skip_monitoring: false,
            },
        ];

        let e_ctx = CanonicalError::bad_request("context overflow detected");
        let rule = match_error_passthrough_rule(&e_ctx, "openai", None, &rules).expect("should match r1");
        let matched = error_to_http_response(&error_for_passthrough_rule(&e_ctx, rule), Protocol::OpenAiChat);
        assert_eq!(matched.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let mbytes = axum::body::to_bytes(matched.into_body(), 8192).await.unwrap();
        let mval: Value = serde_json::from_slice(&mbytes).unwrap();
        assert_eq!(mval["error"]["message"], "too big");

        let raw_up = r#"{"error":{"message":"upstream quota at https://fixture.invalid/v1","type":"insufficient_quota","internal":"private"}}"#;
        let err = refract_upstream::map_http_error(429, raw_up, Some(1400));
        let rule = match_error_passthrough_rule(&err, "anthropic", Some(raw_up), &rules).expect("should match r2");
        let matched2 = error_to_http_response(&error_for_passthrough_rule(&err, rule), Protocol::OpenAiChat);
        assert_eq!(matched2.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(matched2.headers()[header::RETRY_AFTER], "2");
        let m2bytes = axum::body::to_bytes(matched2.into_body(), 8192).await.unwrap();
        let m2val: Value = serde_json::from_slice(&m2bytes).unwrap();
        assert_eq!(m2val["error"]["type"], "insufficient_quota");
        assert_eq!(m2val["error"]["message"], "upstream quota at [upstream-url-redacted]");
        assert!(m2val["error"].get("internal").is_none());
    }

    #[tokio::test]
    async fn upstream_errors_keep_client_fields_and_hide_account_details() {
        let rejected = refract_upstream::map_http_error(400,
            r#"{"error":{"message":"Unsupported value: 'none' is not supported with this model","type":"invalid_request_error","code":"unsupported_value","param":"reasoning.effort"}}"#, None);
        let visible = upstream_client_error(&rejected);
        let response = error_to_http_response(&visible, Protocol::OpenAiResponses);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 8192).await.unwrap();
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(error["error"]["param"], "reasoning.effort");
        assert_eq!(error["error"]["code"], "unsupported_value");
        assert!(!upstream_model_unsupported(&rejected));
        assert!(!counts_for_upstream_availability(&rejected));

        for (status, expected, code) in [
            (401, 502, "upstream_account_unavailable"),
            (402, 502, "upstream_account_unavailable"),
            (403, 502, "upstream_account_unavailable"),
            (429, 429, "rate_limit_exceeded"),
            (500, 502, "upstream_unavailable"),
            (529, 503, "server_is_overloaded"),
            (504, 504, "upstream_timeout"),
        ] {
            let raw = refract_upstream::map_http_error(status, "private origin details", Some(1200));
            let visible = upstream_client_error(&raw);
            assert_eq!(visible.http_status, expected);
            assert_eq!(visible.upstream_code.as_deref(), Some(code));
            assert!(!visible.message.contains("private"));
            assert_eq!(visible.retry_after_ms, (status == 429).then_some(1200));
        }

        let native = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\r\n\r\n",
            "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_1\",\"error\":{\"message\":\"private details\",\"code\":\"server_is_overloaded\",\"other\":\"private\"}}}\n\n",
        );
        let fragments = futures_util::stream::iter(native.as_bytes().chunks(5).map(|fragment| Ok(Bytes::copy_from_slice(fragment))));
        let frames: Vec<_> = sanitize_chat_stream(fragments, Protocol::OpenAiResponses, false, None).collect().await;
        assert_eq!(frames.len(), 2);
        assert!(native.as_bytes().starts_with(frames[0].as_ref().unwrap()));
        let failure = std::str::from_utf8(frames[1].as_ref().unwrap()).unwrap();
        assert!(failure.contains("server_is_overloaded") && failure.contains("resp_1"));
        assert!(!failure.contains("private"));
    }

    #[tokio::test]
    async fn html_errors_are_filtered_from_direct_passthrough_and_streaming_replies() {
        let wrapped = refract_upstream::map_http_error(400, r#"{"error":{"message":"proxy said: <HtMl><body>private origin</body></html>","type":"invalid_request_error"}}"#, None);
        let page = CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "HTTP 503: <!DOCTYPE html><title>private origin</title>");
        for error in [upstream_client_error(&wrapped), sanitized_upstream_error(&wrapped), page] {
            let status = error.http_status;
            let response = error_to_http_response(&error, Protocol::OpenAiChat);
            assert_eq!(response.status().as_u16(), status);
            let body = axum::body::to_bytes(response.into_body(), 8192).await.unwrap();
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"]["message"], HTML_ERROR_MESSAGE);
        }
        let stream = sanitize_sse_failure(Bytes::from_static(
            b"event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"prefix &lt;html&gt;private origin&lt;/html&gt;\"}}\n\n",
        ), Protocol::OpenAiChat);
        assert!(std::str::from_utf8(&stream).unwrap().contains(HTML_ERROR_MESSAGE));
        assert!(!std::str::from_utf8(&stream).unwrap().contains("private origin"));
        assert!(!contains_html_error("max_tokens must be < 4096"));
    }

    #[tokio::test]
    async fn upstream_error_policy_handles_pool_mode_and_ordinary_account_state() {
        let state = AppState::new_local("adm");
        let mk_acc = |id: &str, pool_mode: bool| crate::state::AccountAdminRecord {
            id: id.to_string(),
            group_id: "g1".to_string(),
            group_ids: vec!["g1".to_string()],
            name: id.to_string(),
            note: String::new(),
            platform: "openai".to_string(),
            account_type: "api_key".to_string(),
            extra_meta: std::collections::BTreeMap::new(),
            role: refract_router::AccountRole::Primary,
            priority: 10,
            weight: 100,
            concurrency_limit: None,
            responses_websocket: false,
            credential_kind: "api_key".to_string(),
            balance_probe: None,
            auth_error: None,
            last_balance: None,
            probe_results: std::collections::BTreeMap::new(),
            protocol_probe_models: std::collections::BTreeMap::new(),
            model_protocol_checks: std::collections::BTreeMap::new(),
            model_protocol_modes: std::collections::BTreeMap::new(),
            cost_multiplier_bps: 10000,
            declared_multiplier_bps: None,
            model_cost_multipliers_bps: std::collections::BTreeMap::new(),
            web_tool_costs: Default::default(),
            allowed_models: vec![],
            upstream_models: vec![],
            model_mapping: std::collections::BTreeMap::new(),
            proxy_id: None,
            admin_managed_proxy: false,
            oauth_quota: None,
            enabled: true,
            owner_tenant_id: None,
            member_tenant_ids: Vec::new(),
            fingerprint_monitor: None,
            pool_mode,
            pool_mode_retry_count: 3,
            pool_mode_retry_status_codes: vec![401, 403, 429],
            temp_unschedulable_enabled: true,
            temp_unschedulable_rules: vec![crate::state::TempUnschedulableRule {
                error_code: 502,
                keywords: vec!["bad_gateway_kw".into()],
                duration_minutes: 15,
                description: "custom 502 rule".into(),
            }],
            temp_unschedulable_until: None,
            temp_unschedulable_reason: None,
            rate_limit_reset_at: None,
            overload_until: None,
            model_rate_limits: std::collections::BTreeMap::new(),
            auto_pause_5h_threshold: None,
            auto_pause_7d_threshold: None,
            compact_model_mapping: std::collections::BTreeMap::new(),
            intercept_warmup: false,
            blocked_betas: vec![],
            last_balance_checked_at: None,
            last_balance_error: None,
            balance_alert_cycle: Default::default(),
            openai_403_strikes: vec![],

            runtime: crate::state::AccountRuntimeDto {
                endpoint: refract_ir::ProtocolEndpointConfig::new("https://api.example.com"),
                capabilities: refract_ir::CapabilityFlags::default(),
                proxy: refract_upstream::AccountProxyConfig::Direct,
                profile: refract_upstream::ProfileKind::Generic,
            device: None,
        },
        };
        {
            let mut guard = state.records.write().await;
            guard.accounts.insert("acc_std".into(), mk_acc("acc_std", false));
            guard.accounts.insert("acc_pool".into(), mk_acc("acc_pool", true));
            let mut self_account = mk_acc("acc_self", false);
            self_account.owner_tenant_id = Some(Uuid::now_v7());
            self_account.credential_kind = "oauth:ChatGptCodex".to_string();
            let mut backup = self_account.clone();
            backup.id = "self_backup".into();
            backup.role = refract_router::AccountRole::Backup;
            let eligible = [self_account.clone(), backup];
            let ranked = sort_self_accounts(&state, eligible.into_iter()
                .map(|account| (account, Protocol::OpenAiImage, ExecutionPath::FastPath)).collect(),
                Some("self_backup"), &mut SelfRouteTrace::default());
            assert_eq!(ranked[0].0.id, "self_backup");
            guard.accounts.insert("acc_self".into(), self_account);
        }

        let cloudflare = refract_upstream::map_http_error(403, "error code: 1010", None);
        assert!(!handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &cloudflare).await.0);

        let overload = refract_upstream::map_http_error(529, "Provider overloaded", None);
        let generic_failure = refract_upstream::map_http_error(502, "Bad Gateway", None);
        let unavailable = refract_upstream::map_http_error(503, "Service temporarily unavailable", None);
        assert!(should_fail_over(&unavailable));
        let throttled = refract_upstream::map_http_error(429, "Rate limited", Some(30_000));
        let unauthorized = refract_upstream::map_http_error(401, "Invalid API key", None);
        let forbidden = refract_upstream::map_http_error(403, "Upstream access denied", None);
        let model_rejected = refract_upstream::map_http_error(404,
            r#"{"error":{"code":"model_not_found","message":"Unsupported model"}}"#, None);
        let effort_rejected = refract_upstream::map_http_error(400,
            r#"{"error":{"code":"unsupported_value","message":"Unsupported value: 'none' is not supported with the 'gpt-6.3-astra' model. Supported values are: 'low', 'medium', 'high', 'xhigh', and 'max'."}}"#, None);
        assert!(!handle_upstream_account_failure(&state, "acc_std", "gpt-6.3-astra", &effort_rejected).await.0);
        assert!(self_account_available(&state.records.read().await.accounts["acc_std"], "gpt-6.3-astra", Utc::now()));
        assert_eq!(classify_channel_error(400, None, Some(&effort_rejected.message)), "invalid_request");
        assert_eq!(request_log_error_kind(&effort_rejected, false), "BadRequest");
        assert!(!counts_for_upstream_availability(&effort_rejected));
        let context_error = CanonicalError::bad_request("Input is too long for the model's token context limit");
        for _ in 0..6 {
            for error in [&overload, &generic_failure, &unavailable, &throttled, &unauthorized, &forbidden, &model_rejected, &context_error] {
                assert!(!handle_upstream_account_failure(&state, "acc_pool", "gpt-4o", error).await.0);
            }
        }
        assert!(record_stream_account_outcome(&state, "acc_pool", "gpt-4o", Some(&overload), 12, None).await);
        {
            let guard = state.records.read().await;
            let pool = &guard.accounts["acc_pool"];
            assert!(self_account_available(pool, "gpt-4o", Utc::now()));
            assert!(pool.openai_403_strikes.is_empty());
            assert!(!guard.channel_stats.contains_key("acc_pool"));
            assert!(guard.accounts["acc_std"].openai_403_strikes.is_empty());
        }
        assert!(!handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &generic_failure).await.0);
        assert!(should_fail_over(&generic_failure));
        let now = Utc::now();
        assert!(handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &overload).await.0);
        assert!(handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &throttled).await.0);
        assert!(handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &model_rejected).await.0);
        {
            let guard = state.records.read().await;
            let account = &guard.accounts["acc_std"];
            assert!(account.overload_until.unwrap() >= now + chrono::Duration::minutes(10));
            assert!(account.rate_limit_reset_at.unwrap() >= now + chrono::Duration::seconds(30));
            assert!(account.model_rate_limits["gpt-4o"] >= now + chrono::Duration::minutes(30));
        }
        let billing = CanonicalError::new(ErrorKind::UpstreamUnavailable, 402, "Payment required");
        assert!(handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &billing).await.0);
        {
            let guard = state.records.read().await;
            let account = &guard.accounts["acc_std"];
            assert!(account.auth_error.is_none());
            assert!(account.temp_unschedulable_until.unwrap() >= now + chrono::Duration::minutes(10));
            assert!(account.temp_unschedulable_reason.as_deref().unwrap().contains("HTTP 402"));
        }
        assert!(!handle_upstream_account_failure(&state, "acc_pool", "gpt-4o", &billing).await.0);

        for _ in 0..3 {
            assert!(handle_upstream_account_failure(&state, "acc_std", "gpt-4o", &forbidden).await.0);
        }
        assert!(state.records.read().await.accounts["acc_std"].auth_error.is_some());
        assert!(handle_upstream_account_failure(&state, "acc_self", "gpt-4o", &unauthorized).await.0);
        assert!(state.records.read().await.accounts["acc_self"].auth_error.is_some());

        let explicit = CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, "upstream bad_gateway_kw");
        assert!(handle_upstream_account_failure(&state, "acc_pool", "gpt-4o", &explicit).await.0);
        assert_eq!(state.records.read().await.accounts["acc_pool"].temp_unschedulable_reason.as_deref(), Some("custom 502 rule"));
        assert!(counts_for_upstream_availability(&unauthorized));
        assert!(!counts_for_upstream_availability(&context_error));
        assert!(!counts_for_upstream_availability(&model_rejected));
        let account_id = Some(Uuid::now_v7());
        for (account, status, kind, source, counted) in [
            (account_id, 401, Some(UPSTREAM_ACCOUNT_ERROR_KIND), "upstream", true),
            (account_id, 529, Some(POOL_OVERLOAD_KIND), "upstream", false),
            (account_id, 502, None, "upstream", true),
            (None, 401, None, "request", false),
            (None, 503, None, "gateway", false),
        ] {
            assert_eq!(request_error_source(account, status, kind, None), source);
            assert_eq!(logged_failure_affects_availability(account, status, kind, None), counted);
        }
    }

    #[test]
    fn extracts_reference_image_count_across_formats() {
        let single_json = Bytes::from_static(br#"{"model":"gpt-image-1","image":"data:image/png;base64,AAA"}"#);
        assert_eq!(extract_reference_image_count(&single_json, None), 1);

        let multi_json = Bytes::from_static(
            br#"{"model":"gpt-image-1","image":["https://a/1.png","https://a/2.png","https://a/3.png"]}"#,
        );
        assert_eq!(extract_reference_image_count(&multi_json, None), 3);

        let multipart = Bytes::from_static(
            b"--BOUND\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-image-1\r\n--BOUND\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"1.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--BOUND\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"2.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA2\r\n--BOUND--\r\n",
        );
        assert_eq!(
            extract_reference_image_count(&multipart, Some("multipart/form-data; boundary=BOUND")),
            2
        );

        let gemini = Bytes::from_static(
            br#"{"contents":[{"role":"user","parts":[{"text":"edit"},{"inlineData":{"mimeType":"image/png","data":"AA"}},{"inlineData":{"mimeType":"image/jpeg","data":"BB"}}]}]}"#,
        );
        assert_eq!(extract_reference_image_count(&gemini, None), 2);

        let responses = Bytes::from_static(
            br#"{"model":"gpt-5.4","input":[{"role":"user","content":[{"type":"input_text","text":"combine"},{"type":"input_image","image_url":"data:image/png;base64,AA"},{"type":"input_image","image_url":"data:image/png;base64,BB"}]}]}"#,
        );
        assert_eq!(extract_reference_image_count(&responses, None), 2);
    }
}
    #[test]
    fn chat_affinity_tracks_the_first_user_turn_and_explicit_client_headers() {
        let first = json!({"user":"shared", "messages":[
            {"role":"developer","content":"Always be concise"},
            {"role":"user","content":"Conversation one"}
        ]});
        let mut later = first.clone();
        later["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":"Okay"}),
            json!({"role":"user","content":"Follow-up"}),
        ]);
        let model = "gpt-6.3-astra";
        let signal = sticky_signal(None, Some(&first), model, None);
        assert_eq!(signal, sticky_signal(None, Some(&later), model, None));
        later["messages"][1]["content"] = json!("Conversation two");
        assert_ne!(signal, sticky_signal(None, Some(&later), model, None));
        let mut headers = HeaderMap::new();
        headers.insert("x-opencode-session", "stable-session".parse().unwrap());
        assert_eq!(sticky_signal(Some(&headers), Some(&later), model, None).as_deref(), Some("hdr:stable-session"));
    }
