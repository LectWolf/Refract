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

#[derive(Debug)]
pub struct UpstreamErrorFields {
    pub message: Option<String>,
    pub code: Option<String>,
    pub error_type: Option<String>,
    pub param: Option<String>,
}

pub fn upstream_error_fields(value: &Value) -> Option<UpstreamErrorFields> {
    let error = value.get("error").or_else(|| (value["type"] == "error").then_some(value))?;
    if let Some(message) = error.as_str().map(str::trim).filter(|message| !message.is_empty()) {
        return Some(UpstreamErrorFields { message: Some(message.to_owned()), code: None, error_type: None, param: None });
    }
    let fields = error.as_object()?;
    Some(UpstreamErrorFields {
        message: fields.get("message").or_else(|| fields.get("msg")).and_then(Value::as_str).map(str::to_owned),
        code: fields.get("code").and_then(|value| {
            value.as_str().map(str::to_owned).or_else(|| value.as_number().map(ToString::to_string))
        }),
        error_type: fields.get("type").and_then(Value::as_str).filter(|value| *value != "error").map(str::to_owned),
        param: fields.get("param").and_then(Value::as_str).map(str::to_owned),
    })
}

pub fn is_context_limit_error(message: &str, code: Option<&str>) -> bool {
    let message = message.to_ascii_lowercase();
    code.is_some_and(|code| code.eq_ignore_ascii_case("context_length_exceeded"))
        || [
            "input is too long", "token context limit", "exceeds the model's", "context length",
            "context_length", "context window", "maximum context", "maximum prompt length",
            "prompt is too long", "too many tokens",
        ].iter().any(|phrase| message.contains(phrase))
}

/// Parses an upstream JSON `{"error": {...}}` or non-standard gateway error payload if present.
pub fn parse_json_error_payload(val: &Value) -> Option<CanonicalError> {
    if let Some(UpstreamErrorFields { message, code, error_type: err_type, param }) = upstream_error_fields(val) {
        let message = message.unwrap_or_else(|| "upstream error".to_string());
        let msg_l = message.to_ascii_lowercase();
        let code_l = code.as_deref().unwrap_or("").to_ascii_lowercase();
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
            | (_, "context_length_exceeded" | "string_above_max_length" | "content_policy_violation" | "model_not_found" | "invalid_request_error" | "unsupported_value", _) => {
                ErrorKind::BadRequest
            }
            _ if is_context_limit_error(&message, code.as_deref()) => ErrorKind::BadRequest,
            _ => ErrorKind::UpstreamUnavailable,
        };

        let status = match kind {
            ErrorKind::BadRequest => 400,
            ErrorKind::UpstreamAuthExpired => 401,
            ErrorKind::RateLimited => 429,
            _ => 502,
        };

        return Some(
            CanonicalError::new(kind, status, message).with_upstream_meta(code, err_type, None).with_upstream_param(param),
        );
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
