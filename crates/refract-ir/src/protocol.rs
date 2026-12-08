use serde::{Deserialize, Serialize};

/// Supported wire protocols for ingress and upstream endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenAiChat,
    OpenAiResponses,
    AnthropicMessages,
    GeminiGenAi,
    OpenAiImage,
    GeminiImage,
}

impl Protocol {
    /// Returns true if this protocol carries image generation/editing payloads.
    pub fn is_image(self) -> bool {
        matches!(self, Self::OpenAiImage | Self::GeminiImage)
    }

    /// Returns true if this protocol natively supports SSE streaming responses.
    pub fn supports_streaming(self) -> bool {
        matches!(
            self,
            Self::OpenAiChat | Self::OpenAiResponses | Self::AnthropicMessages | Self::GeminiGenAi
        )
    }
}

/// High-level operation class of a normalized request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Chat,
    ImageGeneration,
    ImageEdit,
}

/// Execution mode selected between Layer 1 (Codec) and Layer 4 (Upstream).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionPath {
    /// Ingress and upstream protocols match and no cross-protocol rewrite is needed.
    FastPath,
    /// Requires full Canonical IR decoding/encoding or explicit capability degradation.
    IrPath,
}

impl ExecutionPath {
    /// Chooses zero-copy pass-through when ingress and upstream share the same protocol
    /// and caller does not force IR rewriting.
    pub fn decide(ingress: Protocol, upstream: Protocol, force_ir: bool) -> Self {
        if !force_ir && ingress == upstream {
            Self::FastPath
        } else {
            Self::IrPath
        }
    }
}
