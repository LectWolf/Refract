use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    capability::{DegradePolicy, ReasoningRoundtripPolicy},
    protocol::Protocol,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheTtl {
    Ephemeral5m,
    Ephemeral1h,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheHint {
    pub ttl: Option<CacheTtl>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    pub prompt_cache_key: Option<String>,
    pub cached_content_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemBlock {
    pub text: String,
    pub cache_hint: Option<CacheHint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
    Developer,
}

impl Role {
    pub fn is_instruction(self) -> bool {
        matches!(self, Self::System | Self::Developer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageDetail {
    Auto,
    Low,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaSource {
    Base64 { media_type: String, data: String },
    Url { url: String },
    FileId { id: String },
}

/// Opaque upstream reasoning verification payload carried for same-protocol roundtrips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum OpaqueReasoning {
    AnthropicSignature(String),
    AnthropicRedacted(String),
    OpenAiEncrypted(String),
    GeminiThoughtSignature(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningBlock {
    pub origin: Protocol,
    pub text: Option<String>,
    pub opaque: Option<OpaqueReasoning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolResultContent {
    Text {
        text: String,
    },
    Image {
        source: MediaSource,
        detail: Option<ImageDetail>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text {
        text: String,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
    Image {
        source: MediaSource,
        #[serde(default)]
        detail: Option<ImageDetail>,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
    Document {
        source: MediaSource,
        media_type: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
    Reasoning(ReasoningBlock),
    ToolCall {
        id: String,
        name: String,
        arguments_json: String,
        #[serde(default)]
        thought_signature: Option<String>,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
    ToolResult {
        tool_call_id: String,
        #[serde(default)]
        name: Option<String>,
        content: Vec<ToolResultContent>,
        #[serde(default)]
        is_error: bool,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<ContentPart>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolSpec {
    Function {
        name: String,
        #[serde(default)]
        description: Option<String>,
        parameters_schema: Value,
        #[serde(default)]
        strict: Option<bool>,
        #[serde(default)]
        cache_hint: Option<CacheHint>,
    },
    ProviderNative {
        protocol: Protocol,
        raw: Value,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ToolChoice {
    #[default]
    Auto,
    None,
    Required,
    Specific {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
    Disabled,
    Enabled,
    Adaptive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningConfig {
    pub mode: ReasoningMode,
    #[serde(default)]
    pub effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub budget_tokens: Option<u32>,
    #[serde(default)]
    pub include_encrypted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    Text,
    JsonObject,
    JsonSchema {
        name: String,
        schema: Value,
        #[serde(default)]
        strict: Option<bool>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenerationParams {
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub stop_sequences: Vec<String>,
    pub response_format: Option<ResponseFormat>,
    pub seed: Option<i64>,
    pub service_tier: Option<String>,
}

/// Canonical representation for chat/messages/responses requests across all 4 text protocols.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalRequest {
    pub model: String,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub system: Vec<SystemBlock>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    #[serde(default)]
    pub tool_choice: ToolChoice,
    #[serde(default)]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default)]
    pub reasoning: Option<ReasoningConfig>,
    #[serde(default)]
    pub generation: GenerationParams,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub degrade_policy: DegradePolicy,
    #[serde(default)]
    pub reasoning_roundtrip: ReasoningRoundtripPolicy,
    #[serde(default)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageOperation {
    Generate,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageResponseFormat {
    B64Json,
    Url,
}

/// Canonical representation for GPT Image / Gemini Image generation & edit requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalImageRequest {
    pub model: String,
    pub operation: ImageOperation,
    pub prompt: String,
    #[serde(default)]
    pub n: Option<u32>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub output_format: Option<String>,
    #[serde(default)]
    pub response_format: Option<ImageResponseFormat>,
    #[serde(default)]
    pub input_images: Vec<MediaSource>,
    #[serde(default)]
    pub mask: Option<MediaSource>,
    #[serde(default)]
    pub extra: Map<String, Value>,
}
