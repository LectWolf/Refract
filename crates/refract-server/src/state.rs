use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ErrorKind, ExecutionPath, Protocol, ProtocolProbeStatus};
use refract_router::{
    FailbackPolicy, GroupCategory, GroupConfig, GroupVisibility, RouteDecision, RouteRequest, RouterEngine,
};
use refract_store::{
    ApiKeySnapshot, DualLedgerSink, HotCache, InMemoryLedgerSink, LedgerSink, LedgerWorkerHandle,
    ModelPriceRule, NANO_PER_CNY, PgLedgerSink, PgStore, PricingCatalog, RedisCoordinator,
    RequestChargeEvent, hash_secret, spawn_ledger_worker,
};
use refract_upstream::{
    AccountCredential, BalanceProbeConfig, BalanceProbeResult, CODEX_UPSTREAM_MIN_VERSION,
    CredentialManager, DEFAULT_CODEX_CLIENT_VERSION, HttpClientPool, HttpOAuthRefresher, NativeWebTool,
    MihomoController, OAuthProvider, OAuthRefresher, OAuthTokenState, UpstreamAccountRuntime, UpstreamDriver, compare_codex_versions,
    normalize_codex_client_version, set_codex_client_version,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::config::ServerConfig;

mod affiliate_repair;

#[derive(Default)]
struct AccountConcurrency {
    active: u32,
    waiters: VecDeque<Arc<tokio::sync::Notify>>,
}

impl AccountConcurrency {
    fn has_capacity(&self, limit: Option<u32>) -> bool {
        limit.is_none_or(|limit| limit == 0 || self.active < limit)
    }
}

struct AccountWaiter<'a> {
    state: &'a AppState,
    account_id: &'a str,
    ready: Arc<tokio::sync::Notify>,
}

impl Drop for AccountWaiter<'_> {
    fn drop(&mut self) {
        let mut accounts = self.state.account_inflight.lock().expect("account_inflight lock");
        if let Some(account) = accounts.get_mut(self.account_id) {
            account.waiters.retain(|waiter| !Arc::ptr_eq(waiter, &self.ready));
            self.state.update_account_admission(&mut accounts, self.account_id);
        }
    }
}

pub const DEFAULT_LOCAL_DEV_KEY: &str = "sk-refract-local-dev";

fn default_bps() -> u32 {
    10000
}

fn default_true() -> bool {
    true
}

fn default_fixed_routing() -> String {
    "fixed_group".to_string()
}

fn default_user_concurrency() -> Option<u32> {
    Some(5)
}

fn default_platform() -> String {
    "openai".to_string()
}

fn default_account_type() -> String {
    "api_key".to_string()
}

fn default_pool_retry_count() -> u32 {
    3
}

fn default_pool_retry_codes() -> Vec<u16> {
    vec![401, 403, 429]
}

fn default_temp_unsched_mins() -> u32 {
    30
}

fn default_match_mode() -> String {
    "any".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempUnschedulableRule {
    pub error_code: u16,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default = "default_temp_unsched_mins")]
    pub duration_minutes: u32,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorPassthroughRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub error_codes: Vec<u16>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default = "default_match_mode")]
    pub match_mode: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default = "default_true")]
    pub passthrough_code: bool,
    #[serde(default)]
    pub response_code: Option<u16>,
    #[serde(default = "default_true")]
    pub passthrough_body: bool,
    #[serde(default)]
    pub custom_message: Option<String>,
    #[serde(default)]
    pub skip_monitoring: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsyncImageTaskRecord {
    pub id: String,
    pub tenant_id: Uuid,
    pub api_key_id: Uuid,
    pub group_id: String,
    pub kind: String, // "generation" | "edit"
    pub status: String, // "queued" | "in_progress" | "completed" | "failed"
    pub model: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageBatchItemState {
    pub index: usize,
    pub task_id: String,
    pub status: String,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageBatchRecord {
    pub id: String,
    pub tenant_id: Uuid,
    pub api_key_id: Uuid,
    pub status: String, // "in_progress" | "completed" | "failed"
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    pub items: Vec<ImageBatchItemState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthPkceSession {
    pub owner_tenant_id: Option<Uuid>,
    pub session_id: String,
    pub state: String,
    pub code_verifier: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub token_url: String,
    #[serde(default = "default_oauth_provider")]
    pub provider: refract_upstream::OAuthProvider,
    pub proxy_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

fn default_oauth_provider() -> refract_upstream::OAuthProvider {
    refract_upstream::OAuthProvider::ChatGptCodex
}

pub(crate) struct OpenDesignDeviceSession {
    pub id: Uuid,
    pub device: refract_upstream::open_design::DeviceAuthorization,
    pub next_poll: Option<Instant>,
    pub interval_secs: u64,
    pub low_balance_threshold: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthQuotaSnapshot {
    pub window_5h_used_pct: Option<u32>,
    pub window_5h_reset_at: Option<DateTime<Utc>>,
    pub window_7d_used_pct: Option<u32>,
    pub window_7d_reset_at: Option<DateTime<Utc>>,
    pub window_5h_absent: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

impl OAuthQuotaSnapshot {
    /// Normalizes rolling 5h/7d windows for API/UI display:
    /// - Absent 5h windows never emit 5h utilization or countdown
    /// - Unstarted (`<= 0%`) or already-expired (`reset_at <= now`) windows reset to `0%`
    ///   and clear `reset_at` so UI shows "未开始" instead of a dead/stale countdown.
    pub fn normalized_for_display(&self, now: DateTime<Utc>) -> Self {
        let mut out = self.clone();
        if out.window_5h_absent {
            out.window_5h_used_pct = None;
            out.window_5h_reset_at = None;
        } else if out.window_5h_reset_at.is_some_and(|r| r <= now)
            || out.window_5h_used_pct == Some(0)
        {
            if out.window_5h_used_pct.is_some() || out.window_5h_reset_at.is_some() {
                out.window_5h_used_pct = Some(0);
            }
            out.window_5h_reset_at = None;
        }

        if out.window_7d_reset_at.is_some_and(|r| r <= now)
            || out.window_7d_used_pct == Some(0)
        {
            if out.window_7d_used_pct.is_some() || out.window_7d_reset_at.is_some() {
                out.window_7d_used_pct = Some(0);
            }
            out.window_7d_reset_at = None;
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeminiProxyWarning {
    RateLimited,
    Challenge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedProxyRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub server: String,
    pub port: u16,
    pub protocol: String,
    pub country: String,
    #[serde(default)]
    pub source_subscription_id: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub latency_ms: Option<u64>,
    pub last_ok: Option<bool>,
    pub last_error: Option<String>,
    pub last_checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub exit_ip: Option<String>,
    #[serde(default)]
    pub exit_country: Option<String>,
    #[serde(default)]
    pub platform_checks: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_warning: Option<GeminiProxyWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashSubscriptionRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub raw_content: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub node_count: usize,
    pub upload_bytes: Option<u64>,
    pub download_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub expire_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub last_error: Option<String>,
    #[serde(default = "default_true")]
    pub filter_info_nodes: bool,
    #[serde(default)]
    pub include_keywords: Vec<String>,
    #[serde(default)]
    pub exclude_keywords: Vec<String>,
    #[serde(default)]
    pub filtered_out_count: usize,
    #[serde(default)]
    pub remaining_bytes_hint: Option<u64>,
}

/// Unknown modes stay unset, including observations saved by older versions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolModes {
    pub stream: Option<bool>,
    pub sync: Option<bool>,
}

impl ProtocolModes {
    pub(crate) fn successful(stream: Option<bool>) -> Self {
        Self {
            stream: (stream == Some(true)).then_some(true),
            sync: (stream == Some(false)).then_some(true),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountAdminRecord {
    pub id: String,
    pub group_id: String,
    #[serde(default)]
    pub group_ids: Vec<String>,
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    #[serde(default = "default_account_type")]
    pub account_type: String,
    #[serde(default)]
    pub extra_meta: BTreeMap<String, String>,
    pub role: refract_router::AccountRole,
    pub priority: u32,
    pub weight: u32,
    #[serde(default)]
    pub concurrency_limit: Option<u32>,
    #[serde(default)]
    pub responses_websocket: bool,
    pub credential_kind: String,
    pub balance_probe: Option<BalanceProbeConfig>,
    pub last_balance: Option<BalanceProbeResult>,
    pub probe_results: BTreeMap<Protocol, ProtocolProbeStatus>,
    #[serde(default)]
    pub protocol_probe_models: BTreeMap<Protocol, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_protocol_checks: BTreeMap<String, BTreeMap<String, ProtocolProbeStatus>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_protocol_modes: BTreeMap<String, BTreeMap<String, ProtocolModes>>,
    #[serde(default = "default_bps")]
    pub cost_multiplier_bps: u32,
    #[serde(default)]
    pub declared_multiplier_bps: Option<u32>,
    #[serde(default)]
    pub model_cost_multipliers_bps: BTreeMap<String, u32>,
    #[serde(default)]
    pub web_tool_costs: WebToolCosts,
    #[serde(default)]
    pub allowed_models: Vec<String>,
    #[serde(default)]
    pub upstream_models: Vec<String>,
    #[serde(default)]
    pub model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    pub proxy_id: Option<String>,
    /// Private accounts may use a proxy explicitly assigned by an administrator.
    #[serde(default)]
    pub admin_managed_proxy: bool,
    #[serde(default)]
    pub oauth_quota: Option<OAuthQuotaSnapshot>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_error: Option<String>,
    /// When `Some(tenant_id)`, this account is a user's BYO self-added account (excluded from platform pools).
    #[serde(default)]
    pub owner_tenant_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_tenant_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fingerprint_monitor: Option<crate::fingerprint::Monitor>,
    #[serde(default)]
    pub pool_mode: bool,
    #[serde(default = "default_pool_retry_count")]
    pub pool_mode_retry_count: u32,
    #[serde(default = "default_pool_retry_codes")]
    pub pool_mode_retry_status_codes: Vec<u16>,
    #[serde(default)]
    pub temp_unschedulable_enabled: bool,
    #[serde(default)]
    pub temp_unschedulable_rules: Vec<TempUnschedulableRule>,
    #[serde(default)]
    pub temp_unschedulable_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub temp_unschedulable_reason: Option<String>,
    #[serde(default)]
    pub rate_limit_reset_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub overload_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub model_rate_limits: BTreeMap<String, DateTime<Utc>>,
    #[serde(default)]
    pub auto_pause_5h_threshold: Option<f64>,
    #[serde(default)]
    pub auto_pause_7d_threshold: Option<f64>,
    #[serde(default)]
    pub compact_model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    pub intercept_warmup: bool,
    #[serde(default)]
    pub blocked_betas: Vec<String>,
    #[serde(default)]
    pub last_balance_checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_balance_error: Option<String>,
    #[serde(default, skip_serializing_if = "BalanceAlertCycle::is_idle")]
    pub(crate) balance_alert_cycle: BalanceAlertCycle,
    #[serde(skip)]
    pub openai_403_strikes: Vec<DateTime<Utc>>,
    pub runtime: AccountRuntimeDto,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct WebToolCosts {
    pub search: Option<i64>,
    pub fetch: Option<i64>,
}

impl WebToolCosts {
    pub fn validate(&self) -> bool {
        [self.search, self.fetch].into_iter().flatten().all(|price| (0..=9_000_000_000_000_000).contains(&price))
    }
}

impl AccountAdminRecord {
    pub(crate) fn apply_billing_cooldown(&mut self, now: DateTime<Utc>) {
        let until = now + chrono::Duration::minutes(10);
        if self.temp_unschedulable_until.is_none_or(|current| current < until) {
            self.temp_unschedulable_until = Some(until);
            self.temp_unschedulable_reason = Some("上游计费异常（HTTP 402），请检查上游余额或套餐".into());
        }
    }

    fn migrate_legacy_billing_block(&mut self, now: DateTime<Utc>) -> bool {
        if self.auth_error.as_deref() == Some("上游账号或计费异常（HTTP 402），请检查上游账号") {
            self.auth_error = None;
            self.apply_billing_cooldown(now);
            return true;
        }
        false
    }

    pub(crate) fn supports_native_web_tool(&self, tool: NativeWebTool, upstream_model: &str) -> bool {
        upstream_model.rsplit('/').next().is_some_and(|model| model.starts_with("deepseek-"))
            && self.credential_kind == "api_key"
            && self.runtime.endpoint.enabled_protocols.contains(&Protocol::OpenAiChat)
            && tool.upstream_url(&self.runtime.endpoint.base_url).is_some()
    }

    pub(crate) fn web_tool_cost_nano(&self, tool: NativeWebTool) -> Option<i64> {
        let configured = match tool {
            NativeWebTool::Search => self.web_tool_costs.search,
            NativeWebTool::Fetch => self.web_tool_costs.fetch,
        };
        configured.or_else(|| {
            let base = reqwest::Url::parse(&self.runtime.endpoint.base_url).ok()?;
            (base.scheme() == "https" && base.host_str() == Some("api.deepseek.com")
                && base.port_or_known_default() == Some(443))
                .then_some(5_000_000)
        })
    }

    pub(crate) fn can_serve_configured_web_tool(&self, tool: NativeWebTool) -> bool {
        self.owner_tenant_id.is_none()
            && self.credential_kind == "api_key"
            && tool.configured_upstream_url(&self.runtime.endpoint.base_url).is_some()
    }

    pub(crate) fn fingerprint_paused(&self, upstream_model: &str) -> bool {
        self.fingerprint_monitor.as_ref().and_then(|monitor| monitor.paused_model.as_deref()) == Some(upstream_model)
    }

    pub(crate) fn usable_by_tenant(&self, tenant_id: Uuid) -> bool {
        self.owner_tenant_id.is_some()
            && (self.owner_tenant_id == Some(tenant_id) || self.member_tenant_ids.contains(&tenant_id))
    }

    pub(crate) fn protocol_modes(&self, model: &str, protocol: &str) -> ProtocolModes {
        self.model_protocol_modes.get(model)
            .and_then(|modes| modes.get(protocol)).copied().unwrap_or_default()
    }

    pub(crate) fn record_protocol(
        &mut self, model: &str, protocol: &str, status: ProtocolProbeStatus, observed: ProtocolModes,
    ) -> bool {
        let previous = self.protocol_modes(model, protocol);
        let modes = match &status {
            ProtocolProbeStatus::Supported | ProtocolProbeStatus::Untested => ProtocolModes {
                stream: observed.stream.or(previous.stream),
                sync: observed.sync.or(previous.sync),
            },
            ProtocolProbeStatus::Inconclusive { .. } if protocol == Protocol::OpenAiResponses.id() => previous,
            ProtocolProbeStatus::Unsupported { reason } if is_confirmed_protocol_rejection(reason) => {
                ProtocolModes::default()
            }
            _ => return false,
        };
        if modes != previous {
            self.model_protocol_modes.entry(model.to_owned()).or_default().insert(protocol.into(), modes);
        }
        if status == ProtocolProbeStatus::Untested {
            return modes != previous;
        }
        let checks = self.model_protocol_checks.entry(model.to_owned()).or_default();
        if checks.get(protocol) == Some(&status) {
            return modes != previous;
        }
        checks.insert(protocol.to_owned(), status);
        true
    }

    pub(crate) fn model_protocol_status(&self, model: &str, protocol: &str) -> Option<&ProtocolProbeStatus> {
        self.model_protocol_checks.get(model).and_then(|checks| checks.get(protocol))
            .or_else(|| {
                self.protocol_probe_models.iter().find(|(candidate, tested)| {
                    candidate.id() == protocol && tested.as_str() == model
                }).and_then(|(candidate, _)| self.probe_results.get(candidate))
            })
    }

    fn responses_probe_inconclusive(&self, model: &str) -> bool {
        let protocol = Protocol::OpenAiResponses;
        // Model observations can also come from live traffic. Only the legacy
        // manual probe snapshot may reinterpret an old Unsupported result.
        if let Some(status) = self.model_protocol_checks.get(model).and_then(|checks| checks.get(protocol.id())) {
            return matches!(status, ProtocolProbeStatus::Inconclusive { .. });
        }
        self.protocol_probe_models.get(&protocol).is_some_and(|tested| tested == model)
            && self.probe_results.get(&protocol).is_some_and(refract_upstream::probe::inconclusive_probe)
    }

    pub(crate) fn model_protocol_rejected(&self, model: &str, protocol: &str) -> bool {
        matches!(self.model_protocol_status(model, protocol),
            Some(ProtocolProbeStatus::Unsupported { reason }) if is_confirmed_protocol_rejection(reason))
    }

    pub(crate) fn select_model_protocol(
        &self,
        ingress: Protocol,
        fallback: &[Protocol],
        upstream_model: &str,
    ) -> Option<(Protocol, ExecutionPath)> {
        self.select_available_model_protocol(ingress, fallback, upstream_model, &[], false)
    }

    pub(crate) fn select_available_model_protocol(
        &self,
        ingress: Protocol,
        fallback: &[Protocol],
        upstream_model: &str,
        rejected_protocols: &[Protocol],
        stream: bool,
    ) -> Option<(Protocol, ExecutionPath)> {
        let endpoint = &self.runtime.endpoint;
        let status = |protocol: Protocol| self.model_protocol_status(upstream_model, protocol.id());
        let convertible = |protocol: Protocol| {
            protocol.is_image() == ingress.is_image()
                && (ingress != Protocol::GeminiImage || protocol == Protocol::GeminiImage)
                && endpoint.enabled_protocols.contains(&protocol)
                && !rejected_protocols.contains(&protocol)
                && (!stream || self.protocol_modes(upstream_model, protocol.id()).stream != Some(false))
                && !self.model_protocol_rejected(upstream_model, protocol.id())
        };
        // Only a manual probe can set this soft preference. Never route a real request
        // through an unverified alternative just because a probe timed out.
        if ingress == Protocol::OpenAiResponses
            && self.responses_probe_inconclusive(upstream_model)
            && fallback.contains(&Protocol::OpenAiChat)
            && convertible(Protocol::OpenAiChat)
            && matches!(status(Protocol::OpenAiChat), Some(ProtocolProbeStatus::Supported))
        {
            return Some((Protocol::OpenAiChat, ExecutionPath::IrPath));
        }
        if let Some((preferred, path)) = endpoint.select_model_upstream_protocol(ingress, fallback, upstream_model)
            && (path == ExecutionPath::FastPath || (preferred == Protocol::GeminiImage && ingress == Protocol::OpenAiImage))
            && convertible(preferred)
        {
            return Some((preferred, path));
        }
        if convertible(ingress) {
            return Some((ingress, ExecutionPath::FastPath));
        }
        fallback.iter().copied()
            .find(|&protocol| convertible(protocol) && matches!(status(protocol), Some(ProtocolProbeStatus::Supported)))
            .or_else(|| fallback.iter().copied().find(|&protocol| convertible(protocol)))
            .map(|protocol| (protocol, ExecutionPath::IrPath))
    }

    pub(crate) fn upstream_model_for_group<'a>(
        &'a self,
        group: Option<&'a GroupConfig>,
        requested: &'a str,
        compact: bool,
    ) -> &'a str {
        let group_target = group.and_then(|group| group.mapped_model(requested));
        let compact_target = compact.then(|| {
            refract_router::resolve_wildcard_map(&self.compact_model_mapping, requested)
                .map(String::as_str)
        }).flatten();
        compact_target.or_else(|| resolve_group_channel_mapping(self, requested, group_target))
            .or(group_target).unwrap_or(requested)
    }

    fn effective_proxy(&self) -> refract_upstream::AccountProxyConfig {
        if self.owner_tenant_id.is_some() && !self.admin_managed_proxy {
            return refract_upstream::AccountProxyConfig::Direct;
        }
        self.runtime.proxy.clone()
    }

    pub fn upstream_runtime(&self) -> UpstreamAccountRuntime {
        UpstreamAccountRuntime {
            account_id: self.id.clone(),
            public_only: self.owner_tenant_id.is_some(),
            endpoint: self.runtime.endpoint.clone(),
            capabilities: self.runtime.capabilities.clone(),
            proxy: self.effective_proxy(),
            profile: self.runtime.profile,
            device: self.runtime.device_for(&self.id),
        }
    }

    pub fn manages_command_code_balance(&self) -> bool {
        self.credential_kind == "api_key"
            && refract_upstream::is_command_code_endpoint(&self.runtime.endpoint.base_url)
    }

    pub fn balance_probe_config(&self) -> Option<BalanceProbeConfig> {
        let saved = self.balance_probe.as_ref();
        if !self.manages_command_code_balance() {
            return saved.cloned();
        }
        let mut config = refract_upstream::balance_probe_preset("command_code")?;
        if let Some(saved) = saved.filter(|saved| saved.template.as_deref() == Some("command_code")) {
            config.low_balance_threshold = saved.low_balance_threshold;
            config.follow_upstream_multiplier = saved.follow_upstream_multiplier;
        }
        Some(config)
    }
}

pub(crate) fn is_confirmed_protocol_rejection(reason: &str) -> bool {
    let Some(head) = reason.strip_prefix("HTTP ") else { return false };
    let Some(status) = head.get(..3).and_then(|s| s.parse::<u16>().ok()) else { return false };
    let message = head.split_once(':').map_or(head[3..].trim(), |(_, text)| text.trim());
    is_explicit_endpoint_rejection(&refract_upstream::map_http_error(status, message, None))
}

pub(crate) use refract_upstream::driver::stream_rejected;

pub(crate) fn is_explicit_endpoint_rejection(error: &CanonicalError) -> bool {
    if !matches!(error.http_status, 400 | 403 | 404 | 405 | 415 | 422 | 501)
        || refract_codec::is_context_limit_error(&error.message, error.upstream_code.as_deref())
    {
        return false;
    }
    if error.upstream_code.as_deref().is_some_and(|code| {
        matches!(code.to_ascii_lowercase().as_str(),
            "unsupported_endpoint" | "endpoint_not_supported" | "unsupported_protocol" | "protocol_not_supported")
    }) {
        return true;
    }
    if error.upstream_param.is_some() || error.upstream_code.as_deref().is_some_and(|code| code.eq_ignore_ascii_case("unsupported_value")) {
        return false;
    }
    let message = error.message.to_ascii_lowercase();
    if matches!(error.http_status, 405 | 415 | 501)
        || (error.http_status == 404 && (matches!(message.trim(), "" | "404 page not found" | "not found" | "404 not found" | "upstream http error")
            || message.contains("未找到接口路径") || message.contains("cannot post /")))
    {
        return true;
    }
    [
        "unsupported protocol", "protocol not supported", "unsupported endpoint",
        "endpoint not supported", "not supported on this endpoint", "not available on this endpoint",
        "not supported by this endpoint", "method not allowed",
    ].into_iter().any(|text| message.contains(text))
}

pub(crate) struct ProtocolObservation {
    runtime: UpstreamAccountRuntime,
    credential: AccountCredential,
    model: String,
    protocol: &'static str,
    stream: Option<bool>,
    previous: Option<ProtocolProbeStatus>,
    modes: ProtocolModes,
}

impl ProtocolObservation {
    pub(crate) fn prefer_stream(&self) -> bool {
        self.modes.stream == Some(true) && self.modes.sync == Some(false)
    }

    pub(crate) async fn finish_sync(self, state: &AppState, aggregated: bool) {
        self.record(state, Ok(()), aggregated).await;
    }

    pub(crate) async fn finish(self, state: &AppState, result: Result<(), &CanonicalError>) {
        self.record(state, result, false).await;
    }

    async fn record(self, state: &AppState, result: Result<(), &CanonicalError>, aggregated: bool) {
        let (status, modes) = match result {
            Ok(()) if aggregated => (
                ProtocolProbeStatus::Supported,
                ProtocolModes { stream: Some(true), sync: Some(false) },
            ),
            Ok(()) => (ProtocolProbeStatus::Supported, ProtocolModes::successful(self.stream)),
            Err(error) if self.stream == Some(true) && stream_rejected(error) => (
                ProtocolProbeStatus::Untested, ProtocolModes { stream: Some(false), sync: None },
            ),
            Err(error) if is_explicit_endpoint_rejection(error) => (
                ProtocolProbeStatus::Unsupported {
                    reason: format!("HTTP {}: unsupported endpoint", error.http_status),
                }, ProtocolModes::default(),
            ),
            Err(_) => return,
        };
        if self.previous.as_ref() == Some(&status)
            && modes.sync.is_none_or(|ok| self.modes.sync == Some(ok))
            && modes.stream.is_none_or(|ok| self.modes.stream == Some(ok))
        {
            return;
        }
        if state.creds.get(&self.runtime.account_id).await.as_ref() != Some(&self.credential) {
            return;
        }
        let mut records = state.records.write().await;
        let Some(account) = records.accounts.get_mut(&self.runtime.account_id).filter(|account| {
            account.enabled && account.runtime.endpoint == self.runtime.endpoint
                && account.runtime.proxy == self.runtime.proxy
                && account.runtime.profile == self.runtime.profile
                && (account.model_protocol_status(&self.model, self.protocol) == self.previous.as_ref()
                    || (status == ProtocolProbeStatus::Supported
                        && account.model_protocol_status(&self.model, self.protocol) == Some(&status)))
        }) else { return };
        if result.is_err() && !account_supports_model(account, &self.model) {
            return;
        }
        if account.record_protocol(&self.model, self.protocol, status, modes) {
            state.model_protocols_dirty.store(true, Ordering::Release);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelMonitorStats {
    pub total_checks: u64,
    pub success_checks: u64,
    pub fail_429: u64,
    pub fail_503: u64,
    pub fail_other: u64,
    pub last_latency_ms: Option<u64>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub last_ok: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRuntimeDto {
    pub endpoint: refract_ir::ProtocolEndpointConfig,
    pub capabilities: refract_ir::CapabilityFlags,
    pub proxy: refract_upstream::AccountProxyConfig,
    pub profile: refract_upstream::ProfileKind,
    /// Pinned machine identity. `None` derives one deterministically from the
    /// account id, so old state files keep loading and stay stable.
    #[serde(default)]
    pub device: Option<refract_upstream::transport::DeviceProfile>,
}

impl AccountRuntimeDto {
    pub fn device_for(&self, account_id: &str) -> refract_upstream::transport::DeviceProfile {
        self.device.clone().unwrap_or_else(|| {
            refract_upstream::transport::DeviceProfile::for_account(account_id, self.profile)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiEndpointConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub url: String,
    #[serde(default)]
    pub is_default: bool,
}

fn default_aff_rate_bps() -> u32 {
    1000 // 10%
}

fn default_aff_cap() -> i64 {
    0 // 默认不设单人返利上限
}

fn default_smtp_port() -> u16 {
    465
}

fn default_smtp_tls_mode() -> String {
    "implicit_tls".to_string()
}

fn default_verify_subject() -> String {
    "您的 {{site_name}} 注册验证码".to_string()
}

fn default_verify_html_template() -> String {
    crate::smtp::default_verify_email_html_template()
}

fn default_email_templates_map() -> BTreeMap<String, EmailTemplateConfig> {
    crate::smtp::default_email_templates()
}

fn default_alipay_min_cny() -> f64 {
    1.0
}

fn default_alipay_max_cny() -> f64 {
    5000.0
}

fn default_max_pending_orders() -> u32 {
    3
}

fn default_load_balance_strategy() -> String {
    "round_robin".to_string()
}

fn default_cancel_rate_window_value() -> u32 {
    1
}

fn default_cancel_rate_window_unit() -> String {
    "hour".to_string()
}

fn default_cancel_rate_max_count() -> u32 {
    10
}

fn default_enabled_provider_types() -> Vec<String> {
    vec!["alipay".to_string()]
}

fn default_provider_weight() -> u32 {
    100
}

fn default_panel_user_rpm() -> u32 {
    240
}

fn default_panel_heavy_rpm() -> u32 {
    60
}

fn default_panel_public_ip_rpm() -> u32 {
    300
}

fn default_cyber_ttl_secs() -> u64 {
    600
}

fn default_probe_interval_mins() -> u32 {
    30
}

fn default_probe_max_multiplier() -> f64 {
    100.0
}

fn default_allowed_email_domains() -> Vec<String> {
    vec![
        "gmail.com".to_string(),
        "qq.com".to_string(),
        "163.com".to_string(),
        "126.com".to_string(),
        "outlook.com".to_string(),
        "foxmail.com".to_string(),
        "icloud.com".to_string(),
    ]
}

fn default_user_concurrency_value() -> u32 {
    5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailTemplateConfig {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub html: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmtpSettings {
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub from_name: String,
    #[serde(default)]
    pub from_email: String,
    #[serde(default = "default_smtp_tls_mode")]
    pub tls_mode: String, // "implicit_tls" | "starttls" | "none"
    #[serde(default = "default_verify_subject")]
    pub verify_email_subject: String,
    #[serde(default = "default_verify_html_template")]
    pub verify_email_html_template: String,
    #[serde(default = "default_email_templates_map")]
    pub email_templates: BTreeMap<String, EmailTemplateConfig>,
}

impl Default for SmtpSettings {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: default_smtp_port(),
            username: String::new(),
            password: String::new(),
            from_name: "Refract".to_string(),
            from_email: String::new(),
            tls_mode: default_smtp_tls_mode(),
            verify_email_subject: default_verify_subject(),
            verify_email_html_template: default_verify_html_template(),
            email_templates: default_email_templates_map(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentProviderInstance {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub provider_type: String, // "alipay" | "epay" | "wechat" | "stripe" | "airwallex"
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allow_refund: bool,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub private_key: String,
    #[serde(default)]
    pub public_key: String,
    #[serde(default)]
    pub sandbox: bool,
    #[serde(default = "default_provider_weight")]
    pub weight: u32,
    #[serde(default)]
    pub endpoint_url: String,
    #[serde(default)]
    pub merchant_id: String,
    #[serde(default)]
    pub merchant_key: String,
    #[serde(default)]
    pub private_key_set: bool,
    #[serde(default)]
    pub merchant_key_set: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentSettings {
    #[serde(default)]
    pub(crate) wechat_listener: crate::wechat_payment::Settings,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub alipay_enabled: bool,
    #[serde(default)]
    pub alipay_app_id: String,
    #[serde(default)]
    pub alipay_private_key: String,
    #[serde(default)]
    pub alipay_public_key: String,
    #[serde(default)]
    pub alipay_notify_url: String,
    #[serde(default = "default_alipay_min_cny")]
    pub alipay_min_amount_cny: f64,
    #[serde(default = "default_alipay_max_cny")]
    pub alipay_max_amount_cny: f64,
    #[serde(default)]
    pub alipay_sandbox: bool,
    #[serde(default = "default_max_pending_orders")]
    pub max_pending_orders: u32,
    #[serde(default = "default_load_balance_strategy")]
    pub load_balance_strategy: String,
    #[serde(default)]
    pub cancel_rate_limit_enabled: bool,
    #[serde(default = "default_cancel_rate_window_value")]
    pub cancel_rate_limit_window_value: u32,
    #[serde(default = "default_cancel_rate_window_unit")]
    pub cancel_rate_limit_window_unit: String,
    #[serde(default = "default_cancel_rate_max_count")]
    pub cancel_rate_limit_max_count: u32,
    #[serde(default = "default_true")]
    pub alipay_force_qr: bool,
    #[serde(default)]
    pub alipay_mobile_f2f_deeplink: bool,
    #[serde(default = "default_enabled_provider_types")]
    pub enabled_provider_types: Vec<String>,
    #[serde(default)]
    pub help_image_data_url: String,
    #[serde(default)]
    pub help_text: String,
    #[serde(default)]
    pub redeem_purchase_url: String,
    #[serde(default)]
    pub providers: Vec<PaymentProviderInstance>,
}

impl Default for PaymentSettings {
    fn default() -> Self {
        Self {
            wechat_listener: Default::default(),
            enabled: false,
            alipay_enabled: false,
            alipay_app_id: String::new(),
            alipay_private_key: String::new(),
            alipay_public_key: String::new(),
            alipay_notify_url: String::new(),
            alipay_min_amount_cny: default_alipay_min_cny(),
            alipay_max_amount_cny: default_alipay_max_cny(),
            alipay_sandbox: false,
            max_pending_orders: default_max_pending_orders(),
            load_balance_strategy: default_load_balance_strategy(),
            cancel_rate_limit_enabled: false,
            cancel_rate_limit_window_value: default_cancel_rate_window_value(),
            cancel_rate_limit_window_unit: default_cancel_rate_window_unit(),
            cancel_rate_limit_max_count: default_cancel_rate_max_count(),
            alipay_force_qr: true,
            alipay_mobile_f2f_deeplink: false,
            enabled_provider_types: default_enabled_provider_types(),
            help_image_data_url: String::new(),
            help_text: String::new(),
            redeem_purchase_url: String::new(),
            providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelRateLimitSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_panel_user_rpm")]
    pub user_rpm: u32,
    #[serde(default = "default_panel_heavy_rpm")]
    pub heavy_rpm: u32,
    #[serde(default = "default_panel_public_ip_rpm")]
    pub public_ip_rpm: u32,
    #[serde(default = "default_true")]
    pub exempt_admin: bool,
}

impl Default for PanelRateLimitSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            user_rpm: default_panel_user_rpm(),
            heavy_rpm: default_panel_heavy_rpm(),
            public_ip_rpm: default_panel_public_ip_rpm(),
            exempt_admin: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RectifierSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub thinking_signature_enabled: bool,
    #[serde(default = "default_true")]
    pub thinking_budget_enabled: bool,
    #[serde(default)]
    pub custom_signature_patterns: Vec<String>,
}

impl Default for RectifierSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            thinking_signature_enabled: true,
            thinking_budget_enabled: true,
            custom_signature_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskControlSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub cyber_session_block_enabled: bool,
    #[serde(default = "default_cyber_ttl_secs")]
    pub cyber_session_block_ttl_secs: u64,
    #[serde(default)]
    pub cyber_keywords: Vec<String>,
}

impl Default for RiskControlSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            cyber_session_block_enabled: true,
            cyber_session_block_ttl_secs: default_cyber_ttl_secs(),
            cyber_keywords: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpstreamRateProbeSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_probe_interval_mins")]
    pub interval_minutes: u32,
    #[serde(default = "default_probe_max_multiplier")]
    pub max_auto_multiplier: f64,
}

impl Default for UpstreamRateProbeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_minutes: default_probe_interval_mins(),
            max_auto_multiplier: default_probe_max_multiplier(),
        }
    }
}

const fn default_channel_cache_min_hit_pct() -> u8 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteSettings {
    #[serde(default)]
    pub site_name: String,
    #[serde(default)]
    pub site_title: String,
    #[serde(default)]
    pub site_subtitle: String,
    #[serde(default)]
    pub site_logo_data_url: String,
    #[serde(default)]
    pub contact_text: String,
    #[serde(default)]
    pub status_page_url: String,
    #[serde(default)]
    pub primary_api_url: String,
    #[serde(default)]
    pub extra_endpoints: Vec<ApiEndpointConfig>,
    #[serde(default = "default_true")]
    pub aff_enabled: bool,
    #[serde(default = "default_aff_rate_bps")]
    pub aff_rate_bps: u32,
    #[serde(default = "default_aff_cap")]
    pub aff_max_per_user_nano_cny: i64,
    #[serde(default)]
    pub(crate) rewards: crate::rewards::RewardSettings,
    #[serde(default = "default_true")]
    pub registration_enabled: bool,
    #[serde(default)]
    pub email_verify_enabled: bool,
    #[serde(default)]
    pub email_whitelist_enabled: bool,
    #[serde(default = "default_allowed_email_domains")]
    pub email_allowed_domains: Vec<String>,
    #[serde(default = "default_true")]
    pub email_alias_dedup_enabled: bool,
    #[serde(default)]
    pub default_user_balance_nano_cny: i64,
    #[serde(default = "default_user_concurrency_value")]
    pub default_user_concurrency_limit: u32,
    #[serde(default)]
    pub default_user_rpm_limit: u32,
    #[serde(default)]
    pub smtp: SmtpSettings,
    #[serde(default)]
    pub payment: PaymentSettings,
    #[serde(default)]
    pub panel_rate_limit: PanelRateLimitSettings,
    #[serde(default)]
    pub rectifier: RectifierSettings,
    #[serde(default)]
    pub risk_control: RiskControlSettings,
    #[serde(default)]
    pub upstream_rate_probe: UpstreamRateProbeSettings,
    #[serde(default)]
    pub(crate) channel_balance_alert: ChannelBalanceAlertSettings,
    #[serde(default)]
    pub(crate) notification_admin_ids: BTreeSet<Uuid>,
    #[serde(default = "default_channel_cache_min_hit_pct")]
    pub channel_cache_min_hit_pct: u8,
    #[serde(default)]
    pub(crate) channel_cache_excluded_user_ids: BTreeSet<Uuid>,
    #[serde(default)]
    pub openai_codex_client_version: String,
    #[serde(default)]
    pub openai_codex_client_version_synced: String,
    #[serde(default = "default_true")]
    pub openai_codex_version_auto_sync_enabled: bool,
    #[serde(default)]
    pub openai_codex_version_synced_at: Option<DateTime<Utc>>,
}

impl Default for SiteSettings {
    fn default() -> Self {
        Self {
            site_name: "Refract".to_string(),
            site_title: String::new(),
            site_subtitle: "全协议 AI 中转网关".to_string(),
            site_logo_data_url: String::new(),
            contact_text: String::new(),
            status_page_url: String::new(),
            primary_api_url: String::new(),
            extra_endpoints: Vec::new(),
            aff_enabled: true,
            aff_rate_bps: default_aff_rate_bps(),
            aff_max_per_user_nano_cny: default_aff_cap(),
            rewards: Default::default(),
            registration_enabled: true,
            email_verify_enabled: false,
            email_whitelist_enabled: false,
            email_allowed_domains: default_allowed_email_domains(),
            email_alias_dedup_enabled: true,
            default_user_balance_nano_cny: 0,
            default_user_concurrency_limit: default_user_concurrency_value(),
            default_user_rpm_limit: 0,
            smtp: SmtpSettings::default(),
            payment: PaymentSettings::default(),
            panel_rate_limit: PanelRateLimitSettings::default(),
            rectifier: RectifierSettings::default(),
            risk_control: RiskControlSettings::default(),
            upstream_rate_probe: UpstreamRateProbeSettings::default(),
            channel_balance_alert: ChannelBalanceAlertSettings::default(),
            notification_admin_ids: BTreeSet::new(),
            channel_cache_min_hit_pct: default_channel_cache_min_hit_pct(),
            channel_cache_excluded_user_ids: BTreeSet::new(),
            openai_codex_client_version: String::new(),
            openai_codex_client_version_synced: String::new(),
            openai_codex_version_auto_sync_enabled: true,
            openai_codex_version_synced_at: None,
        }
    }
}

pub fn effective_codex_client_version(settings: &SiteSettings) -> String {
    if let Some(v) = normalize_codex_client_version(&settings.openai_codex_client_version)
        && compare_codex_versions(&v, CODEX_UPSTREAM_MIN_VERSION) != std::cmp::Ordering::Less
    {
        return v;
    }
    if let Some(v) = normalize_codex_client_version(&settings.openai_codex_client_version_synced)
        && compare_codex_versions(&v, CODEX_UPSTREAM_MIN_VERSION) != std::cmp::Ordering::Less
    {
        return v;
    }
    DEFAULT_CODEX_CLIENT_VERSION.to_string()
}

pub fn sync_runtime_codex_version(settings: &SiteSettings) {
    let eff = effective_codex_client_version(settings);
    set_codex_client_version(Some(&eff));
}


/// Safe public site metadata returned on unauthenticated `/api/public/catalog`.
#[derive(Debug, Clone, Serialize)]
pub struct PublicSiteSettings {
    pub site_name: String,
    pub site_title: String,
    pub site_subtitle: String,
    pub site_logo_data_url: String,
    pub contact_text: String,
    pub status_page_url: String,
    pub primary_api_url: String,
    pub extra_endpoints: Vec<ApiEndpointConfig>,
    pub aff_enabled: bool,
    pub aff_rate_bps: u32,
    pub aff_max_per_user_nano_cny: i64,
    pub rewards_enabled: bool,
    pub registration_enabled: bool,
    pub email_verify_enabled: bool,
    pub email_whitelist_enabled: bool,
    pub email_allowed_domains: Vec<String>,
    pub alipay_enabled: bool,
    pub alipay_min_amount_cny: f64,
    pub alipay_max_amount_cny: f64,
    pub payment_enabled: bool,
    pub enabled_provider_types: Vec<String>,
    pub payment_help_text: String,
    pub payment_help_image_url: String,
}

impl From<&SiteSettings> for PublicSiteSettings {
    fn from(s: &SiteSettings) -> Self {
        let has_active_provider = s.payment.providers.iter().any(|p| {
            p.enabled && s.payment.enabled_provider_types.iter().any(|t| t == &p.provider_type)
        });
        let payment_enabled = s.payment.enabled && (has_active_provider || !s.payment.alipay_app_id.trim().is_empty());
        Self {
            site_name: s.site_name.clone(),
            site_title: s.site_title.clone(),
            site_subtitle: s.site_subtitle.clone(),
            site_logo_data_url: s.site_logo_data_url.clone(),
            contact_text: s.contact_text.clone(),
            status_page_url: s.status_page_url.clone(),
            primary_api_url: s.primary_api_url.clone(),
            extra_endpoints: s.extra_endpoints.clone(),
            aff_enabled: s.aff_enabled,
            aff_rate_bps: s.aff_rate_bps,
            aff_max_per_user_nano_cny: s.aff_max_per_user_nano_cny,
            rewards_enabled: s.rewards.enabled,
            registration_enabled: s.registration_enabled,
            email_verify_enabled: s.email_verify_enabled,
            email_whitelist_enabled: s.email_whitelist_enabled,
            email_allowed_domains: s.email_allowed_domains.clone(),
            alipay_enabled: s.payment.enabled && s.payment.alipay_enabled,
            alipay_min_amount_cny: s.payment.alipay_min_amount_cny,
            alipay_max_amount_cny: s.payment.alipay_max_amount_cny,
            payment_enabled,
            enabled_provider_types: s.payment.enabled_provider_types.clone(),
            payment_help_text: s.payment.help_text.clone(),
            payment_help_image_url: s.payment.help_image_data_url.clone(),
        }
    }
}

/// Admin settings response masking SMTP password & payment provider secrets.
#[derive(Debug, Clone, Serialize)]
pub struct AdminSiteSettingsView {
    pub site_name: String,
    pub site_title: String,
    pub site_subtitle: String,
    pub site_logo_data_url: String,
    pub contact_text: String,
    pub status_page_url: String,
    pub primary_api_url: String,
    pub extra_endpoints: Vec<ApiEndpointConfig>,
    pub aff_enabled: bool,
    pub aff_rate_bps: u32,
    pub aff_max_per_user_nano_cny: i64,
    pub(crate) rewards: crate::rewards::RewardSettings,
    pub registration_enabled: bool,
    pub email_verify_enabled: bool,
    pub email_whitelist_enabled: bool,
    pub email_allowed_domains: Vec<String>,
    pub email_alias_dedup_enabled: bool,
    pub default_user_balance_nano_cny: i64,
    pub default_user_concurrency_limit: u32,
    pub default_user_rpm_limit: u32,
    pub smtp: SmtpSettings,
    pub smtp_password_set: bool,
    pub payment: PaymentSettings,
    pub alipay_private_key_set: bool,
    pub panel_rate_limit: PanelRateLimitSettings,
    pub rectifier: RectifierSettings,
    pub risk_control: RiskControlSettings,
    pub upstream_rate_probe: UpstreamRateProbeSettings,
    pub(crate) channel_balance_alert: ChannelBalanceAlertSettings,
    pub(crate) notification_admin_ids: BTreeSet<Uuid>,
    pub channel_cache_min_hit_pct: u8,
    pub(crate) channel_cache_excluded_user_ids: BTreeSet<Uuid>,
    pub openai_codex_client_version: String,
    pub openai_codex_client_version_synced: String,
    pub openai_codex_client_version_effective: String,
    pub openai_codex_version_auto_sync_enabled: bool,
    pub openai_codex_version_synced_at: Option<DateTime<Utc>>,
}

impl From<&SiteSettings> for AdminSiteSettingsView {
    fn from(s: &SiteSettings) -> Self {
        let mut smtp = s.smtp.clone();
        let smtp_password_set = !smtp.password.trim().is_empty();
        smtp.password.clear();
        for (k, v) in crate::smtp::default_email_templates() {
            smtp.email_templates.entry(k).or_insert(v);
        }
        if !smtp.verify_email_subject.trim().is_empty()
            && let Some(reg) = smtp.email_templates.get_mut("register_verify")
            && reg.subject.trim().is_empty()
        {
            reg.subject = smtp.verify_email_subject.clone();
        }
        if !smtp.verify_email_html_template.trim().is_empty()
            && let Some(reg) = smtp.email_templates.get_mut("register_verify")
            && reg.html.trim().is_empty()
        {
            reg.html = smtp.verify_email_html_template.clone();
        }

        let mut payment = s.payment.clone();
        let alipay_private_key_set = !payment.alipay_private_key.trim().is_empty();
        payment.alipay_private_key.clear();
        for p in &mut payment.providers {
            p.private_key_set = !p.private_key.trim().is_empty();
            p.merchant_key_set = !p.merchant_key.trim().is_empty();
            p.private_key.clear();
            p.merchant_key.clear();
        }

        Self {
            site_name: s.site_name.clone(),
            site_title: s.site_title.clone(),
            site_subtitle: s.site_subtitle.clone(),
            site_logo_data_url: s.site_logo_data_url.clone(),
            contact_text: s.contact_text.clone(),
            status_page_url: s.status_page_url.clone(),
            primary_api_url: s.primary_api_url.clone(),
            extra_endpoints: s.extra_endpoints.clone(),
            aff_enabled: s.aff_enabled,
            aff_rate_bps: s.aff_rate_bps,
            aff_max_per_user_nano_cny: s.aff_max_per_user_nano_cny,
            rewards: s.rewards.clone(),
            registration_enabled: s.registration_enabled,
            email_verify_enabled: s.email_verify_enabled,
            email_whitelist_enabled: s.email_whitelist_enabled,
            email_allowed_domains: s.email_allowed_domains.clone(),
            email_alias_dedup_enabled: s.email_alias_dedup_enabled,
            default_user_balance_nano_cny: s.default_user_balance_nano_cny,
            default_user_concurrency_limit: s.default_user_concurrency_limit,
            default_user_rpm_limit: s.default_user_rpm_limit,
            smtp,
            smtp_password_set,
            payment,
            alipay_private_key_set,
            panel_rate_limit: s.panel_rate_limit.clone(),
            rectifier: s.rectifier.clone(),
            risk_control: s.risk_control.clone(),
            upstream_rate_probe: s.upstream_rate_probe.clone(),
            channel_balance_alert: s.channel_balance_alert.clone(),
            notification_admin_ids: s.notification_admin_ids.clone(),
            channel_cache_min_hit_pct: s.channel_cache_min_hit_pct,
            channel_cache_excluded_user_ids: s.channel_cache_excluded_user_ids.clone(),
            openai_codex_client_version: s.openai_codex_client_version.clone(),
            openai_codex_client_version_synced: s.openai_codex_client_version_synced.clone(),
            openai_codex_client_version_effective: effective_codex_client_version(s),
            openai_codex_version_auto_sync_enabled: s.openai_codex_version_auto_sync_enabled,
            openai_codex_version_synced_at: s.openai_codex_version_synced_at,
        }
    }
}

/// Normalizes an email address into its canonical inbox identity (LinkSyncx alias dedup):
/// - Lowercases, trims, and strips FQDN trailing dot on domain.
/// - Strips local `+suffix` (`idx > 0`).
/// - For Gmail family (`gmail.com` / `googlemail.com`), removes dots in local part and folds to `gmail.com`.
pub fn normalize_email_for_alias_dedup(email: &str) -> String {
    let trimmed = email.trim().to_ascii_lowercase();
    let Some(at) = trimmed.rfind('@') else {
        return trimmed;
    };
    if at == 0 || at + 1 >= trimmed.len() {
        return trimmed;
    }
    let raw_local = &trimmed[..at];
    let raw_domain = trimmed[at + 1..].trim_end_matches('.');
    if raw_domain.is_empty() {
        return trimmed;
    }
    let mut local = match raw_local.find('+') {
        Some(idx) if idx > 0 => raw_local[..idx].to_string(),
        _ => raw_local.to_string(),
    };
    let domain = if raw_domain == "gmail.com" || raw_domain == "googlemail.com" {
        local = local.replace('.', "");
        "gmail.com"
    } else {
        raw_domain
    };
    format!("{local}@{domain}")
}

/// Checks whether an email matches the configured domain whitelist (supports exact `@gmail.com` / `gmail.com` or wildcard `*.edu.cn`).
pub fn is_email_domain_allowed(email: &str, allowed_domains: &[String]) -> bool {
    let normalized: Vec<String> = allowed_domains
        .iter()
        .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if normalized.is_empty() {
        return true;
    }
    let trimmed = email.trim().to_ascii_lowercase();
    let Some(at) = trimmed.rfind('@') else {
        return false;
    };
    if at == 0 || at + 1 >= trimmed.len() || trimmed[..at].contains('@') {
        return false;
    }
    let domain = trimmed[at + 1..].trim_end_matches('.');
    if domain.is_empty() {
        return false;
    }
    normalized.iter().any(|allowed| {
        if let Some(base) = allowed.strip_prefix("*.") {
            domain == base || domain.ends_with(&format!(".{base}"))
        } else {
            domain == allowed
        }
    })
}

#[derive(Debug, Clone)]
pub struct EmailVerifyCodeEntry {
    pub code: String,
    pub sent_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CyberBlockedSession {
    pub session_key: String,
    pub api_key_id: Uuid,
    pub reason: String,
    pub blocked_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpstreamProbeAccountResult {
    pub account_id: String,
    pub account_name: String,
    pub status: String, // "synced" | "ok" | "unsupported" | "failed"
    pub previous_bps: u32,
    pub synced_bps: Option<u32>,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpstreamProbeRuntimeStatus {
    pub last_run_at: Option<DateTime<Utc>>,
    pub probed_count: usize,
    pub synced_count: usize,
    pub results: Vec<UpstreamProbeAccountResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnouncementRecord {
    pub id: String,
    pub title: String,
    pub content_markdown: String,
    pub status: String,      // "draft" | "published" | "archived"
    pub notify_mode: String, // "silent" | "popup"
    #[serde(default)]
    pub starts_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub ends_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffInviteRecord {
    pub id: String,
    pub inviter_id: Uuid,
    pub invitee_id: Uuid,
    pub invitee_username: String,
    #[serde(default)]
    pub invitee_email: Option<String>,
    pub aff_code: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffCommissionRecord {
    pub id: String,
    pub inviter_id: Uuid,
    pub invitee_id: Uuid,
    pub invitee_username: String,
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_order_id: Option<Uuid>,
    pub recharge_nano_cny: i64,
    pub commission_nano_cny: i64,
    pub created_at: DateTime<Utc>,
}

impl AffCommissionRecord {
    fn is_online_payment(&self) -> bool {
        matches!(self.source_kind.as_str(), "online_recharge" | "payment")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AffiliateRepairReport {
    pub applied: bool,
    pub bindings_repaired: usize,
    pub code_changes: usize,
    pub payouts: usize,
    pub commission_nano_cny: i64,
    pub inviter_totals_nano_cny: BTreeMap<String, i64>,
    pub review: BTreeMap<Uuid, String>,
    pub rate_bps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffTransferRecord {
    pub id: String,
    pub tenant_id: Uuid,
    pub amount_nano_cny: i64,
    pub balance_after_nano_cny: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentOrderRecord {
    pub id: Uuid,
    pub out_trade_no: String,
    #[serde(default)]
    pub trade_no: Option<String>,
    pub tenant_id: Uuid,
    pub username: String,
    #[serde(default)]
    pub email: Option<String>,
    pub provider_id: String,
    pub provider_name: String,
    pub provider_type: String,
    pub amount_nano_cny: i64,
    pub amount_cny: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wechat_collection: Option<crate::wechat_payment::Collection>,
    /// "pending" | "paid" | "cancelled" | "expired" | "refunding" | "refunded" | "refund_failed"
    pub status: String,
    #[serde(default)]
    pub qr_code: Option<String>,
    #[serde(default)]
    pub pay_url: Option<String>,
    #[serde(default)]
    pub notify_url: String,
    #[serde(default)]
    pub refund_amount_nano_cny: i64,
    #[serde(default)]
    pub refund_reason: Option<String>,
    #[serde(default)]
    pub refunded_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub force_refund: bool,
    #[serde(default)]
    pub refund_error: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub paid_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

impl PaymentOrderRecord {
    fn eligible_for_commission(&self) -> bool {
        self.status == "paid" && self.refund_amount_nano_cny == 0
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SitePersistBlob {
    #[serde(default)]
    site_settings: SiteSettings,
    #[serde(default)]
    announcements: Vec<AnnouncementRecord>,
    #[serde(default)]
    aff_invites: Vec<AffInviteRecord>,
    #[serde(default)]
    aff_commissions: Vec<AffCommissionRecord>,
    #[serde(default)]
    aff_transfers: Vec<AffTransferRecord>,
    #[serde(default)]
    tenant_aff: HashMap<Uuid, (String, Option<Uuid>, i64, i64)>,
    #[serde(default)]
    payment_orders: Vec<PaymentOrderRecord>,
    #[serde(default)]
    wechat_payment: crate::wechat_payment::Journal,
    #[serde(default)]
    reward_wallets: HashMap<Uuid, crate::rewards::RewardWallet>,
    #[serde(default)]
    subscription_costs: Vec<crate::subscription_cost::SubscriptionCost>,
    #[serde(default)]
    subscription_cost_plans: HashMap<String, crate::subscription_cost::SubscriptionCostPlan>,
    #[serde(default)]
    tenant_allow_self_accounts: HashMap<Uuid, bool>,
    #[serde(default)]
    groups: Vec<GroupConfig>,
    #[serde(default)]
    deleted_groups: HashMap<String, GroupConfig>,
    #[serde(default)]
    accounts: HashMap<String, AccountAdminRecord>,
    #[serde(default)]
    deleted_accounts: HashMap<String, AccountAdminRecord>,
    #[serde(default)]
    account_credentials: HashMap<String, AccountCredential>,
    #[serde(default)]
    tenants: HashMap<Uuid, TenantRecord>,
    #[serde(default)]
    tenant_password_hashes: HashMap<Uuid, String>,
    #[serde(default)]
    revoked_sessions: HashMap<String, i64>,
    #[serde(default)]
    api_keys: HashMap<String, ApiKeyRecord>,
    #[serde(default)]
    pricing_rules: Vec<refract_store::ModelPriceRule>,
    #[serde(default)]
    redeem_codes: HashMap<String, RedeemCodeRecord>,
    #[serde(default)]
    balance_ledger: Vec<BalanceLedgerEntry>,
    #[serde(default)]
    managed_proxies: Vec<ManagedProxyRecord>,
    #[serde(default)]
    clash_subscriptions: Vec<ClashSubscriptionRecord>,
    #[serde(default)]
    channel_stats: HashMap<String, ChannelMonitorStats>,
    #[serde(default)]
    log_retention_days: Option<i64>,
    #[serde(default)]
    error_passthrough_rules: Vec<ErrorPassthroughRule>,
}

pub fn generate_aff_code(tenant_id: Uuid) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"refract:aff:v1:");
    hasher.update(tenant_id.as_bytes());
    let digest = hasher.finalize();
    format!("RF{:02X}{:02X}{:02X}", digest[0], digest[1], digest[2])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantRecord {
    pub id: Uuid,
    pub username: String,
    pub email: Option<String>,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    #[serde(default)]
    pub session_revision: u64,
    pub role: String,
    pub balance_nano_cny: i64,
    #[serde(default)]
    pub balance_alert: BalanceAlertSettings,
    pub rate_multiplier_bps: u32,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub allowed_exclusive_groups: Vec<String>,
    #[serde(default)]
    pub restrict_public_groups: bool,
    #[serde(default)]
    pub allowed_public_groups: Vec<String>,
    #[serde(default)]
    pub group_multipliers_bps: BTreeMap<String, u32>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default = "default_user_concurrency")]
    pub concurrency_limit: Option<u32>,
    #[serde(default)]
    pub aff_code: String,
    #[serde(default)]
    pub invited_by: Option<Uuid>,
    #[serde(default)]
    pub aff_balance_nano_cny: i64,
    #[serde(default)]
    pub aff_total_earned_nano_cny: i64,
    #[serde(default)]
    pub allow_self_accounts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceAlertSettings {
    pub enabled: bool,
    pub threshold_nano_cny: i64,
    #[serde(flatten)]
    pub(crate) cycle: BalanceAlertCycle,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct BalanceAlertCycle {
    #[serde(default)]
    pub(crate) pending_since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub(crate) notified: bool,
}

impl BalanceAlertCycle {
    fn is_idle(&self) -> bool {
        self.pending_since.is_none() && !self.notified
    }

    pub(crate) fn observe(&mut self, below_threshold: bool, queue_if_low: bool) {
        if !below_threshold {
            *self = Self::default();
        } else if queue_if_low && self.is_idle() {
            self.pending_since = Some(Utc::now());
        }
    }

    pub(crate) fn due(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.pending_since.filter(|since| !self.notified && *since <= now)
    }

    pub(crate) fn complete(&mut self, since: DateTime<Utc>, sent: bool) -> bool {
        if self.pending_since != Some(since) {
            return false;
        }
        self.notified = sent;
        self.pending_since = (!sent).then(|| Utc::now() + chrono::Duration::minutes(5));
        true
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ChannelBalanceAlertSettings {
    pub enabled: bool,
    pub threshold_nano_cny: i64,
    pub usd_to_cny: f64,
}

impl Default for ChannelBalanceAlertSettings {
    fn default() -> Self {
        Self { enabled: true, threshold_nano_cny: 10 * NANO_PER_CNY, usd_to_cny: 6.7 }
    }
}

impl ChannelBalanceAlertSettings {
    pub(crate) fn balance_nano_cny(&self, account: &AccountAdminRecord) -> Option<i64> {
        if account.owner_tenant_id.is_some() || !account.enabled || account.last_balance_error.is_some() {
            return None;
        }
        let result = account.last_balance.as_ref().filter(|result| !result.unlimited)?;
        let probe = account.balance_probe.as_ref();
        let template = probe.and_then(|probe| probe.template.as_deref());
        let remaining = if matches!(template, Some("sub2api" | "linksyncx"))
            && (result.raw["mode"] == "quota_limited" || result.raw["subscription"].is_object())
        {
            // A wallet balance, when returned, is independent of Key and subscription limits.
            let divisor = probe.map(|probe| probe.unit_divisor).filter(|divisor| *divisor != 0.0).unwrap_or(1.0);
            refract_upstream::probe::extract_json_number(&result.raw, "balance").map(|balance| balance / divisor)
        } else {
            result.remaining
        }.filter(|amount| amount.is_finite())?;
        let currency = result.currency.as_deref()
            .or_else(|| result.raw["currency"].as_str())
            .or_else(|| result.raw["unit"].as_str())
            .or_else(|| match template {
                Some("deepseek") => result.raw["balance_infos"][0]["currency"].as_str(),
                Some("kimi") => result.raw["data"]["currency"].as_str(),
                _ => None,
            })?;
        let rate = match currency.trim().to_ascii_uppercase().as_str() {
            "CNY" | "RMB" => 1.0,
            "USD" => self.usd_to_cny,
            _ => return None,
        };
        Some((remaining * rate * NANO_PER_CNY as f64).round() as i64)
    }

    pub(crate) fn observe(&self, account: &mut AccountAdminRecord) {
        if !self.enabled {
            account.balance_alert_cycle.pending_since = None;
        }
        if let Some(balance) = self.balance_nano_cny(account) {
            account.balance_alert_cycle.observe(balance < self.threshold_nano_cny, self.enabled);
        }
    }
}

impl Default for BalanceAlertSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_nano_cny: 5 * NANO_PER_CNY,
            cycle: BalanceAlertCycle::default(),
        }
    }
}

impl TenantRecord {
    pub(crate) fn admin_notification_email(&self) -> Option<&str> {
        self.email.as_deref().map(str::trim).filter(|email| {
            self.active && self.role == "admin" && crate::smtp::valid_smtp_recipient(email)
        })
    }

    pub(crate) fn adjust_balance(&mut self, delta: i64) {
        self.balance_nano_cny += delta;
        self.update_balance_alert(delta < 0);
    }

    pub(crate) fn update_balance_alert(&mut self, queue_if_low: bool) {
        let alert = &mut self.balance_alert;
        alert.cycle.observe(alert.enabled && self.balance_nano_cny < alert.threshold_nano_cny, queue_if_low);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceLedgerEntry {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub delta_nano_cny: i64,
    pub balance_after_nano_cny: i64,
    pub kind: String,
    pub reason: String,
    pub ref_id: String,
    pub created_at: DateTime<Utc>,
}

impl BalanceLedgerEntry {
    // Internal references are idempotency keys. Only return the public ledger ID for compensation.
    pub(crate) fn display_entry(&self) -> Self {
        let mut view = self.clone();
        view.kind = self.display_kind().to_owned();
        if view.kind == "compensation" {
            view.reason = if self.reason.contains("缓存") || self.ref_id.contains("low-cache") {
                "低缓存补偿"
            } else {
                "余额补偿"
            }.into();
            view.ref_id = self.id.to_string();
        } else if view.reason == "admin_adjust" {
            view.reason = "人工调整".into();
        }
        view
    }

    pub(crate) fn display_kind(&self) -> &str {
        if self.ref_id.starts_with("compensation:") {
            return "compensation";
        }

        if self.kind == "recharge"
            && self.delta_nano_cny > 0
            && (self.ref_id.starts_with("pay:") || self.ref_id.starts_with("alipay:"))
        {
            "payment"
        } else {
            &self.kind
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub tenant_id: Uuid,
    pub username: String,
    pub email: Option<String>,
    pub role: String,
    pub session_revision: u64,
}

pub(crate) fn use_provider_oauth_endpoint(credential: &mut AccountCredential) {
    if let AccountCredential::OAuth { provider, state } = credential {
        state.token_url = match provider {
            refract_upstream::OAuthProvider::ChatGptCodex => "https://auth.openai.com/oauth/token",
            refract_upstream::OAuthProvider::Claude => "https://platform.claude.com/v1/oauth/token",
            refract_upstream::OAuthProvider::Gemini =>
                refract_upstream::auth::GOOGLE_OAUTH_TOKEN_URL,
            refract_upstream::OAuthProvider::Antigravity =>
                refract_upstream::antigravity::TOKEN_URL,
        }.to_string();
    }
}

fn legacy_password_digest(raw: &str) -> String {
    hash_secret(&format!("refract:pw:v1:{raw}"))
}

const PASSWORD_HASH_PREFIX: &str = "bcrypt-sha256:";

fn encode_password(password: &str) -> Result<String, CanonicalError> {
    bcrypt::hash(legacy_password_digest(password), 12)
        .map(|hash| format!("{PASSWORD_HASH_PREFIX}{hash}"))
        .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "无法保存密码"))
}

pub(crate) async fn hash_password(password: &str) -> Result<String, CanonicalError> {
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || encode_password(&password)).await
        .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "无法保存密码"))?
}

pub(crate) fn is_legacy_bcrypt(hash: &str) -> bool {
    let bytes = hash.as_bytes();
    bytes.len() == 60
        && matches!(&bytes[..4], b"$2a$" | b"$2b$" | b"$2y$")
        && bytes[4..6].iter().all(u8::is_ascii_digit)
        && (b"04".as_slice()..=b"14".as_slice()).contains(&&bytes[4..6])
        && bytes[6] == b'$'
        && bytes[7..].iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/'))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub group_id: Uuid,
    pub group_slug: String,
    pub name: String,
    pub key_prefix: String,
    pub key_hash: String,
    #[serde(default)]
    pub reward_key: bool,
    pub quota_nano_cny: Option<i64>,
    pub spent_nano_cny: i64,
    pub concurrency_limit: Option<u32>,
    pub rpm_limit: Option<u32>,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default = "default_fixed_routing")]
    pub routing_mode: String,
    #[serde(default)]
    pub allowed_models: Vec<String>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub raw_key: Option<String>,
    /// Optional explicit self-added account IDs when `routing_mode` is `"self_only"` or `"self_first"`.
    #[serde(default)]
    pub self_account_ids: Vec<String>,
}

impl ApiKeyRecord {
    pub fn creation_time(&self) -> Option<DateTime<Utc>> {
        self.created_at.or_else(|| {
            let (seconds, nanos) = self.id.get_timestamp()?.to_unix();
            DateTime::from_timestamp(i64::try_from(seconds).ok()?, nanos)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedeemCodeRecord {
    pub code_prefix: String,
    pub code_hash: String,
    pub amount_nano_cny: i64,
    pub used_by_tenant_id: Option<Uuid>,
    pub used_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destroyed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sealed_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioJobRefImage {
    pub name: String,
    pub src: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioJobRecord {
    pub id: String,
    pub tenant_id: Uuid,
    pub status: String, // "pending" | "completed" | "failed"
    pub model: String,
    pub prompt: String,
    pub revised_prompt: Option<String>,
    pub size: String,
    pub quality: String,
    pub n: u32,
    pub complexity: Option<String>,
    pub output_format: Option<String>,
    pub background: Option<String>,
    pub moderation: Option<String>,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub thinking_level: Option<String>,
    pub source: String,
    pub key_name: String,
    pub reference_images: Vec<StudioJobRefImage>,
    pub images: Vec<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
    #[serde(skip)]
    pub started: Option<std::time::Instant>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug)]
pub struct LocalRuntimeRecords {
    pub groups: Vec<GroupConfig>,
    pub accounts: HashMap<String, AccountAdminRecord>,
    pub runtimes: HashMap<String, UpstreamAccountRuntime>,
    pub tenants: HashMap<Uuid, TenantRecord>,
    pub api_keys: HashMap<String, ApiKeyRecord>,
    pub redeem_codes: HashMap<String, RedeemCodeRecord>,
    pub revoked_sessions: HashMap<String, i64>,
    pub channel_stats: HashMap<String, ChannelMonitorStats>,
    pub studio_jobs: HashMap<String, StudioJobRecord>,
    pub deleted_groups: HashMap<String, GroupConfig>,
    pub deleted_accounts: HashMap<String, AccountAdminRecord>,
    pub deleted_tenants: HashMap<Uuid, TenantRecord>,
    pub deleted_prices: HashMap<String, ModelPriceRule>,
    pub balance_ledger: Vec<BalanceLedgerEntry>,
    pub managed_proxies: Vec<ManagedProxyRecord>,
    pub clash_subscriptions: Vec<ClashSubscriptionRecord>,
    pub log_retention_days: i64,
    pub site_settings: SiteSettings,
    pub announcements: Vec<AnnouncementRecord>,
    pub aff_invites: Vec<AffInviteRecord>,
    pub aff_commissions: Vec<AffCommissionRecord>,
    pub aff_transfers: Vec<AffTransferRecord>,
    pub payment_orders: Vec<PaymentOrderRecord>,
    pub(crate) wechat_payment: crate::wechat_payment::Journal,
    pub(crate) reward_wallets: HashMap<Uuid, crate::rewards::RewardWallet>,
    pub(crate) subscription_costs: Vec<crate::subscription_cost::SubscriptionCost>,
    pub(crate) subscription_cost_plans: HashMap<String, crate::subscription_cost::SubscriptionCostPlan>,
    pub error_passthrough_rules: Vec<ErrorPassthroughRule>,
}

impl LocalRuntimeRecords {
    pub(crate) fn prune_user_group_multipliers(&mut self) -> bool {
        let keys = group_multiplier_keys(&self.groups);
        let mut changed = false;
        for tenant in self.tenants.values_mut().chain(self.deleted_tenants.values_mut()) {
            let previous_count = tenant.group_multipliers_bps.len();
            tenant.group_multipliers_bps.retain(|key, _| keys.contains(key.as_str()));
            changed |= tenant.group_multipliers_bps.len() != previous_count;
        }
        changed
    }

    pub(crate) fn admin_notification_recipients(&self) -> impl Iterator<Item = (Uuid, &str)> {
        self.site_settings.notification_admin_ids.iter().filter_map(|id| {
            Some((*id, self.tenants.get(id)?.admin_notification_email()?))
        })
    }
}

pub(crate) fn group_multiplier_keys(groups: &[GroupConfig]) -> HashSet<&str> {
    groups.iter().flat_map(|group| [group.id.as_str(), group.slug.as_str()]).collect()
}

impl Default for LocalRuntimeRecords {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            accounts: HashMap::new(),
            runtimes: HashMap::new(),
            tenants: HashMap::new(),
            api_keys: HashMap::new(),
            redeem_codes: HashMap::new(),
            revoked_sessions: HashMap::new(),
            channel_stats: HashMap::new(),
            studio_jobs: HashMap::new(),
            deleted_groups: HashMap::new(),
            deleted_accounts: HashMap::new(),
            deleted_tenants: HashMap::new(),
            deleted_prices: HashMap::new(),
            balance_ledger: Vec::new(),
            managed_proxies: Vec::new(),
            clash_subscriptions: Vec::new(),
            log_retention_days: 30,
            site_settings: SiteSettings::default(),
            announcements: Vec::new(),
            aff_invites: Vec::new(),
            aff_commissions: Vec::new(),
            aff_transfers: Vec::new(),
            payment_orders: Vec::new(),
            wechat_payment: Default::default(),
            reward_wallets: HashMap::new(),
            subscription_costs: Vec::new(),
            subscription_cost_plans: HashMap::new(),
            error_passthrough_rules: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub router: Arc<RouterEngine>,
    pub driver: Arc<UpstreamDriver>,
    pub creds: Arc<CredentialManager>,
    pub clients: Arc<HttpClientPool>,
    pub cache: Arc<HotCache>,
    pub ledger: Arc<RwLock<Option<LedgerWorkerHandle>>>,
    pub mem_logs: Arc<InMemoryLedgerSink>,
    pub(crate) group_status_samples: Arc<tokio::sync::Mutex<HashMap<&'static str, Arc<crate::routes::GroupStatusSample>>>>,
    pub(crate) model_token_estimates: Arc<tokio::sync::Mutex<Option<crate::routes::ModelTokenEstimateSnapshot>>>,
    pub(crate) fingerprint_bank: crate::fingerprint::Bank,
    pub(crate) public_performance: crate::public_performance::PerformanceCache,
    pub(crate) group_picker_cache: Arc<RwLock<HashMap<Uuid, crate::group_cache::CacheSnapshot>>>,
    pub records: Arc<RwLock<LocalRuntimeRecords>>,
    pub pg: Option<PgStore>,
    pub redis: Option<RedisCoordinator>,
    pub mihomo: Option<MihomoController>,
    pub(crate) managed_clash: Option<Arc<crate::clash::ClashRuntime>>,
    pub admin_token: String,
    pub(crate) node_name: Option<String>,
    pub(crate) node_control: crate::node_control::NodeControl,
    pub web_dir: Option<PathBuf>,
    pub site_state_path: Option<PathBuf>,
    site_persist_lock: Arc<Mutex<()>>,
    model_protocols_dirty: Arc<AtomicBool>,
    account_inflight: Arc<std::sync::Mutex<HashMap<String, AccountConcurrency>>>,
    pub(crate) key_inflight: Arc<std::sync::Mutex<HashMap<Uuid, u32>>>,
    pub(crate) reward_holds: crate::rewards::RewardHolds,
    pub oauth_sessions: Arc<std::sync::Mutex<HashMap<String, OAuthPkceSession>>>,
    pub(crate) open_design_sessions: Arc<std::sync::Mutex<HashMap<String, OpenDesignDeviceSession>>>,
    pub email_verify_codes: Arc<RwLock<HashMap<String, EmailVerifyCodeEntry>>>,
    pub password_reset_codes: Arc<RwLock<HashMap<String, EmailVerifyCodeEntry>>>,
    pub cancel_rate_windows: Arc<RwLock<HashMap<Uuid, VecDeque<Instant>>>>,
    pub(crate) wechat: Arc<crate::wechat_payment::Runtime>,
    pub payment_rr_counter: Arc<std::sync::atomic::AtomicUsize>,
    pub panel_rate_windows: Arc<RwLock<HashMap<String, VecDeque<Instant>>>>,
    pub cyber_blocked_sessions: Arc<RwLock<HashMap<String, CyberBlockedSession>>>,
    pub upstream_probe_status: Arc<RwLock<UpstreamProbeRuntimeStatus>>,
    pub async_image_tasks: Arc<RwLock<HashMap<String, AsyncImageTaskRecord>>>,
    pub image_batches: Arc<RwLock<HashMap<String, ImageBatchRecord>>>,
}

struct AccountOAuthRefresher {
    clients: Arc<HttpClientPool>,
    records: Arc<RwLock<LocalRuntimeRecords>>,
}

#[async_trait::async_trait]
impl OAuthRefresher for AccountOAuthRefresher {
    async fn refresh(
        &self,
        provider: OAuthProvider,
        current: &OAuthTokenState,
    ) -> Result<OAuthTokenState, CanonicalError> {
        HttpOAuthRefresher::default().refresh(provider, current).await
    }

    async fn refresh_for_account(
        &self,
        account_id: &str,
        provider: OAuthProvider,
        current: &OAuthTokenState,
    ) -> Result<OAuthTokenState, CanonicalError> {
        let runtime = self.records.read().await.runtimes.get(account_id).cloned()
            .ok_or_else(|| CanonicalError::bad_request("OAuth 渠道配置已移除"))?;
        if runtime.public_only {
            refract_upstream::proxy::validate_public_url(&current.token_url)?;
        }
        let client = runtime.oauth_client(&self.clients).await?;
        HttpOAuthRefresher::with_client(client).refresh(provider, current).await
    }
}

impl AppState {
    // Upgraded WebSocket sessions and detached image jobs outlive Axum's HTTP drain.
    // The container supervisor enforces the overall 30-second deadline.
    pub async fn drain_active_generations(&self) {
        if !self.node_control.draining() { return; }
        loop {
            let busy = !self.key_inflight.lock().expect("key inflight lock").is_empty();
            if !busy && !self.records.read().await.studio_jobs.values().any(|job| job.status == "pending") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn begin_shutdown(&self) {
        self.node_control.begin_shutdown();
    }

    pub fn start_node_control(&self) {
        self.node_control.spawn_refresh();
    }

    pub(crate) async fn observe_model_protocol(
        &self,
        runtime: &UpstreamAccountRuntime,
        model: &str,
        protocol: &'static str,
        stream: Option<bool>,
    ) -> Option<ProtocolObservation> {
        if model.is_empty() || model.len() > 256 || model.contains('*') {
            return None;
        }
        let (previous, modes) = {
            let guard = self.records.read().await;
            let account = guard.accounts.get(&runtime.account_id)?;
            (account.model_protocol_status(model, protocol).cloned(), account.protocol_modes(model, protocol))
        };
        Some(ProtocolObservation {
            previous, modes, stream,
            runtime: runtime.clone(),
            credential: self.creds.get(&runtime.account_id).await?,
            model: model.into(),
            protocol,
        })
    }

    pub async fn flush_model_protocol_observations(&self) {
        if self.model_protocols_dirty.swap(false, Ordering::AcqRel) {
            self.persist_site_state().await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn select_route_account(
        &self,
        request: &RouteRequest,
        excluded: &[String],
        now: Instant,
        sticky: Option<&str>,
        path_suffix: Option<&str>,
        rejected_protocols: Option<&HashMap<String, Vec<Protocol>>>,
        stream: bool,
    ) -> Result<RouteDecision, CanonicalError> {
        let records = self.records.read().await;
        let tool = path_suffix.and_then(NativeWebTool::from_suffix);
        let dedicated = tool.and_then(|tool| {
            let group = records.groups.iter().find(|group| group.id == request.group_id)?;
            configured_web_tool_account(group, tool)
        });
        self.router.select_account_with_protocols(request, excluded, now, sticky, dedicated, |slot, group| {
            let account = records.accounts.get(&slot.id)?;
            if let Some(tool) = tool.filter(|_| dedicated.is_some()) {
                return (account.enabled && account.auth_error.is_none() && account.can_serve_configured_web_tool(tool))
                    .then_some((Protocol::OpenAiChat, ExecutionPath::FastPath));
            }
            let upstream_model = account.upstream_model_for_group(Some(group), &request.requested_model, path_suffix == Some("/compact"));
            if account.owner_tenant_id.is_some() || account.fingerprint_paused(upstream_model) { return None; }
            if let Some(tool) = path_suffix.and_then(NativeWebTool::from_suffix) {
                return account.supports_native_web_tool(tool, upstream_model)
                    .then_some((Protocol::OpenAiChat, ExecutionPath::FastPath));
            }
            let rejected = rejected_protocols.and_then(|protocols| protocols.get(&slot.id))
                .map_or(&[][..], Vec::as_slice);
            let fallback = if path_suffix == Some("/compact") || request.required_account_id.is_some() {
                &[][..]
            } else {
                &group.fallback_protocols
            };
            account.select_available_model_protocol(request.ingress_protocol, fallback, upstream_model, rejected, stream)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn replaced_unavailable_primary(
        &self,
        request: &RouteRequest,
        selected: &RouteDecision,
        failed_primaries: &[String],
        previous_binding: Option<&str>,
        path_suffix: Option<&str>,
        stream: bool,
        requires_responses: bool,
        sell_multiplier_bps: Option<i128>,
    ) -> bool {
        if selected.role == refract_router::AccountRole::Primary && selected.sticky_hit && failed_primaries.is_empty() {
            return false;
        }
        let records = self.records.read().await;
        let now = Utc::now();
        self.router.replaced_unavailable_primary(request, selected, failed_primaries, previous_binding, Instant::now(), |slot, group| {
            let account = records.accounts.get(&slot.id)?;
            if !account.enabled || account.owner_tenant_id.is_some() {
                return None;
            }
            let model = &request.requested_model;
            let upstream = account.upstream_model_for_group(Some(group), model, path_suffix == Some("/compact"));
            let blocked = || account.fingerprint_paused(upstream) || !crate::pipeline::self_account_available(account, model, now);
            if let Some(tool) = path_suffix.and_then(NativeWebTool::from_suffix) {
                return (configured_web_tool_account(group, tool).is_none()
                    && account.supports_native_web_tool(tool, upstream)).then(blocked);
            }
            let group_target = group.mapped_model(model);
            let compact = path_suffix == Some("/compact");
            let explicitly_mapped = resolve_group_channel_mapping(account, model, group_target).is_some()
                || (compact && refract_router::resolve_wildcard_map(&account.compact_model_mapping, model).is_some());
            if !explicitly_mapped && !account_supports_group_model(account, model, group_target) {
                return None;
            }
            if let Some(sell) = sell_multiplier_bps
                && group.min_profit_margin_bps > 0
            {
                let cost = account.model_cost_multipliers_bps.get(model)
                    .or_else(|| account.model_cost_multipliers_bps.get(upstream))
                    .copied().unwrap_or(account.cost_multiplier_bps);
                if sell <= 0 || (sell - i128::from(cost)) * 10_000 / sell < i128::from(group.min_profit_margin_bps) {
                    return None;
                }
            }
            let fallback = if compact { &[][..] } else { &group.fallback_protocols };
            let (protocol, _) = account.select_available_model_protocol(request.ingress_protocol, fallback, upstream, &[], stream)?;
            (!requires_responses || protocol == Protocol::OpenAiResponses).then(blocked)
        })
    }

    pub(crate) async fn require_platform_group(&self, tenant: Uuid, id: Uuid, reward_key: bool) -> Result<(), CanonicalError> {
        let records = self.records.read().await;
        let id = id.to_string();
        let group = records.groups.iter().find(|group| group.id == id);
        let message = match group {
            Some(group) if !group.enabled => "此分组已停用，请在 API 密钥中选择启用的分组",
            None if records.deleted_groups.contains_key(&id) => "此分组已删除，请在 API 密钥中选择其他分组",
            Some(group) if reward_key || records.tenants.get(&tenant).is_some_and(|tenant| user_can_access_group(tenant, group)) => return Ok(()),
            _ => "当前密钥无法访问绑定分组",
        };
        Err(CanonicalError::new(ErrorKind::Forbidden, 403, message))
    }

    /// Creates a self-contained local state (zero DB/Redis dependency) preloaded with
    /// default vendor groups (`openai`, `claude`, `gemini`, `deepseek`) and a local dev tenant/key.
    pub fn new_local(admin_token: impl Into<String>) -> Self {
        let clients = Arc::new(HttpClientPool::default());
        let creds = Arc::new(CredentialManager::new(Arc::new(
            HttpOAuthRefresher::default(),
        )));
        let driver = Arc::new(UpstreamDriver::new(clients.clone(), creds.clone()));
        let router = Arc::new(RouterEngine::default());
        let cache = Arc::new(HotCache::default());
        let mem_logs = Arc::new(InMemoryLedgerSink::default());
        let ledger_handle = spawn_ledger_worker(
            mem_logs.clone(),
            2048,
            50,
            Duration::from_millis(200),
        );

        let mut records = LocalRuntimeRecords::default();
        seed_default_groups(&router, &mut records);
        seed_local_dev_tenant(&mut records, true);
        sync_runtime_codex_version(&records.site_settings);

        Self {
            router,
            driver,
            creds,
            clients,
            cache,
            ledger: Arc::new(RwLock::new(Some(ledger_handle))),
            mem_logs,
            group_status_samples: Default::default(),
            model_token_estimates: Default::default(),
            public_performance: Default::default(),
            fingerprint_bank: Default::default(),
            group_picker_cache: Default::default(),
            records: Arc::new(RwLock::new(records)),
            pg: None,
            redis: None,
            mihomo: None,
            managed_clash: None,
            admin_token: admin_token.into(),
            node_name: None,
            node_control: Default::default(),
            web_dir: None,
            site_state_path: None,
            site_persist_lock: Arc::new(Mutex::new(())),
            model_protocols_dirty: Arc::new(AtomicBool::new(false)),
            account_inflight: Arc::new(std::sync::Mutex::new(HashMap::new())),
            key_inflight: Default::default(),
            reward_holds: Default::default(),
            oauth_sessions: Arc::new(std::sync::Mutex::new(HashMap::new())),
            open_design_sessions: Arc::new(std::sync::Mutex::new(HashMap::new())),
            email_verify_codes: Arc::new(RwLock::new(HashMap::new())),
            password_reset_codes: Arc::new(RwLock::new(HashMap::new())),
            cancel_rate_windows: Arc::new(RwLock::new(HashMap::new())),
            wechat: Arc::new(crate::wechat_payment::Runtime::new(None)),
            payment_rr_counter: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            panel_rate_windows: Arc::new(RwLock::new(HashMap::new())),
            cyber_blocked_sessions: Arc::new(RwLock::new(HashMap::new())),
            upstream_probe_status: Arc::new(RwLock::new(UpstreamProbeRuntimeStatus::default())),
            async_image_tasks: Arc::new(RwLock::new(HashMap::new())),
            image_batches: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn from_config(cfg: &ServerConfig) -> Result<Self, CanonicalError> {
        let node_control = crate::node_control::NodeControl::new(cfg.node_control_dir.as_deref());
        let clients = Arc::new(HttpClientPool::new(cfg.mihomo.clone()));
        let runtime_records = Arc::new(RwLock::new(LocalRuntimeRecords::default()));
        let site_persist_lock = Arc::new(Mutex::new(()));
        let router = Arc::new(RouterEngine::default());
        let cache = Arc::new(HotCache::default());
        const RECENT_LOG_LIMIT: usize = 12_000;
        let mem_logs = Arc::new(if cfg.database_url.is_some() {
            InMemoryLedgerSink::with_recent_limit(RECENT_LOG_LIMIT)
        } else {
            cfg.local_logs_path
                .clone()
                .map(InMemoryLedgerSink::with_persist_path)
                .unwrap_or_default()
        });

        let pg = if let Some(db_url) = &cfg.database_url {
            let store = PgStore::connect(db_url, cfg.pg_max_connections).await?;
            if node_control.can_persist() {
                store.run_migrations().await?;
                store.ensure_daily_log_partitions(7).await?;
            }
            let catalog = store.load_pricing_catalog().await?;
            cache.replace_pricing(catalog).await;
            Some(store)
        } else {
            None
        };
        let mut creds = CredentialManager::new(Arc::new(AccountOAuthRefresher {
            clients: clients.clone(),
            records: runtime_records.clone(),
        }));
        if let Some(pg) = &pg {
            creds = creds.with_codex_refresh_store(Arc::new(crate::oauth_lock::PgCodexRefreshStore {
                pg: pg.clone(),
                snapshot_lock: site_persist_lock.clone(),
                node_control: node_control.clone(),
            }));
        }
        let creds = Arc::new(creds);
        let driver = Arc::new(UpstreamDriver::new(clients.clone(), creds.clone()));

        let redis = if let Some(r_url) = &cfg.redis_url {
            Some(RedisCoordinator::connect(r_url).await?)
        } else {
            None
        };
        if let Some(redis) = &redis {
            creds
                .set_refresh_lock(Arc::new(crate::oauth_lock::RedisRefreshLock::new(
                    redis.clone(),
                )))
                .await;
        }

        let mihomo = cfg.mihomo.clone().map(MihomoController::new);

        let sink: Arc<dyn LedgerSink> = match &pg {
            Some(store) => Arc::new(DualLedgerSink {
                primary: Arc::new(PgLedgerSink::new(store.clone())),
                mirror: mem_logs.clone(),
            }),
            None => mem_logs.clone(),
        };
        let ledger_handle = spawn_ledger_worker(
            sink,
            4096,
            cfg.ledger_batch_size,
            Duration::from_millis(cfg.ledger_flush_ms),
        );

        let mut records = LocalRuntimeRecords::default();
        if let Some(store) = &pg {
            records.log_retention_days = store.get_log_retention_days().await?;
        }
        seed_local_dev_tenant(&mut records, false);
        if cfg.database_url.is_none() && cfg.admin_token == "refract-local-admin"
            && let Some(tenant) = records.tenants.values_mut().find(|tenant| tenant.role == "admin")
            && tenant.password_hash.is_empty()
        {
            tenant.password_hash = legacy_password_digest("refract123456");
        }

        let site_state_path = cfg
            .local_logs_path
            .as_ref()
            .and_then(|p| p.parent().map(|dir| dir.join("site_state.json")));

        let loaded_blob: Option<SitePersistBlob> = if let Some(store) = &pg {
            if let Ok(rows) = store.load_recent_request_logs(RECENT_LOG_LIMIT as i64).await
                && !rows.is_empty()
            {
                mem_logs.batches.lock().await.push(rows);
            }
            if let Some(val) = store.load_runtime_state_json("runtime_v1").await? {
                if node_control.can_persist() {
                    let _ = store.save_runtime_state_json("runtime_v1_last_boot", &val).await;
                }
                let blob = serde_json::from_value::<SitePersistBlob>(val).map_err(|e| {
                    tracing::error!(
                        error = %e,
                        "CRITICAL: failed to deserialize persisted runtime_v1 state; aborting startup to protect production data"
                    );
                    CanonicalError::codec(format!(
                        "persisted runtime_v1 deserialization failed (aborting startup to protect production data): {e}"
                    ))
                })?;
                Some(blob)
            } else {
                None
            }
        } else if let Some(ref sp) = site_state_path
            && sp.is_file()
        {
            let raw = std::fs::read_to_string(sp).map_err(|e| {
                CanonicalError::codec(format!("failed reading persisted site_state.json: {e}"))
            })?;
            let blob = serde_json::from_str::<SitePersistBlob>(&raw).map_err(|e| {
                tracing::error!(
                    error = %e,
                    path = %sp.display(),
                    "CRITICAL: failed to deserialize site_state.json; aborting startup to protect production data"
                );
                CanonicalError::codec(format!(
                    "persisted site_state.json deserialization failed (aborting startup to protect production data): {e}"
                ))
            })?;
            Some(blob)
        } else {
            None
        };
        let had_loaded_blob = loaded_blob.is_some();
        let mut migrated_billing_blocks = false;

        if let Some(blob) = loaded_blob {
            records.site_settings = blob.site_settings;
            let legacy_recipients = std::mem::take(&mut records.site_settings.payment.wechat_listener.legacy_offline_alert_admin_ids);
            if records.site_settings.notification_admin_ids.is_empty() {
                records.site_settings.notification_admin_ids = legacy_recipients;
            }
            records.site_settings.rewards.normalize();
            records.announcements = blob.announcements;
            records.aff_invites = blob.aff_invites;
            records.aff_commissions = blob.aff_commissions;
            records.aff_transfers = blob.aff_transfers;
            records.payment_orders = blob.payment_orders;
            records.wechat_payment = blob.wechat_payment;
            records.reward_wallets = blob.reward_wallets;
            records.subscription_costs = blob.subscription_costs;
            records.subscription_cost_plans = blob.subscription_cost_plans;
            if let Some(days) = blob.log_retention_days {
                records.log_retention_days = days.max(1);
            }
            records.groups = blob.groups;
            for g in &records.groups {
                router.register_group(g.clone());
            }
            records.deleted_groups = blob.deleted_groups;
            if !blob.tenants.is_empty() {
                records.tenants = blob.tenants;
                for (tid, pwh) in blob.tenant_password_hashes {
                    if let Some(t) = records.tenants.get_mut(&tid) {
                        t.password_hash = pwh;
                    }
                }
            }
            records.api_keys = blob.api_keys;
            if let Some(store) = &pg {
                match store.load_runtime_state_json("api_key_created_at_v1").await {
                    Ok(Some(value)) => match serde_json::from_value::<HashMap<Uuid, DateTime<Utc>>>(value) {
                        Ok(dates) => {
                            for key in records.api_keys.values_mut().filter(|key| !key.deleted) {
                                key.created_at = key.created_at.or_else(|| dates.get(&key.id).copied());
                            }
                        }
                        Err(error) => tracing::warn!(%error, "invalid imported API key creation times"),
                    },
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error, "failed to load imported API key creation times"),
                }
            }
            records.revoked_sessions = blob.revoked_sessions;
            records.revoked_sessions.retain(|_, expires| *expires > Utc::now().timestamp());
            if !blob.accounts.is_empty() {
                records.accounts = blob.accounts;
                let now = Utc::now();
                for acc in records.accounts.values_mut() {
                    if acc.temp_unschedulable_reason.as_deref()
                        .is_some_and(|reason| reason.starts_with("pool_mode 熔断保护"))
                    {
                        acc.temp_unschedulable_until = None;
                        acc.temp_unschedulable_reason = None;
                    }
                    migrated_billing_blocks |= acc.migrate_legacy_billing_block(now);
                    let rt = acc.upstream_runtime();
                    records.runtimes.insert(acc.id.clone(), rt);
                    if acc.owner_tenant_id.is_none() {
                        let (_, gids) = if acc.group_ids.is_empty() {
                            if acc.group_id.trim().is_empty() {
                                (String::new(), Vec::new())
                            } else {
                                (acc.group_id.clone(), vec![acc.group_id.clone()])
                            }
                        } else {
                            (acc.group_id.clone(), acc.group_ids.clone())
                        };
                        router.upsert_account(refract_router::AccountSlot {
                            id: acc.id.clone(),
                            group_id: acc.group_id.clone(),
                            group_ids: gids,
                            name: acc.name.clone(),
                            role: acc.role,
                            priority: acc.priority,
                            weight: acc.weight,
                            endpoint: acc.runtime.endpoint.clone(),
                            capabilities: acc.runtime.capabilities.clone(),
                            health: if acc.enabled {
                                refract_router::AccountHealth::Healthy
                            } else {
                                refract_router::AccountHealth::Disabled {
                                    reason: "已禁用".to_string(),
                                }
                            },
                        });
                        sync_account_constraints_with_router(&router, acc);
                    }
                }
            }
            records.deleted_accounts = blob.deleted_accounts;
            for (aid, mut cred) in blob.account_credentials {
                if records.accounts.get(&aid).or_else(|| records.deleted_accounts.get(&aid))
                    .is_some_and(|account| account.owner_tenant_id.is_some())
                {
                    use_provider_oauth_endpoint(&mut cred);
                }
                creds.upsert(aid, cred).await;
            }
            if !blob.pricing_rules.is_empty() {
                let mut catalog = PricingCatalog::default();
                for rule in blob.pricing_rules {
                    catalog.upsert(rule);
                }
                cache.replace_pricing(catalog).await;
            }
            records.redeem_codes = blob.redeem_codes;
            records.balance_ledger = blob.balance_ledger;
            records.managed_proxies = blob.managed_proxies;
            records.clash_subscriptions = blob.clash_subscriptions;
            records.channel_stats = blob.channel_stats;
            records.error_passthrough_rules = blob.error_passthrough_rules;
            for (tid, allow) in blob.tenant_allow_self_accounts {
                if let Some(t) = records.tenants.get_mut(&tid) {
                    t.allow_self_accounts = allow;
                }
            }
            for (tid, (code, inv_by, aff_bal, aff_tot)) in blob.tenant_aff {
                if let Some(t) = records.tenants.get_mut(&tid) {
                    if !code.is_empty() {
                        t.aff_code = code;
                    }
                    t.invited_by = inv_by;
                    t.aff_balance_nano_cny = aff_bal;
                    t.aff_total_earned_nano_cny = aff_tot;
                }
            }
        }
        let pruned_group_multipliers = records.prune_user_group_multipliers();
        let managed_clash = cfg.mihomo.is_none().then(crate::clash::ClashRuntime::bundled).flatten().map(Arc::new);
        for account in records.accounts.values_mut() {
            if account.balance_probe.as_ref().and_then(|probe| probe.template.as_deref()) == Some("open_design")
                && let Some(balance) = account.last_balance.as_mut()
                && balance.remaining.is_none()
            {
                balance.remaining = refract_upstream::open_design::wallet_balance(&balance.raw);
            }
            if let Some(proxy) = account.proxy_id.as_ref().and_then(|id| records.managed_proxies.iter().find(|p| &p.id == id)) {
                account.runtime.proxy = crate::routes::resolve_proxy_config_for_record(proxy);
                if let Some(runtime) = records.runtimes.get_mut(&account.id) {
                    runtime.proxy = account.effective_proxy();
                }
            }
        }
        sync_runtime_codex_version(&records.site_settings);

        *runtime_records.write().await = records;
        let built = Self {
            router,
            driver,
            creds,
            clients,
            cache,
            ledger: Arc::new(RwLock::new(Some(ledger_handle))),
            mem_logs,
            group_status_samples: Default::default(),
            model_token_estimates: Default::default(),
            public_performance: Default::default(),
            fingerprint_bank: Default::default(),
            group_picker_cache: Default::default(),
            records: runtime_records,
            pg,
            redis,
            mihomo,
            managed_clash,
            admin_token: cfg.admin_token.clone(),
            node_name: cfg.node_name.clone(),
            node_control,
            web_dir: cfg.web_dir.clone(),
            wechat: Arc::new(crate::wechat_payment::Runtime::new(site_state_path.as_deref())),
            site_state_path,
            site_persist_lock,
            model_protocols_dirty: Arc::new(AtomicBool::new(false)),
            account_inflight: Arc::new(std::sync::Mutex::new(HashMap::new())),
            key_inflight: Default::default(),
            reward_holds: Default::default(),
            oauth_sessions: Arc::new(std::sync::Mutex::new(HashMap::new())),
            open_design_sessions: Arc::new(std::sync::Mutex::new(HashMap::new())),
            email_verify_codes: Arc::new(RwLock::new(HashMap::new())),
            password_reset_codes: Arc::new(RwLock::new(HashMap::new())),
            cancel_rate_windows: Arc::new(RwLock::new(HashMap::new())),
            payment_rr_counter: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            panel_rate_windows: Arc::new(RwLock::new(HashMap::new())),
            cyber_blocked_sessions: Arc::new(RwLock::new(HashMap::new())),
            upstream_probe_status: Arc::new(RwLock::new(UpstreamProbeRuntimeStatus::default())),
            async_image_tasks: Arc::new(RwLock::new(HashMap::new())),
            image_batches: Arc::new(RwLock::new(HashMap::new())),
        };
        if migrated_billing_blocks || pruned_group_multipliers || (built.pg.is_some() && !had_loaded_blob) {
            built.persist_site_state().await;
        }
        Ok(built)
    }

    pub async fn persist_site_state(&self) {
        let _ = self.persist_site_state_checked().await;
    }

    pub(crate) async fn persist_site_state_checked(&self) -> bool {
        if self.pg.is_none() && self.site_state_path.is_none() {
            return true;
        }
        let _persist = self.site_persist_lock.lock().await;
        if !self.node_control.can_persist() {
            return false;
        }
        let account_credentials = self.creds.snapshot_all().await;
        let pricing_rules = self.cache.pricing_snapshot().await.list_rules();
        let guard = self.records.read().await;
        let blob = Self::site_snapshot(&guard, account_credentials, pricing_rules);
        drop(guard);
        self.save_site_snapshot(&blob).await
    }

    pub(crate) async fn edit_compensation_notes(
        &self,
        edits: &[crate::maintenance::CompensationNoteEdit],
    ) -> Result<Vec<Uuid>, (axum::http::StatusCode, &'static str)> {
        use axum::http::StatusCode;

        let mut requested = HashMap::new();
        if edits.is_empty() || edits.len() > 50 || edits.iter().any(|edit| {
            edit.reason.trim().is_empty() || edit.reason.chars().count() > 120
                || edit.reason.chars().any(char::is_control)
                || requested.insert(edit.id, edit).is_some()
        }) {
            return Err((StatusCode::BAD_REQUEST, "请提交 1 到 50 条不同的记录及有效说明"));
        }
        let _persist = self.site_persist_lock.lock().await;
        if !self.node_control.can_persist() || self.node_control.draining() {
            return Err((StatusCode::SERVICE_UNAVAILABLE, "本站当前没有维护写入权限"));
        }
        let credentials = self.creds.snapshot_all().await;
        let pricing = self.cache.pricing_snapshot().await.list_rules();
        let records = self.records.read().await;
        let mut changes = HashMap::new();
        let mut matched = 0;
        for entry in &records.balance_ledger {
            let Some(edit) = requested.get(&entry.id) else { continue; };
            if entry.display_kind() != "compensation" || entry.delta_nano_cny <= 0 {
                return Err((StatusCode::BAD_REQUEST, "只能修改已入账的补偿记录"));
            }
            matched += 1;
            if entry.reason == edit.reason {
                continue;
            }
            if entry.reason != edit.expected_reason {
                return Err((StatusCode::CONFLICT, "原说明已变化，请核对后重试"));
            }
            changes.insert(entry.id, &edit.reason);
        }
        if matched != requested.len() {
            return Err((StatusCode::NOT_FOUND, "未找到指定的补偿记录"));
        }
        if changes.is_empty() {
            return Ok(Vec::new());
        }

        // Keep the PostgreSQL snapshot and the live ledger in the same persistence order.
        let mut snapshot = Self::site_snapshot(&records, credentials, pricing);
        drop(records);
        for entry in &mut snapshot.balance_ledger {
            if let Some(reason) = changes.get(&entry.id) {
                entry.reason.clone_from(reason);
            }
        }
        if !self.save_site_snapshot(&snapshot).await {
            return Err((StatusCode::SERVICE_UNAVAILABLE, "账单说明持久化失败"));
        }
        let mut records = self.records.write().await;
        let mut updated = Vec::new();
        for entry in &mut records.balance_ledger {
            if let Some(reason) = changes.get(&entry.id) {
                entry.reason.clone_from(reason);
                updated.push(entry.id);
            }
        }
        tracing::info!(ids = ?updated, "Updated compensation ledger notes via local maintenance");
        Ok(updated)
    }

    fn site_snapshot(
        guard: &LocalRuntimeRecords,
        account_credentials: HashMap<String, AccountCredential>,
        pricing_rules: Vec<ModelPriceRule>,
    ) -> SitePersistBlob {
        let tenant_aff = guard
            .tenants
            .iter()
            .map(|(&tid, t)| {
                (
                    tid,
                    (
                        t.aff_code.clone(),
                        t.invited_by,
                        t.aff_balance_nano_cny,
                        t.aff_total_earned_nano_cny,
                    ),
                )
            })
            .collect();
        let tenant_allow_self_accounts = guard
            .tenants
            .iter()
            .filter(|(_, t)| t.allow_self_accounts)
            .map(|(&tid, _)| (tid, true))
            .collect();
        let tenant_password_hashes = guard
            .tenants
            .iter()
            .map(|(&tid, t)| (tid, t.password_hash.clone()))
            .collect();
        SitePersistBlob {
            site_settings: guard.site_settings.clone(),
            announcements: guard.announcements.clone(),
            aff_invites: guard.aff_invites.clone(),
            aff_commissions: guard.aff_commissions.clone(),
            aff_transfers: guard.aff_transfers.clone(),
            tenant_aff,
            payment_orders: guard.payment_orders.clone(),
            wechat_payment: guard.wechat_payment.clone(),
            reward_wallets: guard.reward_wallets.clone(),
            subscription_costs: guard.subscription_costs.clone(),
            subscription_cost_plans: guard.subscription_cost_plans.clone(),
            tenant_allow_self_accounts,
            groups: guard.groups.clone(),
            deleted_groups: guard.deleted_groups.clone(),
            accounts: guard.accounts.clone(),
            deleted_accounts: guard.deleted_accounts.clone(),
            account_credentials,
            tenants: guard.tenants.clone(),
            tenant_password_hashes,
            revoked_sessions: guard.revoked_sessions.clone(),
            api_keys: guard.api_keys.clone(),
            pricing_rules,
            redeem_codes: guard.redeem_codes.clone(),
            balance_ledger: guard.balance_ledger.clone(),
            managed_proxies: guard.managed_proxies.clone(),
            clash_subscriptions: guard.clash_subscriptions.clone(),
            channel_stats: guard.channel_stats.clone(),
            log_retention_days: Some(guard.log_retention_days),
            error_passthrough_rules: guard.error_passthrough_rules.clone(),
        }
    }

    async fn save_site_snapshot(&self, blob: &SitePersistBlob) -> bool {
        if !self.node_control.can_persist() {
            return false;
        }
        if let Some(pg) = &self.pg {
            let Ok(value) = serde_json::to_value(blob) else { return false };
            if pg.save_runtime_state_json("runtime_v1", &value).await.is_err() {
                return false;
            }
        }
        let file_saved = self.site_state_path.as_deref().is_none_or(|path| {
            if let Some(parent) = path.parent()
                && std::fs::create_dir_all(parent).is_err() { return false; }
            let Ok(contents) = serde_json::to_string_pretty(&blob) else { return false; };
            if path.is_file() {
                let _ = std::fs::copy(path, path.with_extension("json.bak"));
            }
            let temporary = path.with_extension("json.tmp");
            std::fs::write(&temporary, contents).is_ok() && std::fs::rename(&temporary, path).is_ok()
        });
        self.pg.is_some() || file_saved
    }

    pub fn try_acquire_account_conc(&self, account_id: &str, limit: Option<u32>) -> bool {
        let mut map = self.account_inflight.lock().expect("account_inflight lock");
        let account = map.entry(account_id.to_owned()).or_default();
        if !account.waiters.is_empty() || !account.has_capacity(limit) {
            return false;
        }
        account.active += 1;
        self.router.update_account_load(account_id, account.active, false);
        true
    }

    pub(crate) async fn wait_for_account_conc(
        &self,
        account_id: &str,
        limit: Option<u32>,
        timeout: Duration,
    ) -> bool {
        const MAX_STICKY_WAITERS: usize = 3;
        let ready = Arc::new(tokio::sync::Notify::new());
        {
            let mut map = self.account_inflight.lock().expect("account_inflight lock");
            let account = map.entry(account_id.to_owned()).or_default();
            if account.waiters.len() >= MAX_STICKY_WAITERS {
                return false;
            }
            account.waiters.push_back(ready.clone());
            self.router.update_account_load(account_id, account.active, true);
        }
        let waiter = AccountWaiter { state: self, account_id, ready };
        tokio::time::timeout(timeout, async {
            loop {
                {
                    let mut map = self.account_inflight.lock().expect("account_inflight lock");
                    let account = map.get_mut(account_id).expect("queued account admission");
                    if account.waiters.front().is_some_and(|front| Arc::ptr_eq(front, &waiter.ready))
                        && account.has_capacity(limit)
                    {
                        account.waiters.pop_front();
                        account.active += 1;
                        self.update_account_admission(&mut map, account_id);
                        return;
                    }
                }
                waiter.ready.notified().await;
            }
        }).await.is_ok()
    }

    fn update_account_admission(&self, accounts: &mut HashMap<String, AccountConcurrency>, id: &str) {
        let account = &accounts[id];
        self.router.update_account_load(id, account.active, !account.waiters.is_empty());
        if let Some(next) = account.waiters.front() {
            next.notify_one();
        } else if account.active == 0 {
            accounts.remove(id);
        }
    }

    pub fn release_account_conc(&self, account_id: &str) {
        let mut map = self.account_inflight.lock().expect("account_inflight lock");
        if let Some(account) = map.get_mut(account_id) {
            account.active = account.active.saturating_sub(1);
            self.update_account_admission(&mut map, account_id);
        }
    }

    pub fn active_account_conc(&self, account_id: &str) -> u32 {
        self.account_inflight
            .lock()
            .expect("account_inflight lock")
            .get(account_id)
            .map_or(0, |account| account.active)
    }

    pub async fn authenticate_api_key(
        &self,
        raw_key: &str,
    ) -> Result<ApiKeySnapshot, CanonicalError> {
        let key_hash = hash_secret(raw_key.trim());
        let now = Instant::now();

        if let Some(snap) = self.cache.get_api_key(&key_hash, now).await {
            return if snap.active {
                Ok(snap)
            } else {
                Err(CanonicalError::new(
                    ErrorKind::Unauthorized,
                    401,
                    "该 API 密钥或用户账号已被停用",
                ))
            };
        }

        let snap = self.authenticate_api_key_hash(&key_hash).await?;
        if !snap.reward_key {
            self.cache.put_api_key(key_hash, snap.clone(), now).await;
        }
        Ok(snap)
    }

    pub(crate) async fn authenticate_api_key_hash(
        &self,
        key_hash: &str,
    ) -> Result<ApiKeySnapshot, CanonicalError> {
        let inactive = || CanonicalError::new(
            ErrorKind::Unauthorized,
            401,
            "该 API 密钥或用户账号已被停用",
        );

        // A deleted runtime key must never fall through to the legacy PostgreSQL table.
        let guard = self.records.read().await;
        if let Some(rec) = guard.api_keys.get(key_hash) {
            let tenant = guard.tenants.get(&rec.tenant_id).ok_or_else(inactive)?;
            if rec.deleted || !rec.active || !tenant.active {
                return Err(inactive());
            }
            if let Some(exp) = rec.expires_at
                && exp <= Utc::now()
            {
                return Err(CanonicalError::new(
                    ErrorKind::Unauthorized,
                    401,
                    "该 API 密钥已过期",
                ));
            }
            let matched_grp = guard
                .groups
                .iter()
                .find(|g| g.id == rec.group_id.to_string() || g.slug == rec.group_slug);
            let eff_bps = matched_grp
                .map(|g| resolve_user_group_multiplier_bps(tenant, g))
                .unwrap_or(tenant.rate_multiplier_bps);
            let mut snap = ApiKeySnapshot {
                reward_key: rec.reward_key,
                api_key_id: rec.id,
                api_key_name: rec.name.clone(),
                tenant_id: rec.tenant_id,
                group_id: rec.group_id,
                group_slug: rec.group_slug.clone(),
                group_multiplier_bps: eff_bps,
                user_multiplier_bps: 10_000,
                balance_nano_cny: tenant.balance_nano_cny,
                quota_nano_cny: rec.quota_nano_cny,
                spent_nano_cny: rec.spent_nano_cny,
                concurrency_limit: tenant.concurrency_limit,
                rpm_limit: rec.rpm_limit,
                active: rec.active && tenant.active,
                routing_mode: rec.routing_mode.clone(),
                allowed_models: rec.allowed_models.clone(),
                expires_at: rec.expires_at,
                allow_self_accounts: tenant.allow_self_accounts,
                self_account_ids: rec.self_account_ids.clone(),
            };
            if rec.reward_key {
                let settings = &guard.site_settings.rewards;
                let wallet = guard.reward_wallets.get(&tenant.id);
                let group = crate::rewards::available_group(&guard)?;
                let now = Utc::now();
                let can_use = settings.active(now) || crate::rewards::has_daily_credit(wallet, now)
                    || crate::rewards::has_invite_credit(wallet);
                if !can_use || !snap.active || settings.models().is_empty() {
                    return Err(CanonicalError::new(ErrorKind::Forbidden, 403, "签到专用 Key 当前没有可用活动或邀请额度"));
                }
                snap.group_id = settings.group_id.expect("configured group");
                snap.group_slug = group.slug.clone();
                snap.group_multiplier_bps = 0;
                snap.user_multiplier_bps = 10_000;
                snap.allowed_models = settings.models().to_vec();
                snap.routing_mode = "fixed_group".into();
                snap.allow_self_accounts = false;
                return Ok(snap);
            }
            return Ok(snap);
        }
        drop(guard);

        if let Some(pg) = &self.pg
            && let Some(snap) = pg.lookup_api_key(key_hash).await?
        {
            if snap.expires_at.is_some_and(|expires_at| expires_at <= Utc::now()) {
                return Err(CanonicalError::new(ErrorKind::Unauthorized, 401, "该 API 密钥已过期"));
            }
            return if snap.active { Ok(snap) } else { Err(inactive()) };
        }

        Err(CanonicalError::new(
            ErrorKind::Unauthorized,
            401,
            "无效的 API 密钥",
        ))
    }

    pub(crate) async fn check_inference_rate_limit(&self, key: &ApiKeySnapshot) -> Result<(), CanonicalError> {
        if let Some(limit) = key.rpm_limit.filter(|limit| *limit > 0)
            && let Err(retry_after) = self.check_panel_rate_limit(&format!("inference:{}", key.api_key_id), limit).await
        {
            return Err(CanonicalError::new(ErrorKind::RateLimited, 429, "当前 API 密钥请求频率已达每分钟上限")
                .with_upstream_meta(None, None, Some(retry_after * 1_000)));
        }
        Ok(())
    }

    pub async fn enqueue_charge(&self, mut event: RequestChargeEvent) {
        crate::rewards::settle(self, &event).await;
        if event.status_code == 499 {
            if !event.has_recorded_usage() { return; }
            event.error_kind = None;
            event.upstream_status_code = None;
            event.upstream_error_message = None;
            event.upstream_error_detail = None;
        }
        // A completed upstream request can still lose its client while waiting for capacity.
        let state = self.clone();
        let request_id = event.request_id;
        if let Err(error) = tokio::spawn(async move { state.record_charge(event).await }).await {
            tracing::error!(%request_id, %error, "billing event task stopped");
        }
    }

    async fn record_charge(&self, event: RequestChargeEvent) {
        let ledger = self.ledger.read().await;
        let Some(handle) = ledger.as_ref() else {
            tracing::error!(request_id = %event.request_id, "billing event arrived after ledger shutdown");
            return;
        };
        let Some(permit) = handle.reserve().await else {
            tracing::error!(request_id = %event.request_id, "billing worker stopped before accepting event");
            return;
        };
        if !event.is_self_account && event.cost.total_nano_cny != 0 {
            let mut guard = self.records.write().await;
            if let Some(t) = guard.tenants.get_mut(&event.tenant_id) {
                t.adjust_balance(-event.cost.total_nano_cny);
            }
            for k in guard.api_keys.values_mut() {
                if k.id == event.api_key_id {
                    k.spent_nano_cny += event.cost.total_nano_cny;
                }
            }
            permit.send(event);
            drop(guard);
            self.cache.invalidate_all().await;
        } else {
            permit.send(event);
        }
    }

    pub async fn shutdown_ledger(&self) {
        if let Some(handle) = self.ledger.write().await.take() {
            handle.shutdown().await;
        }
        self.persist_site_state().await;
    }

    pub async fn flush_proxy_traffic(&self) {
        if let Some(runtime) = &self.managed_clash {
            runtime.flush().await;
        }
    }

    pub async fn login_with_password(
        &self,
        identifier: &str,
        password: &str,
        remember_me: bool,
    ) -> Result<(String, TenantRecord, Option<String>), CanonicalError> {
        let ident = identifier.trim();
        let ident_lower = ident.to_ascii_lowercase();

        let invalid = || CanonicalError::new(ErrorKind::Unauthorized, 401, "用户名/邮箱或密码错误");
        let matched = self.records.read().await
            .tenants
            .values()
            .find(|t| {
                t.active
                    && (t.username == ident
                        || t.username.eq_ignore_ascii_case(ident)
                        || t.email
                            .as_deref()
                            .is_some_and(|e| e.to_ascii_lowercase() == ident_lower))
            })
            .cloned()
            .ok_or_else(invalid)?;
        let stored_hash = matched.password_hash.clone();
        let pw_digest = legacy_password_digest(password);
        let password = password.to_owned();
        let upgrade = tokio::task::spawn_blocking(move || {
            if let Some(hash) = stored_hash.strip_prefix(PASSWORD_HASH_PREFIX) {
                return bcrypt::verify(&pw_digest, hash).unwrap_or(false).then_some(None);
            }
            let valid = if is_legacy_bcrypt(&stored_hash) {
                password.len() <= 72 && bcrypt::verify(&password, &stored_hash).unwrap_or(false)
            } else {
                stored_hash == pw_digest
            };
            if !valid { return None; }
            encode_password(&password).ok().map(Some)
        }).await.ok().flatten().ok_or_else(invalid)?;

        let mut guard = self.records.write().await;
        let tenant = guard.tenants.get_mut(&matched.id)
            .filter(|tenant| tenant.active && tenant.password_hash == matched.password_hash)
            .ok_or_else(invalid)?;
        let upgrade = upgrade.filter(|_| self.node_control.can_persist());
        let upgraded = upgrade.is_some();
        if let Some(hash) = upgrade { tenant.password_hash = hash; }
        let matched = tenant.clone();

        let ttl_secs = if remember_me {
            180 * 86_400
        } else {
            7 * 86_400
        };
        let info = SessionInfo {
            tenant_id: matched.id,
            username: matched.username.clone(),
            email: matched.email.clone(),
            role: matched.role.clone(),
            session_revision: matched.session_revision,
        };
        let token = sign_session_token(&self.admin_token, &info, ttl_secs, remember_me);
        let local_key_hash = hash_secret(DEFAULT_LOCAL_DEV_KEY);
        let default_key = if guard.api_keys.contains_key(&local_key_hash) {
            Some(DEFAULT_LOCAL_DEV_KEY.to_string())
        } else {
            None
        };
        drop(guard);
        if upgraded { self.persist_site_state().await; }
        Ok((token, matched, default_key))
    }

    pub async fn verify_session(&self, token: &str) -> Option<SessionInfo> {
        let claims = verify_signed_session_token(&self.admin_token, token)?;
        let guard = self.records.read().await;
        if guard.revoked_sessions.contains_key(&hash_secret(token)) {
            return None;
        }
        let tenant = guard.tenants.get(&claims.tenant_id).filter(|tenant| {
            tenant.active && tenant.session_revision == claims.session_revision
        })?;
        Some(SessionInfo {
            tenant_id: tenant.id,
            username: tenant.username.clone(),
            email: tenant.email.clone(),
            role: tenant.role.clone(),
            session_revision: tenant.session_revision,
        })
    }

    pub fn maybe_renew_session(&self, token: &str, info: &SessionInfo) -> Option<String> {
        let claims = verify_signed_session_token(&self.admin_token, token)?;
        let now = Utc::now().timestamp();
        let remaining = claims.exp - now;
        // Tokens issued before this field existed keep their original expiration.
        if claims.remember_me && remaining < 90 * 86_400 {
            Some(sign_session_token(&self.admin_token, info, 180 * 86_400, true))
        } else {
            None
        }
    }

    pub async fn logout_session(&self, token: &str) {
        if let Some(claims) = verify_signed_session_token(&self.admin_token, token) {
            let mut guard = self.records.write().await;
            let now = Utc::now().timestamp();
            guard.revoked_sessions.retain(|_, expires| *expires > now);
            guard.revoked_sessions.insert(hash_secret(token), claims.exp);
            drop(guard);
            self.persist_site_state().await;
        }
    }

    pub async fn is_admin_token(&self, token: &str) -> bool {
        if token == self.admin_token {
            return true;
        }
        self.verify_session(token)
            .await
            .is_some_and(|s| s.role == "admin")
    }

    /// Sliding 60-second panel/public API rate limiter. Returns `Err(retry_after_secs)` if exceeded.
    pub async fn check_panel_rate_limit(
        &self,
        bucket_key: &str,
        limit_per_min: u32,
    ) -> Result<(), u64> {
        if limit_per_min == 0 {
            return Ok(());
        }
        if let Some(ref redis) = self.redis
            && let Ok(cnt) = redis.incr_rate_window(bucket_key, 60).await
        {
            if cnt > u64::from(limit_per_min) {
                return Err(60);
            }
            return Ok(());
        }
        let now = Instant::now();
        let cutoff = now - Duration::from_secs(60);
        let mut guard = self.panel_rate_windows.write().await;
        let q = guard.entry(bucket_key.to_string()).or_default();
        while q.front().is_some_and(|t| *t < cutoff) {
            q.pop_front();
        }
        if q.len() >= limit_per_min as usize {
            let retry_after = q
                .front()
                .map(|t| 60u64.saturating_sub(now.duration_since(*t).as_secs()).max(1))
                .unwrap_or(60);
            return Err(retry_after);
        }
        q.push_back(now);
        if guard.len() > 4096 {
            guard.retain(|_, dq| dq.back().is_some_and(|t| *t >= cutoff));
        }
        Ok(())
    }

    pub async fn find_active_cyber_block(&self, keys: &[String]) -> Option<CyberBlockedSession> {
        let now = Utc::now();
        {
            let mut guard = self.cyber_blocked_sessions.write().await;
            guard.retain(|_, v| v.expires_at > now);
            for k in keys {
                if let Some(hit) = guard.get(k) {
                    return Some(hit.clone());
                }
            }
        }
        if let Some(ref redis) = self.redis {
            for k in keys {
                if let Ok(Some(raw)) = redis.get_ephemeral(&format!("cyber:{k}")).await
                    && let Ok(parsed) = serde_json::from_str::<CyberBlockedSession>(&raw)
                    && parsed.expires_at > now
                {
                    return Some(parsed);
                }
            }
        }
        None
    }

    pub async fn mark_cyber_session_blocked(
        &self,
        session_key: &str,
        api_key_id: Uuid,
        reason: &str,
        ttl_secs: u64,
    ) {
        if session_key.is_empty() || ttl_secs == 0 {
            return;
        }
        let now = Utc::now();
        let expires_at = now + chrono::Duration::seconds(ttl_secs as i64);
        let entry = CyberBlockedSession {
            session_key: session_key.to_string(),
            api_key_id,
            reason: reason.chars().take(240).collect(),
            blocked_at: now,
            expires_at,
        };
        if let Some(ref redis) = self.redis
            && let Ok(serialized) = serde_json::to_string(&entry)
        {
            let _ = redis
                .set_ephemeral(&format!("cyber:{session_key}"), &serialized, ttl_secs)
                .await;
        }
        let mut guard = self.cyber_blocked_sessions.write().await;
        guard.retain(|_, v| v.expires_at > now);
        guard.insert(session_key.to_string(), entry);
    }

    pub async fn list_cyber_blocks(&self) -> Vec<CyberBlockedSession> {
        let now = Utc::now();
        let mut guard = self.cyber_blocked_sessions.write().await;
        guard.retain(|_, v| v.expires_at > now);
        let mut list: Vec<_> = guard.values().cloned().collect();
        list.sort_by_key(|b| std::cmp::Reverse(b.blocked_at));
        list
    }

    pub async fn unblock_cyber_session(&self, session_key: &str) -> bool {
        if let Some(ref redis) = self.redis {
            let _ = redis.del_key(&format!("cyber:{session_key}")).await;
        }
        self.cyber_blocked_sessions
            .write()
            .await
            .remove(session_key)
            .is_some()
    }

    pub async fn clear_cyber_blocks(&self) -> usize {
        let mut guard = self.cyber_blocked_sessions.write().await;
        let count = guard.len();
        guard.clear();
        count
    }

    pub async fn register_user(
        &self,
        username: &str,
        email: Option<String>,
        password: &str,
        aff_code: Option<&str>,
        email_code: Option<&str>,
    ) -> Result<(String, TenantRecord, String), CanonicalError> {
        let site_snapshot = {
            let guard = self.records.read().await;
            guard.site_settings.clone()
        };
        if !site_snapshot.registration_enabled {
            return Err(CanonicalError::new(
                ErrorKind::Forbidden,
                403,
                "当前站点暂未开放新用户注册",
            ));
        }

        let uname = username.trim();
        if uname.len() < 2 || uname.len() > 48 {
            return Err(CanonicalError::bad_request("用户名长度需在 2~48 个字符之间"));
        }
        if password.len() < 6 {
            return Err(CanonicalError::bad_request("密码长度至少为 6 位"));
        }
        let clean_email = email
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty());
        if (site_snapshot.email_verify_enabled || site_snapshot.email_whitelist_enabled)
            && clean_email.is_none()
        {
            return Err(CanonicalError::bad_request("请填写有效邮箱地址"));
        }
        if let Some(ref e) = clean_email {
            if !e.contains('@') {
                return Err(CanonicalError::bad_request("邮箱格式无效"));
            }
            if site_snapshot.email_whitelist_enabled
                && !is_email_domain_allowed(e, &site_snapshot.email_allowed_domains)
            {
                let allowed_preview = site_snapshot
                    .email_allowed_domains
                    .iter()
                    .take(5)
                    .map(|d| format!("@{}", d.trim_start_matches('@')))
                    .collect::<Vec<_>>()
                    .join("、");
                return Err(CanonicalError::bad_request(format!(
                    "当前仅允许以下域名邮箱注册：{allowed_preview}"
                )));
            }
        }

        let req_canonical = clean_email.as_deref().map(normalize_email_for_alias_dedup);

        // Pre-validate email uniqueness before consuming verification code.
        {
            let guard = self.records.read().await;
            let uname_lower = uname.to_ascii_lowercase();
            let email_lower = clean_email.as_deref().map(str::to_ascii_lowercase);
            for t in guard.tenants.values() {
                if t.username.to_ascii_lowercase() == uname_lower {
                    return Err(CanonicalError::bad_request("用户名已被注册"));
                }
                if let (Some(e_req), Some(e_cur)) = (&email_lower, t.email.as_deref()) {
                    if e_cur.to_ascii_lowercase() == *e_req {
                        return Err(CanonicalError::bad_request("邮箱已被注册"));
                    }
                    if site_snapshot.email_alias_dedup_enabled
                        && req_canonical
                            .as_ref()
                            .is_some_and(|c| *c == normalize_email_for_alias_dedup(e_cur))
                    {
                        return Err(CanonicalError::bad_request(
                            "检测到同一邮箱别名已注册，请勿使用 + 或点号别名重复注册",
                        ));
                    }
                }
            }
        }

        // Verify email OTP when email verification is enabled.
        if site_snapshot.email_verify_enabled {
            let code_input = email_code.unwrap_or("").trim();
            if code_input.is_empty() {
                return Err(CanonicalError::bad_request("请输入邮箱验证码"));
            }
            let key = req_canonical.clone().unwrap_or_default();
            let now = Utc::now();
            let mut codes = self.email_verify_codes.write().await;
            let Some(entry) = codes.get_mut(&key) else {
                return Err(CanonicalError::bad_request("邮箱验证码无效或已过期，请重新发送"));
            };
            if entry.expires_at < now {
                codes.remove(&key);
                return Err(CanonicalError::bad_request("邮箱验证码已过期，请重新发送"));
            }
            if entry.attempts >= 5 {
                codes.remove(&key);
                return Err(CanonicalError::bad_request("验证码错误次数过多，请重新获取"));
            }
            if entry.code != code_input {
                entry.attempts += 1;
                return Err(CanonicalError::bad_request("邮箱验证码不正确"));
            }
            codes.remove(&key);
        }

        let password_hash = hash_password(password).await?;
        let mut guard = self.records.write().await;
        let uname_lower = uname.to_ascii_lowercase();
        let email_lower = clean_email.as_deref().map(str::to_ascii_lowercase);
        for t in guard.tenants.values() {
            if t.username.to_ascii_lowercase() == uname_lower {
                return Err(CanonicalError::bad_request("用户名已被注册"));
            }
            if let (Some(e_req), Some(e_cur)) = (&email_lower, t.email.as_deref()) {
                if e_cur.to_ascii_lowercase() == *e_req {
                    return Err(CanonicalError::bad_request("邮箱已被注册"));
                }
                if guard.site_settings.email_alias_dedup_enabled
                    && req_canonical
                        .as_ref()
                        .is_some_and(|c| *c == normalize_email_for_alias_dedup(e_cur))
                {
                    return Err(CanonicalError::bad_request(
                        "检测到同一邮箱别名已注册，请勿使用 + 或点号别名重复注册",
                    ));
                }
            }
        }

        let normalized_aff = aff_code
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty());
        let inviter_id = if guard.site_settings.aff_enabled
            && let Some(ref code) = normalized_aff
        {
            guard
                .tenants
                .values()
                .find(|t| t.active && t.aff_code.eq_ignore_ascii_case(code))
                .map(|t| t.id)
        } else {
            None
        };

        let def_balance = guard.site_settings.default_user_balance_nano_cny.max(0);
        let def_concurrency = guard.site_settings.default_user_concurrency_limit.max(1);
        let def_rpm = (guard.site_settings.default_user_rpm_limit > 0)
            .then_some(guard.site_settings.default_user_rpm_limit);

        let tenant_id = Uuid::now_v7();
        let own_aff = generate_aff_code(tenant_id);
        let user = TenantRecord {
            id: tenant_id,
            username: uname.to_string(),
            email: clean_email.clone(),
            password_hash,
            session_revision: 0,
            role: "user".to_string(),
            balance_nano_cny: def_balance,
            balance_alert: BalanceAlertSettings::default(),
            rate_multiplier_bps: 10000,
            active: true,
            created_at: Utc::now(),
            allowed_exclusive_groups: Vec::new(),
            restrict_public_groups: false,
            allowed_public_groups: Vec::new(),
            group_multipliers_bps: BTreeMap::new(),
            note: None,
            concurrency_limit: Some(def_concurrency),
            aff_code: own_aff,
            invited_by: inviter_id,
            aff_balance_nano_cny: 0,
            aff_total_earned_nano_cny: 0,
            allow_self_accounts: false,
        };
        guard.tenants.insert(tenant_id, user.clone());
        if let (Some(inv_id), Some(code)) = (inviter_id, normalized_aff) {
            guard.aff_invites.push(AffInviteRecord {
                id: Uuid::now_v7().to_string(),
                inviter_id: inv_id,
                invitee_id: tenant_id,
                invitee_username: user.username.clone(),
                invitee_email: user.email.clone(),
                aff_code: code,
                created_at: user.created_at,
            });
            crate::rewards::grant_invite(&mut guard, inv_id, &user);
        }

        // Auto-issue a default API key bound to the first available group (or auto fallback if none).
        let (group_id, group_slug) = guard
            .groups
            .first()
            .and_then(|g| Uuid::parse_str(&g.id).ok().map(|uid| (uid, g.slug.clone())))
            .unwrap_or_else(|| (Uuid::nil(), "auto".to_string()));

        let raw_key = refract_store::generate_api_key_hex64();
        let key_hash = hash_secret(&raw_key);
        let key_prefix = format!("{}...", &raw_key[..12]);
        guard.api_keys.insert(
            key_hash.clone(),
            ApiKeyRecord {
                reward_key: false,
                id: Uuid::now_v7(),
                tenant_id,
                group_id,
                group_slug,
                name: "默认密钥".to_string(),
                key_prefix,
                key_hash,
                quota_nano_cny: None,
                spent_nano_cny: 0,
                concurrency_limit: Some(def_concurrency),
                rpm_limit: def_rpm,
                active: true,
                created_at: Some(Utc::now()),
                routing_mode: "auto_best_value".to_string(),
                allowed_models: Vec::new(),
                expires_at: None,
                deleted: false,
                raw_key: Some(raw_key.clone()),
                self_account_ids: Vec::new(),
            },
        );

        let info = SessionInfo {
            tenant_id,
            username: user.username.clone(),
            email: user.email.clone(),
            role: user.role.clone(),
            session_revision: user.session_revision,
        };
        let token = sign_session_token(&self.admin_token, &info, 180 * 86_400, true);
        drop(guard);
        self.persist_site_state().await;
        Ok((token, user, raw_key))
    }

    /// Selects the accessible group matching protocol & model with the lowest effective multiplier for `auto_best_value` keys.
    pub async fn select_best_value_group(
        &self,
        tenant_id: Uuid,
        model: &str,
        ingress: Protocol,
    ) -> Result<(Uuid, String, u32, u32), CanonicalError> {
        self.select_best_value_group_for_request(tenant_id, model, ingress, None).await
    }

    pub(crate) async fn select_best_value_group_for_request(
        &self,
        tenant_id: Uuid,
        model: &str,
        ingress: Protocol,
        native_web_tool: Option<NativeWebTool>,
    ) -> Result<(Uuid, String, u32, u32), CanonicalError> {
        let catalog = self.cache.pricing_snapshot().await;
        let guard = self.records.read().await;
        let tenant = guard.tenants.get(&tenant_id).ok_or_else(|| {
            CanonicalError::new(ErrorKind::Unauthorized, 401, "未找到该用户账号")
        })?;

        struct BestValueCandidate {
            unpriced: bool,
            no_proto_healthy: bool,
            no_explicit_model: bool,
            no_healthy: bool,
            eff_bps: u64,
            gid: Uuid,
            slug: String,
            rate_bps: u32,
            user_bps: u32,
        }
        let mut candidates: Vec<BestValueCandidate> = Vec::new();
        for g in &guard.groups {
            if !g.enabled || !user_can_access_group(tenant, g) {
                continue;
            }
            if !g.supports_model(model) || !g.allows_endpoint(model, refract_ir::EndpointKind::for_ingress(ingress)) {
                continue;
            }
            let gid = Uuid::parse_str(&g.id).unwrap_or_else(|_| Uuid::nil());
            let eff_u32 = resolve_user_group_multiplier_bps(tenant, g);
            let eff_bps = u64::from(eff_u32);

            if let Some((tool, id)) = native_web_tool.and_then(|tool| configured_web_tool_account(g, tool).map(|id| (tool, id))) {
                let eligible = guard.accounts.get(id).is_some_and(|account| account.enabled
                    && account.auth_error.is_none() && account.can_serve_configured_web_tool(tool))
                    && self.router.get_account(id).is_some_and(|slot| slot.is_routable(Instant::now()));
                if eligible {
                    candidates.push(BestValueCandidate {
                        unpriced: group_billing_model(&catalog, Some(g), &g.id, model).is_err(),
                        no_proto_healthy: false,
                        no_explicit_model: false,
                        no_healthy: false,
                        eff_bps,
                        gid,
                        slug: g.slug.clone(),
                        rate_bps: eff_u32,
                        user_bps: 10_000,
                    });
                }
                continue;
            }

            let mut has_supporting_account = false;
            let mut has_proto_healthy = false;
            let mapped_model = g.mapped_model(model);
            let mut has_explicit_model = mapped_model.is_some();
            for acc in guard.accounts.values() {
                if !acc.enabled || acc.owner_tenant_id.is_some() {
                    continue;
                }
                let in_group = acc.group_id == g.id || acc.group_ids.iter().any(|x| x == &g.id);
                if !in_group {
                    continue;
                }
                let upstream_model = acc.upstream_model_for_group(Some(g), model, false);
                if native_web_tool.is_some_and(|tool| !acc.supports_native_web_tool(tool, upstream_model)) || acc.fingerprint_paused(upstream_model)
                    || !account_supports_group_model(acc, model, mapped_model) {
                    continue;
                }
                has_supporting_account = true;
                if acc.upstream_models.iter().any(|m| m == model)
                    || acc.allowed_models.iter().any(|m| m == model)
                    || acc.model_mapping.contains_key(model)
                {
                    has_explicit_model = true;
                }
                let slot_healthy = self
                    .router
                    .get_account(&acc.id)
                    .is_some_and(|s| matches!(s.health, refract_router::AccountHealth::Healthy));
                if !slot_healthy {
                    continue;
                }
                let cap_ok = if ingress.is_image() {
                    acc.runtime.capabilities.image_generation
                        || acc
                            .runtime
                            .endpoint
                            .enabled_protocols
                            .contains(&Protocol::OpenAiImage)
                        || acc
                            .runtime
                            .endpoint
                            .enabled_protocols
                            .contains(&Protocol::GeminiImage)
                } else {
                    true
                };
                if !cap_ok {
                    continue;
                }
                if native_web_tool.is_some() || acc.select_model_protocol(ingress, &g.fallback_protocols, upstream_model).is_some() {
                    has_proto_healthy = true;
                }
            }

            if !has_supporting_account {
                continue;
            }
            let has_healthy = self.router.has_healthy_account(&g.id);
            candidates.push(BestValueCandidate {
                unpriced: group_billing_model(&catalog, Some(g), &g.id, model).is_err(),
                no_proto_healthy: !has_proto_healthy,
                no_explicit_model: !has_explicit_model,
                no_healthy: !has_healthy,
                eff_bps,
                gid,
                slug: g.slug.clone(),
                rate_bps: eff_u32,
                user_bps: 10_000,
            });
        }

        candidates.sort_by_key(|c| (c.unpriced, c.no_proto_healthy, c.no_explicit_model, c.no_healthy, c.eff_bps));
        if let Some(best) = candidates.into_iter().next() {
            Ok((best.gid, best.slug, best.rate_bps, best.user_bps))
        } else if let Some(tool) = native_web_tool {
            Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 503,
                format!("当前授权分组中暂无支持{}的可用渠道", tool.label())))
        } else {
            Err(CanonicalError::new(
                ErrorKind::BadRequest,
                400,
                format!("当前授权分组中暂无支持模型 \"{model}\" 的可用渠道"),
            ))
        }
    }

    pub async fn record_channel_outcome(
        &self,
        account_id: &str,
        ok: bool,
        status_code: u16,
        latency_ms: u64,
        err_msg: Option<String>,
    ) {
        let mut guard = self.records.write().await;
        if !ok {
            let error = refract_upstream::map_http_error(status_code, err_msg.as_deref().unwrap_or(""), None);
            if !crate::pipeline::counts_for_upstream_availability(&error)
                || (crate::pipeline::is_upstream_overload(&error)
                    && guard.accounts.get(account_id).is_some_and(|account| account.pool_mode))
            {
                return;
            }
        }
        let st = guard
            .channel_stats
            .entry(account_id.to_string())
            .or_default();
        st.total_checks += 1;
        if ok {
            st.success_checks += 1;
            st.last_ok = Some(true);
            st.last_error = None;
        } else {
            if status_code == 429 {
                st.fail_429 += 1;
            } else if status_code == 503 {
                st.fail_503 += 1;
            } else {
                st.fail_other += 1;
            }
            st.last_ok = Some(false);
            st.last_error = err_msg;
        }
        st.last_latency_ms = Some(latency_ms);
        st.last_checked_at = Some(Utc::now());
    }

    pub async fn apply_rate_limit_snapshot(
        &self,
        account_id: &str,
        rl: &refract_upstream::UpstreamRateLimitSnapshot,
    ) {
        let mut guard = self.records.write().await;
        let Some(acc) = guard.accounts.get_mut(account_id) else {
            return;
        };
        let now = Utc::now();
        let mut q = acc.oauth_quota.as_ref().map(|q| q.normalized_for_display(now)).unwrap_or_default();
        if let Some(p5) = rl.window_5h_used_pct {
            q.window_5h_absent = false;
            if p5 <= 0.0 {
                q.window_5h_used_pct = Some(0);
                q.window_5h_reset_at = None;
            } else {
                q.window_5h_used_pct = Some((p5.clamp(0.0, 999.0).round() as u32).max(1));
                if let Some(r5) = rl.window_5h_reset_at_secs {
                    q.window_5h_reset_at =
                        DateTime::<Utc>::from_timestamp(r5, 0);
                }
            }
        } else if let Some(r5) = rl.window_5h_reset_at_secs {
            q.window_5h_reset_at = DateTime::<Utc>::from_timestamp(r5, 0);
        }
        if let Some(p7) = rl.window_7d_used_pct {
            if p7 <= 0.0 {
                q.window_7d_used_pct = Some(0);
                q.window_7d_reset_at = None;
            } else {
                q.window_7d_used_pct = Some((p7.clamp(0.0, 999.0).round() as u32).max(1));
                if let Some(r7) = rl.window_7d_reset_at_secs {
                    q.window_7d_reset_at =
                        DateTime::<Utc>::from_timestamp(r7, 0);
                }
            }
        } else if let Some(r7) = rl.window_7d_reset_at_secs {
            q.window_7d_reset_at = DateTime::<Utc>::from_timestamp(r7, 0);
        }
        q.updated_at = Some(now);
        // Quota windows have their own thresholds and resets. Only explicit
        // upstream rate limits should set the independent 429 deadline.
        acc.oauth_quota = Some(q.normalized_for_display(now));
        if acc.owner_tenant_id.is_none() {
            self.sync_account_constraints_to_router(acc);
        }
    }

    pub fn sync_account_constraints_to_router(&self, acc: &AccountAdminRecord) {
        sync_account_constraints_with_router(&self.router, acc);
    }

    pub async fn apply_oauth_refresh_updates(&self) -> bool {
        let mut records = self.records.write().await;
        let updates = self.creds.take_refresh_updates();
        let had_updates = !updates.is_empty();
        for update in updates {
            if update.provider != refract_upstream::OAuthProvider::ChatGptCodex {
                continue;
            }
            let Some(account) = records.accounts.get_mut(&update.account_id) else { continue };
            let Some(credential) = self.creds.get(&update.account_id).await else { continue };
            if !update.matches(&credential) {
                continue;
            }
            if update.revoked {
                account.auth_error = Some(OPENAI_REFRESH_REAUTHORIZE.into());
            } else {
                if matches!(account.auth_error.as_deref(), Some(OPENAI_REFRESH_REAUTHORIZE | "OAuth 凭据已失效，请重新授权")) {
                    account.auth_error = None;
                }
                if account.temp_unschedulable_reason.as_deref() == Some(OPENAI_401_COOLDOWN)
                    && account.temp_unschedulable_until.is_none_or(|until| {
                        until <= update.completed_at + chrono::Duration::minutes(10)
                    })
                {
                    account.temp_unschedulable_until = None;
                    account.temp_unschedulable_reason = None;
                }
            }
            if account.owner_tenant_id.is_none() {
                self.sync_account_constraints_to_router(account);
            }
        }
        had_updates
    }

}

pub(crate) const OPENAI_401_COOLDOWN: &str = "Upstream 401 temporary cooldown (1/2)";
pub(crate) const OPENAI_REFRESH_REAUTHORIZE: &str = "OpenAI Refresh Token 已失效，请重新授权";

pub fn sync_account_constraints_with_router(router: &RouterEngine, acc: &AccountAdminRecord) {
    let mut limits = refract_router::AccountSchedulingConstraints::default();
    limits.auth_error = acc.auth_error.is_some();
    limits.provider_quota = account_provider_quota(acc);
    limits.temp_unschedulable_until_epoch = acc.temp_unschedulable_until.map(|t| t.timestamp());
    limits.temp_unschedulable_reason.clone_from(&acc.temp_unschedulable_reason);
    limits.rate_limit_reset_at_epoch = acc.rate_limit_reset_at.map(|t| t.timestamp());
    limits.overload_until_epoch = acc.overload_until.map(|t| t.timestamp());
    limits.model_rate_limits_epoch = acc.model_rate_limits.iter()
        .map(|(model, until)| (model.clone(), until.timestamp())).collect();
    limits.concurrency_limit = acc.concurrency_limit.unwrap_or(0);
    limits.pause_5h_threshold = acc.auto_pause_5h_threshold.unwrap_or(100.0);
    limits.pause_7d_threshold = acc.auto_pause_7d_threshold.unwrap_or(100.0);
    if let Some(q) = &acc.oauth_quota {
        if !q.window_5h_absent {
            limits.quota_5h_used_pct = q.window_5h_used_pct.map(f64::from);
            limits.quota_5h_reset_at_epoch = q.window_5h_reset_at.map(|t| t.timestamp());
        }
        limits.quota_7d_used_pct = q.window_7d_used_pct.map(f64::from);
        limits.quota_7d_reset_at_epoch = q.window_7d_reset_at.map(|t| t.timestamp());
    }
    router.replace_account_constraints(&acc.id, limits);
}

pub fn account_provider_quota(account: &AccountAdminRecord) -> refract_router::AccountProviderQuota {
    let mut preference = refract_router::AccountProviderQuota::default();
    if let Some(balance) = account.last_balance.as_ref() {
        let command_code = account.manages_command_code_balance();
        preference.enforce_windows = command_code
            && refract_upstream::extract_json_number(&balance.raw, "credits.purchasedCredits") == Some(0.0);
        for window in &balance.windows {
            if window.period == "monthly" && balance.window_error.is_some() { continue; }
            let reset = window.resets_at.map(|date| date.timestamp());
            if window.limit > 0.0 {
                preference.windows.push((window.used / window.limit * 100.0, reset));
            }
        }
    }
    preference
}

pub fn account_supports_model(acc: &AccountAdminRecord, model: &str) -> bool {
    if refract_router::resolve_wildcard_map(&acc.model_mapping, model).is_some() {
        return true;
    }
    if !acc.allowed_models.is_empty() {
        return acc
            .allowed_models
            .iter()
            .any(|m| refract_router::matches_model_pattern(m, model));
    }
    if !acc.upstream_models.is_empty() {
        return acc
            .upstream_models
            .iter()
            .any(|m| refract_router::matches_model_pattern(m, model));
    }
    true
}

pub(crate) fn configured_web_tool_account(group: &GroupConfig, tool: NativeWebTool) -> Option<&str> {
    match tool {
        NativeWebTool::Search => group.web_tool_channels.search.as_deref(),
        NativeWebTool::Fetch => group.web_tool_channels.fetch.as_deref(),
    }
}

pub(crate) fn account_supports_group_model(
    account: &AccountAdminRecord,
    model: &str,
    group_target: Option<&str>,
) -> bool {
    resolve_group_channel_mapping(account, model, group_target).is_some()
        || account_supports_model(account, group_target.unwrap_or(model))
        || (!account.allowed_models.is_empty() && account_supports_model(account, model))
}

pub(crate) fn resolve_group_channel_mapping<'a>(
    account: &'a AccountAdminRecord,
    model: &str,
    group_target: Option<&str>,
) -> Option<&'a str> {
    refract_router::resolve_wildcard_map(&account.model_mapping, model)
        .or_else(|| {
            group_target.and_then(|target| refract_router::resolve_wildcard_map(&account.model_mapping, target))
        })
        .map(String::as_str)
}

pub(crate) fn group_billing_model<'a>(
    catalog: &refract_store::PricingCatalog,
    group: Option<&'a GroupConfig>,
    group_id: &str,
    model: &'a str,
) -> Result<&'a str, CanonicalError> {
    match catalog.resolve_user_rule(model, Some(group_id)) {
        Ok(_) => Ok(model),
        Err(error) => group.and_then(|group| group.mapped_model(model))
            .filter(|target| catalog.resolve_user_rule(target, Some(group_id)).is_ok())
            .ok_or(error),
    }
}

fn commission_amount(amount: i64, rate_bps: u32) -> i64 {
    ((i128::from(amount) * i128::from(rate_bps.min(10_000))) / 10_000) as i64
}

pub(crate) fn credit_payment_commission(
    records: &mut LocalRuntimeRecords,
    order: &PaymentOrderRecord,
) -> i64 {
    let invitee_id = order.tenant_id;
    let recharge_nano = order.amount_nano_cny;
    if !order.eligible_for_commission()
        || !records.site_settings.aff_enabled
        || recharge_nano <= 0
        || records.site_settings.aff_rate_bps == 0
    {
        return 0;
    }
    let Some((inviter_id, invitee_name)) = records
        .tenants
        .get(&invitee_id)
        .and_then(|t| t.invited_by.map(|inv| (inv, t.username.clone())))
    else {
        return 0;
    };
    if inviter_id == invitee_id
        || records.aff_commissions.iter().any(|c| c.payment_order_id == Some(order.id))
    {
        return 0;
    }
    let rate_bps = records.site_settings.aff_rate_bps;
    let raw_comm = commission_amount(recharge_nano, rate_bps);
    if raw_comm <= 0 {
        return 0;
    }
    let prior_pair_total: i64 = records
        .aff_commissions
        .iter()
        .filter(|c| c.inviter_id == inviter_id && c.invitee_id == invitee_id && c.is_online_payment())
        .map(|c| c.commission_nano_cny)
        .sum();
    let cap = records.site_settings.aff_max_per_user_nano_cny;
    let granted = if cap > 0 {
        raw_comm.min((cap - prior_pair_total).max(0))
    } else {
        raw_comm
    };
    if granted <= 0 {
        return 0;
    }
    if let Some(inviter) = records.tenants.get_mut(&inviter_id) {
        inviter.aff_balance_nano_cny += granted;
        inviter.aff_total_earned_nano_cny += granted;
    } else {
        return 0;
    }
    records.aff_commissions.push(AffCommissionRecord {
        id: Uuid::now_v7().to_string(),
        inviter_id,
        invitee_id,
        invitee_username: invitee_name,
        source_kind: "online_recharge".into(),
        payment_order_id: Some(order.id),
        recharge_nano_cny: recharge_nano,
        commission_nano_cny: granted,
        created_at: Utc::now(),
    });
    granted
}

/// Resolves a user's effective billing multiplier for a group using direct override priority:
/// per-group override -> user-level custom multiplier (when != 1.0x) -> group base multiplier.
pub fn resolve_user_group_multiplier_bps(tenant: &TenantRecord, group: &GroupConfig) -> u32 {
    tenant
        .group_multipliers_bps
        .get(&group.id)
        .or_else(|| tenant.group_multipliers_bps.get(&group.slug))
        .copied()
        .unwrap_or(if tenant.rate_multiplier_bps != 10_000 {
            tenant.rate_multiplier_bps
        } else {
            group.rate_multiplier_bps
        })
}

pub fn user_can_access_group(tenant: &TenantRecord, group: &GroupConfig) -> bool {
    if !group.enabled {
        return false;
    }
    if tenant.role == "admin" {
        return true;
    }
    match group.visibility {
        GroupVisibility::Public => {
            if !tenant.restrict_public_groups {
                true
            } else {
                tenant
                    .allowed_public_groups
                    .iter()
                    .any(|x| x == &group.id || x == &group.slug)
            }
        }
        GroupVisibility::Exclusive => tenant
            .allowed_exclusive_groups
            .iter()
            .any(|x| x == &group.id || x == &group.slug),
    }
}

fn seed_default_groups(router: &RouterEngine, records: &mut LocalRuntimeRecords) {
    let defaults = [
        (
            "01930000-0000-7000-8000-000000000001",
            "openai",
            "OpenAI",
            "官方与高性价比 OpenAI 系列通用分组，支持 GPT / 图像与 Responses 协议",
            GroupCategory::OpenAi,
            vec![
                Protocol::OpenAiResponses,
                Protocol::OpenAiChat,
                Protocol::OpenAiImage,
            ],
        ),
        (
            "01930000-0000-7000-8000-000000000002",
            "claude",
            "Claude",
            "Anthropic Claude 系列编程与推理主力分组，原生支持 Messages 协议",
            GroupCategory::Claude,
            vec![Protocol::AnthropicMessages, Protocol::OpenAiChat],
        ),
        (
            "01930000-0000-7000-8000-000000000003",
            "gemini",
            "Gemini",
            "Google Gemini 多模态与图像生成分组，支持原生 GenAI 协议",
            GroupCategory::Gemini,
            vec![Protocol::GeminiGenAi, Protocol::GeminiImage],
        ),
        (
            "01930000-0000-7000-8000-000000000004",
            "deepseek",
            "DeepSeek",
            "DeepSeek V3/R1 高性价比文本与工具调用分组",
            GroupCategory::DeepSeek,
            vec![Protocol::OpenAiChat, Protocol::AnthropicMessages],
        ),
        (
            "01930000-0000-7000-8000-000000000005",
            "image",
            "生图",
            "图像生成与编辑专用路由分组，兼容 GPT Image 与 Gemini 生图协议",
            GroupCategory::Custom("image".to_string()),
            vec![
                Protocol::OpenAiImage,
                Protocol::GeminiImage,
                Protocol::OpenAiChat,
            ],
        ),
    ];

    for (idx, (id, slug, name, description, category, fallback_protocols)) in
        defaults.into_iter().enumerate()
    {
        let grp = GroupConfig {
            id: id.to_string(),
            slug: slug.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            category,
            rate_multiplier_bps: 10000,
            supported_models: vec!["*".to_string()],
            restrict_models: false,
            fallback_protocols,
            model_endpoints: Default::default(),
            failback_policy: FailbackPolicy::default(),
            visibility: GroupVisibility::Public,
            min_profit_margin_bps: 0,
            model_mapping: BTreeMap::new(),
            system_prompt_enabled: false,
            system_prompt: String::new(),
            enabled: true,
            sort_order: idx as i32,
            web_search_price_per_call_nano: None,
            web_fetch_price_per_call_nano: None,
            web_tool_channels: Default::default(),
            deepseek_chat_compatibility: Default::default(),
            model_routing: BTreeMap::new(),
            fallback_group_id: None,
        };
        router.register_group(grp.clone());
        records.groups.push(grp);
    }
}

fn seed_local_dev_tenant(records: &mut LocalRuntimeRecords, dev_fixture: bool) {
    let tenant_id = Uuid::parse_str("01930000-0000-7000-8000-000000000101").unwrap();
    let group_id = Uuid::parse_str("01930000-0000-7000-8000-000000000001").unwrap();
    let default_username = std::env::var("REFRACT_DEFAULT_ADMIN_USERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Admin".to_string());
    let default_email = std::env::var("REFRACT_DEFAULT_ADMIN_EMAIL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin@refract.dev".to_string());
    let configured_password = std::env::var("REFRACT_DEFAULT_ADMIN_PASSWORD").ok();
    let password_hash = if dev_fixture {
        legacy_password_digest(configured_password.as_deref().unwrap_or("refract123456"))
    } else {
        configured_password.as_deref().filter(|value| value.len() >= 12 && *value != "refract123456")
            .and_then(|password| encode_password(password).ok()).unwrap_or_default()
    };
    records.tenants.insert(
        tenant_id,
        TenantRecord {
            id: tenant_id,
            username: default_username,
            email: Some(default_email),
            password_hash,
            session_revision: 0,
            role: "admin".to_string(),
            balance_nano_cny: if dev_fixture { 100 * NANO_PER_CNY } else { 0 },
            balance_alert: BalanceAlertSettings::default(),
            rate_multiplier_bps: 10000,
            active: true,
            created_at: Utc::now(),
            allowed_exclusive_groups: Vec::new(),
            restrict_public_groups: false,
            allowed_public_groups: Vec::new(),
            group_multipliers_bps: BTreeMap::new(),
            note: None,
            concurrency_limit: Some(10),
            aff_code: generate_aff_code(tenant_id),
            invited_by: None,
            aff_balance_nano_cny: 0,
            aff_total_earned_nano_cny: 0,
            allow_self_accounts: true,
        },
    );

    if dev_fixture {
        guard_insert_local_key(records, tenant_id, group_id);
    }
}

fn guard_insert_local_key(
    records: &mut LocalRuntimeRecords,
    tenant_id: Uuid,
    group_id: Uuid,
) {
    let key_hash = hash_secret(DEFAULT_LOCAL_DEV_KEY);
    records.api_keys.insert(
        key_hash.clone(),
        ApiKeyRecord {
            reward_key: false,
            id: Uuid::parse_str("01930000-0000-7000-8000-000000000201").unwrap(),
            tenant_id,
            group_id,
            group_slug: "openai".to_string(),
            name: "Local Dev Key".to_string(),
            key_prefix: "sk-refract...".to_string(),
            key_hash,
            quota_nano_cny: None,
            spent_nano_cny: 0,
            concurrency_limit: Some(32),
            rpm_limit: None,
            active: true,
            created_at: None,
            routing_mode: "fixed_group".to_string(),
            allowed_models: Vec::new(),
            expires_at: None,
            deleted: false,
            raw_key: Some(DEFAULT_LOCAL_DEV_KEY.to_string()),
            self_account_ids: Vec::new(),
        },
    );
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SignedSessionClaims {
    tenant_id: Uuid,
    username: String,
    email: Option<String>,
    role: String,
    exp: i64,
    #[serde(default)]
    session_revision: u64,
    #[serde(default)]
    remember_me: bool,
    #[serde(default)]
    nonce: Uuid,
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let mut h = Sha256::new();
        h.update(key);
        k_block[..32].copy_from_slice(&h.finalize());
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let (chunks, _) = bytes.as_chunks::<2>();
    for chunk in chunks {
        let hi = (chunk[0] as char).to_digit(16)? as u8;
        let lo = (chunk[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn session_signing_key(admin_token: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"refract-session-v1:");
    hasher.update(admin_token.as_bytes());
    hasher.finalize().into()
}

fn sign_session_token(admin_token: &str, info: &SessionInfo, ttl_secs: i64, remember_me: bool) -> String {
    let claims = SignedSessionClaims {
        tenant_id: info.tenant_id,
        username: info.username.clone(),
        email: info.email.clone(),
        role: info.role.clone(),
        exp: Utc::now().timestamp() + ttl_secs,
        session_revision: info.session_revision,
        remember_me,
        nonce: Uuid::now_v7(),
    };
    let payload_bytes = serde_json::to_vec(&claims).unwrap_or_default();
    let payload_hex = to_hex(&payload_bytes);
    let key = session_signing_key(admin_token);
    let mac = hmac_sha256(&key, payload_hex.as_bytes());
    format!("rfr_st1.{payload_hex}.{}", to_hex(&mac))
}

fn verify_signed_session_token(admin_token: &str, token: &str) -> Option<SignedSessionClaims> {
    let rest = token.strip_prefix("rfr_st1.")?;
    let (payload_hex, sig_hex) = rest.split_once('.')?;
    let sig_bytes = from_hex(sig_hex)?;
    let key = session_signing_key(admin_token);
    let expected = hmac_sha256(&key, payload_hex.as_bytes());
    if sig_bytes.len() != expected.len() {
        return None;
    }
    let diff = sig_bytes
        .iter()
        .zip(expected.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if diff != 0 {
        return None;
    }
    let payload_bytes = from_hex(payload_hex)?;
    let claims: SignedSessionClaims = serde_json::from_slice(&payload_bytes).ok()?;
    if Utc::now().timestamp() >= claims.exp {
        return None;
    }
    Some(claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServerConfig;

    #[tokio::test]
    async fn account_admission_gives_the_next_slot_to_waiting_sessions() {
        let state = AppState::new_local("test-admin");
        let (id, limit, timeout) = ("shared-account", Some(1), Duration::from_secs(1));
        assert!(state.try_acquire_account_conc(id, limit));

        let mut first = Box::pin(state.wait_for_account_conc(id, limit, timeout));
        let mut second = Box::pin(state.wait_for_account_conc(id, limit, timeout));
        let mut cancelled = Box::pin(state.wait_for_account_conc(id, limit, timeout));
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut second).is_pending());
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        assert!(!state.wait_for_account_conc(id, limit, timeout).await);
        drop(cancelled);
        assert!(!state.wait_for_account_conc(id, limit, Duration::ZERO).await);

        state.release_account_conc(id);
        assert_eq!(state.active_account_conc(id), 0);
        assert!(!state.try_acquire_account_conc(id, limit));
        assert!(futures_util::poll!(&mut second).is_pending());
        assert!(first.await);
        assert_eq!(state.active_account_conc(id), 1);
        state.release_account_conc(id);
        assert!(second.await);
        state.release_account_conc(id);
        assert!(state.try_acquire_account_conc(id, limit));
    }

    #[tokio::test]
    async fn signed_session_survives_memory_reset_and_respects_logout() {
        let mut cfg = ServerConfig::from_env();
        cfg.database_url = None;
        let state = AppState::from_config(&cfg).await.unwrap();
        {
            let guard = state.records.read().await;
            assert!(guard.groups.is_empty());
            assert!(guard.api_keys.is_empty());
            assert!(guard.accounts.is_empty());
        }
        let (token, user, default_key) = state
            .login_with_password("admin@refract.dev", "refract123456", true)
            .await
            .unwrap();
        assert!(token.starts_with("rfr_st1."));
        assert_eq!(user.role, "admin");
        assert_eq!(user.balance_nano_cny, 0);
        assert!(default_key.is_none());

        let recovered = state.verify_session(&token).await;
        assert!(recovered.is_some());
        assert_eq!(recovered.unwrap().tenant_id, user.id);

        // Logout invalidates token
        state.logout_session(&token).await;
        assert!(state.verify_session(&token).await.is_none());
    }

    #[tokio::test]
    async fn best_value_group_routes_image_to_image_group_even_with_other_healthy_groups() {
        let state = AppState::new_local("test-admin");

        let chat_acc_id = "acc-chat-1".to_string();
        let img_acc_id = "acc-img-1".to_string();

        // Register a healthy chat account in OpenAI group (index 0, same 1.0x price)
        let mut chat_ep = refract_ir::ProtocolEndpointConfig::new("https://chat.example.com/v1");
        chat_ep.enabled_protocols.insert(Protocol::OpenAiChat);
        state.router.upsert_account(refract_router::AccountSlot {
            id: chat_acc_id.clone(),
            group_id: "01930000-0000-7000-8000-000000000001".to_string(),
            group_ids: vec!["01930000-0000-7000-8000-000000000001".to_string()],
            name: "Chat Pool".to_string(),
            role: refract_router::AccountRole::Primary,
            priority: 100,
            weight: 100,
            endpoint: chat_ep.clone(),
            capabilities: refract_ir::CapabilityFlags::default(),
            health: refract_router::AccountHealth::Healthy,
        });

        // Register a healthy image account in Image group (index 4, same 1.0x price)
        let mut img_ep = refract_ir::ProtocolEndpointConfig::new("https://img.example.com/v1");
        img_ep.enabled_protocols.insert(Protocol::OpenAiImage);
        let img_caps = refract_ir::CapabilityFlags {
            image_generation: true,
            ..Default::default()
        };
        state.router.upsert_account(refract_router::AccountSlot {
            id: img_acc_id.clone(),
            group_id: "01930000-0000-7000-8000-000000000005".to_string(),
            group_ids: vec!["01930000-0000-7000-8000-000000000005".to_string()],
            name: "Image Pool".to_string(),
            role: refract_router::AccountRole::Primary,
            priority: 100,
            weight: 100,
            endpoint: img_ep.clone(),
            capabilities: img_caps.clone(),
            health: refract_router::AccountHealth::Healthy,
        });

        {
            let mut guard = state.records.write().await;
            guard.accounts.insert(
                chat_acc_id.clone(),
                AccountAdminRecord {
                    id: chat_acc_id,
                    group_id: "01930000-0000-7000-8000-000000000001".to_string(),
                    group_ids: vec!["01930000-0000-7000-8000-000000000001".to_string()],
                    name: "Chat Pool".to_string(),
                    note: String::new(),
                    platform: "openai".to_string(),
                    account_type: "apikey".to_string(),
                    extra_meta: BTreeMap::new(),
                    role: refract_router::AccountRole::Primary,
                    priority: 100,
                    weight: 100,
                    concurrency_limit: None,
                    responses_websocket: false,
                    credential_kind: "api_key".to_string(),
                    balance_probe: None,
                    auth_error: None,
                    last_balance: None,
                    probe_results: BTreeMap::new(),
                    protocol_probe_models: BTreeMap::new(),
                    model_protocol_checks: BTreeMap::new(),
                    model_protocol_modes: BTreeMap::new(),
                    cost_multiplier_bps: 10000,
                    declared_multiplier_bps: None,
                    model_cost_multipliers_bps: BTreeMap::new(),
                    web_tool_costs: WebToolCosts::default(),
                    allowed_models: vec![],
                    upstream_models: vec!["gpt-4o".to_string()],
                    model_mapping: BTreeMap::new(),
                    proxy_id: None,
                    admin_managed_proxy: false,
                    oauth_quota: None,
                    enabled: true,
                    owner_tenant_id: None,
                    member_tenant_ids: Vec::new(),
                    fingerprint_monitor: None,
                    pool_mode: false,
                    pool_mode_retry_count: 3,
                    pool_mode_retry_status_codes: vec![401, 403, 429],
                    temp_unschedulable_enabled: false,
                    temp_unschedulable_rules: Vec::new(),
                    temp_unschedulable_until: None,
                    temp_unschedulable_reason: None,
                    rate_limit_reset_at: None,
                    overload_until: None,
                    model_rate_limits: BTreeMap::new(),
                    auto_pause_5h_threshold: None,
                    auto_pause_7d_threshold: None,
                    compact_model_mapping: BTreeMap::new(),
                    intercept_warmup: false,
                    blocked_betas: Vec::new(),
                    last_balance_checked_at: None,
                    last_balance_error: None,
                    balance_alert_cycle: Default::default(),
                    openai_403_strikes: Vec::new(),

                    runtime: AccountRuntimeDto {
                        endpoint: chat_ep,
                        capabilities: refract_ir::CapabilityFlags::default(),
                        proxy: refract_upstream::AccountProxyConfig::Direct,
                        profile: refract_upstream::ProfileKind::Generic,
            device: None,
        },
                },
            );
            guard.accounts.insert(
                img_acc_id.clone(),
                AccountAdminRecord {
                    id: img_acc_id,
                    group_id: "01930000-0000-7000-8000-000000000005".to_string(),
                    group_ids: vec!["01930000-0000-7000-8000-000000000005".to_string()],
                    name: "Image Pool".to_string(),
                    note: String::new(),
                    platform: "image".to_string(),
                    account_type: "apikey".to_string(),
                    extra_meta: BTreeMap::new(),
                    role: refract_router::AccountRole::Primary,
                    priority: 100,
                    weight: 100,
                    concurrency_limit: None,
                    responses_websocket: false,
                    credential_kind: "api_key".to_string(),
                    balance_probe: None,
                    auth_error: None,
                    last_balance: None,
                    probe_results: BTreeMap::new(),
                    protocol_probe_models: BTreeMap::new(),
                    model_protocol_checks: BTreeMap::new(),
                    model_protocol_modes: BTreeMap::new(),
                    cost_multiplier_bps: 10000,
                    declared_multiplier_bps: None,
                    model_cost_multipliers_bps: BTreeMap::new(),
                    web_tool_costs: WebToolCosts::default(),
                    allowed_models: vec![],
                    upstream_models: vec!["gpt-image-2.6-sunburst".to_string()],
                    model_mapping: BTreeMap::new(),
                    proxy_id: None,
                    admin_managed_proxy: false,
                    oauth_quota: None,
                    enabled: true,
                    owner_tenant_id: None,
                    member_tenant_ids: Vec::new(),
                    fingerprint_monitor: None,
                    pool_mode: false,
                    pool_mode_retry_count: 3,
                    pool_mode_retry_status_codes: vec![401, 403, 429],
                    temp_unschedulable_enabled: false,
                    temp_unschedulable_rules: Vec::new(),
                    temp_unschedulable_until: None,
                    temp_unschedulable_reason: None,
                    rate_limit_reset_at: None,
                    overload_until: None,
                    model_rate_limits: BTreeMap::new(),
                    auto_pause_5h_threshold: None,
                    auto_pause_7d_threshold: None,
                    compact_model_mapping: BTreeMap::new(),
                    intercept_warmup: false,
                    blocked_betas: Vec::new(),
                    last_balance_checked_at: None,
                    last_balance_error: None,
                    balance_alert_cycle: Default::default(),
                    openai_403_strikes: Vec::new(),

                    runtime: AccountRuntimeDto {
                        endpoint: img_ep,
                        capabilities: img_caps,
                        proxy: refract_upstream::AccountProxyConfig::Direct,
                        profile: refract_upstream::ProfileKind::Generic,
            device: None,
        },
                },
            );
        }

        let dev_tenant = Uuid::parse_str("01930000-0000-7000-8000-000000000101").unwrap();
        let (_, slug, _, _) = state
            .select_best_value_group(dev_tenant, "gpt-image-2.6-sunburst", Protocol::OpenAiImage)
            .await
            .unwrap();
        assert_eq!(slug, "image");
    }

    #[test]
    fn effective_group_multiplier_overrides_instead_of_multiplying() {
        let mut grp = GroupConfig {
            id: "g1".to_string(),
            slug: "vip".to_string(),
            name: "VIP".to_string(),
            description: String::new(),
            category: GroupCategory::OpenAi,
            visibility: GroupVisibility::Public,
            rate_multiplier_bps: 8000,
            min_profit_margin_bps: 0,
            failback_policy: refract_router::FailbackPolicy::default(),
            fallback_protocols: Vec::new(),
            supported_models: Vec::new(),
            restrict_models: false,
            model_mapping: BTreeMap::new(),
            system_prompt_enabled: false,
            system_prompt: String::new(),
            sort_order: 1,
            enabled: true,
            web_search_price_per_call_nano: None,
            web_fetch_price_per_call_nano: None,
            web_tool_channels: Default::default(),
            deepseek_chat_compatibility: Default::default(),
            model_routing: BTreeMap::new(),
            fallback_group_id: None,
            model_endpoints: Default::default(),
        };
        let mut tenant = TenantRecord {
            id: Uuid::now_v7(),
            username: "u1".to_string(),
            email: None,
            password_hash: String::new(),
            session_revision: 0,
            role: "user".to_string(),
            balance_nano_cny: 0,
            balance_alert: BalanceAlertSettings::default(),
            rate_multiplier_bps: 10_000,
            active: true,
            created_at: Utc::now(),
            allowed_exclusive_groups: Vec::new(),
            restrict_public_groups: false,
            allowed_public_groups: Vec::new(),
            group_multipliers_bps: BTreeMap::new(),
            note: None,
            concurrency_limit: None,
            aff_code: "RF000001".to_string(),
            invited_by: None,
            aff_balance_nano_cny: 0,
            aff_total_earned_nano_cny: 0,
            allow_self_accounts: false,
        };

        // 1. Default user rate (1.0x) inherits group rate (0.8x = 8000)
        assert_eq!(resolve_user_group_multiplier_bps(&tenant, &grp), 8000);

        // 2. Global user override (0.5x = 5000) directly replaces group rate (0.5x, NOT 0.8 * 0.5)
        tenant.rate_multiplier_bps = 5000;
        assert_eq!(resolve_user_group_multiplier_bps(&tenant, &grp), 5000);

        // 3. Per-group override (0.4x = 4000) directly replaces both group & global user rate
        tenant.group_multipliers_bps.insert("vip".to_string(), 4000);
        assert_eq!(resolve_user_group_multiplier_bps(&tenant, &grp), 4000);

        grp.rate_multiplier_bps = 12_000;
        assert_eq!(resolve_user_group_multiplier_bps(&tenant, &grp), 4000);
    }

    #[test]
    fn aff_commission_enforces_rate_and_per_user_cap() {
        let mut records = LocalRuntimeRecords::default();
        records.site_settings.aff_enabled = true;
        records.site_settings.aff_rate_bps = 1000; // 10%
        records.site_settings.aff_max_per_user_nano_cny = 15 * NANO_PER_CNY; // cap ¥15

        let inviter_id = Uuid::now_v7();
        let invitee_id = Uuid::now_v7();
        records.tenants.insert(
            inviter_id,
            TenantRecord {
                id: inviter_id,
                username: "inviter".into(),
                email: None,
                password_hash: String::new(),
                session_revision: 0,
                role: "user".into(),
                balance_nano_cny: 0,
                balance_alert: BalanceAlertSettings::default(),
                rate_multiplier_bps: 10_000,
                active: true,
                created_at: Utc::now(),
                allowed_exclusive_groups: Vec::new(),
                restrict_public_groups: false,
                allowed_public_groups: Vec::new(),
                group_multipliers_bps: BTreeMap::new(),
                note: None,
                concurrency_limit: None,
                aff_code: generate_aff_code(inviter_id),
                invited_by: None,
                aff_balance_nano_cny: 0,
                aff_total_earned_nano_cny: 0,
                allow_self_accounts: false,
            },
        );
        records.tenants.insert(
            invitee_id,
            TenantRecord {
                id: invitee_id,
                username: "invitee".into(),
                email: None,
                password_hash: String::new(),
                session_revision: 0,
                role: "user".into(),
                balance_nano_cny: 0,
                balance_alert: BalanceAlertSettings::default(),
                rate_multiplier_bps: 10_000,
                active: true,
                created_at: Utc::now(),
                allowed_exclusive_groups: Vec::new(),
                restrict_public_groups: false,
                allowed_public_groups: Vec::new(),
                group_multipliers_bps: BTreeMap::new(),
                note: None,
                concurrency_limit: None,
                aff_code: generate_aff_code(invitee_id),
                invited_by: Some(inviter_id),
                aff_balance_nano_cny: 0,
                aff_total_earned_nano_cny: 0,
                allow_self_accounts: false,
            },
        );

        let now = Utc::now();
        let mut order: PaymentOrderRecord = serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(), "out_trade_no": "first", "tenant_id": invitee_id,
            "username": "user", "provider_id": "test", "provider_name": "test",
            "provider_type": "test", "amount_nano_cny": 100 * NANO_PER_CNY, "amount_cny": "100",
            "status": "pending", "notify_url": "", "created_at": now, "expires_at": now,
        })).unwrap();
        assert_eq!(credit_payment_commission(&mut records, &order), 0);
        order.status = "paid".into();
        order.refund_amount_nano_cny = NANO_PER_CNY;
        assert_eq!(credit_payment_commission(&mut records, &order), 0);
        order.refund_amount_nano_cny = 0;
        assert_eq!(credit_payment_commission(&mut records, &order), 10 * NANO_PER_CNY);
        assert_eq!(credit_payment_commission(&mut records, &order), 0);
        order.id = Uuid::now_v7();
        order.out_trade_no = "second".into();
        assert_eq!(credit_payment_commission(&mut records, &order), 5 * NANO_PER_CNY);
        order.id = Uuid::now_v7();
        assert_eq!(credit_payment_commission(&mut records, &order), 0);
        assert_eq!(records.tenants[&inviter_id].aff_balance_nano_cny, 15 * NANO_PER_CNY);
    }

    #[test]
    fn probe_rejections_match_live_endpoint_errors() {
        for (status, message, rejected) in [
            (404, "404 page not found", true),
            (405, "Method Not Allowed", true),
            (400, "Unsupported endpoint", true),
            (400, "请求被拒绝", false),
            (404, "model not found", false),
            (503, "Service temporarily unavailable", false),
        ] {
            let error = refract_upstream::map_http_error(status, message, None);
            assert_eq!(is_explicit_endpoint_rejection(&error), rejected);
            assert_eq!(is_confirmed_protocol_rejection(&format!("HTTP {status}: {message}")), rejected);
        }
        assert!(!is_confirmed_protocol_rejection("request failed: error sending request"));
    }

    #[test]
    fn email_alias_dedup_whitelist_and_aff_unlimited_default() {
        assert_eq!(SiteSettings::default().aff_max_per_user_nano_cny, 0);
        assert_eq!(
            normalize_email_for_alias_dedup(" U.S.er+promo@GoogleMail.COM. "),
            "user@gmail.com"
        );
        assert_eq!(
            normalize_email_for_alias_dedup("alice.bob+tag@qq.com"),
            "alice.bob@qq.com"
        );
        let wl = vec!["@gmail.com".into(), "qq.com".into(), "*.edu.cn".into()];
        assert!(is_email_domain_allowed("user@gmail.com", &wl));
        assert!(is_email_domain_allowed("12345@qq.com", &wl));
        assert!(is_email_domain_allowed("stu@mail.tsinghua.edu.cn", &wl));
        assert!(!is_email_domain_allowed("bot@tempmail.org", &wl));
    }

    #[test]
    fn oauth_quota_normalized_for_display_clears_unstarted_expired_and_absent_windows() {
        let now = Utc::now();
        let future = now + chrono::Duration::hours(3);
        let past = now - chrono::Duration::minutes(5);

        let snap = OAuthQuotaSnapshot {
            window_5h_used_pct: Some(0),
            window_5h_reset_at: Some(future),
            window_7d_used_pct: Some(42),
            window_7d_reset_at: Some(past),
            window_5h_absent: false,
            updated_at: Some(now),
        };
        let norm = snap.normalized_for_display(now);
        assert_eq!(norm.window_5h_used_pct, Some(0));
        assert_eq!(norm.window_5h_reset_at, None);
        assert_eq!(norm.window_7d_used_pct, Some(0));
        assert_eq!(norm.window_7d_reset_at, None);

        let absent_snap = OAuthQuotaSnapshot {
            window_5h_used_pct: Some(10),
            window_5h_reset_at: Some(future),
            window_7d_used_pct: Some(25),
            window_7d_reset_at: Some(future),
            window_5h_absent: true,
            updated_at: Some(now),
        };
        let absent_norm = absent_snap.normalized_for_display(now);
        assert_eq!(absent_norm.window_5h_used_pct, None);
        assert_eq!(absent_norm.window_5h_reset_at, None);
        assert_eq!(absent_norm.window_7d_used_pct, Some(25));
        assert_eq!(absent_norm.window_7d_reset_at, Some(future));
    }

    #[tokio::test]
    async fn successful_legacy_login_upgrades_bcrypt_hash() {
        let state = AppState::new_local("migration-test");
        let hash = bcrypt::hash("old account password", 4).unwrap().replacen("$2b$", "$2a$", 1);
        let id = {
            let mut records = state.records.write().await;
            let tenant = records.tenants.values_mut().next().unwrap();
            tenant.email = Some("migrated@example.com".into());
            tenant.password_hash.clone_from(&hash);
            tenant.id
        };
        assert!(state.login_with_password("migrated@example.com", "wrong password", false).await.is_err());
        assert_eq!(state.records.read().await.tenants[&id].password_hash, hash);
        assert!(state.login_with_password("migrated@example.com", "old account password", false).await.is_ok());
        let guard = state.records.read().await;
        let upgraded = guard.tenants[&id].password_hash.strip_prefix(PASSWORD_HASH_PREFIX).unwrap();
        assert!(bcrypt::verify(legacy_password_digest("old account password"), upgraded).unwrap());
    }

    #[test]
    fn site_persist_blob_roundtrips_without_tenant_password_hash() {
        let mut records = LocalRuntimeRecords::default();
        seed_local_dev_tenant(&mut records, true);
        let tenant = records.tenants.values().next().unwrap().clone();
        assert!(!tenant.password_hash.is_empty());

        let blob = SitePersistBlob {
            tenants: records.tenants.clone(),
            tenant_password_hashes: records
                .tenants
                .iter()
                .map(|(&tid, t)| (tid, t.password_hash.clone()))
                .collect(),
            ..Default::default()
        };
        let serialized = serde_json::to_value(&blob).unwrap();
        // `password_hash` is skip_serializing so the JSON object in `tenants` omits it
        let t_obj = serialized["tenants"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .as_object()
            .unwrap();
        assert!(!t_obj.contains_key("password_hash"));

        // Re-deserializing from persisted JSON must succeed despite missing `password_hash`
        let restored: SitePersistBlob = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.tenants.len(), 1);
        assert_eq!(
            restored.tenant_password_hashes.get(&tenant.id),
            Some(&tenant.password_hash)
        );
    }

    #[tokio::test]
    async fn from_config_fails_closed_on_corrupt_site_state_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("refract_corrupt_test_{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let logs_path = dir.join("usage_logs.json");
        let state_path = dir.join("site_state.json");
        let sentinel = "{\"corrupt\": [\"unclosed\"";
        std::fs::write(&state_path, sentinel).unwrap();

        let cfg = crate::ServerConfig {
            local_logs_path: Some(logs_path),
            ..crate::ServerConfig::from_env()
        };
        let err = match AppState::from_config(&cfg).await {
            Ok(_) => panic!("from_config must abort when site_state.json is invalid"),
            Err(e) => e,
        };
        assert!(err.message.contains("deserialization failed"));
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), sentinel);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn site_persist_blob_without_codex_version_fields_deserializes_with_defaults() {
        let legacy_json = serde_json::json!({
            "site_settings": {
                "site_name": "Prod Site",
                "site_subtitle": "Gateway"
            }
        });
        let blob: SitePersistBlob = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(blob.site_settings.site_name, "Prod Site");
        assert!(blob.site_settings.openai_codex_version_auto_sync_enabled);
        assert!(blob.site_settings.openai_codex_client_version.is_empty());
        assert!(blob.site_settings.openai_codex_client_version_synced.is_empty());
        assert!(blob.site_settings.notification_admin_ids.is_empty());
        assert_eq!(
            effective_codex_client_version(&blob.site_settings),
            DEFAULT_CODEX_CLIENT_VERSION
        );
    }

    #[tokio::test]
    async fn existing_wechat_recipients_become_shared_admin_recipients() {
        let dir = std::env::temp_dir().join(format!("refract_notice_test_{}", Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let admin_id = Uuid::now_v7();
        let legacy = serde_json::json!({"site_settings": {"payment": {"wechat_listener": {
            "offline_alert_enabled": true, "offline_alert_admin_ids": [admin_id]
        }}}});
        let path = dir.join("site_state.json");
        std::fs::write(&path, legacy.to_string()).unwrap();
        let cfg = crate::ServerConfig {
            database_url: None,
            redis_url: None,
            local_logs_path: Some(dir.join("usage_logs.json")),
            ..crate::ServerConfig::from_env()
        };
        let state = AppState::from_config(&cfg).await.unwrap();
        assert_eq!(state.records.read().await.site_settings.notification_admin_ids, BTreeSet::from([admin_id]));
        state.records.write().await.site_settings.notification_admin_ids.clear();
        assert!(state.persist_site_state_checked().await);
        let reloaded = AppState::from_config(&cfg).await.unwrap();
        assert!(reloaded.records.read().await.site_settings.notification_admin_ids.is_empty());
        reloaded.shutdown_ledger().await;
        state.shutdown_ledger().await;
        let _ = std::fs::remove_file(dir.join("site_state.json"));
        let _ = std::fs::remove_file(dir.join("site_state.json.bak"));
        let _ = std::fs::remove_file(dir.join("usage_logs.json"));
        let _ = std::fs::remove_dir(dir);
    }
}
