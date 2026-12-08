use refract_ir::Protocol;
use serde::{Deserialize, Serialize};

/// Client/upstream compatibility profile isolated from core translation pipeline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    #[default]
    Generic,
    ClaudeCode,
    CodexCli,
    Cursor,
}

/// Injects protocol- and client-specific compatibility headers without polluting Layer 1/2/3.
pub fn apply_profile_headers(
    profile: ProfileKind,
    protocol: Protocol,
    headers: &mut Vec<(String, String)>,
) {
    if protocol == Protocol::AnthropicMessages
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-version"))
    {
        headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
    }

    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
        let ua = match (profile, protocol) {
            (_, Protocol::OpenAiResponses) | (ProfileKind::CodexCli, _) => "codex_cli_rs/0.1.0",
            _ => "Refract-Gateway/1.0",
        };
        headers.push(("user-agent".to_string(), ua.to_string()));
    }

    match profile {
        ProfileKind::Generic => {}
        ProfileKind::ClaudeCode => {
            if protocol == Protocol::AnthropicMessages
                && !headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-beta"))
            {
                headers.push((
                    "anthropic-beta".to_string(),
                    "claude-code-20250219,interleaved-thinking-2025-05-14".to_string(),
                ));
            }
        }
        ProfileKind::CodexCli => {
            if protocol == Protocol::OpenAiResponses
                && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("originator"))
            {
                headers.push(("originator".to_string(), "codex_cli_rs".to_string()));
            }
        }
        ProfileKind::Cursor => {}
    }
}
