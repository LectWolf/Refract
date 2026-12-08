use refract_ir::{CanonicalError, CanonicalRequest, CapabilityFlags, ErrorKind, Protocol};

use crate::{
    DecodeContext, EncodedRequest, ImageCodec, InboundCodec, OutboundCodec, PassthroughTap,
    anthropic::{AnthropicCodec, AnthropicTap},
    gemini::{GeminiCodec, GeminiTap},
    image::{GeminiImageCodec, OpenAiImageCodec},
    openai_chat::{OpenAiChatCodec, OpenAiChatTap},
    openai_responses::{OpenAiResponsesCodec, OpenAiResponsesTap},
};

/// Returns the inbound codec for a client text/chat wire protocol.
pub fn inbound_codec(protocol: Protocol) -> Result<Box<dyn InboundCodec>, CanonicalError> {
    match protocol {
        Protocol::OpenAiChat => Ok(Box::new(OpenAiChatCodec)),
        Protocol::OpenAiResponses => Ok(Box::new(OpenAiResponsesCodec)),
        Protocol::AnthropicMessages => Ok(Box::new(AnthropicCodec)),
        Protocol::GeminiGenAi => Ok(Box::new(GeminiCodec)),
        Protocol::OpenAiImage | Protocol::GeminiImage => Err(CanonicalError::new(
            ErrorKind::BadRequest,
            400,
            format!("protocol {protocol:?} is an image protocol; use image_codec()"),
        )),
    }
}

/// Returns the outbound codec for an upstream text/chat wire protocol.
pub fn outbound_codec(protocol: Protocol) -> Result<Box<dyn OutboundCodec>, CanonicalError> {
    match protocol {
        Protocol::OpenAiChat => Ok(Box::new(OpenAiChatCodec)),
        Protocol::OpenAiResponses => Ok(Box::new(OpenAiResponsesCodec)),
        Protocol::AnthropicMessages => Ok(Box::new(AnthropicCodec)),
        Protocol::GeminiGenAi => Ok(Box::new(GeminiCodec)),
        Protocol::OpenAiImage | Protocol::GeminiImage => Err(CanonicalError::new(
            ErrorKind::BadRequest,
            400,
            format!("protocol {protocol:?} is an image protocol; use image_codec()"),
        )),
    }
}

/// Returns the bidirectional image generation/editing codec for `protocol`.
pub fn image_codec(protocol: Protocol) -> Result<Box<dyn ImageCodec>, CanonicalError> {
    match protocol {
        Protocol::OpenAiImage => Ok(Box::new(OpenAiImageCodec)),
        Protocol::GeminiImage => Ok(Box::new(GeminiImageCodec)),
        _ => Err(CanonicalError::new(
            ErrorKind::BadRequest,
            400,
            format!("protocol {protocol:?} is not an image protocol"),
        )),
    }
}

/// Returns a zero-copy Fast-Path pass-through tap for `protocol`.
pub fn passthrough_tap(protocol: Protocol) -> Result<Box<dyn PassthroughTap>, CanonicalError> {
    match protocol {
        Protocol::OpenAiChat => Ok(Box::new(OpenAiChatTap::default())),
        Protocol::OpenAiResponses => Ok(Box::new(OpenAiResponsesTap::default())),
        Protocol::AnthropicMessages => Ok(Box::new(AnthropicTap::default())),
        Protocol::GeminiGenAi => Ok(Box::new(GeminiTap::default())),
        Protocol::OpenAiImage | Protocol::GeminiImage => Err(CanonicalError::new(
            ErrorKind::BadRequest,
            400,
            format!("image protocol {protocol:?} does not use SSE passthrough tap"),
        )),
    }
}

/// Translates an ingress wire request into CanonicalRequest and an upstream wire EncodedRequest.
pub fn translate_request(
    ingress: Protocol,
    upstream: Protocol,
    raw: &[u8],
    ctx: &DecodeContext,
    caps: &CapabilityFlags,
) -> Result<(CanonicalRequest, EncodedRequest), CanonicalError> {
    let inbound = inbound_codec(ingress)?;
    let outbound = outbound_codec(upstream)?;
    let ir = inbound.decode_request(raw, ctx)?;
    let encoded = outbound.encode_request(&ir, caps)?;
    Ok((ir, encoded))
}
