use refract_ir::{CanonicalError, DegradePolicy, DegradeWarning, Protocol};
use serde_json::{Map, Value};

const GEMINI_UNSUPPORTED_KEYS: &[&str] = &[
    "$schema",
    "$id",
    "$defs",
    "definitions",
    "additionalProperties",
    "strict",
    "default",
    "examples",
    "title",
    "const",
];

/// Cleans JSON Schema keywords rejected by Gemini functionDeclarations.
/// Under `DegradePolicy::Strict`, unsupported keys fail fast with 400 CapabilityUnsupported.
pub fn sanitize_schema_for_gemini(
    schema: &Value,
    policy: DegradePolicy,
) -> Result<(Value, Vec<DegradeWarning>), CanonicalError> {
    let mut warnings = Vec::new();
    let cleaned = sanitize_node(schema, "$", policy, &mut warnings)?;
    Ok((cleaned, warnings))
}

fn sanitize_node(
    node: &Value,
    path: &str,
    policy: DegradePolicy,
    warnings: &mut Vec<DegradeWarning>,
) -> Result<Value, CanonicalError> {
    match node {
        Value::Object(obj) => {
            let mut out = Map::with_capacity(obj.len());

            // Convert JSON Schema `type: ["string", "null"]` into Gemini `type: "string", nullable: true`.
            if let Some(Value::Array(types)) = obj.get("type") {
                let has_null = types.iter().any(|v| v.as_str() == Some("null"));
                let non_null: Vec<&str> = types
                    .iter()
                    .filter_map(|v| v.as_str())
                    .filter(|&s| s != "null")
                    .collect();

                if has_null && non_null.len() == 1 {
                    if policy == DegradePolicy::Strict {
                        return Err(CanonicalError::capability_unsupported(format!(
                            "Gemini does not support array type syntax at '{path}.type'"
                        )));
                    }
                    out.insert("type".to_string(), Value::String(non_null[0].to_string()));
                    out.insert("nullable".to_string(), Value::Bool(true));
                    warnings.push(DegradeWarning::new(
                        "gemini_nullable_type_rewritten",
                        format!("{path}.type"),
                        "rewrote nullable type array into Gemini nullable=true",
                    ));
                }
            }

            for (key, val) in obj {
                if key == "type" && out.contains_key("type") {
                    continue;
                }
                if GEMINI_UNSUPPORTED_KEYS.contains(&key.as_str()) {
                    if policy == DegradePolicy::Strict {
                        return Err(CanonicalError::capability_unsupported(format!(
                            "Gemini tool schema does not support '{key}' at '{path}.{key}'"
                        )));
                    }
                    warnings.push(DegradeWarning::new(
                        "gemini_schema_keyword_stripped",
                        format!("{path}.{key}"),
                        format!("stripped unsupported Gemini JSON Schema keyword '{key}'"),
                    ));
                    continue;
                }
                let child_path = format!("{path}.{key}");
                out.insert(
                    key.clone(),
                    sanitize_node(val, &child_path, policy, warnings)?,
                );
            }
            Ok(Value::Object(out))
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let child_path = format!("{path}[{idx}]");
                out.push(sanitize_node(item, &child_path, policy, warnings)?);
            }
            Ok(Value::Array(out))
        }
        _ => Ok(node.clone()),
    }
}

/// Deterministic FNV-1a 64-bit hash used only to keep truncated tool_call_id values collision-free
/// across matching ToolCall and ToolResult turns.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Normalizes tool call IDs for target protocol character and length constraints
/// while preserving deterministic 1-to-1 correspondence between ToolCall and ToolResult.
pub fn normalize_tool_call_id(raw_id: &str, target: Protocol) -> String {
    let max_len = match target {
        Protocol::OpenAiChat | Protocol::OpenAiResponses => 40,
        Protocol::AnthropicMessages | Protocol::GeminiGenAi => 64,
        Protocol::OpenAiImage | Protocol::GeminiImage => 64,
    };

    let sanitized: String = raw_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();

    let base = if sanitized.is_empty() {
        "call".to_string()
    } else {
        sanitized
    };

    if base.len() <= max_len && base == raw_id {
        return base;
    }

    let hash_suffix = format!("_{:08x}", fnv1a_64(raw_id.as_bytes()) as u32);
    if base.len() <= max_len {
        if base == raw_id {
            base
        } else {
            let keep = max_len.saturating_sub(hash_suffix.len());
            let prefix: String = base.chars().take(keep).collect();
            format!("{prefix}{hash_suffix}")
        }
    } else {
        let keep = max_len.saturating_sub(hash_suffix.len());
        let prefix: String = base.chars().take(keep).collect();
        format!("{prefix}{hash_suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gemini_sanitizer_strips_unsupported_and_rewrites_nullable() {
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "query": { "type": ["string", "null"] }
            }
        });

        assert!(sanitize_schema_for_gemini(&schema, DegradePolicy::Strict).is_err());

        let (cleaned, warnings) =
            sanitize_schema_for_gemini(&schema, DegradePolicy::Degrade).unwrap();
        assert!(cleaned.get("$schema").is_none());
        assert!(cleaned.get("additionalProperties").is_none());
        assert_eq!(cleaned["properties"]["query"]["type"], "string");
        assert_eq!(cleaned["properties"]["query"]["nullable"], true);
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn tool_call_id_normalization_is_deterministic_and_bounded() {
        let long_id = "call_very_long_identifier_with:colons/and/slashes_1234567890_abcdef";
        let a = normalize_tool_call_id(long_id, Protocol::OpenAiChat);
        let b = normalize_tool_call_id(long_id, Protocol::OpenAiChat);
        assert_eq!(a, b);
        assert!(a.len() <= 40);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
    }
}
