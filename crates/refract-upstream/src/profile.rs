use refract_ir::Protocol;
use serde::{Deserialize, Serialize};

pub const CODEX_CLIENT_VERSION: &str = "0.146.0";
pub const CODEX_ORIGINATOR: &str = "codex-tui";
pub const CODEX_USER_AGENT: &str = "codex-tui/0.146.0 (Ubuntu 22.4.0; x86_64) xterm-256color";

pub fn is_codex_backend_url(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/backend-api/codex")
}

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
            (_, Protocol::OpenAiResponses) | (ProfileKind::CodexCli, _) => CODEX_USER_AGENT,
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
            if protocol == Protocol::OpenAiResponses {
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("originator")) {
                    headers.push(("originator".to_string(), CODEX_ORIGINATOR.to_string()));
                }
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("version")) {
                    headers.push(("version".to_string(), CODEX_CLIENT_VERSION.to_string()));
                }
            }
        }
        ProfileKind::Cursor => {}
    }
}
