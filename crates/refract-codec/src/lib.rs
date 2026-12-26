pub mod anthropic;
pub(crate) mod common;
pub use common::{UpstreamErrorFields, is_context_limit_error, parse_json_error_payload, upstream_error_fields};
pub mod gemini;
pub mod image;
pub mod openai_chat;
pub mod openai_responses;
pub use common::fold_instruction_turns;
pub mod registry;
pub mod schema;
pub mod sse;

use bytes::Bytes;
use refract_ir::{
    CanonicalError, CanonicalImageRequest, CanonicalImageResponse, CanonicalRequest,
    CanonicalResponse, CapabilityFlags, DegradePolicy, DegradeWarning, IrStreamEvent,
    NormalizedUsage, Protocol, ReasoningRoundtripPolicy, StopReason,
};

/// Context supplied when decoding an inbound wire request into CanonicalRequest.
#[derive(Debug, Clone)]
pub struct DecodeContext {
    pub request_model_override: Option<String>,
    pub default_degrade_policy: DegradePolicy,
    pub default_reasoning_roundtrip: ReasoningRoundtripPolicy,
}

impl Default for DecodeContext {
    fn default() -> Self {
        Self {
            request_model_override: None,
            default_degrade_policy: DegradePolicy::Degrade,
            default_reasoning_roundtrip: ReasoningRoundtripPolicy::PreserveSameOriginOnly,
        }
    }
}

/// Outbound wire payload plus any explicit degradation warnings produced during encoding.
#[derive(Debug, Clone)]
pub struct EncodedRequest {
    pub body: Bytes,
    pub path_suffix: Option<String>,
    pub extra_headers: Vec<(String, String)>,
    pub warnings: Vec<DegradeWarning>,
}

/// Summary extracted by a zero-copy Fast-Path pass-through tap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TapSummary {
    pub usage: NormalizedUsage,
    pub stop_reason: Option<StopReason>,
    pub error: Option<CanonicalError>,
    pub model: Option<String>,
    pub response_id: Option<String>,
}

/// Incremental decoder turning upstream response/SSE chunks into normalized IR stream events.
pub trait StreamDecoder: Send {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<IrStreamEvent>, CanonicalError>;
    fn finish(&mut self) -> Result<Vec<IrStreamEvent>, CanonicalError>;
}

/// Incremental encoder turning normalized IR stream events into client wire SSE bytes.
pub trait StreamEncoder: Send {
    fn encode_event(&mut self, event: &IrStreamEvent) -> Result<Bytes, CanonicalError>;
    fn finish(&mut self) -> Result<Bytes, CanonicalError>;
}

/// Layer 1 ingress codec: decodes client requests and encodes responses back to the client dialect.
pub trait InboundCodec: Send + Sync {
    fn protocol(&self) -> Protocol;
    fn decode_request(
        &self,
        raw: &[u8],
        ctx: &DecodeContext,
    ) -> Result<CanonicalRequest, CanonicalError>;
    fn encode_response(&self, resp: &CanonicalResponse) -> Result<Bytes, CanonicalError>;
    fn new_stream_encoder(&self) -> Box<dyn StreamEncoder>;
}

/// Layer 4 outbound codec: encodes CanonicalRequest for a target upstream and decodes its output.
pub trait OutboundCodec: Send + Sync {
    fn protocol(&self) -> Protocol;
    fn encode_request(
        &self,
        req: &CanonicalRequest,
        caps: &CapabilityFlags,
    ) -> Result<EncodedRequest, CanonicalError>;
    fn decode_response(&self, raw: &[u8]) -> Result<CanonicalResponse, CanonicalError>;
    fn new_stream_decoder(&self) -> Box<dyn StreamDecoder>;
}

/// Bidirectional codec for image generation and image edit protocols (e.g. GPT Image, Gemini Image).
pub trait ImageCodec: Send + Sync {
    fn protocol(&self) -> Protocol;
    fn decode_image_request(&self, raw: &[u8]) -> Result<CanonicalImageRequest, CanonicalError>;
    fn encode_image_request(
        &self,
        req: &CanonicalImageRequest,
    ) -> Result<EncodedRequest, CanonicalError>;
    fn decode_image_response(&self, raw: &[u8]) -> Result<CanonicalImageResponse, CanonicalError>;
    fn encode_image_response(&self, resp: &CanonicalImageResponse) -> Result<Bytes, CanonicalError>;
}

/// Side-channel observer for zero-copy same-protocol Fast-Path streaming.
pub trait PassthroughTap: Send {
    fn on_chunk(&mut self, chunk: &[u8]);
    fn has_stop_reason(&self) -> bool;
    fn finish(self: Box<Self>) -> TapSummary;
}
