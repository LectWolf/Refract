use serde::{Deserialize, Serialize};

/// Explicit capability flags declared by an upstream model/channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapabilityFlags {
    pub streaming: bool,
    pub thinking: bool,
    pub thinking_signature: bool,
    pub tool_calling: bool,
    pub parallel_tool_calls: bool,
    pub strict_tool_schema: bool,
    pub vision: bool,
    pub document_pdf: bool,
    pub prompt_cache_breakpoints: bool,
    pub prompt_cache_key: bool,
    pub json_schema_output: bool,
    pub image_generation: bool,
}

/// Strategy when an ingress request uses parameters unsupported by the target upstream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DegradePolicy {
    /// Reject with 400 CapabilityUnsupported instead of silently changing semantics.
    Strict,
    /// Adapt/sanitize into compatible shape and emit a DegradeWarning.
    #[default]
    Degrade,
    /// Strip incompatible fields and emit a DegradeWarning.
    Strip,
}

/// Strategy for cross-protocol handling of historical reasoning/thinking blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningRoundtripPolicy {
    /// Keep opaque signatures/encrypted payloads only when origin matches target protocol.
    #[default]
    PreserveSameOriginOnly,
    /// Downgrade cross-protocol reasoning text into tagged plain text.
    DowngradeToText,
    /// Drop incompatible cross-protocol historical reasoning blocks.
    Drop,
}

/// Non-fatal transformation notice surfaced to wire inspector and audit logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DegradeWarning {
    pub code: String,
    pub field: String,
    pub message: String,
}

impl DegradeWarning {
    pub fn new(
        code: impl Into<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            field: field.into(),
            message: message.into(),
        }
    }
}
