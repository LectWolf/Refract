use bytes::Bytes;
use refract_ir::{
    CanonicalError, ErrorKind, MediaSource, ReasoningBlock, ReasoningRoundtripPolicy,
    ResponseFormat, Protocol,
};
use serde::Serialize;
use serde_json::Value;

/// Parses a `data:<media_type>;base64,<data>` URI or falls back to `MediaSource::Url`.
pub(crate) fn parse_image_url_source(url: &str) -> MediaSource {
    if let Some(rest) = url.strip_prefix("data:")
        && let Some((meta, data)) = rest.split_once(',')
        && let Some(media_type) = meta.strip_suffix(";base64")
        && !media_type.is_empty()
    {
        return MediaSource::Base64 {
            media_type: media_type.to_string(),
            data: data.to_string(),
        };
    }
    MediaSource::Url {
        url: url.to_string(),
    }
}

/// Converts a `MediaSource` back into a `data:...;base64,...` URI or URL string.
pub(crate) fn media_source_to_url(source: &MediaSource) -> Option<String> {
    match source {
        MediaSource::Url { url } => Some(url.clone()),
        MediaSource::Base64 { media_type, data } => {
            Some(format!("data:{media_type};base64,{data}"))
        }
        MediaSource::FileId { .. } => None,
    }
}

/// Serializes any JSON-compatible value into `Bytes` with `CanonicalError::codec` mapping.
pub(crate) fn to_json_bytes<T: Serialize>(value: &T) -> Result<Bytes, CanonicalError> {
    serde_json::to_vec(value)
        .map(Bytes::from)
        .map_err(|e| CanonicalError::codec(format!("JSON serialization failed: {e}")))
}

/// Parses an upstream JSON `{"error": {...}}` or non-standard gateway error payload if present.
pub(crate) fn parse_json_error_payload(val: &Value) -> Option<CanonicalError> {
    if let Some(err_val) = val.get("error") {
        if let Some(err_str) = err_val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                err_str.to_string(),
            ));
        }
        if let Some(err_obj) = err_val.as_object() {
            let message = err_obj
                .get("message")
                .or_else(|| err_obj.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("upstream error")
                .to_string();
            let err_type = err_obj
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_string);
            let code = err_obj
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    err_obj
                        .get("code")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string())
                });

            let msg_l = message.to_ascii_lowercase();
            let code_l = code.as_deref().unwrap_or("").to_ascii_lowercase();
            let is_context_or_client_msg = msg_l.contains("input is too long")
                || msg_l.contains("token context limit")
                || msg_l.contains("exceeds the model's")
                || msg_l.contains("context length")
                || msg_l.contains("context_length")
                || msg_l.contains("context window")
                || msg_l.contains("maximum context")
                || msg_l.contains("maximum prompt length")
                || msg_l.contains("prompt is too long")
                || msg_l.contains("too many tokens");
            let kind = match (err_type.as_deref(), code_l.as_str(), msg_l.as_str()) {
                (Some("rate_limit_error"), _, _) | (_, "rate_limit_exceeded", _) => {
                    ErrorKind::RateLimited
                }
                (Some("authentication_error"), _, _) | (_, "invalid_api_key", _) => {
                    ErrorKind::UpstreamAuthExpired
                }
                (Some("overloaded_error"), _, _) => ErrorKind::UpstreamUnavailable,
                (Some("api_error"), _, m) if m.contains("unavailable") => {
                    ErrorKind::UpstreamUnavailable
                }
                (Some("invalid_request_error"), _, _)
                | (_, "context_length_exceeded" | "string_above_max_length" | "content_policy_violation" | "model_not_found" | "invalid_request_error", _) => {
                    ErrorKind::BadRequest
                }
                _ if is_context_or_client_msg => ErrorKind::BadRequest,
                _ => ErrorKind::UpstreamUnavailable,
            };

            let status = match kind {
                ErrorKind::BadRequest => 400,
                ErrorKind::UpstreamAuthExpired => 401,
                ErrorKind::RateLimited => 429,
                _ => 502,
            };

            return Some(
                CanonicalError::new(kind, status, message).with_upstream_meta(code, err_type, None),
            );
        }
    }

    let has_standard_payload = val.get("choices").is_some()
        || val.get("output").is_some()
        || val.get("candidates").is_some()
        || val.get("data").is_some()
        || val.get("content").is_some();
    if !has_standard_payload {
        let top_msg = val
            .get("msg")
            .or_else(|| val.get("message"))
            .or_else(|| val.get("detail"))
            .or_else(|| val.get("error_msg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let nonzero_code = val.get("code").is_some_and(|c| match c {
            Value::Number(n) => n.as_i64() != Some(0) && n.as_i64() != Some(200),
            Value::String(s) => {
                let low = s.trim().to_ascii_lowercase();
                !low.is_empty() && low != "0" && low != "200" && low != "ok" && low != "success"
            }
            _ => false,
        });
        let err_status = val
            .get("status")
            .and_then(Value::as_i64)
            .is_some_and(|s| s >= 400);
        let is_err_type = val
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "error");
        if let Some(msg) = top_msg
            && (nonzero_code || err_status || is_err_type || val.get("id").is_none())
        {
            return Some(CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                msg.to_string(),
            ));
        }
    }

    None
}

/// Resolves how a historical `ReasoningBlock` should be represented when targeting `target` protocol.
pub(crate) enum ReasoningProjection<'a> {
    SameOrigin(&'a ReasoningBlock),
    TextFallback(&'a str),
    Skip,
}

pub(crate) fn project_reasoning<'a>(
    block: &'a ReasoningBlock,
    target: Protocol,
    policy: ReasoningRoundtripPolicy,
) -> ReasoningProjection<'a> {
    if block.origin == target {
        return ReasoningProjection::SameOrigin(block);
    }
    match policy {
        ReasoningRoundtripPolicy::PreserveSameOriginOnly | ReasoningRoundtripPolicy::Drop => {
            ReasoningProjection::Skip
        }
        ReasoningRoundtripPolicy::DowngradeToText => match block.text.as_deref() {
            Some(t) if !t.is_empty() => ReasoningProjection::TextFallback(t),
            _ => ReasoningProjection::Skip,
        },
    }
}

/// Encodes `ResponseFormat` into OpenAI `text.format` / `response_format` JSON shape.
pub(crate) fn encode_openai_response_format(fmt: &ResponseFormat) -> Value {
    match fmt {
        ResponseFormat::Text => serde_json::json!({ "type": "text" }),
        ResponseFormat::JsonObject => serde_json::json!({ "type": "json_object" }),
        ResponseFormat::JsonSchema {
            name,
            schema,
            strict,
        } => serde_json::json!({
            "type": "json_schema",
            "json_schema": {
                "name": name,
                "schema": schema,
                "strict": strict.unwrap_or(true),
            }
        }),
    }
}
