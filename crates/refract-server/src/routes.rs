use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{
        ConnectInfo, DefaultBodyLimit, OriginalUri, Path, Query, Request, State,
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE}},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post, put},
};
use bytes::{Bytes, BytesMut};
use chrono::{DateTime, Local, Utc};
use futures_util::{SinkExt, StreamExt};
use refract_ir::{
    CanonicalError, CapabilityFlags, ErrorKind, ExecutionPath, Protocol, ProtocolEndpointConfig,
    ProtocolProbeStatus,
};
use refract_router::{
    AccountHealth, AccountRole, AccountSlot, FailbackPolicy, GroupCategory, GroupConfig,
    GroupVisibility, group::{DeepSeekChatCompatibility, WebToolChannels},
};
use refract_store::{
    ApiKeySnapshot, ModelPriceRule, NANO_PER_CNY, PricingMode, RequestChargeEvent,
    generate_api_key_hex64, generate_redeem_code, hash_secret, nano_to_cny_string,
};
use refract_store::usage_report::{UsageBucketBounds, UsageLogFilter};
use refract_upstream::{
    AccountCredential, AccountProxyConfig, BalanceProbeConfig, BalanceProbeResult,
    CODEX_ORIGINATOR, CODEX_UPSTREAM_MIN_VERSION, NativeWebTool, OAuthProvider, ProfileKind,
    UpstreamAccountRuntime, balance_probe_preset, compare_codex_versions,
    current_codex_client_version, current_codex_user_agent, execute_balance_probe,
    extract_openai_jwt_claims, extract_openai_jwt_org_id, is_codex_backend_url,
    normalize_codex_client_version, probe_single_protocol,
};
use refract_upstream::auth::{CODEX_OAUTH_CLIENT_ID, openai_refresh_request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};
use uuid::Uuid;

use crate::{
    payment,
    pipeline::{
        AccountConcGuard, ImageRequest, check_key_policies, error_to_http_response, execute_chat_request_full,
        execute_prepared_image_with_ip,
        extract_bearer_or_api_key, image_http_response, summarize_charge_event,
    },
    state::{
        AccountAdminRecord, AccountRuntimeDto, AdminSiteSettingsView, AffTransferRecord, WebToolCosts,
        AnnouncementRecord, ApiEndpointConfig, ApiKeyRecord, AppState, AsyncImageTaskRecord,
        ClashSubscriptionRecord, EmailTemplateConfig, EmailVerifyCodeEntry, ErrorPassthroughRule, GeminiProxyWarning,
        ImageBatchItemState, ImageBatchRecord, ManagedProxyRecord, OAuthPkceSession,
        OAuthQuotaSnapshot, PanelRateLimitSettings, PaymentOrderRecord, PaymentProviderInstance,
        PublicSiteSettings, RectifierSettings, RedeemCodeRecord, RiskControlSettings,
        StudioJobRecord, StudioJobRefImage, TempUnschedulableRule, TenantRecord,
        UpstreamProbeAccountResult, UpstreamProbeRuntimeStatus, UpstreamRateProbeSettings,
        credit_payment_commission, generate_aff_code, hash_password,
        is_email_domain_allowed, normalize_email_for_alias_dedup, resolve_group_channel_mapping,
        resolve_user_group_multiplier_bps, user_can_access_group,
    },
};

pub fn build_app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readiness))
        // Public Catalog & Landing APIs (unauthenticated)
        .route("/api/public/catalog", get(public_catalog))
        .route("/api/user/catalog", get(user_catalog))
        .route("/api/public/model-token-estimates", get(public_model_token_estimates))
        .route("/api/public/model-performance/{group_id}", get(crate::public_performance::model_performance))
        .route("/api/public/version", get(public_version))
        .route("/api/announcements", get(public_list_announcements))
        .route("/api/aff/validate", get(public_validate_aff))
        // Data-plane LLM, Models & Image endpoints
        .route("/v1/models", get(handle_v1_models))
        .route("/v1/codex/models", get(handle_codex_model_catalog))
        .route("/models", get(handle_models_entry))
        .route("/v1/models/{model_id}", get(handle_v1_model_detail))
        .route("/models/{model_id}", get(handle_v1_model_detail))
        .route("/v1/chat/completions", post(handle_openai_chat))
        .route("/chat/completions", post(handle_openai_chat))
        .route(
            "/v1/responses",
            get(handle_openai_responses_ws).post(handle_openai_responses),
        )
        .route(
            "/responses",
            get(handle_openai_responses_ws).post(handle_openai_responses),
        )
        .route(
            "/backend-api/codex/responses",
            get(handle_openai_responses_ws).post(handle_openai_responses),
        )
        .route("/v1/responses/{response_id}", get(handle_get_response_by_id))
        .route("/responses/{response_id}", get(handle_get_response_by_id))
        .route("/v1/responses/input_tokens", post(handle_responses_input_tokens))
        .route("/responses/input_tokens", post(handle_responses_input_tokens))
        .route(
            "/openai/v1/responses/input_tokens",
            post(handle_responses_input_tokens),
        )
        .route(
            "/backend-api/codex/responses/input_tokens",
            post(handle_responses_input_tokens),
        )
        .route("/v1/responses/compact", post(handle_openai_responses_compact))
        .route("/responses/compact", post(handle_openai_responses_compact))
        .route(
            "/openai/v1/responses/compact",
            post(handle_openai_responses_compact),
        )
        .route(
            "/backend-api/codex/responses/compact",
            post(handle_openai_responses_compact),
        )
        .route("/v1/messages", post(handle_anthropic_messages))
        .route("/v1/messages/count_tokens", post(handle_anthropic_count_tokens))
        .route("/messages/count_tokens", post(handle_anthropic_count_tokens))
        .route("/v1/embeddings", post(handle_openai_embeddings))
        .route("/embeddings", post(handle_openai_embeddings))
        .route("/v1beta/models", get(handle_gemini_models))
        .route(
            "/v1beta/models/{model_action}",
            get(handle_gemini_model_detail).post(handle_gemini),
        )
        .route("/v1/images/generations", post(handle_openai_image))
        .route("/v1/images/generations/async", post(handle_image_async))
        .route("/v1/images/edits", post(handle_openai_image))
        .route("/v1/images/edits/async", post(handle_image_async))
        .route("/v1/images/tasks/{task_id}", get(handle_get_image_task))
        .route("/v1/images/batches", post(handle_create_image_batch))
        .route("/v1/images/batches/{batch_id}", get(handle_get_image_batch))
        .route("/v1/alpha/search", post(handle_alpha_search))
        .route("/alpha/search", post(handle_alpha_search))
        .route("/v1/tools/search", post(handle_native_web_tool).layer(Extension(NativeWebTool::Search)))
        .route("/v1/tools/fetch", post(handle_native_web_tool).layer(Extension(NativeWebTool::Fetch)))
        .route("/v1/usage", get(handle_api_key_usage))
        .route("/usage", get(handle_api_key_usage))
        .route("/v1/sub2api/billing", get(handle_api_key_sub2api_billing))
        .route("/sub2api/billing", get(handle_api_key_sub2api_billing))
        .route(
            "/v1/dashboard/billing/subscription",
            get(handle_dashboard_billing_subscription),
        )
        .route(
            "/dashboard/billing/subscription",
            get(handle_dashboard_billing_subscription),
        )
        .route(
            "/v1/dashboard/billing/usage",
            get(handle_dashboard_billing_usage),
        )
        .route(
            "/dashboard/billing/usage",
            get(handle_dashboard_billing_usage),
        )
        .route("/api/v1/user/balance", get(handle_api_key_user_balance))
        // Auth & User Portal APIs
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/register", post(auth_register))
        .route("/api/auth/send-verify-code", post(auth_send_verify_code))
        .route(
            "/api/auth/forgot-password/send-code",
            post(auth_forgot_password_send_code),
        )
        .route(
            "/api/auth/forgot-password/reset",
            post(auth_forgot_password_reset),
        )
        .route("/api/auth/me", get(auth_me))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/user/profile", get(user_profile))
        .route("/api/user/balance-alert", put(user_update_balance_alert))
        .route("/api/user/wallet-summary", get(user_wallet_summary))
        .route("/api/user/rewards", get(user_rewards))
        .route("/api/user/rewards/reminder", get(user_reward_reminder))
        .route("/api/user/rewards/claim", post(user_claim_reward))
        .route("/api/user/rewards/qq/code", post(crate::qq_rewards::issue_code))
        .route("/api/user/rewards/qq/verify", post(crate::qq_rewards::verify))
        .route("/api/qq/rewards/callback", post(crate::qq_rewards::callback)
            .layer(DefaultBodyLimit::max(64 * 1024)))
        .route("/api/user/keys", get(user_list_keys).post(user_create_key))
        .route("/api/user/keys/activity", get(user_key_activity))
        .route(
            "/api/user/keys/{id}",
            put(user_update_key).delete(user_delete_key),
        )
        .route("/api/user/keys/{id}/toggle", post(user_toggle_key))
        .route("/api/user/keys/{id}/restore", post(user_restore_key))
        .route(
            "/api/user/accounts",
            get(user_list_accounts).post(user_upsert_account),
        )
        .route("/api/user/accounts/{id}", delete(user_delete_account))
        .route("/api/user/accounts/{id}/stats", get(user_account_stats))
        .route("/api/user/accounts/{id}/fingerprint-monitor", put(user_fingerprint_monitor))
        .route("/api/user/accounts/{id}/clear-status", post(user_clear_account_status))
        .route("/api/user/accounts/{id}/members", get(user_list_account_members).post(user_add_account_member))
        .route("/api/user/accounts/{id}/members/{member}", delete(user_remove_account_member))
        .route("/api/user/fingerprint/catalog", get(fingerprint_catalog))
        .route("/api/user/fingerprint/score", post(fingerprint_score))
        .route(
            "/api/user/accounts/{id}/test",
            post(user_test_account_connection),
        )
        .route(
            "/api/user/accounts/fetch-models",
            post(user_fetch_account_models),
        )
        .route("/api/user/oauth/generate-url", post(user_oauth_generate_url))
        .route("/api/user/oauth/exchange", post(user_oauth_exchange))
        .route("/api/user/oauth/refresh-token", post(user_oauth_refresh_token))
        .route(
            "/api/user/accounts/{id}/refresh-oauth",
            post(user_refresh_account_oauth),
        )
        .route(
            "/api/user/accounts/{id}/probe-usage",
            post(user_probe_account_usage),
        )
        .route("/api/user/logs", get(user_logs))
        .route("/api/user/usage", get(user_usage))
        .route("/api/user/analytics", get(user_analytics))
        .route("/api/user/redeem", post(user_redeem))
        .route("/api/user/aff", get(user_get_aff))
        .route("/api/user/aff/transfer", post(user_transfer_aff))
        .route("/api/studio/estimate", post(studio_estimate))
        .route("/api/studio/jobs", get(studio_list_jobs).post(studio_create_job))
        .route("/api/studio/jobs/{id}/ack", post(studio_ack_job))
        .route("/api/channel-monitor", get(legacy_channel_monitor))
        .route("/api/monitor/groups", get(user_group_status_monitor))
        .route("/api/payments/orders", post(user_create_payment_order))
        .route("/api/payments/wechat-status", get(user_wechat_payment_status))
        .route(
            "/api/payments/orders/{out_trade_no}",
            get(user_get_payment_order),
        )
        .route(
            "/api/payments/orders/{out_trade_no}/cancel",
            post(user_cancel_payment_order),
        )
        .route("/api/payments/alipay/notify", post(alipay_notify))
        .route(
            "/api/payments/epay/notify",
            get(epay_notify_get).post(epay_notify_post),
        )
        // Admin Console APIs
        .route("/admin/overview", get(admin_overview))
        .route("/admin/subscription-costs", get(admin_list_subscription_costs).post(admin_save_subscription_cost))
        .route("/admin/subscription-costs/{id}/void", post(admin_void_subscription_cost))
        .route("/admin/accounts/{id}/cost-settings", get(admin_account_cost_settings).put(admin_save_account_cost_settings))
        .route("/admin/groups", get(admin_list_groups).post(admin_upsert_group))
        .route("/admin/groups/deepseek-fingerprint", post(admin_sample_deepseek_fingerprint))
        .route("/admin/groups/{id}/reward-models", get(admin_reward_models))
        .route("/admin/groups/{id}/model-protocols", get(admin_group_model_protocols).post(admin_verify_group_model))
        .route("/admin/groups/reorder", post(admin_reorder_groups))
        .route("/admin/groups/{id}", delete(admin_delete_group))
        .route("/admin/groups/{id}/restore", post(admin_restore_group))
        .route("/admin/accounts", get(admin_list_accounts).post(admin_upsert_account))
        .route("/admin/accounts/{id}/assignment", get(admin_account_assignment_preview).put(admin_assign_self_account))
        .route("/admin/accounts/{id}/platform", put(admin_restore_platform_account))
        .route("/admin/accounts/{id}/fingerprint-monitor", put(admin_fingerprint_monitor))
        .route("/admin/antigravity/usage", get(admin_antigravity_usage))
        .route("/admin/accounts/fetch-models", post(admin_fetch_account_models))
        .route("/admin/oauth/generate-url", post(admin_oauth_generate_url))
        .route("/admin/oauth/exchange", post(admin_oauth_exchange))
        .route("/admin/oauth/refresh-token", post(admin_oauth_refresh_token))
        .route("/admin/accounts/export", get(admin_export_accounts))
        .route("/admin/accounts/import", post(admin_import_accounts))
        .route("/admin/accounts/batch", post(admin_batch_accounts))
        .route("/admin/accounts/{id}", delete(admin_delete_account))
        .route("/admin/accounts/{id}/restore", post(admin_restore_account))
        .route("/admin/accounts/{id}/duplicate", post(admin_duplicate_account))
        .route(
            "/admin/accounts/{id}/balance-probe",
            put(admin_set_account_balance_probe),
        )
        .route(
            "/admin/accounts/{id}/open-design/authorize",
            post(admin_start_open_design_authorization),
        )
        .route(
            "/admin/accounts/{id}/open-design/authorize/{session_id}",
            post(admin_poll_open_design_authorization),
        )
        .route(
            "/admin/accounts/{id}/toggle-protocol",
            post(admin_toggle_account_protocol),
        )
        .route(
            "/admin/accounts/{id}/probe-protocols",
            post(admin_probe_account_protocols),
        )
        .route(
            "/admin/accounts/{id}/probe-balance",
            post(admin_probe_account_balance),
        )
        .route(
            "/admin/accounts/{id}/refresh-oauth",
            post(admin_refresh_account_oauth),
        )
        .route(
            "/admin/accounts/{id}/oauth-credential",
            put(admin_replace_oauth_credential),
        )
        .route(
            "/admin/accounts/{id}/probe-usage",
            post(admin_probe_account_usage),
        )
        .route(
            "/admin/accounts/{id}/quota-reset-credits",
            get(admin_account_reset_credits),
        )
        .route(
            "/admin/accounts/{id}/clear-status",
            post(admin_clear_account_status),
        )
        .route(
            "/admin/accounts/{id}/proxy",
            put(admin_update_account_proxy),
        )
        .route(
            "/admin/accounts/probe-balances",
            post(admin_probe_all_account_balances),
        )
        .route("/admin/accounts/{id}/test", post(admin_test_account_connection))
        .route("/admin/accounts/{id}/stats", get(admin_account_stats))
        .route("/admin/channel-monitor", get(admin_channel_monitor))
        .route("/admin/channel-monitor/check-all", post(admin_channel_monitor_check_all))
        .route("/admin/channel-monitor/{id}/check", post(admin_channel_monitor_check_one))
        .route("/admin/prices", get(admin_list_prices).post(admin_upsert_price))
        .route("/admin/prices/restore", post(admin_restore_price))
        .route("/admin/prices/{model_id}", delete(admin_delete_price))
        .route("/admin/prices/{model_id}/original-price-display", put(admin_update_original_price_display))
        .route("/admin/tenants", get(admin_list_tenants).post(admin_create_tenant))
        .route("/admin/tenants/reserve-summary", get(admin_tenant_reserve_summary))
        .route(
            "/admin/tenants/{id}",
            put(admin_update_tenant).delete(admin_delete_tenant),
        )
        .route("/admin/tenants/{id}/restore", post(admin_restore_tenant))
        .route("/admin/tenants/{id}/detail", get(admin_tenant_detail))
        .route(
            "/admin/tenants/{id}/adjust-balance",
            post(admin_adjust_tenant_balance),
        )
        .route("/admin/api-keys", get(admin_list_api_keys).post(admin_create_api_key))
        .route(
            "/admin/redeem-codes",
            get(admin_list_redeem_codes).post(admin_generate_redeem_codes),
        )
        .route("/admin/redeem-codes/copy", post(admin_copy_redeem_codes))
        .route("/admin/redeem-codes/destroy", post(admin_destroy_redeem_codes))
        .route("/admin/logs", get(admin_list_logs))
        .route(
            "/admin/announcements",
            get(admin_list_announcements).post(admin_upsert_announcement),
        )
        .route("/admin/announcements/{id}", delete(admin_delete_announcement))
        .route("/admin/aff/overview", get(admin_aff_overview))
        .route("/admin/payments/orders", get(admin_list_payment_orders))
        .route(
            "/admin/payments/orders/{id}/refund",
            post(admin_refund_payment_order),
        )
        .route("/admin/settings", get(admin_get_settings))
        .route("/admin/rewards/stats", get(admin_reward_stats))
        .route("/admin/rewards/qq", get(crate::qq_rewards::get_settings).put(crate::qq_rewards::set_settings))
        .route("/admin/system/version-check", get(admin_check_version))
        .route("/admin/settings/general", put(admin_set_general_settings))
        .route("/admin/maintenance", get(admin_maintenance_catalog).post(admin_run_maintenance))
        .route("/admin/settings/payment-providers/{id}", delete(admin_delete_payment_provider))
        .route(
            "/admin/settings/codex-version/sync",
            post(admin_sync_codex_version),
        )
        .route("/admin/settings/test-email", post(admin_test_smtp_email))
        .route("/admin/settings/preview-email", post(admin_preview_smtp_email))
        .route("/admin/settings/wechat-payment", get(crate::wechat_payment::status).put(crate::wechat_payment::save))
        .route("/admin/settings/wechat-payment/install", post(crate::wechat_payment::install))
        .route("/admin/settings/wechat-payment/accounts", post(crate::wechat_payment::create_account))
        .route("/admin/settings/wechat-payment/accounts/{account}/login", post(crate::wechat_payment::start_login))
        .route("/admin/settings/wechat-payment/accounts/{account}/login/{attempt}", get(crate::wechat_payment::login_status))
        .route(
            "/admin/settings/upstream-probe-status",
            get(admin_get_upstream_probe_status),
        )
        .route(
            "/admin/settings/probe-upstream-rates",
            post(admin_trigger_upstream_rate_probe),
        )
        .route(
            "/admin/risk-control/blocks",
            get(admin_list_risk_blocks).delete(admin_clear_risk_blocks),
        )
        .route(
            "/admin/risk-control/blocks/{key}",
            delete(admin_unblock_risk_session),
        )
        .route(
            "/admin/settings/log-retention",
            put(admin_set_log_retention),
        )
        .route(
            "/admin/error-passthrough-rules",
            get(admin_list_error_passthrough_rules).post(admin_create_error_passthrough_rule),
        )
        .route(
            "/admin/error-passthrough-rules/{id}",
            put(admin_update_error_passthrough_rule).delete(admin_delete_error_passthrough_rule),
        )
        .route("/admin/proxies", get(admin_list_proxies))
        .route("/admin/proxies/static", post(admin_add_static_proxy))
        .route("/admin/proxies/static/{id}", delete(admin_delete_proxy_item))
        .route("/admin/proxies/{id}/toggle", post(admin_toggle_proxy_item))
        .route("/admin/proxies/{id}/test", post(admin_test_proxy_item))
        .route(
            "/admin/proxies/clash/subscriptions",
            post(admin_add_clash_subscription),
        )
        .route(
            "/admin/proxies/clash/subscriptions/{id}",
            delete(admin_delete_clash_subscription),
        )
        .route(
            "/admin/proxies/clash/subscriptions/{id}/refresh",
            post(admin_refresh_clash_subscription),
        )
        .route(
            "/admin/proxies/clash/subscriptions/{id}/filters",
            put(admin_update_clash_subscription_filters),
        )
        .route("/admin/proxies/{group}", put(admin_select_proxy))
        .fallback(spa_or_api_fallback)
        .layer(DefaultBodyLimit::max(crate::request_encoding::MAX_REQUEST_BYTES))
        .layer(middleware::from_fn(panel_cache_policy))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            panel_rate_limit_middleware,
        ))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

struct OptionalPeerIp(Option<SocketAddr>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for OptionalPeerIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0),
        ))
    }
}

fn clean_forwarded_ip_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return None;
    }
    // Strip brackets around IPv6 `[::1]:1234` or IPv4 `1.2.3.4:1234` port suffix
    if let Some(after_open) = trimmed.strip_prefix('[')
        && let Some((ip6, _)) = after_open.split_once(']')
        && ip6.parse::<std::net::IpAddr>().is_ok()
    {
        return Some(ip6.to_string());
    }
    if trimmed.parse::<std::net::IpAddr>().is_ok() {
        return Some(trimmed.to_string());
    }
    if let Some((host, _port)) = trimmed.rsplit_once(':')
        && host.parse::<std::net::IpAddr>().is_ok()
    {
        return Some(host.to_string());
    }
    None
}

fn extract_client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    static TRUSTED_PROXIES: std::sync::OnceLock<Vec<std::net::IpAddr>> = std::sync::OnceLock::new();
    let trusted_proxies = TRUSTED_PROXIES.get_or_init(|| {
        std::env::var("REFRACT_TRUSTED_PROXY_IPS")
            .unwrap_or_default()
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect()
    });
    let trust_forwarded = peer.is_some_and(|addr| {
        let ip = addr.ip().to_canonical();
        ip.is_loopback() || trusted_proxies.contains(&ip)
    });
    if !trust_forwarded {
        return peer
            .map(|addr| addr.ip().to_string())
            .unwrap_or_else(|| "local".to_string());
    }
    for hdr in ["x-real-ip", "cf-connecting-ip", "true-client-ip"] {
        if let Some(raw) = headers.get(hdr).and_then(|v| v.to_str().ok())
            && let Some(ip) = clean_forwarded_ip_token(raw)
        {
            return ip;
        }
    }
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        for part in xff.split(',') {
            if let Some(ip) = clean_forwarded_ip_token(part) {
                return ip;
            }
        }
    }
    if let Some(fwd) = headers.get("forwarded").and_then(|v| v.to_str().ok()) {
        for segment in fwd.split(&[',', ';'][..]) {
            if let Some(val) = segment.trim().strip_prefix("for=")
                && let Some(ip) = clean_forwarded_ip_token(val)
            {
                return ip;
            }
        }
    }
    peer.map(|addr| addr.ip().to_string())
        .unwrap_or_else(|| "local".to_string())
}

fn extract_request_origin(headers: &HeaderMap, fallback_url: &str) -> String {
    let fallback = fallback_url.trim().trim_end_matches('/');
    if fallback.starts_with("http://") || fallback.starts_with("https://") {
        return fallback.to_string();
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| *s == "http" || *s == "https")
        .unwrap_or("http");
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(h) = host {
        format!("{proto}://{h}")
    } else {
        "http://127.0.0.1:5173".to_string()
    }
}

fn rate_limited_response(retry_after: u64, message: &str) -> Response {
    let err = CanonicalError::new(ErrorKind::RateLimited, 429, message);
    let mut resp = error_to_http_response(&err, Protocol::OpenAiChat);
    if let Ok(val) = retry_after.to_string().parse() {
        resp.headers_mut().insert("retry-after", val);
    }
    resp
}

async fn panel_rate_limit_middleware(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/")
        || path == "/api/payments/alipay/notify"
        || path == "/api/payments/epay/notify"
    {
        return next.run(req).await;
    }

    let rl = {
        let guard = state.records.read().await;
        guard.site_settings.panel_rate_limit.clone()
    };
    if !rl.enabled {
        return next.run(req).await;
    }

    let is_public = path.starts_with("/api/auth/")
        || path.starts_with("/api/public/")
        || path == "/api/announcements"
        || path == "/api/aff/validate";

    if is_public {
        if rl.public_ip_rpm > 0 {
            let peer = req
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0);
            let ip = extract_client_ip(req.headers(), peer);
            if let Err(retry) = state
                .check_panel_rate_limit(&format!("pub:{ip}"), rl.public_ip_rpm)
                .await
            {
                return rate_limited_response(retry, "公开接口请求过于频繁，请稍后再试");
            }
        }
        return next.run(req).await;
    }

    // Authenticated panel / monitor / studio endpoints
    if let Some(raw_token) = extract_bearer_or_api_key(req.headers()) {
        let (tenant_id, is_admin) = if let Some(sess) = state.verify_session(&raw_token).await {
            (Some(sess.tenant_id), sess.role == "admin")
        } else {
            let hash = hash_secret(&raw_token);
            let guard = state.records.read().await;
            if let Some(key) = guard.api_keys.get(&hash) {
                let role_admin = guard
                    .tenants
                    .get(&key.tenant_id)
                    .is_some_and(|t| t.role == "admin");
                (Some(key.tenant_id), role_admin)
            } else {
                (None, false)
            }
        };

        if is_admin && rl.exempt_admin {
            return next.run(req).await;
        }
        if let Some(tid) = tenant_id {
            if rl.user_rpm > 0
                && let Err(retry) = state
                    .check_panel_rate_limit(&format!("usr:{tid}"), rl.user_rpm)
                    .await
            {
                return rate_limited_response(retry, "用户接口请求频率已达每分钟上限，请稍后再试");
            }
            let is_heavy = path == "/api/user/usage"
                || path == "/api/user/analytics"
                || path == "/api/user/logs"
                || (path.starts_with("/api/user/accounts/") && path.ends_with("/stats"))
                || path == "/api/monitor/groups"
                || path == "/api/channel-monitor";
            if is_heavy
                && rl.heavy_rpm > 0
                && let Err(retry) = state
                    .check_panel_rate_limit(&format!("hvy:{tid}"), rl.heavy_rpm)
                    .await
            {
                return rate_limited_response(retry, "统计查询频率已达每分钟上限，请稍后再试");
            }
        }
    }

    next.run(req).await
}

fn is_api_path(path: &str) -> bool {
    path == "/v1"
        || path.starts_with("/v1/")
        || path == "/v1beta"
        || path.starts_with("/v1beta/")
        || path == "/api"
        || path.starts_with("/api/")
        || path == "/admin"
        || path.starts_with("/admin/")
}

async fn panel_cache_policy(req: Request<Body>, next: middleware::Next) -> Response {
    let path = req.uri().path();
    let private = path.starts_with("/admin/")
        || (path.starts_with("/api/")
            && !path.starts_with("/api/public/")
            && path != "/api/announcements"
            && path != "/api/aff/validate");
    let mut response = next.run(req).await;
    if private {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    response
}

fn is_versioned_asset(path: &str) -> bool {
    path.starts_with("/assets/")
        && path
            .rsplit('/')
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(stem, _)| {
                let bytes = stem.as_bytes();
                bytes.len() > 9
                    && bytes[bytes.len() - 9] == b'-'
                    && bytes[bytes.len() - 8..]
                        .iter()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(byte))
            })
}

fn accepts_html(headers: &HeaderMap) -> bool {
    headers.get(ACCEPT).and_then(|value| value.to_str().ok()).is_some_and(|accept| {
        accept.split(',').any(|value| {
            value.split(';').next().is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/html"))
        })
    })
}

async fn handle_models_entry(State(state): State<AppState>, req: Request<Body>) -> Response {
    if accepts_html(req.headers()) {
        spa_or_api_fallback(State(state), req).await
    } else {
        handle_v1_models(State(state), req.into_parts().0.headers).await
    }
}

async fn spa_or_api_fallback(State(state): State<AppState>, req: Request<Body>) -> Response {
    let path = req.uri().path();
    if (path == "/admin" || path.starts_with("/admin/"))
        && matches!(*req.method(), Method::GET | Method::HEAD)
        && accepts_html(req.headers())
    {
        return Redirect::to("/").into_response();
    }
    if is_api_path(path) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": {
                    "message": format!("未找到接口路径：{path}"),
                    "type": "invalid_request_error",
                    "code": "not_found"
                }
            })),
        )
            .into_response();
    }

    if *req.method() != Method::GET && *req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }

    let is_asset = path.starts_with("/assets/")
        || path == "/assets"
        || path.rsplit('/').next().is_some_and(|segment| segment.contains('.'));
    let is_versioned = is_versioned_asset(path);
    let is_agent_prompt = path == "/agent-setup/prompt.md";
    if let Some(web_dir) = &state.web_dir {
        let index_file = web_dir.join("index.html");
        if index_file.is_file() {
            let mut response = if is_asset {
                let Ok(response) = ServeDir::new(web_dir).oneshot(req).await;
                response.into_response()
            } else {
                let Ok(response) = ServeDir::new(web_dir)
                    .fallback(ServeFile::new(index_file))
                    .oneshot(req)
                    .await;
                response.into_response()
            };
            let cache = match response.status() {
                StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::NOT_MODIFIED
                    if is_versioned => {
                    "public, max-age=31536000, immutable"
                }
                StatusCode::NOT_FOUND => "no-store",
                _ => "no-cache",
            };
            response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(cache));
            if is_agent_prompt && matches!(response.status(), StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
                response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            }
            return response;
        }
    }

    if is_asset {
        return (StatusCode::NOT_FOUND, [(CACHE_CONTROL, "no-store")]).into_response();
    }
    ([(CACHE_CONTROL, "no-cache")], Html(
        "<!doctype html><html><body style='font-family:sans-serif;padding:24px'>\
         <h2>Refract Gateway</h2><p>API running. Build the frontend under <code>web/</code> (<code>pnpm --dir web build</code>) to serve the Web Console on this port.</p>\
         </body></html>",
    ))
    .into_response()
}

fn infer_vendor(model_id: &str) -> &'static str {
    let lower = model_id.to_ascii_lowercase();
    if lower.contains("claude") || lower.contains("anthropic") {
        "anthropic"
    } else if lower.contains("gemini") {
        "google"
    } else if lower.contains("deepseek") {
        "deepseek"
    } else if lower.contains("gpt")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.contains("dall-e")
        || lower.starts_with("text-embedding-")
    {
        "openai"
    } else {
        "refract"
    }
}

fn pricing_category(mode: &PricingMode) -> &'static str {
    match mode {
        PricingMode::PerToken(_) => "chat",
        PricingMode::PerImage(_) => "image",
        PricingMode::Hybrid { .. } => "hybrid",
    }
}

pub(crate) fn compute_group_available_models(
    grp: &GroupConfig,
    accounts: &HashMap<String, AccountAdminRecord>,
    catalog: &refract_store::PricingCatalog,
) -> Vec<String> {
    let mut priced_all = Vec::new();
    for rule in catalog.list_rules() {
        if rule.enabled && rule.applies_to_user() && (rule.group_ids.is_empty() || rule.group_ids.contains(&grp.id)) {
            for id in rule.all_model_ids() {
                let s = id.to_string();
                if !s.ends_with('*') && !priced_all.contains(&s) {
                    priced_all.push(s);
                }
            }
        }
    }

    let mut candidate_set = std::collections::BTreeSet::new();
    let mut has_wildcard_acc = false;
    let group_accounts: Vec<_> = accounts
        .values()
        .filter(|account| {
            account.enabled
                && account.owner_tenant_id.is_none()
                && !grp.id.is_empty()
                && (account.group_id == grp.id || account.group_ids.contains(&grp.id))
        })
        .collect();
    for acc in &group_accounts {
        let has_explicit_whitelist = !acc.allowed_models.is_empty()
            && !acc.allowed_models.iter().any(|m| m.trim() == "*");
        for k in acc.model_mapping.keys() {
            let trimmed = k.trim();
            if !trimmed.is_empty() && !trimmed.ends_with('*') {
                candidate_set.insert(trimmed.to_string());
            }
        }
        if has_explicit_whitelist {
            for m in &acc.allowed_models {
                let trimmed = m.trim();
                if !trimmed.is_empty() && !trimmed.ends_with('*') {
                    candidate_set.insert(trimmed.to_string());
                }
            }
        } else {
            for m in &acc.upstream_models {
                let trimmed = m.trim();
                if !trimmed.is_empty() && !trimmed.ends_with('*') {
                    candidate_set.insert(trimmed.to_string());
                }
            }
            if acc.upstream_models.is_empty() {
                has_wildcard_acc = true;
            }
        }
    }

    for k in grp.model_mapping.keys().chain(grp.supported_models.iter()).chain(grp.model_endpoints.keys()) {
        let trimmed = k.trim();
        if !trimmed.is_empty() && !trimmed.ends_with('*') {
            candidate_set.insert(trimmed.to_string());
        }
    }

    let grp_whitelist: Vec<&str> = grp
        .supported_models
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let grp_all = grp.allows_all_models();

    if has_wildcard_acc {
        for m in &priced_all {
            candidate_set.insert(m.clone());
        }
    }

    let mut result: Vec<String> = if candidate_set.is_empty() && !grp_all {
        grp_whitelist.into_iter().filter(|id| !id.ends_with('*')).map(str::to_string).collect()
    } else {
        candidate_set
            .into_iter()
            .filter(|model| {
                grp.supports_model(model)
                    && (group_accounts.is_empty()
                        || group_accounts.iter().any(|account| {
                            crate::state::account_supports_group_model(
                                account,
                                model,
                                grp.mapped_model(model),
                            )
                        }))
            })
            .collect()
    };
    result.sort();
    result.dedup();
    result
}

async fn public_catalog(State(state): State<AppState>) -> Response {
    catalog_response(&state, None, false).await
}

async fn user_catalog(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tenant_id = match resolve_console_snapshot(&state, &headers).await {
        Ok(snapshot) => snapshot.tenant_id,
        Err(_) if check_admin(&state, &headers).await.is_ok() => {
            return catalog_response(&state, None, true).await;
        }
        Err(response) => return response,
    };
    catalog_response(&state, Some(tenant_id), false).await
}

async fn catalog_response(state: &AppState, tenant_id: Option<Uuid>, root_admin: bool) -> Response {
    let catalog = state.cache.pricing_snapshot().await;
    let guard = state.records.read().await;
    let tenant = tenant_id.and_then(|id| guard.tenants.get(&id)).filter(|tenant| tenant.active);
    let mut sorted_groups: Vec<_> = guard.groups.iter()
        .filter(|group| group.enabled && (root_admin || tenant.map_or(
            group.visibility == GroupVisibility::Public,
            |tenant| user_can_access_group(tenant, group),
        )))
        .filter_map(|group| {
            let accounts: Vec<_> = group_model_accounts(group, &guard.accounts).collect();
            if accounts.is_empty() { return None; }
            let models = compute_group_available_models(group, &guard.accounts, &catalog);
            (!models.is_empty()).then_some((group, models, accounts))
        })
        .collect();
    sorted_groups.sort_by(|(a, ..), (b, ..)| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    let mut models: Vec<Value> = catalog
        .list_rules()
        .into_iter()
        .filter(|rule| rule.enabled && rule.applies_to_user())
        .filter_map(|mut rule| {
            let mut ids = BTreeSet::new();
            let mut groups = Vec::new();
            for (group, available, _) in &sorted_groups {
                if !rule.group_ids.is_empty() && !rule.group_ids.contains(&group.id) {
                    continue;
                }
                let mut matched = available.iter().filter(|model| rule.matches_model(model)).peekable();
                if matched.peek().is_some() {
                    groups.push(group.id.clone());
                }
                ids.extend(matched.cloned());
            }
            if ids.is_empty() { return None; }
            if !rule.group_ids.is_empty() {
                rule.group_ids = groups;
            }
            let vendor = infer_vendor(&rule.model_id);
            let category = pricing_category(&rule.mode);
            if !ids.remove(&rule.model_id) {
                rule.model_id = ids.pop_first()?;
                rule.id = format!("catalog-{}:{}", rule.group_ids.join(","), rule.model_id);
                rule.name.clone_from(&rule.model_id);
            }
            rule.model_aliases = ids.into_iter().collect();
            rule.account_ids.clear();
            Some(json!({
                "model_id": rule.model_id,
                "vendor": vendor,
                "category": category,
                "rule": rule,
            }))
        })
        .collect();

    let groups: Vec<Value> = sorted_groups
        .into_iter()
        .map(|(g, available_models, accounts)| {
            let model_protocols: BTreeMap<_, _> = available_models.iter()
                .filter_map(|model| {
                    let support = model_protocol_support(g, &accounts, &catalog, model);
                    (!support.is_empty()).then(|| (model.clone(), support))
                })
                .collect();
            for alias in &available_models {
                if let Some(target) = g.mapped_model(alias)
                    && catalog.resolve_user_rule(alias, Some(&g.id)).is_err()
                    && let Ok(rule) = catalog.resolve_user_rule(target, Some(&g.id))
                {
                    let mut public_rule = rule.clone();
                    public_rule.id = format!("{}:{alias}", g.id);
                    public_rule.model_id = alias.clone();
                    public_rule.model_aliases.clear();
                    public_rule.name = alias.clone();
                    public_rule.group_ids = vec![g.id.clone()];
                    public_rule.account_ids.clear();
                    models.push(json!({
                        "model_id": alias,
                        "vendor": infer_vendor(target),
                        "category": pricing_category(&rule.mode),
                        "rule": public_rule,
                    }));
                }
            }
            let unpriced_models: Vec<_> = model_protocols.iter()
                .filter(|(model, support)| support.iter().any(|protocol| protocol.endpoint == "embeddings")
                    && crate::state::group_billing_model(&catalog, Some(g), &g.id, model).is_err())
                .map(|(model, _)| json!({ "model_id": model, "vendor": infer_vendor(model), "category": "embedding" }))
                .collect();
            json!({
                "id": g.id,
                "slug": g.slug,
                "name": g.name,
                "category": g.category,
                "visibility": g.visibility,
                "rate_multiplier_bps": tenant.map_or(g.rate_multiplier_bps, |tenant| resolve_user_group_multiplier_bps(tenant, g)),
                "sort_order": g.sort_order,
                "available_models": available_models,
                "model_protocols": model_protocols,
                "unpriced_models": unpriced_models,
            })
        })
        .collect();

    let mut site = PublicSiteSettings::from(&guard.site_settings);
    let payment = &guard.site_settings.payment;
    let wechat_account = (payment.enabled && payment.wechat_listener.enabled)
        .then(|| payment.wechat_listener.account_id.clone());
    drop(guard);
    if let Some(account) = wechat_account
        && state.wechat.available(&account).await
        && !site.enabled_provider_types.iter().any(|method| method == "wechat_listener")
    {
        site.enabled_provider_types.push("wechat_listener".to_owned());
        site.payment_enabled = true;
    }
    let display_name = if site.site_name.trim().is_empty() {
        "Refract".to_string()
    } else {
        site.site_name.clone()
    };

    ([(CACHE_CONTROL, "private, no-store")], Json(json!({
        "service": display_name,
        "version": env!("CARGO_PKG_VERSION"),
        "status": "operational",
        "site": site,
        "protocols": [
            { "id": "open_ai_chat", "name": "OpenAI Chat", "endpoint": "/v1/chat/completions" },
            { "id": "open_ai_responses", "name": "OpenAI Responses", "endpoint": "/v1/responses" },
            { "id": "deepseek_native_search", "name": "DeepSeek 原生搜索", "endpoint": "/v1/tools/search" },
            { "id": "deepseek_native_fetch", "name": "DeepSeek 网页读取", "endpoint": "/v1/tools/fetch" },
            { "id": "anthropic_messages", "name": "Anthropic Messages", "endpoint": "/v1/messages" },
            { "id": "gemini_gen_ai", "name": "Gemini GenAI", "endpoint": "/v1beta/models/{model}:generateContent" },
            { "id": "open_ai_image", "name": "OpenAI / GPT Image", "endpoint": "/v1/images/generations" },
            { "id": "models_list", "name": "Models List", "endpoint": "/v1/models" }
        ],
        "groups": groups,
        "models": models,
    })))
    .into_response()
}

pub(crate) struct ModelTokenEstimateSnapshot {
    updated_at: std::time::Instant,
    min_hit_pct: u8,
    excluded_users: BTreeSet<Uuid>,
    groups: Vec<Uuid>,
    estimates: refract_store::usage_report::GroupModelTokenEstimates,
}

async fn public_model_token_estimates(State(state): State<AppState>) -> Response {
    use refract_store::usage_report::ModelTokenSamples;

    let mut cached = state.model_token_estimates.lock().await;
    let catalog = state.cache.pricing_snapshot().await;
    let (min_hit_pct, excluded_users, public_models) = {
        let records = state.records.read().await;
        let mut public_models = HashMap::new();
        for group in records.groups.iter().filter(|group| group.enabled && group.visibility == GroupVisibility::Public) {
            if let Ok(id) = Uuid::parse_str(&group.id) {
                let models = compute_group_available_models(group, &records.accounts, &catalog);
                if !models.is_empty() {
                    public_models.insert(id, models.into_iter().collect::<HashSet<_>>());
                }
            }
        }
        (records.site_settings.channel_cache_min_hit_pct,
            records.site_settings.channel_cache_excluded_user_ids.clone(), public_models)
    };
    let mut groups: Vec<_> = public_models.keys().copied().collect();
    groups.sort_unstable();
    if groups.is_empty() {
        return Json(json!({ "items": {} })).into_response();
    }

    if !cached.as_ref().is_some_and(|snapshot| {
        snapshot.min_hit_pct == min_hit_pct
            && snapshot.excluded_users == excluded_users
            && snapshot.groups == groups
            && snapshot.updated_at.elapsed() < std::time::Duration::from_secs(60)
    }) {
        let end = Utc::now();
        let start = end - chrono::Duration::days(7);
        let min_hit_rate = f64::from(min_hit_pct) / 100.0;
        let samples = if let Some(pg) = &state.pg {
            let excluded_ids: Vec<_> = excluded_users.iter().copied().collect();
            match pg.model_token_samples(start, end, &groups, min_hit_rate, &excluded_ids).await {
                Ok(samples) => samples,
                Err(error) => {
                    tracing::warn!(%error, "model token estimate query failed");
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
            }
        } else {
            let mut samples = ModelTokenSamples::default();
            let batches = state.mem_logs.batches.lock().await;
            for event in batches.iter().flatten() {
                if groups.binary_search(&event.group_id).is_ok()
                    && !excluded_users.contains(&event.tenant_id)
                    && (start..=end).contains(&event_timestamp(event))
                {
                    samples.record_event(event, min_hit_rate);
                }
            }
            samples
        };
        *cached = Some(ModelTokenEstimateSnapshot {
            updated_at: std::time::Instant::now(),
            min_hit_pct,
            excluded_users,
            groups,
            estimates: samples.into_estimates(),
        });
    }

    let items: HashMap<_, _> = cached.as_ref().into_iter().flat_map(|snapshot| &snapshot.estimates)
        .filter_map(|(group_id, estimates)| {
            let visible = public_models.get(group_id)?;
            let models: HashMap<_, _> = estimates.iter()
                .filter(|(model, _)| visible.contains(*model))
                .collect();
            (!models.is_empty()).then_some((group_id, models))
        })
        .collect();
    Json(json!({ "items": items })).into_response()
}

fn account_advertised_models(account: &AccountAdminRecord) -> impl Iterator<Item = &str> {
    let models = if account.allowed_models.is_empty() {
        &account.upstream_models
    } else {
        &account.allowed_models
    };
    account.model_mapping.keys().chain(models).map(|model| model.trim())
        .filter(|model| !model.is_empty() && !model.ends_with('*'))
}

/// One client-facing protocol a model can be reached on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct ModelProtocolSupport {
    /// Wire protocol the client speaks (`open_ai_chat`, …).
    protocol: &'static str,
    /// Coarse endpoint bucket the panel shows (`chat`, `embeddings`, …).
    endpoint: &'static str,
    /// `true` when the gateway has to translate: the client speaks this protocol
    /// while the channel serving the model speaks a different one.
    converted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    mixed: bool,
    upstream_protocol: &'static str,
    /// Upstream verification outcome for the selected path.
    probe: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    modes: Option<crate::state::ProtocolModes>,
}

fn group_model_accounts<'a>(
    group: &'a GroupConfig,
    accounts: &'a HashMap<String, AccountAdminRecord>,
) -> impl Iterator<Item = &'a AccountAdminRecord> {
    accounts.values().filter(|account| {
        account.enabled
            && account.owner_tenant_id.is_none()
            && (account.group_id == group.id || account.group_ids.contains(&group.id))
    })
}

fn account_routes_embeddings(account: &AccountAdminRecord) -> bool {
    let protocols = &account.runtime.endpoint.enabled_protocols;
    !refract_upstream::is_command_code_endpoint(&account.runtime.endpoint.base_url)
        && !is_codex_backend_url(&account.runtime.endpoint.base_url)
        && (protocols.is_empty() || protocols.contains(&Protocol::OpenAiChat)
            || protocols.contains(&Protocol::OpenAiResponses))
}

/// A model as offered to clients, with the protocols it can be called on.
#[derive(Debug, Clone, Default)]
struct ModelEntry {
    category: Option<&'static str>,
    protocols: Vec<ModelProtocolSupport>,
}

const EMBEDDINGS_PROTOCOL: &str = "open_ai_embeddings";

#[derive(Clone, Copy)]
struct ModelProtocolRoute<'a> {
    ingress: Option<Protocol>,
    upstream: Option<Protocol>,
    account: &'a AccountAdminRecord,
    upstream_model: &'a str,
}

impl ModelProtocolRoute<'_> {
    fn upstream_id(&self) -> &'static str {
        self.upstream.map_or(EMBEDDINGS_PROTOCOL, Protocol::id)
    }

    fn status(&self) -> &'static str {
        match self.account.model_protocol_status(self.upstream_model, self.upstream_id()) {
            Some(ProtocolProbeStatus::Supported) => "supported",
            Some(ProtocolProbeStatus::Inconclusive { .. }) => "inconclusive",
            Some(ProtocolProbeStatus::Unsupported { reason }) =>
                if crate::state::is_confirmed_protocol_rejection(reason) { "failed" } else { "inconclusive" },
            _ => "untested",
        }
    }

    fn admin_support(&self) -> ModelProtocolSupport {
        let mut item = self.support();
        let modes = self.account.protocol_modes(self.upstream_model, self.upstream_id());
        if modes != Default::default() { item.modes = Some(modes); }
        item
    }

    fn support(&self) -> ModelProtocolSupport {
        ModelProtocolSupport {
            protocol: self.ingress.map_or(EMBEDDINGS_PROTOCOL, Protocol::id),
            endpoint: self.ingress.map_or("embeddings", |protocol| refract_ir::EndpointKind::for_ingress(protocol).label()),
            converted: self.ingress != self.upstream,
            mixed: false,
            upstream_protocol: self.upstream_id(),
            probe: self.status(),
            modes: None,
        }
    }
}

fn group_model_price_mode<'a>(
    group: &GroupConfig,
    catalog: &'a refract_store::PricingCatalog,
    model: &str,
) -> Option<&'a PricingMode> {
    let billing_model = crate::state::group_billing_model(catalog, Some(group), &group.id, model).ok()?;
    catalog.resolve_user_rule(billing_model, Some(&group.id)).ok().map(|rule| &rule.mode)
}

fn model_protocol_routes<'a>(
    group: &'a GroupConfig,
    accounts: &[&'a AccountAdminRecord],
    catalog: &refract_store::PricingCatalog,
    model: &'a str,
    for_verification: bool,
) -> Vec<ModelProtocolRoute<'a>> {
    use refract_ir::EndpointKind;
    let group_target = group.mapped_model(model);
    let mode = group_model_price_mode(group, catalog, model);
    let image_priced = mode.is_some_and(|mode| mode.image_price().is_some());
    let image_only = matches!(mode, Some(PricingMode::PerImage(_)));
    let serving: Vec<_> = accounts.iter().copied()
        .filter(|account| crate::state::account_supports_group_model(account, model, group_target))
        .map(|account| (account, account.upstream_model_for_group(Some(group), model, false)))
        .collect();
    let mut routes = Vec::new();
    for ingress in Protocol::ALL {
        let kind = EndpointKind::for_ingress(ingress);
        if (kind == EndpointKind::Image && !image_priced)
            || (kind != EndpointKind::Image && image_only)
            || !group.allows_endpoint(model, kind)
        {
            continue;
        }
        routes.extend(serving.iter().filter_map(|&(account, upstream_model)| {
            let endpoint = &account.runtime.endpoint;
            if kind == EndpointKind::Image && !account.runtime.capabilities.image_generation
                && !endpoint.enabled_protocols.iter().any(|protocol| protocol.is_image())
            {
                return None;
            }
            let (upstream, _) = if for_verification {
                endpoint.select_model_upstream_protocol(ingress, &group.fallback_protocols, upstream_model)
            } else {
                account.select_model_protocol(ingress, &group.fallback_protocols, upstream_model)
            }?;
            (ingress.is_image() == upstream.is_image()
                && (ingress != Protocol::GeminiImage || upstream == Protocol::GeminiImage))
                .then_some(ModelProtocolRoute {
                ingress: Some(ingress), upstream: Some(upstream), account, upstream_model,
            })
        }));
    }
    if group.advertises_embeddings(model) {
        routes.extend(serving.into_iter().filter_map(|(account, upstream_model)| {
            (account_routes_embeddings(account)
                && (for_verification || !account.model_protocol_rejected(upstream_model, EMBEDDINGS_PROTOCOL)))
                .then_some(ModelProtocolRoute {
                ingress: None, upstream: None, account, upstream_model,
            })
        }));
    }
    routes
}

fn model_protocol_support(
    group: &GroupConfig,
    accounts: &[&AccountAdminRecord],
    catalog: &refract_store::PricingCatalog,
    model: &str,
) -> Vec<ModelProtocolSupport> {
    summarize_model_protocol_routes(model_protocol_routes(group, accounts, catalog, model, false))
}

fn summarize_model_protocol_routes(mut routes: Vec<ModelProtocolRoute<'_>>) -> Vec<ModelProtocolSupport> {
    routes.sort_by_key(|route| {
        (route.ingress, route.account.role == AccountRole::Backup, route.account.priority,
            route.ingress != route.upstream, route.status() != "supported",
            route.status() == "failed", route.account.id.as_str())
    });
    routes.chunk_by(|a, b| a.ingress == b.ingress).map(|paths| {
        let mut summary = paths[0].support();
        summary.mixed = paths.iter().any(|route| (route.ingress != route.upstream) != summary.converted);
        summary
    }).collect()
}

fn merge_model_protocols(current: &mut Vec<ModelProtocolSupport>, incoming: Vec<ModelProtocolSupport>) {
    for protocol in incoming {
        if let Some(existing) = current.iter_mut().find(|item| item.protocol == protocol.protocol) {
            let mixed = existing.mixed || protocol.mixed || existing.converted != protocol.converted;
            if (protocol.converted, protocol.probe != "supported") < (existing.converted, existing.probe != "supported") {
                *existing = protocol;
            }
            existing.mixed = mixed;
        } else {
            current.push(protocol);
        }
    }
}

async fn discover_models(
    state: &AppState,
    headers: &HeaderMap,
    query_key: Option<&str>,
    ingress: Protocol,
    requested: Option<&str>,
) -> Result<BTreeMap<String, ModelEntry>, Response> {
    let raw = extract_bearer_or_api_key(headers)
        .or_else(|| query_key.filter(|key| !key.is_empty()).map(str::to_owned))
        .ok_or_else(|| error_to_http_response(
            &CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少 API 密钥"), ingress,
        ))?;
    let session = if ingress == Protocol::OpenAiChat {
        state.verify_session(&raw).await
    } else {
        None
    };
    let key = if session.is_none() {
        Some(state.authenticate_api_key(&raw).await.map_err(|error| error_to_http_response(&error, ingress))?)
    } else {
        None
    };
    let tenant_id = key.as_ref().map(|key| key.tenant_id).or(session.map(|session| session.tenant_id));
    let catalog = state.cache.pricing_snapshot().await;
    let guard = state.records.read().await;
    let tenant = tenant_id.and_then(|id| guard.tenants.get(&id));
    let allowed_by_key = |model: &str| key.as_ref().is_none_or(|key| check_key_policies(key, model).is_ok());
    let mut candidates = std::collections::BTreeSet::new();
    if let Some(model) = requested {
        candidates.insert(model.to_owned());
    } else {
        for rule in catalog.list_rules().iter().filter(|rule| rule.enabled && rule.applies_to_user()) {
            candidates.extend(rule.all_model_ids().into_iter().filter(|id| !id.ends_with('*')).map(str::to_owned));
        }
        if let Some(key) = &key {
            candidates.extend(key.allowed_models.iter().filter(|id| !id.is_empty() && id.as_str() != "*").cloned());
        }
    }

    let mut models: BTreeMap<String, ModelEntry> = BTreeMap::new();
    if let Some(ref key) = key
        && key.allow_self_accounts
        && matches!(key.routing_mode.as_str(), "self_only" | "self_first")
    {
        let accounts: Vec<_> = guard.accounts.values().filter(|account| {
            account.enabled && account.usable_by_tenant(key.tenant_id)
                && (key.self_account_ids.is_empty() || key.self_account_ids.contains(&account.id))
        }).collect();
        let mut self_candidates = candidates.clone();
        if requested.is_none() {
            self_candidates.extend(accounts.iter().flat_map(|account| account_advertised_models(account)).map(str::to_owned));
        }
        for model in self_candidates.into_iter().filter(|model| allowed_by_key(model)) {
            let category = catalog.require_rule(&model).ok().map(|rule| pricing_category(&rule.mode));
            let family = refract_ir::EndpointKind::infer_model_kind(&model);
            let image = category == Some("image") || family == Some(refract_ir::EndpointKind::Image);
            let mut routes = Vec::new();
            for &account in &accounts {
                let upstream_model = account.upstream_model_for_group(None, &model, false);
                if account.fingerprint_paused(upstream_model) || !crate::state::account_supports_model(account, &model) {
                    continue;
                }
                let candidates: &[Protocol] = if family == Some(refract_ir::EndpointKind::Embeddings) || category == Some("embedding") {
                    &[]
                } else if image {
                    &crate::pipeline::SELF_IMAGE_PROTOCOLS
                } else {
                    &crate::pipeline::SELF_CHAT_PROTOCOLS
                };
                for &ingress in candidates {
                    if let Some((upstream, _)) = account.select_model_protocol(ingress, candidates, upstream_model) {
                        routes.push(ModelProtocolRoute { ingress: Some(ingress), upstream: Some(upstream), account, upstream_model });
                    }
                }
            }
            if !routes.is_empty() {
                let protocols = summarize_model_protocol_routes(routes);
                models.insert(model, ModelEntry { category, protocols });
            }
        }
    }
    if key.as_ref().is_some_and(|key| key.routing_mode == "self_only" && key.allow_self_accounts) {
        return Ok(models);
    }

    let fixed_group_id = key.as_ref().filter(|key| key.routing_mode != "auto_best_value")
        .map(|key| key.group_id.to_string());
    let groups: Vec<_> = guard.groups.iter().filter(|group| group.enabled
        && fixed_group_id.as_ref().is_none_or(|id| group.id == *id)
        && tenant.is_none_or(|tenant| user_can_access_group(tenant, group)))
    .map(|group| {
        let accounts: Vec<_> = guard.accounts.values().filter(|account| account.enabled
            && account.owner_tenant_id.is_none()
            && (account.group_id == group.id || account.group_ids.contains(&group.id))).collect();
        (group, accounts)
    }).collect();
    let has_connected_group = groups.iter().any(|(_, accounts)| !accounts.is_empty());
    let mut fallback: BTreeMap<String, ModelEntry> = BTreeMap::new();
    for (group, accounts) in groups {
        if has_connected_group && accounts.is_empty() {
            continue;
        }
        let supports_model = |model: &str| group.supports_model(model) && allowed_by_key(model)
            && (accounts.is_empty() || accounts.iter().any(|account| {
                !account.fingerprint_paused(account.upstream_model_for_group(Some(group), model, false))
                    && crate::state::account_supports_group_model(account, model, group.mapped_model(model))
            }));
        let mut group_candidates = candidates.clone();
        if requested.is_none() {
            group_candidates.extend(group.supported_models.iter().chain(group.model_mapping.keys()).chain(group.model_endpoints.keys())
                .map(|id| id.trim()).filter(|id| !id.is_empty() && !id.ends_with('*')).map(str::to_owned));
            group_candidates.extend(accounts.iter().flat_map(|account| account_advertised_models(account)).map(str::to_owned));
        }
        for model in group_candidates.into_iter().filter(|model| supports_model(model)) {
            // A model the group declares as embeddings-only is advertised with the
            // `embedding` category even without a price rule, so clients can tell
            // it apart from chat models.
            // Endpoint family: explicit group policy wins, otherwise the model id
            // decides (embedding/image families are recognised without config).
            let endpoint_category = group
                .effective_model_endpoints(model.as_str())
                .filter(|kinds| kinds.as_slice() == [refract_ir::EndpointKind::Embeddings])
                .map(|_| "embedding")
                .or_else(|| {
                    group
                        .effective_model_endpoints(model.as_str())
                        .filter(|kinds| kinds.as_slice() == [refract_ir::EndpointKind::Image])
                        .map(|_| "image")
                });
            let protocols = model_protocol_support(group, &accounts, &catalog, model.as_str());
            if let Ok(billing_model) = crate::state::group_billing_model(&catalog, Some(group), &group.id, &model)
                && let Ok(rule) = catalog.resolve_user_rule(billing_model, Some(&group.id))
            {
                let category = endpoint_category.unwrap_or_else(|| pricing_category(&rule.mode));
                let protocols_for_entry = protocols.clone();
                models.entry(model).and_modify(|existing| {
                    if existing.category.is_none() || category == "image" || category == "embedding" {
                        existing.category = Some(category);
                    }
                    merge_model_protocols(&mut existing.protocols, protocols_for_entry);
                }).or_insert(ModelEntry { category: Some(category), protocols });
            } else if protocols.iter().any(|protocol| protocol.endpoint == "embeddings") {
                models.entry(model).and_modify(|existing| {
                    merge_model_protocols(&mut existing.protocols, protocols.clone());
                }).or_insert(ModelEntry { category: endpoint_category, protocols });
            } else if catalog.require_rule(&model).is_err()
                && group.mapped_model(&model).is_none()
                && (!accounts.is_empty() || (ingress == Protocol::GeminiGenAi && requested.is_some()))
            {
                fallback.insert(model, ModelEntry { category: endpoint_category, protocols });
            }
        }
    }
    if models.is_empty() && (requested.is_none() || ingress == Protocol::GeminiGenAi) {
        models = fallback;
    }
    Ok(models)
}

fn openai_model(id: String, category: Option<&str>, protocols: &[ModelProtocolSupport]) -> Value {
    let mut model = json!({ "owned_by": infer_vendor(&id), "id": id, "object": "model", "created": 1735689600u64 });
    if let Some(category) = category {
        model["category"] = json!(category);
    }
    if !protocols.is_empty() {
        // Which client protocols this model accepts, and whether each one is
        // answered natively or through protocol translation.
        model["protocols"] = json!(protocols);
    }
    model
}

async fn handle_v1_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match discover_models(&state, &headers, None, Protocol::OpenAiChat, None).await {
        Ok(models) => Json(json!({ "object": "list", "data": models.into_iter().map(|(id, entry)| openai_model(id, entry.category, &entry.protocols)).collect::<Vec<_>>() })).into_response(),
        Err(response) => response,
    }
}

async fn handle_codex_model_catalog(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let models = match discover_models(&state, &headers, None, Protocol::OpenAiChat, None).await {
        Ok(models) => models,
        Err(response) => return response,
    };
    let items: Vec<_> = models.into_iter()
        .filter(|(_, entry)| !matches!(entry.category, Some("image" | "embedding"))
            && (entry.protocols.is_empty() || entry.protocols.iter().any(|protocol| protocol.protocol == "open_ai_responses")))
        .enumerate()
        .map(|(priority, (id, _))| json!({
            "slug": id,
            "display_name": id,
            "supported_reasoning_levels": [],
            "shell_type": "shell_command",
            "visibility": "list",
            "supported_in_api": true,
            "priority": priority,
            "support_verbosity": false,
            "truncation_policy": { "mode": "bytes", "limit": 10_000 },
            "experimental_supported_tools": [],
        }))
        .collect();
    Json(json!({ "models": items })).into_response()
}

fn model_not_visible(model: &str, ingress: Protocol) -> Response {
    error_to_http_response(
        &CanonicalError::new(ErrorKind::ModelNotFound, 404, format!("当前密钥不可访问模型「{model}」")),
        ingress,
    )
}

async fn handle_v1_model_detail(
    State(state): State<AppState>,
    Path(model_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match discover_models(&state, &headers, None, Protocol::OpenAiChat, Some(&model_id)).await {
        Ok(models) => match models.get(&model_id) {
            Some(entry) => Json(openai_model(model_id, entry.category, &entry.protocols)).into_response(),
            None => model_not_visible(&model_id, Protocol::OpenAiChat),
        },
        Err(response) => response,
    }
}

async fn handle_gemini_models(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let query_key = query.get("key").or_else(|| query.get("api_key")).map(|key| key.trim());
    match discover_models(&state, &headers, query_key, Protocol::GeminiGenAi, None).await {
        Ok(models) => Json(json!({ "models": models.into_iter()
            .filter_map(|(id, entry)| {
                let methods = gemini_model_methods(&id, &entry);
                (!methods.is_empty()).then(|| json!({
            "name": format!("models/{id}"), "displayName": id,
                    "supportedGenerationMethods": methods,
                }))
            }).collect::<Vec<_>>() })).into_response(),
        Err(response) => response,
    }
}

async fn readiness(State(state): State<AppState>) -> Response {
    let ready = async {
        let (Some(pg), Some(redis)) = (&state.pg, &state.redis) else {
            return false;
        };
        let (primary, redis) = tokio::join!(pg.is_writable_primary(), redis.ping());
        matches!(primary, Ok(true)) && redis.is_ok()
    };
    let status = if !state.is_shutting_down()
        && matches!(tokio::time::timeout(std::time::Duration::from_secs(2), ready).await, Ok(true))
    {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, [(CACHE_CONTROL, "no-store")]).into_response()
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    let pg_connected = if let Some(ref pg) = state.pg {
        pg.ping().await.is_ok()
    } else {
        false
    };
    let redis_connected = if let Some(ref redis) = state.redis {
        redis.ping().await.is_ok()
    } else {
        false
    };
    Json(json!({
        "status": "ok",
        "service": "refract-server",
        "version": crate::APP_VERSION,
        "repo_url": crate::REPO_URL,
        "storage_mode": if state.pg.is_some() { "postgres" } else { "memory" },
        "pg_connected": pg_connected,
        "redis_connected": redis_connected,
    }))
}

async fn public_version() -> Json<Value> {
    Json(json!({
        "version": crate::APP_VERSION,
        "repo_url": crate::REPO_URL,
    }))
}

fn parse_quad_version(raw: &str) -> [u64; 4] {
    let clean = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let mut parts = [0u64; 4];
    for (idx, seg) in clean.split(['.', '-', '+']).take(4).enumerate() {
        parts[idx] = seg.parse::<u64>().unwrap_or(0);
    }
    parts
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    parse_quad_version(latest) > parse_quad_version(current)
}

static VERSION_CHECK_CACHE: std::sync::OnceLock<tokio::sync::RwLock<Option<(std::time::Instant, Value)>>> =
    std::sync::OnceLock::new();

#[derive(Deserialize)]
struct VersionCheckQuery {
    force: Option<bool>,
}

async fn admin_check_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<VersionCheckQuery>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let cache = VERSION_CHECK_CACHE.get_or_init(|| tokio::sync::RwLock::new(None));
    if !q.force.unwrap_or(false) {
        let guard = cache.read().await;
        if let Some((at, cached)) = guard.as_ref()
            && at.elapsed() < std::time::Duration::from_secs(600)
        {
            return Json(cached.clone()).into_response();
        }
    }

    let mut payload = json!({
        "current_version": crate::APP_VERSION,
        "latest_version": crate::APP_VERSION,
        "has_update": false,
        "repo_url": crate::REPO_URL,
        "release_url": format!("{}/releases", crate::REPO_URL),
        "release_notes": null,
        "published_at": null,
        "checked_at": Utc::now(),
        "check_error": null,
    });

    if let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        match client
            .get("https://api.github.com/repos/LectWolf/Refract/releases/latest")
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", format!("Refract/{}", crate::APP_VERSION))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(val) = resp.json::<Value>().await {
                    let tag = val
                        .get("tag_name")
                        .and_then(Value::as_str)
                        .unwrap_or(crate::APP_VERSION)
                        .trim_start_matches(['v', 'V']);
                    let has_upd = is_newer_version(tag, crate::APP_VERSION);
                    payload["latest_version"] = json!(tag);
                    payload["has_update"] = json!(has_upd);
                    if let Some(url) = val.get("html_url").and_then(Value::as_str) {
                        payload["release_url"] = json!(url);
                    }
                    if let Some(body) = val.get("body").and_then(Value::as_str) {
                        payload["release_notes"] = json!(body);
                    }
                    if let Some(pub_at) = val.get("published_at").and_then(Value::as_str) {
                        payload["published_at"] = json!(pub_at);
                    }
                }
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => {
                payload["check_error"] = json!("仓库尚未发布正式 Release 标签");
            }
            Ok(resp) => {
                payload["check_error"] = json!(format!("GitHub API 返回 HTTP {}", resp.status()));
            }
            Err(e) => {
                payload["check_error"] = json!(format!("检查更新请求失败: {e}"));
            }
        }
    }

    *cache.write().await = Some((std::time::Instant::now(), payload.clone()));
    Json(payload).into_response()
}

async fn authenticate_ingress(
    state: &AppState,
    headers: &HeaderMap,
    ingress: Protocol,
) -> Result<refract_store::ApiKeySnapshot, Response> {
    let Some(raw_key) = extract_bearer_or_api_key(headers) else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少 API 密钥");
        return Err(error_to_http_response(&err, ingress));
    };
    let key = state
        .authenticate_api_key(&raw_key)
        .await
        .map_err(|e| error_to_http_response(&e, ingress))?;
    if key.routing_mode == "fixed_group" {
        state.require_platform_group(key.tenant_id, key.group_id).await
            .map_err(|error| error_to_http_response(&error, ingress))?;
    }
    Ok(key)
}

fn extract_sticky_key(headers: &HeaderMap) -> Option<String> {
    for name in [
        "x-refract-session",
        "session_id",
        "x-session-id",
        "x-conversation-id",
        "conversation_id",
        "x-anthropic-session-id",
    ] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok())
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_string());
        }
    }
    None
}

async fn handle_openai_chat(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiChat).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::OpenAiChat,
        body,
        None,
        None,
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        None,
    )
    .await
}

async fn handle_openai_responses(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiResponses).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let (headers, body) = match crate::request_encoding::decode_responses(headers, body).await {
        Ok(decoded) => decoded,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiResponses),
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::OpenAiResponses,
        body,
        None,
        None,
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        None,
    )
    .await
}

async fn handle_openai_responses_compact(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiResponses).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let (headers, body) = match crate::request_encoding::decode_responses(headers, body).await {
        Ok(decoded) => decoded,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiResponses),
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::OpenAiResponses,
        body,
        None,
        None,
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        Some("/compact".to_string()),
    )
    .await
}

async fn handle_anthropic_messages(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::AnthropicMessages).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::AnthropicMessages,
        body,
        None,
        None,
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        None,
    )
    .await
}

async fn handle_gemini(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    Path(model_action): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress_with_query(&state, &headers, &query, Protocol::GeminiGenAi).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let (model, action) = model_action
        .split_once(':')
        .unwrap_or((model_action.as_str(), "generateContent"));
    let stream = match action {
        "generateContent" => false,
        "streamGenerateContent" => true,
        "countTokens" => {
            if let Err(error) = check_key_policies(&key_snap, model) {
                return error_to_http_response(&error, Protocol::GeminiGenAi);
            }
            let query_key = query.get("key").or_else(|| query.get("api_key")).map(String::as_str);
            match discover_models(&state, &headers, query_key, Protocol::GeminiGenAi, Some(model)).await {
                Ok(models) if models.get(model).is_some_and(|entry| gemini_model_methods(model, entry).contains(&"countTokens")) => {}
                Ok(_) => return model_not_visible(model, Protocol::GeminiGenAi),
                Err(response) => return response,
            }
            if !serde_json::from_slice::<Value>(&body).is_ok_and(|value| value.get("contents").is_some_and(Value::is_array)
                || value.get("generateContentRequest").and_then(|request| request.get("contents")).is_some_and(Value::is_array)) {
                return error_to_http_response(&CanonicalError::bad_request("countTokens 需要 contents 或 generateContentRequest.contents"), Protocol::GeminiGenAi);
            }
            return ([("x-refract-token-count", "estimated")], Json(json!({ "totalTokens": estimate_tokens_from_json(&body) }))).into_response();
        }
        _ => return error_to_http_response(&CanonicalError::new(ErrorKind::ModelNotFound, 404, "未开放该 Gemini 操作"), Protocol::GeminiGenAi),
    };
    let client_ip = extract_client_ip(&headers, peer);
    if !stream && serde_json::from_slice::<Value>(&body).is_ok_and(|value| {
        value.get("generationConfig").or_else(|| value.get("generation_config"))
            .and_then(|config| config.get("responseModalities").or_else(|| config.get("response_modalities")))
            .and_then(Value::as_array)
            .is_some_and(|modalities| modalities.iter().any(|modality| modality == "IMAGE"))
    }) {
        let outcome = match ImageRequest::parse_gemini(model.to_owned(), body) {
            Ok(request) => execute_prepared_image_with_ip(
                state, key_snap, Protocol::GeminiImage,
                request.with_session(extract_sticky_key(&headers)), Some(client_ip),
            ).await,
            Err(error) => Err(error),
        };
        return image_http_response(outcome, Protocol::GeminiImage);
    }
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::GeminiGenAi,
        body,
        Some(model.to_string()),
        Some(stream),
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        None,
    )
    .await
}

async fn handle_openai_image(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiImage).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let client_ip = extract_client_ip(&headers, peer);
    let content_type = headers.get(CONTENT_TYPE).and_then(|header| header.to_str().ok());
    let outcome = match ImageRequest::parse(body, content_type, uri.path().ends_with("/edits")).await {
        Ok(request) => execute_prepared_image_with_ip(
            state, key_snap, Protocol::OpenAiImage,
            request.with_session(extract_sticky_key(&headers)), Some(client_ip),
        ).await,
        Err(error) => Err(error),
    };
    image_http_response(outcome, Protocol::OpenAiImage)
}

async fn handle_alpha_search(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiResponses).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let normalized_body = if let Ok(mut val) = serde_json::from_slice::<Value>(&body)
        && let Some(obj) = val.as_object_mut()
    {
        if !obj.contains_key("model") {
            obj.insert(
                "model".to_string(),
                Value::String("gpt-4o-mini".to_string()),
            );
        }
        if !obj.contains_key("input") && let Some(q) = obj.get("query").cloned() {
            obj.insert("input".to_string(), q);
        }
        if !obj.contains_key("tools") {
            obj.insert(
                "tools".to_string(),
                json!([{ "type": "web_search" }]),
            );
        }
        obj.insert("stream".to_string(), Value::Bool(false));
        obj.insert("store".to_string(), Value::Bool(false));
        serde_json::to_vec(&val).map(Bytes::from).unwrap_or(body)
    } else {
        body
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state,
        key_snap,
        Protocol::OpenAiResponses,
        normalized_body,
        None,
        Some(false),
        extract_sticky_key(&headers),
        Some(client_ip),
        Some(&headers),
        None,
    )
    .await
}

#[derive(Deserialize)]
struct NativeSearchRequest {
    query: String,
    count: Option<u32>,
    need_content: Option<bool>,
    model: Option<String>,
}

#[derive(Deserialize)]
struct NativeFetchRequest {
    url: String,
    model: Option<String>,
}

pub(crate) fn prepare_native_web_request(tool: NativeWebTool, body: &[u8]) -> Result<(Bytes, String), CanonicalError> {
    let invalid_request = |error| CanonicalError::bad_request(format!("无效的{}请求：{error}", tool.label()));
    let (upstream, model) = match tool {
        NativeWebTool::Search => {
            let request: NativeSearchRequest = serde_json::from_slice(body).map_err(invalid_request)?;
            if request.query.trim().is_empty() || request.count == Some(0) {
                return Err(CanonicalError::bad_request("query 不能为空，count 必须大于 0"));
            }
            let mut upstream = json!({ "query": request.query });
            if let Some(count) = request.count { upstream["count"] = json!(count); }
            if let Some(need_content) = request.need_content { upstream["need_content"] = json!(need_content); }
            (upstream, request.model)
        }
        NativeWebTool::Fetch => {
            let request: NativeFetchRequest = serde_json::from_slice(body).map_err(invalid_request)?;
            let url = request.url.trim();
            refract_upstream::proxy::validate_public_url(url)
                .map_err(|_| CanonicalError::bad_request("url 须为公开的 HTTP 或 HTTPS 网页地址"))?;
            (json!({ "url": url }), request.model)
        }
    };
    let model = model.as_deref().map(str::trim).filter(|model| !model.is_empty())
        .unwrap_or("deepseek-flash").to_owned();
    Ok((Bytes::from(upstream.to_string()), model))
}

async fn handle_native_web_tool(
    State(state): State<AppState>,
    Extension(tool): Extension<NativeWebTool>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ingress = Protocol::OpenAiChat;
    let key = match authenticate_ingress(&state, &headers, ingress).await {
        Ok(key) => key,
        Err(response) => return response,
    };
    if matches!(key.routing_mode.as_str(), "self_only" | "self_first") {
        return error_to_http_response(&CanonicalError::new(
            ErrorKind::Forbidden, 403, format!("{}需要固定分组或智能路由密钥", tool.label()),
        ), ingress);
    }
    let (upstream, model) = match prepare_native_web_request(tool, &body) {
        Ok(request) => request,
        Err(error) => return error_to_http_response(&error, ingress),
    };
    let client_ip = extract_client_ip(&headers, peer);
    execute_chat_request_full(
        state, key, ingress, upstream, Some(model), Some(false),
        None, Some(client_ip), None, Some(tool.suffix().to_owned()),
    ).await
}

fn estimate_tokens_from_json(raw: &Bytes) -> u64 {
    if raw.is_empty() {
        return 1;
    }
    let char_count = std::str::from_utf8(raw)
        .map(|s| s.chars().count())
        .unwrap_or(raw.len());
    ((char_count as u64) / 4).max(1)
}

async fn authenticate_ingress_with_query(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    ingress: Protocol,
) -> Result<refract_store::ApiKeySnapshot, Response> {
    if let Some(raw_key) = extract_ingress_key_with_query(headers, query) {
        let key = state
            .authenticate_api_key(&raw_key)
            .await
            .map_err(|e| error_to_http_response(&e, ingress))?;
        if key.routing_mode == "fixed_group" {
            state.require_platform_group(key.tenant_id, key.group_id).await
                .map_err(|error| error_to_http_response(&error, ingress))?;
        }
        Ok(key)
    } else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少 API 密钥");
        Err(error_to_http_response(&err, ingress))
    }
}

fn extract_ingress_key_with_query(headers: &HeaderMap, query: &HashMap<String, String>) -> Option<String> {
    extract_bearer_or_api_key(headers).or_else(|| {
        query.get("key").or_else(|| query.get("api_key"))
            .map(|key| key.trim().to_owned())
            .filter(|key| !key.is_empty())
    })
}

async fn authenticate_responses_ws_key(state: &AppState, key_hash: &str) -> Result<refract_store::ApiKeySnapshot, CanonicalError> {
    let key = state.authenticate_api_key_hash(key_hash).await?;
    if key.routing_mode == "fixed_group" {
        state.require_platform_group(key.tenant_id, key.group_id).await?;
    }
    Ok(key)
}

async fn handle_openai_responses_ws(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    let Ok(ws) = ws else {
        return error_to_http_response(
            &CanonicalError::new(
                ErrorKind::BadRequest,
                405,
                "GET /v1/responses 仅支持 WebSocket 升级连接；普通调用请使用 POST https://...（若通过 http:// 请求被 301 重定向为 GET，请改为 https://）",
            ),
            Protocol::OpenAiResponses,
        );
    };
    let Some(raw_key) = extract_ingress_key_with_query(&headers, &query) else {
        let error = CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少 API 密钥");
        return error_to_http_response(&error, Protocol::OpenAiResponses);
    };
    let key_hash = hash_secret(&raw_key);
    if let Err(error) = authenticate_responses_ws_key(&state, &key_hash).await {
        return error_to_http_response(&error, Protocol::OpenAiResponses);
    }
    let client_ip = extract_client_ip(&headers, peer);
    ws.on_upgrade(move |socket| {
        run_openai_responses_ws_loop(state, key_hash, headers, client_ip, socket)
    })
}

async fn run_openai_responses_ws_loop(
    state: AppState,
    key_hash: String,
    headers: HeaderMap,
    client_ip: String,
    mut socket: WebSocket,
) {
    let upstream_session = refract_upstream::ResponsesWebSocketSession::default();
    let sticky_key = extract_sticky_key(&headers).or_else(|| Some(Uuid::now_v7().to_string()));
    let mut pending = None;
    let mut shutdown = state.shutdown_receiver();
    loop {
        let message = tokio::select! {
            biased;
            _ = async { let _ = shutdown.wait_for(|closing| *closing).await; } => {
                let _ = socket.send(WsMessage::Close(Some(axum::extract::ws::CloseFrame {
                    code: 1012,
                    reason: "服务正在重启，请重新连接".into(),
                }))).await;
                break;
            }
            message = async {
                match pending.take() {
                    Some(message) => Some(Ok(message)),
                    None => socket.next().await,
                }
            } => message,
        };
        let Some(Ok(msg)) = message else { break };
        match msg {
            WsMessage::Text(txt) => {
                let raw_val = match serde_json::from_str::<Value>(txt.as_str()) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = socket
                            .send(WsMessage::Text(
                                json!({
                                    "type": "error",
                                    "error": { "code": "invalid_json", "message": format!("Invalid JSON frame: {e}") }
                                })
                                .to_string()
                                .into(),
                            ))
                            .await;
                        continue;
                    }
                };
                if raw_val.get("type").is_some_and(|kind| kind != "response.create") {
                    let event = json!({"type":"error","error":{"code":"unsupported_event","message":"当前连接只接受 response.create"}});
                    if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() { return; }
                    continue;
                }
                let mut payload = if raw_val.get("type").and_then(Value::as_str) == Some("response.create")
                    && let Some(inner) = raw_val.get("response").and_then(Value::as_object)
                {
                    Value::Object(inner.clone())
                } else {
                    raw_val
                };
                let Some(obj) = payload.as_object_mut() else {
                    let event = json!({"type":"error","error":{"code":"invalid_request","message":"请求必须是 JSON 对象"}});
                    if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() { return; }
                    continue;
                };
                obj.remove("type");
                obj.insert("stream".to_string(), Value::Bool(true));
                let key_snap = match authenticate_responses_ws_key(&state, &key_hash).await {
                    Ok(key) => key,
                    Err(error) => {
                        let status = error.http_status;
                        let detail = crate::pipeline::openai_error_fields(&error, "refract_error");
                        let event = json!({"type":"error", "status":status, "error":detail});
                        if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() || status == 401 {
                            return;
                        }
                        continue;
                    }
                };
                let req_bytes = Bytes::from(serde_json::to_vec(&payload).unwrap_or_default());
                let request = crate::pipeline::execute_chat_request_with_transport(
                    state.clone(),
                    key_snap,
                    Protocol::OpenAiResponses,
                    req_bytes,
                    None,
                    Some(true),
                    sticky_key.clone(),
                    Some(client_ip.clone()),
                    Some(&headers),
                    None,
                    Some(&upstream_session),
                );
                tokio::pin!(request);
                let mut resp = loop {
                    tokio::select! {
                        response = &mut request => break response,
                        message = socket.next(), if pending.is_none() => match message {
                            None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => return,
                            Some(Ok(WsMessage::Ping(data))) => {
                                if socket.send(WsMessage::Pong(data)).await.is_err() { return; }
                            }
                            Some(Ok(WsMessage::Pong(_))) => {}
                            Some(Ok(message)) => pending = Some(message),
                        },
                    }
                };

                let billing_completion = resp.extensions_mut().remove::<crate::pipeline::ResponsesBillingCompletion>();
                let status = resp.status();
                let is_ok = status.is_success();
                let mut stream = resp.into_body().into_data_stream();
                let mut buf = BytesMut::new();
                let mut parser = refract_codec::sse::SseParser::new();
                let mut interrupted = false;
                while let Some(chunk) = stream.next().await {
                    let bytes = match chunk {
                        Ok(bytes) => bytes,
                        Err(_) => {
                            let event = json!({"type":"error","error":{"code":"stream_interrupted","message":"上游响应在完成前断开"}});
                            if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() { return; }
                            interrupted = true;
                            break;
                        }
                    };
                    if !is_ok {
                        buf.extend_from_slice(&bytes);
                        continue;
                    }
                    if send_responses_ws_frames(&mut socket, parser.feed(&bytes)).await.is_err() {
                        return;
                    }
                }
                if is_ok && !interrupted && send_responses_ws_frames(&mut socket, parser.finish()).await.is_err() {
                    return;
                }
                drop(stream);
                if let Some(mut completion) = billing_completion {
                    // Waiting for the billing task to drop its sender makes the next turn see the debit.
                    let _ = completion.0.changed().await;
                }
                if !is_ok {
                    let payload = serde_json::from_slice::<Value>(&buf).unwrap_or_default();
                    let detail = payload.get("error").cloned().unwrap_or_else(|| json!({
                        "code": "request_failed", "message": "请求失败"
                    }));
                    let event = json!({"type":"error","status":status.as_u16(),"error":detail});
                    if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() { return; }
                }
            }
            WsMessage::Close(_) => break,
            WsMessage::Ping(v) => {
                if socket.send(WsMessage::Pong(v)).await.is_err() {
                    break;
                }
            }
            _ => {}
        }
    }
}

struct ApiKeyBalanceContext {
    api_key_id: Uuid,
    is_valid: bool,
    status: &'static str,
    quota_cny: Option<f64>,
    spent_cny: f64,
    tenant_balance_cny: f64,
    remaining_cny: f64,
    total_limit_cny: f64,
    is_quota_limited: bool,
    expires_at: Option<DateTime<Utc>>,
    days_until_expiry: Option<i64>,
    group_rate_multiplier: f64,
    user_rate_multiplier: Option<f64>,
    resolved_rate_multiplier: f64,
    effective_rate_multiplier: f64,
    plan_name: String,
}

fn round_cny(val: f64) -> f64 {
    if !val.is_finite() {
        return 0.0;
    }
    (val * 1_000_000.0).round() / 1_000_000.0
}

fn nano_to_f64_cny(nano: i64) -> f64 {
    round_cny(nano as f64 / NANO_PER_CNY as f64)
}

async fn resolve_api_key_balance_context(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Result<ApiKeyBalanceContext, Response> {
    let raw_key = extract_bearer_or_api_key(headers)
        .or_else(|| {
            query
                .get("key")
                .or_else(|| query.get("api_key"))
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .ok_or_else(|| {
            error_to_http_response(
                &CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少 API 密钥"),
                Protocol::OpenAiChat,
            )
        })?;

    let key_hash = hash_secret(raw_key.trim());
    let guard = state.records.read().await;
    let rec = guard
        .api_keys
        .get(&key_hash)
        .filter(|r| !r.deleted)
        .ok_or_else(|| {
            error_to_http_response(
                &CanonicalError::new(ErrorKind::Unauthorized, 401, "无效的 API 密钥"),
                Protocol::OpenAiChat,
            )
        })?;
    let tenant = guard.tenants.get(&rec.tenant_id).ok_or_else(|| {
        error_to_http_response(
            &CanonicalError::new(ErrorKind::Unauthorized, 401, "无效的 API 密钥关联账户"),
            Protocol::OpenAiChat,
        )
    })?;

    let now = Utc::now();
    let expired = rec.expires_at.is_some_and(|exp| exp <= now);
    let quota_cny = rec.quota_nano_cny.filter(|&q| q > 0).map(nano_to_f64_cny);
    let spent_cny = nano_to_f64_cny(rec.spent_nano_cny.max(0));
    let tenant_balance_cny = nano_to_f64_cny(tenant.balance_nano_cny);
    let is_quota_limited = quota_cny.is_some_and(|q| q > 0.0);
    let quota_exhausted = rec
        .quota_nano_cny
        .filter(|&q| q > 0)
        .is_some_and(|q| rec.spent_nano_cny >= q);

    let active_pair = rec.active && tenant.active;
    let status = if !active_pair {
        "disabled"
    } else if expired {
        "expired"
    } else if quota_exhausted {
        "quota_exhausted"
    } else {
        "active"
    };
    let is_valid = matches!(status, "active" | "quota_exhausted" | "expired");

    let remaining_cny = if let Some(q) = quota_cny {
        round_cny((q - spent_cny).max(0.0))
    } else {
        round_cny(tenant_balance_cny.max(0.0))
    };
    let total_limit_cny = if let Some(q) = quota_cny {
        q
    } else {
        round_cny(tenant_balance_cny.max(0.0) + spent_cny)
    };
    let days_until_expiry = rec
        .expires_at
        .map(|exp| ((exp - now).num_seconds().max(0)) / 86_400);

    let matched_grp = guard
        .groups
        .iter()
        .find(|g| g.id == rec.group_id.to_string() || g.slug == rec.group_slug);
    let (group_rate_multiplier, resolved_rate_multiplier) = if let Some(g) = matched_grp {
        let gm = g.rate_multiplier_bps as f64 / 10_000.0;
        let rm = resolve_user_group_multiplier_bps(tenant, g) as f64 / 10_000.0;
        (gm, rm)
    } else {
        let tm = tenant.rate_multiplier_bps as f64 / 10_000.0;
        (tm, tm)
    };
    let user_rate_multiplier = if (resolved_rate_multiplier - group_rate_multiplier).abs() > 1e-9 {
        Some(resolved_rate_multiplier)
    } else {
        None
    };

    let plan_name = if let Some(g) = matched_grp {
        g.name.clone()
    } else if rec.routing_mode == "self_only" {
        "仅用自建（免扣费）".to_string()
    } else if rec.routing_mode == "auto_best_value" {
        "全模型智能路由".to_string()
    } else {
        "钱包余额".to_string()
    };

    Ok(ApiKeyBalanceContext {
        api_key_id: rec.id,
        is_valid,
        status,
        quota_cny,
        spent_cny,
        tenant_balance_cny,
        remaining_cny,
        total_limit_cny,
        is_quota_limited,
        expires_at: rec.expires_at,
        days_until_expiry,
        group_rate_multiplier,
        user_rate_multiplier,
        resolved_rate_multiplier,
        effective_rate_multiplier: resolved_rate_multiplier,
        plan_name,
    })
}

async fn handle_api_key_usage(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve_api_key_balance_context(&state, &headers, &query).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    let days: i64 = match query.get("days").map(String::as_str).map(str::trim) {
        None | Some("") => 7,
        Some(raw) => match raw.parse::<i64>() {
            Ok(d) if (1..=90).contains(&d) => d,
            _ => {
                return error_to_http_response(
                    &CanonicalError::bad_request("Invalid days, allowed range is 1-90"),
                    Protocol::OpenAiChat,
                );
            }
        },
    };

    let now = Utc::now();
    let today_date = Local::now().date_naive();
    let start_cutoff = now - chrono::Duration::days(days);
    let rpm_cutoff = now - chrono::Duration::minutes(1);

    let mut today_reqs = 0u64;
    let mut today_in = 0u64;
    let mut today_out = 0u64;
    let mut today_cache_write = 0u64;
    let mut today_cache_read = 0u64;
    let mut today_cost_nano = 0i64;

    let mut total_reqs = 0u64;
    let mut total_in = 0u64;
    let mut total_out = 0u64;
    let mut total_cache_write = 0u64;
    let mut total_cache_read = 0u64;
    let mut total_cost_nano = 0i64;
    let mut dur_sum_ms = 0u64;
    let mut rpm_count = 0u64;
    let mut tpm_tokens = 0u64;

    #[derive(Default)]
    struct DailyAgg {
        requests: u64,
        tokens: u64,
        cost_nano: i64,
    }
    #[derive(Default)]
    struct ModelAgg {
        requests: u64,
        input_tokens: u64,
        output_tokens: u64,
        cache_creation_tokens: u64,
        cache_read_tokens: u64,
        cost_nano: i64,
    }
    let mut daily_map: BTreeMap<String, DailyAgg> = BTreeMap::new();
    let mut model_map: BTreeMap<String, ModelAgg> = BTreeMap::new();

    {
        let batches = state.mem_logs.batches.lock().await;
        for ev in batches.iter().flatten() {
            if ev.api_key_id != ctx.api_key_id {
                continue;
            }
            let ts = event_timestamp(ev);
            let local_date = ts.with_timezone(&Local).date_naive();
            let cw = ev.usage.cache_write_5m_tokens + ev.usage.cache_write_1h_tokens;
            let cr = ev.usage.cache_read_tokens;
            let req_tokens = ev.usage.uncached_input_tokens + ev.usage.output_tokens + cw + cr;

            total_reqs += 1;
            total_in += ev.usage.uncached_input_tokens;
            total_out += ev.usage.output_tokens;
            total_cache_write += cw;
            total_cache_read += cr;
            total_cost_nano += ev.cost.total_nano_cny;
            dur_sum_ms += ev.metrics.total_duration_ms;

            if local_date == today_date {
                today_reqs += 1;
                today_in += ev.usage.uncached_input_tokens;
                today_out += ev.usage.output_tokens;
                today_cache_write += cw;
                today_cache_read += cr;
                today_cost_nano += ev.cost.total_nano_cny;
            }
            if ts >= rpm_cutoff {
                rpm_count += 1;
                tpm_tokens += req_tokens;
            }
            if ts >= start_cutoff {
                let d_entry = daily_map
                    .entry(local_date.format("%Y-%m-%d").to_string())
                    .or_default();
                d_entry.requests += 1;
                d_entry.tokens += req_tokens;
                d_entry.cost_nano += ev.cost.total_nano_cny;

                let m_entry = model_map.entry(ev.model.clone()).or_default();
                m_entry.requests += 1;
                m_entry.input_tokens += ev.usage.uncached_input_tokens;
                m_entry.output_tokens += ev.usage.output_tokens;
                m_entry.cache_creation_tokens += cw;
                m_entry.cache_read_tokens += cr;
                m_entry.cost_nano += ev.cost.total_nano_cny;
            }
        }
    }

    let today_cost = nano_to_f64_cny(today_cost_nano);
    let total_cost = nano_to_f64_cny(total_cost_nano);
    let avg_duration_ms = dur_sum_ms.checked_div(total_reqs).unwrap_or(0);
    let usage_data = json!({
        "today": {
            "requests": today_reqs,
            "input_tokens": today_in,
            "output_tokens": today_out,
            "cache_creation_tokens": today_cache_write,
            "cache_read_tokens": today_cache_read,
            "total_tokens": today_in + today_out + today_cache_write + today_cache_read,
            "cost": today_cost,
            "actual_cost": today_cost,
        },
        "total": {
            "requests": total_reqs,
            "input_tokens": total_in,
            "output_tokens": total_out,
            "cache_creation_tokens": total_cache_write,
            "cache_read_tokens": total_cache_read,
            "total_tokens": total_in + total_out + total_cache_write + total_cache_read,
            "cost": total_cost,
            "actual_cost": total_cost,
        },
        "average_duration_ms": avg_duration_ms,
        "rpm": rpm_count,
        "tpm": tpm_tokens,
    });
    let daily_usage: Vec<Value> = daily_map
        .into_iter()
        .map(|(date, agg)| {
            let cost = nano_to_f64_cny(agg.cost_nano);
            json!({
                "date": date,
                "requests": agg.requests,
                "tokens": agg.tokens,
                "cost": cost,
                "actual_cost": cost,
            })
        })
        .collect();
    let model_stats: Vec<Value> = model_map
        .into_iter()
        .map(|(model, agg)| {
            let cost = nano_to_f64_cny(agg.cost_nano);
            json!({
                "model": model,
                "requests": agg.requests,
                "input_tokens": agg.input_tokens,
                "output_tokens": agg.output_tokens,
                "cache_creation_tokens": agg.cache_creation_tokens,
                "cache_read_tokens": agg.cache_read_tokens,
                "cost": cost,
                "actual_cost": cost,
            })
        })
        .collect();

    let mut out = serde_json::Map::new();
    out.insert(
        "mode".to_string(),
        json!(if ctx.is_quota_limited {
            "quota_limited"
        } else {
            "unrestricted"
        }),
    );
    out.insert("isValid".to_string(), json!(ctx.is_valid));
    out.insert("status".to_string(), json!(ctx.status));
    out.insert("planName".to_string(), json!(ctx.plan_name));
    out.insert("remaining".to_string(), json!(ctx.remaining_cny));
    out.insert("balance".to_string(), json!(ctx.tenant_balance_cny));
    out.insert("unit".to_string(), json!("CNY"));
    out.insert("currency".to_string(), json!("CNY"));
    if let Some(limit) = ctx.quota_cny {
        out.insert(
            "quota".to_string(),
            json!({
                "limit": limit,
                "used": ctx.spent_cny,
                "remaining": ctx.remaining_cny,
                "unit": "CNY",
            }),
        );
    }
    if let Some(exp) = ctx.expires_at {
        out.insert("expires_at".to_string(), json!(exp.to_rfc3339()));
    }
    if let Some(days_left) = ctx.days_until_expiry {
        out.insert("days_until_expiry".to_string(), json!(days_left));
    }
    out.insert("usage".to_string(), usage_data);
    if !daily_usage.is_empty() {
        out.insert("daily_usage".to_string(), json!(daily_usage));
    }
    if !model_stats.is_empty() {
        out.insert("model_stats".to_string(), json!(model_stats));
    }
    Json(Value::Object(out)).into_response()
}

async fn handle_api_key_sub2api_billing(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve_api_key_balance_context(&state, &headers, &query).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let mut out = serde_json::Map::new();
    out.insert("object".to_string(), json!("sub2api.key_billing"));
    out.insert("schema_version".to_string(), json!(1));
    out.insert("billing_scope".to_string(), json!("token"));
    out.insert("group_rate_multiplier".to_string(), json!(ctx.group_rate_multiplier));
    if let Some(um) = ctx.user_rate_multiplier {
        out.insert("user_rate_multiplier".to_string(), json!(um));
    }
    out.insert(
        "resolved_rate_multiplier".to_string(),
        json!(ctx.resolved_rate_multiplier),
    );
    out.insert("peak_rate_enabled".to_string(), json!(false));
    out.insert(
        "effective_rate_multiplier".to_string(),
        json!(ctx.effective_rate_multiplier),
    );
    out.insert("observed_at".to_string(), json!(Utc::now().to_rfc3339()));

    let mut resp = Json(Value::Object(out)).into_response();
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    resp
}

async fn handle_dashboard_billing_subscription(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve_api_key_balance_context(&state, &headers, &query).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    Json(json!({
        "object": "billing_subscription",
        "has_payment_method": true,
        "soft_limit_usd": ctx.total_limit_cny,
        "hard_limit_usd": ctx.total_limit_cny,
        "system_hard_limit_usd": ctx.total_limit_cny,
        "access_until": ctx.expires_at.map(|d| d.timestamp()).unwrap_or(0),
        "remaining": ctx.remaining_cny,
        "balance": ctx.tenant_balance_cny,
        "unit": "CNY",
    }))
    .into_response()
}

async fn handle_dashboard_billing_usage(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve_api_key_balance_context(&state, &headers, &query).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    Json(json!({
        "object": "list",
        "total_usage": round_cny(ctx.spent_cny * 100.0),
        "unit": "CNY",
    }))
    .into_response()
}

async fn handle_api_key_user_balance(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve_api_key_balance_context(&state, &headers, &query).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    Json(json!({
        "code": 0,
        "data": {
            "used": ctx.spent_cny,
            "total": ctx.total_limit_cny,
            "balance": ctx.remaining_cny,
            "remaining": ctx.remaining_cny,
            "wallet_balance": ctx.tenant_balance_cny,
            "unit": "CNY",
        }
    }))
    .into_response()
}

fn select_aux_candidates(
    guard: &crate::state::LocalRuntimeRecords,
    key_snap: &ApiKeySnapshot,
    proto: Protocol,
    model: Option<&str>,
) -> Vec<AccountAdminRecord> {
    let is_self_routing = key_snap.allow_self_accounts
        && (key_snap.routing_mode == "self_only" || key_snap.routing_mode == "self_first");
    let group_id = key_snap.group_id.to_string();
    let group = guard.groups.iter().find(|group| group.id == group_id && group.enabled
        && (guard.tenants.get(&key_snap.tenant_id).is_some_and(|tenant| user_can_access_group(tenant, group))));
    let mut self_cands = Vec::new();
    let mut group_cands = Vec::new();

    for acc in guard.accounts.values() {
        if !acc.enabled || acc.auth_error.is_some() || !acc.runtime.endpoint.enabled_protocols.contains(&proto) {
            continue;
        }
        if let Some(m) = model
            && !crate::state::account_supports_model(acc, m)
        {
            continue;
        }
        if acc.owner_tenant_id.is_some() {
            if is_self_routing
                && acc.usable_by_tenant(key_snap.tenant_id)
                && model.is_none_or(|model| !acc.fingerprint_paused(acc.upstream_model_for_group(None, model, false)))
                && (key_snap.self_account_ids.is_empty()
                    || key_snap.self_account_ids.iter().any(|id| id == &acc.id))
            {
                self_cands.push(acc.clone());
            }
            continue;
        }
        if key_snap.routing_mode != "self_only"
            && group.is_some_and(|group| {
                (acc.group_id == group.id || acc.group_ids.contains(&group.id))
                    && model.is_none_or(|model| !acc.fingerprint_paused(acc.upstream_model_for_group(Some(group), model, false)))
            })
        {
            group_cands.push(acc.clone());
        }
    }

    self_cands.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| b.weight.cmp(&a.weight)));
    group_cands.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| b.weight.cmp(&a.weight)));
    if key_snap.routing_mode == "self_only" && key_snap.allow_self_accounts {
        self_cands
    } else if is_self_routing {
        self_cands.extend(group_cands);
        self_cands
    } else {
        group_cands
    }
}

async fn handle_anthropic_count_tokens(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap =
        match authenticate_ingress(&state, &headers, Protocol::AnthropicMessages).await {
            Ok(k) => k,
            Err(resp) => return resp,
        };
    if let Err(error) = state.check_inference_rate_limit(&key_snap).await {
        return error_to_http_response(&error, Protocol::AnthropicMessages);
    }
    let req_model = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "claude-sonnet-4-5".to_string());
    if let Err(error) = check_key_policies(&key_snap, &req_model) {
        return error_to_http_response(&error, Protocol::AnthropicMessages);
    }

    let candidates = {
        let guard = state.records.read().await;
        select_aux_candidates(
            &guard,
            &key_snap,
            Protocol::AnthropicMessages,
            Some(&req_model),
        )
    };

    for acc in candidates.into_iter().take(2) {
        if let Ok(client) = acc.upstream_runtime().client(&state.clients).await {
            let base = acc.runtime.endpoint.base_url.trim_end_matches('/');
            let url = format!("{base}/v1/messages/count_tokens");
            let auth = state
                .creds
                .resolve_auth_headers(&acc.id, Protocol::AnthropicMessages, false)
                .await
                .unwrap_or_default();
            let mut rb = client
                .post(&url)
                .header("Content-Type", "application/json")
                .header("anthropic-version", "2023-06-01")
                .body(body.clone())
                .timeout(std::time::Duration::from_secs(15));
            for (k, v) in auth {
                rb = rb.header(k, v);
            }
            if let Ok(resp) = rb.send().await
                && resp.status().is_success()
                && let Ok(val) = resp.json::<Value>().await
            {
                return Json(val).into_response();
            }
        }
    }

    Json(json!({ "input_tokens": estimate_tokens_from_json(&body) })).into_response()
}

async fn handle_responses_input_tokens(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap =
        match authenticate_ingress(&state, &headers, Protocol::OpenAiResponses).await {
            Ok(k) => k,
            Err(resp) => return resp,
        };
    if let Err(error) = state.check_inference_rate_limit(&key_snap).await {
        return error_to_http_response(&error, Protocol::OpenAiResponses);
    }
    let (_headers, body) = match crate::request_encoding::decode_responses(headers, body).await {
        Ok(decoded) => decoded,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiResponses),
    };
    let req_model = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "gpt-4o".to_string());
    if let Err(error) = check_key_policies(&key_snap, &req_model) {
        return error_to_http_response(&error, Protocol::OpenAiResponses);
    }

    let candidates = {
        let guard = state.records.read().await;
        select_aux_candidates(
            &guard,
            &key_snap,
            Protocol::OpenAiResponses,
            Some(&req_model),
        )
    };

    for acc in candidates.into_iter().take(2) {
        if let Ok(client) = acc.upstream_runtime().client(&state.clients).await {
            let responses_url =
                acc.runtime
                    .endpoint
                    .resolve_url(Protocol::OpenAiResponses, Some(&req_model), false);
            let url = format!("{}/input_tokens", responses_url.trim_end_matches('/'));
            let auth = state
                .creds
                .resolve_auth_headers(&acc.id, Protocol::OpenAiResponses, false)
                .await
                .unwrap_or_default();
            let mut rb = client
                .post(&url)
                .header("Content-Type", "application/json")
                .body(body.clone())
                .timeout(std::time::Duration::from_secs(15));
            if is_codex_backend_url(&url) {
                rb = rb
                    .header("User-Agent", current_codex_user_agent())
                    .header("Originator", CODEX_ORIGINATOR)
                    .header("Version", current_codex_client_version());
            }
            for (k, v) in auth {
                rb = rb.header(k, v);
            }
            if let Ok(resp) = rb.send().await
                && resp.status().is_success()
                && let Ok(val) = resp.json::<Value>().await
            {
                return Json(val).into_response();
            }
        }
    }

    Json(json!({
        "object": "response.input_tokens",
        "input_tokens": estimate_tokens_from_json(&body),
    }))
    .into_response()
}

async fn handle_get_response_by_id(
    State(state): State<AppState>,
    Path(response_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let not_found = || error_to_http_response(
        &CanonicalError::new(ErrorKind::BadRequest, 404, "未找到该响应"),
        Protocol::OpenAiResponses,
    );
    let key_snap =
        match authenticate_ingress(&state, &headers, Protocol::OpenAiResponses).await {
            Ok(k) => k,
            Err(resp) => return resp,
        };
    if let Err(error) = state.check_inference_rate_limit(&key_snap).await {
        return error_to_http_response(&error, Protocol::OpenAiResponses);
    }
    if response_id.is_empty() || response_id.len() > 256
        || !response_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return not_found();
    }
    let destination = crate::pipeline::response_destination(&state, &key_snap, &response_id).await;
    let Some((group_id, account_id)) = destination.as_deref().and_then(crate::pipeline::parse_response_destination) else {
        return not_found();
    };
    let group = group_id.to_string();
    let account = {
        let guard = state.records.read().await;
        guard.accounts.get(account_id).filter(|account| {
            account.enabled && account.runtime.endpoint.enabled_protocols.contains(&Protocol::OpenAiResponses)
                && if account.owner_tenant_id.is_some() {
                    key_snap.allow_self_accounts && matches!(key_snap.routing_mode.as_str(), "self_first" | "self_only")
                        && account.usable_by_tenant(key_snap.tenant_id)
                        && (key_snap.self_account_ids.is_empty() || key_snap.self_account_ids.contains(&account.id))
                } else {
                    key_snap.routing_mode != "self_only"
                        && (key_snap.routing_mode == "auto_best_value" || key_snap.group_id == group_id)
                        && (account.group_id == group || account.group_ids.contains(&group))
                        && guard.groups.iter().find(|g| g.id == group && g.enabled).zip(guard.tenants.get(&key_snap.tenant_id))
                            .is_some_and(|(group, tenant)| crate::state::user_can_access_group(tenant, group))
                }
        }).cloned()
    };
    let Some(acc) = account else { return not_found(); };

    if let Ok(client) = acc.upstream_runtime().client(&state.clients).await {
            let responses_url =
                acc.runtime
                    .endpoint
                    .resolve_url(Protocol::OpenAiResponses, None, false);
            let Ok(mut url) = reqwest::Url::parse(&responses_url) else { return not_found(); };
            let Ok(mut path) = url.path_segments_mut() else { return not_found(); };
            path.pop_if_empty().push(&response_id);
            drop(path);
            let auth = state
                .creds
                .resolve_auth_headers(&acc.id, Protocol::OpenAiResponses, false)
                .await
                .unwrap_or_default();
            let mut rb = client
                .get(url.clone())
                .timeout(std::time::Duration::from_secs(15));
            if is_codex_backend_url(url.as_str()) {
                rb = rb
                    .header("User-Agent", current_codex_user_agent())
                    .header("Originator", CODEX_ORIGINATOR)
                    .header("Version", current_codex_client_version());
            }
            for (k, v) in auth {
                rb = rb.header(k, v);
            }
            if let Ok(resp) = rb.send().await
                && resp.status().is_success()
                && let Ok(val) = resp.json::<Value>().await
            {
                return Json(val).into_response();
            }
    }

    not_found()
}

/// Upstream `/embeddings` path for a base URL that may already carry a version segment.
pub fn embeddings_upstream_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    let versioned = ["/v1", "/v1beta", "/openai", "/compatible-mode/v1"]
        .iter()
        .any(|suffix| base.ends_with(suffix));
    if versioned {
        format!("{base}/embeddings")
    } else {
        format!("{base}/v1/embeddings")
    }
}

/// OpenAI-compatible embeddings: one JSON round trip, no streaming, no IR transcoding.
/// Routing mirrors chat turns (group + model + health + priority), but the body is
/// forwarded as-is apart from the account's model mapping.
async fn handle_openai_embeddings(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiChat).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    if let Err(error) = state.check_inference_rate_limit(&key_snap).await {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let _key_concurrency = crate::pipeline::KeyConcurrencyGuard::acquire(&state, key_snap.api_key_id);
    let client_ip = extract_client_ip(&headers, peer);
    let model = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "text-embedding-3-small".to_string());

    if let Err(error) = check_key_policies(&key_snap, &model) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    if let Err(error) = state.require_platform_group(key_snap.tenant_id, key_snap.group_id).await {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let route_now = std::time::Instant::now();
    let group_id = key_snap.group_id.to_string();
    let group = state.router.group(&group_id);
    if group.as_ref().is_some_and(|group| {
        !group.enabled || !group.supports_model(&model)
            || !group.allows_endpoint(&model, refract_ir::EndpointKind::Embeddings)
    }) {
        return error_to_http_response(
            &CanonicalError::new(
                ErrorKind::ModelNotFound,
                404,
                format!("分组未为模型「{model}」开放 embeddings 端点"),
            ),
            Protocol::OpenAiChat,
        );
    }
    let catalog = state.cache.pricing_snapshot().await;
    let billing_model = match crate::state::group_billing_model(&catalog, group.as_ref(), &group_id, &model) {
        Ok(model) => model,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let is_free = key_snap.group_multiplier_bps == 0 || key_snap.user_multiplier_bps == 0
        || catalog.resolve_user_rule(billing_model, Some(&group_id))
            .is_ok_and(|rule| crate::pipeline::is_explicit_zero_price(&rule.mode));
    if !is_free && (key_snap.balance_nano_cny <= 0
        || key_snap.quota_nano_cny.is_some_and(|quota| key_snap.spent_nano_cny >= quota))
    {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::InsufficientBalance, 402, "余额不足或 API 密钥额度已用尽"),
            Protocol::OpenAiChat,
        );
    }
    let target = group.as_ref().and_then(|group| group.mapped_model(&model));
    let mut candidates = {
        let guard = state.records.read().await;
        guard.accounts.values()
            .filter(|account| account.enabled
                && account.owner_tenant_id.is_none()
                && (account.group_id == group_id || account.group_ids.contains(&group_id))
                && account_routes_embeddings(account)
                && crate::state::account_supports_group_model(account, &model, target))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut cooling_primary_priority = None;
    candidates.retain(|acc| {
        let mapped_model = resolve_group_channel_mapping(acc, &model, target).or(target).unwrap_or(&model);
        state.router.get_account(&acc.id).is_none_or(|slot| {
            let cooling = matches!(&slot.health,
                refract_router::AccountHealth::Cooldown { until, .. } if *until > route_now);
            if cooling && acc.role == AccountRole::Primary
                && !acc.fingerprint_paused(mapped_model) && !acc.model_protocol_rejected(mapped_model, EMBEDDINGS_PROTOCOL)
            {
                cooling_primary_priority = Some(cooling_primary_priority.map_or(acc.priority, |priority: u32| priority.min(acc.priority)));
            }
            !cooling && !matches!(slot.health, refract_router::AccountHealth::Disabled { .. })
        })
    });
    candidates.sort_by_key(|a| a.priority);

    let req_id = Uuid::now_v7();
    let started = std::time::Instant::now();
    let mut last_failure = None;
    let mut primary_failed = false;
    for acc in candidates.into_iter().take(4) {
        let monthly = state.records.read().await.subscription_cost_plans.contains_key(&acc.id);
        let a6_receipt = crate::a6_reconciliation::receipt_hook(&state, Some(&acc), req_id, monthly);
        let mapped_model = resolve_group_channel_mapping(&acc, &model, target)
            .or(target)
            .unwrap_or(&model);
        if acc.fingerprint_paused(mapped_model) || acc.model_protocol_rejected(mapped_model, EMBEDDINGS_PROTOCOL) {
            continue;
        }
        let runtime = acc.upstream_runtime();
        let Ok(client) = runtime.client(&state.clients).await else {
            primary_failed |= acc.role == AccountRole::Primary;
            continue;
        };
        let url = embeddings_upstream_url(&acc.runtime.endpoint.base_url);
        if url.is_empty() {
            primary_failed |= acc.role == AccountRole::Primary;
            continue;
        }
        let auth = state
            .creds
            .resolve_auth_headers(&acc.id, Protocol::OpenAiChat, false)
            .await
            .unwrap_or_default();
        let upstream_body = if mapped_model == model {
            body.clone()
        } else {
            match serde_json::from_slice::<Value>(&body) {
                Ok(mut value) => {
                    if let Some(object) = value.as_object_mut() {
                        object.insert("model".to_string(), Value::String(mapped_model.to_owned()));
                    }
                    Bytes::from(value.to_string())
                }
                Err(_) => body.clone(),
            }
        };
        let mut rb = client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(upstream_body)
            .timeout(std::time::Duration::from_secs(30));
        for (k, v) in auth {
            rb = rb.header(k, v);
        }
        let observation = state.observe_model_protocol(&runtime, mapped_model, EMBEDDINGS_PROTOCOL, None).await;
        let Ok(resp) = rb.send().await else {
            primary_failed |= acc.role == AccountRole::Primary;
            continue;
        };
        if let Some(hook) = &a6_receipt {
            hook.observe(&resp).await;
        }
        let status = resp.status();
        let retry_after = (status == StatusCode::TOO_MANY_REQUESTS).then(|| resp.headers().clone());
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let retry_after_ms = retry_after.as_ref().and_then(|headers| {
                refract_upstream::driver::compute_rate_limit_retry_after_ms(headers, &text, None)
            });
            let error = refract_upstream::map_http_error(status.as_u16(), &text, retry_after_ms);
            if let Some(observation) = observation {
                observation.finish(&state, Err(&error)).await;
            }
            if !crate::pipeline::is_final_caller_error(&error) && (
                crate::state::is_explicit_endpoint_rejection(&error)
                    || crate::pipeline::upstream_model_unsupported(&error)
                    || crate::pipeline::should_fail_over(&error)
            ) {
                primary_failed |= acc.role == AccountRole::Primary && crate::pipeline::is_compensable_channel_failure(&error);
                last_failure = Some(error);
                continue;
            }
            return error_to_http_response(&crate::pipeline::upstream_client_error(&error), Protocol::OpenAiChat);
        }
        if let Ok(val) = serde_json::from_str::<Value>(&text) {
            let has_embedding = val.pointer("/data/0/embedding").and_then(Value::as_array).is_some_and(|values| !values.is_empty());
            if has_embedding && let Some(observation) = observation {
                observation.finish(&state, Ok(())).await;
            }
            let reported_prompt_tokens = val
                .pointer("/usage/prompt_tokens")
                .or_else(|| val.pointer("/usage/total_tokens"))
                .or_else(|| val.pointer("/usage/input_tokens"))
                .and_then(Value::as_u64);
            let prompt_tokens = reported_prompt_tokens.unwrap_or_else(|| estimate_tokens_from_json(&body));
            let mut usage = refract_ir::NormalizedUsage {
                uncached_input_tokens: prompt_tokens,
                ..Default::default()
            };
            let cost = catalog
                .calculate_cost_for_group_with_search(
                    billing_model,
                    &usage,
                    Some(&key_snap.group_id.to_string()),
                    None,
                    key_snap.group_multiplier_bps,
                    key_snap.user_multiplier_bps,
                )
                .unwrap_or_default();
            let profit_nano_cny = if a6_receipt.is_some() { cost.total_nano_cny } else { 0 };
            let reported_cache = val.pointer("/usage/prompt_tokens_details/cached_tokens")
                .or_else(|| val.pointer("/usage/input_tokens_details/cached_tokens"))
                .or_else(|| val.pointer("/usage/prompt_cache_hit_tokens"))
                .and_then(Value::as_u64);
            let measured_cache = reported_prompt_tokens.zip(reported_cache).filter(|(total, cached)| cached <= total);
            if let Some((total, cached)) = measured_cache {
                usage.uncached_input_tokens = total - cached;
                usage.cache_read_tokens = cached;
            }
            let require_low_cache = acc.role == AccountRole::Primary;
            let switched = primary_failed || cooling_primary_priority.is_some_and(|priority| priority < acc.priority);
            state
                .enqueue_charge(RequestChargeEvent {
                    request_id: req_id,
                    tenant_id: key_snap.tenant_id,
                    api_key_id: key_snap.api_key_id,
                    api_key_name: key_snap.api_key_name.clone(),
                    group_id: key_snap.group_id,
                    account_id: Uuid::parse_str(&acc.id).ok(),
                    model: model.clone(),
                    ingress_protocol: Protocol::OpenAiChat,
                    upstream_protocol: Protocol::OpenAiChat,
                    execution_path: ExecutionPath::FastPath,
                    status_code: 200,
                    usage,
                    metrics: refract_ir::RequestMetrics {
                        ttft_ms: Some(started.elapsed().as_millis() as u64),
                        total_duration_ms: started.elapsed().as_millis() as u64,
                    },
                    cost,
                    upstream_cost_nano_cny: 0,
                    a6_cost_pending: a6_receipt.is_some(),
                    failover_compensated: false,
                    compensated_cost_nano_cny: 0,
                    profit_nano_cny,
                    error_kind: None,
                    request_mode: Some("embeddings".to_string()),
                    reasoning_effort: None,
                    upstream_status_code: None,
                    upstream_error_message: None,
                    upstream_error_detail: None,
                    is_self_account: false,
                    client_ip: Some(client_ip),
                }.with_failover_compensation(has_embedding && switched && (!require_low_cache || measured_cache.is_some()),
                    require_low_cache))
                .await;
            return Json(val).into_response();
        }
        primary_failed |= acc.role == AccountRole::Primary;
        last_failure = Some(CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, "Embedding 上游返回不可解析的响应"));
    }

    if let Some(error) = last_failure {
        return error_to_http_response(&crate::pipeline::upstream_client_error(&error), Protocol::OpenAiChat);
    }

    // Distinguish "no channel at all" from "no channel carries this model" and
    // "the channel does not speak the OpenAI-compatible path", so an operator can
    // fix the right knob instead of guessing at a generic 503.
    let group_slug = group.as_ref().map_or(group_id.as_str(), |group| group.slug.as_str());
    let (total, model_hits, protocol_ready) = {
        let guard = state.records.read().await;
        let mut total = 0usize;
        let mut model_hits = 0usize;
        let mut protocol_ready = 0usize;
        for account in guard.accounts.values().filter(|account| {
            account.enabled
                && account.owner_tenant_id.is_none()
                && (account.group_id == group_id || account.group_ids.contains(&group_id))
        }) {
            total += 1;
            if crate::state::account_supports_group_model(account, &model, target) {
                model_hits += 1;
                protocol_ready += usize::from(account_routes_embeddings(account));
            }
        }
        (total, model_hits, protocol_ready)
    };
    let message = if total == 0 {
        format!("分组「{group_slug}」下没有启用的渠道，无法处理 embeddings 请求")
    } else if model_hits == 0 {
        format!(
            "分组「{group_slug}」内没有渠道声明模型「{model}」，请在渠道模型列表或模型映射中加入它"
        )
    } else if protocol_ready == 0 {
        format!(
            "分组「{group_slug}」中服务模型「{model}」的渠道未启用 open_ai_chat，embeddings 走 OpenAI 兼容路径"
        )
    } else {
        format!(
            "暂无可用 Embedding 渠道处理模型 \"{model}\"（渠道 {total} 个，模型命中 {model_hits}，协议就绪 {protocol_ready}）"
        )
    };
    error_to_http_response(
        &CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, message),
        Protocol::OpenAiChat,
    )
}

async fn handle_gemini_model_detail(
    State(state): State<AppState>,
    Path(model_action): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let id = model_action
        .split(':')
        .next()
        .unwrap_or(model_action.as_str())
        .trim()
        .to_string();
    let query_key = query.get("key").or_else(|| query.get("api_key")).map(|key| key.trim());
    let methods = match discover_models(&state, &headers, query_key, Protocol::GeminiGenAi, Some(&id)).await {
        Ok(models) => models.get(&id).map_or(&[][..], |entry| gemini_model_methods(&id, entry)),
        Err(response) => return response,
    };
    if methods.is_empty() {
        return model_not_visible(&id, Protocol::GeminiGenAi);
    }
    Json(json!({
        "name": format!("models/{id}"),
        "version": "001",
        "displayName": id,
        "supportedGenerationMethods": methods,
    }))
    .into_response()
}

fn gemini_model_methods(id: &str, entry: &ModelEntry) -> &'static [&'static str] {
    if entry.protocols.iter().any(|protocol| protocol.protocol == Protocol::GeminiGenAi.id())
        || (entry.protocols.is_empty() && !matches!(entry.category, Some("embedding" | "image")) && id.starts_with("gemini-"))
    {
        &["generateContent", "streamGenerateContent", "countTokens"]
    } else if entry.protocols.iter().any(|protocol| protocol.protocol == Protocol::GeminiImage.id()) {
        &["generateContent"]
    } else {
        &[]
    }
}

async fn enqueue_async_image_task_inner(
    state: AppState,
    key_snap: refract_store::ApiKeySnapshot,
    request: ImageRequest,
    kind: &str,
    client_ip: String,
) -> AsyncImageTaskRecord {
    let model = request.model.clone();
    let task_id = format!("imgtask_{}", Uuid::now_v7().simple());
    let rec = AsyncImageTaskRecord {
        id: task_id.clone(),
        tenant_id: key_snap.tenant_id,
        api_key_id: key_snap.api_key_id,
        group_id: key_snap.group_id.to_string(),
        kind: kind.to_string(),
        status: "queued".to_string(),
        model,
        created_at: Utc::now(),
        started_at: None,
        completed_at: None,
        result: None,
        error: None,
    };
    {
        let mut guard = state.async_image_tasks.write().await;
        guard.insert(task_id.clone(), rec.clone());
    }
    let state_bg = state.clone();
    let tid = task_id.clone();
    tokio::spawn(async move {
        {
            let mut guard = state_bg.async_image_tasks.write().await;
            if let Some(t) = guard.get_mut(&tid) {
                t.status = "in_progress".to_string();
                t.started_at = Some(Utc::now());
            }
        }
        let outcome = execute_prepared_image_with_ip(
            state_bg.clone(),
            key_snap,
            Protocol::OpenAiImage,
            request,
            Some(client_ip),
        )
        .await;
        let mut guard = state_bg.async_image_tasks.write().await;
        if let Some(t) = guard.get_mut(&tid) {
            t.completed_at = Some(Utc::now());
            match outcome {
                Ok((bytes, _)) => {
                    t.status = "completed".to_string();
                    t.result = serde_json::from_slice::<Value>(&bytes).ok().or_else(|| {
                        Some(json!({ "raw": String::from_utf8_lossy(&bytes).to_string() }))
                    });
                }
                Err(e) => {
                    t.status = "failed".to_string();
                    t.error = Some(json!({
                        "code": e.upstream_code.unwrap_or_else(|| format!("{:?}", e.kind)),
                        "message": e.message,
                        "http_status": e.http_status,
                    }));
                }
            }
        }
    });
    rec
}

async fn handle_image_async(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiImage).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let client_ip = extract_client_ip(&headers, peer);
    let edit = uri.path().ends_with("/edits/async");
    let kind = if edit { "edit" } else { "generation" };
    let content_type = headers.get(CONTENT_TYPE).and_then(|header| header.to_str().ok());
    let request = match ImageRequest::parse(body, content_type, edit).await {
        Ok(request) => request,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiImage),
    };
    let request = request.with_session(extract_sticky_key(&headers));
    let rec = enqueue_async_image_task_inner(state, key_snap, request, kind, client_ip).await;
    (StatusCode::ACCEPTED, Json(rec)).into_response()
}

async fn handle_get_image_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiImage).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let guard = state.async_image_tasks.read().await;
    let Some(task) = guard.get(&task_id) else {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::BadRequest, 404, "未找到生图异步任务"),
            Protocol::OpenAiImage,
        );
    };
    if task.tenant_id != key_snap.tenant_id {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权访问该生图任务"),
            Protocol::OpenAiImage,
        );
    }
    Json(task).into_response()
}

#[derive(Deserialize)]
struct CreateImageBatchReq {
    requests: Vec<Value>,
    #[serde(default)]
    metadata: Option<Value>,
}

async fn handle_create_image_batch(
    State(state): State<AppState>,
    OptionalPeerIp(peer): OptionalPeerIp,
    headers: HeaderMap,
    Json(req): Json<CreateImageBatchReq>,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiImage).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    if req.requests.is_empty() || req.requests.len() > 50 {
        return error_to_http_response(
            &CanonicalError::bad_request("批量生图 requests 数量必须在 1~50 之间"),
            Protocol::OpenAiImage,
        );
    }
    let client_ip = extract_client_ip(&headers, peer);
    let batch_id = format!("imgbatch_{}", Uuid::now_v7().simple());
    let session = extract_sticky_key(&headers);
    let total = req.requests.len();
    let mut item_states = Vec::with_capacity(total);
    let mut work_items = Vec::with_capacity(total);

    for (idx, payload) in req.requests.into_iter().enumerate() {
        let task_id = format!("imgtask_{}", Uuid::now_v7().simple());
        let item_bytes = Bytes::from(serde_json::to_vec(&payload).unwrap_or_default());
        item_states.push(ImageBatchItemState {
            index: idx,
            task_id: task_id.clone(),
            status: "queued".to_string(),
            result: None,
            error: None,
        });
        work_items.push((idx, task_id, item_bytes));
    }

    let batch = ImageBatchRecord {
        id: batch_id.clone(),
        tenant_id: key_snap.tenant_id,
        api_key_id: key_snap.api_key_id,
        status: "in_progress".to_string(),
        total,
        completed: 0,
        failed: 0,
        created_at: Utc::now(),
        completed_at: None,
        metadata: req.metadata,
        items: item_states,
    };
    {
        let mut guard = state.image_batches.write().await;
        guard.insert(batch_id.clone(), batch.clone());
    }

    let state_bg = state.clone();
    let bid = batch_id.clone();
    tokio::spawn(async move {
        let sem = Arc::new(tokio::sync::Semaphore::new(4));
        let mut handles = Vec::with_capacity(work_items.len());
        for (idx, _tid, body_bytes) in work_items {
            let permit = sem.clone().acquire_owned().await;
            let st = state_bg.clone();
            let ks = key_snap.clone();
            let ip = client_ip.clone();
            let session = session.clone();
            let bid_c = bid.clone();
            handles.push(tokio::spawn(async move {
                let _permit = permit;
                {
                    let mut g = st.image_batches.write().await;
                    if let Some(b) = g.get_mut(&bid_c)
                        && let Some(item) = b.items.get_mut(idx)
                    {
                        item.status = "in_progress".to_string();
                    }
                }
                let res = match ImageRequest::parse(body_bytes, None, false).await {
                    Ok(request) => execute_prepared_image_with_ip(
                        st.clone(), ks, Protocol::OpenAiImage, request.with_session(session), Some(ip),
                    ).await,
                    Err(error) => Err(error),
                };
                let mut g = st.image_batches.write().await;
                if let Some(b) = g.get_mut(&bid_c) {
                    if let Some(item) = b.items.get_mut(idx) {
                        match res {
                            Ok((bytes, _)) => {
                                item.status = "completed".to_string();
                                item.result = serde_json::from_slice::<Value>(&bytes).ok();
                                b.completed += 1;
                            }
                            Err(e) => {
                                item.status = "failed".to_string();
                                item.error = Some(json!({
                                    "code": e.upstream_code.unwrap_or_else(|| format!("{:?}", e.kind)),
                                    "message": e.message,
                                }));
                                b.failed += 1;
                            }
                        }
                    }
                    if b.completed + b.failed >= b.total {
                        b.status = if b.failed == b.total {
                            "failed".to_string()
                        } else {
                            "completed".to_string()
                        };
                        b.completed_at = Some(Utc::now());
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.await;
        }
    });

    (StatusCode::ACCEPTED, Json(batch)).into_response()
}

async fn handle_get_image_batch(
    State(state): State<AppState>,
    Path(batch_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let key_snap = match authenticate_ingress(&state, &headers, Protocol::OpenAiImage).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let guard = state.image_batches.read().await;
    let Some(batch) = guard.get(&batch_id) else {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::BadRequest, 404, "未找到批量生图任务"),
            Protocol::OpenAiImage,
        );
    };
    if batch.tenant_id != key_snap.tenant_id {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权访问该批量生图任务"),
            Protocol::OpenAiImage,
        );
    }
    Json(batch).into_response()
}

// ---------- Auth & User Portal Handlers ----------

fn default_remember_me() -> bool {
    true
}

#[derive(Deserialize)]
struct LoginReq {
    identifier: String,
    password: String,
    #[serde(default = "default_remember_me")]
    remember_me: bool,
}

async fn auth_login(State(state): State<AppState>, Json(req): Json<LoginReq>) -> Response {
    match state
        .login_with_password(&req.identifier, &req.password, req.remember_me)
        .await
    {
        Ok((token, user, default_api_key)) => Json(json!({
            "token": token,
            "user": user,
            "default_api_key": default_api_key,
        }))
        .into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct RegisterReq {
    username: String,
    email: Option<String>,
    password: String,
    #[serde(default)]
    aff_code: Option<String>,
    #[serde(default)]
    email_code: Option<String>,
}

async fn auth_register(State(state): State<AppState>, Json(req): Json<RegisterReq>) -> Response {
    match state
        .register_user(
            &req.username,
            req.email,
            &req.password,
            req.aff_code.as_deref(),
            req.email_code.as_deref(),
        )
        .await
    {
        Ok((token, user, default_api_key)) => Json(json!({
            "token": token,
            "user": user,
            "default_api_key": default_api_key,
        }))
        .into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct SendVerifyCodeReq {
    email: String,
}

fn generate_six_digit_code() -> String {
    let nanos = Utc::now().timestamp_subsec_nanos();
    let uuid_part = Uuid::now_v7().as_u128() as u32;
    let num = (nanos ^ uuid_part) % 900_000 + 100_000;
    format!("{num:06}")
}

async fn auth_send_verify_code(
    State(state): State<AppState>,
    Json(req): Json<SendVerifyCodeReq>,
) -> Response {
    let email = req.email.trim().to_string();
    if email.is_empty() || !email.contains('@') {
        return error_to_http_response(
            &CanonicalError::bad_request("请输入有效的邮箱地址"),
            Protocol::OpenAiChat,
        );
    }

    let site = {
        let guard = state.records.read().await;
        if !guard.site_settings.registration_enabled {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Forbidden, 403, "当前站点暂未开放新用户注册"),
                Protocol::OpenAiChat,
            );
        }
        if !guard.site_settings.email_verify_enabled {
            return error_to_http_response(
                &CanonicalError::bad_request("当前站点未开启邮箱验证码校验"),
                Protocol::OpenAiChat,
            );
        }
        if guard.site_settings.email_whitelist_enabled
            && !is_email_domain_allowed(&email, &guard.site_settings.email_allowed_domains)
        {
            return error_to_http_response(
                &CanonicalError::bad_request("该邮箱域名不在允许注册的白名单内"),
                Protocol::OpenAiChat,
            );
        }
        let canon = normalize_email_for_alias_dedup(&email);
        for t in guard.tenants.values() {
            if let Some(cur) = t.email.as_deref()
                && (cur.eq_ignore_ascii_case(&email)
                    || (guard.site_settings.email_alias_dedup_enabled
                        && normalize_email_for_alias_dedup(cur) == canon))
            {
                return error_to_http_response(
                    &CanonicalError::bad_request("该邮箱或同一邮箱别名已被注册"),
                    Protocol::OpenAiChat,
                );
            }
        }
        guard.site_settings.clone()
    };

    let canon_key = normalize_email_for_alias_dedup(&email);
    let now = Utc::now();
    {
        let codes = state.email_verify_codes.read().await;
        if let Some(existing) = codes.get(&canon_key)
            && (now - existing.sent_at).num_seconds() < 60
        {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::RateLimited,
                    429,
                    "发送验证码过于频繁，请 60 秒后再试",
                ),
                Protocol::OpenAiChat,
            );
        }
    }

    let code = generate_six_digit_code();
    let vars = [
        ("site_name", site.site_name.as_str()),
        ("code", code.as_str()),
        ("expires_minutes", "15"),
        ("contact_text", site.contact_text.as_str()),
    ];
    let (subject, html_body) = crate::smtp::render_configured_email(&site.smtp, "register_verify", None, &vars);

    if let Err(err) = crate::smtp::send_smtp_html_email(&site.smtp, &email, &subject, &html_body).await {
        return error_to_http_response(
            &CanonicalError::bad_request(format!("验证码邮件发送失败：{err}")),
            Protocol::OpenAiChat,
        );
    }

    state.email_verify_codes.write().await.insert(
        canon_key,
        EmailVerifyCodeEntry {
            code,
            sent_at: now,
            expires_at: now + chrono::Duration::minutes(15),
            attempts: 0,
        },
    );

    Json(json!({ "ok": true, "cooldown_seconds": 60 })).into_response()
}

#[derive(Deserialize)]
struct ForgotPasswordResetReq {
    email: String,
    email_code: String,
    new_password: String,
}

async fn auth_forgot_password_send_code(
    State(state): State<AppState>,
    Json(req): Json<SendVerifyCodeReq>,
) -> Response {
    let email = req.email.trim().to_string();
    if email.is_empty() || !email.contains('@') {
        return error_to_http_response(
            &CanonicalError::bad_request("请输入有效的邮箱地址"),
            Protocol::OpenAiChat,
        );
    }

    let canon_key = normalize_email_for_alias_dedup(&email);
    let (matched_email, matched_username, site) = {
        let guard = state.records.read().await;
        let found = guard.tenants.values().find(|t| {
            t.active
                && t.email.as_deref().is_some_and(|cur| {
                    cur.eq_ignore_ascii_case(&email)
                        || (guard.site_settings.email_alias_dedup_enabled
                            && normalize_email_for_alias_dedup(cur) == canon_key)
                })
        });
        let Some(t) = found else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到绑定该邮箱的活跃账号"),
                Protocol::OpenAiChat,
            );
        };
        (
            t.email.clone().unwrap_or_else(|| email.clone()),
            t.username.clone(),
            guard.site_settings.clone(),
        )
    };

    if site.smtp.host.trim().is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("站长尚未配置 SMTP 邮件服务，请联系管理员协助重置密码"),
            Protocol::OpenAiChat,
        );
    }

    let now = Utc::now();
    {
        let codes = state.password_reset_codes.read().await;
        if let Some(existing) = codes.get(&canon_key)
            && (now - existing.sent_at).num_seconds() < 60
        {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::RateLimited,
                    429,
                    "发送重置验证码过于频繁，请 60 秒后再试",
                ),
                Protocol::OpenAiChat,
            );
        }
    }

    let code = generate_six_digit_code();
    let vars = [
        ("site_name", site.site_name.as_str()),
        ("username", matched_username.as_str()),
        ("code", code.as_str()),
        ("expires_minutes", "15"),
        ("contact_text", site.contact_text.as_str()),
    ];
    let (subject, html_body) = crate::smtp::render_configured_email(&site.smtp, "password_reset", None, &vars);

    if let Err(err) =
        crate::smtp::send_smtp_html_email(&site.smtp, &matched_email, &subject, &html_body).await
    {
        return error_to_http_response(
            &CanonicalError::bad_request(format!("密码重置邮件发送失败：{err}")),
            Protocol::OpenAiChat,
        );
    }

    state.password_reset_codes.write().await.insert(
        canon_key,
        EmailVerifyCodeEntry {
            code,
            sent_at: now,
            expires_at: now + chrono::Duration::minutes(15),
            attempts: 0,
        },
    );

    Json(json!({ "ok": true, "cooldown_seconds": 60 })).into_response()
}

async fn auth_forgot_password_reset(
    State(state): State<AppState>,
    Json(req): Json<ForgotPasswordResetReq>,
) -> Response {
    let email = req.email.trim().to_string();
    let code_in = req.email_code.trim();
    let new_pw = req.new_password.trim();
    if email.is_empty() || !email.contains('@') {
        return error_to_http_response(
            &CanonicalError::bad_request("请输入有效的邮箱地址"),
            Protocol::OpenAiChat,
        );
    }
    if new_pw.len() < 6 {
        return error_to_http_response(
            &CanonicalError::bad_request("新密码长度至少为 6 位"),
            Protocol::OpenAiChat,
        );
    }
    if code_in.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("请输入邮箱验证码"),
            Protocol::OpenAiChat,
        );
    }

    let canon_key = normalize_email_for_alias_dedup(&email);
    {
        let mut codes = state.password_reset_codes.write().await;
        let Some(entry) = codes.get_mut(&canon_key) else {
            return error_to_http_response(
                &CanonicalError::bad_request("验证码无效或已过期，请重新发送"),
                Protocol::OpenAiChat,
            );
        };
        if Utc::now() > entry.expires_at {
            codes.remove(&canon_key);
            return error_to_http_response(
                &CanonicalError::bad_request("验证码已过期，请重新获取"),
                Protocol::OpenAiChat,
            );
        }
        if entry.attempts >= 5 {
            codes.remove(&canon_key);
            return error_to_http_response(
                &CanonicalError::bad_request("验证码尝试次数过多，请重新获取"),
                Protocol::OpenAiChat,
            );
        }
        if entry.code != code_in {
            entry.attempts += 1;
            return error_to_http_response(
                &CanonicalError::bad_request("验证码错误，请检查后重试"),
                Protocol::OpenAiChat,
            );
        }
        codes.remove(&canon_key);
    }

    let password_hash = match hash_password(new_pw).await {
        Ok(hash) => hash,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let updated = {
        let mut guard = state.records.write().await;
        let alias_dedup = guard.site_settings.email_alias_dedup_enabled;
        let mut target_id = None;
        for (tid, t) in guard.tenants.iter() {
            if t.active
                && t.email.as_deref().is_some_and(|cur| {
                    cur.eq_ignore_ascii_case(&email)
                        || (alias_dedup && normalize_email_for_alias_dedup(cur) == canon_key)
                })
            {
                target_id = Some(*tid);
                break;
            }
        }
        if let Some(tid) = target_id
            && let Some(t) = guard.tenants.get_mut(&tid)
        {
            t.password_hash = password_hash;
            t.session_revision = t.session_revision.saturating_add(1);
            true
        } else {
            false
        }
    };

    if !updated {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到对应账号，无法重置密码"),
            Protocol::OpenAiChat,
        );
    }
    state.persist_site_state().await;
    Json(json!({ "ok": true })).into_response()
}

async fn auth_me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = extract_bearer_or_api_key(&headers) else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "请先登录账号");
        return error_to_http_response(&err, Protocol::OpenAiChat);
    };
    let Some(sess) = state.verify_session(&token).await else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "登录会话已过期，请重新登录");
        return error_to_http_response(&err, Protocol::OpenAiChat);
    };
    let renewed_token = state.maybe_renew_session(&token, &sess);
    let guard = state.records.read().await;
    if let Some(user) = guard.tenants.get(&sess.tenant_id) {
        Json(json!({
            "user": user,
            "renewed_token": renewed_token,
        }))
        .into_response()
    } else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "未找到该用户账号");
        error_to_http_response(&err, Protocol::OpenAiChat)
    }
}

async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_bearer_or_api_key(&headers) {
        state.logout_session(&token).await;
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct StudioCreateJobReq {
    api_key: Option<String>,
    model: String,
    prompt: String,
    #[serde(default = "default_studio_size")]
    size: String,
    #[serde(default = "default_studio_quality")]
    quality: String,
    #[serde(default = "default_studio_n")]
    n: u32,
    complexity: Option<String>,
    output_format: Option<String>,
    background: Option<String>,
    moderation: Option<String>,
    aspect_ratio: Option<String>,
    resolution: Option<String>,
    thinking_level: Option<String>,
    #[serde(default = "default_studio_source")]
    source: String,
    #[serde(default)]
    reference_images: Vec<StudioJobRefImage>,
}

fn default_studio_size() -> String {
    "1024x1024".to_string()
}

fn default_studio_quality() -> String {
    "high".to_string()
}

fn default_studio_n() -> u32 {
    1
}

fn default_studio_source() -> String {
    "studio".to_string()
}

fn purge_expired_studio_jobs(jobs: &mut HashMap<String, StudioJobRecord>) {
    let cutoff = Utc::now() - chrono::Duration::minutes(30);
    jobs.retain(|_, j| j.status == "pending" || j.completed_at.is_none_or(|t| t > cutoff));
}

#[derive(Serialize)]
struct StudioJobView {
    #[serde(flatten)]
    job: StudioJobRecord,
    elapsed_ms: u64,
}

async fn resolve_studio_session_tenant(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Uuid, Response> {
    let Some(token) = extract_bearer_or_api_key(headers) else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少身份凭据，请重新登录");
        return Err(error_to_http_response(&err, Protocol::OpenAiChat));
    };
    if let Some(sess) = state.verify_session(&token).await {
        return Ok(sess.tenant_id);
    }
    if let Ok(snap) = state.authenticate_api_key(&token).await

    {
        return Ok(snap.tenant_id);
    }
    let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "登录状态已失效，请重新登录");
    Err(error_to_http_response(&err, Protocol::OpenAiChat))
}

async fn studio_list_jobs(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tenant_id = match resolve_studio_session_tenant(&state, &headers).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let mut items: Vec<_> = {
        let mut guard = state.records.write().await;
        purge_expired_studio_jobs(&mut guard.studio_jobs);
        let now = Utc::now();
        guard.studio_jobs
            .values()
            .filter(|job| job.tenant_id == tenant_id)
            .map(|job| StudioJobView {
                elapsed_ms: if job.status == "pending" {
                    job.started.map_or_else(
                        || (now - job.created_at).num_milliseconds().max(0) as u64,
                        |started| started.elapsed().as_millis() as u64,
                    )
                } else {
                    job.latency_ms
                },
                job: job.clone(),
            })
            .collect()
    };
    items.sort_by_key(|view| std::cmp::Reverse(view.job.created_at));
    Json(json!({ "items": items })).into_response()
}

async fn studio_ack_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let tenant_id = match resolve_studio_session_tenant(&state, &headers).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let mut guard = state.records.write().await;
    if let Some(job) = guard.studio_jobs.get(&id)
        && job.tenant_id != tenant_id
    {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权确认他人的生图任务"),
            Protocol::OpenAiChat,
        );
    }
    let removed = guard.studio_jobs.remove(&id).is_some();
    Json(json!({ "deleted": id, "removed": removed })).into_response()
}

async fn resolve_studio_key(
    state: &AppState,
    tenant_id: Uuid,
    api_key: Option<&str>,
) -> Result<ApiKeySnapshot, Response> {
    let explicit_raw_key = api_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let key_snap = if let Some(raw_k) = explicit_raw_key {
        match state.authenticate_api_key(&raw_k).await {
            Ok(s) if s.tenant_id == tenant_id => s,
            Ok(_) => {
                return Err(error_to_http_response(
                    &CanonicalError::new(ErrorKind::Forbidden, 403, "无权使用该 API 密钥"),
                    Protocol::OpenAiChat,
                ));
            }
            Err(e) => return Err(error_to_http_response(&e, Protocol::OpenAiChat)),
        }
    } else {
        let fallback_raw = {
            let guard = state.records.read().await;
            guard
                .api_keys
                .values()
                .filter(|k| k.tenant_id == tenant_id && !k.deleted && k.active)
                .max_by_key(|k| k.name == "创作工作台专用 Key")
                .and_then(|k| k.raw_key.clone())
        };
        let Some(raw_k) = fallback_raw else {
            return Err(error_to_http_response(
                &CanonicalError::bad_request("未找到可用的生图 API 密钥，请先授权创建"),
                Protocol::OpenAiChat,
            ));
        };
        match state.authenticate_api_key(&raw_k).await {
            Ok(s) => s,
            Err(e) => return Err(error_to_http_response(&e, Protocol::OpenAiChat)),
        }
    };
    Ok(key_snap)
}

#[derive(Deserialize)]
struct StudioEstimateReq {
    api_key: Option<String>,
    model: String,
    size: String,
    quality: String,
    n: u32,
    reference_image_count: u32,
}

async fn studio_estimate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<StudioEstimateReq>,
) -> Response {
    let tenant_id = match resolve_studio_session_tenant(&state, &headers).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let key = match resolve_studio_key(&state, tenant_id, req.api_key.as_deref()).await {
        Ok(key) => key,
        Err(response) => return response,
    };
    if req.model.trim().is_empty() {
        return error_to_http_response(&CanonicalError::bad_request("请选择图像模型"), Protocol::OpenAiChat);
    }
    let billing = refract_ir::ImageBillingDetail {
        count: req.n.clamp(1, 4),
        size: Some(req.size),
        quality: Some(req.quality),
        reference_image_count: req.reference_image_count,
    };
    match crate::pipeline::estimate_studio_image(&state, &key, req.model.trim(), billing).await {
        Ok(estimate) => Json(estimate).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

async fn studio_create_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<StudioCreateJobReq>,
) -> Response {
    let tenant_id = match resolve_studio_session_tenant(&state, &headers).await {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let model = req.model.trim().to_string();
    let prompt = req.prompt.trim().to_string();
    if model.is_empty() || prompt.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("请选择图像模型并输入提示词"),
            Protocol::OpenAiChat,
        );
    }

    let key_snap = match resolve_studio_key(&state, tenant_id, req.api_key.as_deref()).await {
        Ok(key) => key,
        Err(response) => return response,
    };

    let started = std::time::Instant::now();
    let job_id = Uuid::now_v7().to_string();
    let job = StudioJobRecord {
        id: job_id.clone(),
        tenant_id,
        status: "pending".to_string(),
        model: model.clone(),
        prompt: prompt.clone(),
        revised_prompt: None,
        size: req.size.clone(),
        quality: req.quality.clone(),
        n: req.n.clamp(1, 4),
        complexity: req.complexity.clone(),
        output_format: req.output_format.clone(),
        background: req.background.clone(),
        moderation: req.moderation.clone(),
        aspect_ratio: req.aspect_ratio.clone(),
        resolution: req.resolution.clone(),
        thinking_level: req.thinking_level.clone(),
        source: if req.source == "agent" {
            "agent".to_string()
        } else {
            "studio".to_string()
        },
        key_name: key_snap.api_key_name.clone(),
        reference_images: req.reference_images.clone(),
        images: Vec::new(),
        error: None,
        latency_ms: 0,
        started: Some(started),
        created_at: Utc::now(),
        completed_at: None,
    };

    {
        let mut guard = state.records.write().await;
        purge_expired_studio_jobs(&mut guard.studio_jobs);
        guard.studio_jobs.insert(job_id.clone(), job.clone());
    }

    let mut payload_map = serde_json::Map::new();
    payload_map.insert("model".into(), json!(model));
    payload_map.insert("prompt".into(), json!(prompt));
    payload_map.insert("size".into(), json!(req.size));
    payload_map.insert("quality".into(), json!(req.quality));
    payload_map.insert("n".into(), json!(req.n.clamp(1, 4)));
    payload_map.insert("response_format".into(), json!("b64_json"));
    if let Some(c) = req.complexity.as_deref().filter(|s| *s != "auto") {
        payload_map.insert("complexity".into(), json!(c));
    }
    if let Some(f) = req.output_format.as_deref().filter(|s| !s.is_empty()) {
        payload_map.insert("output_format".into(), json!(f));
    }
    if let Some(b) = req.background.as_deref().filter(|s| *s != "auto") {
        payload_map.insert("background".into(), json!(b));
    }
    if let Some(m) = req.moderation.as_deref().filter(|s| *s != "auto") {
        payload_map.insert("moderation".into(), json!(m));
    }
    let seedream = matches!(model.as_str(), "seedream-5.5-text" | "seedream-5.5-edit");
    if !seedream && let Some(ar) = req.aspect_ratio.as_deref().filter(|s| *s != "auto") {
        payload_map.insert("aspect_ratio".into(), json!(ar));
    }
    if !seedream && let Some(res) = req.resolution.as_deref().filter(|s| !s.is_empty()) {
        payload_map.insert("resolution".into(), json!(res));
    }
    if let Some(tl) = req.thinking_level.as_deref().filter(|s| *s != "auto") {
        payload_map.insert("thinking_level".into(), json!(tl));
    }
    if req.reference_images.len() == 1 {
        payload_map.insert("image".into(), json!(req.reference_images[0].src));
    } else if req.reference_images.len() > 1 {
        let srcs: Vec<&str> = req
            .reference_images
            .iter()
            .map(|r| r.src.as_str())
            .collect();
        payload_map.insert("image".into(), json!(srcs));
    }

    let raw_body = Bytes::from(serde_json::to_vec(&Value::Object(payload_map)).unwrap_or_default());
    let bg_state = state.clone();
    let bg_job_id = job_id.clone();
    let session = extract_sticky_key(&headers);

    tokio::spawn(async move {
        let outcome = match ImageRequest::parse(raw_body, None, false).await {
            Ok(request) => execute_prepared_image_with_ip(
                bg_state.clone(), key_snap, Protocol::OpenAiImage, request.with_session(session), None,
            ).await,
            Err(error) => Err(error),
        };
        let latency_ms = started.elapsed().as_millis() as u64;

        let mut guard = bg_state.records.write().await;
        if let Some(entry) = guard.studio_jobs.get_mut(&bg_job_id) {
            entry.latency_ms = latency_ms;
            entry.completed_at = Some(Utc::now());
            match outcome {
                Ok((body_bytes, _)) => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                    let arr = parsed
                        .get("data")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let mut imgs = Vec::new();
                    let mut rev_prompt = None;
                    for item in &arr {
                        if rev_prompt.is_none() {
                            rev_prompt = item
                                .get("revised_prompt")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                        }
                        if let Some(b64) = item.get("b64_json").and_then(Value::as_str) {
                            if b64.starts_with("data:") {
                                imgs.push(b64.to_string());
                            } else {
                                imgs.push(format!("data:image/png;base64,{b64}"));
                            }
                        } else if let Some(u) = item.get("url").and_then(Value::as_str)
                            && !u.is_empty()
                        {
                            imgs.push(u.to_string());
                        }
                    }
                    if imgs.is_empty() {
                        entry.status = "failed".to_string();
                        entry.error = Some("上游生图返回空结果，请重试".to_string());
                    } else {
                        entry.status = "completed".to_string();
                        entry.images = imgs;
                        entry.revised_prompt = rev_prompt;
                    }
                }
                Err(err) => {
                    entry.status = "failed".to_string();
                    entry.error = Some(err.message);
                }
            }
        }
    });

    Json(StudioJobView { job, elapsed_ms: 0 }).into_response()
}

pub(crate) async fn resolve_console_snapshot(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<refract_store::ApiKeySnapshot, Response> {
    resolve_user_identity(state, headers, false).await
}

async fn resolve_user_snapshot(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<refract_store::ApiKeySnapshot, Response> {
    resolve_user_identity(state, headers, true).await
}

async fn resolve_user_identity(
    state: &AppState,
    headers: &HeaderMap,
    allow_api_key: bool,
) -> Result<refract_store::ApiKeySnapshot, Response> {
    let Some(raw) = extract_bearer_or_api_key(headers) else {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "缺少身份凭据，请重新登录");
        return Err(error_to_http_response(&err, Protocol::OpenAiChat));
    };

    if let Some(sess) = state.verify_session(&raw).await {
        let guard = state.records.read().await;
        if let Some(t) = guard.tenants.get(&sess.tenant_id) {
            let matching_key = guard.api_keys.values().find(|k| k.tenant_id == t.id && !k.deleted);
            let (api_key_id, api_key_name, group_id, group_slug, spent_nano_cny, quota_nano_cny) =
                match matching_key {
                    Some(k) => (
                        k.id,
                        k.name.clone(),
                        k.group_id,
                        k.group_slug.clone(),
                        k.spent_nano_cny,
                        k.quota_nano_cny,
                    ),
                    None => (
                        Uuid::nil(),
                        "控制台会话".to_string(),
                        Uuid::nil(),
                        "default".to_string(),
                        0,
                        None,
                    ),
                };
            return Ok(refract_store::ApiKeySnapshot {
                reward_key: false,
                api_key_id,
                api_key_name,
                tenant_id: t.id,
                group_id,
                group_slug,
                group_multiplier_bps: 10000,
                user_multiplier_bps: t.rate_multiplier_bps,
                balance_nano_cny: t.balance_nano_cny,
                quota_nano_cny,
                spent_nano_cny,
                concurrency_limit: None,
                rpm_limit: None,
                active: t.active,
                routing_mode: "fixed_group".to_string(),
                allowed_models: Vec::new(),
                expires_at: None,
                allow_self_accounts: t.allow_self_accounts,
                self_account_ids: Vec::new(),
            });
        }
    }

    if !allow_api_key {
        let err = CanonicalError::new(ErrorKind::Unauthorized, 401, "此操作需要控制台登录");
        return Err(error_to_http_response(&err, Protocol::OpenAiChat));
    }
    let snapshot = state
        .authenticate_api_key(&raw)
        .await
        .map_err(|e| error_to_http_response(&e, Protocol::OpenAiChat))?;
    Ok(snapshot)
}

#[derive(Deserialize)]
struct LogQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn user_wallet_summary(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let session = match resolve_console_snapshot(&state, &headers).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let now = Utc::now();
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("valid Beijing offset");
    let today = now.with_timezone(&offset).date_naive().and_time(chrono::NaiveTime::MIN)
        .and_local_timezone(offset).single().expect("fixed offset").with_timezone(&Utc);
    let today_nano_cny = if let Some(pg) = &state.pg {
        match pg.tenant_usage_cost(session.tenant_id, today, now).await {
            Ok(cost) => cost,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else {
        state.mem_logs.batches.lock().await.iter().flatten()
            .filter(|event| {
                event.tenant_id == session.tenant_id
                    && event.error_kind.as_deref() != Some(crate::pipeline::ROUTE_FAILOVER_KIND)
                    && (today..now).contains(&event_timestamp(event))
            })
            .fold(0_i64, |sum, event| sum.saturating_add(event.cost.total_nano_cny))
    };
    Json(json!({
        "balance_nano_cny": session.balance_nano_cny,
        "today_nano_cny": today_nano_cny,
    })).into_response()
}

async fn user_profile(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let guard = state.records.read().await;
    let tenant = guard.tenants.get(&snap.tenant_id);
    let concurrency_limit = tenant
        .and_then(|t| t.concurrency_limit)
        .unwrap_or(guard.site_settings.default_user_concurrency_limit);
    let rpm_limit = guard.site_settings.default_user_rpm_limit;

    let mut billing_records: Vec<Value> = guard
        .balance_ledger
        .iter()
        .filter(|e| e.tenant_id == snap.tenant_id)
        .rev()
        .take(100)
        .map(crate::state::BalanceLedgerEntry::display_entry)
        .map(|e| {
            json!({
                "id": e.id,
                "delta_nano_cny": e.delta_nano_cny,
                "delta_cny": nano_to_cny_string(e.delta_nano_cny),
                "balance_after_nano_cny": e.balance_after_nano_cny,
                "balance_after_cny": nano_to_cny_string(e.balance_after_nano_cny),
                "kind": e.kind,
                "reason": e.reason,
                "ref_id": e.ref_id,
                "created_at": e.created_at,
            })
        })
        .collect();
    billing_records.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(Value::as_str).unwrap_or("");
        let tb = b.get("created_at").and_then(Value::as_str).unwrap_or("");
        tb.cmp(ta)
    });

    let pay = &guard.site_settings.payment;
    let mut active_providers: Vec<Value> = pay
        .providers
        .iter()
        .filter(|p| p.enabled && pay.enabled_provider_types.iter().any(|t| t == &p.provider_type))
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "provider_type": p.provider_type,
                "sandbox": p.sandbox,
            })
        })
        .collect();
    if pay.wechat_listener.enabled {
        active_providers.push(json!({
            "id": crate::wechat_payment::METHOD,
            "provider_type": crate::wechat_payment::METHOD,
            "name": "微信扫码支付",
            "available": pay.enabled && state.wechat.available(&pay.wechat_listener.account_id).await,
        }));
    }
    let payment_enabled =
        pay.enabled && (!active_providers.is_empty() || (pay.alipay_enabled && !pay.alipay_app_id.trim().is_empty()));

    let mut payment_orders: Vec<&PaymentOrderRecord> = guard
        .payment_orders
        .iter()
        .filter(|o| o.tenant_id == snap.tenant_id)
        .collect();
    payment_orders.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    let payment_orders_json: Vec<Value> = payment_orders.into_iter().take(50).map(|o| json!(o)).collect();
    let allow_self_accounts = tenant.is_some_and(|t| t.allow_self_accounts);

    Json(json!({
        "tenant_id": snap.tenant_id,
        "group_id": snap.group_id,
        "group_slug": snap.group_slug,
        "allow_self_accounts": allow_self_accounts,
        "balance_nano_cny": snap.balance_nano_cny,
        "balance_cny": nano_to_cny_string(snap.balance_nano_cny),
        "group_multiplier_bps": snap.group_multiplier_bps,
        "user_multiplier_bps": snap.user_multiplier_bps,
        "spent_nano_cny": snap.spent_nano_cny,
        "spent_cny": nano_to_cny_string(snap.spent_nano_cny),
        "concurrency_limit": concurrency_limit,
        "rpm_limit": rpm_limit,
        "billing_records": billing_records,
        "payment_orders": payment_orders_json,
        "balance_alert": {
            "enabled": tenant.is_none_or(|t| t.balance_alert.enabled),
            "threshold_nano_cny": tenant.map_or(5 * NANO_PER_CNY, |t| t.balance_alert.threshold_nano_cny),
            "available": tenant.and_then(|t| t.email.as_deref()).is_some_and(|email| email.contains('@'))
                && !guard.site_settings.smtp.host.trim().is_empty(),
        },
        "payment_info": {
            "enabled": payment_enabled,
            "enabled_provider_types": pay.enabled_provider_types,
            "min_amount_cny": pay.alipay_min_amount_cny,
            "max_amount_cny": pay.alipay_max_amount_cny,
            "alipay_force_qr": pay.alipay_force_qr,
            "help_text": pay.help_text,
            "help_image_data_url": pay.help_image_data_url,
            "redeem_purchase_url": pay.redeem_purchase_url,
            "active_providers": active_providers,
        },
    }))
    .into_response()
}

#[derive(Deserialize)]
struct BalanceAlertUpdate {
    enabled: bool,
    threshold_nano_cny: i64,
}

async fn user_update_balance_alert(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BalanceAlertUpdate>,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(snap) => snap,
        Err(response) => return response,
    };
    if !(NANO_PER_CNY / 100..=100_000 * NANO_PER_CNY).contains(&req.threshold_nano_cny) {
        return error_to_http_response(
            &CanonicalError::bad_request("余额提醒金额须在 ¥0.01 至 ¥100,000 之间"),
            Protocol::OpenAiChat,
        );
    }
    {
        let mut guard = state.records.write().await;
        let Some(tenant) = guard.tenants.get_mut(&snap.tenant_id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let was_enabled = tenant.balance_alert.enabled;
        let old_threshold = tenant.balance_alert.threshold_nano_cny;
        tenant.balance_alert.enabled = req.enabled;
        tenant.balance_alert.threshold_nano_cny = req.threshold_nano_cny;
        if old_threshold != req.threshold_nano_cny {
            tenant.balance_alert.cycle.pending_since = None;
        }
        tenant.update_balance_alert(!was_enabled || old_threshold != req.threshold_nano_cny);
    }
    state.persist_site_state().await;
    Json(json!({"ok": true})).into_response()
}

async fn user_rewards(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(snap) => snap, Err(response) => return response,
    };
    let now = Utc::now();
    let qualified = match crate::rewards::qualifying_requests(&state, snap.tenant_id, now).await {
        Ok(count) => count, Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let guard = state.records.read().await;
    ([(CACHE_CONTROL, "no-store")], Json(crate::rewards::view(&guard, snap.tenant_id, qualified, now))).into_response()
}

async fn user_reward_reminder(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(snap) => snap,
        Err(response) => return response,
    };
    let now = Utc::now();
    let qualified = match crate::rewards::qualifying_requests(&state, snap.tenant_id, now).await {
        Ok(count) => count,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let guard = state.records.read().await;
    let reminder = crate::rewards::reminder(&guard, snap.tenant_id, qualified, now);
    ([(CACHE_CONTROL, "no-store")], Json(reminder)).into_response()
}

async fn admin_reward_stats(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    match crate::rewards::admin_stats(&state, Utc::now()).await {
        Ok(stats) => ([(CACHE_CONTROL, "no-store")], Json(stats)).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

async fn user_claim_reward(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(snap) => snap, Err(response) => return response,
    };
    let now = Utc::now();
    let result = async {
        let qualified = crate::rewards::qualifying_requests(&state, snap.tenant_id, now).await?;
        let mut guard = state.records.write().await;
        crate::rewards::claim(&mut guard, snap.tenant_id, qualified, now)?;
        Ok::<_, CanonicalError>(crate::rewards::view(&guard, snap.tenant_id, qualified, now))
    }.await;
    match result {
        Ok(view) => {
            state.persist_site_state().await;
            ([(CACHE_CONTROL, "no-store")], Json(view)).into_response()
        }
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

async fn user_list_keys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let guard = state.records.read().await;
    let tenant = guard.tenants.get(&snap.tenant_id);
    let mut keys: Vec<_> = guard
        .api_keys
        .values()
        .filter(|k| k.tenant_id == snap.tenant_id && !k.deleted)
        .collect();
    keys.sort_by_key(|key| std::cmp::Reverse((key.creation_time(), key.id)));
    let items: Vec<Value> = keys.into_iter()
        .map(|k| {
            let group_id = k.group_id;
            let id = group_id.to_string();
            let group = guard.groups.iter().find(|group| group.id == id);
            let deleted = guard.deleted_groups.get(&id);
            let requires_group = !matches!(k.routing_mode.as_str(), "auto_best_value" | "self_only");
            json!({
                "id": k.id,
                "name": k.name,
                "reward_key": k.reward_key,
                "key_prefix": k.key_prefix,
                "raw_key": k.raw_key,
                "group_id": group_id,
                "group_slug": group.or(deleted).map_or(k.group_slug.as_str(), |group| group.slug.as_str()),
                "group_name": group.or(deleted).map(|group| &group.name),
                "group_status": requires_group.then(|| match group {
                    Some(group) if !group.enabled => "disabled",
                    Some(group) if tenant.is_none_or(|tenant| user_can_access_group(tenant, group)) => "enabled",
                    None if deleted.is_some() => "deleted",
                    _ => "unavailable",
                }),
                "routing_mode": k.routing_mode,
                "allowed_models": k.allowed_models,
                "created_at": k.creation_time(),
                "expires_at": k.expires_at,
                "quota_nano_cny": k.quota_nano_cny,
                "spent_nano_cny": k.spent_nano_cny,
                "spent_cny": nano_to_cny_string(k.spent_nano_cny),
                "rpm_limit": k.rpm_limit,
                "active": k.active,
                "self_account_ids": k.self_account_ids,
            })
        })
        .collect();

    // The availability badge uses recent requests. Cache rates use retained samples.
    #[derive(Default)]
    struct KeyGroupAgg {
        total: u64,
        success: u64,
    }
    let cutoff_24h = Utc::now() - chrono::Duration::hours(24);
    let mut grp_agg: HashMap<String, KeyGroupAgg> = HashMap::new();
    {
        let batches = state.mem_logs.batches.lock().await;
        for ev in batches.iter().flatten().rev().filter(|ev| !ev.is_self_account).take(4000) {
            if event_timestamp(ev) < cutoff_24h {
                continue;
            }
            let ok = ev.status_code < 400 && ev.error_kind.is_none();
            if !ok && !crate::pipeline::logged_failure_affects_availability(
                ev.account_id, ev.status_code, ev.error_kind.as_deref(), ev.upstream_error_message.as_deref(),
            ) {
                continue;
            }
            let entry = grp_agg.entry(ev.group_id.to_string()).or_default();
            entry.total += 1;
            if ok {
                entry.success += 1;
            }
        }
    }

    let catalog = state.cache.pricing_snapshot().await;
    let cache_snapshots = state.group_picker_cache.read().await;
    let mut accessible_groups: Vec<&GroupConfig> = guard
        .groups
        .iter()
        .filter(|g| g.enabled && tenant.is_none_or(|t| user_can_access_group(t, g)))
        .collect();
    accessible_groups.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));

    let excluded_users_hash = crate::group_cache::excluded_users_hash(&guard.site_settings.channel_cache_excluded_user_ids);
    let groups: Vec<Value> = accessible_groups
        .into_iter()
        .map(|g| {
            let eff_bps = tenant
                .map(|t| resolve_user_group_multiplier_bps(t, g))
                .unwrap_or(g.rate_multiplier_bps);
            let agg = grp_agg.get(&g.id);
            let recent_requests = agg.map(|a| a.total).unwrap_or(0);
            let cache_sample = Uuid::parse_str(&g.id)
                .ok()
                .and_then(|id| cache_snapshots.get(&id))
                .filter(|sample| sample.min_hit_pct == guard.site_settings.channel_cache_min_hit_pct
                    && sample.excluded_users_hash == excluded_users_hash);
            let success_rate = agg
                .filter(|a| a.total > 0)
                .map(|a| (a.success as f64 / a.total as f64) * 100.0);

            let mut acc_total = 0usize;
            let mut acc_healthy = 0usize;
            for acc in guard.accounts.values().filter(|a| a.owner_tenant_id.is_none()) {
                let gids: Vec<&str> = if acc.group_ids.is_empty() {
                    if acc.group_id.trim().is_empty() {
                        Vec::new()
                    } else {
                        vec![acc.group_id.as_str()]
                    }
                } else {
                    acc.group_ids.iter().map(String::as_str).collect()
                };
                if gids.contains(&g.id.as_str()) {
                    acc_total += 1;
                    if acc.enabled
                        && matches!(
                            state.router.get_account(&acc.id).map(|s| s.health),
                            None | Some(AccountHealth::Healthy)
                        )
                    {
                        acc_healthy += 1;
                    }
                }
            }
            let available_models = compute_group_available_models(g, &guard.accounts, &catalog);

            json!({
                "id": g.id,
                "slug": g.slug,
                "name": g.name,
                "description": g.description,
                "category": g.category,
                "visibility": g.visibility,
                "rate_multiplier_bps": g.rate_multiplier_bps,
                "user_multiplier_bps": eff_bps,
                "effective_multiplier_bps": eff_bps,
                "sort_order": g.sort_order,
                "recent_requests_24h": recent_requests,
                "cache_hit_rate_sample": cache_sample.map(|sample| json!({
                    "hit_rate": sample.hit_rate, "requests": sample.requests, "sampled_at": sample.sampled_at,
                    "min_hit_pct": sample.min_hit_pct,
                })),
                "success_rate_24h": success_rate,
                "account_count": acc_total,
                "healthy_account_count": acc_healthy,
                "available_models": available_models,
            })
        })
        .collect();
    let site_settings = guard.site_settings.clone();
    let allow_self_accounts = tenant.is_some_and(|t| t.allow_self_accounts);
    drop(guard);

    let visible_group_ids: HashSet<_> = groups.iter().filter_map(|group| group["id"].as_str()).collect();
    let pricing_rules: Vec<Value> = catalog
        .list_rules()
        .into_iter()
        .filter(|rule| rule.enabled && rule.applies_to_user())
        .filter_map(|mut rule| {
            if !rule.group_ids.is_empty() {
                rule.group_ids.retain(|id| visible_group_ids.contains(id.as_str()));
                if rule.group_ids.is_empty() { return None; }
            }
            rule.account_ids.clear();
            Some(json!(rule))
        })
        .collect();
    Json(json!({
        "items": items,
        "groups": groups,
        "pricing_rules": pricing_rules,
        "allow_self_accounts": allow_self_accounts,
        "site": {
            "primary_api_url": site_settings.primary_api_url,
            "extra_endpoints": site_settings.extra_endpoints,
        }
    }))
    .into_response()
}

async fn user_key_activity(
    State(state): State<AppState>, headers: HeaderMap, Query(params): Query<HashMap<String, String>>,
) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await { Ok(snap) => snap, Err(response) => return response };
    let mut usage = HashMap::new();
    if !params.contains_key("concurrency_only") {
        let now = Utc::now();
        let today = (now + chrono::Duration::hours(8)).date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc()
            - chrono::Duration::hours(8);
        let from = now - chrono::Duration::days(30);
        if let Some(pg) = &state.pg {
            match pg.key_usage_totals(snap.tenant_id, from, today).await {
                Ok(rows) => usage.extend(rows.into_iter().map(|(id, today_count, month_count, today_cost, month_cost)|
                    (id, (today_count, month_count, today_cost, month_cost)))),
                Err(_) => return error_to_http_response(&CanonicalError::new(ErrorKind::Internal, 500, "用量统计暂时不可用"), Protocol::OpenAiChat),
            }
        } else {
            let batches = state.mem_logs.batches.lock().await;
            for event in batches.iter().flatten().filter(|event| event.tenant_id == snap.tenant_id) {
                let at = event_timestamp(event);
                if at < from { continue; }
                let totals = usage.entry(event.api_key_id).or_insert((0, 0, 0_i64, 0_i64));
                totals.1 += 1;
                totals.3 = totals.3.saturating_add(event.cost.total_nano_cny);
                if at >= today { totals.0 += 1; totals.2 = totals.2.saturating_add(event.cost.total_nano_cny); }
            }
        }
    }
    let records = state.records.read().await;
    let concurrency = state.key_inflight.lock().expect("key inflight lock");
    let items: Vec<_> = records.api_keys.values().filter(|key| key.tenant_id == snap.tenant_id && !key.deleted)
        .map(|key| {
            let (today_requests, month_requests, today_nano_cny, month_nano_cny) = usage.get(&key.id).copied().unwrap_or_default();
            json!({"id": key.id, "current_concurrency": concurrency.get(&key.id).copied().unwrap_or_default(),
                   "today_requests": today_requests, "month_requests": month_requests, "today_nano_cny": today_nano_cny, "month_nano_cny": month_nano_cny})
        }).collect();
    Json(json!({"items": items})).into_response()
}

#[derive(Deserialize)]
struct UserCreateKeyReq {
    name: String,
    group_slug: Option<String>,
    routing_mode: Option<String>,
    quota_nano_cny: Option<i64>,
    concurrency_limit: Option<u32>,
    rpm_limit: Option<u32>,
    allowed_models: Option<Vec<String>>,
    expires_in_days: Option<i64>,
    expires_at: Option<DateTime<Utc>>,
    self_account_ids: Option<Vec<String>>,
}

async fn user_create_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UserCreateKeyReq>,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let clean_name = req.name.trim();
    if clean_name.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("密钥名称不能为空"),
            Protocol::OpenAiChat,
        );
    }
    if clean_name.chars().count() > 20 {
        return error_to_http_response(
            &CanonicalError::bad_request("密钥名称最多 20 个字符"),
            Protocol::OpenAiChat,
        );
    }

    let mut guard = state.records.write().await;
    let tenant = guard.tenants.get(&snap.tenant_id).cloned();
    let allow_self = tenant.as_ref().is_some_and(|t| t.allow_self_accounts);
    let routing_mode = match req.routing_mode.as_deref() {
        Some("auto_best_value") => "auto_best_value".to_string(),
        Some("self_only") if allow_self => "self_only".to_string(),
        Some("self_first") if allow_self => "self_first".to_string(),
        Some("self_only") | Some("self_first") => {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::Forbidden,
                    403,
                    "管理员尚未为您开启「自建账号」使用权限",
                ),
                Protocol::OpenAiChat,
            );
        }
        _ => "fixed_group".to_string(),
    };
    let self_account_ids: Vec<String> = req
        .self_account_ids
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|id| {
            !id.is_empty()
                && guard
                    .accounts
                    .get(id)
                    .is_some_and(|a| a.usable_by_tenant(snap.tenant_id))
        })
        .collect();
    let target_slug = req.group_slug.as_deref().unwrap_or("openai");
    let matched_group = guard
        .groups
        .iter()
        .filter(|g| tenant.as_ref().is_none_or(|t| user_can_access_group(t, g)))
        .find(|g| g.slug == target_slug)
        .or_else(|| {
            if req.group_slug.is_some() && matches!(routing_mode.as_str(), "fixed_group" | "self_first") {
                return None;
            }
            guard
                .groups
                .iter()
                .find(|g| tenant.as_ref().is_none_or(|t| user_can_access_group(t, g)))
        })
        .cloned();
    let (group_id, group_slug) = match matched_group {
        Some(g) => (
            Uuid::parse_str(&g.id).unwrap_or_else(|_| Uuid::nil()),
            g.slug,
        ),
        None if routing_mode == "self_only" || routing_mode == "auto_best_value" => {
            (Uuid::nil(), "auto".to_string())
        }
        None => {
            return error_to_http_response(
                &CanonicalError::bad_request("请选择已启用且有权限访问的分组"),
                Protocol::OpenAiChat,
            );
        }
    };

    let expires_at = req.expires_at.or_else(|| req.expires_in_days.filter(|&days| days > 0)
        .and_then(chrono::Duration::try_days).and_then(|duration| Utc::now().checked_add_signed(duration)));
    if expires_at.is_some_and(|at| at <= Utc::now()) {
        return error_to_http_response(&CanonicalError::bad_request("到期时间必须晚于当前时间"), Protocol::OpenAiChat);
    }

    let raw_key = generate_api_key_hex64();
    let key_hash = hash_secret(&raw_key);
    let key_prefix = format!("{}...{}", &raw_key[..6], &raw_key[raw_key.len() - 4..]);
    let rec = ApiKeyRecord {
        reward_key: false,
        id: Uuid::now_v7(),
        tenant_id: snap.tenant_id,
        group_id,
        group_slug,
        name: clean_name.to_string(),
        key_prefix,
        key_hash: key_hash.clone(),
        quota_nano_cny: req.quota_nano_cny,
        spent_nano_cny: 0,
        concurrency_limit: req.concurrency_limit,
        rpm_limit: req.rpm_limit,
        active: true,
        created_at: Some(Utc::now()),
        routing_mode,
        allowed_models: req
            .allowed_models
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        expires_at,
        deleted: false,
        raw_key: Some(raw_key.clone()),
        self_account_ids,
    };
    guard.api_keys.insert(key_hash, rec.clone());
    drop(guard);
    state.persist_site_state().await;

    Json(json!({
        "raw_key": raw_key,
        "record": {
            "id": rec.id,
            "name": rec.name,
            "key_prefix": rec.key_prefix,
            "raw_key": rec.raw_key,
            "group_id": rec.group_id,
            "group_slug": rec.group_slug,
            "routing_mode": rec.routing_mode,
            "allowed_models": rec.allowed_models,
            "created_at": rec.creation_time(),
            "expires_at": rec.expires_at,
            "quota_nano_cny": rec.quota_nano_cny,
            "spent_nano_cny": rec.spent_nano_cny,
            "rpm_limit": rec.rpm_limit,
            "active": rec.active,
            "self_account_ids": rec.self_account_ids,
        }
    }))
    .into_response()
}

#[derive(Deserialize)]
struct UserUpdateKeyReq {
    name: Option<String>,
    group_slug: Option<String>,
    routing_mode: Option<String>,
    quota_nano_cny: Option<i64>,
    #[serde(default)]
    clear_quota: bool,
    rpm_limit: Option<u32>,
    #[serde(default)]
    clear_rpm: bool,
    allowed_models: Option<Vec<String>>,
    expires_in_days: Option<i64>,
    expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    reset_quota_usage: bool,
    #[serde(default)]
    clear_expiry: bool,
    active: Option<bool>,
    self_account_ids: Option<Vec<String>>,
}

async fn user_update_key(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<UserUpdateKeyReq>,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let mut guard = state.records.write().await;
    let tenant = guard.tenants.get(&snap.tenant_id).cloned();

    let resolved_group = if let Some(slug) = req.group_slug.as_deref() {
        guard
            .groups
            .iter()
            .filter(|g| tenant.as_ref().is_none_or(|t| user_can_access_group(t, g)))
            .find(|g| g.slug == slug)
            .and_then(|g| Uuid::parse_str(&g.id).ok().map(|uid| (uid, g.slug.clone())))
    } else {
        None
    };

    let allow_self = tenant.as_ref().is_some_and(|t| t.allow_self_accounts);
    let own_acc_ids: HashSet<String> = guard
        .accounts
        .values()
        .filter(|a| a.usable_by_tenant(snap.tenant_id))
        .map(|a| a.id.clone())
        .collect();
    let mut updated_json: Option<Value> = None;
    for rec in guard.api_keys.values_mut() {
        if rec.id == id && rec.tenant_id == snap.tenant_id && !rec.deleted {
            if let Some(n) = &req.name {
                let clean = n.trim();
                if clean.is_empty() {
                    return error_to_http_response(
                        &CanonicalError::bad_request("密钥名称不能为空"),
                        Protocol::OpenAiChat,
                    );
                }
                if clean.chars().count() > 20 {
                    return error_to_http_response(
                        &CanonicalError::bad_request("密钥名称最多 20 个字符"),
                        Protocol::OpenAiChat,
                    );
                }
                rec.name = clean.to_string();
            }
            if let Some(mode) = &req.routing_mode {
                rec.routing_mode = match mode.as_str() {
                    "auto_best_value" => "auto_best_value".to_string(),
                    "self_only" if allow_self => "self_only".to_string(),
                    "self_first" if allow_self => "self_first".to_string(),
                    "self_only" | "self_first" => {
                        return error_to_http_response(
                            &CanonicalError::new(
                                ErrorKind::Forbidden,
                                403,
                                "管理员尚未为您开启「自建账号」使用权限",
                            ),
                            Protocol::OpenAiChat,
                        );
                    }
                    _ => "fixed_group".to_string(),
                };
            }
            if let Some(ref sa_ids) = req.self_account_ids {
                rec.self_account_ids = sa_ids
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| own_acc_ids.contains(s))
                    .collect();
            }
            if let Some((gid, slug)) = &resolved_group {
                rec.group_id = *gid;
                rec.group_slug = slug.clone();
            }
            if req.clear_quota {
                rec.quota_nano_cny = None;
            } else if req.quota_nano_cny.is_some() {
                rec.quota_nano_cny = req.quota_nano_cny;
            }
            if req.clear_rpm {
                rec.rpm_limit = None;
            } else if req.rpm_limit.is_some() {
                rec.rpm_limit = req.rpm_limit;
            }
            if let Some(models) = &req.allowed_models {
                rec.allowed_models = models
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if req.clear_expiry {
                rec.expires_at = None;
            } else if let Some(at) = req.expires_at {
                rec.expires_at = Some(at);
            } else if let Some(days) = req.expires_in_days {
                rec.expires_at = if days > 0 {
                    chrono::Duration::try_days(days).and_then(|duration| Utc::now().checked_add_signed(duration))
                } else {
                    None
                };
            }
            if req.reset_quota_usage { rec.spent_nano_cny = 0; }
            if let Some(act) = req.active {
                rec.active = act;
            }
            updated_json = Some(json!({
                "id": rec.id,
                "name": rec.name,
                "key_prefix": rec.key_prefix,
                "raw_key": rec.raw_key,
                "group_id": rec.group_id,
                "group_slug": rec.group_slug,
                "routing_mode": rec.routing_mode,
                "allowed_models": rec.allowed_models,
                "expires_at": rec.expires_at,
                "quota_nano_cny": rec.quota_nano_cny,
                "spent_nano_cny": rec.spent_nano_cny,
                "rpm_limit": rec.rpm_limit,
                "active": rec.active,
                "self_account_ids": rec.self_account_ids,
            }));
            break;
        }
    }
    drop(guard);
    state.cache.invalidate_all().await;

    match updated_json {
        Some(v) => Json(v).into_response(),
        None => error_to_http_response(
            &CanonicalError::bad_request("未找到该 API 密钥"),
            Protocol::OpenAiChat,
        ),
    }
}

async fn user_delete_key(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let mut guard = state.records.write().await;
    let mut found = false;
    for rec in guard.api_keys.values_mut() {
        if rec.id == id && rec.tenant_id == snap.tenant_id {
            rec.deleted = true;
            found = true;
            break;
        }
    }
    drop(guard);
    state.cache.invalidate_all().await;
    if found {
        state.persist_site_state().await;
        Json(json!({ "deleted": id })).into_response()
    } else {
        error_to_http_response(
            &CanonicalError::bad_request("未找到该 API 密钥"),
            Protocol::OpenAiChat,
        )
    }
}

async fn user_restore_key(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let mut guard = state.records.write().await;
    let mut found = false;
    for rec in guard.api_keys.values_mut() {
        if rec.id == id && rec.tenant_id == snap.tenant_id {
            rec.deleted = false;
            found = true;
            break;
        }
    }
    drop(guard);
    state.cache.invalidate_all().await;
    if found {
        state.persist_site_state().await;
        Json(json!({ "restored": id })).into_response()
    } else {
        error_to_http_response(
            &CanonicalError::bad_request("未找到该 API 密钥"),
            Protocol::OpenAiChat,
        )
    }
}

async fn user_toggle_key(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let mut guard = state.records.write().await;
    let mut updated_active = None;
    for rec in guard.api_keys.values_mut() {
        if rec.id == id && rec.tenant_id == snap.tenant_id {
            rec.active = !rec.active;
            updated_active = Some(rec.active);
            break;
        }
    }
    drop(guard);
    state.cache.invalidate_all().await;
    match updated_active {
        Some(active) => {
            state.persist_site_state().await;
            Json(json!({ "id": id, "active": active })).into_response()
        },
        None => error_to_http_response(
            &CanonicalError::bad_request("未找到该 API 密钥"),
            Protocol::OpenAiChat,
        ),
    }
}

async fn user_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LogQuery>,
) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    if let Some(pg) = &state.pg {
        match pg
            .list_tenant_request_logs(
                snap.tenant_id,
                q.limit.unwrap_or(50) as i64,
                q.offset.unwrap_or(0) as i64,
            )
            .await
        {
            Ok(items) => return Json(json!({ "items": items })).into_response(),
            Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
        }
    }
    let batches = state.mem_logs.batches.lock().await;
    let items: Vec<Value> = batches
        .iter()
        .flatten()
        .rev()
        .filter(|ev| ev.tenant_id == snap.tenant_id)
        .skip(q.offset.unwrap_or(0))
        .take(q.limit.unwrap_or(50))
        .map(summarize_charge_event)
        .collect();
    Json(json!({ "items": items })).into_response()
}

fn event_time_label(ev: &RequestChargeEvent) -> String {
    if let Some(ts) = ev.request_id.get_timestamp() {
        let (secs, _nanos) = ts.to_unix();
        if let Some(dt) = DateTime::from_timestamp(secs as i64, 0) {
            let local: DateTime<Local> = dt.into();
            return local.format("%H:%M").to_string();
        }
    }
    "最近".to_string()
}

fn aggregate_events(events: &[&RequestChargeEvent]) -> (Value, Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut total_requests = 0u64;
    let mut total_revenue_nano = 0i64;
    let mut total_upstream_cost_nano = 0i64;
    let mut total_profit_nano = 0i64;
    let mut total_tokens = 0u64;
    let mut ttft_sum = 0u64;
    let mut ttft_cnt = 0u64;
    let mut hit_sum = 0.0f64;
    let mut fast_path_count = 0u64;
    let mut ir_path_count = 0u64;
    let mut error_count = 0u64;

    struct BucketAgg {
        requests: u64,
        revenue_nano: i64,
        upstream_cost_nano: i64,
        profit_nano: i64,
        tokens: u64,
        ttft_sum: u64,
        ttft_cnt: u64,
        hit_sum: f64,
    }
    let mut bucket_order: Vec<String> = Vec::new();
    let mut buckets: HashMap<String, BucketAgg> = HashMap::new();

    struct ModelAgg {
        requests: u64,
        revenue_nano: i64,
        upstream_cost_nano: i64,
        profit_nano: i64,
        tokens: u64,
        ttft_sum: u64,
        ttft_cnt: u64,
    }
    let mut by_model: HashMap<String, ModelAgg> = HashMap::new();
    let mut by_protocol: BTreeMap<String, u64> = BTreeMap::new();

    for &ev in events {
        if ev.error_kind.as_deref() == Some(crate::pipeline::ROUTE_FAILOVER_KIND) {
            continue;
        }
        total_requests += 1;
        let rev = ev.cost.total_nano_cny;
        let up_cost = ev.upstream_cost_nano_cny;
        let prof = if ev.profit_nano_cny != 0 || up_cost != 0 {
            ev.profit_nano_cny
        } else {
            rev - up_cost
        };
        total_revenue_nano += rev;
        total_upstream_cost_nano += up_cost;
        total_profit_nano += prof;

        let ev_tokens = ev.usage.uncached_input_tokens
            + ev.usage.cache_read_tokens
            + ev.usage.cache_write_5m_tokens
            + ev.usage.cache_write_1h_tokens
            + ev.usage.output_tokens;
        total_tokens += ev_tokens;
        if let Some(t) = ev.metrics.ttft_ms {
            ttft_sum += t;
            ttft_cnt += 1;
        }
        let hit = ev.usage.cache_hit_rate();
        hit_sum += hit;
        match ev.execution_path {
            ExecutionPath::FastPath => fast_path_count += 1,
            ExecutionPath::IrPath => ir_path_count += 1,
        }
        if ev.status_code != 499 && (ev.error_kind.is_some() || ev.status_code >= 400) {
            error_count += 1;
        }

        let label = event_time_label(ev);
        if !buckets.contains_key(&label) {
            bucket_order.push(label.clone());
        }
        let b = buckets.entry(label).or_insert(BucketAgg {
            requests: 0,
            revenue_nano: 0,
            upstream_cost_nano: 0,
            profit_nano: 0,
            tokens: 0,
            ttft_sum: 0,
            ttft_cnt: 0,
            hit_sum: 0.0,
        });
        b.requests += 1;
        b.revenue_nano += rev;
        b.upstream_cost_nano += up_cost;
        b.profit_nano += prof;
        b.tokens += ev_tokens;
        if let Some(t) = ev.metrics.ttft_ms {
            b.ttft_sum += t;
            b.ttft_cnt += 1;
        }
        b.hit_sum += hit;

        if ev.error_kind.is_none() && ev.status_code < 400 {
            let m = by_model.entry(ev.model.clone()).or_insert(ModelAgg {
                requests: 0,
                revenue_nano: 0,
                upstream_cost_nano: 0,
                profit_nano: 0,
                tokens: 0,
                ttft_sum: 0,
                ttft_cnt: 0,
            });
            m.requests += 1;
            m.revenue_nano += rev;
            m.upstream_cost_nano += up_cost;
            m.profit_nano += prof;
            m.tokens += ev_tokens;
            if let Some(t) = ev.metrics.ttft_ms {
                m.ttft_sum += t;
                m.ttft_cnt += 1;
            }
        }

        let p_key = serde_json::to_value(ev.ingress_protocol)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| format!("{:?}", ev.ingress_protocol));
        *by_protocol.entry(p_key).or_insert(0) += 1;
    }

    let series: Vec<Value> = bucket_order
        .into_iter()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter_map(|label| {
            let b = buckets.remove(&label)?;
            let rev_cny = (b.revenue_nano as f64) / (NANO_PER_CNY as f64);
            let up_cny = (b.upstream_cost_nano as f64) / (NANO_PER_CNY as f64);
            let prof_cny = (b.profit_nano as f64) / (NANO_PER_CNY as f64);
            let avg_ttft_ms = b.ttft_sum.checked_div(b.ttft_cnt).unwrap_or(0);
            let cache_hit_pct = if b.requests > 0 {
                (b.hit_sum / b.requests as f64) * 100.0
            } else {
                0.0
            };
            Some(json!({
                "label": label,
                "requests": b.requests,
                "revenue_cny": (rev_cny * 10000.0).round() / 10000.0,
                "cost_cny": (rev_cny * 10000.0).round() / 10000.0,
                "upstream_cost_cny": (up_cny * 10000.0).round() / 10000.0,
                "profit_cny": (prof_cny * 10000.0).round() / 10000.0,
                "tokens": b.tokens,
                "avg_ttft_ms": avg_ttft_ms,
                "cache_hit_pct": (cache_hit_pct * 10.0).round() / 10.0,
            }))
        })
        .collect();

    let mut model_rows: Vec<(i64, Value)> = by_model
        .into_iter()
        .map(|(model, m)| {
            let rev_cny = (m.revenue_nano as f64) / (NANO_PER_CNY as f64);
            let up_cny = (m.upstream_cost_nano as f64) / (NANO_PER_CNY as f64);
            let prof_cny = (m.profit_nano as f64) / (NANO_PER_CNY as f64);
            let margin_pct = if m.revenue_nano > 0 {
                ((m.profit_nano as f64 / m.revenue_nano as f64) * 1000.0).round() / 10.0
            } else {
                0.0
            };
            (
                m.revenue_nano,
                json!({
                    "model": model,
                    "requests": m.requests,
                    "cost_nano_cny": m.revenue_nano,
                    "cost_cny": (rev_cny * 10000.0).round() / 10000.0,
                    "revenue_cny": (rev_cny * 10000.0).round() / 10000.0,
                    "upstream_cost_cny": (up_cny * 10000.0).round() / 10000.0,
                    "profit_cny": (prof_cny * 10000.0).round() / 10000.0,
                    "margin_pct": margin_pct,
                    "tokens": m.tokens,
                    "avg_ttft_ms": m.ttft_sum.checked_div(m.ttft_cnt),
                }),
            )
        })
        .collect();
    model_rows.sort_by_key(|b| std::cmp::Reverse(b.0));
    let model_list: Vec<Value> = model_rows.into_iter().map(|(_, v)| v).collect();

    let protocol_list: Vec<Value> = by_protocol
        .into_iter()
        .map(|(protocol, count)| json!({ "protocol": protocol, "count": count }))
        .collect();

    let profit_margin_pct = if total_revenue_nano > 0 {
        ((total_profit_nano as f64 / total_revenue_nano as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };

    let summary = json!({
        "total_requests": total_requests,
        "total_cost_nano_cny": total_revenue_nano,
        "total_cost_cny": nano_to_cny_string(total_revenue_nano),
        "total_revenue_nano_cny": total_revenue_nano,
        "total_revenue_cny": nano_to_cny_string(total_revenue_nano),
        "total_upstream_cost_nano_cny": total_upstream_cost_nano,
        "total_upstream_cost_cny": nano_to_cny_string(total_upstream_cost_nano),
        "total_profit_nano_cny": total_profit_nano,
        "total_profit_cny": nano_to_cny_string(total_profit_nano),
        "profit_margin_pct": profit_margin_pct,
        "total_tokens": total_tokens,
        "avg_ttft_ms": ttft_sum.checked_div(ttft_cnt),
        "avg_cache_hit_rate": if total_requests > 0 { hit_sum / total_requests as f64 } else { 0.0 },
        "fast_path_count": fast_path_count,
        "ir_path_count": ir_path_count,
        "error_count": error_count,
    });

    (summary, series, model_list, protocol_list)
}

#[derive(Deserialize)]
struct UsageQuery {
    start: Option<String>,
    end: Option<String>,
    granularity: Option<String>,
    timezone_offset_minutes: Option<i32>,
    scope: Option<String>,
    limit: Option<usize>,
    user_q: Option<String>,
    api_key_q: Option<String>,
    model: Option<String>,
    group_id: Option<String>,
    account_q: Option<String>,
    status: Option<String>,
    request_type: Option<String>,
    protocol: Option<String>,
    billing_type: Option<String>,
    execution_path: Option<String>,
    view: Option<UsageView>,
    page: Option<usize>,
    page_size: Option<usize>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum UsageView {
    Summary,
    Details,
    Errors,
}

fn parse_query_datetime(raw: &str) -> Option<DateTime<Utc>> {
    let clean = raw.trim();
    if clean.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(clean) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(ms) = clean.parse::<i64>() {
        return DateTime::from_timestamp_millis(ms);
    }
    None
}

fn protocol_endpoint_and_type(p: Protocol) -> (&'static str, &'static str) {
    match p {
        Protocol::OpenAiChat => ("/v1/chat/completions", "对话"),
        Protocol::OpenAiResponses => ("/v1/responses", "响应"),
        Protocol::AnthropicMessages => ("/v1/messages", "消息"),
        Protocol::GeminiGenAi => ("/v1beta/models", "Gemini"),
        Protocol::OpenAiImage | Protocol::GeminiImage => ("/v1/images/generations", "生图"),
    }
}

fn protocol_slug(p: Protocol) -> &'static str {
    match p {
        Protocol::OpenAiChat => "open_ai_chat",
        Protocol::OpenAiResponses => "open_ai_responses",
        Protocol::AnthropicMessages => "anthropic_messages",
        Protocol::GeminiGenAi => "gemini_gen_ai",
        Protocol::OpenAiImage => "open_ai_image",
        Protocol::GeminiImage => "gemini_image",
    }
}

fn execution_path_slug(path: ExecutionPath) -> &'static str {
    match path {
        ExecutionPath::FastPath => "fast_path",
        ExecutionPath::IrPath => "ir_path",
    }
}

pub(crate) fn event_timestamp(ev: &RequestChargeEvent) -> DateTime<Utc> {
    ev.request_timestamp().unwrap_or_else(Utc::now)
}

const MAX_HEATMAP_CELLS: i64 = 364;

struct HeatmapRange {
    start: i64,
    end: i64,
    first_boundary: i64,
    interval: i64,
    count: usize,
}

impl HeatmapRange {
    fn new(start: DateTime<Utc>, end: DateTime<Utc>, timezone_seconds: i64) -> Self {
        let end = end.timestamp_millis();
        let start = start.timestamp_millis().min(end);
        let span = end - start;
        let (interval, first_boundary) = [
            1, 5, 15, 30, 60, 120, 180, 240, 300, 600, 900, 1200, 1800, 3600, 7200, 14400, 21600,
            43200, 86400,
        ]
        .into_iter()
        .map(|seconds| seconds * 1000)
        .chain(std::iter::once(
            (1 + span / (86_400_000 * (MAX_HEATMAP_CELLS - 1))) * 86_400_000,
        ))
        .find_map(|interval| {
            let shift = timezone_seconds * 1000;
            let first = (start + shift).div_euclid(interval) * interval - shift;
            (end - first <= interval * MAX_HEATMAP_CELLS).then_some((interval, first))
        })
        .expect("heatmap interval covers the selected range");
        let count = ((end - first_boundary + interval - 1) / interval).max(1) as usize;
        Self {
            start,
            end,
            first_boundary,
            interval,
            count,
        }
    }

    fn index(&self, at: DateTime<Utc>) -> usize {
        let offset = at.timestamp_millis().clamp(self.start, self.end) - self.first_boundary;
        ((offset / self.interval) as usize).min(self.count - 1)
    }

    fn boundary(&self, index: usize) -> DateTime<Utc> {
        let at = (self.first_boundary + index as i64 * self.interval).clamp(self.start, self.end);
        DateTime::from_timestamp_millis(at).expect("clamped to valid heatmap range")
    }
}

const SELF_ACCOUNT_USAGE_GROUP: &str = "self_account";
const REWARD_USAGE_GROUP: &str = "reward";

struct UsageWindow {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    offset: i64,
    trend_day: bool,
    trend_interval: i64,
    trend_start: i64,
    trend_end: i64,
    heatmap: HeatmapRange,
    use_date_tick: bool,
}

impl UsageWindow {
    fn new(
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        offset_minutes: Option<i32>,
        use_day: bool,
    ) -> Self {
        let trend_start_at = start.min(
            end.checked_sub_signed(chrono::Duration::hours(1))
                .unwrap_or(end),
        );
        let span = (end - trend_start_at).num_seconds();
        let trend_day = use_day || span > 744 * 3600;
        let trend_interval = if trend_day {
            86400 * (1 + span / (744 * 86400))
        } else {
            3600
        };
        let offset = i64::from(offset_minutes.unwrap_or(0).clamp(-840, 840)) * 60;
        let bucket = |at: DateTime<Utc>| {
            (at.timestamp() + offset).div_euclid(trend_interval) * trend_interval - offset
        };
        Self {
            start,
            end,
            offset,
            trend_day,
            trend_interval,
            trend_start: bucket(trend_start_at),
            trend_end: bucket(end),
            heatmap: HeatmapRange::new(start, end, offset),
            use_date_tick: (end - start).num_hours() >= 48,
        }
    }

    fn trend_bucket(&self, at: DateTime<Utc>) -> i64 {
        (at.timestamp() + self.offset).div_euclid(self.trend_interval) * self.trend_interval
            - self.offset
    }

    fn series_bins(&self, has_records: bool) -> BTreeMap<i64, SeriesAgg> {
        if !has_records {
            return BTreeMap::new();
        }
        (self.trend_start..=self.trend_end)
            .step_by(self.trend_interval as usize)
            .map(|timestamp| (timestamp, SeriesAgg::default()))
            .collect()
    }

    fn sql_bounds(&self) -> UsageBucketBounds {
        UsageBucketBounds {
            trend_interval_ms: self.trend_interval * 1000,
            trend_origin_ms: self.trend_start * 1000,
            heatmap_interval_ms: self.heatmap.interval,
            heatmap_origin_ms: self.heatmap.first_boundary,
            heatmap_last_index: self.heatmap.count as i64 - 1,
        }
    }
}

fn usage_group(
    group_id: &Uuid,
    is_self_account: bool,
    is_reward: bool,
    group_names: &HashMap<String, String>,
) -> (String, String) {
    if is_reward {
        return (REWARD_USAGE_GROUP.into(), "签到奖励".into());
    }
    if is_self_account {
        return (SELF_ACCOUNT_USAGE_GROUP.to_string(), "自建账号".to_string());
    }
    let id = group_id.to_string();
    let name = group_names.get(&id).cloned().unwrap_or_else(|| {
        if group_id.is_nil() {
            "未设置".to_string()
        } else {
            "历史分组".to_string()
        }
    });
    (id, name)
}

fn serialize_usage_row(
    ev: &RequestChargeEvent,
    labels: &UsageLabels,
    include_all: bool,
) -> Value {
    let (gid, gname) = usage_group(&ev.group_id, ev.is_self_account, crate::rewards::is_reward_usage(ev, &labels.reward_keys), &labels.groups);
    let (mut ep, req_type) = protocol_endpoint_and_type(ev.ingress_protocol);
    let billing_type = if ev.usage.image_count > 0 || ev.cost.image_nano_cny > 0 {
        "image"
    } else {
        "token"
    };
    let (request_mode, aggregated_stream) = crate::pipeline::request_mode_for_display(ev);
    ep = match request_mode {
        "native_search" => "/v1/tools/search",
        "native_fetch" => "/v1/tools/fetch",
        _ => ep,
    };
    let is_err = ev.status_code != 499 && (ev.status_code >= 400 || ev.error_kind.is_some());
    let (err_cat, user_err_msg) = if is_err {
        let (cat, msg) = crate::pipeline::sanitize_user_error(
            ev.status_code,
            ev.error_kind.as_deref(),
            ev.upstream_error_message.as_deref(),
        );
        (Some(cat), Some(msg))
    } else {
        (None, None)
    };
    let cost = &ev.cost;
    let unit_price = |component: i64, tokens: u64| {
        if is_err || ev.is_self_account || tokens == 0 {
            return None;
        }
        cost.settled_component_nano(component as f64)
            .map(|charge| charge * 1_000_000.0 / tokens as f64)
    };
    let original_unit_price = |component: i64, tokens: u64| {
        if is_err || ev.is_self_account || tokens == 0 {
            return None;
        }
        Some(component as f64 * 1_000_000.0 / tokens as f64)
    };
    let mut obj = json!({
        "id": ev.request_id,
        "created_at": event_timestamp(ev),
        "model": ev.model,
        "api_key_name": ev.api_key_name,
        "group_id": gid,
        "group_name": gname,
        "endpoint": ep,
        "request_type": req_type,
        "request_mode": request_mode,
        "reasoning_effort": ev.reasoning_effort,
        "ingress_protocol": protocol_slug(ev.ingress_protocol),
        "upstream_protocol": protocol_slug(ev.upstream_protocol),
        "execution_path": execution_path_slug(ev.execution_path),
        "billing_type": billing_type,
        "status_code": ev.status_code,
        "error_kind": ev.error_kind.as_ref().filter(|_| ev.status_code != 499),
        "error_category": err_cat,
        "user_error_message": user_err_msg,
        "uncached_input_tokens": ev.usage.uncached_input_tokens,
        "cache_read_tokens": ev.usage.cache_read_tokens,
        "cache_write_5m_tokens": ev.usage.cache_write_5m_tokens,
        "cache_write_1h_tokens": ev.usage.cache_write_1h_tokens,
        "output_tokens": ev.usage.output_tokens,
        "reasoning_tokens": ev.usage.reasoning_tokens,
        "image_count": ev.usage.image_count,
        "cache_hit_rate": ev.usage.cache_hit_rate(),
        "ttft_ms": ev.metrics.ttft_ms,
        "total_duration_ms": ev.metrics.total_duration_ms,
        "tps": ev.metrics.tps(&ev.usage),
        "cost_nano_cny": ev.cost.total_nano_cny,
        "base_cost_nano_cny": ev.cost.base_nano_cny,
        "input_cost_nano_cny": ev.cost.input_nano_cny,
        "cache_read_cost_nano_cny": ev.cost.cache_read_nano_cny,
        "cache_write_cost_nano_cny": ev.cost.cache_write_nano_cny,
        "output_cost_nano_cny": ev.cost.output_nano_cny,
        "input_unit_price_per_m_nano_cny": unit_price(cost.input_nano_cny, ev.usage.uncached_input_tokens),
        "output_unit_price_per_m_nano_cny": unit_price(cost.output_nano_cny, ev.usage.billable_output_tokens()),
        "image_cost_nano_cny": ev.cost.image_nano_cny,
        "group_multiplier_bps": ev.cost.group_multiplier_bps,
        "user_multiplier_bps": ev.cost.user_multiplier_bps,
    });
    obj["reward_tokens"] = json!(cost.reward_tokens);
    obj["reward_discount_nano_cny"] = json!(cost.reward_discount_nano_cny);
    obj["failover_compensated"] = json!(ev.failover_compensated);
    obj["compensated_cost_nano_cny"] = json!(ev.compensated_cost_nano_cny);
    obj["billing_service_tier"] = json!(cost.billing_service_tier);
    obj["service_tier_multiplier_bps"] = json!(cost.service_tier_multiplier_bps);
    obj["web_search_calls"] = json!(ev.usage.web_search_calls);
    obj["web_search_cost_nano_cny"] = json!(cost.web_search_nano_cny);
    obj["web_fetch_calls"] = json!(cost.web_fetch_calls);
    obj["web_fetch_cost_nano_cny"] = json!(cost.web_fetch_nano_cny);
    if is_err {
        let kind = ev.error_kind.as_deref();
        let message = ev.upstream_error_message.as_deref();
        obj["error_source"] = json!(crate::pipeline::request_error_source(ev.account_id, ev.status_code, kind, message));
        obj["affects_channel_availability"] = json!(crate::pipeline::logged_failure_affects_availability(ev.account_id, ev.status_code, kind, message));
        if let Some(original) = crate::pipeline::user_error_original(ev) {
            obj["user_error_original"] = original;
        }
    }
    obj["input_original_unit_price_per_m_nano_cny"] = json!(original_unit_price(
        cost.input_nano_cny,
        ev.usage.uncached_input_tokens
    ));
    obj["output_original_unit_price_per_m_nano_cny"] = json!(original_unit_price(
        cost.output_nano_cny,
        ev.usage.billable_output_tokens()
    ));
    if !is_err && !ev.is_self_account && let Some(pricing) = &labels.original_price_catalog {
        let group_id = ev.group_id.to_string();
        let group = labels.price_groups.iter().find(|group| group.id == group_id);
        if let Ok(model) = crate::state::group_billing_model(pricing, group, &group_id, &ev.model)
            && let Ok(rule) = pricing.resolve_user_rule(model, Some(&group_id))
            && let Some(display) = rule.original_price_display
        {
            obj["original_price_display"] = json!(display);
        }
    }
    if include_all && let Some(map) = obj.as_object_mut() {
        let tid = ev.tenant_id.to_string();
        let (uname, email) = labels.tenants
            .get(&tid)
            .cloned()
            .unwrap_or_else(|| (tid.clone(), String::new()));
        let acc_id = ev.account_id.map(|id| id.to_string());
        let acc_name = acc_id
            .as_ref()
            .and_then(|aid| labels.accounts.get(aid))
            .cloned();
        map.insert("tenant_id".to_string(), json!(tid));
        map.insert("username".to_string(), json!(uname));
        map.insert("email".to_string(), json!(email));
        map.insert("account_id".to_string(), json!(acc_id));
        map.insert("account_name".to_string(), json!(acc_name));
        if aggregated_stream {
            map.insert("aggregated_stream".to_string(), json!(true));
        }
        map.insert(
            "upstream_cost_nano_cny".to_string(),
            json!(ev.upstream_cost_nano_cny),
        );
        map.insert("profit_nano_cny".to_string(), json!(ev.profit_nano_cny));
        if ev.a6_cost_pending {
            map.insert("a6_cost_pending".to_string(), json!(true));
        }
        if is_err {
            map.insert("upstream_status_code".to_string(), json!(
                if ev.account_id.is_some() && ev.status_code != 499 { ev.upstream_status_code } else { None }
            ));
            map.insert(
                "upstream_error_message".to_string(),
                json!(
                    ev.upstream_error_message
                        .clone()
                        .or_else(|| ev.error_kind.clone())
                        .unwrap_or_else(|| format!("HTTP {}", ev.status_code))
                ),
            );
            map.insert(
                "upstream_error_detail".to_string(),
                json!(ev.upstream_error_detail.clone()),
            );
        }
    }
    obj
}

#[derive(Default)]
struct DimAgg {
    requests: u64,
    tokens: u64,
    actual_nano: i64,
    standard_nano: i64,
}
#[derive(Clone, Default)]
struct SeriesAgg {
    requests: u64,
    cache_read_tokens: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_write_tokens: u64,
    total_tokens: u64,
    actual_nano: i64,
}
#[derive(Default)]
struct UserAgg {
    requests: u64,
    ok_requests: u64,
    tokens: u64,
    actual_nano: i64,
    standard_nano: i64,
}

#[derive(Default)]
struct UsageRollups {
    by_model: HashMap<String, DimAgg>,
    by_group: HashMap<(String, String), DimAgg>,
    by_endpoint: HashMap<String, DimAgg>,
    by_user: HashMap<String, UserAgg>,
    series: BTreeMap<i64, SeriesAgg>,
    heatmap: Vec<SeriesAgg>,
}

struct UsageLabels {
    groups: HashMap<String, String>,
    reward_keys: HashSet<Uuid>,
    tenants: HashMap<String, (String, String)>,
    accounts: HashMap<String, String>,
    original_price_catalog: Option<refract_store::PricingCatalog>,
    price_groups: Vec<GroupConfig>,
}

impl UsageLabels {
    fn filter_options(
        models: impl IntoIterator<Item = String>,
        groups: HashSet<(String, String)>,
    ) -> Value {
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        json!({
            "models": models.into_iter().collect::<Vec<_>>(),
            "groups": groups.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
        })
    }
}

impl UsageQuery {
    fn pagination(&self) -> (usize, usize) {
        (
            self.page.unwrap_or(1).max(1),
            self.page_size.unwrap_or(20).clamp(1, 100),
        )
    }
}

fn usage_search(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_lowercase)
}

fn usage_filter(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|value| !value.is_empty() && *value != "all")
}

fn usage_filter_kind(value: &Option<String>, positive: &str, negative: &str) -> Option<bool> {
    match usage_filter(value) {
        Some(value) if value == positive => Some(true),
        Some(value) if value == negative => Some(false),
        _ => None,
    }
}

static USAGE_REPORT_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn postgres_usage_report(
    pg: &refract_store::PgStore,
    q: &UsageQuery,
    view: UsageView,
    window: &UsageWindow,
    tenant: Option<Uuid>,
    labels: &UsageLabels,
) -> Result<Value, CanonicalError> {
    let include_all = tenant.is_none();
    let user = usage_search(&q.user_q).filter(|_| include_all);
    let account = usage_search(&q.account_q).filter(|_| include_all);
    let key = usage_search(&q.api_key_q);
    let group = usage_filter(&q.group_id);
    let self_account = group == Some(SELF_ACCOUNT_USAGE_GROUP) || group == Some("自建账号");
    let users = user.as_ref().map(|needle| {
        labels
            .tenants
            .iter()
            .filter(|(_, (name, email))| {
                name.to_lowercase().contains(needle) || email.to_lowercase().contains(needle)
            })
            .filter_map(|(id, _)| Uuid::parse_str(id).ok())
            .collect::<Vec<_>>()
    });
    let accounts = account.as_ref().map(|needle| {
        labels
            .accounts
            .iter()
            .filter(|(_, name)| name.to_lowercase().contains(needle))
            .filter_map(|(id, _)| Uuid::parse_str(id).ok())
            .collect::<Vec<_>>()
    });
    let reward_group = matches!(group, Some(REWARD_USAGE_GROUP | "签到奖励"));
    let reward_keys: Vec<_> = labels.reward_keys.iter().copied().collect();
    let groups = group.filter(|_| !reward_group).map(|needle| {
        let mut groups: Vec<_> = labels
            .groups
            .iter()
            .filter(|(id, name)| *id == needle || *name == needle)
            .filter_map(|(id, _)| Uuid::parse_str(id).ok())
            .collect();
        groups.extend(
            Uuid::parse_str(needle)
                .ok()
                .filter(|id| id.to_string() == needle),
        );
        if needle == "未设置" && !labels.groups.contains_key(&Uuid::nil().to_string()) {
            groups.push(Uuid::nil());
        }
        groups
    });
    let protocol = usage_filter(&q.protocol).map(|name| {
        Protocol::ALL
            .into_iter()
            .find(|protocol| protocol.id() == name)
            .map(|protocol| format!("{protocol:?}"))
            .unwrap_or_default()
    });
    let filter = UsageLogFilter {
        tenant,
        start: window.start,
        end: window.end,
        users: users.as_deref(),
        match_tenant_id: user.as_deref(),
        accounts: accounts.as_deref(),
        groups: groups.as_deref(),
        self_account,
        reward_filter: group.map(|_| reward_group),
        reward_keys: &reward_keys,
        key_name: key.as_deref(),
        model: usage_filter(&q.model),
        success: usage_filter_kind(&q.status, "ok", "err"),
        image_request: usage_filter_kind(&q.request_type, "image", "chat"),
        protocol: protocol.as_deref(),
        image_billing: usage_filter_kind(&q.billing_type, "image", "token"),
        execution_path: usage_filter(&q.execution_path)
            .filter(|_| include_all)
            .map(|path| match path {
                "fast_path" => "FastPath",
                "ir_path" => "IrPath",
                _ => "",
            }),
    };

    if !matches!(view, UsageView::Summary) {
        let (page, size) = q.pagination();
        let offset = i64::try_from((page - 1).saturating_mul(size)).unwrap_or(i64::MAX);
        let events = pg
            .usage_page(
                &filter,
                matches!(view, UsageView::Details),
                size as i64,
                offset,
            )
            .await?;
        let items: Vec<_> = events
            .iter()
            .rev()
            .map(|event| {
                serialize_usage_row(event, labels, include_all)
            })
            .collect();
        return Ok(json!({ "items": items }));
    }

    let _permit = USAGE_REPORT_READS.acquire().await.ok();
    let (rows, options) = tokio::try_join!(
        pg.usage_rollups(&filter, window.sql_bounds()),
        pg.usage_filter_options(&filter),
    )?;
    let mut models = std::collections::BTreeSet::new();
    let mut groups = HashSet::new();
    for option in options {
        if let Some(model) = option.model {
            models.insert(model);
        } else {
            groups.insert(usage_group(
                &option.group_id.unwrap_or(Uuid::nil()),
                option.is_self_account == Some(true),
                option.is_reward == Some(true),
                &labels.groups,
            ));
        }
    }

    let total = rows
        .iter()
        .find(|row| row.dimension == "total")
        .ok_or_else(|| CanonicalError::new(ErrorKind::Internal, 500, "用量汇总暂时不可用"))?;
    let total_tokens = |row: &refract_store::usage_report::UsageRollup| {
        (row.input_tokens + row.cache_read_tokens + row.cache_write_tokens + row.output_tokens)
            as u64
    };
    let summary = json!({
        "total_requests": total.successes,
        "error_requests": total.errors,
        "detail_count": total.matching - total.errors,
        "error_count": total.errors,
        "total_tokens": total_tokens(total),
        "input_tokens": total.input_tokens,
        "output_tokens": total.output_tokens,
        "cache_read_tokens": total.cache_read_tokens,
        "cache_write_tokens": total.cache_write_tokens,
        "actual_cost_nano_cny": total.actual_cost,
        "standard_cost_nano_cny": total.standard_cost,
        "avg_duration_ms": total.duration_sum.checked_div(total.successes),
        "avg_ttft_ms": total.first_token_sum.checked_div(total.first_token_count),
        "avg_cache_hit_rate": if total.successes > 0 { total.hit_sum / total.successes as f64 } else { 0.0 },
    });
    let mut rollups = UsageRollups {
        series: window.series_bins(total.matching > 0),
        heatmap: vec![SeriesAgg::default(); window.heatmap.count],
        ..UsageRollups::default()
    };
    for row in rows {
        let tokens = total_tokens(&row);
        let requests = row.successes as u64;
        let dim = DimAgg {
            requests,
            tokens,
            actual_nano: row.actual_cost,
            standard_nano: row.standard_cost,
        };
        let chart = SeriesAgg {
            requests: (row.successes + row.errors) as u64,
            cache_read_tokens: row.cache_read_tokens as u64,
            input_tokens: row.input_tokens as u64,
            output_tokens: row.output_tokens as u64,
            cache_write_tokens: row.cache_write_tokens as u64,
            total_tokens: tokens,
            actual_nano: row.actual_cost,
        };
        match row.dimension.as_str() {
            "model" if requests > 0 => {
                rollups.by_model.insert(row.model.unwrap_or_default(), dim);
            }
            "group" if requests > 0 => {
                let group = usage_group(
                    &row.group_id.unwrap_or(Uuid::nil()),
                    row.is_self_account == Some(true),
                    row.is_reward == Some(true),
                    &labels.groups,
                );
                rollups.by_group.insert(group, dim);
            }
            "protocol" if requests > 0 => {
                let protocol = match row.protocol.as_deref() {
                    Some("OpenAiResponses") => Protocol::OpenAiResponses,
                    Some("AnthropicMessages") => Protocol::AnthropicMessages,
                    Some("GeminiGenAi") => Protocol::GeminiGenAi,
                    Some("OpenAiImage" | "GeminiImage") => Protocol::OpenAiImage,
                    _ => Protocol::OpenAiChat,
                };
                let (endpoint, _) = protocol_endpoint_and_type(protocol);
                let agg = rollups.by_endpoint.entry(endpoint.to_owned()).or_default();
                agg.requests += dim.requests;
                agg.tokens += dim.tokens;
                agg.actual_nano += dim.actual_nano;
                agg.standard_nano += dim.standard_nano;
            }
            "tenant" if chart.requests > 0 => {
                rollups.by_user.insert(
                    row.tenant_id.unwrap_or_default().to_string(),
                    UserAgg {
                        requests: chart.requests,
                        ok_requests: requests,
                        tokens,
                        actual_nano: row.actual_cost,
                        standard_nano: row.standard_cost,
                    },
                );
            }
            "trend" if chart.requests > 0 => {
                rollups
                    .series
                    .insert(row.trend_bucket.unwrap_or_default() / 1000, chart);
            }
            "heatmap" => {
                if let Some(cell) = row
                    .heatmap_bucket
                    .and_then(|index| rollups.heatmap.get_mut(index as usize))
                {
                    *cell = chart;
                }
            }
            _ => {}
        }
    }
    Ok(format_usage_report(
        window,
        rollups,
        &labels.tenants,
        UsageLabels::filter_options(models, groups),
        summary,
    ))
}

fn format_usage_report(
    window: &UsageWindow,
    rollups: UsageRollups,
    tenant_meta: &HashMap<String, (String, String)>,
    filter_options: Value,
    summary: Value,
) -> Value {
    let mut by_model: Vec<(u64, Value)> = rollups
        .by_model
        .into_iter()
        .map(|(model, agg)| {
            (
                agg.tokens.max(agg.requests),
                json!({
                    "model": model,
                    "requests": agg.requests,
                    "tokens": agg.tokens,
                    "actual_cost_nano_cny": agg.actual_nano,
                    "standard_cost_nano_cny": agg.standard_nano,
                }),
            )
        })
        .collect();
    by_model.sort_by_key(|x| std::cmp::Reverse(x.0));

    let mut by_group: Vec<(u64, Value)> = rollups
        .by_group
        .into_iter()
        .map(|((group_id, group_name), agg)| {
            (
                agg.tokens.max(agg.requests),
                json!({
                    "group_id": group_id,
                    "group_name": group_name,
                    "requests": agg.requests,
                    "tokens": agg.tokens,
                    "actual_cost_nano_cny": agg.actual_nano,
                    "standard_cost_nano_cny": agg.standard_nano,
                }),
            )
        })
        .collect();
    by_group.sort_by_key(|x| std::cmp::Reverse(x.0));

    let mut by_endpoint: Vec<(u64, Value)> = rollups
        .by_endpoint
        .into_iter()
        .map(|(endpoint, agg)| {
            (
                agg.tokens.max(agg.requests),
                json!({
                    "endpoint": endpoint,
                    "requests": agg.requests,
                    "tokens": agg.tokens,
                    "actual_cost_nano_cny": agg.actual_nano,
                    "standard_cost_nano_cny": agg.standard_nano,
                }),
            )
        })
        .collect();
    by_endpoint.sort_by_key(|x| std::cmp::Reverse(x.0));

    let mut by_user_ranked: Vec<((i64, u64, u64), Value)> = rollups
        .by_user
        .into_iter()
        .map(|(tid, agg)| {
            let (username, email) = tenant_meta
                .get(&tid)
                .cloned()
                .unwrap_or_else(|| (tid.clone(), String::new()));
            let success_rate = if agg.requests > 0 {
                agg.ok_requests as f64 / agg.requests as f64
            } else {
                0.0
            };
            (
                (agg.actual_nano, agg.tokens, agg.requests),
                json!({
                    "tenant_id": tid,
                    "username": username,
                    "email": email,
                    "requests": agg.requests,
                    "ok_requests": agg.ok_requests,
                    "tokens": agg.tokens,
                    "actual_cost_nano_cny": agg.actual_nano,
                    "standard_cost_nano_cny": agg.standard_nano,
                    "success_rate": success_rate,
                }),
            )
        })
        .collect();
    by_user_ranked.sort_by_key(|x| std::cmp::Reverse(x.0));

    let series: Vec<Value> = rollups.series
        .into_iter()
        .filter_map(|(timestamp, s)| {
            let local = DateTime::from_timestamp(timestamp + window.offset, 0)?;
            Some(json!({
                "label": local.format(if window.trend_day { "%m-%d" } else { "%m-%d %H:%M" }).to_string(),
                "start_at": DateTime::from_timestamp(timestamp, 0),
                "requests": s.requests,
                "cache_read_tokens": s.cache_read_tokens,
                "input_tokens": s.input_tokens,
                "output_tokens": s.output_tokens,
                "cache_write_tokens": s.cache_write_tokens,
                "total_tokens": s.total_tokens,
                "actual_cost_cny": s.actual_nano as f64 / NANO_PER_CNY as f64,
            }))
        })
        .collect();

    let use_date_tick = window.use_date_tick;
    let heatmap_offset =
        chrono::FixedOffset::east_opt(window.offset as i32).expect("bounded timezone offset");
    let mut heatmap: Vec<Value> = Vec::with_capacity(window.heatmap.count);
    for (idx, cell) in rollups.heatmap.iter().enumerate() {
        let b_start = window.heatmap.boundary(idx);
        let b_end = window.heatmap.boundary(idx + 1);
        let b_start_local = b_start.with_timezone(&heatmap_offset);
        let b_end_local = b_end.with_timezone(&heatmap_offset);
        let date = b_start_local.format("%Y-%m-%d").to_string();
        let label = if use_date_tick {
            format!(
                "{} ~ {}",
                b_start_local.format("%m-%d %H:%M"),
                b_end_local.format("%m-%d %H:%M")
            )
        } else {
            format!(
                "{} ~ {}",
                b_start_local.format("%H:%M"),
                b_end_local.format("%H:%M")
            )
        };
        heatmap.push(json!({
            "key": format!("cell-{idx}"),
            "date": date,
            "start_at": b_start.to_rfc3339(),
            "end_at": b_end.to_rfc3339(),
            "label": label,
            "requests": cell.requests,
            "tokens": cell.total_tokens,
            "actual_cost_nano_cny": cell.actual_nano,
            "actual_cost_cny": (cell.actual_nano as f64 / NANO_PER_CNY as f64 * 10000.0).round() / 10000.0,
        }));
    }
    let heatmap_tick_times: Vec<_> = (0..=4)
        .map(|step| {
            window
                .heatmap
                .boundary((window.heatmap.count * step + 2) / 4)
        })
        .collect();
    let heatmap_ticks: Vec<String> = heatmap_tick_times
        .iter()
        .map(|instant| {
            let local_t = instant.with_timezone(&heatmap_offset);
            if use_date_tick {
                local_t.format("%m-%d %H:%M").to_string()
            } else {
                local_t.format("%H:%M").to_string()
            }
        })
        .collect();

    json!({
        "summary": summary,
        "by_model": by_model.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        "by_group": by_group.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        "by_endpoint": by_endpoint.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        "by_user": by_user_ranked.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        "heatmap": heatmap,
        "heatmap_ticks": heatmap_ticks,
        "heatmap_tick_times": heatmap_tick_times,
        "heatmap_granularity": if use_date_tick { "day" } else { "hour" },
        "filter_options": filter_options,
        "series": series,
    })
}

async fn user_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UsageQuery>,
) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let mut start_dt = q.start.as_deref().and_then(parse_query_datetime);
    let mut end_dt = q.end.as_deref().and_then(parse_query_datetime);
    let use_day = q.granularity.as_deref() == Some("day");

    let is_caller_admin = {
        let guard = state.records.read().await;
        guard
            .tenants
            .get(&snap.tenant_id)
            .is_some_and(|t| t.role == "admin")
    };
    let include_all = is_caller_admin && q.scope.as_deref() == Some("all");

    let original_price_catalog = if matches!(q.view, Some(UsageView::Summary)) {
        None
    } else {
        let pricing = state.cache.pricing_snapshot().await;
        pricing.has_usd_original_price().then_some(pricing)
    };
    let labels = {
        let guard = state.records.read().await;
        let g: HashMap<String, String> = guard
            .deleted_groups
            .values()
            .chain(guard.groups.iter())
            .map(|g| (g.id.clone(), g.name.clone()))
            .collect();
        let t = guard
            .tenants
            .iter()
            .filter(|_| include_all)
            .map(|(id, rec)| {
                (
                    id.to_string(),
                    (rec.username.clone(), rec.email.clone().unwrap_or_default()),
                )
            })
            .collect();
        let a = guard
            .accounts
            .iter()
            .filter(|_| include_all)
            .map(|(id, acc)| (id.clone(), acc.name.clone()))
            .collect();
        UsageLabels {
            groups: g,
            reward_keys: guard.api_keys.values()
                .filter(|key| key.reward_key && (include_all || key.tenant_id == snap.tenant_id))
                .map(|key| key.id).collect(),
            tenants: t,
            accounts: a,
            price_groups: if original_price_catalog.is_some() { guard.groups.clone() } else { Vec::new() },
            original_price_catalog,
        }
    };
    if let Some(view) = q.view {
        let end = end_dt.unwrap_or_else(Utc::now);
        let start = start_dt.unwrap_or_else(|| {
            end.checked_sub_signed(chrono::Duration::hours(24))
                .unwrap_or(end)
        });
        if start > end {
            return error_to_http_response(
                &CanonicalError::bad_request("开始日期不能晚于结束日期"),
                Protocol::OpenAiChat,
            );
        }
        start_dt = Some(start);
        end_dt = Some(end);
        if let Some(pg) = &state.pg {
            let window = UsageWindow::new(start, end, q.timezone_offset_minutes, use_day);
            return match postgres_usage_report(
                pg,
                &q,
                view,
                &window,
                (!include_all).then_some(snap.tenant_id),
                &labels,
            )
            .await
            {
                Ok(report) => Json(report).into_response(),
                Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
            };
        }
    }
    let UsageLabels {
        groups: group_names,
        tenants: tenant_meta,
        accounts: account_names,
        ..
    } = &labels;
    let usage_group =
        |ev: &RequestChargeEvent| usage_group(&ev.group_id, ev.is_self_account, crate::rewards::is_reward_usage(ev, &labels.reward_keys), group_names);

    let _report_slot = if state.pg.is_some() {
        USAGE_REPORT_READS.acquire().await.ok()
    } else {
        None
    };
    let persisted;
    let batches;
    let events: Box<dyn Iterator<Item = &RequestChargeEvent> + Send> = if let Some(pg) = &state.pg {
        persisted = match pg
            .load_request_events(
                (!include_all).then_some(snap.tenant_id),
                start_dt,
                end_dt,
                None,
            )
            .await
        {
            Ok(events) => events,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        };
        Box::new(persisted.iter())
    } else {
        batches = state.mem_logs.batches.lock().await;
        Box::new(batches.iter().flatten())
    };
    let range_scoped: Vec<&RequestChargeEvent> = events
        .filter(|ev| {
            (include_all || ev.tenant_id == snap.tenant_id)
                && ev.error_kind.as_deref() != Some(crate::pipeline::ROUTE_FAILOVER_KIND)
        })
        .filter(|ev| {
            let ts = event_timestamp(ev);
            if let Some(s) = start_dt
                && ts < s
            {
                return false;
            }
            if let Some(e) = end_dt
                && ts > e
            {
                return false;
            }
            true
        })
        .collect();

    let mut avail_models = std::collections::BTreeSet::new();
    let mut avail_group_entries = HashSet::new();
    let group_filter = usage_filter(&q.group_id);
    let visible = |event: &RequestChargeEvent| event.status_code != 499 || event.has_recorded_usage();
    let usage_detail = |event: &RequestChargeEvent| event.status_code == 499
        || (event.status_code < 400 && event.error_kind.is_none());
    for &ev in range_scoped.iter().filter(|event| visible(event)) {
        let group = usage_group(ev);
        if ev.status_code < 400 && ev.error_kind.is_none() && !ev.model.trim().is_empty()
            && group_filter.is_none_or(|filter| filter == group.0 || filter == group.1)
        {
            avail_models.insert(ev.model.clone());
        }
        avail_group_entries.insert(group);
    }
    let user_q = usage_search(&q.user_q).filter(|_| include_all);
    let api_key_q = usage_search(&q.api_key_q);
    let model_filter = usage_filter(&q.model);
    let account_q = usage_search(&q.account_q).filter(|_| include_all);
    let status_filter = usage_filter_kind(&q.status, "ok", "err");
    let request_type_filter = usage_filter_kind(&q.request_type, "image", "chat");
    let protocol_filter = usage_filter(&q.protocol);
    let billing_filter = usage_filter_kind(&q.billing_type, "image", "token");
    let exec_path_filter = usage_filter(&q.execution_path).filter(|_| include_all);

    let filtered: Vec<&RequestChargeEvent> = range_scoped
        .into_iter()
        .filter(|ev| {
            if !visible(ev) { return false; }
            if include_all && let Some(ref uq) = user_q {
                let tid = ev.tenant_id.to_string();
                let (uname, email) = tenant_meta
                    .get(&tid)
                    .map(|(u, e)| (u.to_lowercase(), e.to_lowercase()))
                    .unwrap_or_default();
                if !uname.contains(uq) && !email.contains(uq) && !tid.to_lowercase().contains(uq) {
                    return false;
                }
            }
            if let Some(ref kq) = api_key_q
                && !ev.api_key_name.to_lowercase().contains(kq)
            {
                return false;
            }
            if let Some(mf) = model_filter
                && ev.model != mf
            {
                return false;
            }
            if let Some(gf) = group_filter {
                let (gid, gname) = usage_group(ev);
                if gid != gf && gname != gf {
                    return false;
                }
            }
            if include_all && let Some(ref aq) = account_q {
                let acc_name = ev
                    .account_id
                    .and_then(|aid| account_names.get(&aid.to_string()))
                    .map(|n| n.to_lowercase())
                    .unwrap_or_default();
                if !acc_name.contains(aq) {
                    return false;
                }
            }
            if let Some(sf) = status_filter && sf != usage_detail(ev) {
                return false;
            }
            if let Some(rf) = request_type_filter {
                let is_img = matches!(
                    ev.ingress_protocol,
                    Protocol::OpenAiImage | Protocol::GeminiImage
                ) || ev.usage.image_count > 0;
                if rf != is_img {
                    return false;
                }
            }
            if let Some(pf) = protocol_filter
                && protocol_slug(ev.ingress_protocol) != pf
            {
                return false;
            }
            if let Some(bf) = billing_filter {
                let is_img_bill = ev.usage.image_count > 0 || ev.cost.image_nano_cny > 0;
                if bf != is_img_bill {
                    return false;
                }
            }
            if include_all
                && let Some(ef) = exec_path_filter
                && execution_path_slug(ev.execution_path) != ef
            {
                return false;
            }
            true
        })
        .collect();

    let serialize_row = |ev: &&RequestChargeEvent| {
        serialize_usage_row(ev, &labels, include_all)
    };
    if let Some(view @ (UsageView::Details | UsageView::Errors)) = q.view {
        let (page, size) = q.pagination();
        let mut records = filtered
            .iter()
            .copied()
            .filter(|event| usage_detail(event) == matches!(view, UsageView::Details))
            .collect::<Vec<_>>();
        records.sort_unstable_by_key(|event| {
            std::cmp::Reverse((event_timestamp(event), event.request_id))
        });
        let items: Vec<_> = records
            .iter()
            .skip((page - 1).saturating_mul(size))
            .take(size)
            .map(serialize_row)
            .collect();
        return Json(json!({ "items": items })).into_response();
    }

    let mut total_requests = 0u64;
    let mut error_requests = 0u64;
    let mut total_tokens = 0u64;
    let mut sum_input = 0u64;
    let mut sum_output = 0u64;
    let mut sum_cache_read = 0u64;
    let mut sum_cache_write = 0u64;
    let mut actual_cost_nano = 0i64;
    let mut standard_cost_nano = 0i64;
    let mut dur_sum = 0u64;
    let mut ttft_sum = 0u64;
    let mut ttft_cnt = 0u64;
    let mut hit_sum = 0.0f64;

    let mut by_model_map: HashMap<String, DimAgg> = HashMap::new();
    let mut by_group_map: HashMap<(String, String), DimAgg> = HashMap::new();
    let mut by_endpoint_map: HashMap<String, DimAgg> = HashMap::new();
    let mut by_user_map: HashMap<String, UserAgg> = HashMap::new();

    let raw_end = end_dt.unwrap_or_else(Utc::now);
    let raw_start = start_dt.unwrap_or_else(|| {
        filtered
            .iter()
            .map(|ev| event_timestamp(ev))
            .min()
            .unwrap_or_else(|| raw_end - chrono::Duration::hours(24))
    });
    let window = UsageWindow::new(raw_start, raw_end, q.timezone_offset_minutes, use_day);
    let mut series_map = window.series_bins(!filtered.is_empty());
    let mut heatmap_buckets = vec![SeriesAgg::default(); window.heatmap.count];

    for &ev in &filtered {
        if ev.error_kind.as_deref() == Some(crate::pipeline::ROUTE_FAILOVER_KIND) {
            continue;
        }
        let in_t = ev.usage.uncached_input_tokens;
        let cr_t = ev.usage.cache_read_tokens;
        let cw_t = ev.usage.cache_write_5m_tokens + ev.usage.cache_write_1h_tokens;
        let out_t = ev.usage.output_tokens;
        let ev_tokens = in_t + cr_t + cw_t + out_t;
        let is_ok = ev.status_code < 400 && ev.error_kind.is_none();

        if is_ok || ev.status_code == 499 {
            total_tokens += ev_tokens;
            sum_input += in_t;
            sum_output += out_t;
            sum_cache_read += cr_t;
            sum_cache_write += cw_t;
        }
        if is_ok {
            total_requests += 1;
            dur_sum += ev.metrics.total_duration_ms;
            if let Some(ttft) = ev.metrics.ttft_ms {
                ttft_sum += ttft;
                ttft_cnt += 1;
            }
            hit_sum += ev.usage.cache_hit_rate();
        } else if ev.status_code != 499 {
            error_requests += 1;
        }

        actual_cost_nano += ev.cost.total_nano_cny;
        standard_cost_nano += ev.cost.base_nano_cny;
        if is_ok || ev.status_code == 499 || ev.cost.total_nano_cny != 0 {
            let m = by_model_map.entry(ev.model.clone()).or_default();
            m.requests += u64::from(is_ok);
            m.tokens += ev_tokens;
            m.actual_nano += ev.cost.total_nano_cny;
            m.standard_nano += ev.cost.base_nano_cny;

            let (gid, gname) = usage_group(ev);
            let g = by_group_map.entry((gid, gname)).or_default();
            g.requests += u64::from(is_ok);
            g.tokens += ev_tokens;
            g.actual_nano += ev.cost.total_nano_cny;
            g.standard_nano += ev.cost.base_nano_cny;

            let (ep, _) = protocol_endpoint_and_type(ev.ingress_protocol);
            let e = by_endpoint_map.entry(ep.to_string()).or_default();
            e.requests += u64::from(is_ok);
            e.tokens += ev_tokens;
            e.actual_nano += ev.cost.total_nano_cny;
            e.standard_nano += ev.cost.base_nano_cny;
        }

        if include_all {
            let u = by_user_map.entry(ev.tenant_id.to_string()).or_default();
            u.requests += 1;
            if is_ok {
                u.ok_requests += 1;
            }
            u.tokens += ev_tokens;
            u.actual_nano += ev.cost.total_nano_cny;
            u.standard_nano += ev.cost.base_nano_cny;
        }

        let s = series_map
            .entry(window.trend_bucket(event_timestamp(ev)))
            .or_default();
        s.requests += 1;
        s.cache_read_tokens += cr_t;
        s.input_tokens += in_t;
        s.output_tokens += out_t;
        s.cache_write_tokens += cw_t;
        s.total_tokens += ev_tokens;
        s.actual_nano += ev.cost.total_nano_cny;

        let idx = window.heatmap.index(event_timestamp(ev));
        let hb = &mut heatmap_buckets[idx];
        hb.requests += 1;
        hb.total_tokens += ev_tokens;
        hb.actual_nano += ev.cost.total_nano_cny;
    }

    let limit = q.limit.unwrap_or(500).min(2000);
    let rollups = UsageRollups {
        by_model: by_model_map,
        by_group: by_group_map,
        by_endpoint: by_endpoint_map,
        by_user: by_user_map,
        series: series_map,
        heatmap: heatmap_buckets,
    };
    let filter_options = UsageLabels::filter_options(avail_models, avail_group_entries);
    let mut report = format_usage_report(
        &window,
        rollups,
        tenant_meta,
        filter_options,
        json!({
            "total_requests": total_requests,
            "error_requests": error_requests,
            "total_tokens": total_tokens,
            "input_tokens": sum_input,
            "output_tokens": sum_output,
            "cache_read_tokens": sum_cache_read,
            "cache_write_tokens": sum_cache_write,
            "actual_cost_nano_cny": actual_cost_nano,
            "standard_cost_nano_cny": standard_cost_nano,
            "avg_duration_ms": dur_sum.checked_div(total_requests),
            "avg_ttft_ms": ttft_sum.checked_div(ttft_cnt),
            "avg_cache_hit_rate": if total_requests > 0 { hit_sum / total_requests as f64 } else { 0.0 },
        }),
    );
    if q.view.is_none() {
        report["items"] = json!(
            filtered
                .iter()
                .copied()
                .rev()
                .filter(|event| usage_detail(event))
                .take(limit)
                .map(|event| serialize_row(&event))
                .collect::<Vec<_>>()
        );
        report["error_items"] = json!(
            filtered
                .iter()
                .copied()
                .rev()
                .filter(|event| !usage_detail(event))
                .take(limit)
                .map(|event| serialize_row(&event))
                .collect::<Vec<_>>()
        );
    } else {
        report["summary"]["detail_count"] = json!(filtered.iter().filter(|event| usage_detail(event)).count());
        report["summary"]["error_count"] =
            json!(filtered.iter().filter(|event| !usage_detail(event)).count());
    }
    Json(report).into_response()
}

async fn user_analytics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let now = Utc::now();
    let start = now - chrono::Duration::days(7);
    let records = if let Some(pg) = &state.pg {
        match pg.load_request_events(Some(snap.tenant_id), Some(start), Some(now), None).await {
            Ok(records) => records,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else {
        state.mem_logs.batches.lock().await.iter().flatten()
            .filter(|ev| ev.tenant_id == snap.tenant_id && event_timestamp(ev) >= start)
            .cloned().collect()
    };
    let events: Vec<_> = records.iter().filter(|ev| ev.status_code < 400 && ev.error_kind.is_none()).collect();
    let (summary, series, by_model, by_protocol) = aggregate_events(&events);
    Json(json!({
        "summary": summary,
        "series": series,
        "by_model": by_model.into_iter().take(8).collect::<Vec<_>>(),
        "by_protocol": by_protocol,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct RedeemReq {
    code: String,
}

async fn user_redeem(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RedeemReq>,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };

    let code_hash = hash_secret(req.code.trim());
    let mut guard = state.records.write().await;
    let Some(code_rec) = guard.redeem_codes.get_mut(&code_hash) else {
        drop(guard);
        if let Some(pg) = &state.pg {
            return match pg.redeem_code(snap.tenant_id, &req.code).await {
                Ok(res) => {
                    state.cache.invalidate_all().await;
                    Json(res).into_response()
                }
                Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
            };
        }
        return error_to_http_response(
            &CanonicalError::bad_request("兑换码不存在，请核对后重试"),
            Protocol::OpenAiChat,
        );
    };
    if code_rec.used_by_tenant_id.is_some() {
        return error_to_http_response(
            &CanonicalError::bad_request("该兑换码已被核销使用"),
            Protocol::OpenAiChat,
        );
    }
    if code_rec.destroyed_at.is_some() {
        return error_to_http_response(
            &CanonicalError::bad_request("该兑换码已销毁"),
            Protocol::OpenAiChat,
        );
    }
    let amount = code_rec.amount_nano_cny;
    code_rec.used_by_tenant_id = Some(snap.tenant_id);
    code_rec.used_at = Some(chrono::Utc::now());
    code_rec.sealed_code = None;

    let new_bal = if let Some(t) = guard.tenants.get_mut(&snap.tenant_id) {
        t.adjust_balance(amount);
        t.balance_nano_cny
    } else {
        amount
    };
    let (tenant_email, tenant_username) = guard
        .tenants
        .get(&snap.tenant_id)
        .map(|t| (t.email.clone(), t.username.clone()))
        .unwrap_or_default();
    let ref_id = format!("redeem:{}", Uuid::now_v7());
    guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
        id: Uuid::now_v7(),
        tenant_id: snap.tenant_id,
        delta_nano_cny: amount,
        balance_after_nano_cny: new_bal,
        kind: "redeem".to_string(),
        reason: "卡密兑换充值".to_string(),
        ref_id: ref_id.clone(),
        created_at: chrono::Utc::now(),
    });
    let site_for_mail = guard.site_settings.clone();
    drop(guard);
    if let Some(pg) = &state.pg {
        let _ = pg.redeem_code(snap.tenant_id, &req.code).await;
    }
    state.persist_site_state().await;
    state.cache.invalidate_all().await;
    if let Some(email) = tenant_email {
        spawn_recharge_email_notification(
            site_for_mail,
            email,
            tenant_username,
            amount,
            new_bal,
            "卡密兑换",
            ref_id,
        );
    }
    Json(json!({
        "tenant_id": snap.tenant_id,
        "delta_nano_cny": amount,
        "balance_after_nano_cny": new_bal,
        "balance_cny": nano_to_cny_string(new_bal),
    }))
    .into_response()
}

fn collect_payment_providers(
    pay: &crate::state::PaymentSettings,
    preferred_type: Option<&str>,
) -> Vec<PaymentProviderInstance> {
    let mut list: Vec<PaymentProviderInstance> = pay
        .providers
        .iter()
        .filter(|p| p.enabled && pay.enabled_provider_types.iter().any(|t| t == &p.provider_type))
        .filter(|p| preferred_type.is_none_or(|pt| p.provider_type == pt))
        .cloned()
        .collect();
    if list.is_empty()
        && pay.alipay_enabled
        && !pay.alipay_app_id.trim().is_empty()
        && preferred_type.is_none_or(|pt| pt == "alipay")
    {
        list.push(PaymentProviderInstance {
            id: "legacy-alipay".to_string(),
            name: "支付宝官方".to_string(),
            provider_type: "alipay".to_string(),
            enabled: true,
            allow_refund: true,
            app_id: pay.alipay_app_id.clone(),
            private_key: pay.alipay_private_key.clone(),
            public_key: pay.alipay_public_key.clone(),
            sandbox: pay.alipay_sandbox,
            weight: 100,
            endpoint_url: String::new(),
            merchant_id: String::new(),
            merchant_key: String::new(),
            private_key_set: !pay.alipay_private_key.is_empty(),
            merchant_key_set: false,
        });
    }
    list
}

fn select_payment_provider(
    pay: &crate::state::PaymentSettings,
    preferred_type: Option<&str>,
    rr_counter: &std::sync::atomic::AtomicUsize,
) -> Option<PaymentProviderInstance> {
    let list = collect_payment_providers(pay, preferred_type);
    if list.is_empty() {
        return None;
    }
    let idx = rr_counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if pay.load_balance_strategy == "weight" {
        let total_w: usize = list.iter().map(|p| p.weight.max(1) as usize).sum();
        if total_w > 0 {
            let mut pick = idx % total_w;
            for p in &list {
                let w = p.weight.max(1) as usize;
                if pick < w {
                    return Some(p.clone());
                }
                pick -= w;
            }
        }
    }
    Some(list[idx % list.len()].clone())
}

fn find_payment_provider(
    pay: &crate::state::PaymentSettings,
    provider_id: &str,
) -> Option<PaymentProviderInstance> {
    collect_payment_providers(pay, None)
        .into_iter()
        .find(|p| p.id == provider_id)
        .or_else(|| pay.providers.iter().find(|p| p.id == provider_id).cloned())
}

async fn settle_payment_order_paid(
    state: &AppState,
    out_trade_no: &str,
    trade_no: Option<&str>,
) -> Result<PaymentOrderRecord, CanonicalError> {
    settle_payment_order(state, Some(out_trade_no), trade_no, None).await?
        .ok_or_else(|| CanonicalError::bad_request("未找到对应充值订单"))
}

pub(crate) async fn settle_wechat_receipt(state: &AppState, receipt: &crate::wechat_payment::Receipt) -> bool {
    match settle_payment_order(state, None, Some(&receipt.id), Some(receipt)).await {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!("微信收款入账失败: {}", error.message);
            false
        }
    }
}

async fn settle_payment_order(
    state: &AppState,
    out_trade_no: Option<&str>,
    trade_no: Option<&str>,
    receipt: Option<&crate::wechat_payment::Receipt>,
) -> Result<Option<PaymentOrderRecord>, CanonicalError> {
    let mut mail_info: Option<(crate::state::SiteSettings, String, String, i64, i64, String, String)> =
        None;
    let settled = {
        let mut guard = state.records.write().await;
        let idx = if let Some(receipt) = receipt {
            if guard.payment_orders.iter().any(|order| order.trade_no.as_deref() == Some(&receipt.id))
                || guard.wechat_payment.unmatched.iter().any(|previous| previous.id == receipt.id)
            {
                drop(guard);
                persist_wechat_payment(state).await?;
                return Ok(None);
            }
            let mut candidates = guard.payment_orders.iter().enumerate().filter(|(_, order)| receipt.matches(order)
                && guard.tenants.contains_key(&order.tenant_id));
            match (candidates.next(), candidates.next()) {
                (Some((idx, _)), None) => idx,
                _ => {
                    let unmatched = &mut guard.wechat_payment.unmatched;
                    if unmatched.len() >= 5000 { unmatched.drain(..1000); }
                    unmatched.push(receipt.clone());
                    drop(guard);
                    persist_wechat_payment(state).await?;
                    return Ok(None);
                }
            }
        } else {
            guard.payment_orders.iter().position(|o| Some(o.out_trade_no.as_str()) == out_trade_no)
                .ok_or_else(|| CanonicalError::bad_request("未找到对应充值订单"))?
        };
        let cur_status = guard.payment_orders[idx].status.clone();
        if matches!(cur_status.as_str(), "paid" | "refunded" | "refunding") {
            return Ok(Some(guard.payment_orders[idx].clone()));
        }
        if cur_status != "pending" && !(receipt.is_some() && cur_status == "expired") {
            return Err(CanonicalError::bad_request(format!(
                "订单当前状态为 {cur_status}，无法完成入账"
            )));
        }

        let tenant_id = guard.payment_orders[idx].tenant_id;
        let out_trade_no = guard.payment_orders[idx].out_trade_no.clone();
        let amount_nano = guard.payment_orders[idx].amount_nano_cny;
        let provider_name = guard.payment_orders[idx].provider_name.clone();
        let now = Utc::now();
        guard.payment_orders[idx].status = "paid".to_string();
        if let Some(tn) = trade_no.filter(|s| !s.trim().is_empty()) {
            guard.payment_orders[idx].trade_no = Some(tn.trim().to_string());
        }
        guard.payment_orders[idx].paid_at = Some(receipt.map_or(now, |receipt| receipt.at));
        if guard.payment_orders[idx].wechat_collection.is_some() {
            guard.payment_orders[idx].qr_code = None;
        }
        let order_snapshot = guard.payment_orders[idx].clone();

        if let Some(t) = guard.tenants.get_mut(&tenant_id) {
            t.adjust_balance(amount_nano);
            let bal_after = t.balance_nano_cny;
            let t_email = t.email.clone();
            let t_name = t.username.clone();
            guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
                id: Uuid::now_v7(),
                tenant_id,
                delta_nano_cny: amount_nano,
                balance_after_nano_cny: bal_after,
                kind: "payment".to_string(),
                reason: format!("在线充值 ({provider_name})"),
                ref_id: format!("pay:{out_trade_no}"),
                created_at: now,
            });
            credit_payment_commission(&mut guard, &order_snapshot);
            if let Some(em) = t_email {
                mail_info = Some((
                    guard.site_settings.clone(),
                    em,
                    t_name,
                    amount_nano,
                    bal_after,
                    provider_name,
                    out_trade_no,
                ));
            }
        }
        order_snapshot
    };

    if receipt.is_none() && let Some(pg) = &state.pg
        && let Some(tn) = trade_no
    {
        let _ = pg.mark_alipay_order_paid(&settled.out_trade_no, tn).await;
    }
    state.cache.invalidate_all().await;
    if receipt.is_some() {
        persist_wechat_payment(state).await?;
    } else {
        state.persist_site_state().await;
    }
    if let Some((site, em, uname, delta, bal, method, order_no)) = mail_info {
        spawn_recharge_email_notification(site, em, uname, delta, bal, &method, order_no);
    }
    Ok(Some(settled))
}

async fn persist_wechat_payment(state: &AppState) -> Result<(), CanonicalError> {
    if state.persist_site_state_checked().await {
        Ok(())
    } else {
        Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "微信订单暂时无法保存"))
    }
}

#[derive(Deserialize)]
struct CreatePaymentOrderReq {
    amount_cny: f64,
    provider_type: Option<String>,
}

async fn user_create_payment_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreatePaymentOrderReq>,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    if !req.amount_cny.is_finite() || req.amount_cny <= 0.0 {
        return error_to_http_response(
            &CanonicalError::bad_request("请输入大于 0 的充值金额"),
            Protocol::OpenAiChat,
        );
    }
    let rounded_cny = (req.amount_cny * 100.0).round() / 100.0;
    let amount_nano = (rounded_cny * NANO_PER_CNY as f64).round() as i64;
    let amount_str = format!("{rounded_cny:.2}");
    if req.provider_type.as_deref() == Some(crate::wechat_payment::METHOD) {
        return create_wechat_payment_order(&state, snap.tenant_id, rounded_cny).await;
    }

    let (site, provider, username, email, pending_count) = {
        let mut guard = state.records.write().await;
        let now = Utc::now();
        for o in guard.payment_orders.iter_mut() {
            if o.status == "pending" && o.expires_at <= now {
                o.status = "expired".to_string();
                if o.wechat_collection.is_some() { o.qr_code = None; }
            }
        }
        let pay = &guard.site_settings.payment;
        let active_list = collect_payment_providers(pay, req.provider_type.as_deref());
        if !pay.enabled || active_list.is_empty() {
            return error_to_http_response(
                &CanonicalError::bad_request("管理员已关闭在线支付或未配置可用支付渠道"),
                Protocol::OpenAiChat,
            );
        }
        if rounded_cny < pay.alipay_min_amount_cny || rounded_cny > pay.alipay_max_amount_cny {
            return error_to_http_response(
                &CanonicalError::bad_request(format!(
                    "单笔充值金额需在 ¥{:.2} ~ ¥{:.2} 之间",
                    pay.alipay_min_amount_cny, pay.alipay_max_amount_cny
                )),
                Protocol::OpenAiChat,
            );
        }
        let pending = guard
            .payment_orders
            .iter()
            .filter(|o| o.tenant_id == snap.tenant_id && o.status == "pending")
            .count() as u32;
        if pending >= pay.max_pending_orders {
            return error_to_http_response(
                &CanonicalError::bad_request(format!(
                    "最多同时存在 {} 笔待支付订单，请先支付或取消后再发起",
                    pay.max_pending_orders
                )),
                Protocol::OpenAiChat,
            );
        }
        let Some(provider) = select_payment_provider(
            pay,
            req.provider_type.as_deref(),
            &state.payment_rr_counter,
        ) else {
            return error_to_http_response(
                &CanonicalError::bad_request("暂无匹配的可用支付服务商实例"),
                Protocol::OpenAiChat,
            );
        };
        let t = guard.tenants.get(&snap.tenant_id);
        let uname = t.map(|u| u.username.clone()).unwrap_or_else(|| "user".to_string());
        let uemail = t.and_then(|u| u.email.clone());
        (guard.site_settings.clone(), provider, uname, uemail, pending)
    };
    let _ = pending_count;

    let origin = extract_request_origin(&headers, &site.primary_api_url);
    let out_trade_no = format!("RF{}", Uuid::now_v7().simple());
    let subject = format!("{} 账户余额充值 ¥{}", site.site_name, amount_str);
    let notify_url = if provider.provider_type == "epay" {
        format!("{origin}/api/payments/epay/notify")
    } else if !site.payment.alipay_notify_url.trim().is_empty() {
        site.payment.alipay_notify_url.trim().to_string()
    } else {
        format!("{origin}/api/payments/alipay/notify")
    };
    let return_url = format!("{origin}/portal/balance");

    let client = reqwest::Client::new();
    let precreate = if provider.provider_type == "alipay" {
        payment::alipay_trade_precreate(
            &client,
            &provider,
            &notify_url,
            &out_trade_no,
            &subject,
            &amount_str,
        )
        .await
    } else if provider.provider_type == "epay" {
        payment::epay_create_order(
            &client,
            &provider,
            &payment::EpayOrderRequest {
                notify_url: &notify_url,
                return_url: &return_url,
                out_trade_no: &out_trade_no,
                subject: &subject,
                amount_cny: &amount_str,
                pay_type: "alipay",
            },
        )
        .await
    } else {
        Err(format!("暂不支持的支付类型：{}", provider.provider_type))
    };

    let res = match precreate {
        Ok(r) => r,
        Err(e) => {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, e),
                Protocol::OpenAiChat,
            );
        }
    };

    let now = Utc::now();
    let order = PaymentOrderRecord {
        id: Uuid::now_v7(),
        out_trade_no: out_trade_no.clone(),
        trade_no: None,
        tenant_id: snap.tenant_id,
        username,
        email,
        provider_id: provider.id,
        provider_name: provider.name,
        provider_type: provider.provider_type,
        amount_nano_cny: amount_nano,
        amount_cny: amount_str,
        wechat_collection: None,
        status: "pending".to_string(),
        qr_code: res.qr_code.clone(),
        pay_url: res.pay_url.clone(),
        notify_url,
        refund_amount_nano_cny: 0,
        refund_reason: None,
        refunded_at: None,
        force_refund: false,
        refund_error: None,
        created_at: now,
        paid_at: None,
        expires_at: now + chrono::Duration::minutes(15),
    };
    state.records.write().await.payment_orders.insert(0, order.clone());
    state.persist_site_state().await;

    Json(json!({
        "order": order,
        "qr_code": order.qr_code,
        "pay_url": order.pay_url,
    }))
    .into_response()
}

async fn user_wechat_payment_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = resolve_console_snapshot(&state, &headers).await { return response; }
    let guard = state.records.read().await;
    let pay = &guard.site_settings.payment;
    let configured = pay.enabled && pay.wechat_listener.enabled;
    ([(CACHE_CONTROL, "no-store")], Json(json!({"available": configured && state.wechat.available(&pay.wechat_listener.account_id).await}))).into_response()
}

async fn create_wechat_payment_order(state: &AppState, tenant_id: Uuid, amount: f64) -> Response {
    use crate::wechat_payment::{Collection, METHOD, allocate};
    let result = async {
        let mut guard = state.records.write().await;
        let pay = &guard.site_settings.payment;
        let settings = &pay.wechat_listener;
        if !pay.enabled || !settings.enabled || !state.wechat.available(&settings.account_id).await {
            return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "微信支付暂不可用，请选择其他支付方式"));
        }
        if amount < pay.alipay_min_amount_cny || amount > pay.alipay_max_amount_cny || !(0.01..=1_000_000.0).contains(&amount) {
            return Err(CanonicalError::bad_request("充值金额超出单笔充值范围"));
        }
        let now = Utc::now();
        let unpaid = guard.payment_orders.iter().filter(|order| order.tenant_id == tenant_id && order.status == "pending" && order.expires_at > now).count();
        if unpaid >= pay.max_pending_orders as usize {
            return Err(CanonicalError::bad_request("待支付订单已达上限，请先支付或取消现有订单"));
        }
        let tenant = guard.tenants.get(&tenant_id).filter(|tenant| tenant.active)
            .ok_or_else(|| CanonicalError::bad_request("未找到可充值的账户"))?;
        let requested = (amount * 100.0).round() as i64;
        let max_cents = (pay.alipay_max_amount_cny.min(1_000_000.0) * 100.0).round() as i64;
        let (cents, qr, fixed_qr) = allocate(settings, &guard.payment_orders, requested, max_cents, now)
            .ok_or_else(|| CanonicalError::bad_request("该金额暂时没有可用的微信收款码，请更换金额或支付方式"))?;
        let order = PaymentOrderRecord {
            id: Uuid::now_v7(), out_trade_no: format!("RF{}", Uuid::now_v7().simple()), trade_no: None,
            tenant_id, username: tenant.username.clone(), email: tenant.email.clone(),
            provider_id: METHOD.into(), provider_name: "微信扫码支付".into(), provider_type: METHOD.into(),
            amount_nano_cny: cents * (NANO_PER_CNY / 100), amount_cny: format!("{}.{:02}", cents / 100, cents % 100),
            wechat_collection: Some(Collection { account_id: settings.account_id.clone(), requested_nano_cny: requested * (NANO_PER_CNY/100), fixed_qr }),
            status: "pending".into(), qr_code: Some(qr.into()), pay_url: None, notify_url: String::new(),
            refund_amount_nano_cny: 0, refund_reason: None, refunded_at: None, force_refund: false, refund_error: None,
            created_at: now, paid_at: None, expires_at: now + chrono::Duration::minutes(i64::from(settings.timeout_minutes)),
        };
        guard.payment_orders.insert(0, order.clone());
        Ok(order)
    }.await;
    match result {
        Ok(order) => {
            if let Err(error) = persist_wechat_payment(state).await {
                state.records.write().await.payment_orders.retain(|pending| pending.id != order.id);
                return error_to_http_response(&error, Protocol::OpenAiChat);
            }
            Json(json!({"order": order, "qr_code": order.qr_code})).into_response()
        }
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

async fn user_get_payment_order(
    State(state): State<AppState>,
    Path(out_trade_no): Path<String>,
    headers: HeaderMap,
) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let is_admin = check_admin(&state, &headers).await.is_ok();
    let (mut order, provider_opt) = {
        let guard = state.records.read().await;
        let Some(o) = guard
            .payment_orders
            .iter()
            .find(|o| o.out_trade_no == out_trade_no && (is_admin || o.tenant_id == snap.tenant_id))
            .cloned()
        else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到对应充值订单"),
                Protocol::OpenAiChat,
            );
        };
        let p = find_payment_provider(&guard.site_settings.payment, &o.provider_id);
        (o, p)
    };

    if order.status == "pending" && Utc::now() > order.expires_at {
        let mut guard = state.records.write().await;
        if let Some(o) = guard.payment_orders.iter_mut().find(|o| o.out_trade_no == out_trade_no) {
            if o.status == "pending" && o.expires_at <= Utc::now() {
                o.status = "expired".to_string();
                if o.wechat_collection.is_some() { o.qr_code = None; }
            }
            order = o.clone();
        }
        drop(guard);
        state.persist_site_state().await;
    } else if order.status == "pending"
        && order.provider_type == "alipay"
        && let Some(provider) = provider_opt
    {
        let client = reqwest::Client::new();
        if let Ok(q) = payment::alipay_trade_query(&client, &provider, &out_trade_no).await
            && (q.trade_status == "TRADE_SUCCESS" || q.trade_status == "TRADE_FINISHED")
            && payment_amount_matches(q.total_amount.as_deref(), order.amount_nano_cny)
            && let Ok(updated) =
                settle_payment_order_paid(&state, &out_trade_no, q.trade_no.as_deref()).await
        {
            order = updated;
        }
    }

    Json(json!({ "order": order })).into_response()
}

async fn user_cancel_payment_order(
    State(state): State<AppState>,
    Path(out_trade_no): Path<String>,
    headers: HeaderMap,
) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };

    let pay_cfg = state.records.read().await.site_settings.payment.clone();
    if pay_cfg.cancel_rate_limit_enabled {
        let win_secs = match pay_cfg.cancel_rate_limit_window_unit.as_str() {
            "minute" => i64::from(pay_cfg.cancel_rate_limit_window_value.max(1)) * 60,
            "day" => i64::from(pay_cfg.cancel_rate_limit_window_value.max(1)) * 86_400,
            _ => i64::from(pay_cfg.cancel_rate_limit_window_value.max(1)) * 3_600,
        };
        let now_inst = std::time::Instant::now();
        let mut win = state.cancel_rate_windows.write().await;
        let q = win.entry(snap.tenant_id).or_default();
        if let Some(cutoff) = now_inst.checked_sub(std::time::Duration::from_secs(win_secs as u64)) {
            while q.front().is_some_and(|t| *t < cutoff) {
                q.pop_front();
            }
        }
        if q.len() >= pay_cfg.cancel_rate_limit_max_count as usize {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::RateLimited,
                    429,
                    "短时间内取消订单次数过多，请稍后再试",
                ),
                Protocol::OpenAiChat,
            );
        }
        q.push_back(now_inst);
    }

    let order = {
        let mut guard = state.records.write().await;
        let Some(o) = guard
            .payment_orders
            .iter_mut()
            .find(|o| o.out_trade_no == out_trade_no && o.tenant_id == snap.tenant_id)
        else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到可取消的订单"),
                Protocol::OpenAiChat,
            );
        };
        if o.status != "pending" {
            return error_to_http_response(
                &CanonicalError::bad_request("仅待支付订单可以取消"),
                Protocol::OpenAiChat,
            );
        }
        o.status = "cancelled".to_string();
        if o.wechat_collection.is_some() {
            o.qr_code = None;
        }
        o.clone()
    };
    state.persist_site_state().await;
    Json(json!({ "order": order })).into_response()
}

fn payment_amount_matches(raw: Option<&str>, expected_nano: i64) -> bool {
    let Some(raw) = raw.map(str::trim) else {
        return false;
    };
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > 9 {
        return false;
    }
    let fractional_nano = fraction.parse::<i64>().unwrap_or(0) * 10_i64.pow(9 - fraction.len() as u32);
    whole.parse::<i64>().ok()
        .and_then(|whole| whole.checked_mul(NANO_PER_CNY))
        .and_then(|whole| whole.checked_add(fractional_nano))
        == Some(expected_nano)
        && expected_nano > 0
}

async fn alipay_notify(
    State(state): State<AppState>,
    axum::Form(params): axum::Form<BTreeMap<String, String>>,
) -> Response {
    let out_trade_no = params.get("out_trade_no").map(String::as_str).unwrap_or("");
    let trade_status = params.get("trade_status").map(String::as_str).unwrap_or("");
    let trade_no = params.get("trade_no").map(String::as_str);
    if out_trade_no.is_empty() {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }

    let (order_opt, provider_opt) = {
        let guard = state.records.read().await;
        let ord = guard
            .payment_orders
            .iter()
            .find(|o| o.out_trade_no == out_trade_no)
            .cloned();
        let prov = ord
            .as_ref()
            .and_then(|o| find_payment_provider(&guard.site_settings.payment, &o.provider_id));
        (ord, prov)
    };
    let (Some(order), Some(provider)) = (order_opt, provider_opt) else {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    };
    if provider.provider_type != "alipay" || provider.public_key.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }
    match payment::verify_alipay_notify_params(&params, &provider.public_key) {
        Ok(true) => {}
        _ => return (StatusCode::BAD_REQUEST, "fail").into_response(),
    }
    if trade_status != "TRADE_SUCCESS" && trade_status != "TRADE_FINISHED" {
        return (StatusCode::OK, "success").into_response();
    }
    if !payment_amount_matches(params.get("total_amount").map(String::as_str), order.amount_nano_cny) {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }

    match settle_payment_order_paid(&state, out_trade_no, trade_no).await {
        Ok(_) => (StatusCode::OK, "success").into_response(),
        Err(_) => (StatusCode::BAD_REQUEST, "fail").into_response(),
    }
}

async fn handle_epay_notify_params(
    state: AppState,
    params: BTreeMap<String, String>,
) -> Response {
    let out_trade_no = params.get("out_trade_no").map(String::as_str).unwrap_or("");
    let trade_status = params.get("trade_status").map(String::as_str).unwrap_or("");
    let trade_no = params.get("trade_no").map(String::as_str);
    if out_trade_no.is_empty() {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }
    let (order_opt, provider_opt) = {
        let guard = state.records.read().await;
        let ord = guard
            .payment_orders
            .iter()
            .find(|o| o.out_trade_no == out_trade_no)
            .cloned();
        let prov = ord
            .as_ref()
            .and_then(|o| find_payment_provider(&guard.site_settings.payment, &o.provider_id));
        (ord, prov)
    };
    let (Some(order), Some(provider)) = (order_opt, provider_opt) else {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    };
    if provider.provider_type != "epay" || provider.merchant_key.trim().is_empty() || !payment::verify_epay_md5(&params, &provider.merchant_key)
    {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }
    if trade_status != "TRADE_SUCCESS" {
        return (StatusCode::OK, "success").into_response();
    }
    if !payment_amount_matches(params.get("money").map(String::as_str), order.amount_nano_cny) {
        return (StatusCode::BAD_REQUEST, "fail").into_response();
    }
    match settle_payment_order_paid(&state, out_trade_no, trade_no).await {
        Ok(_) => (StatusCode::OK, "success").into_response(),
        Err(_) => (StatusCode::BAD_REQUEST, "fail").into_response(),
    }
}

async fn epay_notify_get(
    State(state): State<AppState>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    handle_epay_notify_params(state, params).await
}

async fn epay_notify_post(
    State(state): State<AppState>,
    axum::Form(params): axum::Form<BTreeMap<String, String>>,
) -> Response {
    handle_epay_notify_params(state, params).await
}

async fn admin_list_payment_orders(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut items: Vec<Value> = guard
        .payment_orders
        .iter()
        .map(|o| {
            let allow_refund = find_payment_provider(&guard.site_settings.payment, &o.provider_id)
                .is_some_and(|p| p.allow_refund);
            let current_balance_nano_cny = guard
                .tenants
                .get(&o.tenant_id)
                .map(|t| t.balance_nano_cny)
                .unwrap_or(0);
            json!({
                "order": o,
                "allow_refund": allow_refund,
                "current_balance_nano_cny": current_balance_nano_cny,
                "current_balance_cny": nano_to_cny_string(current_balance_nano_cny),
            })
        })
        .collect();
    items.sort_by(|a, b| {
        let ta = a["order"]["created_at"].as_str().unwrap_or("");
        let tb = b["order"]["created_at"].as_str().unwrap_or("");
        tb.cmp(ta)
    });
    Json(json!({ "items": items })).into_response()
}

async fn admin_list_subscription_costs(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let guard = state.records.read().await;
    let now = Utc::now();
    let mut bills: Vec<_> = guard.subscription_costs.iter().collect();
    bills.sort_by_key(|bill| std::cmp::Reverse((bill.starts_at, bill.id)));
    let items: Vec<_> = bills.into_iter().map(|bill| bill.view(now, !guard.accounts.contains_key(&bill.account_id))).collect();
    let mut accounts: Vec<_> = guard.accounts.values().chain(guard.deleted_accounts.values())
        .filter(|account| account.owner_tenant_id.is_none())
        .map(|account| json!({"id": account.id, "name": account.name, "deleted": !guard.accounts.contains_key(&account.id)}))
        .collect();
    accounts.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Json(json!({"items": items, "accounts": accounts})).into_response()
}

async fn admin_void_subscription_cost(
    State(state): State<AppState>, Path(id): Path<Uuid>, headers: HeaderMap,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let mut records = state.records.write().await;
    let Some(bill) = records.subscription_costs.iter_mut().find(|bill| bill.id == id) else {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::BadRequest, 404, "未找到对应账单"), Protocol::OpenAiChat,
        );
    };
    bill.voided_at.get_or_insert_with(Utc::now);
    drop(records);
    if !state.persist_site_state_checked().await {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "账单暂时无法保存，请重试"), Protocol::OpenAiChat,
        );
    }
    Json(json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct SaveSubscriptionCostReq {
    id: Option<Uuid>,
    account_id: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    amount_nano_cny: i64,
    total_credits: f64,
    used_credits: f64,
    #[serde(default)]
    sync_monthly: bool,
    #[serde(default)]
    time_prorated: bool,
    #[serde(default)]
    close: bool,
    #[serde(default)]
    note: String,
}

async fn admin_save_subscription_cost(
    State(state): State<AppState>, headers: HeaderMap, Json(req): Json<SaveSubscriptionCostReq>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let bad = |message: &str| error_to_http_response(&CanonicalError::bad_request(message), Protocol::OpenAiChat);
    if req.starts_at >= req.ends_at || !crate::subscription_cost::valid_amount(req.amount_nano_cny)
        || !req.total_credits.is_finite() || req.total_credits <= 0.0
        || !req.used_credits.is_finite() || !(0.0..=req.total_credits).contains(&req.used_credits)
        || req.note.chars().count() > 500
    { return bad("请检查账期、实付金额和积分"); }
    let now = Utc::now();
    let mut guard = state.records.write().await;
    let existing = req.id.and_then(|id| guard.subscription_costs.iter().find(|bill| bill.id == id));
    if req.id.is_some() && existing.is_none_or(|bill| bill.account_id != req.account_id || bill.voided_at.is_some()) {
        return bad("未找到可编辑的账单");
    }
    let account = guard.accounts.get(&req.account_id).or_else(|| guard.deleted_accounts.get(&req.account_id))
        .filter(|account| account.owner_tenant_id.is_none());
    let Some(name) = existing.map(|bill| bill.account_name.clone()).or_else(|| account.map(|a| a.name.clone())) else {
        return bad("未找到该平台渠道");
    };
    if guard.subscription_costs.iter().any(|bill| Some(bill.id) != req.id && bill.account_id == req.account_id && bill.voided_at.is_none()
        && req.starts_at < bill.coverage_end() && req.ends_at > bill.starts_at)
    { return bad("该渠道已有重叠账期"); }
    let account_deleted = !guard.accounts.contains_key(&req.account_id);
    let mut bill = crate::subscription_cost::SubscriptionCost {
        id: req.id.unwrap_or_else(Uuid::now_v7), account_id: req.account_id,
        account_name: name, starts_at: req.starts_at, ends_at: req.ends_at,
        amount_nano_cny: req.amount_nano_cny, total_credits: req.total_credits, used_credits: req.used_credits,
        sync_monthly: req.sync_monthly && !req.time_prorated, time_prorated: req.time_prorated, note: req.note.trim().to_string(),
        closed_at: existing.and_then(|bill| bill.closed_at).or_else(|| (req.close || account_deleted).then_some(now)),
        voided_at: None,
    };
    if let Some(balance) = account.filter(|a| a.last_balance_checked_at.is_some_and(|at| at >= bill.starts_at))
        .and_then(|a| a.last_balance.as_ref())
    { bill.account_usage(balance, now); }
    let result = bill.view(now, account_deleted);
    if let Some(existing) = guard.subscription_costs.iter_mut().find(|item| item.id == bill.id) { *existing = bill; }
    else { guard.subscription_costs.push(bill); }
    drop(guard);
    state.persist_site_state().await;
    Json(result).into_response()
}

fn parse_subscription_expiry(value: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?).ok().map(|date| date.with_timezone(&Utc))
}

async fn admin_account_cost_settings(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let oauth_expires = match state.creds.get(&id).await {
        Some(AccountCredential::OAuth { state: tok, provider: OAuthProvider::ChatGptCodex }) =>
            parse_subscription_expiry(tok.subscription_expires_at.as_deref()),
        _ => None,
    };
    let guard = state.records.read().await;
    let Some(account) = guard.accounts.get(&id).filter(|a| a.owner_tenant_id.is_none()) else {
        return error_to_http_response(&CanonicalError::bad_request("未找到该平台渠道"), Protocol::OpenAiChat);
    };
    let now = Utc::now();
    let plan = guard.subscription_cost_plans.get(&id);
    let latest = guard.subscription_costs.iter().filter(|bill| bill.account_id == id && bill.voided_at.is_none())
        .max_by_key(|bill| bill.ends_at).map(|bill| bill.view(now, false));
    let balance = account.last_balance.as_ref().filter(|_| account.last_balance_error.is_none());
    let observation = crate::subscription_cost::observed_period(balance, oauth_expires)
        .filter(|_| plan.is_none_or(|plan| plan.auto_renew) && account.enabled)
        .filter(|(_, end)| *end > now)
        .map(|(start, end)| json!({"starts_at": start.or_else(|| end.checked_sub_months(chrono::Months::new(1))), "ends_at": end}));
    Json(json!({"plan": plan, "latest": latest, "detected_period": observation,
        "web_tool_costs": account.web_tool_costs,
        "effective_web_tool_costs": {
            "search": account.web_tool_cost_nano(NativeWebTool::Search),
            "fetch": account.web_tool_cost_nano(NativeWebTool::Fetch)
        }
    })).into_response()
}

#[derive(Deserialize)]
struct AccountCostPeriod {
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum SaveAccountCostSettings {
    WebTools { web_tool_costs: WebToolCosts },
    Multiplier { cost_multiplier_bps: u32, model_cost_multipliers_bps: std::collections::BTreeMap<String, u32> },
    Monthly { amount_nano_cny: i64, auto_renew: bool, new_period: Option<AccountCostPeriod> },
}

async fn admin_save_account_cost_settings(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
    Json(req): Json<SaveAccountCostSettings>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let bad = |message: &str| error_to_http_response(&CanonicalError::bad_request(message), Protocol::OpenAiChat);
    let mut guard = state.records.write().await;
    let Some(account) = guard.accounts.get_mut(&id).filter(|a| a.owner_tenant_id.is_none()) else {
        return bad("未找到该平台渠道");
    };
    if let SaveAccountCostSettings::WebTools { web_tool_costs } = req {
        if !web_tool_costs.validate() {
            return bad("请输入有效的联网工具单次成本");
        }
        account.web_tool_costs = web_tool_costs;
        drop(guard);
        state.persist_site_state().await;
        return Json(json!({"ok": true})).into_response();
    }
    if state.pg.is_some() && crate::a6_reconciliation::uses_actual_cost(account) {
        return bad("此渠道已使用 A6API 实扣成本，可在余额协议中管理");
    }
    match req {
        SaveAccountCostSettings::WebTools { .. } => unreachable!(),
        SaveAccountCostSettings::Multiplier { cost_multiplier_bps, model_cost_multipliers_bps } => {
            account.cost_multiplier_bps = cost_multiplier_bps;
            account.model_cost_multipliers_bps = model_cost_multipliers_bps;
            guard.subscription_cost_plans.remove(&id);
        }
        SaveAccountCostSettings::Monthly { amount_nano_cny, auto_renew, new_period } => {
            if !crate::subscription_cost::valid_amount(amount_nano_cny) { return bad("请输入有效的月实付金额"); }
            let name = account.name.clone();
            let balance = account.last_balance.clone();
            let bills = &mut guard.subscription_costs;
            if let Some(period) = new_period {
                if period.starts_at >= period.ends_at { return bad("账期结束时间必须晚于开始时间"); }
                let existing = bills.iter().find(|bill| bill.account_id == id && bill.voided_at.is_none() &&
                    ((period.starts_at == bill.starts_at && period.ends_at == bill.ends_at)
                        || (period.starts_at < bill.coverage_end() && period.ends_at > bill.starts_at)));
                if let Some(bill) = existing {
                    if bill.starts_at != period.starts_at || bill.ends_at != period.ends_at || bill.amount_nano_cny != amount_nano_cny {
                        return bad("该渠道已有重叠账期，请在订阅成本账单中核对");
                    }
                } else {
                    bills.push(crate::subscription_cost::new_period(&id, &name, period.starts_at, period.ends_at, amount_nano_cny, balance.as_ref()));
                }
            } else if !bills.iter().any(|bill| bill.account_id == id && bill.voided_at.is_none()) {
                return bad("请录入首期已支付的账期");
            }
            guard.subscription_cost_plans.insert(id, crate::subscription_cost::SubscriptionCostPlan { amount_nano_cny, auto_renew });
        }
    }
    drop(guard);
    state.persist_site_state().await;
    Json(json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct AdminRefundOrderReq {
    refund_amount_cny: Option<f64>,
    reason: Option<String>,
    #[serde(default = "default_true_flag")]
    deduct_balance: bool,
    #[serde(default)]
    force: bool,
}

fn default_true_flag() -> bool {
    true
}

async fn admin_refund_payment_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<AdminRefundOrderReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }

    let reason = req
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("管理员退款")
        .to_string();

    // LinkSyncx 2-Phase Admin Refund:
    // Phase 1: Validate order status, provider allow_refund, and check user balance shortfall.
    // Phase 2: Lock order -> deduct available balance -> call payment gateway refund -> roll back on failure.
    let (order_snapshot, provider, actual_deducted) = {
        let mut guard = state.records.write().await;
        let idx = match guard.payment_orders.iter().position(|o| o.id == id) {
            Some(i) => i,
            None => {
                return error_to_http_response(
                    &CanonicalError::bad_request("未找到对应充值订单"),
                    Protocol::OpenAiChat,
                );
            }
        };
        let order = guard.payment_orders[idx].clone();
        if order.status != "paid" && order.status != "refund_failed" {
            return error_to_http_response(
                &CanonicalError::bad_request(format!(
                    "订单状态为「{}」，仅已支付或退款失败订单可执行退款",
                    order.status
                )),
                Protocol::OpenAiChat,
            );
        }
        let Some(provider) = find_payment_provider(&guard.site_settings.payment, &order.provider_id) else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到该订单关联的支付服务商实例"),
                Protocol::OpenAiChat,
            );
        };
        if !provider.allow_refund {
            return error_to_http_response(
                &CanonicalError::bad_request("该支付服务商实例未开启「允许退款」开关，请先在支付设置中启用"),
                Protocol::OpenAiChat,
            );
        }

        let refund_nano = match req.refund_amount_cny {
            Some(v) if v.is_finite() && v > 0.0 => {
                let r = ((v * 100.0).round() / 100.0 * NANO_PER_CNY as f64).round() as i64;
                r.min(order.amount_nano_cny)
            }
            _ => order.amount_nano_cny,
        };
        if refund_nano <= 0 || refund_nano > order.amount_nano_cny {
            return error_to_http_response(
                &CanonicalError::bad_request("退款金额无效或超过订单原金额"),
                Protocol::OpenAiChat,
            );
        }

        let mut deducted = 0i64;
        if req.deduct_balance
            && let Some(t) = guard.tenants.get(&order.tenant_id)
        {
            if t.balance_nano_cny < refund_nano && !req.force {
                let cur_bal = t.balance_nano_cny;
                return Json(json!({
                    "success": false,
                    "require_force": true,
                    "current_balance_nano_cny": cur_bal,
                    "current_balance_cny": nano_to_cny_string(cur_bal),
                    "refund_amount_nano_cny": refund_nano,
                    "refund_amount_cny": nano_to_cny_string(refund_nano),
                    "warning": format!(
                        "用户当前可用余额（¥{}）低于退款金额（¥{}），部分额度已被消费。勾选「强制退款」后将扣减其全部可用余额（剩余不足部分忽略）并向网关原路退款。",
                        nano_to_cny_string(cur_bal),
                        nano_to_cny_string(refund_nano)
                    ),
                }))
                .into_response();
            }
            deducted = refund_nano.min(t.balance_nano_cny.max(0));
        }

        // Atomic transition to `refunding` & pre-deduct balance before calling gateway.
        guard.payment_orders[idx].status = "refunding".to_string();
        guard.payment_orders[idx].refund_amount_nano_cny = refund_nano;
        guard.payment_orders[idx].refund_reason = Some(reason.clone());
        guard.payment_orders[idx].force_refund = req.force;
        guard.payment_orders[idx].refund_error = None;
        if deducted > 0
            && let Some(t) = guard.tenants.get_mut(&order.tenant_id)
        {
            t.balance_nano_cny -= deducted;
            let bal_after = t.balance_nano_cny;
            guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
                id: Uuid::now_v7(),
                tenant_id: order.tenant_id,
                delta_nano_cny: -deducted,
                balance_after_nano_cny: bal_after,
                kind: "refund".to_string(),
                reason: format!("订单退款扣回 ({})", order.out_trade_no),
                ref_id: format!("refund:{}", order.out_trade_no),
                created_at: Utc::now(),
            });
        }
        (guard.payment_orders[idx].clone(), provider, deducted)
    };

    let refund_cny_str = format!(
        "{:.2}",
        order_snapshot.refund_amount_nano_cny as f64 / NANO_PER_CNY as f64
    );
    let out_request_no = format!("RFND{}", Uuid::now_v7().simple());
    let gateway_res = if provider.provider_type == "alipay" {
        let client = reqwest::Client::new();
        payment::alipay_trade_refund(
            &client,
            &provider,
            &order_snapshot.out_trade_no,
            order_snapshot.trade_no.as_deref(),
            &refund_cny_str,
            &reason,
            &out_request_no,
        )
        .await
    } else {
        Err(format!(
            "服务商类型「{}」暂不支持自动网关原路退款，请至商户后台处理",
            provider.provider_type
        ))
    };

    match gateway_res {
        Ok(()) => {
            let final_order = {
                let mut guard = state.records.write().await;
                let idx = guard.payment_orders.iter().position(|o| o.id == id).unwrap();
                guard.payment_orders[idx].status = "refunded".to_string();
                guard.payment_orders[idx].refunded_at = Some(Utc::now());
                guard.payment_orders[idx].refund_error = None;
                if actual_deducted > 0
                    && let Some(tenant) = guard.tenants.get_mut(&order_snapshot.tenant_id)
                {
                    tenant.update_balance_alert(true);
                }
                guard.payment_orders[idx].clone()
            };
            state.cache.invalidate_all().await;
            state.persist_site_state().await;
            Json(json!({
                "success": true,
                "order": final_order,
            }))
            .into_response()
        }
        Err(gw_err) => {
            // Rollback pre-deducted balance on gateway failure.
            {
                let mut guard = state.records.write().await;
                if actual_deducted > 0
                    && let Some(t) = guard.tenants.get_mut(&order_snapshot.tenant_id)
                {
                    t.adjust_balance(actual_deducted);
                    let bal_after = t.balance_nano_cny;
                    guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
                        id: Uuid::now_v7(),
                        tenant_id: order_snapshot.tenant_id,
                        delta_nano_cny: actual_deducted,
                        balance_after_nano_cny: bal_after,
                        kind: "refund_rollback".to_string(),
                        reason: format!("退款网关失败回滚 ({})", order_snapshot.out_trade_no),
                        ref_id: format!("refund_rb:{}", Uuid::now_v7().simple()),
                        created_at: Utc::now(),
                    });
                }
                if let Some(o) = guard.payment_orders.iter_mut().find(|o| o.id == id) {
                    o.status = "refund_failed".to_string();
                    o.refund_error = Some(gw_err.clone());
                }
            }
            state.cache.invalidate_all().await;
            state.persist_site_state().await;
            error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    format!("网关退款失败（已自动回滚用户余额）：{gw_err}"),
                ),
                Protocol::OpenAiChat,
            )
        }
    }
}

// ---------- Admin Console Handlers ----------

pub(crate) async fn check_admin(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let token = extract_bearer_or_api_key(headers);
    if let Some(tok) = token.as_deref()
        && state.is_admin_token(tok).await
    {
        Ok(())
    } else {
        Err(error_to_http_response(
            &CanonicalError::new(ErrorKind::Unauthorized, 401, "登录状态已失效，请重新登录"),
            Protocol::OpenAiChat,
        ))
    }
}

#[derive(Debug, Deserialize)]
struct AdminMaintenanceRequest {
    /// Typed maintenance operations are intentionally explicit. Raw SQL is not accepted here.
    operation: String,
    #[serde(default)]
    apply: bool,
    existing_before: Option<DateTime<Utc>>,
}

async fn admin_maintenance_catalog(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    Json(json!({
        "operations": [{
            "name": "affiliate-repair",
            "description": "补齐历史邀请绑定并补发已核实的在线充值返利",
            "supports_dry_run": true,
            "requires_apply": true,
        }, {
            "name": "affiliate-grandfather-rates",
            "description": "为截止时间前的用户保留 10% 专属返佣，全局比例改为 5%",
            "supports_dry_run": true,
            "requires_apply": true,
        }]
    })).into_response()
}

async fn admin_run_maintenance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdminMaintenanceRequest>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    match request.operation.trim() {
        "affiliate-grandfather-rates" => {
            let Some(existing_before) = request.existing_before else {
                return error_to_http_response(&CanonicalError::bad_request("请指定老用户截止时间 existing_before"), Protocol::OpenAiChat);
            };
            match state.grandfather_affiliate_rates(existing_before, request.apply).await {
                Ok(report) => Json(json!({ "success": true, "operation": "affiliate-grandfather-rates", "report": report })).into_response(),
                Err(message) => error_to_http_response(&CanonicalError::new(ErrorKind::BadRequest, 409, message), Protocol::OpenAiChat),
            }
        }
        "affiliate-repair" | "affiliate_repair" => match state.repair_affiliate_bindings(request.apply).await {
            Ok(report) => Json(json!({ "success": true, "operation": "affiliate-repair", "report": report })).into_response(),
            Err(message) => error_to_http_response(
                &CanonicalError::new(ErrorKind::BadRequest, 409, message),
                Protocol::OpenAiChat,
            ),
        },
        _ => error_to_http_response(
            &CanonicalError::bad_request("未知维护操作。请使用已注册的维护操作名称"),
            Protocol::OpenAiChat,
        ),
    }
}

#[derive(Deserialize)]
struct OverviewQuery {
    range: Option<String>,
}

async fn admin_overview(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<OverviewQuery>) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }

    let (range, days) = match query.range.as_deref() {
        Some("7d") => ("7d", 7),
        Some("30d") => ("30d", 30),
        _ => ("24h", 1),
    };
    let now = Utc::now();
    let start = now - chrono::Duration::days(days);
    let daily = days > 1;
    let offset = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let step = chrono::Duration::hours(if daily { 24 } else { 1 });
    let first_bin = start.timestamp() - (start.timestamp() + i64::from(offset.local_minus_utc())).rem_euclid(step.num_seconds());
    let a6_cost_pending_requests = match &state.pg {
        Some(pg) => pg.pending_a6_request_count(start).await.ok(),
        None => None,
    };
    let mut bucket_start = DateTime::from_timestamp(first_bin, 0).unwrap();
    let cny = |nano: i64| nano as f64 / NANO_PER_CNY as f64;
    let ratio = |profit: i64, revenue: i64| if revenue > 0 {
        (profit as f64 / revenue as f64 * 1000.0).round() / 10.0
    } else { 0.0 };

    let mut buckets = BTreeMap::new();
    let (mut summary, by_model, by_protocol) = if let Some(pg) = &state.pg {
        let rows = match pg.overview_totals(start, now, daily).await {
            Ok(rows) => rows,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        };
        let mut total = refract_store::pg::OverviewTotals::default();
        let mut models = Vec::new();
        let mut protocols = Vec::new();
        for row in rows {
            if let Some(bucket) = row.bucket {
                buckets.insert(bucket, (row.requests, row.revenue, row.upstream_cost));
            } else if let Some(model) = row.model {
                let profit = row.revenue - row.upstream_cost;
                models.push((row.revenue, json!({
                    "model": model, "requests": row.requests, "cost_nano_cny": row.revenue,
                    "cost_cny": cny(row.revenue), "revenue_cny": cny(row.revenue),
                    "upstream_cost_cny": cny(row.upstream_cost), "profit_cny": cny(profit),
                    "margin_pct": ratio(profit, row.revenue), "tokens": row.tokens,
                    "avg_ttft_ms": row.avg_ttft_ms,
                })));
            } else if let Some(protocol) = row.protocol {
                let protocol = match protocol.as_str() {
                    "OpenAiChat" => "open_ai_chat",
                    "OpenAiResponses" => "open_ai_responses",
                    "AnthropicMessages" => "anthropic_messages",
                    "GeminiGenAi" => "gemini_gen_ai",
                    "OpenAiImage" => "open_ai_image",
                    "GeminiImage" => "gemini_image",
                    _ => &protocol,
                };
                protocols.push(json!({ "protocol": protocol, "count": row.requests }));
            } else {
                total = row;
            }
        }
        models.sort_unstable_by_key(|(revenue, _)| std::cmp::Reverse(*revenue));
        (json!({
            "total_requests": total.requests,
            "total_cost_nano_cny": total.revenue,
            "total_cost_cny": nano_to_cny_string(total.revenue),
            "total_revenue_nano_cny": total.revenue,
            "total_revenue_cny": nano_to_cny_string(total.revenue),
            "total_tokens": total.tokens,
            "avg_ttft_ms": total.avg_ttft_ms,
            "avg_cache_hit_rate": total.cache_hit_rate,
            "fast_path_count": total.fast_paths,
            "ir_path_count": total.ir_paths,
            "error_count": total.errors,
        }), models.into_iter().map(|(_, row)| row).collect(), protocols)
    } else {
        let batches = state.mem_logs.batches.lock().await;
        let events: Vec<_> = batches.iter().flatten().filter(|event| {
            let ts = event_timestamp(event);
            ts >= start && ts < now
        }).collect();
        for event in &events {
            let ts = event_timestamp(event).timestamp();
            let bucket = first_bin + (ts - first_bin).div_euclid(step.num_seconds()) * step.num_seconds();
            let entry = buckets.entry(DateTime::from_timestamp(bucket, 0).unwrap()).or_default();
            entry.0 += 1;
            entry.1 += event.cost.total_nano_cny;
            entry.2 += event.upstream_cost_nano_cny;
        }
        let (summary, _, models, protocols) = aggregate_events(&events);
        (summary, models, protocols)
    };

    let guard = state.records.read().await;
    let mut healthy_primary = 0usize;
    let mut probing_failback = Vec::new();
    let mut backup_count = 0usize;
    let mut series = Vec::new();
    let mut total_upstream = 0i64;
    while bucket_start < now {
        let next = bucket_start + step;
        let (requests, revenue, metered_cost) = buckets.get(&bucket_start).copied().unwrap_or_default();
        let subscription_cost: i64 = guard.subscription_costs.iter()
            .map(|bill| bill.accrued_cost(bucket_start.max(start), next.min(now), now))
            .sum();
        let upstream = metered_cost + subscription_cost;
        total_upstream += upstream;
        let label = bucket_start.with_timezone(&offset).format(if daily { "%m-%d" } else { "%m-%d %H:00" });
        series.push(json!({
            "label": label.to_string(), "requests": requests, "revenue_cny": cny(revenue),
            "cost_cny": cny(revenue), "upstream_cost_cny": cny(upstream),
            "profit_cny": cny(revenue - upstream),
        }));
        bucket_start = next;
    }
    let revenue = summary["total_revenue_nano_cny"].as_i64().unwrap_or_default();
    let profit = revenue - total_upstream;
    summary["total_upstream_cost_nano_cny"] = json!(total_upstream);
    summary["total_upstream_cost_cny"] = json!(nano_to_cny_string(total_upstream));
    summary["total_profit_nano_cny"] = json!(profit);
    summary["total_profit_cny"] = json!(nano_to_cny_string(profit));
    summary["profit_margin_pct"] = json!(ratio(profit, revenue));

    for acc in guard.accounts.values() {
        let slot = state.router.get_account(&acc.id);
        match acc.role {
            AccountRole::Primary => match slot.map(|s| s.health) {
                Some(AccountHealth::ProbingFailback {
                    attempt,
                    reason,
                    probe_error,
                    ..
                }) => probing_failback.push(json!({
                    "id": acc.id,
                    "name": acc.name,
                    "attempt": attempt,
                    "reason": reason,
                    "probe_error": probe_error,
                })),
                Some(AccountHealth::Healthy) | None => healthy_primary += 1,
                _ => {}
            },
            AccountRole::Backup => backup_count += 1,
        }
    }

    Json(json!({
        "range": range,
        "total_requests": summary["total_requests"],
        "total_cost_nano_cny": summary["total_cost_nano_cny"],
        "total_cost_cny": summary["total_cost_cny"],
        "total_revenue_nano_cny": summary["total_revenue_nano_cny"],
        "total_revenue_cny": summary["total_revenue_cny"],
        "total_upstream_cost_nano_cny": summary["total_upstream_cost_nano_cny"],
        "total_upstream_cost_cny": summary["total_upstream_cost_cny"],
        "a6_cost_pending_requests": a6_cost_pending_requests,
        "total_profit_nano_cny": summary["total_profit_nano_cny"],
        "total_profit_cny": summary["total_profit_cny"],
        "profit_margin_pct": summary["profit_margin_pct"],
        "total_tokens": summary["total_tokens"],
        "avg_ttft_ms": summary["avg_ttft_ms"],
        "avg_cache_hit_rate": summary["avg_cache_hit_rate"],
        "fast_path_count": summary["fast_path_count"],
        "ir_path_count": summary["ir_path_count"],
        "error_count": summary["error_count"],
        "group_count": guard.groups.len(),
        "account_count": guard.accounts.len(),
        "healthy_primary_count": healthy_primary,
        "backup_count": backup_count,
        "probing_failback_accounts": probing_failback,
        "tenant_count": guard.tenants.len(),
        "log_retention_days": guard.log_retention_days,
        "series": series,
        "by_model": by_model,
        "by_protocol": by_protocol,
    }))
    .into_response()
}

async fn admin_list_groups(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut items = guard.groups.clone();
    items.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    Json(json!({ "items": items })).into_response()
}

async fn admin_reward_models(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let catalog = state.cache.pricing_snapshot().await;
    let guard = state.records.read().await;
    let Some(group) = guard.groups.iter().find(|group| group.id == id && group.enabled) else {
        return error_to_http_response(&CanonicalError::bad_request("签到分组当前不可用"), Protocol::OpenAiChat);
    };
    let items: Vec<_> = compute_group_available_models(group, &guard.accounts, &catalog)
        .into_iter().filter(|model| crate::rewards::allows_reward_model(group, model)).collect();
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct UpsertGroupReq {
    id: Option<String>,
    slug: String,
    name: String,
    #[serde(default)]
    description: String,
    category: GroupCategory,
    rate_multiplier_bps: u32,
    supported_models: Vec<String>,
    #[serde(default)]
    restrict_models: Option<bool>,
    fallback_protocols: Vec<Protocol>,
    failback_intervals_secs: Option<Vec<u64>>,
    #[serde(default)]
    visibility: GroupVisibility,
    #[serde(default)]
    min_profit_margin_bps: u32,
    #[serde(default)]
    model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    system_prompt_enabled: bool,
    #[serde(default)]
    system_prompt: String,
    #[serde(default = "default_acc_enabled")]
    enabled: bool,
    sort_order: Option<i32>,
    #[serde(default)]
    model_routing: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    fallback_group_id: Option<String>,
    #[serde(default)]
    web_search_price_per_call_nano: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_web_fetch_price")]
    web_fetch_price_per_call_nano: Option<Option<i64>>,
    #[serde(default)]
    web_tool_channels: Option<WebToolChannels>,
    #[serde(default)]
    deepseek_chat_compatibility: Option<DeepSeekChatCompatibility>,
    /// Per-model endpoint allowlist (`model pattern -> [chat, embeddings, …]`).
    /// Omitted from a request keeps the stored value; `{}` clears it.
    #[serde(default)]
    model_endpoints: Option<BTreeMap<String, Vec<refract_ir::EndpointKind>>>,
}

fn in_group_protocol_whitelist(group: &GroupConfig, model: &str) -> bool {
    group.supported_models.iter().chain(group.model_mapping.keys()).any(|pattern| {
        pattern.trim() != "*" && refract_router::matches_model_pattern(pattern, model)
    })
}

#[derive(Serialize)]
struct GroupModelProtocolItem {
    model: String,
    protocols: Vec<ModelProtocolSupport>,
    endpoints: Option<Vec<refract_ir::EndpointKind>>,
    batch_eligible: bool,
    checks: Vec<GroupModelCheck>,
    targets: BTreeSet<ProbeTarget>,
}

// Re-check the confirmed targets against current group membership on every paid request.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct ProbeTarget {
    account_id: String,
    model: String,
    protocol: String,
}

impl ModelProtocolRoute<'_> {
    fn target(&self) -> ProbeTarget {
        ProbeTarget {
            account_id: self.account.id.clone(),
            model: self.upstream_model.to_owned(),
            protocol: self.upstream_id().to_owned(),
        }
    }

    fn check(&self, error: Option<String>) -> GroupModelCheck {
        GroupModelCheck {
            account_id: self.account.id.clone(),
            account_name: self.account.name.clone(),
            protocol: self.admin_support(),
            error,
        }
    }
}

fn group_model_protocol_item(
    group: &GroupConfig,
    accounts: &[&AccountAdminRecord],
    catalog: &refract_store::PricingCatalog,
    model: String,
) -> GroupModelProtocolItem {
    let mut routes = model_protocol_routes(group, accounts, catalog, &model, false);
    routes.sort_by_key(|route| (route.account.role == AccountRole::Backup, route.account.priority,
        &route.account.name, &route.account.id, route.ingress));
    let direct = model_protocol_routes(group, accounts, catalog, &model, true);
    let targets = direct.iter().chain(&routes).map(ModelProtocolRoute::target).collect();
    let mut checks: Vec<_> = routes.iter().map(|route| route.check(None)).collect();
    for route in &direct {
        if !routes.iter().any(|path| path.account.id == route.account.id && path.ingress == route.ingress) {
            checks.push(route.check(Some("该渠道暂无可用协议".into())));
        }
    }
    GroupModelProtocolItem {
        protocols: summarize_model_protocol_routes(routes),
        endpoints: group.effective_model_endpoints(&model),
        batch_eligible: in_group_protocol_whitelist(group, &model),
        model, checks, targets,
    }
}

/// Per-model protocol matrix for one group: which client protocols each model
/// accepts, and whether that protocol is native or translated upstream.
async fn admin_group_model_protocols(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let catalog = state.cache.pricing_snapshot().await;
    let guard = state.records.read().await;
    let Some(group) = guard.groups.iter().find(|group| group.id == id) else {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::ModelNotFound, 404, format!("分组「{id}」不存在")),
            Protocol::OpenAiChat,
        );
    };
    let accounts: Vec<_> = group_model_accounts(group, &guard.accounts).collect();
    if let Some(model) = query.get("model").map(|value| value.trim()) {
        if model.is_empty() || model.contains('*') || model.len() > 256 || !group.supports_model(model) {
            return error_to_http_response(&CanonicalError::bad_request("请指定分组允许的完整模型 ID"), Protocol::OpenAiChat);
        }
        let item = group_model_protocol_item(group, &accounts, &catalog, model.to_owned());
        return Json(json!({"items": [item]})).into_response();
    }
    let mut models: std::collections::BTreeSet<_> =
        compute_group_available_models(group, &guard.accounts, &catalog).into_iter()
            .filter(|model| in_group_protocol_whitelist(group, model)).collect();
    models.extend(group.supported_models.iter().chain(group.model_mapping.keys())
        .map(|model| model.trim()).filter(|model| !model.is_empty() && !model.ends_with('*'))
        .map(str::to_owned));
    let items: Vec<_> = models.into_iter()
        .map(|model| group_model_protocol_item(group, &accounts, &catalog, model))
        .collect();
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct VerifyGroupModelReq {
    model: String,
    #[serde(default)]
    whitelist_only: bool,
    targets: Option<BTreeSet<ProbeTarget>>,
}

#[derive(Serialize)]
struct GroupModelCheck {
    account_id: String,
    account_name: String,
    protocol: ModelProtocolSupport,
    error: Option<String>,
}

async fn admin_verify_group_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<VerifyGroupModelReq>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    match verify_group_model(&state, &id, req).await {
        Ok(result) => Json(result).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

async fn verify_group_model(
    state: &AppState,
    id: &str,
    req: VerifyGroupModelReq,
) -> Result<Value, CanonicalError> {
    let model = req.model.trim();
    if model.is_empty() || model.contains('*') || model.len() > 256 {
        return Err(CanonicalError::bad_request("请指定一个完整的模型 ID"));
    }
    let catalog = state.cache.pricing_snapshot().await;
    let (group, accounts) = {
        let guard = state.records.read().await;
        let group = guard.groups.iter().find(|group| group.id == id && group.enabled)
            .ok_or_else(|| CanonicalError::new(ErrorKind::ModelNotFound, 404, "分组不存在或未启用"))?;
        if !group.supports_model(model) || (req.whitelist_only && !in_group_protocol_whitelist(group, model)) {
            return Err(CanonicalError::bad_request("该模型不在分组允许的验证范围内"));
        }
        let accounts = group_model_accounts(group, &guard.accounts).cloned().collect::<Vec<_>>();
        (group.clone(), accounts)
    };
    let now = std::time::Instant::now();
    let active_accounts: Vec<_> = accounts.iter().filter(|account| {
        account.auth_error.is_none()
            && state.router.get_account(&account.id).is_some_and(|slot| slot.is_routable(now))
    }).collect();
    let mut routes = model_protocol_routes(&group, &active_accounts, &catalog, model, true);
    routes.extend(model_protocol_routes(&group, &active_accounts, &catalog, model, false));
    if let Some(confirmed) = &req.targets {
        routes.retain(|route| confirmed.contains(&route.target()));
    }
    if routes.is_empty() {
        return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "当前没有可验证该模型的可用渠道"));
    }

    // Aliased client protocols share one upstream request per channel, model and wire protocol.
    let mut outcomes = BTreeMap::new();
    let mut changed = false;
    let driver = refract_upstream::UpstreamDriver::new(state.clients.clone(), state.creds.clone());
    for route in &routes {
        let key = (route.account.id.as_str(), route.upstream_model, route.upstream_id());
        if let std::collections::btree_map::Entry::Vacant(entry) = outcomes.entry(key) {
            let credential = state.creds.get(&route.account.id).await;
            let outcome = match AccountConcGuard::acquire(state, &route.account.id, route.account.concurrency_limit) {
                Some(_guard) => {
                    let mode = group_model_price_mode(&group, &catalog, model);
                    let timeout = if route.upstream.is_some_and(Protocol::is_image) { 120 } else { 25 };
                    let result = tokio::time::timeout(std::time::Duration::from_secs(timeout),
                        verify_group_model_upstream(state, &driver, *route, mode)).await;
                    match result {
                        Ok(Ok(sample)) => (ProtocolProbeStatus::Supported, None, sample),
                        Ok(Err(error)) => {
                            let reason = crate::pipeline::redact_sensitive_text(&error.message)
                                .chars().take(240).collect::<String>();
                            let status = if crate::state::is_explicit_endpoint_rejection(&error) {
                                ProtocolProbeStatus::Unsupported {
                                    reason: format!("HTTP {}: unsupported endpoint", error.http_status)
                                }
                            } else {
                                refract_upstream::probe::failed_protocol_probe(error.http_status, reason.clone())
                            };
                            (status, Some(reason), None)
                        }
                        Err(_) => (ProtocolProbeStatus::Inconclusive { reason: "验证超时".into() },
                            Some("验证超时".into()), None),
                    }
                }
                None => (ProtocolProbeStatus::Untested, Some("渠道并发已满，请稍后验证".into()), None),
            };
            if !matches!(outcome.0, ProtocolProbeStatus::Untested)
                && state.creds.get(&route.account.id).await == credential
            {
                let mut guard = state.records.write().await;
                if let Some(account) = guard.accounts.get_mut(&route.account.id).filter(|account| {
                    account.runtime.endpoint == route.account.runtime.endpoint
                        && account.runtime.profile == route.account.runtime.profile
                        && account.runtime.proxy == route.account.runtime.proxy
                }) {
                    changed |= account.record_protocol(
                        route.upstream_model, route.upstream_id(), outcome.0.clone(),
                        outcome.2.as_ref().map(|(_, modes)| *modes).unwrap_or_default(),
                    );
                }
            }
            entry.insert(outcome);
        }
    }
    if changed {
        state.persist_site_state().await;
    }
    let guard = state.records.read().await;
    let group = guard.groups.iter().find(|group| group.id == id).unwrap_or(&group);
    let accounts: Vec<_> = group_model_accounts(group, &guard.accounts).collect();
    let item = group_model_protocol_item(group, &accounts, &catalog, model.to_owned());

    // Re-evaluate after the probes. A newly selected conversion must use the reply
    // from that exact account, mapped model and wire protocol, even on the first click.
    let mut selected = model_protocol_routes(group, &accounts, &catalog, model, false);
    for route in &routes {
        if !selected.iter().any(|candidate| candidate.account.id == route.account.id && candidate.ingress == route.ingress) {
            selected.push(*route);
        }
    }
    selected.sort_by_key(|route| (route.account.role == AccountRole::Backup, route.account.priority,
        &route.account.name, &route.account.id, route.ingress));
    let mut effective = Vec::with_capacity(selected.len());
    for route in selected {
        let mut check = route.check(None);
        let protocol = &mut check.protocol;
        let key = (route.account.id.as_str(), route.upstream_model, route.upstream_id());
        let mut error = None;
        if !active_accounts.iter().any(|account| account.id == route.account.id) {
            protocol.probe = "inconclusive";
            error = Some("渠道当前不可调度，已跳过".into());
        } else if let Some((status, reason, sample)) = outcomes.get(&key) {
            protocol.probe = match status {
                ProtocolProbeStatus::Supported => "supported",
                ProtocolProbeStatus::Unsupported { reason } if crate::state::is_confirmed_protocol_rejection(reason) => "failed",
                _ => "inconclusive",
            };
            error.clone_from(reason);
            if protocol.converted && let Some((response, _)) = sample
                && let Err(err) = verify_conversion(route, response)
            {
                protocol.probe = "inconclusive";
                error = Some(crate::pipeline::redact_sensitive_text(&err.message));
            }
        }
        if protocol.converted && error.is_none() {
            let direct = (route.account.id.as_str(), route.upstream_model, protocol.protocol);
            if let Some((_, Some(reason), _)) = outcomes.get(&direct) {
                error = Some(format!("{} 直连验证异常：{reason}", protocol.endpoint));
            }
        }
        check.error = error;
        effective.push(check);
    }
    Ok(json!({ "item": item, "checks": effective }))
}


async fn verify_group_model_upstream(
    state: &AppState,
    driver: &refract_upstream::UpstreamDriver,
    route: ModelProtocolRoute<'_>,
    mode: Option<&PricingMode>,
) -> Result<Option<(Bytes, crate::state::ProtocolModes)>, CanonicalError> {
    let runtime = route.account.upstream_runtime();
    let model = route.upstream_model;
    let invalid_response = || CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, "上游未返回有效的模型结果");
    let request_failed = |error: reqwest::Error| {
        CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, error.without_url().to_string())
    };
    let Some(protocol) = route.upstream else {
        let client = runtime.client(&state.clients).await?;
        let headers = state.creds.resolve_auth_headers(&route.account.id, Protocol::OpenAiChat, false).await?;
        let mut request = client.post(embeddings_upstream_url(&runtime.endpoint.base_url))
            .json(&json!({"model": model, "input": "ping"}));
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request.send().await.map_err(request_failed)?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(refract_upstream::map_http_error(status, &response.text().await.unwrap_or_default(), None));
        }
        let body: Value = response.json().await.map_err(request_failed)?;
        return body.pointer("/data/0/embedding").and_then(Value::as_array)
            .filter(|values| !values.is_empty()).map(|_| None).ok_or_else(invalid_response);
    };

    let mut call = refract_upstream::UpstreamCall {
        receipt_hook: None,
        ingress: protocol, upstream: protocol, execution_path: ExecutionPath::FastPath,
        model: model.to_owned(), raw_body: Bytes::new(), extra_headers: Vec::new(), path_suffix: None,
    };
    if protocol.is_image() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        const REFERENCE_PNG: &str = concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAQAAAAEACAAAAAB5Gfe6AAABPElEQVR42u3QAQ0AAAgDoPePYkmt8U2IQPa5CBAgQIAAAQIE",
            "CBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIE",
            "CBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQUB85wAAQIECBAg",
            "QIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAg",
            "QIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBAgQIAAAQIECBBQ4ABhT4xtWo80",
            "/wAAAABJRU5ErkJggg==",
        );
        let price = mode.and_then(PricingMode::image_price);
        let edit = price.is_some_and(|price| price.image_operation == Some(refract_ir::ImageOperation::Edit));
        let size = price.filter(|price| price.strict_resolution)
            .and_then(|price| ["1k", "1.5k", "2k", "3k", "4k"].into_iter()
                .find(|tier| price.resolution_price(tier).is_some()))
            .and_then(crate::pipeline::image_tier_dimensions);
        let prompt = "A green circle on a white background";
        let mut body = json!({"model": model, "prompt": prompt, "n": 1});
        if let Some(size) = size {
            body["size"] = json!(size);
        }
        if edit && protocol == Protocol::OpenAiImage {
            use reqwest::multipart::{Form, Part};
            let reference = STANDARD.decode(REFERENCE_PNG).map_err(|error| CanonicalError::codec(error.to_string()))?;
            let part = Part::bytes(reference).file_name("reference.png").mime_str("image/png").map_err(request_failed)?;
            let mut form = Form::new().text("model", model.to_owned()).text("prompt", prompt)
                .text("n", "1").part("image", part);
            if let Some(size) = size {
                form = form.text("size", size);
            }
            call.extra_headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={}", form.boundary())));
            let mut stream = Box::pin(form.into_stream());
            let mut bytes = BytesMut::new();
            while let Some(chunk) = stream.next().await {
                bytes.extend_from_slice(&chunk.map_err(request_failed)?);
            }
            call.raw_body = bytes.freeze();
            call.path_suffix = Some("/edits".into());
        } else {
            if edit {
                body["image"] = json!([format!("data:image/png;base64,{REFERENCE_PNG}")]);
            }
            call.raw_body = Bytes::from(body.to_string());
        }
        call.ingress = Protocol::OpenAiImage;
        if protocol == Protocol::GeminiImage {
            call.execution_path = ExecutionPath::IrPath;
        }
        let outcome = driver.send_image(&runtime, call).await?;
        let image = refract_codec::registry::image_codec(Protocol::OpenAiImage)?.decode_image_response(&outcome.body)?;
        return (!image.images.is_empty()).then_some(None).ok_or_else(invalid_response);
    }

    let stream = protocol == Protocol::OpenAiResponses
        || (runtime.profile == ProfileKind::Generic && matches!(protocol, Protocol::OpenAiChat | Protocol::AnthropicMessages));
    call.raw_body = verification_body(protocol, model, is_codex_backend_url(&runtime.endpoint.base_url));
    if protocol == Protocol::OpenAiResponses && (route.account.platform == "deepseek" || model.to_ascii_lowercase().contains("deepseek")) {
        call.raw_body = crate::pipeline::normalize_deepseek_responses_body(&call.raw_body);
    }
    let outcome = driver.send_chat_sync(&runtime, call, &Default::default(), stream).await?;
    let response = refract_codec::registry::outbound_codec(protocol)?.decode_response(&outcome.body)?;
    let mut modes = crate::state::ProtocolModes::successful(Some(outcome.aggregated_stream));
    if !outcome.aggregated_stream && stream { modes.stream = Some(false); }
    if outcome.aggregated_stream && !stream { modes.sync = Some(false); }
    account_test_reply_text(response).map(|_| Some((outcome.body, modes))).ok_or_else(invalid_response)
}

fn verification_body(protocol: Protocol, model: &str, codex: bool) -> Bytes {
    let prompt = "Reply with exactly OK.";
    let body = match protocol {
        Protocol::OpenAiChat | Protocol::AnthropicMessages => json!({
            "model":model, "stream":false, "messages":[{"role":"user","content":prompt}], "max_tokens":32
        }),
        Protocol::OpenAiResponses => {
            let mut body = json!({"model": model, "input": [{"role": "user", "content": [{"type": "input_text", "text": prompt}]}],
                "instructions": "Reply briefly.", "store": false, "stream": false});
            if !codex { body["max_output_tokens"] = json!(32); }
            body
        }
        Protocol::GeminiGenAi => json!({"contents":[{"role":"user","parts":[{"text":prompt}]}],"generationConfig":{"maxOutputTokens":64}}),
        _ => unreachable!("image protocols are handled above"),
    };
    Bytes::from(body.to_string())
}

// Exercise both codecs with the same probe reply, without another upstream generation.
fn verify_conversion(route: ModelProtocolRoute<'_>, reply: &Bytes) -> Result<(), CanonicalError> {
    let (Some(ingress), Some(upstream)) = (route.ingress, route.upstream) else { return Ok(()) };
    let body = verification_body(ingress, route.upstream_model, false);
    let ctx = refract_codec::DecodeContext {
        request_model_override: Some(route.upstream_model.to_owned()), ..Default::default()
    };
    refract_codec::registry::translate_request(ingress, upstream, &body, &ctx, &route.account.runtime.capabilities)?;
    let response = refract_codec::registry::outbound_codec(upstream)?.decode_response(reply)?;
    refract_codec::registry::inbound_codec(ingress)?.encode_response(&response)?;
    Ok(())
}

fn deserialize_web_fetch_price<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Option<i64>>, D::Error> {
    Option::<i64>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct DeepSeekFingerprintSample {
    account_id: String,
    model: String,
}

async fn admin_sample_deepseek_fingerprint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DeepSeekFingerprintSample>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let model = request.model.trim();
    if !model.to_ascii_lowercase().starts_with("deepseek-") || model.len() > 128
        || !model.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return error_to_http_response(&CanonicalError::bad_request("请输入具体的 DeepSeek 模型 ID"), Protocol::OpenAiChat);
    }
    let official_account = {
        let records = state.records.read().await;
        records.accounts.get(&request.account_id).is_some_and(|account| {
            account.enabled && account.can_serve_configured_web_tool(NativeWebTool::Search)
                && NativeWebTool::Search.upstream_url(&account.runtime.endpoint.base_url)
                    .as_deref() == Some("https://api.deepseek.com/v1/tools/search")
        })
    };
    let credential = if official_account { state.creds.get(&request.account_id).await } else { None };
    let Some(AccountCredential::ApiKey { key, .. }) = credential else {
        return error_to_http_response(&CanonicalError::bad_request("请选择已启用的 DeepSeek 官方 API Key 渠道"), Protocol::OpenAiChat);
    };
    let probe = async {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        let response = client.post("https://api.deepseek.com/v1/chat/completions")
            .bearer_auth(key)
            .json(&json!({"model": model, "messages": [{"role": "user", "content": "Reply OK."}],
                "max_tokens": 8, "stream": false, "thinking": {"type": "disabled"}}))
            .send().await?;
        let status = response.status();
        if !status.is_success() {
            return Ok::<_, reqwest::Error>((status, Value::Null));
        }
        Ok((status, response.json::<Value>().await?))
    };
    let (status, value) = match probe.await {
        Ok(result) => result,
        Err(_) => return error_to_http_response(&CanonicalError::new(ErrorKind::UpstreamUnavailable, 502,
            "无法读取 DeepSeek 官方参考指纹"), Protocol::OpenAiChat),
    };
    if !status.is_success() {
        return error_to_http_response(&CanonicalError::new(ErrorKind::UpstreamUnavailable, 502,
            format!("DeepSeek 官方取样失败（HTTP {}），请检查官方密钥与模型 ID", status.as_u16())), Protocol::OpenAiChat);
    }
    let Some(fingerprint) = value["system_fingerprint"].as_str().filter(|value| crate::deepseek_chat::valid_reference_fingerprint(value)) else {
        return error_to_http_response(&CanonicalError::bad_request("DeepSeek 官方本次响应缺少系统指纹"), Protocol::OpenAiChat);
    };
    Json(json!({"model": model, "fingerprint": fingerprint})).into_response()
}

async fn admin_upsert_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertGroupReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    if req.web_search_price_per_call_nano.is_some_and(|price| price < 0) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "联网搜索费不能为负数"}))).into_response();
    }
    if req.web_fetch_price_per_call_nano.flatten().is_some_and(|price| price < 0) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "网页读取费不能为负数"}))).into_response();
    }
    if req.deepseek_chat_compatibility.as_ref().is_some_and(|settings| settings.reference_fingerprints.iter().any(|(model, value)| {
        model.is_empty() || model.trim() != model || model.contains('*')
            || !crate::deepseek_chat::valid_reference_fingerprint(value)
    })) {
        return error_to_http_response(&CanonicalError::bad_request("参考指纹须对应具体模型 ID，指纹只接受字母、数字、下划线或短横线"), Protocol::OpenAiChat);
    }
    let id = req.id.unwrap_or_else(|| Uuid::now_v7().to_string());
    let mut guard = state.records.write().await;
    let resolved_sort_order = req.sort_order.unwrap_or_else(|| {
        if let Some(existing) = guard.groups.iter().find(|g| g.id == id) {
            existing.sort_order
        } else {
            guard
                .groups
                .iter()
                .map(|g| g.sort_order)
                .max()
                .map(|m| m + 1)
                .unwrap_or(0)
        }
    });
    let existing_channels = guard.groups.iter().find(|group| group.id == id)
        .map(|group| &group.web_tool_channels);
    let web_tool_channels = if let Some(mut channels) = req.web_tool_channels {
        for (tool, setting, previous) in [
            (NativeWebTool::Search, &mut channels.search, existing_channels.and_then(|channels| channels.search.as_deref())),
            (NativeWebTool::Fetch, &mut channels.fetch, existing_channels.and_then(|channels| channels.fetch.as_deref())),
        ] {
            *setting = setting.take().map(|id| id.trim().to_owned()).filter(|id| !id.is_empty());
            if let Some(account_id) = setting.as_deref()
                && Some(account_id) != previous
                && !guard.accounts.get(account_id).is_some_and(|account| account.can_serve_configured_web_tool(tool))
            {
                let error = CanonicalError::bad_request(format!("{}须选择使用公网 HTTPS 地址的 API Key 平台渠道", tool.label()));
                return error_to_http_response(&error, Protocol::OpenAiChat);
            }
        }
        if channels.responses && channels.search.is_none() {
            return error_to_http_response(&CanonicalError::bad_request("启用 Responses 网关联网搜索前，请先选择 Search 渠道"), Protocol::OpenAiChat);
        }
        channels
    } else {
        existing_channels.cloned().unwrap_or_default()
    };
    let grp = GroupConfig {
        id: id.clone(),
        slug: req.slug,
        name: req.name,
        description: req.description,
        category: req.category,
        rate_multiplier_bps: req.rate_multiplier_bps,
        supported_models: req.supported_models,
        restrict_models: req.restrict_models.unwrap_or_else(|| {
            guard.groups.iter().find(|group| group.id == id).is_some_and(|group| group.restrict_models)
        }),
        fallback_protocols: req.fallback_protocols,
        model_endpoints: req.model_endpoints.unwrap_or_else(|| {
            guard
                .groups
                .iter()
                .find(|group| group.id == id)
                .map(|group| group.model_endpoints.clone())
                .unwrap_or_default()
        }),
        failback_policy: FailbackPolicy {
            intervals_secs: req.failback_intervals_secs.unwrap_or_else(|| vec![300, 600]),
        },
        visibility: req.visibility,
        min_profit_margin_bps: req.min_profit_margin_bps,
        model_mapping: req.model_mapping,
        system_prompt_enabled: req.system_prompt_enabled,
        system_prompt: req.system_prompt,
        enabled: req.enabled,
        sort_order: resolved_sort_order,
        web_search_price_per_call_nano: req.web_search_price_per_call_nano,
        web_fetch_price_per_call_nano: req.web_fetch_price_per_call_nano.unwrap_or_else(|| {
            guard.groups.iter().find(|group| group.id == id).and_then(|group| group.web_fetch_price_per_call_nano)
        }),
        web_tool_channels,
        deepseek_chat_compatibility: req.deepseek_chat_compatibility.unwrap_or_else(|| {
            guard.groups.iter().find(|group| group.id == id)
                .map(|group| group.deepseek_chat_compatibility.clone()).unwrap_or_default()
        }),
        model_routing: req.model_routing,
        fallback_group_id: req.fallback_group_id.filter(|s| !s.trim().is_empty()),
    };
    state.router.register_group(grp.clone());
    if let Some(pos) = guard.groups.iter().position(|g| g.id == grp.id) {
        guard.groups[pos] = grp.clone();
    } else {
        guard.groups.push(grp.clone());
    }
    guard
        .groups
        .sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    drop(guard);
    state.cache.invalidate_all().await;
    state.persist_site_state().await;
    Json(grp).into_response()
}

#[derive(Deserialize)]
struct ReorderGroupsReq {
    ids: Vec<String>,
}

async fn admin_reorder_groups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ReorderGroupsReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let rank: HashMap<&str, i32> = req
        .ids
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx as i32))
        .collect();
    let tail_start = req.ids.len() as i32;
    for g in &mut guard.groups {
        if let Some(&ord) = rank.get(g.id.as_str()) {
            g.sort_order = ord;
        } else {
            g.sort_order += tail_start;
        }
        state.router.register_group(g.clone());
    }
    guard
        .groups
        .sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    let items = guard.groups.clone();
    drop(guard);
    state.cache.invalidate_all().await;
    Json(json!({ "items": items })).into_response()
}

async fn admin_delete_group(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(pos) = guard.groups.iter().position(|g| g.id == id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该分组"),
            Protocol::OpenAiChat,
        );
    };
    let removed = guard.groups.remove(pos);
    guard.deleted_groups.insert(id.clone(), removed);
    guard.prune_user_group_multipliers();
    state.router.remove_group(&id);
    drop(guard);
    state.cache.invalidate_all().await;
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn admin_restore_group(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(grp) = guard.deleted_groups.remove(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到可恢复的分组"),
            Protocol::OpenAiChat,
        );
    };
    state.router.register_group(grp.clone());
    guard.groups.push(grp.clone());
    drop(guard);
    state.cache.invalidate_all().await;
    state.persist_site_state().await;
    Json(grp).into_response()
}

#[derive(Default, Clone, Serialize)]
struct WindowTokenCounts {
    requests: u64,
    total_tokens: u64,
    value_nano_cny: Option<i64>,
}

fn window_usage(
    ev: &RequestChargeEvent,
    pricing: &refract_store::PricingCatalog,
) -> (u64, Option<i64>) {
    let tokens = ev.usage.uncached_input_tokens
        .saturating_add(ev.usage.cache_read_tokens)
        .saturating_add(ev.usage.cache_write_5m_tokens)
        .saturating_add(ev.usage.cache_write_1h_tokens)
        .saturating_add(ev.usage.output_tokens);
    let value = if ev.is_self_account || ev.cost.base_nano_cny == 0 {
        pricing.calculate_cost_for_group(&ev.model, &ev.usage, None, 10_000, 10_000)
            .ok().map(|cost| cost.base_nano_cny)
    } else {
        Some(ev.cost.base_nano_cny)
    };
    (tokens, value)
}

impl WindowTokenCounts {
    fn add(&mut self, tokens: u64, value: Option<i64>) {
        self.value_nano_cny = if self.requests == 0 {
            value
        } else {
            self.value_nano_cny
                .zip(value)
                .map(|(current, added)| current.saturating_add(added))
        };
        self.requests += 1;
        self.total_tokens = self.total_tokens.saturating_add(tokens);
    }
}

async fn compute_account_window_stats_map(
    state: &AppState,
) -> HashMap<String, (WindowTokenCounts, WindowTokenCounts)> {
    let now = Utc::now();
    let cut_5h = now - chrono::Duration::hours(5);
    let cut_7d = now - chrono::Duration::days(7);
    let pricing = state.cache.pricing_snapshot().await;
    let account_windows: HashMap<_, _> = {
        let guard = state.records.read().await;
        guard
            .accounts
            .values()
            .filter_map(|account| {
                let quota = account.oauth_quota.as_ref()?.normalized_for_display(now);
                let start_5h = quota.window_5h_reset_at.map(|r| r - chrono::Duration::hours(5));
                let start_7d = quota.window_7d_reset_at.map(|r| r - chrono::Duration::days(7));
                Some((account.id.clone(), (start_5h, start_7d)))
            })
            .collect()
    };
    let mut map: HashMap<String, (WindowTokenCounts, WindowTokenCounts)> = HashMap::new();
    let batches = state.mem_logs.batches.lock().await;
    for ev in batches.iter().flatten().rev().take(12_000) {
        let Some(aid) = ev.account_id else {
            continue;
        };
        let ts = event_timestamp(ev);
        if ts < cut_7d || ev.status_code >= 400 || ev.error_kind.is_some() {
            continue;
        }
        let account_id = aid.to_string();
        let (start_5h, start_7d) = account_windows.get(&account_id).copied().unwrap_or_default();
        let in_5h = ts >= start_5h.unwrap_or(cut_5h);
        let in_7d = ts >= start_7d.unwrap_or(cut_7d);
        if !in_5h && !in_7d {
            continue;
        }
        let (tokens, value) = window_usage(ev, &pricing);
        let entry = map.entry(account_id).or_default();
        if in_7d {
            entry.1.add(tokens, value);
        }
        if in_5h {
            entry.0.add(tokens, value);
        }
    }
    map
}

async fn compute_balance_window_stats(
    state: &AppState,
) -> HashMap<String, HashMap<String, WindowTokenCounts>> {
    let now = Utc::now();
    let windows: HashMap<_, Vec<_>> = {
        let records = state.records.read().await;
        records.accounts.values().filter_map(|account| {
            let balance = account.last_balance.as_ref()?;
            let periods: Vec<_> = balance.windows.iter().filter_map(|window| {
                let end = window.resets_at?;
                let start = window.starts_at?;
                (start < now && now < end && window.used > 0.0 && window.used <= window.limit
                    && !(window.period == "monthly" && balance.window_error.is_some()))
                    .then(|| (window.period.clone(), start))
            }).collect();
            (!periods.is_empty()).then(|| (account.id.clone(), periods))
        }).collect()
    };
    if windows.is_empty() {
        return HashMap::new();
    }
    let pricing = state.cache.pricing_snapshot().await;
    let mut stats = HashMap::<String, HashMap<String, WindowTokenCounts>>::new();
    let batches = state.mem_logs.batches.lock().await;
    for ev in batches.iter().flatten().rev().take(12_000) {
        let Some(account_id) = ev.account_id.map(|id| id.to_string()) else { continue };
        let Some(periods) = windows.get(&account_id) else { continue };
        if ev.status_code >= 400 || ev.error_kind.is_some() {
            continue;
        }
        let at = event_timestamp(ev);
        let mut active_periods = periods.iter().filter(|(_, start)| at >= *start && at <= now).peekable();
        if active_periods.peek().is_none() { continue; }
        let (tokens, value) = window_usage(ev, &pricing);
        let account_stats = stats.entry(account_id).or_default();
        for (period, _) in active_periods {
            account_stats.entry(period.clone()).or_default().add(tokens, value);
        }
    }
    stats
}

async fn admin_list_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let win_map = compute_account_window_stats_map(&state).await;
    let balance_win_map = compute_balance_window_stats(&state).await;
    let ids = state.records.read().await.accounts.keys().cloned().collect();
    let antigravity = crate::antigravity_usage::read_account_snapshots(&state, ids).await;
    let guard = state.records.read().await;
    let mut items: Vec<Value> = Vec::with_capacity(guard.accounts.len());
    let now_utc = Utc::now();
    let now = std::time::Instant::now();
    for acc in guard.accounts.values() {
        let health_label = if let Some(reason) = &acc.auth_error {
            json!({ "status": "auth_expired", "reason": reason })
        } else { match state.router.get_account(&acc.id).map(|s| s.health) {
            Some(AccountHealth::Healthy) => json!({ "status": "healthy" }),
            Some(AccountHealth::Cooldown { until, failures, reason }) if until > now => json!({
                "status": "cooldown",
                "failures": failures,
                "reason": reason,
                "until": now_utc + (until - now),
            }),
            Some(AccountHealth::ProbingFailback {
                attempt, reason, next_probe_at, ..
            }) => json!({
                "status": "probing_failback",
                "next_probe_at": now_utc + next_probe_at.saturating_duration_since(now),
                "attempt": attempt,
                "reason": reason
            }),
            Some(AccountHealth::AuthExpired { reason, .. }) => json!({
                "status": "auth_expired",
                "reason": reason
            }),
            Some(AccountHealth::Disabled { reason }) => json!({
                "status": "disabled",
                "reason": reason
            }),
            _ => json!({ "status": "healthy" }),
        }};
        let owner_username = acc
            .owner_tenant_id
            .and_then(|tid| guard.tenants.get(&tid))
            .map(|t| t.username.clone());
        let (oauth_expires_at, oauth_has_refresh_token, oauth_email, oauth_plan_type, oauth_subscription_expires_at) =
            match state.creds.get(&acc.id).await {
                Some(AccountCredential::OAuth { state: st, provider }) => (
                    (st.expires_at_epoch_secs > 0).then_some(st.expires_at_epoch_secs),
                    Some(!st.refresh_token.trim().is_empty()),
                    st.email.or_else(|| (provider == OAuthProvider::ChatGptCodex)
                        .then(|| extract_openai_jwt_claims(&st.access_token).1).flatten()),
                    st.plan_type,
                    st.subscription_expires_at,
                ),
                _ => (None, None, None, None, None),
            };
        let (w5, w7) = win_map.get(&acc.id).cloned().unwrap_or_default();
        let mut acc_view = acc.clone();
        clear_expired_account_blocks_for_view(&mut acc_view, now_utc);
        acc_view.balance_probe = acc.balance_probe_config();
        redact_a6_balance_token(&mut acc_view);
        acc_view.oauth_quota = acc_view
            .oauth_quota
            .as_ref()
            .map(|q| q.normalized_for_display(now_utc));
        items.push(json!({
            "account": acc_view,
            "responses_chat_fallbacks": responses_chat_fallbacks(acc, &guard.groups),
            "a6_actual_cost": state.pg.is_some() && crate::a6_reconciliation::uses_actual_cost(acc)
                && !guard.subscription_cost_plans.contains_key(&acc.id),
            "health": health_label,
            "active_concurrency": state.active_account_conc(&acc.id),
            "effective_temp_unschedulable": acc_view.temp_unschedulable_until.is_some(),
            "effective_rate_limited": acc_view.rate_limit_reset_at.is_some(),
            "effective_overloaded": acc_view.overload_until.is_some(),
            "temp_unschedulable_until": acc_view.temp_unschedulable_until,
            "temp_unschedulable_reason": acc_view.temp_unschedulable_reason,
            "rate_limit_reset_at": acc_view.rate_limit_reset_at,
            "overload_until": acc_view.overload_until,
            "last_balance_checked_at": acc.last_balance_checked_at,
            "last_balance_error": acc.last_balance_error,
            "exhausted_provider_windows": exhausted_provider_windows(acc, now_utc),
            "managed_command_code_balance": acc.manages_command_code_balance(),
            "monthly_cost": guard.subscription_cost_plans.contains_key(&acc.id),
            "owner_tenant_id": acc.owner_tenant_id,
            "owner_username": owner_username,
            "oauth_expires_at": oauth_expires_at,
            "oauth_has_refresh_token": oauth_has_refresh_token,
            "oauth_email": oauth_email,
            "oauth_plan_type": oauth_plan_type,
            "oauth_subscription_expires_at": oauth_subscription_expires_at,
            "window_5h_stats": w5,
            "window_7d_stats": w7,
            "balance_window_stats": balance_win_map.get(&acc.id),
            "antigravity_usage": antigravity.get(&acc.id),
        }));
    }
    items.sort_by(|a, b| {
        a["account"]["name"].as_str().cmp(&b["account"]["name"].as_str())
            .then_with(|| a["account"]["id"].as_str().cmp(&b["account"]["id"].as_str()))
    });
    Json(json!({ "items": items })).into_response()
}

async fn admin_antigravity_usage(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    match crate::antigravity_usage::read_usage().await {
        Ok(snapshot) => Json(json!({ "snapshot": snapshot })).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

fn exhausted_provider_windows(account: &AccountAdminRecord, now: DateTime<Utc>) -> Vec<Option<DateTime<Utc>>> {
    let quota = crate::state::account_provider_quota(account);
    if !quota.is_exhausted(now.timestamp()) { return Vec::new(); }
    quota.windows.into_iter()
        .filter(|(pct, reset)| pct.is_finite() && *pct >= 100.0 && reset.is_none_or(|t| t > now.timestamp()))
        .map(|(_, reset)| reset.and_then(|t| DateTime::from_timestamp(t, 0)))
        .collect()
}

fn responses_chat_fallbacks<'a>(account: &'a AccountAdminRecord, groups: &[GroupConfig]) -> Vec<&'a str> {
    let chat_route = |model: &str, fallback: &[Protocol]| {
        matches!(account.select_model_protocol(Protocol::OpenAiResponses, fallback, model),
            Some((Protocol::OpenAiChat, ExecutionPath::IrPath)))
    };
    account.model_protocol_checks.iter()
        .filter(|(_, checks)| checks.get(Protocol::OpenAiChat.id()) == Some(&ProtocolProbeStatus::Supported))
        .filter(|(model, _)| {
            if account.owner_tenant_id.is_some() {
                return chat_route(model, &crate::pipeline::SELF_CHAT_PROTOCOLS);
            }
            groups.iter().any(|group| group.enabled
                && (account.group_id == group.id || account.group_ids.contains(&group.id))
                && chat_route(model, &group.fallback_protocols))
        })
        .map(|(model, _)| model.as_str()).collect()
}

fn classify_probe_for_view(status: &mut ProtocolProbeStatus) {
    if let ProtocolProbeStatus::Unsupported { reason } = status
        && !crate::state::is_confirmed_protocol_rejection(reason)
        && !reason.contains("不适用") && !reason.starts_with("ChatGPT Codex OAuth")
    {
        *status = ProtocolProbeStatus::Inconclusive { reason: crate::pipeline::redact_sensitive_text(reason) };
    }
}

fn clear_expired_account_blocks_for_view(account: &mut AccountAdminRecord, now: DateTime<Utc>) {
    for status in account.probe_results.values_mut().chain(
        account.model_protocol_checks.values_mut().flat_map(|checks| checks.values_mut())
    ) {
        classify_probe_for_view(status);
    }
    account.model_rate_limits.retain(|_, until| *until > now);
    account.temp_unschedulable_until = account.temp_unschedulable_until.filter(|until| *until > now);
    account.rate_limit_reset_at = account.rate_limit_reset_at.filter(|until| *until > now);
    account.overload_until = account.overload_until.filter(|until| *until > now);
    if account.temp_unschedulable_until.is_none() {
        account.temp_unschedulable_reason = None;
    }
}

fn normalize_account_groups(group_id: Option<String>, group_ids: Vec<String>) -> (String, Vec<String>) {
    let mut normalized = Vec::new();
    for gid in group_id.into_iter().chain(group_ids) {
        let clean = gid.trim().to_string();
        if !clean.is_empty() && !normalized.contains(&clean) {
            normalized.push(clean);
        }
    }
    let primary = normalized.first().cloned().unwrap_or_default();
    (primary, normalized)
}

fn default_acc_platform() -> String {
    "openai".to_string()
}

fn default_acc_account_type() -> String {
    "api_key".to_string()
}

fn default_platforms_protocols(platform: &str) -> Vec<Protocol> {
    match platform.to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => vec![Protocol::AnthropicMessages, Protocol::OpenAiChat],
        "gemini" | "antigravity" => vec![Protocol::GeminiGenAi, Protocol::GeminiImage],
        "command_code" => vec![
            Protocol::OpenAiChat,
            Protocol::OpenAiResponses,
            Protocol::AnthropicMessages,
        ],
        "open_design" => vec![Protocol::OpenAiChat],
        "deepseek" | "kimi" | "zhipu" | "minimax" | "opencode_go" | "codebuddy" => {
            vec![Protocol::OpenAiChat, Protocol::AnthropicMessages]
        }
        "grok" | "perplexity" => vec![Protocol::OpenAiChat, Protocol::OpenAiResponses],
        _ => vec![
            Protocol::OpenAiChat,
            Protocol::OpenAiResponses,
            Protocol::OpenAiImage,
        ],
    }
}

#[derive(Deserialize)]
struct UpsertAccountReq {
    id: Option<String>,
    owner_tenant_id: Option<Uuid>,
    group_id: Option<String>,
    #[serde(default)]
    group_ids: Vec<String>,
    name: String,
    note: Option<String>,
    #[serde(default = "default_acc_platform")]
    platform: String,
    #[serde(default = "default_acc_account_type")]
    account_type: String,
    #[serde(default)]
    extra_meta: BTreeMap<String, String>,
    role: AccountRole,
    priority: u32,
    #[serde(default = "default_weight")]
    weight: u32,
    #[serde(default, deserialize_with = "deserialize_account_concurrency")]
    concurrency_limit: Option<Option<u32>>,
    #[serde(default)]
    responses_websocket: Option<bool>,
    #[serde(default)]
    codex_request_compression: Option<bool>,
    #[serde(default)]
    codex_service_tier: Option<String>,
    base_url: String,
    #[serde(default)]
    protocol_overrides: BTreeMap<Protocol, String>,
    #[serde(default)]
    enabled_protocols: Vec<Protocol>,
    #[serde(default)]
    capabilities: CapabilityFlags,
    credential: Option<AccountCredential>,
    #[serde(default)]
    proxy: AccountProxyConfig,
    #[serde(default)]
    proxy_id: Option<String>,
    #[serde(default)]
    profile: ProfileKind,
    balance_probe: Option<BalanceProbeConfig>,
    #[serde(default = "default_cost_bps")]
    cost_multiplier_bps: u32,
    #[serde(default)]
    declared_multiplier_bps: Option<u32>,
    #[serde(default)]
    model_cost_multipliers_bps: BTreeMap<String, u32>,
    #[serde(default)]
    web_tool_costs: Option<WebToolCosts>,
    #[serde(default)]
    allowed_models: Vec<String>,
    #[serde(default)]
    upstream_models: Vec<String>,
    #[serde(default)]
    model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    oauth_quota: Option<OAuthQuotaSnapshot>,
    #[serde(default = "default_acc_enabled")]
    enabled: bool,
    #[serde(default)]
    probe_results: BTreeMap<Protocol, ProtocolProbeStatus>,
    #[serde(default)]
    protocol_probe_models: BTreeMap<Protocol, String>,
    #[serde(default)]
    pool_mode: bool,
    #[serde(default = "default_req_pool_retry_count")]
    pool_mode_retry_count: u32,
    #[serde(default = "default_req_pool_retry_codes")]
    pool_mode_retry_status_codes: Vec<u16>,
    #[serde(default)]
    temp_unschedulable_enabled: bool,
    #[serde(default)]
    temp_unschedulable_rules: Vec<TempUnschedulableRule>,
    #[serde(default)]
    auto_pause_5h_threshold: Option<f64>,
    #[serde(default)]
    auto_pause_7d_threshold: Option<f64>,
    #[serde(default)]
    compact_model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    intercept_warmup: bool,
    #[serde(default)]
    blocked_betas: Vec<String>,
    /// Optional pinned machine identity for this account.
    #[serde(default)]
    pub device: Option<refract_upstream::transport::DeviceProfile>,
}

const DEFAULT_ACCOUNT_CONCURRENCY: u32 = 5;

fn saved_account_concurrency(requested: Option<Option<u32>>, existing: Option<&AccountAdminRecord>) -> Option<u32> {
    requested.unwrap_or_else(|| existing.map_or(Some(DEFAULT_ACCOUNT_CONCURRENCY), |account| account.concurrency_limit))
}

fn saved_account_models(requested: Vec<String>, existing: Option<&AccountAdminRecord>) -> Vec<String> {
    if requested.is_empty() {
        existing.map(|account| account.upstream_models.clone()).unwrap_or_default()
    } else {
        requested
    }
}


fn deserialize_account_concurrency<'de, D>(deserializer: D) -> Result<Option<Option<u32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u32>::deserialize(deserializer).map(Some)
}

fn default_req_pool_retry_count() -> u32 {
    3
}

fn default_req_pool_retry_codes() -> Vec<u16> {
    vec![401, 403, 429]
}

fn default_weight() -> u32 {
    100
}

fn default_cost_bps() -> u32 {
    10000
}

fn default_acc_enabled() -> bool {
    true
}

#[derive(Deserialize)]
struct SelfAccountAssignment {
    owner_tenant_id: Uuid,
    #[serde(default)]
    member_tenant_ids: Vec<Uuid>,
    transfer_preview: Option<String>,
}

#[derive(Deserialize)]
struct PlatformAccountAssignment {
    group_ids: Vec<String>,
    role: AccountRole,
    priority: u32,
}

async fn admin_restore_platform_account(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
    Json(assignment): Json<PlatformAccountAssignment>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let bad_request = |message| error_to_http_response(&CanonicalError::bad_request(message), Protocol::OpenAiChat);
    let (group_id, group_ids) = normalize_account_groups(None, assignment.group_ids);
    {
        let mut records = state.records.write().await;
        if group_ids.is_empty() || group_ids.iter().any(|id| !records.groups.iter().any(|group| &group.id == id)) {
            return bad_request("请选择至少一个有效的平台分组");
        }
        let Some(account) = records.accounts.get_mut(&id) else {
            return bad_request("未找到可转回的平台账号");
        };
        if account.owner_tenant_id.is_some() {
            account.owner_tenant_id = None;
            account.member_tenant_ids.clear();
            account.group_id = group_id;
            account.group_ids = group_ids;
            account.role = assignment.role;
            account.priority = assignment.priority;
            account.admin_managed_proxy = false;
            let runtime = account.upstream_runtime();
            state.router.upsert_account(AccountSlot {
                id: account.id.clone(),
                group_id: account.group_id.clone(),
                group_ids: account.group_ids.clone(),
                name: account.name.clone(),
                role: account.role,
                priority: account.priority,
                weight: account.weight,
                endpoint: runtime.endpoint.clone(),
                capabilities: runtime.capabilities.clone(),
                health: if account.enabled { AccountHealth::Healthy } else {
                    AccountHealth::Disabled { reason: "管理员已禁用".into() }
                },
            });
            state.sync_account_constraints_to_router(account);
            state.router.update_account_load(&id, state.active_account_conc(&id), false);
            records.runtimes.insert(id.clone(), runtime);
        } else if account.group_id != group_id || account.group_ids != group_ids
            || account.role != assignment.role || account.priority != assignment.priority
        {
            return error_to_http_response(&CanonicalError::new(ErrorKind::BadRequest, 409,
                "渠道已属于平台，请刷新后在渠道编辑中调整"), Protocol::OpenAiChat);
        }
    }
    state.cache.invalidate_all().await;
    if !state.persist_site_state_checked().await {
        return error_to_http_response(&CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "渠道归属暂时无法保存"), Protocol::OpenAiChat);
    }
    Json(json!({"updated": id})).into_response()
}

fn platform_transfer_impact(
    records: &crate::state::LocalRuntimeRecords,
    account: &AccountAdminRecord,
) -> Value {
    let mut groups = Vec::new();
    for group in &records.groups {
        let bound = account.group_id == group.id || account.group_ids.contains(&group.id);
        let pinned: Vec<_> = group.model_routing.iter()
            .filter(|(_, ids)| ids.contains(&account.id)).map(|(model, _)| model.as_str()).collect();
        if !bound && pinned.is_empty() {
            continue;
        }
        let other_channels: Vec<_> = records.accounts.values().filter(|other| {
            other.id != account.id && other.enabled && other.owner_tenant_id.is_none()
                && (other.group_id == group.id || other.group_ids.contains(&group.id))
        }).collect();
        let models: std::collections::BTreeSet<_> = group.supported_models.iter().chain(group.model_mapping.keys())
            .filter(|model| !model.contains('*') && crate::state::account_supports_group_model(account, model, group.mapped_model(model)))
            .filter(|model| !other_channels.iter().any(|other| {
                crate::state::account_supports_group_model(other, model, group.mapped_model(model))
            })).collect();
        groups.push(json!({"id": group.id, "name": group.name, "bound": bound, "pinned_models": pinned,
            "loses_all_channels": bound && other_channels.is_empty(), "loses_models": models}));
    }
    json!({
        "groups": groups,
        "has_monthly_cost": records.subscription_cost_plans.contains_key(&account.id),
        "clears_balance_probe": account.balance_probe.is_some(),
        "keeps_proxy": !matches!(account.runtime.proxy, AccountProxyConfig::Direct),
    })
}

async fn admin_account_assignment_preview(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    let records = state.records.read().await;
    let Some(account) = records.accounts.get(&id).filter(|account| account.owner_tenant_id.is_none()) else {
        return error_to_http_response(&CanonicalError::bad_request("未找到该平台渠道"), Protocol::OpenAiChat);
    };
    let mut impact = platform_transfer_impact(&records, account);
    impact["revision"] = json!(hash_secret(&impact.to_string()));
    Json(impact).into_response()
}

async fn admin_assign_self_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut assignment): Json<SelfAccountAssignment>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let mut seen = HashSet::from([assignment.owner_tenant_id]);
    assignment.member_tenant_ids.retain(|id| seen.insert(*id));
    let mut guard = state.records.write().await;
    if seen.iter().any(|id| !guard.tenants.get(id).is_some_and(|tenant| tenant.active && tenant.allow_self_accounts)) {
        return error_to_http_response(
            &CanonicalError::bad_request("请选择已启用且允许使用自建账号的用户"),
            Protocol::OpenAiChat,
        );
    }
    let Some(account) = guard.accounts.get(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该渠道"),
            Protocol::OpenAiChat,
        );
    };
    let transferring = account.owner_tenant_id.is_none();
    if transferring {
        let revision = hash_secret(&platform_transfer_impact(&guard, account).to_string());
        if assignment.transfer_preview.as_deref() != Some(revision.as_str()) {
            return error_to_http_response(&CanonicalError::new(ErrorKind::BadRequest, 409,
                "请重新查看转移影响并确认"), Protocol::OpenAiChat);
        }
        let endpoint = &account.runtime.endpoint;
        let credential = state.creds.get(&id).await;
        let token_url = match &credential {
            Some(AccountCredential::OAuth { state, .. }) => Some(&state.token_url),
            _ => None,
        };
        if std::iter::once(&endpoint.base_url).chain(endpoint.overrides.values()).chain(token_url)
            .any(|url| refract_upstream::proxy::validate_public_url(url).is_err())
        {
            return error_to_http_response(&CanonicalError::bad_request("请先为渠道配置自建账号可访问的公网端点"), Protocol::OpenAiChat);
        }
        state.router.remove_account(&id);
        for group in &mut guard.groups {
            if group.model_routing.values().any(|ids| ids.contains(&id)) {
                group.model_routing.retain(|_, ids| {
                    ids.retain(|channel| channel != &id);
                    !ids.is_empty()
                });
                state.router.register_group(group.clone());
            }
        }
        let now = Utc::now();
        for bill in guard.subscription_costs.iter_mut().filter(|bill| bill.account_id == id) {
            bill.close(now);
        }
        if let Some(plan) = guard.subscription_cost_plans.get_mut(&id) {
            plan.auto_renew = false;
        }
    } else if assignment.transfer_preview.is_some() && (account.owner_tenant_id != Some(assignment.owner_tenant_id)
        || account.member_tenant_ids != assignment.member_tenant_ids)
    {
        return error_to_http_response(&CanonicalError::new(ErrorKind::BadRequest, 409,
            "渠道归属已变更，请刷新后重试"), Protocol::OpenAiChat);
    }
    let account = guard.accounts.get_mut(&id).expect("account stays present under the write lock");
    if transferring {
        account.balance_probe = None;
        account.last_balance = None;
        account.last_balance_checked_at = None;
        account.last_balance_error = None;
        account.group_id.clear();
        account.group_ids.clear();
        account.admin_managed_proxy = !matches!(account.runtime.proxy, AccountProxyConfig::Direct);
    }
    account.owner_tenant_id = Some(assignment.owner_tenant_id);
    account.member_tenant_ids = assignment.member_tenant_ids;
    let runtime = account.upstream_runtime();
    guard.runtimes.insert(id.clone(), runtime);
    drop(guard);
    state.cache.invalidate_all().await;
    if !state.persist_site_state_checked().await {
        return error_to_http_response(&CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "渠道归属暂时无法保存"), Protocol::OpenAiChat);
    }
    Json(json!({ "updated": id })).into_response()
}

async fn admin_upsert_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertAccountReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    if let Err(error) = validate_new_account_credential(req.credential.as_ref()) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    if req.web_tool_costs.as_ref().is_some_and(|costs| !costs.validate()) {
        return error_to_http_response(&CanonicalError::bad_request("请输入有效的联网工具单次成本"), Protocol::OpenAiChat);
    }
    let id = req.id.unwrap_or_else(|| Uuid::now_v7().to_string());
    let mut endpoint = ProtocolEndpointConfig::new(req.base_url);
    for (p, u) in req.protocol_overrides {
        endpoint = endpoint.with_override(p, u);
    }
    let protos = if req.enabled_protocols.is_empty() {
        default_platforms_protocols(&req.platform)
    } else {
        req.enabled_protocols
    };
    for p in protos {
        endpoint = endpoint.with_enabled_protocol(p);
    }

    let (existing, resolved_proxy, clean_proxy_id) = {
        let guard = state.records.read().await;
        let ex = guard.accounts.get(&id).cloned();
        let pid = req
            .proxy_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let rp = if let Some(ref p_id) = pid {
            guard
                .managed_proxies
                .iter()
                .find(|p| &p.id == p_id)
                .map(resolve_proxy_config_for_record)
                .unwrap_or_else(|| req.proxy.clone())
        } else {
            req.proxy.clone()
        };
        (ex, rp, pid)
    };
    let existing_owner = existing.as_ref().and_then(|e| e.owner_tenant_id);
    let owner_tenant_id = req.owner_tenant_id.or(existing_owner);
    if let Some(owner) = req.owner_tenant_id {
        let guard = state.records.read().await;
        if (existing.is_some() && existing_owner != Some(owner))
            || !guard.tenants.get(&owner).is_some_and(|t| t.active && t.allow_self_accounts)
            || req.group_id.is_some() || !req.group_ids.is_empty()
        {
            return error_to_http_response(
                &CanonicalError::bad_request("自建账号仅能导入至已开通权限的用户，且不能绑定平台分组"),
                Protocol::OpenAiChat,
            );
        }
    }

    let cred_supplied = req.credential.is_some();
    let cred_kind = if let Some(cred) = req.credential {
        let kind = match &cred {
            AccountCredential::ApiKey { .. } => "api_key".to_string(),
            AccountCredential::OAuth { provider, .. } => format!("oauth:{provider:?}"),
        };
        state.creds.upsert(id.clone(), cred).await;
        kind
    } else if let Some(prev) = &existing {
        prev.credential_kind.clone()
    } else {
        return error_to_http_response(
            &CanonicalError::bad_request("新建上游账户必须提供认证凭据"),
            Protocol::OpenAiChat,
        );
    };

    let (primary_group_id, group_ids) = normalize_account_groups(req.group_id, req.group_ids);
    endpoint.codex_request_compression = req.codex_request_compression.unwrap_or_else(|| {
        existing.as_ref().is_some_and(|account| account.runtime.endpoint.codex_request_compression)
    });
    endpoint.codex_service_tier = match saved_codex_service_tier(req.codex_service_tier.as_deref(), existing.as_ref()) {
        Ok(tier) => tier,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let slot = AccountSlot {
        id: id.clone(),
        group_id: primary_group_id.clone(),
        group_ids: group_ids.clone(),
        name: req.name.clone(),
        role: req.role,
        priority: req.priority,
        weight: req.weight,
        endpoint: endpoint.clone(),
        capabilities: req.capabilities.clone(),
        health: if req.enabled {
            AccountHealth::Healthy
        } else {
            AccountHealth::Disabled {
                reason: "管理员已禁用".to_string(),
            }
        },
    };

    let balance_probe = req
        .balance_probe
        .or_else(|| existing.as_ref().and_then(|e| e.balance_probe.clone()))
        .or_else(|| {
            if req.platform == "command_code" && cred_kind == "api_key" {
                balance_probe_preset("command_code")
            } else {
                None
            }
        });
    let oauth_quota = req
        .oauth_quota
        .or_else(|| existing.as_ref().and_then(|e| e.oauth_quota.clone()));
    let upstream_models = saved_account_models(req.upstream_models, existing.as_ref());
    let mut rec = AccountAdminRecord {
        id: id.clone(),
        group_id: primary_group_id,
        group_ids,
        name: req.name,
        note: req.note.unwrap_or_default(),
        platform: req.platform,
        account_type: req.account_type,
        extra_meta: req.extra_meta,
        role: req.role,
        priority: req.priority,
        weight: req.weight,
        concurrency_limit: saved_account_concurrency(req.concurrency_limit, existing.as_ref()),
        responses_websocket: req
            .responses_websocket
            .unwrap_or_else(|| existing.as_ref().is_some_and(|e| e.responses_websocket)),
        credential_kind: cred_kind,
        auth_error: existing.as_ref().filter(|_| !cred_supplied).and_then(|account| account.auth_error.clone()),
        balance_probe,
        last_balance: existing.as_ref().and_then(|e| e.last_balance.clone()),
        probe_results: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint))
            .map(|account| account.probe_results.clone()).unwrap_or_default(),
        protocol_probe_models: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint))
            .map(|account| account.protocol_probe_models.clone()).unwrap_or_default(),
        model_protocol_checks: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint)
                && account.runtime.proxy == resolved_proxy && account.runtime.profile == req.profile)
            .map(|account| account.model_protocol_checks.clone()).unwrap_or_default(),
        model_protocol_modes: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint)
                && account.runtime.proxy == resolved_proxy && account.runtime.profile == req.profile)
            .map(|account| account.model_protocol_modes.clone()).unwrap_or_default(),
        cost_multiplier_bps: req.cost_multiplier_bps,
        declared_multiplier_bps: req.declared_multiplier_bps,
        model_cost_multipliers_bps: req.model_cost_multipliers_bps,
        web_tool_costs: req.web_tool_costs.or_else(|| existing.as_ref().map(|account| account.web_tool_costs.clone()))
            .unwrap_or_default(),
        allowed_models: req.allowed_models,
        upstream_models,
        model_mapping: req.model_mapping,
        proxy_id: clean_proxy_id,
        admin_managed_proxy: false,
        oauth_quota,
        enabled: req.enabled,
        owner_tenant_id,
        member_tenant_ids: Vec::new(),
        fingerprint_monitor: None,
        pool_mode: req.pool_mode,
        pool_mode_retry_count: req.pool_mode_retry_count.max(1),
        pool_mode_retry_status_codes: if req.pool_mode_retry_status_codes.is_empty() {
            vec![401, 403, 429]
        } else {
            req.pool_mode_retry_status_codes
        },
        temp_unschedulable_enabled: req.temp_unschedulable_enabled,
        temp_unschedulable_rules: req.temp_unschedulable_rules,
        temp_unschedulable_until: existing.as_ref().and_then(|e| e.temp_unschedulable_until),
        temp_unschedulable_reason: existing
            .as_ref()
            .and_then(|e| e.temp_unschedulable_reason.clone()),
        rate_limit_reset_at: existing.as_ref().and_then(|e| e.rate_limit_reset_at),
        overload_until: existing.as_ref().and_then(|e| e.overload_until),
        model_rate_limits: existing
            .as_ref()
            .map(|e| e.model_rate_limits.clone())
            .unwrap_or_default(),
        auto_pause_5h_threshold: req.auto_pause_5h_threshold,
        auto_pause_7d_threshold: req.auto_pause_7d_threshold,
        compact_model_mapping: req.compact_model_mapping,
        intercept_warmup: req.intercept_warmup,
        blocked_betas: req.blocked_betas,
        last_balance_checked_at: existing.as_ref().and_then(|e| e.last_balance_checked_at),
        last_balance_error: existing.as_ref().and_then(|e| e.last_balance_error.clone()),
        balance_alert_cycle: existing.as_ref().map(|account| account.balance_alert_cycle.clone()).unwrap_or_default(),
        openai_403_strikes: existing
            .as_ref()
            .map(|e| e.openai_403_strikes.clone())
            .unwrap_or_default(),

        runtime: AccountRuntimeDto {
            endpoint,
            capabilities: req.capabilities,
            proxy: resolved_proxy,
            profile: req.profile,
            device: req.device,
        },
    };

    let refresh_metadata = req.enabled && (cred_supplied || existing.as_ref().is_none_or(|account|
        !account.enabled || account.runtime.endpoint.base_url != rec.runtime.endpoint.base_url));
    let need_fetch_models = rec.upstream_models.is_empty();

    let mut guard = state.records.write().await;
    if let Some(current) = guard.accounts.get(&id) {
        rec.owner_tenant_id = current.owner_tenant_id;
        rec.member_tenant_ids.clone_from(&current.member_tenant_ids);
        rec.fingerprint_monitor.clone_from(&current.fingerprint_monitor);
        if rec.owner_tenant_id.is_some() {
            rec.group_id.clear();
            rec.group_ids.clear();
        }
    }
    rec.admin_managed_proxy = rec.owner_tenant_id.is_some() && !matches!(rec.runtime.proxy, AccountProxyConfig::Direct);
    guard.runtimes.insert(id.clone(), rec.upstream_runtime());
    guard.accounts.insert(id.clone(), rec.clone());
    if rec.owner_tenant_id.is_none() {
        state.router.upsert_account(slot);
        state.sync_account_constraints_to_router(&rec);
    }
    drop(guard);
    state.persist_site_state().await;

    if refresh_metadata {
        let bg_state = state.clone();
        let bg_id = id.clone();
        tokio::spawn(async move {
            refresh_new_account_metadata(bg_state, bg_id, need_fetch_models).await;
        });
    }
    let mut view = rec;
    redact_a6_balance_token(&mut view);
    Json(view).into_response()
}

async fn admin_delete_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    if let Some(acc) = guard.accounts.remove(&id) {
        guard.deleted_accounts.insert(id.clone(), acc);
        let now = Utc::now();
        for bill in guard.subscription_costs.iter_mut().filter(|bill| bill.account_id == id) {
            bill.close(now);
        }
        if let Some(plan) = guard.subscription_cost_plans.get_mut(&id) {
            plan.auto_renew = false;
        }
    }
    guard.runtimes.remove(&id);
    drop(guard);
    state.router.remove_account(&id);
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn admin_restore_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(mut acc) = guard.deleted_accounts.remove(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到可恢复的账户"),
            Protocol::OpenAiChat,
        );
    };
    let runtime = acc.upstream_runtime();
    let (_, normalized_groups) = normalize_account_groups(Some(acc.group_id.clone()), acc.group_ids.clone());
    let slot = AccountSlot {
        id: acc.id.clone(),
        group_id: acc.group_id.clone(),
        group_ids: normalized_groups,
        name: acc.name.clone(),
        role: acc.role,
        priority: acc.priority,
        weight: acc.weight,
        endpoint: acc.runtime.endpoint.clone(),
        capabilities: acc.runtime.capabilities.clone(),
        health: if acc.enabled {
            AccountHealth::Healthy
        } else {
            AccountHealth::Disabled {
                reason: "管理员已禁用".to_string(),
            }
        },
    };
    state.router.upsert_account(slot);
    guard.runtimes.insert(id.clone(), runtime);
    guard.accounts.insert(id, acc.clone());
    redact_a6_balance_token(&mut acc);
    Json(acc).into_response()
}

async fn admin_duplicate_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let orig = {
        let guard = state.records.read().await;
        guard.accounts.get(&id).cloned()
    };
    let Some(mut copy) = orig else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该上游账户"),
            Protocol::OpenAiChat,
        );
    };
    let new_id = Uuid::now_v7().to_string();
    copy.id = new_id.clone();
    copy.name = format!("{} (副本)", copy.name);
    copy.enabled = false;
    copy.last_balance = None;
    copy.balance_alert_cycle = Default::default();
    copy.temp_unschedulable_until = None;
    copy.temp_unschedulable_reason = None;
    copy.rate_limit_reset_at = None;
    copy.overload_until = None;
    copy.model_rate_limits.clear();
    copy.last_balance_checked_at = None;
    copy.last_balance_error = None;
    copy.openai_403_strikes.clear();

    copy.member_tenant_ids.clear();
    copy.fingerprint_monitor = None;
    let runtime = copy.upstream_runtime();
    let (_, normalized_copy_groups) =
        normalize_account_groups(Some(copy.group_id.clone()), copy.group_ids.clone());
    copy.group_ids = normalized_copy_groups.clone();
    let slot = AccountSlot {
        id: new_id.clone(),
        group_id: copy.group_id.clone(),
        group_ids: normalized_copy_groups,
        name: copy.name.clone(),
        role: copy.role,
        priority: copy.priority,
        weight: copy.weight,
        endpoint: copy.runtime.endpoint.clone(),
        capabilities: copy.runtime.capabilities.clone(),
        health: AccountHealth::Disabled {
            reason: "复制账号默认暂停".to_string(),
        },
    };
    if copy.owner_tenant_id.is_none() {
        state.router.upsert_account(slot);
    }
    let mut guard = state.records.write().await;
    guard.runtimes.insert(new_id.clone(), runtime);
    guard.accounts.insert(new_id, copy.clone());
    redact_a6_balance_token(&mut copy);
    Json(copy).into_response()
}

#[derive(Deserialize)]
struct BatchAccountReq {
    ids: Vec<String>,
    enabled: Option<bool>,
    role: Option<AccountRole>,
    priority: Option<u32>,
}

async fn admin_batch_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BatchAccountReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let mut updated = 0usize;
    for id in &req.ids {
        if let Some(acc) = guard.accounts.get_mut(id) {
            if let Some(en) = req.enabled {
                acc.enabled = en;
            }
            if let Some(r) = req.role {
                acc.role = r;
            }
            if let Some(p) = req.priority {
                acc.priority = p;
            }
            if let Some(mut slot) = state.router.get_account(id) {
                slot.role = acc.role;
                slot.priority = acc.priority;
                if !acc.enabled {
                    slot.health = AccountHealth::Disabled { reason: "已停用".to_string() };
                } else if matches!(slot.health, AccountHealth::Disabled { .. }) {
                    slot.health = AccountHealth::Healthy;
                }
                state.router.upsert_account(slot);
                state.sync_account_constraints_to_router(acc);
            }
            updated += 1;
        }
    }
    drop(guard);
    if updated > 0 && !state.persist_site_state_checked().await {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "渠道状态暂时无法保存，请重试"),
            Protocol::OpenAiChat,
        );
    }
    Json(json!({ "updated": updated })).into_response()
}

async fn admin_export_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let accounts: Vec<AccountAdminRecord> = {
        let guard = state.records.read().await;
        guard.accounts.values().cloned().collect()
    };
    let mut items = Vec::with_capacity(accounts.len());
    for mut acc in accounts {
        let (_, gids) = normalize_account_groups(Some(acc.group_id.clone()), acc.group_ids.clone());
        let cred = state.creds.get(&acc.id).await;
        redact_a6_balance_token(&mut acc);
        items.push(json!({
            "id": acc.id,
            "group_id": acc.group_id,
            "group_ids": gids,
            "name": acc.name,
            "note": acc.note,
            "platform": acc.platform,
            "account_type": acc.account_type,
            "extra_meta": acc.extra_meta,
            "role": acc.role,
            "priority": acc.priority,
            "weight": acc.weight,
            "concurrency_limit": acc.concurrency_limit,
            "responses_websocket": acc.responses_websocket,
            "codex_request_compression": acc.runtime.endpoint.codex_request_compression,
            "codex_service_tier": acc.runtime.endpoint.codex_service_tier.map(|tier| tier.as_str()).unwrap_or(""),
            "base_url": acc.runtime.endpoint.base_url,
            "protocol_overrides": acc.runtime.endpoint.overrides,
            "enabled_protocols": acc.runtime.endpoint.enabled_protocols,
            "capabilities": acc.runtime.capabilities,
            "cost_multiplier_bps": acc.cost_multiplier_bps,
            "declared_multiplier_bps": acc.declared_multiplier_bps,
            "model_cost_multipliers_bps": acc.model_cost_multipliers_bps,
            "web_tool_costs": acc.web_tool_costs,
            "allowed_models": acc.allowed_models,
            "upstream_models": acc.upstream_models,
            "model_mapping": acc.model_mapping,
            "balance_probe": acc.balance_probe,
            "proxy": acc.runtime.proxy,
            "proxy_id": acc.proxy_id,
            "oauth_quota": acc.oauth_quota,
            "profile": acc.runtime.profile,
            "enabled": acc.enabled,
            "credential": cred,
        }));
    }
    Json(json!({
        "exported_at": Utc::now(),
        "count": items.len(),
        "items": items,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ImportAccountsReq {
    items: Vec<UpsertAccountReq>,
}

async fn admin_import_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ImportAccountsReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    for item in &req.items {
        if item.web_tool_costs.as_ref().is_some_and(|costs| !costs.validate()) {
            return error_to_http_response(&CanonicalError::bad_request("请输入有效的联网工具单次成本"), Protocol::OpenAiChat);
        }
        if let Err(error) = saved_codex_service_tier(item.codex_service_tier.as_deref(), None) {
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
        if let Err(error) = validate_new_account_credential(item.credential.as_ref()) {
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
    }
    let mut imported = 0usize;
    let mut to_refresh: Vec<(String, bool)> = Vec::new();
    for item in req.items {
        let id = item.id.unwrap_or_else(|| Uuid::now_v7().to_string());
        let base_url_non_empty = !item.base_url.trim().is_empty();
        let mut endpoint = ProtocolEndpointConfig::new(item.base_url);
        endpoint.codex_request_compression = item.codex_request_compression.unwrap_or(false);
        endpoint.codex_service_tier = saved_codex_service_tier(item.codex_service_tier.as_deref(), None).unwrap_or(None);
        for (p, u) in item.protocol_overrides {
            endpoint = endpoint.with_override(p, u);
        }
        let protos = if item.enabled_protocols.is_empty() {
            default_platforms_protocols(&item.platform)
        } else {
            item.enabled_protocols
        };
        for p in &protos {
            endpoint = endpoint.with_enabled_protocol(*p);
        }
        let cred = item.credential.unwrap_or(AccountCredential::ApiKey {
            key: "sk-imported-placeholder".to_string(),
            header_style: None,
        });
        let cred_kind = match &cred {
            AccountCredential::ApiKey { .. } => "api_key".to_string(),
            AccountCredential::OAuth { provider, .. } => format!("oauth:{provider:?}"),
        };
        state.creds.upsert(id.clone(), cred).await;
        let (primary_group_id, group_ids) = normalize_account_groups(item.group_id, item.group_ids);
        let mut capabilities = item.capabilities.clone();
        if protos.contains(&Protocol::OpenAiImage)
            || protos.contains(&Protocol::GeminiImage)
            || item.platform == "image"
        {
            capabilities.image_generation = true;
        }
        let slot = AccountSlot {
            id: id.clone(),
            group_id: primary_group_id.clone(),
            group_ids: group_ids.clone(),
            name: item.name.clone(),
            role: item.role,
            priority: item.priority,
            weight: item.weight,
            endpoint: endpoint.clone(),
            capabilities: capabilities.clone(),
            health: if item.enabled {
                AccountHealth::Healthy
            } else {
                AccountHealth::Disabled {
                    reason: "导入后待启用".to_string(),
                }
            },
        };
        state.router.upsert_account(slot);
        let refresh_metadata = item.enabled && base_url_non_empty;
        let need_fetch_models = item.upstream_models.is_empty();
        let rec = AccountAdminRecord {
            id: id.clone(),
            group_id: primary_group_id,
            group_ids,
            name: item.name,
            note: item.note.unwrap_or_default(),
            platform: item.platform,
            account_type: item.account_type,
            extra_meta: item.extra_meta,
            role: item.role,
            priority: item.priority,
            weight: item.weight,
            concurrency_limit: item.concurrency_limit.unwrap_or(Some(DEFAULT_ACCOUNT_CONCURRENCY)),
            responses_websocket: item.responses_websocket.unwrap_or(false),
            credential_kind: cred_kind,
            balance_probe: item.balance_probe,
            auth_error: None,
            last_balance: None,
            probe_results: item.probe_results,
            protocol_probe_models: item.protocol_probe_models,
            model_protocol_checks: BTreeMap::new(),
            model_protocol_modes: BTreeMap::new(),
            cost_multiplier_bps: item.cost_multiplier_bps,
            declared_multiplier_bps: item.declared_multiplier_bps,
            model_cost_multipliers_bps: item.model_cost_multipliers_bps,
            web_tool_costs: item.web_tool_costs.unwrap_or_default(),
            allowed_models: item.allowed_models,
            upstream_models: item.upstream_models,
            model_mapping: item.model_mapping,
            proxy_id: item.proxy_id,
            admin_managed_proxy: false,
            oauth_quota: item.oauth_quota,
            enabled: item.enabled,
            owner_tenant_id: None,
            member_tenant_ids: Vec::new(),
            fingerprint_monitor: None,
            pool_mode: item.pool_mode,
            pool_mode_retry_count: item.pool_mode_retry_count.max(1),
            pool_mode_retry_status_codes: if item.pool_mode_retry_status_codes.is_empty() {
                vec![401, 403, 429]
            } else {
                item.pool_mode_retry_status_codes
            },
            temp_unschedulable_enabled: item.temp_unschedulable_enabled,
            temp_unschedulable_rules: item.temp_unschedulable_rules,
            temp_unschedulable_until: None,
            temp_unschedulable_reason: None,
            rate_limit_reset_at: None,
            overload_until: None,
            model_rate_limits: BTreeMap::new(),
            auto_pause_5h_threshold: item.auto_pause_5h_threshold,
            auto_pause_7d_threshold: item.auto_pause_7d_threshold,
            compact_model_mapping: item.compact_model_mapping,
            intercept_warmup: item.intercept_warmup,
            blocked_betas: item.blocked_betas,
            last_balance_checked_at: None,
            last_balance_error: None,
            balance_alert_cycle: Default::default(),
            openai_403_strikes: Vec::new(),

            runtime: AccountRuntimeDto {
                endpoint,
                capabilities,
                proxy: item.proxy,
                profile: item.profile,
            device: item.device,
        },
        };
        let mut guard = state.records.write().await;
        guard.runtimes.insert(id.clone(), rec.upstream_runtime());
        guard.accounts.insert(id.clone(), rec);
        if refresh_metadata {
            to_refresh.push((id, need_fetch_models));
        }
        imported += 1;
    }
    for (aid, need_fetch) in to_refresh {
        let bg_state = state.clone();
        tokio::spawn(async move {
            refresh_new_account_metadata(bg_state, aid, need_fetch).await;
        });
    }
    Json(json!({ "imported": imported })).into_response()
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChannelMonitorScope {
    #[default]
    Platform,
    SelfAccounts,
}

#[derive(Deserialize)]
struct ChannelMonitorQuery {
    #[serde(default)]
    scope: ChannelMonitorScope,
    range: Option<String>,
}

impl ChannelMonitorScope {
    fn includes(self, account: &AccountAdminRecord) -> bool {
        account.owner_tenant_id.is_some() == matches!(self, Self::SelfAccounts)
    }
}

async fn build_channel_monitor_items(
    state: &AppState,
    scope: ChannelMonitorScope,
    include_sensitive: bool,
) -> Vec<Value> {
    #[derive(Default)]
    struct RecentAccAgg {
        requests: u64,
        hit_sum: f64,
        ttft_sum: u64,
        ttft_cnt: u64,
        dur_sum: u64,
    }

    let batches = state.mem_logs.batches.lock().await;
    let mut acc_agg: HashMap<String, RecentAccAgg> = HashMap::new();
    for ev in batches.iter().flatten().rev().take(2000) {
        if let Some(aid) = &ev.account_id {
            let entry = acc_agg.entry(aid.to_string()).or_default();
            entry.requests += 1;
            entry.hit_sum += ev.usage.cache_hit_rate();
            entry.dur_sum += ev.metrics.total_duration_ms;
            if let Some(ttft) = ev.metrics.ttft_ms {
                entry.ttft_sum += ttft;
                entry.ttft_cnt += 1;
            }
        }
    }
    drop(batches);

    let guard = state.records.read().await;
    let now = std::time::Instant::now();
    let now_utc = Utc::now();
    let mut items: Vec<_> = guard
        .accounts
        .values()
        .filter(|acc| scope.includes(acc))
        .map(|acc| {
            let (_, gids) = normalize_account_groups(Some(acc.group_id.clone()), acc.group_ids.clone());
            let group_names: Vec<String> = gids
                .iter()
                .map(|gid| {
                    guard
                        .groups
                        .iter()
                        .find(|g| &g.id == gid)
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| gid.clone())
                })
                .collect();
            let group_name = group_names.join("、");
            let stats = guard.channel_stats.get(&acc.id).cloned().unwrap_or_default();
            let avail = if stats.total_checks > 0 {
                ((stats.success_checks as f64 / stats.total_checks as f64) * 1000.0).round() / 10.0
            } else if acc.enabled {
                100.0
            } else {
                0.0
            };
            let recovered_timed_pause = [acc.temp_unschedulable_until, acc.overload_until]
                .into_iter().flatten().max().is_some_and(|until| until <= now_utc);
            let last_error = stats.last_error.as_deref().filter(|message| {
                !crate::pipeline::is_model_unsupported_error(0, message)
                    && crate::pipeline::classify_channel_error(0, None, Some(message))
                        != "content_policy"
                    && !(recovered_timed_pause && message.to_ascii_lowercase().contains("overloaded"))
            });
            let health = match state.router.get_account(&acc.id).map(|s| s.health) {
                Some(AccountHealth::Healthy) => "healthy",
                Some(AccountHealth::Cooldown { until, reason, .. }) => {
                    if until <= now || crate::pipeline::is_model_unsupported_error(0, &reason) { "healthy" } else { "cooldown" }
                }
                Some(AccountHealth::ProbingFailback { reason, .. }) => {
                    if crate::pipeline::is_model_unsupported_error(0, &reason) { "healthy" } else { "probing_failback" }
                }
                Some(AccountHealth::AuthExpired { .. }) => "auth_expired",
                Some(AccountHealth::Disabled { .. }) => "disabled",
                None if !acc.enabled => "disabled",
                None => match stats.last_ok {
                    Some(true) => "healthy",
                    Some(false) if last_error.is_some() => "probe_failed",
                    Some(false) => "untested",
                    None => "untested",
                },
            };
            let recent = acc_agg.get(&acc.id);
            let recent_requests = recent.map(|r| r.requests).unwrap_or(0);
            let avg_cache_hit_rate = recent
                .filter(|r| r.requests > 0)
                .map(|r| r.hit_sum / r.requests as f64)
                .unwrap_or(0.0);
            let avg_ttft_ms = recent.and_then(|r| r.ttft_sum.checked_div(r.ttft_cnt));
            let avg_duration_ms = recent
                .filter(|r| r.requests > 0)
                .map(|r| r.dur_sum / r.requests);

            json!({
                "id": acc.id,
                "name": acc.name,
                "platform": acc.platform,
                "group_id": acc.group_id,
                "group_ids": gids,
                "group_name": group_name,
                "group_names": group_names,
                "owner_username": acc.owner_tenant_id.and_then(|id| guard.tenants.get(&id)).map(|owner| &owner.username),
                "role": acc.role,
                "enabled": acc.enabled,
                "health": health,
                "base_url": if include_sensitive { acc.runtime.endpoint.base_url.clone() } else { "".to_string() },
                "availability_pct": avail,
                "total_checks": stats.total_checks,
                "success_checks": stats.success_checks,
                "fail_429": stats.fail_429,
                "fail_503": stats.fail_503,
                "fail_other": stats.fail_other,
                "last_latency_ms": stats.last_latency_ms,
                "last_checked_at": stats.last_checked_at,
                "last_error": if include_sensitive { last_error } else { None },
                "last_ok": stats.last_ok,
                "recent_requests": recent_requests,
                "avg_cache_hit_rate": avg_cache_hit_rate,
                "avg_ttft_ms": avg_ttft_ms,
                "avg_duration_ms": avg_duration_ms,
            })
        })
        .collect();
    items.sort_by(|a, b| {
        a["name"]
            .as_str()
            .cmp(&b["name"].as_str())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    items
}

#[derive(Deserialize)]
struct GroupMonitorQuery {
    range: Option<String>,
}

const GROUP_STATUS_BUCKET_COUNT: usize = 18;
const MONITOR_REFERENCE_MIN_SAMPLES: u64 = 5;

#[derive(Clone, Default)]
struct BucketAcc {
    total: u64,
    success: u64,
    hit_sum: f64,
    hit_count: u64,
    ttft_sum: u64,
    ttft_cnt: u64,
}

#[derive(Default)]
struct GroupAgg {
    total: u64,
    success: u64,
    hit_sum: f64,
    hit_count: u64,
    ttft_sum: u64,
    ttft_cnt: u64,
    buckets: Vec<BucketAcc>,
}

pub(crate) struct GroupStatusSample {
    sampled_at: std::time::Instant,
    min_hit_pct: u8,
    excluded_users: BTreeSet<Uuid>,
    cutoff: DateTime<Utc>,
    bucket_secs: i64,
    per_group: HashMap<String, GroupAgg>,
    per_node: HashMap<(Uuid, bool), GroupAgg>,
}

fn monitor_range(range: Option<&str>) -> (&'static str, i64) {
    match range {
        None | Some("90m") => ("90m", 90 * 60),
        Some("7d") => ("7d", 7 * 86_400),
        Some("30d") => ("30d", 30 * 86_400),
        _ => ("24h", 86_400),
    }
}

fn monitor_buckets(sample: &GroupStatusSample, agg: Option<&GroupAgg>) -> Vec<Value> {
    (0..GROUP_STATUS_BUCKET_COUNT).map(|i| {
        let start = sample.cutoff + chrono::Duration::seconds(sample.bucket_secs * i as i64);
        let b = agg.and_then(|a| a.buckets.get(i));
        let total = b.map_or(0, |b| b.total);
        let success = b.map_or(0, |b| b.success);
        json!({
            "start_at": start,
            "end_at": start + chrono::Duration::seconds(sample.bucket_secs),
            "total": total,
            "success": success,
            "error": total.saturating_sub(success),
            "success_rate": monitor_success_rate(success, total),
            "cache_hit_rate": b.filter(|b| b.hit_count > 0).map(|b| b.hit_sum / b.hit_count as f64),
            "avg_ttft_ms": b.and_then(|b| b.ttft_sum.checked_div(b.ttft_cnt)),
        })
    }).collect()
}

fn monitor_success_rate(success: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| ((success as f64 / total as f64) * 1000.0).round() / 10.0)
}

fn needs_monitor_reference(item: &Value) -> bool {
    ["success_rate", "cache_hit_rate", "avg_ttft_ms"]
        .iter().any(|metric| item[*metric].is_null())
}

fn add_monitor_reference(item: &mut Value, history: &GroupAgg) {
    let mut reference = serde_json::Map::new();
    if item["success_rate"].is_null() && history.total >= MONITOR_REFERENCE_MIN_SAMPLES {
        reference.insert("success_rate".into(), json!(monitor_success_rate(history.success, history.total)));
    }
    if item["cache_hit_rate"].is_null() && history.hit_count >= MONITOR_REFERENCE_MIN_SAMPLES {
        reference.insert("cache_hit_rate".into(), json!(history.hit_sum / history.hit_count as f64));
    }
    if item["avg_ttft_ms"].is_null() && history.ttft_cnt >= MONITOR_REFERENCE_MIN_SAMPLES {
        reference.insert("avg_ttft_ms".into(), json!(history.ttft_sum / history.ttft_cnt));
    }
    if !reference.is_empty() {
        item["historical_reference"] = Value::Object(reference);
    }
}

#[cfg(test)]
#[test]
fn monitor_reference_fills_only_missing_metrics_with_enough_samples() {
    let mut item = json!({"success_rate": 0.0, "cache_hit_rate": null, "avg_ttft_ms": null});
    let history = GroupAgg {
        total: 10,
        success: 9,
        hit_sum: 4.5,
        hit_count: 5,
        ttft_sum: 2_000,
        ttft_cnt: 4,
        ..GroupAgg::default()
    };
    assert!(needs_monitor_reference(&item));
    add_monitor_reference(&mut item, &history);
    assert_eq!(item["success_rate"], 0.0);
    assert_eq!(item["historical_reference"], json!({"cache_hit_rate": 0.9}));
    assert!(item["avg_ttft_ms"].is_null());
}

async fn monitor_reference_sample(
    state: &AppState,
    range: &str,
    items: &[Value],
) -> Option<std::sync::Arc<GroupStatusSample>> {
    let (cache_key, window) = match range {
        "90m" | "24h" => ("reference_7d", "7d"),
        "7d" => ("reference_30d", "30d"),
        _ => return None,
    };
    if !items.iter().any(needs_monitor_reference) {
        return None;
    }
    let (_, seconds) = monitor_range(Some(window));
    group_status_sample(state, cache_key, seconds, 60).await.ok()
}

async fn group_status_sample(
    state: &AppState,
    range_key: &'static str,
    window_secs: i64,
    cache_secs: u64,
) -> Result<std::sync::Arc<GroupStatusSample>, CanonicalError> {
    let mut cache = state.group_status_samples.lock().await;
    let (min_hit_pct, excluded_users) = {
        let records = state.records.read().await;
        (records.site_settings.channel_cache_min_hit_pct, records.site_settings.channel_cache_excluded_user_ids.clone())
    };
    if let Some(sample) = cache.get(range_key)
        && sample.min_hit_pct == min_hit_pct
        && sample.excluded_users == excluded_users
        && sample.sampled_at.elapsed() < std::time::Duration::from_secs(cache_secs)
    {
        return Ok(sample.clone());
    }
    let sampled_at = std::time::Instant::now();
    let end = Utc::now();
    let cutoff = end - chrono::Duration::seconds(window_secs);
    let bucket_count = GROUP_STATUS_BUCKET_COUNT;
    let bucket_secs = window_secs / bucket_count as i64;
    let mut per_group: HashMap<String, GroupAgg> = HashMap::new();
    let mut per_node: HashMap<(Uuid, bool), GroupAgg> = HashMap::new();
    let mut add = |group_id: Uuid, account_id: Option<Uuid>, is_self_account: bool,
                   ts: DateTime<Utc>, status: u16, kind: Option<&str>,
                   message: Option<&str>, hit: Option<f64>, ttft: Option<u64>| {
        let ok = status < 400 && kind.is_none();
        if !ok && !crate::pipeline::logged_failure_affects_availability(account_id, status, kind, message) {
            return;
        }
        let elapsed = (ts - cutoff).num_seconds().clamp(0, window_secs - 1);
        let b_idx = ((elapsed / bucket_secs) as usize).min(bucket_count - 1);
        let empty = || GroupAgg {
            buckets: vec![BucketAcc::default(); bucket_count],
            ..Default::default()
        };
        let update = |entry: &mut GroupAgg| {
            let bucket = &mut entry.buckets[b_idx];
            entry.total += 1;
            bucket.total += 1;
            if ok {
                entry.success += 1;
                bucket.success += 1;
                if let Some(hit) = hit.filter(|hit| *hit >= f64::from(min_hit_pct) / 100.0) {
                    entry.hit_sum += hit;
                    entry.hit_count += 1;
                    bucket.hit_sum += hit;
                    bucket.hit_count += 1;
                }
                if let Some(ttft) = ttft {
                    entry.ttft_sum += ttft;
                    entry.ttft_cnt += 1;
                    bucket.ttft_sum += ttft;
                    bucket.ttft_cnt += 1;
                }
            }
        };
        if !is_self_account {
            update(per_group.entry(group_id.to_string()).or_insert_with(empty));
        }
        if let Some(account_id) = account_id {
            update(per_node.entry((account_id, is_self_account)).or_insert_with(empty));
        }
    };
    if let Some(pg) = &state.pg {
        pg.visit_group_monitor_logs(cutoff, end, |ev| add(
            ev.group_id, ev.account_id, ev.is_self_account, ev.created_at, ev.status_code as u16,
            ev.error_kind.as_deref(), ev.upstream_message.as_deref(),
            (!excluded_users.contains(&ev.tenant_id)).then_some(ev.cache_hit_rate),
            ev.ttft_ms.and_then(|ms| u64::try_from(ms).ok()),
        )).await.map_err(|_| {
            tracing::warn!(range = range_key, "group status log query failed");
            CanonicalError::new(ErrorKind::Internal, 503, "暂时无法读取渠道状态统计")
        })?;
    } else {
        let batches = state.mem_logs.batches.lock().await;
        for ev in batches.iter().flatten() {
            let ts = event_timestamp(ev);
            if ts >= cutoff && ts <= end {
                add(ev.group_id, ev.account_id, ev.is_self_account, ts, ev.status_code, ev.error_kind.as_deref(),
                    ev.upstream_error_message.as_deref().or(ev.upstream_error_detail.as_deref()),
                    (!excluded_users.contains(&ev.tenant_id)).then(|| ev.usage.cache_hit_rate()), ev.metrics.ttft_ms);
            }
        }
    }
    let sample = std::sync::Arc::new(GroupStatusSample { sampled_at, min_hit_pct, excluded_users, cutoff, bucket_secs, per_group, per_node });
    cache.insert(range_key, sample.clone());
    Ok(sample)
}

async fn user_group_status_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<GroupMonitorQuery>,
) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };

    let (range_key, window_secs) = monitor_range(q.range.as_deref());
    let sample = match group_status_sample(&state, range_key, window_secs, 10).await {
        Ok(sample) => sample,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };

    let guard = state.records.read().await;
    let tenant = guard.tenants.get(&snap.tenant_id);
    let is_admin_user = tenant.is_some_and(|t| t.role == "admin");
    let mut visible_groups: Vec<&GroupConfig> = guard
        .groups
        .iter()
        .filter(|g| g.enabled && (is_admin_user || tenant.is_none_or(|t| user_can_access_group(t, g))))
        .collect();
    visible_groups.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));

    let mut account_counts = HashMap::<&str, (usize, usize)>::new();
    for account in guard.accounts.values().filter(|account| account.owner_tenant_id.is_none()) {
        let healthy = account.enabled && account.auth_error.is_none() && matches!(
            state.router.get_account(&account.id).map(|slot| slot.health),
            None | Some(AccountHealth::Healthy)
        );
        let groups = if account.group_ids.is_empty() {
            std::slice::from_ref(&account.group_id)
        } else {
            &account.group_ids
        };
        for group_id in groups {
            let counts = account_counts.entry(group_id).or_default();
            counts.0 += 1;
            counts.1 += usize::from(healthy);
        }
    }

    let mut items: Vec<Value> = visible_groups
        .into_iter()
        .map(|g| {
            let eff_bps = tenant
                .map(|t| resolve_user_group_multiplier_bps(t, g))
                .unwrap_or(g.rate_multiplier_bps);
            let (acc_total, acc_healthy) = account_counts.get(g.id.as_str()).copied().unwrap_or_default();
            let agg = sample.per_group.get(&g.id);
            let total_requests = agg.map(|a| a.total).unwrap_or(0);
            let success_count = agg.map(|a| a.success).unwrap_or(0);
            let success_rate = monitor_success_rate(success_count, total_requests);
            let cache_hit_rate = agg.filter(|a| a.hit_count > 0).map(|a| a.hit_sum / a.hit_count as f64);
            let avg_ttft_ms = agg.and_then(|a| a.ttft_sum.checked_div(a.ttft_cnt));
            let buckets = monitor_buckets(&sample, agg);

            json!({
                "id": g.id,
                "slug": g.slug,
                "name": g.name,
                "description": g.description,
                "category": g.category,
                "sort_order": g.sort_order,
                "visibility": g.visibility,
                "rate_multiplier_bps": g.rate_multiplier_bps,
                "user_multiplier_bps": eff_bps,
                "effective_multiplier_bps": eff_bps,
                "account_count": acc_total,
                "healthy_account_count": acc_healthy,
                "total_requests": total_requests,
                "success_count": success_count,
                "success_rate": success_rate,
                "cache_hit_rate": cache_hit_rate,
                "avg_ttft_ms": avg_ttft_ms,
                "sample_sufficient": total_requests >= 5,
                "buckets": buckets,
            })
        })
        .collect();
    drop(guard);
    if let Some(history) = monitor_reference_sample(&state, range_key, &items).await {
        for item in &mut items {
            if let Some(agg) = item["id"].as_str().and_then(|id| history.per_group.get(id)) {
                add_monitor_reference(item, agg);
            }
        }
    }

    Json(json!({ "range": range_key, "items": items })).into_response()
}

async fn legacy_channel_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let items = build_channel_monitor_items(&state, ChannelMonitorScope::Platform, false).await;
    Json(json!({ "items": items })).into_response()
}

async fn admin_channel_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ChannelMonitorQuery>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let (range, seconds) = monitor_range(query.range.as_deref());
    let sample = match group_status_sample(&state, range, seconds, 10).await {
        Ok(sample) => sample,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let is_self = matches!(query.scope, ChannelMonitorScope::SelfAccounts);
    let mut items = build_channel_monitor_items(&state, query.scope, true).await;
    for item in &mut items {
        let agg = item["id"].as_str().and_then(|id| Uuid::parse_str(id).ok())
            .and_then(|id| sample.per_node.get(&(id, is_self)));
        let total = agg.map_or(0, |agg| agg.total);
        item["total_requests"] = json!(total);
        item["success_rate"] = json!(monitor_success_rate(agg.map_or(0, |agg| agg.success), total));
        item["cache_hit_rate"] = json!(agg.filter(|agg| agg.hit_count > 0).map(|agg| agg.hit_sum / agg.hit_count as f64));
        item["avg_ttft_ms"] = json!(agg.and_then(|agg| agg.ttft_sum.checked_div(agg.ttft_cnt)));
        item["buckets"] = json!(monitor_buckets(&sample, agg));
    }
    if let Some(history) = monitor_reference_sample(&state, range, &items).await {
        for item in &mut items {
            let agg = item["id"].as_str().and_then(|id| Uuid::parse_str(id).ok())
                .and_then(|id| history.per_node.get(&(id, is_self)));
            if let Some(agg) = agg {
                add_monitor_reference(item, agg);
            }
        }
    }
    Json(json!({ "items": items })).into_response()
}

async fn run_single_channel_check(state: &AppState, id: &str) -> Result<Value, CanonicalError> {
    let (runtime, acc) = {
        let guard = state.records.read().await;
        (guard.runtimes.get(id).cloned(), guard.accounts.get(id).cloned())
    };
    let (Some(runtime), Some(acc)) = (runtime, acc) else {
        return Err(CanonicalError::bad_request("未找到该渠道账户"));
    };
    let client = runtime.client(&state.clients).await?;
    let proto_order = [
        Protocol::OpenAiResponses,
        Protocol::OpenAiChat,
        Protocol::AnthropicMessages,
        Protocol::GeminiGenAi,
        Protocol::OpenAiImage,
        Protocol::GeminiImage,
    ];
    let proto = proto_order
        .into_iter()
        .find(|p| acc.runtime.endpoint.enabled_protocols.contains(p))
        .unwrap_or(Protocol::OpenAiChat);
    let model = pick_probe_model_for_account(&acc, proto, None, None);
    let auth_headers = state
        .creds
        .resolve_auth_headers(id, proto, false)
        .await?;
    let started = std::time::Instant::now();
    let st = probe_single_protocol(&client, &runtime.endpoint, proto, &model, &auth_headers).await;
    let latency = started.elapsed().as_millis() as u64;
    let (ok, code, err_msg) = match &st {
        ProtocolProbeStatus::Supported => (true, 200u16, None),
        ProtocolProbeStatus::Unsupported { reason } | ProtocolProbeStatus::Inconclusive { reason } => (false, 503u16, Some(reason.clone())),
        ProtocolProbeStatus::Untested => (false, 500u16, Some("未完成探测".to_string())),
    };
    state
        .record_channel_outcome(id, ok, code, latency, err_msg.clone())
        .await;
    Ok(json!({
        "id": id,
        "protocol": proto,
        "model": model,
        "ok": ok,
        "latency_ms": latency,
        "error": err_msg,
    }))
}

async fn admin_channel_monitor_check_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    match run_single_channel_check(&state, &id).await {
        Ok(val) => Json(val).into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

async fn admin_channel_monitor_check_all(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ChannelMonitorQuery>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let ids: Vec<String> = {
        let guard = state.records.read().await;
        guard
            .accounts
            .values()
            .filter(|acc| query.scope.includes(acc))
            .map(|acc| acc.id.clone())
            .collect()
    };
    let mut results = Vec::new();
    for id in ids {
        let result = match run_single_channel_check(&state, &id).await {
            Ok(result) => result,
            Err(error) => json!({ "id": id, "ok": false, "error": error.message }),
        };
        results.push(result);
    }
    Json(json!({ "checked": results.len(), "results": results })).into_response()
}

#[derive(Deserialize)]
struct ToggleProtocolReq {
    protocol: Protocol,
    enabled: bool,
}

async fn admin_toggle_account_protocol(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<ToggleProtocolReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(rec) = guard.accounts.get_mut(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该上游账户"),
            Protocol::OpenAiChat,
        );
    };
    if req.enabled {
        rec.runtime.endpoint.enabled_protocols.insert(req.protocol);
    } else {
        rec.runtime.endpoint.enabled_protocols.remove(&req.protocol);
    }
    let updated_ep = rec.runtime.endpoint.clone();
    if let Some(rt) = guard.runtimes.get_mut(&id) {
        rt.endpoint = updated_ep.clone();
    }
    drop(guard);

    if let Some(mut slot) = state.router.get_account(&id) {
        slot.endpoint = updated_ep.clone();
        state.router.upsert_account(slot);
    }
    Json(json!({ "account_id": id, "enabled_protocols": updated_ep.enabled_protocols }))
        .into_response()
}

#[derive(Deserialize)]
struct ProbeProtocolsReq {
    models: Option<HashMap<Protocol, String>>,
    model: Option<String>,
    auto_enable_supported: Option<bool>,
}

fn is_likely_image_only_model(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.contains("gpt-image")
        || lower.contains("dall-e")
        || lower.contains("flux")
        || lower.contains("midjourney")
        || lower.contains("imagen")
        || lower.contains("sdxl")
        || lower.contains("stable-diffusion")
        || lower.contains("recraft")
        || lower.contains("seedream")
        || lower.contains("ideogram")
}

fn account_has_image_capability(acc: &AccountAdminRecord, groups: &[GroupConfig]) -> bool {
    if acc.platform.eq_ignore_ascii_case("image") || acc.runtime.capabilities.image_generation {
        return true;
    }
    if acc
        .runtime
        .endpoint
        .enabled_protocols
        .contains(&Protocol::OpenAiImage)
        || acc
            .runtime
            .endpoint
            .enabled_protocols
            .contains(&Protocol::GeminiImage)
    {
        return true;
    }
    let acc_gids: Vec<&str> = if acc.group_ids.is_empty() {
        if acc.group_id.trim().is_empty() {
            Vec::new()
        } else {
            vec![acc.group_id.as_str()]
        }
    } else {
        acc.group_ids.iter().map(String::as_str).collect()
    };
    if groups.iter().any(|g| {
        acc_gids.contains(&g.id.as_str())
            && (g.slug.eq_ignore_ascii_case("image")
                || matches!(&g.category, GroupCategory::Custom(c) if c.eq_ignore_ascii_case("image") || c == "生图"))
    }) {
        return true;
    }
    acc.upstream_models
        .iter()
        .chain(acc.allowed_models.iter())
        .chain(acc.model_mapping.values())
        .any(|m| is_likely_image_only_model(m))
}

fn account_has_chat_models(acc: &AccountAdminRecord) -> bool {
    acc.upstream_models
        .iter()
        .chain(acc.allowed_models.iter())
        .chain(acc.model_mapping.values())
        .map(|s| s.trim())
        .any(|m| !m.is_empty() && m != "*" && !is_likely_image_only_model(m))
}

pub(crate) fn pick_probe_model_for_account(
    acc: &AccountAdminRecord,
    proto: Protocol,
    override_model: Option<&str>,
    per_proto: Option<&HashMap<Protocol, String>>,
) -> String {
    if let Some(explicit) = per_proto
        .and_then(|m| m.get(&proto))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return explicit.to_string();
    }
    if let Some(m) = override_model.map(str::trim).filter(|s| !s.is_empty()) {
        let is_img = is_likely_image_only_model(m);
        let target_is_img = matches!(proto, Protocol::OpenAiImage | Protocol::GeminiImage);
        if target_is_img || !is_img {
            return m.to_string();
        }
    }

    let mut candidates: Vec<String> = Vec::new();
    for m in acc
        .upstream_models
        .iter()
        .chain(acc.allowed_models.iter())
        .chain(acc.model_mapping.values())
    {
        let trimmed = m.trim();
        if !trimmed.is_empty() && trimmed != "*" && !candidates.iter().any(|x| x == trimmed) {
            candidates.push(trimmed.to_string());
        }
    }

    if matches!(proto, Protocol::OpenAiImage | Protocol::GeminiImage) {
        if let Some(found) = candidates.iter().find(|m| is_likely_image_only_model(m)) {
            return found.clone();
        }
        if is_codex_backend_url(&acc.runtime.endpoint.base_url) {
            return "gpt-image-1.5".to_string();
        }
        return "gpt-image-1".to_string();
    }

    let chat_candidates: Vec<&String> = candidates
        .iter()
        .filter(|m| !is_likely_image_only_model(m))
        .collect();
    let pool = if !chat_candidates.is_empty() {
        chat_candidates
    } else {
        candidates.iter().collect()
    };

    if !pool.is_empty() {
        let matched = match proto {
            Protocol::AnthropicMessages => pool
                .iter()
                .find(|m| m.to_ascii_lowercase().contains("claude")),
            Protocol::GeminiGenAi | Protocol::GeminiImage => pool
                .iter()
                .find(|m| m.to_ascii_lowercase().contains("gemini")),
            Protocol::OpenAiChat | Protocol::OpenAiResponses => pool.iter().find(|m| {
                let s = m.to_ascii_lowercase();
                s.contains("gpt")
                    || s.contains("deepseek")
                    || s.contains("o1")
                    || s.contains("o3")
                    || s.contains("o4")
                    || s.contains("qwen")
            }),
            Protocol::OpenAiImage => pool.iter().find(|m| is_likely_image_only_model(m)),
        };
        if let Some(found) = matched {
            return (*found).clone();
        }
        return pool[0].clone();
    }

    if is_codex_backend_url(&acc.runtime.endpoint.base_url) {
        return "gpt-5.4".to_string();
    }

    match proto {
        Protocol::AnthropicMessages => "claude-3-5-haiku-latest".to_string(),
        Protocol::GeminiGenAi | Protocol::GeminiImage => "gemini-2.5-flash".to_string(),
        Protocol::OpenAiImage => "gpt-image-1".to_string(),
        Protocol::OpenAiChat | Protocol::OpenAiResponses => "gpt-4o-mini".to_string(),
    }
}

fn group_probe_models_for_account(
    acc: &AccountAdminRecord,
    groups: &[GroupConfig],
) -> Vec<String> {
    let group_ids: Vec<&str> = if acc.group_ids.is_empty() {
        if acc.group_id.trim().is_empty() {
            Vec::new()
        } else {
            vec![acc.group_id.as_str()]
        }
    } else {
        acc.group_ids.iter().map(String::as_str).collect()
    };
    let mut models = Vec::new();
    for group in groups
        .iter()
        .filter(|group| group_ids.contains(&group.id.as_str()))
    {
        let configured = group.supported_models.iter()
            .chain(group.model_mapping.keys())
            .chain(acc.upstream_models.iter().filter(|model| group.supports_model(model)));
        for model in configured {
            let model = model.trim();
            if model.is_empty() || model.contains('*') {
                continue;
            }
            let group_target = group.mapped_model(model);
            let target = resolve_group_channel_mapping(acc, model, group_target)
                .or(group_target)
                .unwrap_or(model);
            if crate::state::account_supports_group_model(acc, model, group_target)
                && !models.iter().any(|candidate| candidate == target)
            {
                models.push(target.to_string());
            }
        }
    }
    models
}

fn pick_probe_model_for_bound_groups(
    acc: &AccountAdminRecord,
    groups: &[GroupConfig],
    proto: Protocol,
    override_model: Option<&str>,
    per_proto: Option<&HashMap<Protocol, String>>,
) -> Option<String> {
    if let Some(explicit) = per_proto
        .and_then(|models| models.get(&proto))
        .map(String::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .or_else(|| override_model.map(str::trim).filter(|model| !model.is_empty()))
    {
        let mut mapped = groups.iter()
            .filter(|group| group.enabled && (group.id == acc.group_id || acc.group_ids.contains(&group.id)))
            .filter(|group| group.mapped_model(explicit).is_some())
            .map(|group| acc.upstream_model_for_group(Some(group), explicit, false));
        if !acc.upstream_models.iter().any(|model| model == explicit)
            && let Some(target) = mapped.next()
            && mapped.all(|other| other == target)
        {
            return Some(target.to_owned());
        }
        return Some(acc.upstream_model_for_group(None, explicit, false).to_owned());
    }
    let bound_candidates = group_probe_models_for_account(acc, groups);
    let is_image = matches!(proto, Protocol::OpenAiImage | Protocol::GeminiImage);
    let candidates = bound_candidates.into_iter()
        .filter(|model| is_likely_image_only_model(model) == is_image)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return None;
    }
    let mut scoped = acc.clone();
    scoped.upstream_models = candidates;
    scoped.allowed_models.clear();
    scoped.model_mapping.clear();
    let selected = pick_probe_model_for_account(&scoped, proto, None, None);
    scoped.upstream_models.contains(&selected).then_some(selected)
}

fn is_pure_image_account(
    acc: &AccountAdminRecord,
    groups: &[GroupConfig],
    override_model: Option<&str>,
) -> bool {
    let explicit_chat_override = override_model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_likely_image_only_model(s))
        .is_some();
    if explicit_chat_override {
        return false;
    }
    if acc.platform.eq_ignore_ascii_case("image") {
        return true;
    }
    let acc_gids: Vec<&str> = if acc.group_ids.is_empty() {
        if acc.group_id.trim().is_empty() {
            Vec::new()
        } else {
            vec![acc.group_id.as_str()]
        }
    } else {
        acc.group_ids.iter().map(String::as_str).collect()
    };
    let bound_groups: Vec<&GroupConfig> = groups
        .iter()
        .filter(|g| acc_gids.contains(&g.id.as_str()))
        .collect();
    if !bound_groups.is_empty()
        && bound_groups.iter().all(|g| {
            g.slug.eq_ignore_ascii_case("image")
                || matches!(&g.category, GroupCategory::Custom(c) if c.eq_ignore_ascii_case("image") || c == "生图")
        })
    {
        return true;
    }
    let has_img_cap = account_has_image_capability(acc, groups)
        || override_model
            .map(str::trim)
            .is_some_and(is_likely_image_only_model);
    if !has_img_cap {
        return false;
    }
    let has_any_configured_models = acc
        .upstream_models
        .iter()
        .chain(acc.allowed_models.iter())
        .chain(acc.model_mapping.values())
        .map(|s| s.trim())
        .any(|m| !m.is_empty() && m != "*");
    let has_chat = account_has_chat_models(acc);
    let has_text_protocol = acc.runtime.endpoint.enabled_protocols.iter().any(|p| {
        matches!(
            p,
            Protocol::OpenAiChat
                | Protocol::OpenAiResponses
                | Protocol::AnthropicMessages
                | Protocol::GeminiGenAi
        )
    });
    (has_any_configured_models && !has_chat) || (!has_text_protocol && !has_any_configured_models)
}

struct AccountProtocolProbe {
    results: BTreeMap<Protocol, ProtocolProbeStatus>,
    used_models: BTreeMap<Protocol, String>,
    responses_via_chat: bool,
}

async fn probe_account_protocols_internal(
    state: &AppState,
    id: &str,
    override_model: Option<&str>,
    per_proto: Option<&HashMap<Protocol, String>>,
    auto_enable_supported: bool,
) -> Result<AccountProtocolProbe, CanonicalError> {
    let (runtime, acc, groups) = {
        let guard = state.records.read().await;
        (
            guard.runtimes.get(id).cloned(),
            guard.accounts.get(id).cloned(),
            guard.groups.clone(),
        )
    };
    let (Some(runtime), Some(acc)) = (runtime, acc) else {
        return Err(CanonicalError::bad_request("未找到该上游账户"));
    };
    let client = runtime.client(&state.clients).await?;

    let has_img_cap = account_has_image_capability(&acc, &groups)
        || override_model
            .map(str::trim)
            .is_some_and(is_likely_image_only_model);
    let pure_image_channel = is_pure_image_account(&acc, &groups, override_model);

    let mut targets = vec![
        Protocol::OpenAiChat,
        Protocol::OpenAiResponses,
        Protocol::AnthropicMessages,
        Protocol::GeminiGenAi,
    ];
    if has_img_cap {
        targets.push(Protocol::OpenAiImage);
    }

    let mut results = BTreeMap::new();
    let mut used_models = BTreeMap::new();
    let mut modes = BTreeMap::new();
    let tested_credential = state.creds.get(id).await;
    for proto in targets {
        if pure_image_channel && proto != Protocol::OpenAiImage {
            results.insert(
                proto,
                ProtocolProbeStatus::Unsupported {
                    reason: "纯生图渠道，不适用文本对话协议".to_string(),
                },
            );
            continue;
        }
        let model = match pick_probe_model_for_bound_groups(
            &acc,
            &groups,
            proto,
            override_model,
            per_proto,
        ) {
            Some(model) => model,
            None => {
                results.insert(
                    proto,
                    ProtocolProbeStatus::Untested,
                );
                continue;
            }
        };
        used_models.insert(proto, model.clone());
        let auth_headers = state
            .creds
            .resolve_auth_headers(id, proto, false)
            .await
            .unwrap_or_default();
        let (mut status, mode) = refract_upstream::probe::probe_protocol_mode(
            &client, &runtime.endpoint, proto, &model, &auth_headers,
        ).await;
        if let ProtocolProbeStatus::Inconclusive { reason } = &mut status {
            *reason = crate::pipeline::redact_sensitive_text(reason);
        }
        modes.insert(proto, mode);
        results.insert(proto, status);
    }

    if state.creds.get(id).await != tested_credential {
        return Err(CanonicalError::bad_request("验证期间渠道凭据已变更，请重新验证"));
    }
    let mut updated_endpoint = None;
    let responses_via_chat;
    {
        let mut guard = state.records.write().await;
        if let Some(rec) = guard.accounts.get_mut(id)
            && rec.runtime.endpoint == runtime.endpoint
            && rec.runtime.profile == acc.runtime.profile && rec.runtime.proxy == acc.runtime.proxy
        {
            rec.probe_results = results.clone();
            rec.protocol_probe_models = used_models.clone();
            for (&protocol, model) in &used_models {
                let Some(status) = results.get(&protocol) else { continue; };
                let observed = crate::state::ProtocolModes::successful(modes.get(&protocol).copied().flatten());
                rec.record_protocol(model, protocol.id(), status.clone(), observed);
            }
            if auto_enable_supported {
                for (proto, st) in &results {
                    if matches!(st, ProtocolProbeStatus::Supported) {
                        rec.runtime.endpoint.enabled_protocols.insert(*proto);
                    }
                }
                if pure_image_channel {
                    rec.runtime.capabilities.image_generation = true;
                }
                updated_endpoint = Some(rec.runtime.endpoint.clone());
            }
            responses_via_chat = used_models.get(&Protocol::OpenAiResponses)
                .is_some_and(|model| responses_chat_fallbacks(rec, &groups).contains(&model.as_str()));
        } else {
            return Err(CanonicalError::bad_request("验证期间渠道配置已变更，请重新验证"));
        }
        if let Some(ref ep) = updated_endpoint
            && let Some(rt) = guard.runtimes.get_mut(id)
        {
            rt.endpoint = ep.clone();
        }
    }
    if let Some(ep) = updated_endpoint
        && let Some(mut slot) = state.router.get_account(id)
    {
        slot.endpoint = ep;
        if pure_image_channel {
            slot.capabilities.image_generation = true;
        }
        state.router.upsert_account(slot);
    }

    state.persist_site_state().await;
    results.values_mut().for_each(classify_probe_for_view);
    Ok(AccountProtocolProbe { results, used_models, responses_via_chat })
}

const CODEX_DIRECT_IMAGE_MODELS: &[&str] = &[
    "gpt-image-1.5",
    "gpt-image-2",
    "gpt-image-2.5-flare",
    "gpt-image-2.5-sunburst",
    "gpt-image-2.6-flare",
    "gpt-image-2.6-sunburst",
];

async fn fetch_models_from_upstream(
    client: &reqwest::Client,
    base_url: &str,
    token: Option<&str>,
    chatgpt_account_id: Option<&str>,
) -> Result<(Vec<String>, Value), CanonicalError> {
    let trimmed = base_url.trim_end_matches('/');
    let is_codex = is_codex_backend_url(trimmed);
    let codex_version = current_codex_client_version();
    let codex_ua = current_codex_user_agent();
    let models_url = if is_codex {
        format!("{trimmed}/models?client_version={codex_version}")
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/models")
    } else {
        format!("{trimmed}/v1/models")
    };

    let mut http_req = client
        .get(&models_url)
        .timeout(std::time::Duration::from_secs(15));
    if let Some(tok) = token {
        http_req = http_req.bearer_auth(tok);
    }
    if is_codex {
        http_req = http_req
            .header("Accept", "application/json")
            .header("Originator", CODEX_ORIGINATOR)
            .header("User-Agent", &codex_ua)
            .header("Version", &codex_version);
        if let Some(aid) = chatgpt_account_id.map(str::trim).filter(|s| !s.is_empty()) {
            http_req = http_req.header("ChatGPT-Account-Id", aid);
        }
    }

    let resp = http_req.send().await.map_err(|e| {
        CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            502,
            format!("拉取上游模型列表失败: {e}"),
        )
    })?;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("上游 /models 返回状态 {status}: {body_text}"),
        ));
    }
    let val: Value = serde_json::from_str(&body_text).map_err(|e| {
        CanonicalError::codec(format!("上游模型列表 JSON 解析失败: {e}"))
    })?;

    let mut models: Vec<String> = Vec::new();
    if let Some(arr) = val.get("data").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim)
                && !id.is_empty()
            {
                models.push(id.to_string());
            }
        }
    }
    if let Some(arr) = val.get("models").and_then(Value::as_array) {
        for item in arr {
            if let Some(slug) = item
                .get("slug")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                && !slug.is_empty()
            {
                models.push(slug.to_string());
            }
        }
    }
    if is_codex {
        for m in CODEX_DIRECT_IMAGE_MODELS {
            models.push((*m).to_string());
        }
    }
    models.sort();
    models.dedup();
    Ok((models, val))
}

async fn refresh_new_account_metadata(state: AppState, id: String, fetch_models_first: bool) {
    let runtime_opt = {
        let guard = state.records.read().await;
        guard.runtimes.get(&id).cloned()
    };
    if fetch_models_first && let Some(ref runtime) = runtime_opt {
        let (tok, acct_id) = match state.creds.get(&id).await {
            Some(AccountCredential::ApiKey { key, .. }) => (Some(key), None),
            Some(AccountCredential::OAuth { state: mut st, provider }) => {
                if st.is_expiring(Utc::now().timestamp()) && !st.refresh_token.trim().is_empty()
                    && let Ok(refreshed) = state.creds.force_refresh(&id).await
                {
                    st = refreshed;
                }
                let aid = if provider == OAuthProvider::ChatGptCodex {
                    st.account_id.clone()
                } else {
                    None
                };
                (Some(st.access_token), aid)
            }
            None => (None, None),
        };
        if let Ok(client) = runtime.client(&state.clients).await
            && let Ok((models, _)) =
                fetch_models_from_upstream(&client, &runtime.endpoint.base_url, tok.as_deref(), acct_id.as_deref()).await
            && !models.is_empty()
        {
            {
                let mut guard = state.records.write().await;
                if let Some(rec) = guard.accounts.get_mut(&id) {
                    rec.upstream_models = models;
                }
            }
            state.persist_site_state().await;
        }
    }

    if matches!(
        state.creds.get(&id).await,
        Some(AccountCredential::OAuth {
            provider: OAuthProvider::ChatGptCodex,
            ..
        })
    ) {
        let _ = probe_account_usage_inner(state, id).await;
    }
}

async fn admin_probe_account_protocols(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<ProbeProtocolsReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    match probe_account_protocols_internal(
        &state,
        &id,
        req.model.as_deref(),
        req.models.as_ref(),
        req.auto_enable_supported.unwrap_or(true),
    )
    .await
    {
        Ok(AccountProtocolProbe { results, used_models, responses_via_chat }) => Json(json!({
            "account_id": id,
            "results": results,
            "used_models": used_models,
            "responses_via_chat": responses_via_chat,
        }))
        .into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct TestAccountConnectionReq {
    mode: Option<String>,
    model: Option<String>,
    prompt: Option<String>,
    system_prompt: Option<String>,
    #[serde(default)]
    model_sample: bool,
    #[serde(default)]
    stream_sample: bool,
    sample_expected_count: Option<u64>,
}

async fn fingerprint_catalog(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = resolve_console_snapshot(&state, &headers).await { return response; }
    match state.fingerprint_bank.get(&state).await {
        Ok(bank) => match crate::fingerprint::challenges() {
            Ok(challenges) => Json(json!({
                "models": bank.models(), "built_at": bank.built_at(), "challenges": challenges,
            })).into_response(),
            Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
        },
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct FingerprintScoreRequest {
    expected: String,
    outputs: Vec<lmfpd::Output>,
}

async fn fingerprint_score(
    State(state): State<AppState>, headers: HeaderMap, Json(req): Json<FingerprintScoreRequest>,
) -> Response {
    if let Err(response) = resolve_console_snapshot(&state, &headers).await { return response; }
    if req.expected.len() > 256 || !crate::fingerprint::valid_outputs(&req.outputs) {
        return error_to_http_response(&CanonicalError::bad_request("请提供有效的模型和样本回复"), Protocol::OpenAiChat);
    }
    match state.fingerprint_bank.get(&state).await {
        Ok(bank) => Json(crate::fingerprint::score(bank, req.expected, req.outputs).await).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct FingerprintMonitorRequest {
    action: String,
    settings: Option<crate::fingerprint::Settings>,
}

async fn admin_fingerprint_monitor(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
    Json(req): Json<FingerprintMonitorRequest>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await { return response; }
    save_fingerprint_monitor(&state, &id, None, req).await
}

async fn user_fingerprint_monitor(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap,
    Json(req): Json<FingerprintMonitorRequest>,
) -> Response {
    let (session, _) = match require_self_account_user(&state, &headers).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    save_fingerprint_monitor(&state, &id, Some(session.tenant_id), req).await
}

async fn save_fingerprint_monitor(
    state: &AppState, id: &str, owner: Option<Uuid>, req: FingerprintMonitorRequest,
) -> Response {
    let can_manage = |account: &AccountAdminRecord| owner.is_none_or(|owner| account.owner_tenant_id == Some(owner));
    if !state.records.read().await.accounts.get(id).is_some_and(can_manage) {
        return error_to_http_response(&CanonicalError::new(ErrorKind::Forbidden, 403, "无权管理该渠道"), Protocol::OpenAiChat);
    }
    let bad_request = |message| error_to_http_response(&CanonicalError::bad_request(message), Protocol::OpenAiChat);
    let settings = if req.action == "enable" {
        let Some(settings) = req.settings.filter(crate::fingerprint::valid_settings) else {
            return bad_request("请选择模型、期望指纹、文本协议和 30–1440 分钟的间隔");
        };
        match state.fingerprint_bank.get(state).await {
            Ok(bank) if bank.models().iter().any(|model| model.id == settings.reference_model) => Some(settings),
            Ok(_) => return bad_request("所选指纹不在当前参考库中"),
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else { None };
    let mut records = state.records.write().await;
    let Some(account) = records.accounts.get_mut(id).filter(|account| can_manage(account)) else {
        return error_to_http_response(&CanonicalError::new(ErrorKind::Forbidden, 403, "无权管理该渠道"), Protocol::OpenAiChat);
    };
    match (req.action.as_str(), settings) {
        ("enable", Some(settings)) => {
            let model = account.upstream_model_for_group(None, &settings.model, false);
            if !account.runtime.endpoint.enabled_protocols.contains(&settings.protocol)
                || !crate::state::account_supports_model(account, &settings.model)
                    && !crate::state::account_supports_model(account, model)
            {
                return bad_request("该渠道未配置所选模型或协议");
            }
            if account.fingerprint_monitor.as_ref().is_none_or(|monitor| monitor.settings != settings) {
                account.fingerprint_monitor = Some(crate::fingerprint::Monitor::new(settings));
            }
        }
        ("disable", _) => account.fingerprint_monitor = None,
        ("recover", _) => if let Some(monitor) = &mut account.fingerprint_monitor {
            monitor.paused_model = None;
            monitor.mismatch_streak = 0;
            monitor.revision = Uuid::now_v7();
        },
        _ => return bad_request("无效的定时测试操作"),
    }
    let response = Json(json!({ "monitor": account.fingerprint_monitor }));
    drop(records);
    state.persist_site_state().await;
    response.into_response()
}

pub(crate) async fn collect_fingerprint_samples(
    state: &AppState, account: &AccountAdminRecord, settings: &crate::fingerprint::Settings,
    model: &str, challenges: Vec<lmfpd::Challenge>,
) -> Result<Vec<lmfpd::Output>, &'static str> {
    let proto = settings.protocol;
    if !account.runtime.endpoint.enabled_protocols.contains(&proto) {
        return Err("该渠道已关闭所选协议");
    }
    let runtime = account.upstream_runtime();
    let client = runtime.client(&state.clients).await.map_err(|_| "渠道连接配置不可用")?;
    let headers = state.creds.resolve_auth_headers(&account.id, proto, false)
        .await.map_err(|_| "账号认证不可用")?;
    // Reserve a single slot and send three samples sequentially so monitoring cannot take the entire channel pool.
    let Some(_slot) = AccountConcGuard::acquire(state, &account.id, account.concurrency_limit) else {
        return Err("渠道繁忙，本轮跳过");
    };
    let credential = state.creds.get(&account.id).await;
    let mut samples = Vec::new();
    for challenge in challenges {
        let records = state.records.read().await;
        let current = records.accounts.get(&account.id);
        let unchanged = current.is_some_and(|current| current.enabled
            && current.owner_tenant_id == account.owner_tenant_id
            && current.runtime.endpoint == account.runtime.endpoint
            && current.runtime.proxy == account.runtime.proxy
            && current.fingerprint_monitor.as_ref().map(|monitor| monitor.revision)
                == account.fingerprint_monitor.as_ref().map(|monitor| monitor.revision));
        drop(records);
        if !unchanged || state.creds.get(&account.id).await != credential {
            return Err("测试期间渠道配置已更新");
        }
        let (_, builder) = account_test_request(
            &client, &runtime, &headers, proto, model,
            AccountTestPrompt::new(&challenge.prompt, None), AccountTestKind::StreamingSample,
        );
        let mut sample = ModelSampleOutput::new(Some(challenge.expected_count));
        let result = tokio::time::timeout(Duration::from_secs(95),
            read_account_model_sample(&account.id, builder, proto, &mut sample, None)).await;
        if matches!(result, Ok(Ok(()))) && sample.has_text {
            samples.push(lmfpd::Output { text: sample.text, expected_count: challenge.expected_count });
        }
    }
    if state.creds.get(&account.id).await != credential {
        return Err("测试期间认证信息已更新");
    }
    Ok(samples)
}

async fn test_account_connection_inner(
    state: AppState,
    id: String,
    req: TestAccountConnectionReq,
) -> Response {
    let (runtime, acc) = {
        let guard = state.records.read().await;
        (guard.runtimes.get(&id).cloned(), guard.accounts.get(&id).cloned())
    };
    let (Some(runtime), Some(acc)) = (runtime, acc) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该上游渠道"),
            Protocol::OpenAiChat,
        );
    };
    let client = match runtime.client(&state.clients).await {
        Ok(c) => c,
        Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
    };

    let mode = req.mode.as_deref().unwrap_or("chat").trim().to_ascii_lowercase();
    let started = std::time::Instant::now();

    if req.model_sample
        && (!matches!(mode.as_str(), "chat" | "responses" | "anthropic" | "gemini")
            || req.prompt.as_deref().is_none_or(|prompt| prompt.trim().is_empty()))
    {
        return error_to_http_response(
            &CanonicalError::bad_request("模型测试需要填写样本提示词并选择文本协议"),
            Protocol::OpenAiChat,
        );
    }
    if req.sample_expected_count.is_some_and(|count| {
        !req.model_sample || !req.stream_sample || !crate::fingerprint::valid_sample_count(count)
    }) {
        return error_to_http_response(&CanonicalError::bad_request("无效的 LM 样本目标数量"), Protocol::OpenAiChat);
    }

    if mode == "protocol" {
        match probe_account_protocols_internal(&state, &id, req.model.as_deref(), None, true).await
        {
            Ok(AccountProtocolProbe { results, used_models, responses_via_chat }) => {
                let supported_count = results
                    .values()
                    .filter(|st| matches!(st, ProtocolProbeStatus::Supported))
                    .count();
                return Json(json!({
                    "ok": supported_count > 0,
                    "mode": "protocol",
                    "latency_ms": started.elapsed().as_millis() as u64,
                    "protocol_results": results,
                    "used_models": used_models,
                    "responses_via_chat": responses_via_chat,
                }))
                .into_response();
            }
            Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
        }
    }

    let is_codex = is_codex_backend_url(&runtime.endpoint.base_url);
    let mut proto = match mode.as_str() {
        "image" => Protocol::OpenAiImage,
        "responses" | "responses_ws" => Protocol::OpenAiResponses,
        "anthropic" => Protocol::AnthropicMessages,
        "gemini" => Protocol::GeminiGenAi,
        _ => Protocol::OpenAiChat,
    };
    let mut pre_fallback_note: Option<String> = None;
    if is_codex && mode == "chat" {
        proto = Protocol::OpenAiResponses;
        pre_fallback_note = Some("ChatGPT Codex OAuth 账号已自动通过 Responses API 验证连通".to_string());
    }
    let requested_model = pick_probe_model_for_account(&acc, proto, req.model.as_deref(), None);
    let tested_credential = state.creds.get(&id).await;
    let effective_model = refract_router::resolve_wildcard_map(&acc.model_mapping, &requested_model)
        .cloned()
        .unwrap_or(requested_model);
    let auth_headers = match state.creds.resolve_auth_headers(&id, proto, false).await {
        Ok(headers) => headers,
        Err(mut error) => {
            error.message = crate::pipeline::redact_sensitive_text(&error.message);
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
    };

    let prompt_text = req
        .prompt
        .as_deref()
        .map(|prompt| if req.model_sample { prompt } else { prompt.trim() })
        .filter(|prompt| !prompt.trim().is_empty())
        .unwrap_or(if proto == Protocol::OpenAiImage {
            "A minimal glowing glass prism on a clean dark studio background"
        } else {
            "Reply with exactly OK."
        });

    if mode == "responses_ws" {
        let url = runtime.endpoint.resolve_url(Protocol::OpenAiResponses, Some(&effective_model), true);
        let result = tokio::time::timeout(std::time::Duration::from_secs(25),
            probe_responses_websocket(&client, &url, &auth_headers, &effective_model, prompt_text)).await;
        let (output, error) = match result {
            Ok(Ok(output)) => (output, None),
            Ok(Err(error)) => (None, Some(error)),
            Err(_) => (None, Some("WebSocket 测试超时".to_string())),
        };
        return Json(json!({
            "ok": error.is_none(), "mode": mode, "used_protocol": "open_ai_responses",
            "model": effective_model, "latency_ms": started.elapsed().as_millis() as u64,
            "output_text": output, "error": error,
        })).into_response();
    }

    let sample_system = req.system_prompt.as_deref().filter(|_| req.model_sample);
    let test_prompt = AccountTestPrompt::new(prompt_text, sample_system);
    if req.model_sample && req.stream_sample {
        let (_, builder) = account_test_request(
            &client, &runtime, &auth_headers, proto, &effective_model,
            test_prompt, AccountTestKind::StreamingSample,
        );
        return stream_account_model_sample(id, builder, proto, mode, effective_model, started, req.sample_expected_count).await;
    }

    let primary_attempt = run_single_account_test(
        &client,
        &runtime,
        &auth_headers,
        proto,
        &effective_model,
        test_prompt,
        req.model_sample,
    )
    .await;

    let (
        used_proto,
        status_code,
        ok,
        url,
        output_text,
        image_data_url,
        error_msg,
        fallback_note,
    ) = if !primary_attempt.ok
        && mode == "chat"
        && !req.model_sample
        && !is_codex
        && matches!(primary_attempt.status_code, Some(400 | 404 | 405))
        && runtime
            .endpoint
            .enabled_protocols
            .contains(&Protocol::OpenAiResponses)
    {
        let resp_auth = match state.creds.resolve_auth_headers(&id, Protocol::OpenAiResponses, false).await {
            Ok(headers) => headers,
            Err(mut error) => {
                error.message = crate::pipeline::redact_sensitive_text(&error.message);
                return error_to_http_response(&error, Protocol::OpenAiChat);
            }
        };
        let fallback_attempt = run_single_account_test(
            &client,
            &runtime,
            &resp_auth,
            Protocol::OpenAiResponses,
            &effective_model,
            AccountTestPrompt::new(prompt_text, None),
            false,
        )
        .await;
        if fallback_attempt.ok {
            (
                Protocol::OpenAiResponses,
                fallback_attempt.status_code,
                true,
                fallback_attempt.url,
                fallback_attempt.output_text,
                fallback_attempt.image_data_url,
                None,
                Some("该上游仅开放 Responses 流式接口，已自动通过 /v1/responses 验证连通".to_string()),
            )
        } else {
            (
                proto,
                primary_attempt.status_code,
                primary_attempt.ok,
                primary_attempt.url,
                primary_attempt.output_text,
                primary_attempt.image_data_url,
                primary_attempt.error,
                pre_fallback_note,
            )
        }
    } else {
        (
            proto,
            primary_attempt.status_code,
            primary_attempt.ok,
            primary_attempt.url,
            primary_attempt.output_text,
            primary_attempt.image_data_url,
            primary_attempt.error,
            if primary_attempt.ok { pre_fallback_note } else { None },
        )
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    if !req.model_sample && ok && output_text.as_deref().is_some_and(|text| !text.trim().is_empty())
        && tested_credential.as_ref().is_some_and(|credential| matches!(credential, AccountCredential::ApiKey { .. }))
        && state.creds.get(&id).await == tested_credential
    {
        let mut guard = state.records.write().await;
        if let Some(record) = guard.accounts.get_mut(&id).filter(|record| {
            record.runtime.endpoint == acc.runtime.endpoint
                && record.runtime.proxy == acc.runtime.proxy
                && record.runtime.profile == acc.runtime.profile
        }) {
            let changed = record.record_protocol(&effective_model, used_proto.id(), ProtocolProbeStatus::Supported, Default::default());
            drop(guard);
            if changed {
                state.persist_site_state().await;
            }
        }
    }
    Json(json!({
        "ok": ok,
        "mode": mode,
        "used_protocol": protocol_slug(used_proto),
        "fallback_note": fallback_note,
        "status_code": status_code,
        "latency_ms": latency_ms,
        "model": effective_model,
        "endpoint": url,
        "output_text": output_text,
        "image_data_url": image_data_url,
        "error": error_msg,
    }))
    .into_response()
}

struct SingleAccountTestOutcome {
    ok: bool,
    status_code: Option<u16>,
    url: String,
    output_text: Option<String>,
    image_data_url: Option<String>,
    error: Option<String>,
}

async fn probe_responses_websocket(
    client: &reqwest::Client,
    url: &str,
    auth_headers: &[(String, String)],
    model: &str,
    prompt: &str,
) -> Result<Option<String>, String> {
    use tokio_tungstenite::tungstenite::Message;

    let mut headers = auth_headers.to_vec();
    headers.extend([
        ("OpenAI-Beta".into(), "responses_websockets=2026-02-06".into()),
        ("User-Agent".into(), current_codex_user_agent()),
        ("Originator".into(), CODEX_ORIGINATOR.into()),
    ]);
    let (mut socket, _) = refract_upstream::open_responses_websocket(
        client, url, &headers, std::time::Duration::from_secs(15),
    ).await.map_err(|error| crate::pipeline::redact_sensitive_text(&error.message))?;
    let body = json!({
        "type": "response.create", "model": model, "store": false,
        "instructions": "Reply briefly.",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": prompt}]}],
    });
    socket.send(Message::Text(body.to_string().into())).await.map_err(|_| "WebSocket 请求发送失败".to_string())?;
    let mut output = String::new();
    while let Some(frame) = socket.next().await {
        let frame = frame.map_err(|_| "WebSocket 在请求完成前断开".to_string())?;
        match frame {
            Message::Text(text) => {
                let Ok(event) = serde_json::from_str::<Value>(&text) else { continue };
                match event.get("type").and_then(Value::as_str) {
                    Some("response.output_text.delta") => {
                        if let Some(delta) = event["delta"].as_str() { output.push_str(delta); }
                    }
                    Some("response.completed") => {
                        return Ok(if output.is_empty() {
                            extract_responses_sse_text(&format!("data: {event}"))
                        } else {
                            Some(output)
                        });
                    }
                    Some("error" | "response.failed" | "response.incomplete") => {
                        let message = event.pointer("/error/message").or_else(|| event.pointer("/response/error/message"))
                            .and_then(Value::as_str).unwrap_or("上游未完成 WebSocket 请求");
                        return Err(crate::pipeline::redact_sensitive_text(message));
                    }
                    _ => {}
                }
            }
            Message::Ping(_) => socket.flush().await.map_err(|_| "WebSocket 在请求完成前断开".to_string())?,
            Message::Close(_) => break,
            _ => {}
        }
    }
    Err("WebSocket 握手成功，但未收到 response.completed".to_string())
}

async fn send_responses_ws_frames(
    socket: &mut axum::extract::ws::WebSocket,
    events: Vec<refract_codec::sse::SseEvent>,
) -> Result<(), axum::Error> {
    for event in events {
        let refract_codec::sse::SseEvent::Frame(frame) = event else { continue };
        let data = frame.data.trim();
        if !data.is_empty() && data != "[DONE]" {
            socket.send(WsMessage::Text(data.to_owned().into())).await?;
        }
    }
    Ok(())
}

fn extract_responses_sse_text(raw: &str) -> Option<String> {
    let mut delta_buf = String::new();
    let mut completed_text: Option<String> = None;
    use refract_codec::sse::{SseEvent, SseParser};
    let mut parser = SseParser::new();
    for event in parser.feed(raw.as_bytes()).into_iter().chain(parser.finish()) {
        let SseEvent::Frame(frame) = event else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&frame.data) else { continue };
        let ev_type = v.get("type").and_then(Value::as_str).or(frame.event.as_deref()).unwrap_or("");
        if ev_type == "response.output_text.delta"
            && let Some(d) = v.get("delta").and_then(Value::as_str)
        {
            delta_buf.push_str(d);
        } else if let Some(text) = completed_responses_test_text(&v) {
            completed_text = Some(text);
        }
    }
    if !delta_buf.is_empty() {
        Some(delta_buf)
    } else {
        completed_text
    }
}

fn completed_responses_test_text(event: &Value) -> Option<String> {
    if event.get("type")?.as_str()? != "response.completed" {
        return None;
    }
    let mut text = String::new();
    for item in event.get("response")?.get("output")?.as_array()? {
        if let Some(parts) = item.get("content").and_then(Value::as_array) {
            for part in parts {
                if let Some(value) = part.get("text").and_then(Value::as_str) {
                    text.push_str(value);
                }
            }
        }
    }
    (!text.trim().is_empty()).then_some(text)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountTestKind {
    Connection,
    ModelSample,
    StreamingSample,
}

#[derive(Clone, Copy)]
struct AccountTestPrompt<'a> {
    text: &'a str,
    system: Option<&'a str>,
}

impl<'a> AccountTestPrompt<'a> {
    fn new(text: &'a str, system: Option<&'a str>) -> Self {
        Self {
            text,
            system: system.filter(|value| !value.trim().is_empty()),
        }
    }
}

fn account_test_request(
    client: &reqwest::Client,
    runtime: &UpstreamAccountRuntime,
    auth_headers: &[(String, String)],
    proto: Protocol,
    effective_model: &str,
    prompt: AccountTestPrompt<'_>,
    kind: AccountTestKind,
) -> (String, reqwest::RequestBuilder) {
    use refract_upstream::probe::CONNECTION_TEST_OUTPUT_TOKENS;

    let prompt_text = prompt.text;
    let model_sample = kind != AccountTestKind::Connection;
    let is_stream = kind == AccountTestKind::StreamingSample || proto == Protocol::OpenAiResponses;
    let url = runtime
        .endpoint
        .resolve_url(proto, Some(effective_model), is_stream);
    let is_codex = is_codex_backend_url(&url);
    let mut payload = match proto {
        Protocol::OpenAiImage if is_codex => json!({
            "model": effective_model,
            "prompt": prompt_text,
            "n": 1,
            "size": "1024x1024",
        }),
        Protocol::OpenAiImage => json!({
            "model": effective_model,
            "prompt": prompt_text,
            "n": 1,
            "size": "1024x1024",
            "response_format": "b64_json",
        }),
        Protocol::OpenAiResponses => {
            let content = if model_sample && !is_codex {
                json!(prompt_text)
            } else {
                json!([{ "type": "input_text", "text": prompt_text }])
            };
            let mut payload = json!({
                "model": effective_model,
                "input": [{ "role": "user", "content": content }],
                "stream": true,
                "store": false,
            });
            if !model_sample {
                payload["instructions"] = json!("You are a helpful coding assistant.");
            }
            payload
        }
        Protocol::AnthropicMessages => json!({
            "model": effective_model,
            "max_tokens": if model_sample { 8192 } else { CONNECTION_TEST_OUTPUT_TOKENS },
            "messages": [{ "role": "user", "content": prompt_text }],
            "stream": is_stream,
        }),
        Protocol::GeminiGenAi | Protocol::GeminiImage => json!({
            "contents": [{ "role": "user", "parts": [{ "text": prompt_text }] }],
        }),
        Protocol::OpenAiChat => json!({
            "model": effective_model,
            "messages": [{ "role": "user", "content": prompt_text }],
            "stream": is_stream,
        }),
    };
    if proto == Protocol::OpenAiChat {
        if !model_sample {
            payload["max_tokens"] = json!(CONNECTION_TEST_OUTPUT_TOKENS);
        } else if is_stream {
            payload["stream_options"] = json!({ "include_usage": true });
        }
    }
    if !model_sample && matches!(proto, Protocol::GeminiGenAi | Protocol::GeminiImage) {
        payload["generationConfig"] = json!({ "maxOutputTokens": CONNECTION_TEST_OUTPUT_TOKENS });
    }
    if let Some(system) = prompt.system {
        match proto {
            Protocol::OpenAiResponses => payload["instructions"] = json!(system),
            Protocol::AnthropicMessages => payload["system"] = json!(system),
            Protocol::GeminiGenAi => payload["systemInstruction"] = json!({"parts": [{"text": system}]}),
            Protocol::OpenAiChat => {
                payload["messages"] = json!([
                    {"role": "system", "content": system},
                    {"role": "user", "content": prompt_text},
                ]);
            }
            Protocol::OpenAiImage | Protocol::GeminiImage => {}
        }
    }
    if model_sample && is_codex && proto == Protocol::OpenAiResponses
        && let Some(body) = payload.as_object_mut()
    {
        refract_upstream::apply_codex_instructions(body);
        if let Some(tier) = runtime.endpoint.codex_service_tier {
            body.insert("service_tier".into(), json!(tier.as_str()));
        }
    }

    let use_codex_headers = is_codex || (!model_sample && proto == Protocol::OpenAiResponses);
    let ua = if use_codex_headers {
        current_codex_user_agent()
    } else {
        "Refract-Gateway/1.0".to_string()
    };
    let mut builder = client
        .post(&url)
        .timeout(std::time::Duration::from_secs(if model_sample {
            250
        } else if proto == Protocol::OpenAiImage {
            60
        } else {
            25
        }))
        .header("User-Agent", &ua)
        .json(&payload);
    builder = builder.header("Accept", if is_stream { "text/event-stream" } else { "application/json" });
    if use_codex_headers {
        builder = builder
            .header("Originator", CODEX_ORIGINATOR)
            .header("Version", current_codex_client_version());
        if proto == Protocol::OpenAiResponses {
            builder = builder
                .header("OpenAI-Beta", "responses=experimental")
                .header("X-Codex-Window-ID", Uuid::now_v7().to_string());
        }
    }
    if proto == Protocol::AnthropicMessages {
        builder = builder.header("anthropic-version", "2023-06-01");
    }
    for (k, v) in auth_headers {
        builder = builder.header(k, v);
    }
    (url, builder)
}

async fn run_single_account_test(
    client: &reqwest::Client,
    runtime: &UpstreamAccountRuntime,
    auth_headers: &[(String, String)],
    proto: Protocol,
    effective_model: &str,
    prompt: AccountTestPrompt<'_>,
    model_sample: bool,
) -> SingleAccountTestOutcome {
    let kind = if model_sample { AccountTestKind::ModelSample } else { AccountTestKind::Connection };
    let (url, builder) = account_test_request(
        client,
        runtime,
        auth_headers,
        proto,
        effective_model,
        prompt,
        kind,
    );
    let resp = match builder.send().await {
        Ok(r) => r,
        Err(e) => {
            return SingleAccountTestOutcome {
                ok: false,
                status_code: None,
                url,
                output_text: None,
                image_data_url: None,
                error: Some(format!("连接上游失败：{e}")),
            };
        }
    };

    let status_code = resp.status().as_u16();
    let ok = resp.status().is_success();
    let text = match resp.text().await {
        Ok(text) => text,
        Err(error) => {
            return SingleAccountTestOutcome {
                ok: false,
                status_code: Some(status_code),
                url,
                output_text: None,
                image_data_url: None,
                error: Some(format!("读取上游响应失败：{error}")),
            };
        }
    };
    let parsed: Option<Value> = serde_json::from_str(&text).ok();

    let decoded_reply = refract_codec::registry::outbound_codec(proto)
        .ok()
        .and_then(|codec| codec.decode_response(text.as_bytes()).ok());
    let hit_output_limit = decoded_reply.as_ref()
        .is_some_and(|reply| reply.stop_reason == refract_ir::StopReason::MaxTokens);
    let output_text = decoded_reply
        .and_then(account_test_reply_text)
        .or_else(|| {
            parsed.as_ref().and_then(|v| {
                v.get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("message"))
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        v.get("output_text")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| {
                        v.get("output")
                            .and_then(|o| o.get(0))
                            .and_then(|o| o.get("content"))
                            .and_then(|c| c.get(0))
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| {
                        v.get("content")
                            .and_then(|c| c.get(0))
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| {
                        v.get("candidates")
                            .and_then(|c| c.get(0))
                            .and_then(|c| c.get("content"))
                            .and_then(|c| c.get("parts"))
                            .and_then(|p| p.get(0))
                            .and_then(|p| p.get("text"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
            })
        })
        .or_else(|| {
            if ok && proto == Protocol::OpenAiResponses {
                extract_responses_sse_text(&text)
            } else {
                None
            }
        });

    let image_data_url = parsed.as_ref().and_then(|v| {
        v.get("data").and_then(|d| d.get(0)).and_then(|item| {
            if let Some(b64) = item.get("b64_json").and_then(Value::as_str) {
                if b64.starts_with("data:") {
                    Some(b64.to_string())
                } else {
                    Some(format!("data:image/png;base64,{b64}"))
                }
            } else {
                item.get("url").and_then(Value::as_str).map(str::to_string)
            }
        })
    });

    let error = if ok {
        if model_sample
            && output_text
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            Some(account_sample_empty_error(hit_output_limit).to_string())
        } else {
            None
        }
    } else {
        Some(account_test_http_error(status_code, &text))
    };

    SingleAccountTestOutcome {
        ok: error.is_none(),
        status_code: Some(status_code),
        url,
        output_text,
        image_data_url,
        error,
    }
}

fn account_test_reply_text(reply: refract_ir::CanonicalResponse) -> Option<String> {
    let mut output = String::new();
    for part in reply.parts {
        if let refract_ir::ContentPart::Text { text, .. } = part {
            output.push_str(&text);
        }
    }
    (!output.trim().is_empty()).then_some(output)
}

fn account_sample_empty_error(hit_output_limit: bool) -> &'static str {
    if hit_output_limit {
        "上游达到输出额度上限，未返回正文"
    } else {
        "上游未返回可复制的文本"
    }
}

fn account_test_http_error(status: u16, body: &str) -> String {
    let error = refract_upstream::map_http_error(status, body, None);
    let message = crate::pipeline::redact_sensitive_text(&error.message);
    match (status, error.upstream_code.as_deref()) {
        (401, Some(code @ ("token_invalidated" | "token_revoked"))) => {
            format!("HTTP 401 · {code}：上游报告 OAuth 凭据已失效，请检查授权")
        }
        _ => format!("HTTP {status}：{message}"),
    }
}

#[derive(Default)]
struct ModelSampleOutput {
    status: Option<u16>,
    has_text: bool,
    hit_output_limit: bool,
    expected_count: Option<usize>,
    text: String,
}

impl ModelSampleOutput {
    fn new(expected_count: Option<u64>) -> Self {
        Self { expected_count: expected_count.map(|count| count as usize), ..Self::default() }
    }

    async fn finish(&mut self) -> Result<(), String> {
        if let Some(expected) = self.expected_count {
            if self.append("", true, None).await? {
                return Ok(());
            }
            if self.hit_output_limit {
                return Err("生成达到输出上限，LM 样本未完整结束".into());
            }
            let minimum = 80.max((expected as f64 * 0.55).ceil() as usize);
            let count = lmfpd::parse_numbers(&self.text).len();
            if count < minimum && self.has_text {
                return Err(format!("有效数字不足（{count}/{minimum}）"));
            }
        }
        Ok(())
    }

    async fn append(
        &mut self,
        text: &str,
        last: bool,
        sender: Option<&tokio::sync::mpsc::Sender<axum::response::sse::Event>>,
    ) -> Result<bool, String> {
        self.has_text |= !text.trim().is_empty();
        if let Some(expected_count) = self.expected_count {
            let remaining = crate::fingerprint::SAMPLE_LIMIT - self.text.len();
            let mut end = text.len().min(remaining);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            self.text.push_str(&text[..end]);
            // The final digit run may continue in the next SSE frame.
            let complete = if last { self.text.as_str() } else { self.text.trim_end_matches(|c: char| c.is_ascii_digit()) };
            let numbers = lmfpd::parse_numbers(complete);
            if numbers.len() >= expected_count {
                self.text = numbers[..expected_count].iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
                return Ok(true);
            }
            if end < text.len() {
                return Err("LM 样本文本超过大小限制".into());
            }
        }
        if let Some(sender) = sender && !text.is_empty() {
            let event = axum::response::sse::Event::default().event("delta").data(json!({"text": text}).to_string());
            sender.send(event).await.map_err(|_| String::new())?;
        }
        Ok(false)
    }
}

async fn read_account_model_sample(
    account_id: &str,
    builder: reqwest::RequestBuilder,
    proto: Protocol,
    output: &mut ModelSampleOutput,
    sender: Option<&tokio::sync::mpsc::Sender<axum::response::sse::Event>>,
) -> Result<(), String> {
    use refract_codec::sse::{SseEvent, SseParser};
    use refract_ir::IrStreamEvent;

    let mut response = builder.send().await.map_err(|error| {
        if error.is_timeout() { "模型测试超时".to_string() } else { "连接上游失败".to_string() }
    })?;
    output.status = Some(response.status().as_u16());
    if !response.status().is_success() {
        let code = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        if code == 401 {
            tracing::warn!(%account_id, status = code, "model sample upstream rejected authorization");
        }
        return Err(account_test_http_error(code, &body));
    }
    let codec = refract_codec::registry::outbound_codec(proto).map_err(|error| error.message)?;
    let is_json = response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if is_json {
        let raw = response.bytes().await.map_err(|_| "读取上游响应失败".to_string())?;
        let reply = codec.decode_response(&raw).map_err(|error| error.message)?;
        output.hit_output_limit = reply.stop_reason == refract_ir::StopReason::MaxTokens;
        if let Some(text) = account_test_reply_text(reply)
            && output.append(&text, true, sender).await?
        {
            return Ok(());
        }
        return output.finish().await;
    }

    let mut decoder = codec.new_stream_decoder();
    let mut stopped = false;
    let mut responses_fallback = (proto == Protocol::OpenAiResponses).then(SseParser::new);
    while !stopped {
        let chunk = response.chunk().await.map_err(|error| {
            if error.is_timeout() { "模型测试超时".to_string() } else { "读取上游响应失败".to_string() }
        })?;
        let events = match &chunk {
            Some(bytes) => decoder.feed(bytes),
            None => decoder.finish(),
        }.map_err(|error| error.message)?;
        for event in events {
            match event {
                IrStreamEvent::TextDelta { delta, .. } => {
                    if output.append(&delta, false, sender).await? {
                        return Ok(());
                    }
                }
                IrStreamEvent::Error(error) => return Err(error.message),
                IrStreamEvent::MessageStop { stop_reason } => {
                    output.hit_output_limit = stop_reason == refract_ir::StopReason::MaxTokens;
                    stopped = true;
                }
                _ => {}
            }
        }
        if output.has_text {
            responses_fallback = None;
        }
        if let Some(parser) = &mut responses_fallback {
            let frames = match &chunk {
                Some(bytes) => parser.feed(bytes),
                None => parser.finish(),
            };
            for event in frames {
                let SseEvent::Frame(frame) = event else { continue };
                if let Ok(event) = serde_json::from_str(&frame.data)
                    && let Some(text) = completed_responses_test_text(&event)
                {
                    if output.append(&text, true, sender).await? {
                        return Ok(());
                    }
                    stopped = true;
                    break;
                }
            }
        }
        if chunk.is_none() { break; }
    }
    if output.expected_count.is_some() && !stopped {
        return Err("LM 样本在达到目标数量前断开".into());
    }
    output.finish().await
}

async fn stream_account_model_sample(
    account_id: String,
    builder: reqwest::RequestBuilder,
    proto: Protocol,
    mode: String,
    model: String,
    started: std::time::Instant,
    expected_count: Option<u64>,
) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};

    let (sender, receiver) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        let mut output = ModelSampleOutput::new(expected_count);
        let result = tokio::select! {
            _ = sender.closed() => return,
            result = read_account_model_sample(&account_id, builder, proto, &mut output, Some(&sender)) => result,
        };
        let error = result.err().map(|msg| crate::pipeline::redact_sensitive_text(&msg))
            .or_else(|| (!output.has_text).then(|| account_sample_empty_error(output.hit_output_limit).to_string()));
        let final_text = expected_count.filter(|_| error.is_none()).map(|_| output.text);
        let data = json!({
            "ok": error.is_none(), "mode": mode, "model": model, "used_protocol": protocol_slug(proto),
            "status_code": output.status, "latency_ms": started.elapsed().as_millis() as u64,
            "error": error, "output_text": final_text,
        });
        let _ = sender.send(Event::default().event("result").data(data.to_string())).await;
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|event| (Ok::<_, std::convert::Infallible>(event), receiver))
    });
    (
        [("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::default()),
    ).into_response()
}

fn apply_probe_template_vars(
    mut cfg: BalanceProbeConfig,
    base_url: &str,
    api_key: Option<&str>,
    access_token: Option<&str>,
) -> BalanceProbeConfig {
    let replace_vars = |s: &str| {
        let base = base_url.trim_end_matches('/');
        let mut out = s.replace("{{baseUrl}}", base).replace("{{base_url}}", base);
        if let Some(k) = api_key {
            out = out.replace("{{apiKey}}", k);
        }
        if let Some(tok) = access_token {
            out = out.replace("{{accessToken}}", tok);
        } else if let Some(k) = api_key {
            out = out.replace("{{accessToken}}", k);
        }
        out
    };
    cfg.url_template = replace_vars(&cfg.url_template);
    cfg.extra_headers = cfg
        .extra_headers
        .into_iter()
        .map(|(k, v)| (k, replace_vars(&v)))
        .collect();
    cfg
}

#[derive(Deserialize)]
struct FetchAccountModelsReq {
    account_id: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    proxy_id: Option<String>,
    #[serde(default)]
    chatgpt_account_id: Option<String>,
}

async fn admin_test_account_connection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<TestAccountConnectionReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    test_account_connection_inner(state, id, req).await
}

/// Fresh window for the Antigravity catalogue, mirroring LinkSyncx.
const ANTIGRAVITY_MODELS_FRESH: Duration = Duration::from_secs(60);
/// How long a stale catalogue may still be served while it refreshes.
const ANTIGRAVITY_MODELS_TTL: Duration = Duration::from_secs(300);

type AntigravityModelCache = std::sync::Mutex<HashMap<String, (Instant, Vec<String>)>>;

fn antigravity_models_cache() -> &'static AntigravityModelCache {
    static CACHE: std::sync::OnceLock<AntigravityModelCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn store_antigravity_models(account_id: &str, names: &[String]) {
    if account_id.trim().is_empty() {
        return;
    }
    if let Ok(mut guard) = antigravity_models_cache().lock() {
        guard.insert(account_id.to_string(), (Instant::now(), names.to_vec()));
    }
}

async fn fetch_antigravity_models(
    client: &reqwest::Client,
    access_token: &str,
    context: &refract_upstream::antigravity::AntigravityContext,
) -> Result<Vec<String>, CanonicalError> {
    let value = refract_upstream::antigravity::fetch_available_models(
        client,
        access_token,
        &context.project_id,
        context.device,
    )
    .await?;
    Ok(refract_upstream::antigravity::available_model_names(&value))
}

/// Catalogue lookup with a 60-second fresh window and a 5-minute stale window
/// that refreshes in the background, so opening the panel twice does not hit
/// upstream twice.
async fn antigravity_account_models(
    client: &reqwest::Client,
    account_id: &str,
    access_token: &str,
    context: &refract_upstream::antigravity::AntigravityContext,
) -> Result<Vec<String>, CanonicalError> {
    let cached = antigravity_models_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(account_id).cloned());
    if let Some((fetched_at, names)) = cached {
        let age = Instant::now().saturating_duration_since(fetched_at);
        if age < ANTIGRAVITY_MODELS_FRESH {
            return Ok(names);
        }
        if age < ANTIGRAVITY_MODELS_TTL {
            let client = client.clone();
            let account_id = account_id.to_string();
            let access_token = access_token.to_string();
            let context = context.clone();
            tokio::spawn(async move {
                if let Ok(names) = fetch_antigravity_models(&client, &access_token, &context).await {
                    store_antigravity_models(&account_id, &names);
                }
            });
            return Ok(names);
        }
    }
    let names = fetch_antigravity_models(client, access_token, context).await?;
    store_antigravity_models(account_id, &names);
    Ok(names)
}

async fn fetch_account_models_inner(
    state: AppState,
    req: FetchAccountModelsReq,
    public_only: bool,
) -> Response {
    let (stored_runtime, stored_proxy_cfg) = if let Some(aid) = req.account_id.as_deref() {
        let guard = state.records.read().await;
        let rt = guard.runtimes.get(aid).cloned();
        let pid_proxy = req
            .proxy_id
            .as_deref()
            .and_then(|pid| guard.managed_proxies.iter().find(|p| p.id == pid))
            .map(resolve_proxy_config_for_record);
        (rt, pid_proxy)
    } else {
        let guard = state.records.read().await;
        let pid_proxy = req
            .proxy_id
            .as_deref()
            .and_then(|pid| guard.managed_proxies.iter().find(|p| p.id == pid))
            .map(resolve_proxy_config_for_record);
        (None, pid_proxy)
    };

    let base_url = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| stored_runtime.as_ref().map(|r| r.endpoint.base_url.clone()))
        .unwrap_or_default();
    if base_url.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("请先填写上游基准 URL"),
            Protocol::OpenAiChat,
        );
    }

    let public_only = public_only || stored_runtime.as_ref().is_some_and(|rt| rt.public_only);
    if public_only && let Err(error) = refract_upstream::proxy::validate_public_url(&base_url) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let (token, stored_chatgpt_account_id) = if let Some(k) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        (Some(k.to_string()), None)
    } else if let Some(aid) = req.account_id.as_deref() {
        match state.creds.get(aid).await {
            Some(AccountCredential::ApiKey { key, .. }) => (Some(key), None),
            Some(AccountCredential::OAuth { state: mut st, provider }) => {
                if st.is_expiring(Utc::now().timestamp()) && !st.refresh_token.trim().is_empty()
                    && let Ok(refreshed) = state.creds.force_refresh(aid).await
                {
                    st = refreshed;
                }
                let acct = if provider == OAuthProvider::ChatGptCodex {
                    st.account_id.clone()
                } else {
                    None
                };
                (Some(st.access_token), acct)
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let chatgpt_account_id = req
        .chatgpt_account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(stored_chatgpt_account_id);

    let proxy_cfg = stored_proxy_cfg
        .or_else(|| stored_runtime.as_ref().map(|r| r.proxy.clone()))
        .unwrap_or_default();
    let antigravity_context = match req.account_id.as_deref() {
        Some(aid) => state.creds.antigravity_context(aid).await,
        None => None,
    };
    let client = match if public_only {
        match stored_runtime.as_ref().filter(|runtime| runtime.public_only && runtime.endpoint.base_url == base_url) {
            Some(runtime) => runtime.oauth_client(&state.clients).await,
            None => state.clients.client_for_public().await,
        }
    } else if antigravity_context.is_some() {
        // The catalogue call carries a bearer token, so redirects are pinned to
        // Antigravity's own hosts (LinkSyncx does the same for this endpoint).
        state.clients.client_for_antigravity(&proxy_cfg).await
    } else {
        state.clients.client_for(&proxy_cfg).await
    } {
        Ok(c) => c,
        Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
    };

    let (models, val) = match antigravity_context {
        // Antigravity has no `/v1beta/models`; the catalogue lives behind
        // `v1internal:fetchAvailableModels`.
        Some(context) => {
            let account_id = req.account_id.clone().unwrap_or_default();
            match antigravity_account_models(
                &client,
                &account_id,
                token.as_deref().unwrap_or_default(),
                &context,
            )
            .await
            {
                Ok(names) => (names, json!({})),
                Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
            }
        }
        None => match fetch_models_from_upstream(
            &client,
            &base_url,
            token.as_deref(),
            chatgpt_account_id.as_deref(),
        )
        .await
        {
            Ok(res) => res,
            Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
        },
    };

    let trimmed = base_url.trim_end_matches('/');
    let is_codex = is_codex_backend_url(trimmed);
    let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    let mut declared_bps = val
        .get("declared_multiplier")
        .or_else(|| val.get("multiplier"))
        .and_then(Value::as_f64)
        .map(|f| (f * 10_000.0).round().max(0.0) as u32);

    if !is_codex
        && declared_bps.is_none()
        && let Some(ref tok) = token
    {
        let billing_url = format!("{root}/v1/sub2api/billing");
        if let Ok(b_resp) = client
            .get(&billing_url)
            .bearer_auth(tok)
            .timeout(std::time::Duration::from_secs(8))
            .send()
            .await
            && b_resp.status().is_success()
            && let Ok(b_val) = b_resp.json::<Value>().await
        {
            declared_bps = b_val
                .get("effective_rate_multiplier")
                .or_else(|| b_val.get("resolved_rate_multiplier"))
                .or_else(|| b_val.get("group_rate_multiplier"))
                .and_then(Value::as_f64)
                .map(|f| (f * 10_000.0).round().max(0.0) as u32);
        }
    }

    if let Some(aid) = req.account_id.as_deref() {
        let persisted = {
            let mut guard = state.records.write().await;
            if let Some(rec) = guard.accounts.get_mut(aid) {
                rec.upstream_models = models.clone();
                if declared_bps.is_some() {
                    rec.declared_multiplier_bps = declared_bps;
                }
                true
            } else {
                false
            }
        };
        if persisted {
            state.persist_site_state().await;
        }
    }

    Json(json!({
        "models": models,
        "count": models.len(),
        "declared_multiplier_bps": declared_bps,
    }))
    .into_response()
}

async fn admin_account_stats(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    account_stats_response(&state, &id, None, "24h").await
}

async fn user_account_stats(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<GroupMonitorQuery>,
) -> Response {
    let (snap, _) = match require_self_account_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    account_stats_response(&state, &id, Some(snap.tenant_id), q.range.as_deref().unwrap_or("90m"))
        .await
}

async fn account_stats_response(
    state: &AppState,
    id: &str,
    owner_id: Option<Uuid>,
    range: &str,
) -> Response {
    let acc_uuid = match Uuid::parse_str(id) {
        Ok(u) => u,
        Err(_) => {
            return error_to_http_response(
                &CanonicalError::bad_request("无效的渠道 ID 格式"),
                Protocol::OpenAiChat,
            );
        }
    };
    let account_name = {
        let guard = state.records.read().await;
        match guard.accounts.get(id) {
            Some(a) if owner_id.is_none_or(|id| a.usable_by_tenant(id)) => a.name.clone(),
            _ => {
                return error_to_http_response(
                    &CanonicalError::bad_request("未找到该上游渠道"),
                    Protocol::OpenAiChat,
                );
            }
        }
    };

    use refract_store::pg::AccountUsageLog;

    #[derive(Default)]
    struct WinAgg {
        requests: u64,
        ok_requests: u64,
        error_requests: u64,
        input_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        output_tokens: u64,
        image_count: u64,
        cost_nano: i64,
        upstream_cost_nano: i64,
        dur_sum: u64,
        ttft_sum: u64,
        ttft_cnt: u64,
        tps_sum: f64,
        tps_cnt: u64,
        hit_sum: f64,
    }
    impl WinAgg {
        fn push(&mut self, ev: &AccountUsageLog, is_ok: bool, affects_availability: bool) {
            self.requests += 1;
            self.cost_nano += ev.cost_nano_cny;
            self.upstream_cost_nano += ev.upstream_cost_nano_cny;
            if is_ok || ev.status_code == 499 {
                self.input_tokens += ev.uncached_input_tokens.max(0) as u64;
                self.cache_read_tokens += ev.cache_read_tokens.max(0) as u64;
                self.cache_write_tokens += ev.cache_write_tokens.max(0) as u64;
                self.output_tokens += ev.output_tokens.max(0) as u64;
                self.image_count += ev.image_count.max(0) as u64;
            }
            if is_ok {
                self.ok_requests += 1;
                self.dur_sum += ev.total_duration_ms.max(0) as u64;
                if let Some(t) = ev.ttft_ms {
                    self.ttft_sum += t.max(0) as u64;
                    self.ttft_cnt += 1;
                }
                if ev.tps > 0.0 {
                    self.tps_sum += ev.tps;
                    self.tps_cnt += 1;
                }
                self.hit_sum += ev.cache_hit_rate;
            } else if affects_availability {
                self.error_requests += 1;
            }
        }
        fn to_json(&self) -> Value {
            let total_tokens = self.input_tokens
                + self.cache_read_tokens
                + self.cache_write_tokens
                + self.output_tokens;
            let completed = self.ok_requests + self.error_requests;
            let success_rate = if completed > 0 {
                ((self.ok_requests as f64 / completed as f64) * 1000.0).round() / 10.0
            } else {
                100.0
            };
            json!({
                "requests": self.requests,
                "ok_requests": self.ok_requests,
                "error_requests": self.error_requests,
                "success_rate": success_rate,
                "total_tokens": total_tokens,
                "input_tokens": self.input_tokens,
                "cache_read_tokens": self.cache_read_tokens,
                "cache_write_tokens": self.cache_write_tokens,
                "output_tokens": self.output_tokens,
                "image_count": self.image_count,
                "cost_nano_cny": self.cost_nano,
                "upstream_cost_nano_cny": self.upstream_cost_nano,
                "profit_nano_cny": self.cost_nano - self.upstream_cost_nano,
                "avg_ttft_ms": self.ttft_sum.checked_div(self.ttft_cnt),
                "avg_duration_ms": self.dur_sum.checked_div(self.ok_requests),
                "avg_tps": if self.tps_cnt > 0 { Some((self.tps_sum / self.tps_cnt as f64 * 10.0).round() / 10.0) } else { None },
                "cache_hit_rate": if self.ok_requests > 0 { self.hit_sum / self.ok_requests as f64 } else { 0.0 },
            })
        }
    }

    #[derive(Default)]
    struct ModelAgg {
        requests: u64,
        ok_requests: u64,
        tokens: u64,
        cost_nano: i64,
    }

    let now = Utc::now();
    let cut_90m = now - chrono::Duration::minutes(90);
    let cut_24h = now - chrono::Duration::hours(24);
    let cut_7d = now - chrono::Duration::days(7);
    let cutoff = match range {
        "24h" => cut_24h,
        "7d" => cut_7d,
        _ => cut_90m,
    };
    let bucket_count = 18;
    let bucket_secs = (now - cutoff).num_seconds() / bucket_count as i64;
    let mut buckets: Vec<WinAgg> = (0..bucket_count).map(|_| WinAgg::default()).collect();
    let mut w_90m = WinAgg::default();
    let mut w_24h = WinAgg::default();
    let mut w_7d = WinAgg::default();
    let mut w_all = WinAgg::default();
    let mut models = HashMap::<String, ModelAgg>::new();
    let mut models_24h = HashMap::<String, ModelAgg>::new();
    let mut models_7d = HashMap::<String, ModelAgg>::new();
    let mut recent_errors = Vec::new();
    let recent_error_limit = 5;

    let mut add = |ev: AccountUsageLog| {
        let ts = ev.request_at;
        let status = ev.status_code as u16;
        let kind = ev.error_kind.as_deref();
        let message = ev.upstream_message.as_deref();
        let is_ok = status < 400 && kind.is_none();
        let affects_availability = !is_ok && status != 499
            && crate::pipeline::logged_failure_affects_availability(Some(acc_uuid), status, kind, message);
        let update_model = |models: &mut HashMap<String, ModelAgg>| {
            let entry = models.entry(ev.model.clone()).or_default();
            entry.requests += 1;
            entry.cost_nano += ev.cost_nano_cny;
            if is_ok || status == 499 {
                entry.tokens += (ev.uncached_input_tokens.max(0) + ev.cache_read_tokens.max(0)
                    + ev.cache_write_tokens.max(0) + ev.output_tokens.max(0)) as u64;
            }
            entry.ok_requests += u64::from(is_ok);
        };
        w_all.push(&ev, is_ok, affects_availability);
        if ts >= cut_7d {
            w_7d.push(&ev, is_ok, affects_availability);
            if owner_id.is_none() {
                update_model(&mut models_7d);
            }
        }
        if ts >= cut_24h {
            w_24h.push(&ev, is_ok, affects_availability);
            if owner_id.is_none() {
                update_model(&mut models_24h);
            }
        }
        if ts >= cut_90m {
            w_90m.push(&ev, is_ok, affects_availability);
        }
        if owner_id.is_some() {
            if ts < cutoff {
                return;
            }
            let idx = ((ts - cutoff).num_seconds() / bucket_secs) as usize;
            buckets[idx.min(bucket_count - 1)].push(&ev, is_ok, affects_availability);
        }
        update_model(&mut models);
        if affects_availability && (recent_errors.len() < recent_error_limit
            || recent_errors.last().is_some_and(|(last, _)| ts > *last))
        {
            let message = if owner_id.is_some() {
                crate::pipeline::sanitize_user_error(status, kind, message).1
            } else {
                message.or(kind).map(str::to_owned).unwrap_or_else(|| format!("HTTP {status}"))
            };
            recent_errors.push((ts, json!({
                "id": ev.id,
                "created_at": ts,
                "model": ev.model,
                "status_code": ev.upstream_status_code.unwrap_or(ev.status_code),
                "message": message,
            })));
            recent_errors.sort_by_key(|(timestamp, _)| std::cmp::Reverse(*timestamp));
            recent_errors.truncate(recent_error_limit);
        }
    };

    if let Some(pg) = &state.pg {
        if let Err(err) = pg.visit_account_usage_logs(acc_uuid, owner_id, &mut add).await {
            tracing::warn!(account_id = %acc_uuid, error = %err, "account usage query failed");
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Internal, 503, "暂时无法读取渠道使用统计"),
                Protocol::OpenAiChat,
            );
        }
    } else {
        let batches = state.mem_logs.batches.lock().await;
        for ev in batches.iter().flatten().rev().filter(|ev| {
            ev.account_id == Some(acc_uuid) && owner_id.is_none_or(|id| id == ev.tenant_id)
        }) {
            add(AccountUsageLog {
                id: ev.request_id,
                request_at: event_timestamp(ev),
                model: ev.model.clone(),
                status_code: i32::from(ev.status_code),
                cost_nano_cny: ev.cost.total_nano_cny,
                upstream_cost_nano_cny: ev.upstream_cost_nano_cny,
                uncached_input_tokens: ev.usage.uncached_input_tokens as i64,
                cache_read_tokens: ev.usage.cache_read_tokens as i64,
                cache_write_tokens: (ev.usage.cache_write_5m_tokens + ev.usage.cache_write_1h_tokens) as i64,
                output_tokens: ev.usage.output_tokens as i64,
                image_count: ev.usage.image_count as i32,
                cache_hit_rate: ev.usage.cache_hit_rate(),
                ttft_ms: ev.metrics.ttft_ms.map(|ms| ms as i64),
                total_duration_ms: ev.metrics.total_duration_ms as i64,
                tps: ev.metrics.tps(&ev.usage),
                error_kind: ev.error_kind.clone(),
                upstream_status_code: ev.upstream_status_code.map(i32::from),
                upstream_message: ev.upstream_error_message.clone().or_else(|| ev.upstream_error_detail.clone()),
            });
        }
    }

    let ranked_models = |models: HashMap<String, ModelAgg>| {
        let mut models: Vec<_> = models.into_iter().collect();
        models.sort_unstable_by(|(left, a), (right, b)| b.requests.cmp(&a.requests).then_with(|| left.cmp(right)));
        models.into_iter().take(8)
        .map(|(model, agg)| {
            json!({
                "model": model,
                "requests": agg.requests,
                "ok_requests": agg.ok_requests,
                "tokens": agg.tokens,
                "cost_nano_cny": agg.cost_nano,
            })
        })
        .collect::<Vec<_>>()
    };
    let top_models = ranked_models(models);

    let buckets: Vec<_> = buckets.iter().enumerate().map(|(idx, bucket)| {
        let start = cutoff + chrono::Duration::seconds(bucket_secs * idx as i64);
        json!({
            "start_at": start,
            "end_at": start + chrono::Duration::seconds(bucket_secs),
            "total": bucket.requests,
            "success": bucket.ok_requests,
            "avg_ttft_ms": bucket.ttft_sum.checked_div(bucket.ttft_cnt),
        })
    }).collect();

    Json(json!({
        "account_id": id,
        "account_name": account_name,
        "windows": {
            "90m": w_90m.to_json(),
            "24h": w_24h.to_json(),
            "7d": w_7d.to_json(),
            "all": w_all.to_json(),
        },
        "top_models": top_models,
        "top_models_by_window": owner_id.is_none().then(|| json!({
            "24h": ranked_models(models_24h),
            "7d": ranked_models(models_7d),
            "all": top_models,
        })),
        "recent_errors": recent_errors.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
        "buckets": buckets,
    }))
    .into_response()
}

async fn admin_set_account_balance_probe(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(cfg): Json<Option<BalanceProbeConfig>>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let monthly = guard.subscription_cost_plans.contains_key(&id);
    let Some(rec) = guard.accounts.get_mut(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该上游账户"),
            Protocol::OpenAiChat,
        );
    };
    if rec.manages_command_code_balance() {
        return error_to_http_response(&CanonicalError::bad_request("Command Code 额度由渠道自动管理"), Protocol::OpenAiChat);
    }
    if cfg.as_ref().is_some_and(|cfg| cfg.template.as_deref() == Some("a6api"))
        && let Err(error) = validate_a6_balance_channel(rec.owner_tenant_id.is_some(), monthly)
    {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let cfg = match cfg.map(|config| resolve_balance_probe_config(config, rec.balance_probe.as_ref())).transpose() {
        Ok(config) => config,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    if cfg.is_none() || rec.balance_probe != cfg {
        rec.last_balance = None;
        rec.last_balance_checked_at = None;
        rec.last_balance_error = None;
        if rec.temp_unschedulable_reason.as_deref().is_some_and(|reason| reason.starts_with("upstream_balance_low")) {
            rec.temp_unschedulable_until = None;
            rec.temp_unschedulable_reason = None;
        }
    }
    rec.balance_probe = cfg;
    if rec.owner_tenant_id.is_none() {
        state.sync_account_constraints_to_router(rec);
    }
    let mut record = rec.clone();
    drop(guard);
    state.persist_site_state().await;
    redact_a6_balance_token(&mut record);
    Json(record).into_response()
}

fn validate_a6_balance_channel(self_account: bool, monthly: bool) -> Result<(), CanonicalError> {
    // The wallet probe always uses the A6 control plane, independent of where
    // the account sends inference requests. Receipt trust is checked separately.
    if self_account {
        return Err(CanonicalError::bad_request("A6API 余额协议仅支持平台渠道"));
    }
    if monthly {
        return Err(CanonicalError::bad_request("该渠道已启用包月成本，与 A6API 实扣成本冲突"));
    }
    Ok(())
}

fn redact_a6_balance_token(account: &mut AccountAdminRecord) {
    if let Some(config) = account.balance_probe.as_mut()
        && config.template.as_deref() == Some("a6api")
    {
        config.extra_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
    }
}

fn resolve_balance_probe_config(
    mut proposed: BalanceProbeConfig,
    existing: Option<&BalanceProbeConfig>,
) -> Result<BalanceProbeConfig, CanonicalError> {
    use refract_upstream::open_design::control_key;

    if proposed.template.as_deref() == Some("a6api") {
        let mut config = balance_probe_preset("a6api").expect("A6API balance preset");
        let saved = existing.filter(|cfg| cfg.template.as_deref() == Some("a6api"));
        for name in ["Authorization", "New-Api-User"] {
            let find = |cfg: &BalanceProbeConfig| cfg.extra_headers.iter()
                .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.trim().is_empty())
                .map(|(_, value)| value.trim().to_owned());
            if let Some(value) = find(&proposed).or_else(|| saved.and_then(find)) {
                config.extra_headers.push((name.to_string(), value));
            }
        }
        if config.extra_headers.len() != 2 {
            return Err(CanonicalError::bad_request("请填写 A6API 系统访问令牌和用户 ID"));
        }
        if !config.extra_headers[1].1.bytes().all(|byte| byte.is_ascii_digit())
            || !config.extra_headers[1].1.parse::<u64>().is_ok_and(|id| id > 0)
        {
            return Err(CanonicalError::bad_request("A6API 用户 ID 须为正整数"));
        }
        config.interval_secs = proposed.interval_secs;
        config.low_balance_threshold = proposed.low_balance_threshold;
        return Ok(config);
    }

    if proposed.template.as_deref() != Some("open_design") {
        return Ok(proposed);
    }
    let saved = existing.filter(|config| config.template.as_deref() == Some("open_design"));
    if proposed.extra_headers.is_empty()
        && let Some(key) = saved.and_then(|config| control_key(&config.extra_headers))
    {
        proposed.extra_headers.push(("Authorization".into(), format!("Bearer {key}")));
    }
    if control_key(&proposed.extra_headers).is_none() {
        return Err(CanonicalError::bad_request("请输入 vela_ctrl_ 开头的 Open Design 控制密钥，或完成官方授权"));
    }
    proposed.authorized_email = saved
        .filter(|config| control_key(&config.extra_headers) == control_key(&proposed.extra_headers))
        .and_then(|config| config.authorized_email.clone());
    Ok(proposed)
}

#[derive(Deserialize)]
struct OpenDesignAuthorizationSettings {
    interval_secs: u64,
    low_balance_threshold: Option<f64>,
}

async fn admin_start_open_design_authorization(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(settings): Json<OpenDesignAuthorizationSettings>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let proxy = match open_design_proxy(&state, &id).await {
        Ok(proxy) => proxy,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let client = match state.clients.client_for(&proxy).await {
        Ok(client) => client,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let device = match refract_upstream::open_design::start_device_authorization(&client).await {
        Ok(device) => device,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let session_id = Uuid::now_v7();
    let result = json!({
        "session_id": session_id,
        "activation_url": device.activation_url,
        "user_code": device.user_code,
        "expires_at": device.expires_at,
        "poll_interval_secs": device.poll_interval_seconds,
    });
    let next_poll = std::time::Instant::now() + std::time::Duration::from_secs(device.poll_interval_seconds.into());
    let mut sessions = state.open_design_sessions.lock().expect("open_design_sessions lock");
    sessions.retain(|_, session| session.device.expires_at > Utc::now());
    sessions.insert(id, crate::state::OpenDesignDeviceSession {
        id: session_id,
        device,
        next_poll: Some(next_poll),
        interval_secs: settings.interval_secs,
        low_balance_threshold: settings.low_balance_threshold,
    });
    Json(result).into_response()
}

async fn admin_poll_open_design_authorization(
    State(state): State<AppState>,
    Path((id, session_id)): Path<(String, Uuid)>,
    headers: HeaderMap,
) -> Response {
    use refract_upstream::open_design::{DevicePoll, poll_device_authorization};

    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let proxy = match open_design_proxy(&state, &id).await {
        Ok(proxy) => proxy,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let client = match state.clients.client_for(&proxy).await {
        Ok(client) => client,
        Err(err) => return error_to_http_response(&err, Protocol::OpenAiChat),
    };
    let ended = || Json(json!({"status":"ended"})).into_response();
    let device = {
        let mut sessions = state.open_design_sessions.lock().expect("open_design_sessions lock");
        sessions.retain(|_, session| session.device.expires_at > Utc::now());
        let Some(session) = sessions.get_mut(&id).filter(|session| session.id == session_id) else {
            return ended();
        };
        let now = std::time::Instant::now();
        if session.next_poll.is_none_or(|next| next > now) {
            return Json(json!({"status":"pending"})).into_response();
        }
        session.next_poll = None;
        session.device.clone()
    };
    let result = poll_device_authorization(&client, &device).await;
    let (control_key, email) = match result {
        Ok(DevicePoll::Approved { control_key, email }) => (control_key, email),
        pending => {
            let mut sessions = state.open_design_sessions.lock().expect("open_design_sessions lock");
            let Some(session) = sessions.get_mut(&id).filter(|session| session.id == session_id) else {
                return ended();
            };
            if matches!(pending, Ok(DevicePoll::Ended)) {
                sessions.remove(&id);
                return ended();
            }
            session.next_poll = Some(std::time::Instant::now() + std::time::Duration::from_secs(device.poll_interval_seconds.into()));
            return match pending {
                Err(err) => error_to_http_response(&err, Protocol::OpenAiChat),
                Ok(_) => Json(json!({"status":"pending"})).into_response(),
            };
        }
    };
    let mut records = state.records.write().await;
    {
        let mut sessions = state.open_design_sessions.lock().expect("open_design_sessions lock");
        if sessions.get(&id).is_none_or(|session| session.id != session_id) {
            return ended();
        }
        let session = sessions.remove(&id).expect("active device session");
        let Some(account) = records.accounts.get_mut(&id).filter(|account| {
            account.owner_tenant_id.is_none()
                && refract_upstream::open_design::is_official_endpoint(&account.runtime.endpoint.base_url)
        }) else {
            return ended();
        };
        let mut cfg = balance_probe_preset("open_design").expect("Open Design balance preset");
        cfg.interval_secs = session.interval_secs;
        cfg.low_balance_threshold = session.low_balance_threshold;
        cfg.authorized_email = email;
        cfg.extra_headers.push(("Authorization".into(), format!("Bearer {control_key}")));
        account.balance_probe = Some(cfg);
        account.last_balance = None;
        account.last_balance_error = None;
        account.last_balance_checked_at = None;
    }
    drop(records);
    state.persist_site_state().await;
    match probe_single_account_balance(&state, &id, None).await {
        Ok(balance) => Json(json!({"status":"approved", "balance":balance})).into_response(),
        Err(err) => Json(json!({"status":"approved", "balance_error":err.message})).into_response(),
    }
}

async fn open_design_proxy(state: &AppState, id: &str) -> Result<AccountProxyConfig, CanonicalError> {
    state.records.read().await.accounts.get(id)
        .filter(|account| account.owner_tenant_id.is_none()
            && refract_upstream::open_design::is_official_endpoint(&account.runtime.endpoint.base_url))
        .map(|account| account.runtime.proxy.clone())
        .ok_or_else(|| CanonicalError::bad_request("设备授权仅支持 Open Design 官方渠道"))
}

pub async fn probe_single_account_balance(
    state: &AppState,
    id: &str,
    override_cfg: Option<BalanceProbeConfig>,
) -> Result<BalanceProbeResult, CanonicalError> {
    let (runtime, saved_cfg, configured_cfg, managed, monthly, self_account) = {
        let guard = state.records.read().await;
        let rt = guard.runtimes.get(id).cloned();
        let account = guard.accounts.get(id);
        let saved = account.and_then(|a| a.balance_probe.clone());
        let configured = account.and_then(AccountAdminRecord::balance_probe_config);
        (rt, saved, configured, account.is_some_and(AccountAdminRecord::manages_command_code_balance),
         guard.subscription_cost_plans.contains_key(id), account.is_some_and(|account| account.owner_tenant_id.is_some()))
    };
    let Some(runtime) = runtime else {
        return Err(CanonicalError::bad_request("未找到该上游账户"));
    };
    let raw_cfg = match override_cfg.filter(|_| !managed) {
        Some(config) => resolve_balance_probe_config(config, saved_cfg.as_ref())?,
        None => configured_cfg.ok_or_else(|| CanonicalError::bad_request("该账户尚未配置余额查询模板"))?,
    };
    let client = if raw_cfg.template.as_deref() == Some("a6api") {
        validate_a6_balance_channel(self_account, monthly)?;
        state.clients.client_for_oauth(&runtime.proxy).await?
    } else if runtime.public_only && !matches!(raw_cfg.template.as_deref(), Some("command_code" | "open_design")) {
        state.clients.client_for_public().await?
    } else {
        runtime.client(&state.clients).await?
    };
    let (raw_api_key, raw_access_token) = match state.creds.get(id).await {
        Some(AccountCredential::ApiKey { key, .. }) => (Some(key), None),
        Some(AccountCredential::OAuth { state: st, .. }) => (None, Some(st.access_token)),
        None => (None, None),
    };
    let cfg = if raw_cfg.template.as_deref() == Some("a6api") {
        raw_cfg.clone()
    } else {
        apply_probe_template_vars(
            raw_cfg.clone(),
            &runtime.endpoint.base_url,
            raw_api_key.as_deref(),
            raw_access_token.as_deref(),
        )
    };
    if runtime.public_only && !matches!(cfg.template.as_deref(), Some("command_code" | "open_design")) {
        refract_upstream::proxy::validate_public_url(&refract_upstream::probe::render_probe_url(
            &cfg.url_template, runtime.endpoint.base_url.trim_end_matches('/'),
        ))?;
    }
    let auth_headers = if cfg.template.as_deref() == Some("command_code") {
        let key = raw_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| CanonicalError::bad_request("Command Code 余额查询需要 API Key"))?;
        vec![("Authorization".to_string(), format!("Bearer {key}"))]
    } else if cfg.extra_headers.is_empty() {
        state
            .creds
            .resolve_auth_headers(id, Protocol::OpenAiChat, false)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let now = Utc::now();
    match execute_balance_probe(&client, &cfg, &runtime.endpoint.base_url, &auth_headers).await {
        Ok(mut res) => {
            if res.account_email.is_none() {
                res.account_email.clone_from(&raw_cfg.authorized_email);
            }
            {
                let mut guard = state.records.write().await;
                let alert = guard.site_settings.channel_balance_alert.clone();
                if let Some(rec) = guard.accounts.get_mut(id)
                    && rec.balance_probe == saved_cfg
                    && rec.last_balance_checked_at.is_none_or(|at| at <= now)
                {
                    if res.window_error.is_some()
                        && let Some(previous) = rec.last_balance.as_ref()
                            .filter(|result| result.currency.as_deref() == Some("USD"))
                        && let Some(monthly) = previous.windows.iter().find(|window| window.period == "monthly")
                    {
                        res.windows.push(monthly.clone());
                    }
                    if let Some(thresh) = raw_cfg.low_balance_threshold {
                        if let Some(rem) = res.remaining.filter(|rem| *rem < thresh) {
                            let secs = raw_cfg.interval_secs.saturating_mul(2).max(600) as i64;
                            rec.temp_unschedulable_until =
                                Some(now + chrono::Duration::seconds(secs));
                            rec.temp_unschedulable_reason =
                                Some(format!("upstream_balance_low ({rem:.2} < {thresh:.2})"));
                        } else if (res.unlimited || res.remaining.is_some()) && rec
                            .temp_unschedulable_reason
                            .as_deref()
                            .is_some_and(|r| r.starts_with("upstream_balance_low"))
                        {
                            rec.temp_unschedulable_until = None;
                            rec.temp_unschedulable_reason = None;
                        }
                    }
                    rec.balance_probe = Some(raw_cfg);
                    rec.last_balance = Some(res.clone());
                    rec.last_balance_checked_at = Some(now);
                    rec.last_balance_error = None;
                    alert.observe(rec);
                    if rec.owner_tenant_id.is_none() {
                        state.sync_account_constraints_to_router(rec);
                    }
                    crate::subscription_cost::sync_periods(&mut guard.subscription_costs, id, Some(&res), None, now);
                }
            }
            state.persist_site_state().await;
            Ok(res)
        }
        Err(e) => {
            {
                let mut guard = state.records.write().await;
                if let Some(rec) = guard.accounts.get_mut(id)
                    && rec.balance_probe == saved_cfg
                    && rec.last_balance_checked_at.is_none_or(|at| at <= now)
                {
                    rec.last_balance_checked_at = Some(now);
                    rec.last_balance_error = Some(e.message.clone());
                }
            }
            Err(e)
        }
    }
}

async fn admin_probe_account_balance(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    override_cfg: Option<Json<BalanceProbeConfig>>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    match probe_single_account_balance(&state, &id, override_cfg.map(|c| c.0)).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize, Default)]
struct ProbeAllBalancesReq {
    #[serde(default)]
    account_ids: Vec<String>,
}

async fn admin_probe_all_account_balances(
    State(state): State<AppState>,
    headers: HeaderMap,
    req: Option<Json<ProbeAllBalancesReq>>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let filter: HashSet<String> = req
        .map(|r| r.0.account_ids.into_iter().collect())
        .unwrap_or_default();
    let target_ids: Vec<String> = {
        let guard = state.records.read().await;
        guard
            .accounts
            .values()
            .filter(|acc| acc.enabled && acc.balance_probe_config().is_some())
            .filter(|acc| filter.is_empty() || filter.contains(&acc.id))
            .map(|acc| acc.id.clone())
            .collect()
    };
    let mut results = Vec::with_capacity(target_ids.len());
    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    for aid in target_ids {
        match probe_single_account_balance(&state, &aid, None).await {
            Ok(bal) => {
                ok_count += 1;
                results.push(json!({
                    "account_id": aid,
                    "ok": true,
                    "balance": bal,
                }));
            }
            Err(e) => {
                err_count += 1;
                results.push(json!({
                    "account_id": aid,
                    "ok": false,
                    "error": e.message,
                }));
            }
        }
    }
    Json(json!({
        "probed": results.len(),
        "ok_count": ok_count,
        "err_count": err_count,
        "results": results,
    }))
    .into_response()
}

async fn admin_clear_account_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    clear_account_status_inner(state, id, None).await
}

async fn user_clear_account_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (_, tenant) = match require_self_account_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    clear_account_status_inner(state, id, Some(tenant.id)).await
}

async fn clear_account_status_inner(state: AppState, id: String, owner: Option<Uuid>) -> Response {
    {
        let mut guard = state.records.write().await;
        let Some(rec) = guard.accounts.get_mut(&id).filter(|account| owner.is_none_or(|owner| account.owner_tenant_id == Some(owner))) else {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Forbidden, 403, "未找到可恢复的上游账号"),
                Protocol::OpenAiChat,
            );
        };
        if !rec.enabled {
            return error_to_http_response(&CanonicalError::bad_request("渠道已停用，请先启用"), Protocol::OpenAiChat);
        }
        rec.auth_error = None;
        rec.temp_unschedulable_until = None;
        rec.temp_unschedulable_reason = None;
        rec.rate_limit_reset_at = None;
        rec.overload_until = None;
        rec.model_rate_limits.clear();
        rec.openai_403_strikes.clear();
        if let Some(monitor) = &mut rec.fingerprint_monitor
            && monitor.paused_model.take().is_some()
        {
            monitor.mismatch_streak = 0;
            monitor.revision = Uuid::now_v7();
        }

        if rec.owner_tenant_id.is_none() {
            state.router.clear_account_blocks(&id);
            state.sync_account_constraints_to_router(rec);
        }
    }
    if !state.persist_site_state_checked().await {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "渠道状态暂时无法保存，请重试"),
            Protocol::OpenAiChat,
        );
    }
    Json(json!({ "ok": true, "account_id": id })).into_response()
}

#[derive(Deserialize)]
struct UpdateAccountProxyReq {
    #[serde(default)]
    proxy_id: Option<String>,
    #[serde(default)]
    proxy: Option<AccountProxyConfig>,
}

async fn admin_update_account_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateAccountProxyReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let clean_pid = req
        .proxy_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut guard = state.records.write().await;
    let resolved_proxy = if let Some(ref pid) = clean_pid {
        let Some(found) = guard.managed_proxies.iter().find(|p| &p.id == pid) else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到指定的托管代理节点"),
                Protocol::OpenAiChat,
            );
        };
        resolve_proxy_config_for_record(found)
    } else {
        req.proxy.unwrap_or(AccountProxyConfig::Direct)
    };
    let Some(acc) = guard.accounts.get_mut(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该上游账户"),
            Protocol::OpenAiChat,
        );
    };
    let admin_managed = acc.owner_tenant_id.is_some() && !matches!(resolved_proxy, AccountProxyConfig::Direct);
    if admin_managed {
        let endpoint = &acc.runtime.endpoint;
        if let Some(error) = std::iter::once(&endpoint.base_url).chain(endpoint.overrides.values())
            .find_map(|url| refract_upstream::proxy::validate_public_url(url).err())
        {
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
    }
    acc.proxy_id = clean_pid.clone();
    acc.runtime.proxy = resolved_proxy.clone();
    acc.admin_managed_proxy = admin_managed;
    let runtime = acc.upstream_runtime();
    guard.runtimes.insert(id.clone(), runtime);
    drop(guard);
    state.persist_site_state().await;
    Json(json!({
        "ok": true,
        "account_id": id,
        "proxy_id": clean_pid,
        "proxy": resolved_proxy,
    }))
    .into_response()
}

async fn admin_list_error_passthrough_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut rules = guard.error_passthrough_rules.clone();
    rules.sort_by_key(|r| r.priority);
    Json(json!({ "items": rules })).into_response()
}

#[derive(Deserialize)]
struct UpsertErrorPassthroughRuleReq {
    name: String,
    #[serde(default = "default_acc_enabled")]
    enabled: bool,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    error_codes: Vec<u16>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    match_mode: String,
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default = "default_acc_enabled")]
    passthrough_code: bool,
    #[serde(default)]
    response_code: Option<u16>,
    #[serde(default = "default_acc_enabled")]
    passthrough_body: bool,
    #[serde(default)]
    custom_message: Option<String>,
    #[serde(default)]
    skip_monitoring: bool,
}

async fn admin_create_error_passthrough_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertErrorPassthroughRuleReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let rule = ErrorPassthroughRule {
        id: Uuid::now_v7().to_string(),
        name: req.name.trim().to_string(),
        enabled: req.enabled,
        priority: req.priority,
        error_codes: req.error_codes,
        keywords: req
            .keywords
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        match_mode: if req.match_mode == "all" {
            "all".to_string()
        } else {
            "any".to_string()
        },
        platforms: req.platforms,
        passthrough_code: req.passthrough_code,
        response_code: req.response_code,
        passthrough_body: req.passthrough_body,
        custom_message: req.custom_message.filter(|s| !s.trim().is_empty()),
        skip_monitoring: req.skip_monitoring,
    };
    {
        let mut guard = state.records.write().await;
        guard.error_passthrough_rules.push(rule.clone());
    }
    state.persist_site_state().await;
    Json(rule).into_response()
}

async fn admin_update_error_passthrough_rule(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpsertErrorPassthroughRuleReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let updated = {
        let mut guard = state.records.write().await;
        let Some(rule) = guard.error_passthrough_rules.iter_mut().find(|r| r.id == id) else {
            return error_to_http_response(
                &CanonicalError::bad_request("未找到该错误透传规则"),
                Protocol::OpenAiChat,
            );
        };
        rule.name = req.name.trim().to_string();
        rule.enabled = req.enabled;
        rule.priority = req.priority;
        rule.error_codes = req.error_codes;
        rule.keywords = req
            .keywords
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        rule.match_mode = if req.match_mode == "all" {
            "all".to_string()
        } else {
            "any".to_string()
        };
        rule.platforms = req.platforms;
        rule.passthrough_code = req.passthrough_code;
        rule.response_code = req.response_code;
        rule.passthrough_body = req.passthrough_body;
        rule.custom_message = req.custom_message.filter(|s| !s.trim().is_empty());
        rule.skip_monitoring = req.skip_monitoring;
        rule.clone()
    };
    state.persist_site_state().await;
    Json(updated).into_response()
}

async fn admin_delete_error_passthrough_rule(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    {
        let mut guard = state.records.write().await;
        guard.error_passthrough_rules.retain(|r| r.id != id);
    }
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn admin_list_prices(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    if let Some(pg) = &state.pg
        && let Ok(loaded) = pg.load_pricing_catalog().await
    {
        state.cache.replace_pricing(loaded).await;
    }
    let catalog = state.cache.pricing_snapshot().await;
    Json(json!({ "items": catalog.list_rules() })).into_response()
}

async fn admin_upsert_price(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut rule): Json<ModelPriceRule>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    rule.model_id = rule.model_id.trim().to_string();
    rule.id = rule.id.trim().to_string();
    rule.group_ids = rule
        .group_ids
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    rule.account_ids = rule
        .account_ids
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    rule.usage_scope = match rule.usage_scope.trim() {
        "user" => "user".to_string(),
        "upstream" => "upstream".to_string(),
        _ => "both".to_string(),
    };
    if rule.id.is_empty() {
        if rule.group_ids.is_empty() && rule.account_ids.is_empty() && rule.usage_scope == "both"
        {
            rule.id = rule.model_id.clone();
        } else {
            rule.id = format!("{}#{}", rule.model_id, Uuid::now_v7().simple());
        }
    }
    let mut dedup_aliases: Vec<String> = Vec::new();
    for alias in rule.model_aliases.drain(..) {
        let trimmed = alias.trim().to_string();
        if !trimmed.is_empty() && trimmed != rule.model_id && !dedup_aliases.contains(&trimmed) {
            dedup_aliases.push(trimmed);
        }
    }
    rule.model_aliases = dedup_aliases;
    let catalog = state.cache.pricing_snapshot().await;
    if rule.original_price_display.is_none() {
        rule.original_price_display = catalog.rule_by_id(&rule.id).and_then(|rule| rule.original_price_display);
    }
    save_model_price(&state, catalog, rule).await
}

async fn admin_update_original_price_display(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(display): Json<refract_store::pricing::OriginalPriceDisplay>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let catalog = state.cache.pricing_snapshot().await;
    let Some(mut rule) = catalog.rule_by_id(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    rule.original_price_display = Some(display);
    save_model_price(&state, catalog, rule).await
}

async fn save_model_price(
    state: &AppState,
    mut catalog: refract_store::PricingCatalog,
    rule: ModelPriceRule,
) -> Response {
    if let Some(pg) = &state.pg
        && let Err(e) = pg.upsert_model_price(&rule).await
    {
        return error_to_http_response(&e, Protocol::OpenAiChat);
    }
    catalog.upsert(rule.clone());
    state.cache.replace_pricing(catalog).await;
    if let Some(redis) = &state.redis {
        let _ = redis.publish_cache_invalidation("pricing").await;
    }
    state.persist_site_state().await;
    Json(rule).into_response()
}

async fn admin_delete_price(
    State(state): State<AppState>,
    Path(model_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut catalog = state.cache.pricing_snapshot().await;
    let removed = catalog.remove(&model_id);
    let delete_key = removed
        .as_ref()
        .map(ModelPriceRule::effective_key)
        .unwrap_or_else(|| model_id.clone());
    if let Some(pg) = &state.pg
        && let Err(e) = pg.delete_model_price(&delete_key).await
    {
        return error_to_http_response(&e, Protocol::OpenAiChat);
    }
    state.cache.replace_pricing(catalog).await;
    if let Some(rule) = removed {
        let key = rule.effective_key();
        state
            .records
            .write()
            .await
            .deleted_prices
            .insert(key, rule);
    }
    if let Some(redis) = &state.redis {
        let _ = redis.publish_cache_invalidation("pricing").await;
    }
    state.persist_site_state().await;
    Json(json!({ "deleted": model_id })).into_response()
}

#[derive(Deserialize)]
struct RestorePriceReq {
    model_id: String,
}

async fn admin_restore_price(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RestorePriceReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let rule = state
        .records
        .write()
        .await
        .deleted_prices
        .remove(&req.model_id);
    let Some(rule) = rule else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到可恢复的模型定价"),
            Protocol::OpenAiChat,
        );
    };
    if let Some(pg) = &state.pg
        && let Err(e) = pg.upsert_model_price(&rule).await
    {
        state
            .records
            .write()
            .await
            .deleted_prices
            .insert(rule.effective_key(), rule);
        return error_to_http_response(&e, Protocol::OpenAiChat);
    }
    let mut catalog = state.cache.pricing_snapshot().await;
    catalog.upsert(rule.clone());
    state.cache.replace_pricing(catalog).await;
    if let Some(redis) = &state.redis {
        let _ = redis.publish_cache_invalidation("pricing").await;
    }
    state.persist_site_state().await;
    Json(rule).into_response()
}

async fn admin_tenant_reserve_summary(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }

    let now = Utc::now();
    let day = now - chrono::Duration::days(1);
    let week = now - chrono::Duration::days(7);
    let usage: HashMap<_, refract_store::pg::TenantReserveUsage> = if let Some(pg) = &state.pg {
        match pg.tenant_reserve_usage(now).await {
            Ok(rows) => rows.into_iter().collect(),
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else {
        let batches = state.mem_logs.batches.lock().await;
        let mut usage = HashMap::<Uuid, refract_store::pg::TenantReserveUsage>::new();
        for event in batches.iter().flatten() {
            let ts = event_timestamp(event);
            if ts < week || ts >= now || event.error_kind.as_deref() == Some("RouteFailover") {
                continue;
            }
            let tenant = usage.entry(event.tenant_id).or_default();
            tenant.cost_7d += event.upstream_cost_nano_cny;
            if ts >= day {
                tenant.cost_24h += event.upstream_cost_nano_cny;
            }
            tenant.active_7d |= (200..300).contains(&event.status_code) && event.error_kind.is_none();
            tenant.pending_a6_7d += i64::from(event.a6_cost_pending);
        }
        usage
    };

    let records = state.records.read().await;
    let accrued = |from| records.subscription_costs.iter()
        .map(|bill| bill.accrued_cost(from, now, now))
        .sum::<i64>();
    let upstream_cost_24h = usage.values().map(|row| row.cost_24h).sum::<i64>() + accrued(day);
    let upstream_cost_7d = usage.values().map(|row| row.cost_7d).sum::<i64>() + accrued(week);
    let mut total_balance = 0i64;
    let mut non_admin_balance = 0i64;
    let mut active_balance = 0i64;
    let mut active_users = 0usize;
    for tenant in records.tenants.values() {
        let balance = tenant.balance_nano_cny.max(0);
        total_balance += balance;
        if tenant.role != "admin" {
            non_admin_balance += balance;
            if usage.get(&tenant.id).is_some_and(|row| row.active_7d) {
                active_users += 1;
                active_balance += balance;
            }
        }
    }

    Json(json!({
        "as_of": now,
        "upstream_cost_24h_nano_cny": upstream_cost_24h,
        "upstream_cost_7d_nano_cny": upstream_cost_7d,
        "total_balance_nano_cny": total_balance,
        "non_admin_balance_nano_cny": non_admin_balance,
        "active_user_balance_7d_nano_cny": active_balance,
        "active_users_7d": active_users,
        "pending_a6_requests_7d": usage.values().map(|row| row.pending_a6_7d).sum::<i64>(),
        "request_log_retention_days": state.pg.as_ref().map(|_| records.log_retention_days),
    })).into_response()
}

async fn admin_list_tenants(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let batches = state.mem_logs.batches.lock().await;
    let mut spent_map: HashMap<Uuid, i64> = HashMap::new();
    let mut last_used_map: HashMap<Uuid, chrono::DateTime<Utc>> = HashMap::new();
    for ev in batches.iter().flatten() {
        *spent_map.entry(ev.tenant_id).or_insert(0) += ev.cost.total_nano_cny;
        let ts = event_timestamp(ev);
        last_used_map
            .entry(ev.tenant_id)
            .and_modify(|cur| {
                if ts > *cur {
                    *cur = ts;
                }
            })
            .or_insert(ts);
    }
    drop(batches);

    let mut tenants: Vec<_> = guard.tenants.values().collect();
    tenants.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
    let items: Vec<Value> = tenants.into_iter()
        .map(|t| {
            let key_count = guard
                .api_keys
                .values()
                .filter(|k| k.tenant_id == t.id && !k.deleted)
                .count();
            let spent = spent_map.get(&t.id).copied().unwrap_or(0);
            json!({
                "id": t.id,
                "username": t.username,
                "email": t.email,
                "role": t.role,
                "balance_nano_cny": t.balance_nano_cny,
                "rate_multiplier_bps": t.rate_multiplier_bps,
                "active": t.active,
                "created_at": t.created_at,
                "last_used_at": last_used_map.get(&t.id),
                "allowed_exclusive_groups": t.allowed_exclusive_groups,
                "restrict_public_groups": t.restrict_public_groups,
                "allowed_public_groups": t.allowed_public_groups,
                "group_multipliers_bps": t.group_multipliers_bps,
                "note": t.note,
                "concurrency_limit": t.concurrency_limit,
                "allow_self_accounts": t.allow_self_accounts,
                "qq_membership_status": crate::qq_rewards::membership_status(&guard, t.id),
                "aff_rate_override_bps": t.aff_rate_override_bps,
                "aff_rate_bps": crate::state::effective_aff_rate(&guard.site_settings, t),
                "key_count": key_count,
                "spent_nano_cny": spent,
            })
        })
        .collect();
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct CreateTenantReq {
    id: Option<Uuid>,
    username: String,
    email: Option<String>,
    password: Option<String>,
    legacy_bcrypt_hash: Option<String>,
    created_at: Option<DateTime<Utc>>,
    role: Option<String>,
    balance_nano_cny: Option<i64>,
    rate_multiplier_bps: Option<u32>,
    #[serde(default)]
    allowed_exclusive_groups: Vec<String>,
    #[serde(default)]
    group_multipliers_bps: BTreeMap<String, u32>,
    note: Option<String>,
    concurrency_limit: Option<u32>,
    allow_self_accounts: Option<bool>,
}

async fn admin_create_tenant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTenantReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let is_import = req.legacy_bcrypt_hash.is_some();
    let password_hash = if let Some(hash) = req.legacy_bcrypt_hash {
        if req.password.is_some() || !crate::state::is_legacy_bcrypt(&hash) {
            return error_to_http_response(
                &CanonicalError::bad_request("导入需要有效的 BCrypt 密码摘要"),
                Protocol::OpenAiChat,
            );
        }
        hash
    } else if let Some(password) = req.password.as_deref().filter(|value| !value.trim().is_empty()) {
        match hash_password(password).await {
            Ok(hash) => hash,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else {
        String::new()
    };
    let role = match req.role.as_deref() {
        Some("admin") => "admin".to_string(),
        _ => "user".to_string(),
    };
    let tid = req.id.unwrap_or_else(Uuid::now_v7);
    let mut rec = TenantRecord {
        id: tid,
        username: req.username,
        email: req.email.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        password_hash,
        session_revision: 0,
        role,
        balance_nano_cny: req.balance_nano_cny.unwrap_or(0),
        balance_alert: Default::default(),
        rate_multiplier_bps: req.rate_multiplier_bps.unwrap_or(10000),
        active: true,
        created_at: req.created_at.unwrap_or_else(Utc::now),
        allowed_exclusive_groups: req.allowed_exclusive_groups,
        restrict_public_groups: false,
        allowed_public_groups: Vec::new(),
        group_multipliers_bps: req.group_multipliers_bps,
        note: req.note,
        concurrency_limit: Some(req.concurrency_limit.unwrap_or(10).max(1)),
        aff_code: generate_aff_code(tid),
        invited_by: None,
        aff_balance_nano_cny: 0,
        aff_total_earned_nano_cny: 0,
        aff_rate_override_bps: None,
        allow_self_accounts: req.allow_self_accounts.unwrap_or(false),
    };
    let mut guard = state.records.write().await;
    let keys = crate::state::group_multiplier_keys(&guard.groups);
    rec.group_multipliers_bps.retain(|key, _| keys.contains(key.as_str()));
    if is_import && (guard.tenants.contains_key(&rec.id) || guard.tenants.values().any(|t| {
        t.username.eq_ignore_ascii_case(&rec.username)
            || t.email.as_deref().zip(rec.email.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    })) {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::BadRequest, 409, "用户标识已存在"),
            Protocol::OpenAiChat,
        );
    }
    guard.tenants.insert(rec.id, rec.clone());
    drop(guard);
    state.persist_site_state().await;
    Json(rec).into_response()
}

#[derive(Deserialize)]
struct UpdateTenantReq {
    #[serde(default, deserialize_with = "parse_affiliate_rate_override")]
    aff_rate_override_bps: Option<Option<u32>>,
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
    role: Option<String>,
    active: Option<bool>,
    rate_multiplier_bps: Option<u32>,
    allowed_exclusive_groups: Option<Vec<String>>,
    restrict_public_groups: Option<bool>,
    allowed_public_groups: Option<Vec<String>>,
    group_multipliers_bps: Option<BTreeMap<String, u32>>,
    note: Option<String>,
    concurrency_limit: Option<u32>,
    allow_self_accounts: Option<bool>,
    created_at: Option<DateTime<Utc>>,
}

fn parse_affiliate_rate_override<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<Option<u32>>, D::Error> {
    let rate = Option::<u32>::deserialize(value)?;
    if rate.is_some_and(|bps| bps > 10_000) {
        return Err(serde::de::Error::custom("专属返佣比例须在 0% 至 100% 之间"));
    }
    Ok(Some(rate))
}

async fn admin_update_tenant(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<UpdateTenantReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let password_hash = if let Some(password) = req.password.as_deref().map(str::trim).filter(|value| value.len() >= 6) {
        match hash_password(password).await {
            Ok(hash) => Some(hash),
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        }
    } else {
        None
    };
    let mut guard = state.records.write().await;
    let group_multipliers = req.group_multipliers_bps.map(|mut multipliers| {
        let keys = crate::state::group_multiplier_keys(&guard.groups);
        multipliers.retain(|key, _| keys.contains(key.as_str()));
        multipliers
    });
    let Some(t) = guard.tenants.get_mut(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该用户"),
            Protocol::OpenAiChat,
        );
    };
    if let Some(created_at) = req.created_at {
        t.created_at = created_at;
    }
    if let Some(u) = req.username {
        let clean = u.trim();
        if !clean.is_empty() {
            t.username = clean.to_string();
        }
    }
    if let Some(e) = req.email {
        let clean = e.trim().to_string();
        t.email = if clean.is_empty() { None } else { Some(clean) };
    }
    if let Some(hash) = password_hash {
        t.password_hash = hash;
        t.session_revision = t.session_revision.saturating_add(1);
    }
    if let Some(r) = req.role {
        t.role = if r == "admin" {
            "admin".to_string()
        } else {
            "user".to_string()
        };
    }
    if let Some(act) = req.active {
        t.active = act;
    }
    if let Some(bps) = req.rate_multiplier_bps {
        t.rate_multiplier_bps = bps;
    }
    if let Some(ex) = req.allowed_exclusive_groups {
        t.allowed_exclusive_groups = ex;
    }
    if let Some(restrict) = req.restrict_public_groups {
        t.restrict_public_groups = restrict;
    }
    if let Some(pub_grps) = req.allowed_public_groups {
        t.allowed_public_groups = pub_grps;
    }
    if let Some(gm) = group_multipliers {
        t.group_multipliers_bps = gm;
    }
    if req.note.is_some() {
        t.note = req.note;
    }
    if let Some(conc) = req.concurrency_limit {
        t.concurrency_limit = if conc == 0 { None } else { Some(conc) };
    }
    if let Some(allow_self) = req.allow_self_accounts {
        t.allow_self_accounts = allow_self;
    }
    if let Some(rate) = req.aff_rate_override_bps {
        t.aff_rate_override_bps = rate;
    }
    let updated = t.clone();
    drop(guard);
    state.persist_site_state().await;
    state.cache.invalidate_all().await;
    Json(updated).into_response()
}

async fn admin_delete_tenant(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(removed) = guard.tenants.remove(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该用户"),
            Protocol::OpenAiChat,
        );
    };
    guard.deleted_tenants.insert(id, removed);
    drop(guard);
    state.cache.invalidate_all().await;
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn admin_restore_tenant(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(t) = guard.deleted_tenants.remove(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到可恢复的用户"),
            Protocol::OpenAiChat,
        );
    };
    guard.tenants.insert(id, t.clone());
    drop(guard);
    state.cache.invalidate_all().await;
    Json(t).into_response()
}

async fn admin_tenant_detail(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let Some(user) = guard.tenants.get(&id).cloned() else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该用户"),
            Protocol::OpenAiChat,
        );
    };
    let keys: Vec<Value> = guard
        .api_keys
        .values()
        .filter(|k| k.tenant_id == id && !k.deleted)
        .map(|k| {
            json!({
                "id": k.id,
                "name": k.name,
                "key_prefix": k.key_prefix,
                "group_slug": k.group_slug,
                "routing_mode": k.routing_mode,
                "spent_nano_cny": k.spent_nano_cny,
                "active": k.active,
            })
        })
        .collect();
    let mut recharge_records: Vec<_> = guard
        .balance_ledger
        .iter()
        .filter(|entry| entry.tenant_id == id)
        .map(crate::state::BalanceLedgerEntry::display_entry)
        .collect();
    recharge_records.reverse();
    drop(guard);

    let batches = state.mem_logs.batches.lock().await;
    let recent_logs: Vec<Value> = batches
        .iter()
        .flatten()
        .rev()
        .filter(|ev| ev.tenant_id == id)
        .take(30)
        .map(summarize_charge_event)
        .collect();
    Json(json!({
        "user": user,
        "keys": keys,
        "recent_logs": recent_logs,
        "recharge_records": recharge_records,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct AdjustBalanceReq {
    delta_nano_cny: i64,
    reason: Option<String>,
    ref_id: Option<String>,
    #[serde(default)]
    compensation: bool,
}

async fn admin_adjust_tenant_balance(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<AdjustBalanceReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    if req.compensation && (req.delta_nano_cny <= 0
        || !req.ref_id.as_deref().is_some_and(|id| id.starts_with("compensation:") && id.len() <= 160)
        || !req.reason.as_deref().is_some_and(|reason| !reason.trim().is_empty()))
    {
        return error_to_http_response(&CanonicalError::bad_request("补偿需要正数金额、说明和唯一编号"), Protocol::OpenAiChat);
    }
    let ref_id = req
        .ref_id
        .unwrap_or_else(|| format!("admin:{}", Uuid::now_v7()));
    let reason = req.reason.unwrap_or_else(|| "admin_adjust".to_string());

    let bal = {
        let mut guard = state.records.write().await;
        if req.compensation
            && let Some(entry) = guard.balance_ledger.iter().find(|entry| entry.ref_id == ref_id)
        {
            if entry.tenant_id != id || entry.delta_nano_cny != req.delta_nano_cny
                || entry.kind != "compensation" || entry.reason != reason
            {
                let error = CanonicalError::new(ErrorKind::BadRequest, 409, "补偿编号已被其他入账记录使用");
                return error_to_http_response(&error, Protocol::OpenAiChat);
            }
            return Json(json!({
                "tenant_id": id, "delta_nano_cny": entry.delta_nano_cny,
                "balance_after_nano_cny": entry.balance_after_nano_cny, "ref_id": ref_id,
            })).into_response();
        }
        let Some(t) = guard.tenants.get_mut(&id) else {
            drop(guard);
            if !req.compensation && let Some(pg) = &state.pg {
                return match pg
                    .admin_adjust_balance(id, req.delta_nano_cny, &ref_id, &reason)
                    .await
                {
                    Ok(res) => {
                        state.cache.invalidate_all().await;
                        Json(res).into_response()
                    }
                    Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
                };
            }
            return error_to_http_response(
                &CanonicalError::bad_request("未找到该用户"),
                Protocol::OpenAiChat,
            );
        };
        t.balance_nano_cny += req.delta_nano_cny;
        t.update_balance_alert(false);
        let bal = t.balance_nano_cny;
        let kind = if req.compensation {
            "compensation".to_string()
        } else if req.delta_nano_cny >= 0 {
            "recharge".to_string()
        } else {
            "refund".to_string()
        };
        guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
            id: Uuid::now_v7(),
            tenant_id: id,
            delta_nano_cny: req.delta_nano_cny,
            balance_after_nano_cny: bal,
            kind,
            reason: reason.clone(),
            ref_id: ref_id.clone(),
            created_at: chrono::Utc::now(),
        });
        bal
    };
    if !req.compensation && let Some(pg) = &state.pg {
        let _ = pg
            .admin_adjust_balance(id, req.delta_nano_cny, &ref_id, &reason)
            .await;
    }
    state.persist_site_state().await;
    state.cache.invalidate_all().await;
    Json(json!({
        "tenant_id": id,
        "delta_nano_cny": req.delta_nano_cny,
        "balance_after_nano_cny": bal,
        "balance_cny": nano_to_cny_string(bal),
        "ref_id": ref_id,
    }))
    .into_response()
}

async fn admin_list_api_keys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let items: Vec<&ApiKeyRecord> = guard.api_keys.values().collect();
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct CreateApiKeyReq {
    tenant_id: Uuid,
    group_id: Uuid,
    group_slug: String,
    name: String,
    quota_nano_cny: Option<i64>,
    concurrency_limit: Option<u32>,
}

async fn admin_create_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateApiKeyReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let raw_key = generate_api_key_hex64();
    let key_hash = hash_secret(&raw_key);
    let key_prefix = format!("{}...{}", &raw_key[..6], &raw_key[raw_key.len() - 4..]);
    let rec = ApiKeyRecord {
        reward_key: false,
        id: Uuid::now_v7(),
        tenant_id: req.tenant_id,
        group_id: req.group_id,
        group_slug: req.group_slug,
        name: req.name,
        key_prefix,
        key_hash: key_hash.clone(),
        quota_nano_cny: req.quota_nano_cny,
        spent_nano_cny: 0,
        concurrency_limit: req.concurrency_limit,
        rpm_limit: None,
        active: true,
        created_at: Some(Utc::now()),
        routing_mode: "fixed_group".to_string(),
        allowed_models: Vec::new(),
        expires_at: None,
        deleted: false,
        raw_key: Some(raw_key.clone()),
        self_account_ids: Vec::new(),
    };
    state
        .records
        .write()
        .await
        .api_keys
        .insert(key_hash, rec.clone());
    state.persist_site_state().await;
    Json(json!({ "raw_key": raw_key, "record": rec })).into_response()
}

async fn admin_list_redeem_codes(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut items: Vec<_> = guard.redeem_codes.values().collect();
    items.sort_unstable_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.code_hash.cmp(&b.code_hash)));
    let items: Vec<_> = items.into_iter().map(|record| {
        let user = record.used_by_tenant_id.and_then(|id| {
            guard.tenants.get(&id).or_else(|| guard.deleted_tenants.get(&id))
        });
        json!({
            "code_hash": record.code_hash,
            "code_prefix": record.code_prefix,
            "amount_nano_cny": record.amount_nano_cny,
            "created_at": record.created_at,
            "used_by_tenant_id": record.used_by_tenant_id,
            "used_by_user": user.map(|user| json!({ "name": &user.username, "email": &user.email })),
            "used_at": record.used_at,
            "destroyed_at": record.destroyed_at,
            "note": record.note,
            "can_copy": record.used_by_tenant_id.is_none()
                && record.destroyed_at.is_none() && record.sealed_code.is_some(),
        })
    }).collect();
    ([(CACHE_CONTROL, "no-store")], Json(json!({ "items": items }))).into_response()
}

#[derive(Deserialize)]
struct RedeemCodeSelection {
    code_hashes: Vec<String>,
}

async fn admin_copy_redeem_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RedeemCodeSelection>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut seen = HashSet::new();
    let codes: Vec<_> = req.code_hashes.iter().filter(|hash| seen.insert(*hash))
        .filter_map(|hash| {
            let record = guard.redeem_codes.get(hash)?;
            if record.used_by_tenant_id.is_some() || record.destroyed_at.is_some() {
                return None;
            }
            crate::redeem_secret::open(record.sealed_code.as_deref()?, hash, &state.admin_token)
        }).collect();
    ([(CACHE_CONTROL, "no-store")], Json(json!({ "codes": codes }))).into_response()
}

async fn admin_destroy_redeem_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RedeemCodeSelection>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let now = Utc::now();
    let mut guard = state.records.write().await;
    let mut destroyed = Vec::new();
    for hash in req.code_hashes {
        if let Some(record) = guard.redeem_codes.get_mut(&hash)
            && record.used_by_tenant_id.is_none()
            && record.destroyed_at.is_none()
        {
            record.destroyed_at = Some(now);
            record.sealed_code = None;
            destroyed.push(hash);
        }
    }
    drop(guard);
    if !destroyed.is_empty() {
        state.persist_site_state().await;
    }
    Json(json!({ "destroyed": destroyed })).into_response()
}

#[derive(Deserialize)]
struct GenerateRedeemReq {
    prefix: Option<String>,
    count: Option<usize>,
    amount_nano_cny: i64,
    note: Option<String>,
}

#[derive(Serialize)]
struct GeneratedCodeDto {
    code: String,
    code_hash: String,
    amount_nano_cny: i64,
}

async fn admin_generate_redeem_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<GenerateRedeemReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let count = req.count.unwrap_or(1).clamp(1, 100);
    let prefix = req.prefix.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("RFR");
    if prefix.len() > 16 || !prefix.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return error_to_http_response(
            &CanonicalError::bad_request("卡密前缀最多 16 个字符，仅支持英文字母、数字和连字符"),
            Protocol::OpenAiChat,
        );
    }
    if req.amount_nano_cny <= 0 {
        return error_to_http_response(&CanonicalError::bad_request("卡密面额必须大于零"), Protocol::OpenAiChat);
    }
    let mut generated = Vec::with_capacity(count);
    let mut records = HashMap::with_capacity(count);
    let created_at = Utc::now();
    let mut guard = state.records.write().await;
    while generated.len() < count {
        let (code, code_hash) = generate_redeem_code(prefix);
        if guard.redeem_codes.contains_key(&code_hash) || records.contains_key(&code_hash) {
            continue;
        }
        let Some(sealed) = crate::redeem_secret::seal(&code, &code_hash, &state.admin_token) else {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Internal, 500, "无法保存卡密，请稍后重试"),
                Protocol::OpenAiChat,
            );
        };
        let code_prefix = format!("{}-{}", prefix.to_ascii_uppercase(), code.split('-').nth_back(4).unwrap_or_default());
        records.insert(
            code_hash.clone(),
            RedeemCodeRecord {
                code_prefix,
                code_hash: code_hash.clone(),
                amount_nano_cny: req.amount_nano_cny,
                used_by_tenant_id: None,
                used_at: None,
                note: req.note.clone(),
                created_at: Some(created_at),
                destroyed_at: None,
                sealed_code: Some(sealed),
            },
        );
        generated.push(GeneratedCodeDto {
            code,
            code_hash,
            amount_nano_cny: req.amount_nano_cny,
        });
    }
    guard.redeem_codes.extend(records);
    drop(guard);
    state.persist_site_state().await;
    ([(CACHE_CONTROL, "no-store")], Json(json!({ "codes": generated }))).into_response()
}

async fn admin_list_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LogQuery>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let batches = state.mem_logs.batches.lock().await;
    let items: Vec<Value> = batches
        .iter()
        .flatten()
        .rev()
        .skip(q.offset.unwrap_or(0))
        .take(q.limit.unwrap_or(100))
        .map(summarize_charge_event)
        .collect();
    Json(json!({ "items": items })).into_response()
}

async fn admin_get_settings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let probe_status = state.upstream_probe_status.read().await.clone();
    let has_pg = state.pg.is_some();
    let has_redis = state.redis.is_some();
    let site_view = AdminSiteSettingsView::from(&guard.site_settings);
    let mut notification_admins: Vec<_> = guard.tenants.values()
        .filter_map(|tenant| Some((tenant.id, tenant.username.as_str(), tenant.admin_notification_email()?)))
        .collect();
    notification_admins.sort_unstable_by_key(|(id, name, _)| (*name, *id));
    let notification_admins: Vec<_> = notification_admins.into_iter()
        .map(|(id, username, email)| json!({"id": id, "username": username, "email": email}))
        .collect();
    let mut channel_cache_users: Vec<_> = guard.tenants.values()
        .chain(guard.deleted_tenants.values().filter(|tenant| {
            guard.site_settings.channel_cache_excluded_user_ids.contains(&tenant.id)
                && !guard.tenants.contains_key(&tenant.id)
        }))
        .collect();
    channel_cache_users.sort_unstable_by_key(|tenant| (tenant.username.as_str(), tenant.id));
    let channel_cache_users: Vec<_> = channel_cache_users.into_iter()
        .map(|tenant| json!({"id": tenant.id, "username": tenant.username, "email": tenant.email}))
        .collect();
    let log_retention_days = guard.log_retention_days;
    drop(guard);
    let pg_connected = if let Some(ref pg) = state.pg {
        pg.ping().await.is_ok()
    } else {
        false
    };
    let redis_connected = if let Some(ref redis) = state.redis {
        redis.ping().await.is_ok()
    } else {
        false
    };
    Json(json!({
        "log_retention_days": log_retention_days,
        "has_pg": has_pg,
        "has_redis": has_redis,
        "pg_connected": pg_connected,
        "redis_connected": redis_connected,
        "storage_mode": if has_pg { "postgres" } else { "memory" },
        "node_name": state.node_name,
        "version": crate::APP_VERSION,
        "repo_url": crate::REPO_URL,
        "has_mihomo": state.mihomo.is_some(),
        "site": site_view,
        "notification_admins": notification_admins,
        "channel_cache_users": channel_cache_users,
        "upstream_probe_status": probe_status,
    }))
    .into_response()
}

fn spawn_recharge_email_notification(
    site: crate::state::SiteSettings,
    to_email: String,
    username: String,
    delta_nano_cny: i64,
    balance_after_nano_cny: i64,
    method: &str,
    order_no: String,
) {
    if site.smtp.host.trim().is_empty() || !to_email.contains('@') || delta_nano_cny <= 0 {
        return;
    }
    let amount = nano_to_cny_string(delta_nano_cny);
    let balance = nano_to_cny_string(balance_after_nano_cny);
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let vars = [
        ("site_name", site.site_name.as_str()),
        ("username", username.as_str()),
        ("amount", amount.as_str()),
        ("balance", balance.as_str()),
        ("method", method),
        ("order_no", order_no.as_str()),
        ("time", now_str.as_str()),
        ("contact_text", site.contact_text.as_str()),
    ];
    let (subject, html_body) = crate::smtp::render_configured_email(&site.smtp, "recharge_success", None, &vars);
    tokio::spawn(async move {
        let _ = crate::smtp::send_smtp_html_email(&site.smtp, &to_email, &subject, &html_body).await;
    });
}

#[derive(Deserialize)]
struct SmtpUpdateReq {
    host: Option<String>,
    port: Option<u16>,
    username: Option<String>,
    password: Option<String>,
    from_name: Option<String>,
    from_email: Option<String>,
    tls_mode: Option<String>,
    verify_email_subject: Option<String>,
    verify_email_html_template: Option<String>,
    email_templates: Option<BTreeMap<String, EmailTemplateConfig>>,
}

#[derive(Deserialize)]
struct PaymentUpdateReq {
    enabled: Option<bool>,
    alipay_enabled: Option<bool>,
    alipay_app_id: Option<String>,
    alipay_private_key: Option<String>,
    alipay_public_key: Option<String>,
    alipay_notify_url: Option<String>,
    alipay_min_amount_cny: Option<f64>,
    alipay_max_amount_cny: Option<f64>,
    alipay_sandbox: Option<bool>,
    max_pending_orders: Option<u32>,
    load_balance_strategy: Option<String>,
    cancel_rate_limit_enabled: Option<bool>,
    cancel_rate_limit_window_value: Option<u32>,
    cancel_rate_limit_window_unit: Option<String>,
    cancel_rate_limit_max_count: Option<u32>,
    alipay_force_qr: Option<bool>,
    alipay_mobile_f2f_deeplink: Option<bool>,
    enabled_provider_types: Option<Vec<String>>,
    help_image_data_url: Option<String>,
    help_text: Option<String>,
    redeem_purchase_url: Option<String>,
    providers: Option<Vec<PaymentProviderInstance>>,
}

#[derive(Deserialize)]
struct UpdateGeneralSettingsReq {
    rewards: Option<crate::rewards::RewardSettings>,
    site_name: Option<String>,
    site_title: Option<String>,
    site_subtitle: Option<String>,
    site_logo_data_url: Option<String>,
    contact_text: Option<String>,
    status_page_url: Option<String>,
    primary_api_url: Option<String>,
    extra_endpoints: Option<Vec<ApiEndpointConfig>>,
    aff_enabled: Option<bool>,
    aff_rate_bps: Option<u32>,
    aff_max_per_user_nano_cny: Option<i64>,
    registration_enabled: Option<bool>,
    email_verify_enabled: Option<bool>,
    email_whitelist_enabled: Option<bool>,
    email_allowed_domains: Option<Vec<String>>,
    email_alias_dedup_enabled: Option<bool>,
    default_user_balance_nano_cny: Option<i64>,
    default_user_concurrency_limit: Option<u32>,
    default_user_rpm_limit: Option<u32>,
    smtp: Option<SmtpUpdateReq>,
    payment: Option<PaymentUpdateReq>,
    panel_rate_limit: Option<PanelRateLimitSettings>,
    rectifier: Option<RectifierSettings>,
    risk_control: Option<RiskControlSettings>,
    upstream_rate_probe: Option<UpstreamRateProbeSettings>,
    channel_balance_alert: Option<crate::state::ChannelBalanceAlertSettings>,
    notification_admin_ids: Option<BTreeSet<Uuid>>,
    channel_cache_min_hit_pct: Option<u8>,
    channel_cache_excluded_user_ids: Option<BTreeSet<Uuid>>,
    openai_codex_client_version: Option<String>,
    openai_codex_version_auto_sync_enabled: Option<bool>,
}

async fn admin_delete_payment_provider(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    {
        let mut records = state.records.write().await;
        let payment = &mut records.site_settings.payment;
        let remove_legacy_copy = payment.providers.iter().any(|provider| {
            provider.id == id && provider.provider_type == "alipay"
                && provider.app_id == payment.alipay_app_id
        });
        payment.providers.retain(|provider| provider.id != id);
        if remove_legacy_copy {
            if let Some(next) = payment.providers.iter().find(|provider| provider.provider_type == "alipay") {
                payment.alipay_app_id = next.app_id.clone();
                payment.alipay_private_key = next.private_key.clone();
                payment.alipay_public_key = next.public_key.clone();
                payment.alipay_sandbox = next.sandbox;
            } else {
                payment.alipay_app_id.clear();
                payment.alipay_private_key.clear();
                payment.alipay_public_key.clear();
            }
        }
        let active_alipay = payment.enabled_provider_types.iter().any(|provider| provider == "alipay")
            && payment.providers.iter().any(|provider| provider.enabled && provider.provider_type == "alipay");
        payment.alipay_enabled = payment.enabled && (active_alipay || !payment.alipay_app_id.is_empty());
    }
    state.persist_site_state().await;
    Json(json!({ "ok": true })).into_response()
}

fn valid_optional_public_url(value: &str) -> bool {
    let link = value.trim();
    link.is_empty() || (link.len() <= 2048 && reqwest::Url::parse(link).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.host().is_some()
            && url.username().is_empty() && url.password().is_none()
    }))
}

async fn admin_set_general_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut req): Json<UpdateGeneralSettingsReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    if let Some(rewards) = &mut req.rewards {
        rewards.normalize();
        if let Err(error) = rewards.validate(&state) {
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
    }
    if req.site_title.as_deref().is_some_and(|title| title.trim().chars().count() > 120 || title.chars().any(char::is_control)) {
        return error_to_http_response(&CanonicalError::bad_request("站点标题最多 120 个字符，请使用单行文本"), Protocol::OpenAiChat);
    }
    if req.channel_cache_min_hit_pct.is_some_and(|pct| pct > 100) {
        return error_to_http_response(&CanonicalError::bad_request("缓存率门槛需在 0% 到 100% 之间"), Protocol::OpenAiChat);
    }
    if let Some(alert) = &req.channel_balance_alert
        && (!(NANO_PER_CNY / 100..=100_000 * NANO_PER_CNY).contains(&alert.threshold_nano_cny)
            || !(0.01..=100.0).contains(&alert.usd_to_cny))
    {
        return error_to_http_response(
            &CanonicalError::bad_request("渠道余额提醒金额须在 ¥0.01 至 ¥100,000 之间，美元折算汇率须在 0.01 至 100 之间"),
            Protocol::OpenAiChat,
        );
    }
    if req.status_page_url.as_deref().is_some_and(|url| !valid_optional_public_url(url)) {
        return error_to_http_response(&CanonicalError::bad_request("备用公告链接须为有效的 HTTP 或 HTTPS 地址"), Protocol::OpenAiChat);
    }
    if req.payment.as_ref().and_then(|payment| payment.redeem_purchase_url.as_deref())
        .is_some_and(|url| !valid_optional_public_url(url))
    {
        return error_to_http_response(&CanonicalError::bad_request("请输入有效的 HTTP 或 HTTPS 卡密购买链接"), Protocol::OpenAiChat);
    }
    let updated = {
        let mut guard = state.records.write().await;
        if req.notification_admin_ids.as_ref().is_some_and(|ids| ids.iter().any(|id| {
            guard.tenants.get(id).and_then(TenantRecord::admin_notification_email).is_none()
        })) {
            return error_to_http_response(
                &CanonicalError::bad_request("提醒收件人须为已启用且绑定有效邮箱的管理员"),
                Protocol::OpenAiChat,
            );
        }
        if req.channel_cache_excluded_user_ids.as_ref().is_some_and(|ids| ids.iter().any(|id| {
            !guard.tenants.contains_key(id) && !guard.site_settings.channel_cache_excluded_user_ids.contains(id)
        })) {
            return error_to_http_response(&CanonicalError::bad_request("请选择已有用户"), Protocol::OpenAiChat);
        }
        let s = &mut guard.site_settings;
        if let Some(pct) = req.channel_cache_min_hit_pct {
            s.channel_cache_min_hit_pct = pct;
        }
        if let Some(ids) = req.channel_cache_excluded_user_ids {
            s.channel_cache_excluded_user_ids = ids;
        }
        if let Some(v) = req.site_name {
            let clean = v.trim().to_string();
            if !clean.is_empty() {
                s.site_name = clean;
            }
        }
        if let Some(v) = req.site_subtitle {
            s.site_subtitle = v.trim().to_string();
        }
        if let Some(title) = req.site_title {
            s.site_title = title.trim().to_string();
        }
        if let Some(v) = req.site_logo_data_url {
            s.site_logo_data_url = v;
        }
        if let Some(v) = req.contact_text {
            s.contact_text = v.trim().to_string();
        }
        if let Some(v) = req.status_page_url {
            s.status_page_url = v.trim().to_string();
        }
        if let Some(v) = req.primary_api_url {
            s.primary_api_url = v.trim().trim_end_matches('/').to_string();
        }
        if let Some(eps) = req.extra_endpoints {
            s.extra_endpoints = eps
                .into_iter()
                .filter(|e| !e.url.trim().is_empty())
                .map(|mut e| {
                    if e.id.trim().is_empty() {
                        e.id = Uuid::now_v7().to_string();
                    }
                    e.name = e.name.trim().to_string();
                    e.description = e.description.trim().to_string();
                    e.url = e.url.trim().trim_end_matches('/').to_string();
                    e
                })
                .collect();
        }
        if let Some(en) = req.aff_enabled {
            s.aff_enabled = en;
        }
        if let Some(rewards) = req.rewards {
            s.rewards = rewards;
        }
        if let Some(rate) = req.aff_rate_bps {
            s.aff_rate_bps = rate.min(10_000);
        }
        if let Some(cap) = req.aff_max_per_user_nano_cny {
            s.aff_max_per_user_nano_cny = cap.max(0);
        }
        if let Some(v) = req.registration_enabled {
            s.registration_enabled = v;
        }
        if let Some(v) = req.email_verify_enabled {
            s.email_verify_enabled = v;
        }
        if let Some(v) = req.email_whitelist_enabled {
            s.email_whitelist_enabled = v;
        }
        if let Some(domains) = req.email_allowed_domains {
            s.email_allowed_domains = domains
                .into_iter()
                .map(|d| d.trim().trim_start_matches('@').to_ascii_lowercase())
                .filter(|d| !d.is_empty())
                .collect();
        }
        if let Some(v) = req.email_alias_dedup_enabled {
            s.email_alias_dedup_enabled = v;
        }
        if let Some(v) = req.default_user_balance_nano_cny {
            s.default_user_balance_nano_cny = v.max(0);
        }
        if let Some(v) = req.default_user_concurrency_limit {
            s.default_user_concurrency_limit = v.clamp(1, 10_000);
        }
        if let Some(v) = req.default_user_rpm_limit {
            s.default_user_rpm_limit = v;
        }
        if let Some(smtp) = req.smtp {
            if let Some(v) = smtp.host {
                s.smtp.host = v.trim().to_string();
            }
            if let Some(v) = smtp.port {
                s.smtp.port = v.max(1);
            }
            if let Some(v) = smtp.username {
                s.smtp.username = v.trim().to_string();
            }
            if let Some(v) = smtp.password
                && !v.trim().is_empty()
            {
                s.smtp.password = v;
            }
            if let Some(v) = smtp.from_name {
                s.smtp.from_name = v.trim().to_string();
            }
            if let Some(v) = smtp.from_email {
                s.smtp.from_email = v.trim().to_string();
            }
            if let Some(v) = smtp.tls_mode {
                s.smtp.tls_mode = match v.trim().to_ascii_lowercase().as_str() {
                    "starttls" => "starttls".to_string(),
                    "none" => "none".to_string(),
                    _ => "implicit_tls".to_string(),
                };
            }
            if let Some(v) = smtp.verify_email_subject {
                s.smtp.verify_email_subject = v.trim().to_string();
            }
            if let Some(v) = smtp.verify_email_html_template {
                s.smtp.verify_email_html_template = if v.trim().is_empty() {
                    crate::smtp::default_verify_email_html_template()
                } else {
                    v
                };
            }
            if let Some(tpls) = smtp.email_templates {
                let defaults = crate::smtp::default_email_templates();
                for (key, mut cfg) in tpls {
                    if cfg.html.trim().is_empty()
                        && let Some(def) = defaults.get(&key)
                    {
                        cfg.html = def.html.clone();
                    }
                    if cfg.subject.trim().is_empty()
                        && let Some(def) = defaults.get(&key)
                    {
                        cfg.subject = def.subject.clone();
                    }
                    s.smtp.email_templates.insert(key, cfg);
                }
            }
            if let Some(reg) = s.smtp.email_templates.get("register_verify") {
                if !reg.subject.trim().is_empty() {
                    s.smtp.verify_email_subject = reg.subject.clone();
                }
                if !reg.html.trim().is_empty() {
                    s.smtp.verify_email_html_template = reg.html.clone();
                }
            }
        }
        if let Some(pay) = req.payment {
            if let Some(link) = pay.redeem_purchase_url {
                s.payment.redeem_purchase_url = link.trim().to_string();
            }
            if let Some(v) = pay.enabled {
                s.payment.enabled = v;
            }
            if let Some(v) = pay.alipay_enabled {
                s.payment.alipay_enabled = v;
                if v {
                    s.payment.enabled = true;
                }
            }
            if let Some(v) = pay.alipay_app_id {
                s.payment.alipay_app_id = v.trim().to_string();
            }
            if let Some(v) = pay.alipay_private_key
                && !v.trim().is_empty()
            {
                s.payment.alipay_private_key = v.trim().to_string();
            }
            if let Some(v) = pay.alipay_public_key {
                s.payment.alipay_public_key = v.trim().to_string();
            }
            if let Some(v) = pay.alipay_notify_url {
                s.payment.alipay_notify_url = v.trim().to_string();
            }
            if let Some(v) = pay.alipay_min_amount_cny {
                s.payment.alipay_min_amount_cny = v.clamp(0.01, 100_000.0);
            }
            if let Some(v) = pay.alipay_max_amount_cny {
                s.payment.alipay_max_amount_cny = v.clamp(1.0, 1_000_000.0);
            }
            if let Some(v) = pay.alipay_sandbox {
                s.payment.alipay_sandbox = v;
            }
            if let Some(v) = pay.max_pending_orders {
                s.payment.max_pending_orders = v.clamp(1, 50);
            }
            if let Some(v) = pay.load_balance_strategy {
                s.payment.load_balance_strategy = if v == "weight" {
                    "weight".to_string()
                } else {
                    "round_robin".to_string()
                };
            }
            if let Some(v) = pay.cancel_rate_limit_enabled {
                s.payment.cancel_rate_limit_enabled = v;
            }
            if let Some(v) = pay.cancel_rate_limit_window_value {
                s.payment.cancel_rate_limit_window_value = v.clamp(1, 365);
            }
            if let Some(v) = pay.cancel_rate_limit_window_unit {
                s.payment.cancel_rate_limit_window_unit = match v.as_str() {
                    "minute" | "day" => v,
                    _ => "hour".to_string(),
                };
            }
            if let Some(v) = pay.cancel_rate_limit_max_count {
                s.payment.cancel_rate_limit_max_count = v.clamp(1, 1000);
            }
            if let Some(v) = pay.alipay_force_qr {
                s.payment.alipay_force_qr = v;
            }
            if let Some(v) = pay.alipay_mobile_f2f_deeplink {
                s.payment.alipay_mobile_f2f_deeplink = v;
            }
            if let Some(v) = pay.enabled_provider_types {
                s.payment.enabled_provider_types = v
                    .into_iter()
                    .map(|x| x.trim().to_ascii_lowercase())
                    .filter(|x| !x.is_empty())
                    .collect();
            }
            if let Some(v) = pay.help_image_data_url {
                s.payment.help_image_data_url = v;
            }
            if let Some(v) = pay.help_text {
                s.payment.help_text = v.trim().to_string();
            }
            if let Some(incoming) = pay.providers {
                let prev = std::mem::take(&mut s.payment.providers);
                let mut next = Vec::with_capacity(incoming.len());
                for mut p in incoming {
                    if p.id.trim().is_empty() {
                        p.id = Uuid::now_v7().to_string();
                    }
                    p.name = p.name.trim().to_string();
                    p.provider_type = p.provider_type.trim().to_ascii_lowercase();
                    p.app_id = p.app_id.trim().to_string();
                    p.public_key = p.public_key.trim().to_string();
                    p.endpoint_url = p.endpoint_url.trim().trim_end_matches('/').to_string();
                    p.merchant_id = p.merchant_id.trim().to_string();
                    p.weight = p.weight.clamp(1, 10_000);
                    if let Some(old) = prev.iter().find(|o| o.id == p.id) {
                        if p.private_key.trim().is_empty() {
                            p.private_key = old.private_key.clone();
                        }
                        if p.merchant_key.trim().is_empty() {
                            p.merchant_key = old.merchant_key.clone();
                        }
                    }
                    p.private_key_set = !p.private_key.trim().is_empty();
                    p.merchant_key_set = !p.merchant_key.trim().is_empty();
                    next.push(p);
                }
                s.payment.providers = next;
            }
            let alipay_provider_active = s
                .payment
                .providers
                .iter()
                .any(|p| p.enabled && p.provider_type == "alipay")
                && s.payment.enabled_provider_types.iter().any(|t| t == "alipay");
            s.payment.alipay_enabled = s.payment.enabled && (alipay_provider_active || !s.payment.alipay_app_id.trim().is_empty());
        }
        if let Some(mut rl) = req.panel_rate_limit {
            rl.user_rpm = rl.user_rpm.min(100_000);
            rl.heavy_rpm = rl.heavy_rpm.min(100_000);
            rl.public_ip_rpm = rl.public_ip_rpm.min(100_000);
            s.panel_rate_limit = rl;
        }
        if let Some(mut rect) = req.rectifier {
            rect.custom_signature_patterns = rect
                .custom_signature_patterns
                .into_iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            s.rectifier = rect;
        }
        if let Some(mut rc) = req.risk_control {
            rc.cyber_session_block_ttl_secs = rc.cyber_session_block_ttl_secs.clamp(30, 86_400);
            rc.cyber_keywords = rc
                .cyber_keywords
                .into_iter()
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect();
            s.risk_control = rc;
        }
        if let Some(mut probe) = req.upstream_rate_probe {
            probe.interval_minutes = probe.interval_minutes.clamp(5, 1440);
            probe.max_auto_multiplier = probe.max_auto_multiplier.clamp(0.001, 100.0);
            s.upstream_rate_probe = probe;
        }
        if let Some(ver) = req.openai_codex_client_version {
            let trimmed = ver.trim().to_string();
            if trimmed.is_empty() {
                s.openai_codex_client_version.clear();
            } else {
                let Some(norm) = normalize_codex_client_version(&trimmed) else {
                    return error_to_http_response(
                        &CanonicalError::bad_request(
                            "Codex 客户端版本号格式无效（示例：0.175.0）",
                        ),
                        Protocol::OpenAiChat,
                    );
                };
                if compare_codex_versions(&norm, CODEX_UPSTREAM_MIN_VERSION)
                    == std::cmp::Ordering::Less
                {
                    return error_to_http_response(
                        &CanonicalError::bad_request(format!(
                            "Codex 客户端版本号不能低于最低要求 {CODEX_UPSTREAM_MIN_VERSION}"
                        )),
                        Protocol::OpenAiChat,
                    );
                }
                s.openai_codex_client_version = norm;
            }
        }
        if let Some(auto_sync) = req.openai_codex_version_auto_sync_enabled {
            s.openai_codex_version_auto_sync_enabled = auto_sync;
        }
        crate::state::sync_runtime_codex_version(s);
        if let Some(ids) = req.notification_admin_ids {
            s.notification_admin_ids = ids;
        }
        if let Some(alert) = req.channel_balance_alert
            && guard.site_settings.channel_balance_alert != alert
        {
            for account in guard.accounts.values_mut() {
                alert.observe(account);
            }
            guard.site_settings.channel_balance_alert = alert;
        }
        AdminSiteSettingsView::from(&guard.site_settings)
    };
    state.persist_site_state().await;
    Json(json!({ "site": updated })).into_response()
}

async fn admin_sync_codex_version(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    match crate::background::sync_openai_codex_client_version_once(&state, true).await {
        Ok(result) => {
            let site = {
                let guard = state.records.read().await;
                AdminSiteSettingsView::from(&guard.site_settings)
            };
            Json(json!({ "result": result, "site": site })).into_response()
        }
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

#[derive(Deserialize)]
struct EmailPreviewReq {
    template_key: Option<String>,
    subject_override: Option<String>,
    html_override: Option<String>,
    site_name: Option<String>,
    contact_text: Option<String>,
}

async fn admin_preview_smtp_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EmailPreviewReq>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let settings = &state.records.read().await.site_settings;
    let (subject, html) = render_sample_email(&settings.smtp, &settings.site_name, &settings.contact_text, &req);
    Json(json!({"subject": subject, "html": html})).into_response()
}

#[derive(Deserialize)]
struct TestEmailReq {
    to_email: String,
    smtp: Option<SmtpUpdateReq>,
    #[serde(flatten)]
    preview: EmailPreviewReq,
}

async fn admin_test_smtp_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<TestEmailReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let (site_name, contact_text, mut smtp_cfg) = {
        let guard = state.records.read().await;
        (
            guard.site_settings.site_name.clone(),
            guard.site_settings.contact_text.clone(),
            guard.site_settings.smtp.clone(),
        )
    };
    if let Some(ov) = req.smtp {
        if let Some(v) = ov.host {
            smtp_cfg.host = v.trim().to_string();
        }
        if let Some(v) = ov.port {
            smtp_cfg.port = v.max(1);
        }
        if let Some(v) = ov.username {
            smtp_cfg.username = v.trim().to_string();
        }
        if let Some(v) = ov.password
            && !v.trim().is_empty()
        {
            smtp_cfg.password = v;
        }
        if let Some(v) = ov.from_name {
            smtp_cfg.from_name = v.trim().to_string();
        }
        if let Some(v) = ov.from_email {
            smtp_cfg.from_email = v.trim().to_string();
        }
        if let Some(v) = ov.tls_mode {
            smtp_cfg.tls_mode = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = ov.verify_email_subject {
            smtp_cfg.verify_email_subject = v;
        }
        if let Some(v) = ov.verify_email_html_template
            && !v.trim().is_empty()
        {
            smtp_cfg.verify_email_html_template = v;
        }
        if let Some(tpls) = ov.email_templates {
            for (k, v) in tpls {
                smtp_cfg.email_templates.insert(k, v);
            }
        }
    }

    let (subject, html_body) = render_sample_email(&smtp_cfg, &site_name, &contact_text, &req.preview);
    let subject = format!("[测试邮件] {subject}");

    match crate::smtp::send_smtp_html_email(&smtp_cfg, &req.to_email, &subject, &html_body).await {
        Ok(()) => Json(json!({ "ok": true, "message": "测试邮件已成功发送" })).into_response(),
        Err(e) => error_to_http_response(&CanonicalError::bad_request(e), Protocol::OpenAiChat),
    }
}

fn render_sample_email(
    smtp_cfg: &crate::state::SmtpSettings,
    site_name: &str,
    contact_text: &str,
    req: &EmailPreviewReq,
) -> (String, String) {
    let tpl_key = req
        .template_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("register_verify");
    let site_name = req.site_name.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(site_name);
    let contact_text = req.contact_text.as_deref().unwrap_or(contact_text);
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let (balance, threshold) = match tpl_key {
        crate::smtp::LOW_BALANCE_TEMPLATE => ("4.37", "5.00"),
        crate::smtp::CHANNEL_LOW_BALANCE_TEMPLATE => ("8.42", "10.00"),
        _ => ("188.50", "5.00"),
    };
    let vars = [
        ("site_name", site_name),
        ("code", "884210"),
        ("expires_minutes", "15"),
        ("username", "示例用户"),
        ("amount", "100.00"),
        ("balance", balance),
        ("threshold", threshold),
        ("channel_name", "示例渠道"),
        ("method", "支付宝扫码"),
        ("order_no", "PAY202612080001"),
        ("ip", "203.0.113.88"),
        ("time", now_str.as_str()),
        ("contact_text", contact_text),
    ];
    crate::smtp::render_configured_email(smtp_cfg, tpl_key, Some((req.subject_override.as_deref(), req.html_override.as_deref())), &vars)
}


async fn admin_list_risk_blocks(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let items = state.list_cyber_blocks().await;
    Json(json!({ "items": items })).into_response()
}

async fn admin_unblock_risk_session(
    State(state): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let removed = state.unblock_cyber_session(&key).await;
    Json(json!({ "ok": true, "removed": removed })).into_response()
}

async fn admin_clear_risk_blocks(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let cleared = state.clear_cyber_blocks().await;
    Json(json!({ "ok": true, "cleared": cleared })).into_response()
}

fn normalize_upstream_root(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    trimmed
        .strip_suffix("/v1")
        .or_else(|| trimmed.strip_suffix("/V1"))
        .unwrap_or(trimmed)
        .trim_end_matches('/')
        .to_string()
}

fn extract_upstream_multiplier_from_json(val: &Value) -> Option<f64> {
    let candidates = [
        val.get("effective_rate_multiplier"),
        val.get("resolved_rate_multiplier"),
        val.get("group_rate_multiplier"),
        val.pointer("/data/effective_rate_multiplier"),
        val.pointer("/data/resolved_rate_multiplier"),
        val.pointer("/data/group_rate_multiplier"),
        val.get("rate_multiplier"),
        val.get("billing_rate_multiplier"),
        val.get("multiplier"),
        val.get("group_ratio"),
        val.pointer("/data/rate_multiplier"),
        val.pointer("/data/billing_rate_multiplier"),
        val.pointer("/data/multiplier"),
        val.pointer("/data/group_ratio"),
        val.pointer("/data/rate"),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(n) = c.as_f64()
            && n > 0.0
            && n.is_finite()
        {
            return Some(n);
        }
        if let Some(s) = c.as_str()
            && let Ok(n) = s.trim().parse::<f64>()
            && n > 0.0
            && n.is_finite()
        {
            return Some(n);
        }
    }
    None
}

/// Syncs cost multipliers for enabled accounts using the Sub2API balance protocol.
pub async fn probe_all_upstream_rates(state: &AppState) -> UpstreamProbeRuntimeStatus {
    let (probe_cfg, account_list) = {
        let guard = state.records.read().await;
        (
            guard.site_settings.upstream_rate_probe.clone(),
            guard
                .accounts
                .values()
                .filter(|account| {
                    account.enabled
                        && account.platform != "image"
                        && account.balance_probe.as_ref().is_some_and(|probe| {
                            probe.follow_upstream_multiplier
                                && matches!(probe.template.as_deref(), Some("sub2api" | "linksyncx"))
                        })
                })
                .cloned()
                .collect::<Vec<_>>(),
        )
    };

    let mut results = Vec::new();
    let mut synced_count = 0usize;
    let mut probed_count = 0usize;

    for acc in account_list {
        let Some(cred) = state.creds.get(&acc.id).await else {
            continue;
        };
        let AccountCredential::ApiKey { key, .. } = cred else {
            continue;
        };
        probed_count += 1;
        let root = normalize_upstream_root(&acc.runtime.endpoint.base_url);
        if root.is_empty() {
            results.push(UpstreamProbeAccountResult {
                account_id: acc.id,
                account_name: acc.name,
                status: "unsupported".to_string(),
                previous_bps: acc.cost_multiplier_bps,
                synced_bps: None,
                message: "缺少上游 Base URL".to_string(),
            });
            continue;
        }
        let Ok(client) = acc.upstream_runtime().client(&state.clients).await else {
            results.push(UpstreamProbeAccountResult {
                account_id: acc.id,
                account_name: acc.name,
                status: "failed".to_string(),
                previous_bps: acc.cost_multiplier_bps,
                synced_bps: None,
                message: "代理客户端初始化失败".to_string(),
            });
            continue;
        };

        let url = format!("{root}/v1/sub2api/billing");
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json")
            .header("User-Agent", refract_upstream::profile::current_codex_user_agent())
            .timeout(std::time::Duration::from_secs(8))
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(json_val) = r.json::<Value>().await {
                    if let Some(mul) = extract_upstream_multiplier_from_json(&json_val) {
                        if mul > probe_cfg.max_auto_multiplier {
                            results.push(UpstreamProbeAccountResult {
                                account_id: acc.id,
                                account_name: acc.name,
                                status: "failed".to_string(),
                                previous_bps: acc.cost_multiplier_bps,
                                synced_bps: None,
                                message: format!(
                                    "上游声明倍率 {mul}x 超出安全上限 {}x，已跳过写入",
                                    probe_cfg.max_auto_multiplier
                                ),
                            });
                        } else {
                            let new_bps = (mul * 10_000.0).round().clamp(1.0, 1_000_000.0) as u32;
                            {
                                let mut guard = state.records.write().await;
                                if let Some(rec) = guard.accounts.get_mut(&acc.id) {
                                    rec.cost_multiplier_bps = new_bps;
                                }
                            }
                            synced_count += 1;
                            results.push(UpstreamProbeAccountResult {
                                account_id: acc.id,
                                account_name: acc.name,
                                status: "synced".to_string(),
                                previous_bps: acc.cost_multiplier_bps,
                                synced_bps: Some(new_bps),
                                message: format!("已同步上游声明倍率 {mul:.4}x"),
                            });
                        }
                    } else {
                        results.push(UpstreamProbeAccountResult {
                            account_id: acc.id,
                            account_name: acc.name,
                            status: "ok".to_string(),
                            previous_bps: acc.cost_multiplier_bps,
                            synced_bps: None,
                            message: "接口连通，未声明显式倍率字段，沿用当前成本倍率".to_string(),
                        });
                    }
                } else {
                    results.push(UpstreamProbeAccountResult {
                        account_id: acc.id,
                        account_name: acc.name,
                        status: "unsupported".to_string(),
                        previous_bps: acc.cost_multiplier_bps,
                        synced_bps: None,
                        message: "上游响应非 JSON 格式".to_string(),
                    });
                }
            }
            Ok(r) => {
                results.push(UpstreamProbeAccountResult {
                    account_id: acc.id,
                    account_name: acc.name,
                    status: "unsupported".to_string(),
                    previous_bps: acc.cost_multiplier_bps,
                    synced_bps: None,
                    message: format!("上游未开放 /v1/sub2api/billing (HTTP {})", r.status().as_u16()),
                });
            }
            Err(e) => {
                results.push(UpstreamProbeAccountResult {
                    account_id: acc.id,
                    account_name: acc.name,
                    status: "failed".to_string(),
                    previous_bps: acc.cost_multiplier_bps,
                    synced_bps: None,
                    message: format!("探测请求失败: {e}"),
                });
            }
        }
    }

    let snapshot = UpstreamProbeRuntimeStatus {
        last_run_at: Some(Utc::now()),
        probed_count,
        synced_count,
        results,
    };
    *state.upstream_probe_status.write().await = snapshot.clone();
    snapshot
}

async fn admin_get_upstream_probe_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let status = state.upstream_probe_status.read().await.clone();
    Json(status).into_response()
}

async fn admin_trigger_upstream_rate_probe(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let status = probe_all_upstream_rates(&state).await;
    Json(status).into_response()
}

async fn public_list_announcements(State(state): State<AppState>) -> Response {
    let now = Utc::now();
    let guard = state.records.read().await;
    let mut items: Vec<AnnouncementRecord> = guard
        .announcements
        .iter()
        .filter(|a| {
            a.status == "published"
                && a.starts_at.is_none_or(|s| now >= s)
                && a.ends_at.is_none_or(|e| now <= e)
        })
        .cloned()
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
    Json(json!({ "items": items })).into_response()
}

async fn admin_list_announcements(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let mut items = guard.announcements.clone();
    items.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
    Json(json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct UpsertAnnouncementReq {
    id: Option<String>,
    title: String,
    content_markdown: String,
    status: String,
    notify_mode: String,
    starts_at: Option<DateTime<Utc>>,
    ends_at: Option<DateTime<Utc>>,
}

async fn admin_upsert_announcement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertAnnouncementReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let title = req.title.trim().to_string();
    if title.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("公告标题不能为空"),
            Protocol::OpenAiChat,
        );
    }
    let status = match req.status.as_str() {
        "published" | "archived" => req.status,
        _ => "draft".to_string(),
    };
    let notify_mode = if req.notify_mode == "popup" {
        "popup".to_string()
    } else {
        "silent".to_string()
    };
    let now = Utc::now();
    let saved = {
        let mut guard = state.records.write().await;
        let id = req.id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| Uuid::now_v7().to_string());
        if let Some(ex) = guard.announcements.iter_mut().find(|a| a.id == id) {
            ex.title = title;
            ex.content_markdown = req.content_markdown;
            ex.status = status;
            ex.notify_mode = notify_mode;
            ex.starts_at = req.starts_at;
            ex.ends_at = req.ends_at;
            ex.updated_at = now;
            ex.clone()
        } else {
            let rec = AnnouncementRecord {
                id,
                title,
                content_markdown: req.content_markdown,
                status,
                notify_mode,
                starts_at: req.starts_at,
                ends_at: req.ends_at,
                created_at: now,
                updated_at: now,
            };
            guard.announcements.push(rec.clone());
            rec
        }
    };
    state.persist_site_state().await;
    Json(saved).into_response()
}

async fn admin_delete_announcement(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    {
        let mut guard = state.records.write().await;
        guard.announcements.retain(|a| a.id != id);
    }
    state.persist_site_state().await;
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct ValidateAffQuery {
    code: String,
}

async fn public_validate_aff(
    State(state): State<AppState>,
    Query(q): Query<ValidateAffQuery>,
) -> Response {
    let code = q.code.trim().to_ascii_uppercase();
    let guard = state.records.read().await;
    let valid = !code.is_empty()
        && guard.site_settings.aff_enabled
        && guard
            .tenants
            .values()
            .any(|t| t.active && t.aff_code.eq_ignore_ascii_case(&code));
    Json(json!({ "valid": valid, "code": code })).into_response()
}

async fn user_get_aff(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_user_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let guard = state.records.read().await;
    let Some(t) = guard.tenants.get(&snap.tenant_id) else {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Unauthorized, 401, "未找到该用户"),
            Protocol::OpenAiChat,
        );
    };
    let aff_code = if t.aff_code.is_empty() {
        generate_aff_code(t.id)
    } else {
        t.aff_code.clone()
    };
    let mut invites: Vec<_> = guard
        .aff_invites
        .iter()
        .filter(|i| i.inviter_id == t.id)
        .cloned()
        .collect();
    invites.sort_by_key(|i| std::cmp::Reverse(i.created_at));
    let mut commissions: Vec<_> = guard
        .aff_commissions
        .iter()
        .filter(|c| c.inviter_id == t.id)
        .cloned()
        .map(|mut commission| {
            // Internal reconciliation links belong to the paying tenant.
            commission.payment_order_id = None;
            commission
        })
        .collect();
    commissions.sort_by_key(|c| std::cmp::Reverse(c.created_at));
    let mut transfers: Vec<_> = guard
        .aff_transfers
        .iter()
        .filter(|tr| tr.tenant_id == t.id)
        .cloned()
        .collect();
    transfers.sort_by_key(|tr| std::cmp::Reverse(tr.created_at));

    Json(json!({
        "aff_enabled": guard.site_settings.aff_enabled,
        "aff_rate_bps": crate::state::effective_aff_rate(&guard.site_settings, t),
        "aff_max_per_user_nano_cny": guard.site_settings.aff_max_per_user_nano_cny,
        "aff_code": aff_code,
        "aff_balance_nano_cny": t.aff_balance_nano_cny,
        "aff_total_earned_nano_cny": t.aff_total_earned_nano_cny,
        "invite_count": invites.len(),
        "invites": invites,
        "commissions": commissions,
        "transfers": transfers,
    }))
    .into_response()
}

async fn user_transfer_aff(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let snap = match resolve_console_snapshot(&state, &headers).await {
        Ok(k) => k,
        Err(resp) => return resp,
    };
    let (amount, new_bal) = {
        let mut guard = state.records.write().await;
        let Some(t) = guard.tenants.get_mut(&snap.tenant_id) else {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Unauthorized, 401, "未找到该用户"),
                Protocol::OpenAiChat,
            );
        };
        if t.aff_balance_nano_cny <= 0 {
            return error_to_http_response(
                &CanonicalError::bad_request("暂无可提取的返利余额"),
                Protocol::OpenAiChat,
            );
        }
        let amount = t.aff_balance_nano_cny;
        t.aff_balance_nano_cny = 0;
        t.adjust_balance(amount);
        let new_bal = t.balance_nano_cny;
        let ref_id = format!("aff:{}", Uuid::now_v7());
        guard.balance_ledger.push(crate::state::BalanceLedgerEntry {
            id: Uuid::now_v7(),
            tenant_id: snap.tenant_id,
            delta_nano_cny: amount,
            balance_after_nano_cny: new_bal,
            kind: "aff_transfer".to_string(),
            reason: "邀请返利提取转入钱包余额".to_string(),
            ref_id,
            created_at: Utc::now(),
        });
        guard.aff_transfers.push(AffTransferRecord {
            id: Uuid::now_v7().to_string(),
            tenant_id: snap.tenant_id,
            amount_nano_cny: amount,
            balance_after_nano_cny: new_bal,
            created_at: Utc::now(),
        });
        (amount, new_bal)
    };
    state.persist_site_state().await;
    state.cache.invalidate_all().await;
    Json(json!({
        "ok": true,
        "transferred_nano_cny": amount,
        "balance_after_nano_cny": new_bal,
    }))
    .into_response()
}

async fn admin_aff_overview(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let guard = state.records.read().await;
    let user_map: HashMap<Uuid, (String, Option<String>)> = guard
        .tenants
        .iter()
        .map(|(&id, t)| (id, (t.username.clone(), t.email.clone())))
        .collect();

    let mut invites: Vec<Value> = guard
        .aff_invites
        .iter()
        .map(|inv| {
            let (inv_name, inv_email) = user_map
                .get(&inv.inviter_id)
                .cloned()
                .unwrap_or_else(|| (inv.inviter_id.to_string(), None));
            json!({
                "id": inv.id,
                "inviter_id": inv.inviter_id,
                "inviter_username": inv_name,
                "inviter_email": inv_email,
                "invitee_id": inv.invitee_id,
                "invitee_username": inv.invitee_username,
                "invitee_email": inv.invitee_email,
                "aff_code": inv.aff_code,
                "created_at": inv.created_at,
            })
        })
        .collect();
    invites.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));

    let mut commissions: Vec<Value> = guard
        .aff_commissions
        .iter()
        .map(|c| {
            let (inv_name, _) = user_map
                .get(&c.inviter_id)
                .cloned()
                .unwrap_or_else(|| (c.inviter_id.to_string(), None));
            json!({
                "id": c.id,
                "inviter_id": c.inviter_id,
                "inviter_username": inv_name,
                "invitee_id": c.invitee_id,
                "invitee_username": c.invitee_username,
                "source_kind": c.source_kind,
                "recharge_nano_cny": c.recharge_nano_cny,
                "commission_nano_cny": c.commission_nano_cny,
                "created_at": c.created_at,
            })
        })
        .collect();
    commissions.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));

    let mut transfers: Vec<Value> = guard
        .aff_transfers
        .iter()
        .map(|tr| {
            let (uname, email) = user_map
                .get(&tr.tenant_id)
                .cloned()
                .unwrap_or_else(|| (tr.tenant_id.to_string(), None));
            json!({
                "id": tr.id,
                "tenant_id": tr.tenant_id,
                "username": uname,
                "email": email,
                "amount_nano_cny": tr.amount_nano_cny,
                "balance_after_nano_cny": tr.balance_after_nano_cny,
                "created_at": tr.created_at,
            })
        })
        .collect();
    transfers.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));

    Json(json!({
        "invites": invites,
        "commissions": commissions,
        "transfers": transfers,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct LogRetentionReq {
    days: i64,
    purge_now: Option<bool>,
}

async fn admin_set_log_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LogRetentionReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let days = req.days.max(1);
    state.records.write().await.log_retention_days = days;
    let mut dropped = Vec::new();
    let mut purged_logs = 0usize;
    if req.purge_now.unwrap_or(false) {
        if let Some(pg) = &state.pg
            && let Ok(list) = pg.drop_expired_log_partitions(days).await
        {
            dropped = list;
        }
        // Only prune detailed request log entries older than retention days; billing/payment/redemption records remain intact.
        let cutoff = Utc::now() - chrono::Duration::days(days);
        {
            let mut batches = state.mem_logs.batches.lock().await;
            for batch in batches.iter_mut() {
                let before = batch.len();
                batch.retain(|ev| event_timestamp(ev) >= cutoff);
                purged_logs += before.saturating_sub(batch.len());
            }
            batches.retain(|b| !b.is_empty());
        }
        state.mem_logs.persist_snapshot().await;
    } else if let Some(pg) = &state.pg
        && let Err(e) = pg.set_log_retention_days(days).await
    {
        return error_to_http_response(&e, Protocol::OpenAiChat);
    }
    if req.purge_now.unwrap_or(false)
        && let Some(pg) = &state.pg
        && let Err(e) = pg.set_log_retention_days(days).await
    {
        return error_to_http_response(&e, Protocol::OpenAiChat);
    }
    Json(json!({
        "log_retention_days": days,
        "dropped_partitions": dropped,
        "purged_logs": purged_logs,
        "preserved_ledgers": ["balance_ledger", "payment_orders", "redeem_codes"],
    }))
    .into_response()
}

fn contains_country_token(upper: &str, token: &str) -> bool {
    let bytes = upper.as_bytes();
    let tbytes = token.as_bytes();
    if tbytes.is_empty() || bytes.len() < tbytes.len() {
        return false;
    }
    for (idx, win) in bytes.windows(tbytes.len()).enumerate() {
        if win != tbytes {
            continue;
        }
        let prev_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let next_idx = idx + tbytes.len();
        let next_ok = next_idx >= bytes.len() || !bytes[next_idx].is_ascii_alphanumeric();
        if prev_ok && next_ok {
            if token == "GB" && idx > 0 {
                let before = upper[..idx].trim_end();
                if before.bytes().last().is_some_and(|b| b.is_ascii_digit()) {
                    continue;
                }
            }
            return true;
        }
    }
    false
}

fn is_clash_info_node(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let info_zh = [
        "剩余流量",
        "套餐到期",
        "距离下次重置",
        "下次重置",
        "到期时间",
        "过期时间",
        "官网",
        "最新网址",
        "备用网址",
        "群组",
        "通知",
        "公告",
        "更新订阅",
        "流量重置",
        "使用说明",
    ];
    if info_zh.iter().any(|k| name.contains(k)) {
        return true;
    }
    lower.contains("remaining traffic")
        || lower.contains("expire")
        || lower.contains("reset")
        || lower.contains("official")
}

fn extract_info_from_nodes(nodes: &[ManagedProxyRecord]) -> (Option<u64>, Option<DateTime<Utc>>) {
    let mut remaining_bytes: Option<u64> = None;
    let mut expire_at: Option<DateTime<Utc>> = None;

    for node in nodes {
        let name = node.name.trim();
        if remaining_bytes.is_none()
            && (name.contains("剩余流量") || name.to_ascii_lowercase().contains("traffic"))
        {
            let upper = name.to_ascii_uppercase();
            let mut num_buf = String::new();
            let mut started = false;
            let mut end_idx = 0usize;
            for (idx, ch) in upper.char_indices() {
                if ch.is_ascii_digit() || (ch == '.' && started) {
                    started = true;
                    num_buf.push(ch);
                    end_idx = idx + ch.len_utf8();
                } else if started {
                    break;
                }
            }
            if let Ok(val) = num_buf.parse::<f64>() {
                let tail = upper[end_idx..].trim_start();
                let mult = if tail.starts_with("TB") || tail.starts_with('T') {
                    1024.0 * 1024.0 * 1024.0 * 1024.0
                } else if tail.starts_with("GB") || tail.starts_with('G') {
                    1024.0 * 1024.0 * 1024.0
                } else if tail.starts_with("MB") || tail.starts_with('M') {
                    1024.0 * 1024.0
                } else {
                    1.0
                };
                if mult > 1.0 {
                    remaining_bytes = Some((val * mult).round() as u64);
                }
            }
        }
        if expire_at.is_none()
            && (name.contains("到期")
                || name.contains("过期")
                || name.to_ascii_lowercase().contains("expire"))
        {
            for win in name.as_bytes().windows(10) {
                if let Ok(s) = std::str::from_utf8(win)
                    && s.as_bytes()[4] == b'-'
                    && s.as_bytes()[7] == b'-'
                    && let Ok(date) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    && let Some(dt) = date.and_hms_opt(23, 59, 59)
                {
                    expire_at = Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc));
                    break;
                }
            }
        }
    }
    (remaining_bytes, expire_at)
}

fn filter_clash_nodes(
    nodes: Vec<ManagedProxyRecord>,
    filter_info_nodes: bool,
    include_keywords: &[String],
    exclude_keywords: &[String],
) -> (Vec<ManagedProxyRecord>, usize) {
    let inc: Vec<String> = include_keywords
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let exc: Vec<String> = exclude_keywords
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let total_raw = nodes.len();
    let kept: Vec<ManagedProxyRecord> = nodes
        .into_iter()
        .filter(|n| {
            if filter_info_nodes && is_clash_info_node(&n.name) {
                return false;
            }
            let lower = n.name.to_ascii_lowercase();
            if !inc.is_empty() && !inc.iter().any(|kw| lower.contains(kw)) {
                return false;
            }
            if exc.iter().any(|kw| lower.contains(kw)) {
                return false;
            }
            true
        })
        .collect();
    let filtered_out = total_raw.saturating_sub(kept.len());
    (kept, filtered_out)
}

fn detect_country_code(name: &str) -> String {
    if is_clash_info_node(name) {
        return "OTHER".to_string();
    }
    let upper = name.to_ascii_uppercase();
    if contains_country_token(&upper, "HK") || name.contains("香港") || name.contains("🇭🇰") {
        "HK".to_string()
    } else if contains_country_token(&upper, "JP")
        || name.contains("日本")
        || name.contains("东京")
        || name.contains("大阪")
        || name.contains("🇯🇵")
    {
        "JP".to_string()
    } else if contains_country_token(&upper, "SG")
        || name.contains("新加坡")
        || name.contains("狮城")
        || name.contains("🇸🇬")
    {
        "SG".to_string()
    } else if contains_country_token(&upper, "US")
        || name.contains("美国")
        || name.contains("洛杉矶")
        || name.contains("圣何塞")
        || name.contains("纽约")
        || name.contains("硅谷")
        || name.contains("🇺🇸")
    {
        "US".to_string()
    } else if contains_country_token(&upper, "TW")
        || name.contains("台湾")
        || name.contains("台北")
        || name.contains("🇹🇼")
    {
        "TW".to_string()
    } else if contains_country_token(&upper, "KR")
        || name.contains("韩国")
        || name.contains("首尔")
        || name.contains("🇰🇷")
    {
        "KR".to_string()
    } else if contains_country_token(&upper, "GB")
        || contains_country_token(&upper, "UK")
        || name.contains("英国")
        || name.contains("伦敦")
        || name.contains("🇬🇧")
    {
        "GB".to_string()
    } else if contains_country_token(&upper, "DE")
        || name.contains("德国")
        || name.contains("法兰克福")
        || name.contains("🇩🇪")
    {
        "DE".to_string()
    } else if contains_country_token(&upper, "FR")
        || name.contains("法国")
        || name.contains("巴黎")
        || name.contains("🇫🇷")
    {
        "FR".to_string()
    } else if contains_country_token(&upper, "NL")
        || name.contains("荷兰")
        || name.contains("阿姆斯特丹")
        || name.contains("🇳🇱")
    {
        "NL".to_string()
    } else if contains_country_token(&upper, "AU")
        || name.contains("澳大利亚")
        || name.contains("澳洲")
        || name.contains("悉尼")
        || name.contains("🇦🇺")
    {
        "AU".to_string()
    } else if contains_country_token(&upper, "CA")
        || name.contains("加拿大")
        || name.contains("多伦多")
        || name.contains("温哥华")
        || name.contains("🇨🇦")
    {
        "CA".to_string()
    } else if contains_country_token(&upper, "IN")
        || name.contains("印度")
        || name.contains("孟买")
        || name.contains("🇮🇳")
    {
        "IN".to_string()
    } else if contains_country_token(&upper, "RU")
        || name.contains("俄罗斯")
        || name.contains("莫斯科")
        || name.contains("🇷🇺")
    {
        "RU".to_string()
    } else if contains_country_token(&upper, "TR")
        || name.contains("土耳其")
        || name.contains("🇹🇷")
    {
        "TR".to_string()
    } else if contains_country_token(&upper, "MY")
        || name.contains("马来")
        || name.contains("吉隆坡")
        || name.contains("🇲🇾")
    {
        "MY".to_string()
    } else if contains_country_token(&upper, "VN")
        || name.contains("越南")
        || name.contains("🇻🇳")
    {
        "VN".to_string()
    } else if contains_country_token(&upper, "TH")
        || name.contains("泰国")
        || name.contains("曼谷")
        || name.contains("🇹🇭")
    {
        "TH".to_string()
    } else if contains_country_token(&upper, "CH")
        || name.contains("瑞士")
        || name.contains("🇨🇭")
    {
        "CH".to_string()
    } else if contains_country_token(&upper, "SE")
        || name.contains("瑞典")
        || name.contains("🇸🇪")
    {
        "SE".to_string()
    } else if contains_country_token(&upper, "BR")
        || name.contains("巴西")
        || name.contains("🇧🇷")
    {
        "BR".to_string()
    } else {
        "OTHER".to_string()
    }
}

fn decode_percent_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn base64_decode_bytes(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            b'=' => Some(0),
            _ => None,
        }
    };
    let mut padded = clean;
    while !padded.len().is_multiple_of(4) {
        padded.push(b'=');
    }
    let mut out = Vec::with_capacity(padded.len() * 3 / 4);
    let (chunks, _) = padded.as_chunks::<4>();
    for chunk in chunks {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = val(chunk[2])?;
        let d = val(chunk[3])?;
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xFF) as u8);
        }
    }
    Some(out)
}

fn parse_subscription_userinfo(
    header_val: &str,
) -> (Option<u64>, Option<u64>, Option<u64>, Option<DateTime<Utc>>) {
    let mut upload = None;
    let mut download = None;
    let mut total = None;
    let mut expire = None;
    for part in header_val.split(';') {
        let kv = part.trim();
        if let Some(v) = kv.strip_prefix("upload=") {
            upload = v.trim().parse::<u64>().ok();
        } else if let Some(v) = kv.strip_prefix("download=") {
            download = v.trim().parse::<u64>().ok();
        } else if let Some(v) = kv.strip_prefix("total=") {
            total = v.trim().parse::<u64>().ok();
        } else if let Some(v) = kv.strip_prefix("expire=")
            && let Ok(secs) = v.trim().parse::<i64>()
        {
            expire = DateTime::from_timestamp(secs, 0);
        }
    }
    (upload, download, total, expire)
}

fn extract_inline_yaml_field(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}:");
    let idx = line.find(&needle)?;
    let rest = line[idx + needle.len()..].trim();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    let val = rest[..end].trim().trim_matches('"').trim_matches('\'');
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn parse_proxy_nodes_from_text(sub_id: &str, raw: &str) -> Vec<ManagedProxyRecord> {
    let text = if !raw.contains("://")
        && !raw.contains("proxies:")
        && !raw.trim().starts_with('-')
    {
        base64_decode_bytes(raw)
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| raw.to_string())
    } else {
        raw.to_string()
    };

    let mut nodes = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_type: Option<String> = None;
    let mut cur_server: Option<String> = None;
    let mut cur_port: Option<u16> = None;

    let flush_block = |nodes: &mut Vec<ManagedProxyRecord>,
                       name: &mut Option<String>,
                       ptype: &mut Option<String>,
                       server: &mut Option<String>,
                       port: &mut Option<u16>| {
        if let (Some(n), Some(srv)) = (name.take(), server.take()) {
            let proto = ptype.take().unwrap_or_else(|| "clash".to_string());
            let prt = port.take().unwrap_or(443);
            let country = detect_country_code(&n);
            nodes.push(ManagedProxyRecord {
                id: Uuid::now_v7().to_string(),
                name: n,
                kind: "clash_node".to_string(),
                server: srv,
                port: prt,
                protocol: proto,
                country,
                source_subscription_id: Some(sub_id.to_string()),
                proxy_url: None,
                username: None,
                password: None,
                enabled: true,
                latency_ms: None,
                last_ok: None,
                last_error: None,
                last_checked_at: None,
                exit_ip: None,
                exit_country: None,
                platform_checks: Default::default(),
                gemini_warning: None,
            });
        } else {
            *name = None;
            *ptype = None;
            *server = None;
            *port = None;
        }
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 1. URI list (vmess/vless/trojan/ss/http/https/socks5)
        if let Some((scheme, rest)) = line.split_once("://")
            && matches!(
                scheme.to_ascii_lowercase().as_str(),
                "vmess" | "vless" | "trojan" | "ss" | "ssr" | "http" | "https" | "socks5" | "socks5h"
            )
        {
            flush_block(&mut nodes, &mut cur_name, &mut cur_type, &mut cur_server, &mut cur_port);
            let mut node_name = String::new();
            let mut server = String::new();
            let mut port = 443u16;
            if scheme.eq_ignore_ascii_case("vmess") {
                if let Some(decoded) = base64_decode_bytes(rest)
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                {
                    node_name = decoded
                        .get("ps")
                        .and_then(Value::as_str)
                        .unwrap_or("VMess Node")
                        .to_string();
                    server = decoded
                        .get("add")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    port = decoded
                        .get("port")
                        .and_then(|p| p.as_u64().or_else(|| p.as_str().and_then(|s| s.parse().ok())))
                        .unwrap_or(443) as u16;
                }
            } else {
                let (before_frag, frag) = rest.split_once('#').unwrap_or((rest, ""));
                if !frag.is_empty() {
                    node_name = decode_percent_utf8(frag);
                }
                let main_part = before_frag.split('?').next().unwrap_or(before_frag);
                let host_port = main_part.rsplit_once('@').map(|x| x.1).unwrap_or(main_part);
                let host_port = host_port.split('/').next().unwrap_or(host_port);
                if let Some((h, p)) = host_port.rsplit_once(':') {
                    server = h.trim_matches(['[', ']']).to_string();
                    port = p.parse::<u16>().unwrap_or(443);
                }
                if node_name.is_empty() && !server.is_empty() {
                    node_name = format!("{scheme}://{server}:{port}");
                }
            }
            if !server.is_empty() {
                let direct_url = if matches!(
                    scheme.to_ascii_lowercase().as_str(),
                    "http" | "https" | "socks5" | "socks5h"
                ) {
                    Some(line.split('#').next().unwrap_or(line).to_string())
                } else {
                    None
                };
                let country = detect_country_code(&node_name);
                nodes.push(ManagedProxyRecord {
                    id: Uuid::now_v7().to_string(),
                    name: node_name,
                    kind: if direct_url.is_some() {
                        scheme.to_ascii_lowercase()
                    } else {
                        "clash_node".to_string()
                    },
                    server,
                    port,
                    protocol: scheme.to_ascii_lowercase(),
                    country,
                    source_subscription_id: Some(sub_id.to_string()),
                    proxy_url: direct_url,
                    username: None,
                    password: None,
                    enabled: true,
                    latency_ms: None,
                    last_ok: None,
                    last_error: None,
                    last_checked_at: None,
                    exit_ip: None,
                    exit_country: None,
                platform_checks: Default::default(),
                gemini_warning: None,
                });
            }
            continue;
        }

        // 2. Clash YAML inline `- { name: ..., type: ..., server: ..., port: ... }`
        if line.starts_with('-') && line.contains("server:") {
            flush_block(&mut nodes, &mut cur_name, &mut cur_type, &mut cur_server, &mut cur_port);
            if let (Some(n), Some(srv)) = (
                extract_inline_yaml_field(line, "name"),
                extract_inline_yaml_field(line, "server"),
            ) {
                let proto = extract_inline_yaml_field(line, "type").unwrap_or_else(|| "clash".into());
                let prt = extract_inline_yaml_field(line, "port")
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(443);
                let country = detect_country_code(&n);
                nodes.push(ManagedProxyRecord {
                    id: Uuid::now_v7().to_string(),
                    name: n,
                    kind: "clash_node".to_string(),
                    server: srv,
                    port: prt,
                    protocol: proto,
                    country,
                    source_subscription_id: Some(sub_id.to_string()),
                    proxy_url: None,
                    username: None,
                    password: None,
                    enabled: true,
                    latency_ms: None,
                    last_ok: None,
                    last_error: None,
                    last_checked_at: None,
                    exit_ip: None,
                    exit_country: None,
                    platform_checks: Default::default(),
                    gemini_warning: None,
                });
            }
            continue;
        }

        // 3. Multiline Clash YAML block `- name: ...`
        if let Some(rest) = line.strip_prefix("- name:") {
            flush_block(&mut nodes, &mut cur_name, &mut cur_type, &mut cur_server, &mut cur_port);
            cur_name = Some(rest.trim().trim_matches(['"', '\'']).to_string());
        } else if cur_name.is_some() {
            if let Some(rest) = line.strip_prefix("type:") {
                cur_type = Some(rest.trim().trim_matches(['"', '\'']).to_string());
            } else if let Some(rest) = line.strip_prefix("server:") {
                cur_server = Some(rest.trim().trim_matches(['"', '\'']).to_string());
            } else if let Some(rest) = line.strip_prefix("port:") {
                cur_port = rest.trim().parse::<u16>().ok();
            } else if line.starts_with("- ") {
                flush_block(&mut nodes, &mut cur_name, &mut cur_type, &mut cur_server, &mut cur_port);
            }
        }
    }
    flush_block(&mut nodes, &mut cur_name, &mut cur_type, &mut cur_server, &mut cur_port);
    nodes
}

fn format_managed_proxy_url(p: &ManagedProxyRecord) -> Option<String> {
    if let Some(u) = &p.proxy_url
        && !u.trim().is_empty()
    {
        return Some(u.trim().to_string());
    }
    if p.server.trim().is_empty() || p.port == 0 {
        return None;
    }
    let scheme = match p.protocol.to_ascii_lowercase().as_str() {
        "socks5" | "socks5h" | "socks" => "socks5h",
        "https" => "https",
        "http" => "http",
        _ => return None,
    };
    let host = p.server.trim();
    let host = if host.parse::<std::net::Ipv6Addr>().is_ok() { format!("[{host}]") } else { host.to_string() };
    let mut url = reqwest::Url::parse(&format!("{scheme}://{host}:{}", p.port)).ok()?;
    url.set_username(p.username.as_deref().unwrap_or_default()).ok()?;
    url.set_password(p.password.as_deref()).ok()?;
    Some(url.to_string())
}

pub(crate) fn resolve_proxy_config_for_record(p: &ManagedProxyRecord) -> AccountProxyConfig {
    if p.kind == "clash_node" {
        if let Some(url) = format_managed_proxy_url(p) {
            return AccountProxyConfig::StaticProxy { url };
        }
        return AccountProxyConfig::ClashNode {
            proxy_name: p.id.clone(),
        };
    }
    match format_managed_proxy_url(p) {
        Some(url) => AccountProxyConfig::StaticProxy { url },
        None => AccountProxyConfig::Direct,
    }
}

async fn admin_list_proxies(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mihomo_proxies = if let Some(mihomo) = &state.mihomo {
        mihomo.list_proxies().await.ok()
    } else {
        None
    };
    let traffic = match &state.managed_clash {
        Some(runtime) => runtime.traffic().await,
        None => HashMap::new(),
    };
    let guard = state.records.read().await;
    let mut bound_counts: HashMap<String, usize> = HashMap::new();
    for acc in guard.accounts.values() {
        if let Some(pid) = &acc.proxy_id {
            *bound_counts.entry(pid.clone()).or_default() += 1;
        }
    }
    Json(json!({
        "configured": state.mihomo.is_some() || state.managed_clash.is_some(),
        "proxies": mihomo_proxies.unwrap_or_else(|| json!({})),
        "pool_items": guard.managed_proxies,
        "clash_subscriptions": guard.clash_subscriptions,
        "bound_counts": bound_counts,
        "traffic": traffic,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct AddStaticProxyReq {
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
    protocol: Option<String>,
    server: Option<String>,
    port: Option<u16>,
    username: Option<String>,
    password: Option<String>,
    country: Option<String>,
}

async fn admin_add_static_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AddStaticProxyReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let (protocol, server, port, username, password, proxy_url) = if let Some(raw_url) =
        req.url.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        let (scheme, rest) = raw_url.split_once("://").unwrap_or(("http", raw_url));
        let (auth, hp) = rest.rsplit_once('@').map(|(a, b)| (Some(a), b)).unwrap_or((None, rest));
        let hp_clean = hp.split('/').next().unwrap_or(hp);
        let (srv, prt) = hp_clean
            .rsplit_once(':')
            .map(|(h, p)| (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().unwrap_or(1080)))
            .unwrap_or_else(|| (hp_clean.to_string(), 1080));
        let (user, pass) = auth
            .and_then(|a| a.split_once(':'))
            .map(|(u, p)| (Some(u.to_string()), Some(p.to_string())))
            .unwrap_or((None, None));
        (
            scheme.to_ascii_lowercase(),
            srv,
            prt,
            user,
            pass,
            Some(raw_url.to_string()),
        )
    } else {
        let srv = req.server.unwrap_or_default().trim().to_string();
        let prt = req.port.unwrap_or(0);
        if srv.is_empty() || prt == 0 {
            return error_to_http_response(
                &CanonicalError::bad_request("请填写代理地址和端口，或直接粘贴代理 URL"),
                Protocol::OpenAiChat,
            );
        }
        let proto = req.protocol.unwrap_or_else(|| "socks5h".to_string()).to_ascii_lowercase();
        let user = req.username.filter(|s| !s.trim().is_empty());
        let pass = req.password.filter(|s| !s.trim().is_empty());
        let auth = match (&user, &pass) {
            (Some(u), Some(p)) => format!("{u}:{p}@"),
            _ => String::new(),
        };
        let url = format!("{proto}://{auth}{srv}:{prt}");
        (proto, srv, prt, user, pass, Some(url))
    };

    let name = req
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));
    let country = match req.country.as_deref().map(str::trim) {
        Some(c) if !c.is_empty() && !c.eq_ignore_ascii_case("AUTO") => c.to_ascii_uppercase(),
        _ => detect_country_code(&name),
    };
    let rec = ManagedProxyRecord {
        id: req.id.unwrap_or_else(|| Uuid::now_v7().to_string()),
        name,
        kind: protocol.clone(),
        server,
        port,
        protocol,
        country,
        source_subscription_id: None,
        proxy_url,
        username,
        password,
        enabled: true,
        latency_ms: None,
        last_ok: None,
        last_error: None,
        last_checked_at: None,
        exit_ip: None,
        exit_country: None,
        platform_checks: Default::default(),
        gemini_warning: None,
    };

    let mut guard = state.records.write().await;
    if let Some(pos) = guard.managed_proxies.iter().position(|p| p.id == rec.id) {
        guard.managed_proxies[pos] = rec.clone();
    } else {
        guard.managed_proxies.push(rec.clone());
    }
    drop(guard);
    state.persist_site_state().await;
    Json(rec).into_response()
}

async fn admin_delete_proxy_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    guard.managed_proxies.retain(|p| p.id != id);
    detach_deleted_proxies(&mut guard, std::slice::from_ref(&id));
    drop(guard);
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn admin_toggle_proxy_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    let Some(p) = guard.managed_proxies.iter_mut().find(|p| p.id == id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该代理节点"),
            Protocol::OpenAiChat,
        );
    };
    p.enabled = !p.enabled;
    let record = p.clone();
    drop(guard);
    state.persist_site_state().await;
    Json(record).into_response()
}

#[derive(Default)]
struct ProxyExitProbe {
    latency_ms: u64,
    ip: Option<String>,
    country: Option<String>,
    platform_checks: BTreeMap<String, bool>,
    gemini_warning: Option<GeminiProxyWarning>,
}

const GEMINI_DISCOVERY_URL: &str = "https://generativelanguage.googleapis.com/$discovery/rest?version=v1beta";

fn classify_gemini_probe(
    status: StatusCode,
    headers: &HeaderMap,
    preview: &[u8],
) -> (bool, Option<GeminiProxyWarning>) {
    if matches!(status, StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) {
        let indicated = headers.get("cf-mitigated").and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("challenge"));
        let body = String::from_utf8_lossy(preview).to_ascii_lowercase();
        let has_marker = ["window._cf_chl_opt", "just a moment", "enable javascript and cookies to continue",
            "__cf_chl_", "challenge-platform"].iter().any(|marker| body.contains(marker));
        let html_challenge = headers.get(CONTENT_TYPE).and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_ascii_lowercase().contains("text/html"))
            && (body.contains("<html") || body.contains("<!doctype html"))
            && (body.contains("cloudflare") || body.contains("challenge"));
        if indicated || has_marker || html_challenge {
            return (false, Some(GeminiProxyWarning::Challenge));
        }
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return (false, Some(GeminiProxyWarning::RateLimited));
    }
    (status == StatusCode::OK, None)
}

async fn probe_gemini_discovery(client: &reqwest::Client) -> (bool, Option<GeminiProxyWarning>) {
    use std::time::Duration;

    let probe = async {
        let mut response = tokio::time::timeout(
            Duration::from_secs(10),
            client.get(GEMINI_DISCOVERY_URL).header(ACCEPT, "application/json,text/html,*/*").send(),
        ).await.ok()?.ok()?;
        let mut preview = Vec::new();
        while preview.len() < 4096 {
            let Some(chunk) = response.chunk().await.ok()? else { break };
            preview.extend_from_slice(&chunk[..chunk.len().min(4096 - preview.len())]);
        }
        Some(classify_gemini_probe(response.status(), response.headers(), &preview))
    };
    tokio::time::timeout(Duration::from_secs(15), probe).await.ok().flatten().unwrap_or_default()
}

async fn probe_proxy_exit(client: &reqwest::Client) -> Result<ProxyExitProbe, String> {
    let endpoints = ["https://www.cloudflare.com/cdn-cgi/trace", "https://api.ipify.org/?format=json"];
    let probes = endpoints.into_iter().map(|url| async move {
        let started = std::time::Instant::now();
        let response = client.get(url).timeout(std::time::Duration::from_secs(8)).send().await.ok()?.error_for_status().ok()?;
        let latency = started.elapsed().as_millis() as u64;
        let body = response.text().await.ok()?;
        let trace_field = |name: &str| body.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key == name).then_some(value)
        });
        let json_ip = serde_json::from_str::<Value>(&body).ok().and_then(|value| value["ip"].as_str().map(str::to_owned));
        let ip = trace_field("ip").map(str::to_owned).or(json_ip).filter(|ip| ip.parse::<std::net::IpAddr>().is_ok());
        let country = trace_field("loc").filter(|part| part.len() == 2 && part.bytes().all(|c| c.is_ascii_uppercase())).map(str::to_owned);
        ip.map(|ip| (latency, ip, country))
    });
    let ping = async {
        let started = std::time::Instant::now();
        client.get("https://www.gstatic.com/generate_204").timeout(std::time::Duration::from_secs(6)).send().await.ok()
            .filter(|response| response.status().as_u16() == 204).map(|_| started.elapsed().as_millis() as u64)
    };
    let platforms = [("OpenAI", "https://api.openai.com/v1/models"), ("Anthropic", "https://api.anthropic.com/v1/models"),
                     ("Grok", "https://api.x.ai/v1/models")];
    let checks = platforms.into_iter().map(|(platform, url)| async move {
        let result = client.get(url).timeout(std::time::Duration::from_secs(6)).send().await;
        let reachable = result.is_ok_and(|response| response.status().is_success() || response.status().as_u16() == 401);
        (platform.to_string(), reachable)
    });
    let (identity, ping, platforms, (gemini_ok, gemini_warning)) = tokio::join!(
        futures_util::future::join_all(probes), ping, futures_util::future::join_all(checks), probe_gemini_discovery(client),
    );
    let best = identity.into_iter().flatten().min_by_key(|sample| (sample.2.is_none(), sample.0));
    let mut platform_checks: BTreeMap<_, _> = platforms.into_iter().collect();
    platform_checks.insert("Gemini".to_string(), gemini_ok);
    let (latency, ip, country) = best
        .map(|(ms, ip, country)| (Some(ms), Some(ip), country))
        .unwrap_or_default();
    let latency_ms = ping.or(latency).ok_or_else(|| "节点未通过出站连通性探测".to_string())?;
    Ok(ProxyExitProbe { latency_ms, ip, country, platform_checks, gemini_warning })
}

async fn admin_test_proxy_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let item = {
        let guard = state.records.read().await;
        guard.managed_proxies.iter().find(|p| p.id == id).cloned()
    };
    let Some(mut item) = item else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该代理节点"),
            Protocol::OpenAiChat,
        );
    };

    if let Some(runtime) = &state.managed_clash {
        let _ = runtime.sync(&state).await;
    }
    let cfg = resolve_proxy_config_for_record(&item);
    let result = if matches!(cfg, AccountProxyConfig::ClashNode { .. }) && state.managed_clash.is_none() {
        if let Some(mihomo) = &state.mihomo {
            mihomo.test_proxy_delay(&item.name, "https://www.gstatic.com/generate_204", 5000).await
                .map(|latency_ms| ProxyExitProbe { latency_ms, ..Default::default() })
                .map_err(|error| error.message)
        } else {
            Err("该协议需要 Mihomo 核心，当前实例未启用".to_string())
        }
    } else if matches!(cfg, AccountProxyConfig::Direct) {
        Err("节点没有可用的代理地址".to_string())
    } else {
        match state.clients.client_for(&cfg).await {
            Ok(client) => probe_proxy_exit(&client).await,
            Err(_) => Err("未能为节点建立代理连接".to_string()),
        }
    };
    match result {
        Ok(probe) => {
            item.latency_ms = Some(probe.latency_ms);
            item.last_ok = Some(true);
            item.last_error = None;
            if probe.ip.is_some() { item.exit_ip = probe.ip; }
            if probe.country.is_some() { item.exit_country = probe.country; }
            item.platform_checks = probe.platform_checks;
            item.gemini_warning = probe.gemini_warning;
        }
        Err(message) => {
            item.latency_ms = None;
            item.last_ok = Some(false);
            item.last_error = Some(message);
            item.platform_checks.clear();
            item.gemini_warning = None;
        }
    }
    item.last_checked_at = Some(Utc::now());

    let mut guard = state.records.write().await;
    let Some(current) = guard.managed_proxies.iter_mut().find(|p| p.id == id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该代理节点"),
            Protocol::OpenAiChat,
        );
    };
    current.latency_ms = item.latency_ms;
    current.last_ok = item.last_ok;
    current.last_error = item.last_error;
    current.last_checked_at = item.last_checked_at;
    current.exit_ip = item.exit_ip;
    current.exit_country = item.exit_country;
    current.platform_checks = item.platform_checks;
    current.gemini_warning = item.gemini_warning;
    let item = current.clone();
    drop(guard);
    state.persist_site_state().await;
    Json(item).into_response()
}

#[derive(Deserialize)]
struct AddClashSubscriptionReq {
    name: String,
    url: Option<String>,
    raw_content: Option<String>,
    filter_info_nodes: Option<bool>,
    #[serde(default)]
    include_keywords: Vec<String>,
    #[serde(default)]
    exclude_keywords: Vec<String>,
}

async fn sync_clash_subscription_content(
    sub_id: &str,
    url: Option<&str>,
    raw_content: Option<&str>,
) -> Result<(Vec<ManagedProxyRecord>, Option<u64>, Option<u64>, Option<u64>, Option<DateTime<Utc>>), String> {
    if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .user_agent("clash.meta/1.18")
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;
        let resp = client
            .get(u)
            .send()
            .await
            .map_err(|e| format!("拉取订阅链接失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("订阅地址返回状态 {}", resp.status()));
        }
        let userinfo_hdr = resp
            .headers()
            .get("subscription-userinfo")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = resp.text().await.map_err(|e| format!("读取订阅响应失败: {e}"))?;
        let nodes = parse_proxy_nodes_from_text(sub_id, &body);
        let (up, down, total, exp) = userinfo_hdr
            .as_deref()
            .map(parse_subscription_userinfo)
            .unwrap_or((None, None, None, None));
        Ok((nodes, up, down, total, exp))
    } else if let Some(raw) = raw_content.map(str::trim).filter(|s| !s.is_empty()) {
        let nodes = parse_proxy_nodes_from_text(sub_id, raw);
        Ok((nodes, None, None, None, None))
    } else {
        Err("请填写 Clash 订阅链接或粘贴节点/YAML 内容".to_string())
    }
}

async fn admin_add_clash_subscription(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AddClashSubscriptionReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let clean_name = req.name.trim().to_string();
    if clean_name.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("请填写订阅名称"),
            Protocol::OpenAiChat,
        );
    }
    let filter_info = req.filter_info_nodes.unwrap_or(true);
    let sub_id = Uuid::now_v7().to_string();
    match sync_clash_subscription_content(&sub_id, req.url.as_deref(), req.raw_content.as_deref()).await
    {
        Ok((raw_nodes, upload_bytes, download_bytes, total_bytes, hdr_expire_at)) => {
            let (remaining_hint, node_expire_at) = extract_info_from_nodes(&raw_nodes);
            let (nodes, filtered_out_count) = filter_clash_nodes(
                raw_nodes,
                filter_info,
                &req.include_keywords,
                &req.exclude_keywords,
            );
            let sub = ClashSubscriptionRecord {
                id: sub_id.clone(),
                name: clean_name,
                url: req.url.filter(|s| !s.trim().is_empty()),
                raw_content: req.raw_content.filter(|s| !s.trim().is_empty()),
                enabled: true,
                node_count: nodes.len(),
                upload_bytes,
                download_bytes,
                total_bytes,
                expire_at: hdr_expire_at.or(node_expire_at),
                updated_at: Utc::now(),
                last_error: None,
                filter_info_nodes: filter_info,
                include_keywords: req.include_keywords,
                exclude_keywords: req.exclude_keywords,
                filtered_out_count,
                remaining_bytes_hint: remaining_hint,
            };
            let mut guard = state.records.write().await;
            guard.clash_subscriptions.push(sub.clone());
            guard.managed_proxies.extend(nodes);
            drop(guard);
            state.persist_site_state().await;
            Json(sub).into_response()
        }
        Err(msg) => error_to_http_response(&CanonicalError::bad_request(msg), Protocol::OpenAiChat),
    }
}

async fn admin_delete_clash_subscription(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let mut guard = state.records.write().await;
    guard.clash_subscriptions.retain(|s| s.id != id);
    let removed_ids: Vec<String> = guard
        .managed_proxies
        .iter()
        .filter(|p| p.source_subscription_id.as_deref() == Some(id.as_str()))
        .map(|p| p.id.clone())
        .collect();
    guard
        .managed_proxies
        .retain(|p| p.source_subscription_id.as_deref() != Some(id.as_str()));
    detach_deleted_proxies(&mut guard, &removed_ids);
    drop(guard);
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

fn detach_deleted_proxies(records: &mut crate::state::LocalRuntimeRecords, removed_ids: &[String]) {
    for (account_id, acc) in &mut records.accounts {
        if let Some(pid) = &acc.proxy_id
            && removed_ids.contains(pid)
        {
            acc.proxy_id = None;
            acc.admin_managed_proxy = false;
            acc.runtime.proxy = AccountProxyConfig::Direct;
            if let Some(runtime) = records.runtimes.get_mut(account_id) {
                runtime.proxy = AccountProxyConfig::Direct;
            }
        }
    }
}

fn replace_clash_subscription_nodes(records: &mut crate::state::LocalRuntimeRecords, subscription: &str, mut nodes: Vec<ManagedProxyRecord>) {
    for node in &mut nodes {
        if let Some(previous) = records.managed_proxies.iter().find(|previous| {
            previous.source_subscription_id.as_deref() == Some(subscription)
                && previous.protocol == node.protocol && previous.name == node.name
                && previous.server == node.server && previous.port == node.port
        }) {
            node.id.clone_from(&previous.id);
            node.enabled = previous.enabled;
            node.latency_ms = previous.latency_ms;
            node.last_ok = previous.last_ok;
            node.last_error.clone_from(&previous.last_error);
            node.last_checked_at = previous.last_checked_at;
            node.exit_ip.clone_from(&previous.exit_ip);
            node.exit_country.clone_from(&previous.exit_country);
            node.platform_checks.clone_from(&previous.platform_checks);
            node.gemini_warning = previous.gemini_warning;
        }
    }
    records.managed_proxies.retain(|item| item.source_subscription_id.as_deref() != Some(subscription));
    records.managed_proxies.extend(nodes);
}

async fn admin_refresh_clash_subscription(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let sub = {
        let guard = state.records.read().await;
        guard.clash_subscriptions.iter().find(|s| s.id == id).cloned()
    };
    let Some(mut sub) = sub else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该 Clash 订阅"),
            Protocol::OpenAiChat,
        );
    };
    match sync_clash_subscription_content(&id, sub.url.as_deref(), sub.raw_content.as_deref()).await {
        Ok((raw_nodes, up, down, total, exp)) => {
            let (remaining_hint, node_exp) = extract_info_from_nodes(&raw_nodes);
            let (nodes, filtered_out_count) = filter_clash_nodes(
                raw_nodes,
                sub.filter_info_nodes,
                &sub.include_keywords,
                &sub.exclude_keywords,
            );
            sub.node_count = nodes.len();
            sub.upload_bytes = up.or(sub.upload_bytes);
            sub.download_bytes = down.or(sub.download_bytes);
            sub.total_bytes = total.or(sub.total_bytes);
            sub.expire_at = exp.or(node_exp).or(sub.expire_at);
            sub.remaining_bytes_hint = remaining_hint.or(sub.remaining_bytes_hint);
            sub.filtered_out_count = filtered_out_count;
            sub.updated_at = Utc::now();
            sub.last_error = None;
            let mut guard = state.records.write().await;
            replace_clash_subscription_nodes(&mut guard, &id, nodes);
            if let Some(pos) = guard.clash_subscriptions.iter().position(|s| s.id == id) {
                guard.clash_subscriptions[pos] = sub.clone();
            }
            drop(guard);
            state.persist_site_state().await;
            Json(sub).into_response()
        }
        Err(msg) => {
            sub.last_error = Some(msg.clone());
            sub.updated_at = Utc::now();
            let mut guard = state.records.write().await;
            if let Some(pos) = guard.clash_subscriptions.iter().position(|s| s.id == id) {
                guard.clash_subscriptions[pos] = sub.clone();
            }
            error_to_http_response(&CanonicalError::bad_request(msg), Protocol::OpenAiChat)
        }
    }
}

#[derive(Deserialize)]
struct UpdateClashFiltersReq {
    filter_info_nodes: Option<bool>,
    include_keywords: Option<Vec<String>>,
    exclude_keywords: Option<Vec<String>>,
}

async fn admin_update_clash_subscription_filters(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateClashFiltersReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let sub_opt = {
        let mut guard = state.records.write().await;
        if let Some(sub) = guard.clash_subscriptions.iter_mut().find(|s| s.id == id) {
            if let Some(f) = req.filter_info_nodes {
                sub.filter_info_nodes = f;
            }
            if let Some(inc) = req.include_keywords {
                sub.include_keywords = inc;
            }
            if let Some(exc) = req.exclude_keywords {
                sub.exclude_keywords = exc;
            }
            Some(sub.clone())
        } else {
            None
        }
    };
    let Some(mut sub) = sub_opt else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到该 Clash 订阅"),
            Protocol::OpenAiChat,
        );
    };

    if let Ok((raw_nodes, up, down, total, exp)) =
        sync_clash_subscription_content(&id, sub.url.as_deref(), sub.raw_content.as_deref()).await
    {
        let (remaining_hint, node_exp) = extract_info_from_nodes(&raw_nodes);
        let (nodes, filtered_out_count) = filter_clash_nodes(
            raw_nodes,
            sub.filter_info_nodes,
            &sub.include_keywords,
            &sub.exclude_keywords,
        );
        sub.node_count = nodes.len();
        sub.upload_bytes = up.or(sub.upload_bytes);
        sub.download_bytes = down.or(sub.download_bytes);
        sub.total_bytes = total.or(sub.total_bytes);
        sub.expire_at = exp.or(node_exp).or(sub.expire_at);
        sub.remaining_bytes_hint = remaining_hint.or(sub.remaining_bytes_hint);
        sub.filtered_out_count = filtered_out_count;
        sub.updated_at = Utc::now();
        sub.last_error = None;
        let mut guard = state.records.write().await;
        replace_clash_subscription_nodes(&mut guard, &id, nodes);
        if let Some(pos) = guard.clash_subscriptions.iter().position(|s| s.id == id) {
            guard.clash_subscriptions[pos] = sub.clone();
        }
    } else {
        let mut guard = state.records.write().await;
        let existing: Vec<ManagedProxyRecord> = guard
            .managed_proxies
            .iter()
            .filter(|p| p.source_subscription_id.as_deref() == Some(id.as_str()))
            .cloned()
            .collect();
        let (nodes, extra_filtered) = filter_clash_nodes(
            existing,
            sub.filter_info_nodes,
            &sub.include_keywords,
            &sub.exclude_keywords,
        );
        guard
            .managed_proxies
            .retain(|p| p.source_subscription_id.as_deref() != Some(id.as_str()));
        sub.node_count = nodes.len();
        sub.filtered_out_count += extra_filtered;
        guard.managed_proxies.extend(nodes);
        if let Some(pos) = guard.clash_subscriptions.iter().position(|s| s.id == id) {
            guard.clash_subscriptions[pos] = sub.clone();
        }
    }
    state.persist_site_state().await;
    Json(sub).into_response()
}

#[derive(Deserialize)]
struct SelectProxyReq {
    node: String,
}

async fn admin_select_proxy(
    State(state): State<AppState>,
    Path(group): Path<String>,
    headers: HeaderMap,
    Json(req): Json<SelectProxyReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    let Some(mihomo) = &state.mihomo else {
        return error_to_http_response(
            &CanonicalError::bad_request("尚未配置内置 Clash (mihomo) 控制器"),
            Protocol::OpenAiChat,
        );
    };
    match mihomo.select_group_proxy(&group, &req.node).await {
        Ok(()) => Json(json!({ "group": group, "selected": req.node })).into_response(),
        Err(e) => error_to_http_response(&e, Protocol::OpenAiChat),
    }
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3F] as char);
        out.push(TABLE[(n >> 12) & 0x3F] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6) & 0x3F] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[n & 0x3F] as char);
        }
    }
    out
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push('%');
                out.push(char::from_digit((*b >> 4) as u32, 16).unwrap_or('0').to_ascii_uppercase());
                out.push(char::from_digit((*b & 0xF) as u32, 16).unwrap_or('0').to_ascii_uppercase());
            }
        }
    }
    out
}

#[derive(Deserialize)]
struct OAuthGenerateUrlReq {
    platform: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    proxy_id: Option<String>,
}

fn validate_oauth_entry(platform: &str, mode: Option<&str>) -> Result<(), CanonicalError> {
    if mode.is_some_and(|mode| mode != "oauth") {
        return Err(CanonicalError::bad_request("当前仅支持标准 OAuth 授权流程"));
    }
    match platform {
        "openai" | "codex" | "chat_gpt_codex" => Ok(()),
        "antigravity" | "cloud_code" | "cloudcode" => Ok(()),
        "anthropic" | "claude" => Ok(()),
        "gemini" => Err(CanonicalError::bad_request("此平台当前未开放 OAuth 账号接入")),
        _ => Err(CanonicalError::bad_request("不支持此 OAuth 平台")),
    }
}

fn validate_new_account_credential(credential: Option<&AccountCredential>) -> Result<(), CanonicalError> {
    if let Some(AccountCredential::OAuth { provider, .. }) = credential
        && !matches!(
            provider,
            OAuthProvider::ChatGptCodex | OAuthProvider::Antigravity | OAuthProvider::Claude
        )
    {
        return Err(CanonicalError::bad_request("此平台当前未开放 OAuth 账号接入"));
    }
    Ok(())
}

const CODEX_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

async fn admin_fetch_account_models(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FetchAccountModelsReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    fetch_account_models_inner(state, req, false).await
}

async fn oauth_generate_url_inner(
    state: AppState,
    req: OAuthGenerateUrlReq,
    owner_tenant_id: Option<Uuid>,
) -> Response {
    let plat = req.platform.trim().to_ascii_lowercase();
    if let Err(error) = validate_oauth_entry(&plat, req.mode.as_deref()) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    // 32 random bytes -> 43 base64url characters (RFC 7636 minimum, what the
    // official Antigravity client and LinkSyncx generate).
    let mut verifier_bytes = [0u8; 32];
    if getrandom::getrandom(&mut verifier_bytes).is_err() {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Internal, 500, "无法生成 OAuth 授权会话"),
            Protocol::OpenAiChat,
        );
    }
    let code_verifier = base64url_encode(&verifier_bytes);
    let challenge_digest = Sha256::digest(code_verifier.as_bytes());
    let code_challenge = base64url_encode(&challenge_digest);
    let oauth_state = Uuid::now_v7().simple().to_string();
    let session_id = Uuid::now_v7().to_string();

    let antigravity_flow = matches!(plat.as_str(), "antigravity" | "cloud_code" | "cloudcode");
    let claude_flow = matches!(plat.as_str(), "claude" | "anthropic");
    let (provider, redirect_uri, auth_url, token_url, default_base_url, client_id) = if claude_flow {
        // Claude subscriptions log in through the official CLI redirect, which
        // shows the user a `code#state` string to paste back.
        (
            OAuthProvider::Claude,
            refract_upstream::auth::CLAUDE_REDIRECT_URI.to_string(),
            refract_upstream::auth::claude_authorization_url(&oauth_state, &code_challenge),
            refract_upstream::auth::CLAUDE_TOKEN_URL.to_string(),
            "https://api.anthropic.com".to_string(),
            refract_upstream::auth::CLAUDE_OAUTH_CLIENT_ID.to_string(),
        )
    } else if antigravity_flow {
        let (client_id, _) = match refract_upstream::antigravity::oauth_client_credentials() {
            Ok(credentials) => credentials,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        };
        // Google only accepts the redirect URI registered to the official
        // Antigravity desktop client, so a caller-supplied one is ignored.
        (
            OAuthProvider::Antigravity,
            refract_upstream::antigravity::REDIRECT_URI.to_string(),
            refract_upstream::antigravity::build_authorization_url(&client_id, &oauth_state, &code_challenge),
            refract_upstream::antigravity::TOKEN_URL.to_string(),
            refract_upstream::antigravity::PROD_BASE_URL.to_string(),
            client_id,
        )
    } else {
        let redirect_uri = req
            .redirect_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("http://localhost:1455/auth/callback")
            .to_string();
        let scope = "openid profile email offline_access api.connectors.read api.connectors.invoke";
        let auth_url = format!(
            "https://auth.openai.com/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator={}",
            percent_encode_component(CODEX_OAUTH_CLIENT_ID),
            percent_encode_component(&redirect_uri),
            percent_encode_component(scope),
            percent_encode_component(&oauth_state),
            percent_encode_component(&code_challenge),
            percent_encode_component(refract_upstream::profile::CODEX_ORIGINATOR),
        );
        (
            OAuthProvider::ChatGptCodex,
            redirect_uri,
            auth_url,
            CODEX_TOKEN_URL.to_string(),
            CODEX_BASE_URL.to_string(),
            CODEX_OAUTH_CLIENT_ID.to_string(),
        )
    };

    let sess = OAuthPkceSession {
        owner_tenant_id,
        session_id: session_id.clone(),
        state: oauth_state,
        code_verifier,
        client_id: client_id.clone(),
        redirect_uri: redirect_uri.clone(),
        token_url: token_url.clone(),
        provider,
        proxy_id: req.proxy_id.filter(|s| !s.trim().is_empty()),
        created_at: Utc::now(),
    };
    {
        let mut sessions = state.oauth_sessions.lock().expect("oauth_sessions lock");
        let cutoff = Utc::now() - chrono::Duration::minutes(30);
        sessions.retain(|_, session| session.created_at > cutoff);
        sessions.insert(session_id.clone(), sess);
    }

    Json(json!({
        "session_id": session_id,
        "auth_url": auth_url,
        "redirect_uri": redirect_uri,
        "token_url": token_url,
        "client_id": client_id,
        "default_base_url": default_base_url,
        "provider": provider,
    }))
    .into_response()
}

fn extract_oauth_code_and_state(raw: &str) -> (Option<String>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    if let Some((_, mut query)) = trimmed.split_once('?') {
        if let Some((q_part, _frag)) = query.split_once('#')
            && q_part.contains("code=")
        {
            query = q_part;
        }
        let mut parsed_code: Option<String> = None;
        let mut parsed_state: Option<String> = None;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "code" {
                    let clean = decode_percent_utf8(v);
                    if !clean.is_empty() {
                        parsed_code = Some(clean);
                    }
                } else if k == "state" {
                    let clean = decode_percent_utf8(v);
                    if !clean.is_empty() {
                        parsed_state = Some(clean);
                    }
                }
            }
        }
        if let Some(c) = parsed_code {
            if let Some((pure_code, frag_state)) = c.split_once('#') {
                return (
                    Some(pure_code.trim().to_string()),
                    parsed_state.or_else(|| {
                        let fs = frag_state.trim();
                        if fs.is_empty() {
                            None
                        } else {
                            Some(fs.to_string())
                        }
                    }),
                );
            }
            return (Some(c), parsed_state);
        }
    }
    if let Some((code_part, state_part)) = trimmed.split_once('#') {
        let c = code_part.trim();
        let s = state_part.trim();
        return (
            (!c.is_empty()).then(|| c.to_string()),
            (!s.is_empty()).then(|| s.to_string()),
        );
    }
    (Some(trimmed.to_string()), None)
}

#[derive(Deserialize)]
struct OAuthExchangeReq {
    session_id: String,
    callback_input: String,
}

async fn admin_oauth_generate_url(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthGenerateUrlReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    oauth_generate_url_inner(state, req, None).await
}

async fn oauth_exchange_inner(
    state: AppState,
    req: OAuthExchangeReq,
    owner_tenant_id: Option<Uuid>,
) -> Response {
    let sess = {
        state
            .oauth_sessions
            .lock()
            .expect("oauth_sessions lock")
            .get(&req.session_id)
            .filter(|session| session.owner_tenant_id == owner_tenant_id
                && session.created_at > Utc::now() - chrono::Duration::minutes(10))
            .cloned()
    };
    let Some(sess) = sess else {
        return error_to_http_response(
            &CanonicalError::bad_request("OAuth 授权会话不存在或已过期，请重新生成授权链接"),
            Protocol::OpenAiChat,
        );
    };

    let (maybe_code, maybe_state) = extract_oauth_code_and_state(&req.callback_input);
    let Some(code) = maybe_code else {
        return error_to_http_response(
            &CanonicalError::bad_request("请粘贴回调链接或授权码 Code"),
            Protocol::OpenAiChat,
        );
    };
    if maybe_state.as_deref().is_some_and(|value| value != sess.state) {
        return error_to_http_response(
            &CanonicalError::bad_request("OAuth 回调状态不匹配，请重新授权"),
            Protocol::OpenAiChat,
        );
    }
    let proxy_cfg = if let Some(ref pid) = sess.proxy_id {
        let guard = state.records.read().await;
        guard
            .managed_proxies
            .iter()
            .find(|p| &p.id == pid)
            .map(resolve_proxy_config_for_record)
            .unwrap_or_default()
    } else {
        AccountProxyConfig::Direct
    };
    let client = match if owner_tenant_id.is_some() {
        state.clients.client_for_public().await
    } else {
        state.clients.client_for_oauth(&proxy_cfg).await
    } {
        Ok(c) => c,
        Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
    };

    // An authorization code is single-use. Claim the session before sending
    // the exchange so concurrent submissions cannot redeem it twice.
    let claimed = {
        let mut sessions = state.oauth_sessions.lock().expect("oauth_sessions lock");
        sessions
            .get(&req.session_id)
            .is_some_and(|session| session.owner_tenant_id == owner_tenant_id
                && session.created_at > Utc::now() - chrono::Duration::minutes(10))
            && sessions.remove(&req.session_id).is_some()
    };
    if !claimed {
        return error_to_http_response(
            &CanonicalError::bad_request("OAuth 授权会话不存在或已过期，请重新生成授权链接"),
            Protocol::OpenAiChat,
        );
    }

    if sess.provider == OAuthProvider::Antigravity {
        return antigravity_exchange_response(&client, &sess, &code).await;
    }
    if sess.provider == OAuthProvider::Claude {
        let (claude_code, _) = refract_upstream::auth::parse_claude_authorization_code(&req.callback_input);
        let code = if claude_code.is_empty() { code } else { claude_code };
        return claude_exchange_response(&client, &sess, &code).await;
    }

    let form_body = [
        ("grant_type", "authorization_code"),
        ("client_id", sess.client_id.as_str()),
        ("code", code.as_str()),
        ("redirect_uri", sess.redirect_uri.as_str()),
        ("code_verifier", sess.code_verifier.as_str()),
    ];
    let resp = match client.post(&sess.token_url)
        .header("Accept", "application/json")
        .header("User-Agent", current_codex_user_agent())
        .header("Originator", CODEX_ORIGINATOR)
        .form(&form_body)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    format!("交换 OAuth 令牌请求失败: {e}"),
                ),
                Protocol::OpenAiChat,
            );
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return error_to_http_response(
            &CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                status.as_u16(),
                format!("OAuth 令牌交换返回 {status}: {text}"),
            ),
            Protocol::OpenAiChat,
        );
    }

    let val: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            return error_to_http_response(
                &CanonicalError::codec(format!("OAuth 响应 JSON 解析失败: {e}")),
                Protocol::OpenAiChat,
            );
        }
    };
    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if access_token.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("OAuth 响应未包含有效的 access_token"),
            Protocol::OpenAiChat,
        );
    }
    let refresh_token = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_in = val
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(3600);
    let expires_at_epoch_secs = Utc::now().timestamp() + expires_in;
    let (jwt_acc, jwt_email, jwt_plan) = val
        .get("id_token")
        .and_then(Value::as_str)
        .map(extract_openai_jwt_claims)
        .unwrap_or((None, None, None));
    let (atk_acc, atk_email, atk_plan) = extract_openai_jwt_claims(&access_token);
    let account_id = val
        .get("account")
        .and_then(|a| a.get("uuid"))
        .and_then(Value::as_str)
        .or_else(|| val.get("account_id").and_then(Value::as_str))
        .map(str::to_string)
        .or(jwt_acc)
        .or(atk_acc);
    let mut plan_type = jwt_plan.or(atk_plan);
    let mut email = val
        .get("account")
        .and_then(|a| a.get("email_address"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(jwt_email)
        .or(atk_email);
    let mut subscription_expires_at = None;
    if sess.token_url == CODEX_TOKEN_URL {
        let (ep, ee, es) = enrich_openai_oauth_metadata(
            &client,
            &access_token,
            account_id.as_deref(),
            plan_type.as_deref(),
            email.as_deref(),
        )
        .await;
        plan_type = ep.or(plan_type);
        email = ee.or(email);
        subscription_expires_at = es;
    }
    Json(json!({
        "access_token": access_token,
        "refresh_token": refresh_token,
        "expires_at_epoch_secs": expires_at_epoch_secs,
        "token_url": sess.token_url,
        "client_id": sess.client_id,
        "account_id": account_id,
        "email": email,
        "plan_type": plan_type,
        "subscription_expires_at": subscription_expires_at,
        "default_base_url": CODEX_BASE_URL,
    }))
    .into_response()
}

/// Completes a Claude subscription login. The console hands back `code#state`, so
/// the caller may paste either the bare callback value or a full callback URL.
async fn claude_exchange_response(
    client: &reqwest::Client,
    sess: &OAuthPkceSession,
    code: &str,
) -> Response {
    let bundle = match refract_upstream::auth::claude_exchange_code(
        client,
        code,
        &sess.code_verifier,
        &sess.state,
    )
    .await
    {
        Ok(bundle) => bundle,
        Err(error) => return error_to_http_response(&error, Protocol::AnthropicMessages),
    };
    let expires_at_epoch_secs = Utc::now().timestamp() + bundle.expires_in.unwrap_or(3600).max(60);
    Json(json!({
        "access_token": bundle.access_token,
        "refresh_token": bundle.refresh_token.unwrap_or_default(),
        "expires_at_epoch_secs": expires_at_epoch_secs,
        "token_url": sess.token_url,
        "client_id": sess.client_id,
        "account_id": Value::Null,
        "email": Value::Null,
        "plan_type": Value::Null,
        "subscription_expires_at": Value::Null,
        "scope": bundle.scope,
        "default_base_url": "https://api.anthropic.com",
    }))
    .into_response()
}

/// Refreshes a Claude subscription token with the CLI's JSON refresh shape.
async fn claude_refresh_response(
    client: &reqwest::Client,
    refresh_token: &str,
    client_id: &str,
) -> Response {
    let scope = refract_upstream::auth::claude_refresh_scope("");
    let resp = match refract_upstream::auth::claude_refresh_request(
        client,
        refract_upstream::auth::CLAUDE_TOKEN_URL,
        refresh_token,
        Some(client_id),
        &scope,
    )
    .timeout(std::time::Duration::from_secs(20))
    .send()
    .await
    {
        Ok(resp) => resp,
        Err(error) => {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    format!("Claude OAuth 刷新请求失败: {error}"),
                ),
                Protocol::AnthropicMessages,
            );
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return error_to_http_response(
            &CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
                status.as_u16(),
                format!("Claude OAuth 刷新返回 {status}: {text}"),
            ),
            Protocol::AnthropicMessages,
        );
    }
    let bundle: refract_upstream::auth::ClaudeTokenBundle = match serde_json::from_str(&text) {
        Ok(bundle) => bundle,
        Err(error) => {
            return error_to_http_response(
                &CanonicalError::codec(format!("Claude OAuth 响应解析失败: {error}")),
                Protocol::AnthropicMessages,
            );
        }
    };
    if bundle.access_token.trim().is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("Claude OAuth 响应未包含有效的 access_token"),
            Protocol::AnthropicMessages,
        );
    }
    let next_refresh_token = bundle
        .refresh_token
        .filter(|token| !token.trim().is_empty())
        .unwrap_or_else(|| refresh_token.trim().to_string());
    Json(json!({
        "access_token": bundle.access_token,
        "refresh_token": next_refresh_token,
        "expires_at_epoch_secs": Utc::now().timestamp() + bundle.expires_in.unwrap_or(3600).max(60),
        "token_url": refract_upstream::auth::CLAUDE_TOKEN_URL,
        "client_id": client_id,
        "account_id": Value::Null,
        "email": Value::Null,
        "plan_type": Value::Null,
        "subscription_expires_at": Value::Null,
        "scope": bundle.scope,
        "default_base_url": "https://api.anthropic.com",
    }))
    .into_response()
}

/// Completes the Antigravity Google login: token exchange, Google account email,
/// `loadCodeAssist` project discovery (with onboarding fallback) and the privacy
/// handshake, returning everything the account credential needs.
async fn antigravity_exchange_response(
    client: &reqwest::Client,
    sess: &OAuthPkceSession,
    code: &str,
) -> Response {
    let bundle = match refract_upstream::antigravity::exchange_code(
        client,
        code,
        &sess.code_verifier,
    )
    .await
    {
        Ok(bundle) => bundle,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let device = refract_upstream::antigravity::default_device();
    let email = refract_upstream::antigravity::fetch_email(client, &bundle.access_token).await;
    // Project discovery is best effort, mirroring LinkSyncx: a slow or broken
    // loadCodeAssist must not throw away a freshly issued token. The periodic
    // refresh fills the project in later once upstream recovers.
    let discovery = match refract_upstream::antigravity::discover_project(
        client,
        &bundle.access_token,
        device,
    )
    .await
    {
        Ok(discovery) => Some(discovery),
        Err(error) => {
            tracing::warn!(%error, "Antigravity 项目发现失败，先创建账号稍后补齐 project_id");
            None
        }
    };
    // Privacy is best effort: a failed handshake must not block account creation.
    if let Some(discovery) = discovery.as_ref() {
        let _ = refract_upstream::antigravity::ensure_privacy(
            client,
            &bundle.access_token,
            &discovery.project_id,
            device,
        )
        .await;
    }
    let expires_at_epoch_secs = Utc::now().timestamp() + bundle.expires_in.max(60);
    Json(json!({
        "access_token": bundle.access_token,
        "refresh_token": bundle.refresh_token,
        "expires_at_epoch_secs": expires_at_epoch_secs,
        "token_url": sess.token_url,
        "client_id": sess.client_id,
        "account_id": Value::Null,
        "email": email,
        "plan_type": discovery.as_ref().and_then(|value| value.plan_type.clone()),
        "subscription_status": discovery.as_ref().and_then(|value| value.subscription_status.clone()),
        "subscription_error": discovery.as_ref().and_then(|value| value.subscription_error.clone()),
        "subscription_expires_at": Value::Null,
        "project_id": discovery.as_ref().map(|value| value.project_id.clone()),
        "project_id_missing": discovery.is_none(),
        "device_os": device.os,
        "device_arch": device.arch,
        "default_base_url": refract_upstream::antigravity::PROD_BASE_URL,
    }))
    .into_response()
}

/// One `retrieveUserQuotaSummary` bucket, normalized for the 5h/weekly view.
struct AntigravityBucket<'a> {
    value: &'a Value,
}

impl AntigravityBucket<'_> {
    /// `5h` or `weekly`; other windows (credits, monthly) are not surfaced here.
    fn window(&self) -> Option<&'static str> {
        let raw = self.value.get("window").and_then(Value::as_str)?.trim().to_ascii_lowercase();
        match raw.as_str() {
            "5h" | "5_hour" | "5-hour" | "5hour" | "five_hour" => Some("5h"),
            "weekly" | "7d" | "7-day" | "7day" | "week" => Some("weekly"),
            _ => None,
        }
    }

    /// Upstream reports `remainingFraction` (0..1); the panel wants a used percent.
    fn used_pct(&self) -> Option<f64> {
        let remaining = self.value.get("remainingFraction").and_then(Value::as_f64)?;
        Some(((1.0 - remaining.clamp(0.0, 1.0)) * 100.0).max(0.0))
    }

    fn reset_at(&self) -> Option<DateTime<Utc>> {
        self.value
            .get("resetTime")
            .and_then(Value::as_str)
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| dt.with_timezone(&Utc))
    }
}

fn collect_antigravity_buckets(summary: &Value) -> Vec<AntigravityBucket<'_>> {
    let mut out = Vec::new();
    if let Some(list) = summary.get("buckets").and_then(Value::as_array) {
        out.extend(list.iter().map(|value| AntigravityBucket { value }));
    }
    if let Some(groups) = summary.get("groups").and_then(Value::as_array) {
        for group in groups {
            if let Some(list) = group.get("buckets").and_then(Value::as_array) {
                out.extend(list.iter().map(|value| AntigravityBucket { value }));
            }
        }
    }
    out
}

fn is_chatgpt_account_deactivated(obj: &Value) -> bool {
    for key in ["deactivated", "is_deactivated", "disabled", "is_disabled"] {
        if obj.get(key).and_then(Value::as_bool) == Some(true) {
            return true;
        }
    }
    for key in ["deactivated_at", "disabled_at", "deleted_at"] {
        if obj
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return true;
        }
    }
    for key in ["status", "state"] {
        if let Some(val) = obj.get(key).and_then(Value::as_str)
            && matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "deactivated" | "disabled" | "deleted" | "inactive" | "suspended"
            )
        {
            return true;
        }
    }
    false
}

fn extract_chatgpt_entitlement_expires_at(acct: &Value) -> Option<String> {
    acct.get("entitlement")
        .and_then(|e| e.get("expires_at"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_chatgpt_plan_type(acct: &Value) -> Option<String> {
    acct.get("account")
        .and_then(|a| a.get("plan_type"))
        .and_then(Value::as_str)
        .or_else(|| {
            acct.get("entitlement")
                .and_then(|e| e.get("subscription_plan"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn chatgpt_account_object_id(acct: &Value, fallback_key: &str) -> String {
    acct.get("account")
        .and_then(|a| a.get("account_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_key.trim())
        .to_string()
}

fn is_usable_chatgpt_account_candidate(acct: &Value, now: DateTime<Utc>) -> bool {
    if acct.is_null() || is_chatgpt_account_deactivated(acct) {
        return false;
    }
    if acct
        .get("account")
        .is_some_and(is_chatgpt_account_deactivated)
    {
        return false;
    }
    if let Some(ea) = extract_chatgpt_entitlement_expires_at(acct)
        && let Ok(dt) = DateTime::parse_from_rfc3339(&ea)
    {
        return dt.with_timezone(&Utc) > now;
    }
    true
}

async fn enrich_openai_oauth_metadata(
    client: &reqwest::Client,
    access_token: &str,
    account_id: Option<&str>,
    current_plan: Option<&str>,
    current_email: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    let mut plan_type = current_plan
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut email = current_email
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut sub_expires_at: Option<String> = None;

    if access_token.trim().is_empty() {
        return (plan_type, email, sub_expires_at);
    }

    let org_id = extract_openai_jwt_org_id(access_token);
    let mut force_sub_lookup = false;

    if let Ok(resp) = client
        .get("https://chatgpt.com/backend-api/accounts/check/v4-2023-04-27")
        .bearer_auth(access_token)
        .header("Origin", "https://chatgpt.com")
        .header("Referer", "https://chatgpt.com/")
        .header("Accept", "application/json")
        .header("User-Agent", current_codex_user_agent())
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        && resp.status().is_success()
        && let Ok(val) = resp.json::<Value>().await
        && let Some(accounts) = val.get("accounts").and_then(Value::as_object)
    {
        let now = Utc::now();
        let mut matched: Option<(String, Option<String>, String, Option<String>)> = None;
        for lookup in [org_id.as_deref(), account_id].into_iter().flatten() {
            if let Some(acct) = accounts.get(lookup)
                && is_usable_chatgpt_account_candidate(acct, now)
                && let Some(pt) = extract_chatgpt_plan_type(acct)
            {
                let ea = extract_chatgpt_entitlement_expires_at(acct);
                let aid = chatgpt_account_object_id(acct, lookup);
                let em = acct
                    .pointer("/account/email")
                    .or_else(|| acct.pointer("/user/email"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                matched = Some((pt, ea, aid, em));
                break;
            }
        }
        if matched.is_none() {
            let mut default_c = None;
            let mut paid_c = None;
            let mut any_c = None;
            for (k, acct) in accounts {
                if !is_usable_chatgpt_account_candidate(acct, now) {
                    continue;
                }
                let Some(pt) = extract_chatgpt_plan_type(acct) else {
                    continue;
                };
                let ea = extract_chatgpt_entitlement_expires_at(acct);
                let aid = chatgpt_account_object_id(acct, k);
                let em = acct
                    .pointer("/account/email")
                    .or_else(|| acct.pointer("/user/email"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if any_c.is_none() {
                    any_c = Some((pt.clone(), ea.clone(), aid.clone(), em.clone()));
                }
                if acct
                    .pointer("/account/is_default")
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    default_c = Some((pt.clone(), ea.clone(), aid.clone(), em.clone()));
                }
                if !pt.eq_ignore_ascii_case("free") && paid_c.is_none() {
                    paid_c = Some((pt, ea, aid, em));
                }
            }
            matched = default_c.or(paid_c).or(any_c);
        }

        if let Some((cand_plan, cand_exp, cand_aid, cand_email)) = matched {
            let applied_plan = plan_type.is_none();
            if applied_plan {
                plan_type = Some(cand_plan);
            }
            if email.is_none() {
                email = cand_email;
            }
            if let Some(exp) = cand_exp {
                let belongs = match account_id.map(str::trim).filter(|s| !s.is_empty()) {
                    Some(pid) if !cand_aid.is_empty() => pid.eq_ignore_ascii_case(&cand_aid),
                    _ => true,
                };
                if applied_plan || belongs {
                    sub_expires_at = Some(exp);
                } else {
                    force_sub_lookup = true;
                }
            }
        }
    }

    if sub_expires_at.is_none() || force_sub_lookup {
        let sub_acct_id = account_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(org_id);
        if let Some(aid) = sub_acct_id
            && let Ok(resp) = client
                .get("https://chatgpt.com/backend-api/subscriptions")
                .query(&[("account_id", aid.as_str())])
                .bearer_auth(access_token)
                .header("Origin", "https://chatgpt.com")
                .header("Referer", "https://chatgpt.com/")
                .header("Accept", "application/json")
                .header("User-Agent", current_codex_user_agent())
                .timeout(std::time::Duration::from_secs(12))
                .send()
                .await
            && resp.status().is_success()
            && let Ok(val) = resp.json::<Value>().await
        {
            if let Some(au) = val
                .get("active_until")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && DateTime::parse_from_rfc3339(au).is_ok()
            {
                sub_expires_at = Some(au.to_string());
            }
            if plan_type.is_none()
                && let Some(pt) = val
                    .get("plan_type")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                plan_type = Some(pt.to_string());
            }
        }
    }

    (plan_type, email, sub_expires_at)
}

#[derive(Deserialize)]
struct OAuthRefreshTokenExchangeReq {
    platform: String,
    refresh_token: String,
    proxy_id: Option<String>,
    client_id: Option<String>,
    token_url: Option<String>,
}

/// Exchanges an Antigravity refresh token and re-runs project discovery, so a
/// pasted refresh token yields the same credential a full browser login produces.
async fn antigravity_refresh_response(
    client: &reqwest::Client,
    refresh_token: &str,
    client_id: &str,
) -> Response {
    let bundle = match refract_upstream::antigravity::refresh_access_token(client, refresh_token)
        .await
    {
        Ok(bundle) => bundle,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    let device = refract_upstream::antigravity::default_device();
    let email = refract_upstream::antigravity::fetch_email(client, &bundle.access_token).await;
    let discovery = match refract_upstream::antigravity::discover_project(
        client,
        &bundle.access_token,
        device,
    )
    .await
    {
        Ok(discovery) => Some(discovery),
        Err(error) => {
            tracing::warn!(%error, "Antigravity 刷新后项目发现失败，沿用旧的 project_id");
            None
        }
    };
    // LinkSyncx `ValidateRefreshToken` also re-applies the privacy handshake on
    // this path, so pasting a refresh token cannot leave telemetry enabled.
    if let Some(project_id) = discovery.as_ref().map(|value| value.project_id.as_str()) {
        let _ = refract_upstream::antigravity::ensure_privacy(
            client,
            &bundle.access_token,
            project_id,
            device,
        )
        .await;
    }
    let next_refresh_token = if bundle.refresh_token.trim().is_empty() {
        refresh_token.trim().to_string()
    } else {
        bundle.refresh_token
    };
    let expires_at_epoch_secs = Utc::now().timestamp() + bundle.expires_in.max(60);
    Json(json!({
        "access_token": bundle.access_token,
        "refresh_token": next_refresh_token,
        "expires_at_epoch_secs": expires_at_epoch_secs,
        "token_url": refract_upstream::antigravity::TOKEN_URL,
        "client_id": client_id,
        "account_id": Value::Null,
        "email": email,
        "plan_type": discovery.as_ref().and_then(|value| value.plan_type.clone()),
        "subscription_status": discovery.as_ref().and_then(|value| value.subscription_status.clone()),
        "subscription_error": discovery.as_ref().and_then(|value| value.subscription_error.clone()),
        "subscription_expires_at": Value::Null,
        "project_id": discovery.as_ref().map(|value| value.project_id.clone()),
        "project_id_missing": discovery.is_none(),
        "device_os": device.os,
        "device_arch": device.arch,
        "default_base_url": refract_upstream::antigravity::PROD_BASE_URL,
    }))
    .into_response()
}

async fn oauth_refresh_token_inner(
    state: AppState,
    req: OAuthRefreshTokenExchangeReq,
    public_only: bool,
) -> Response {
    let rt = req.refresh_token.trim();
    if rt.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("请填写有效的 Refresh Token"),
            Protocol::OpenAiChat,
        );
    }
    let plat = req.platform.trim().to_ascii_lowercase();
    if let Err(error) = validate_oauth_entry(&plat, None) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let cid = req
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(CODEX_OAUTH_CLIENT_ID)
        .to_string();
    let tok_url = req
        .token_url
        .as_deref()
        .filter(|_| !public_only)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(CODEX_TOKEN_URL)
        .to_string();

    let proxy_cfg = if let Some(ref pid) = req.proxy_id.filter(|s| !s.trim().is_empty()) {
        let guard = state.records.read().await;
        guard
            .managed_proxies
            .iter()
            .find(|p| &p.id == pid)
            .map(resolve_proxy_config_for_record)
            .unwrap_or_default()
    } else {
        AccountProxyConfig::Direct
    };
    let client = match if public_only {
        state.clients.client_for_public().await
    } else {
        state.clients.client_for_oauth(&proxy_cfg).await
    } {
        Ok(c) => c,
        Err(e) => return error_to_http_response(&e, Protocol::OpenAiChat),
    };

    if matches!(plat.as_str(), "claude" | "anthropic") {
        let claude_client_id = req
            .client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(refract_upstream::auth::CLAUDE_OAUTH_CLIENT_ID)
            .to_string();
        return claude_refresh_response(&client, rt, &claude_client_id).await;
    }

    if matches!(plat.as_str(), "antigravity" | "cloud_code" | "cloudcode") {
        let (ag_client_id, _) = match refract_upstream::antigravity::oauth_client_credentials() {
            Ok(credentials) => credentials,
            Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
        };
        return antigravity_refresh_response(&client, rt, &ag_client_id).await;
    }

    let resp = match openai_refresh_request(&client, &tok_url, rt, Some(&cid))
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return error_to_http_response(
                &CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    format!("Refresh Token 兑换请求失败: {e}"),
                ),
                Protocol::OpenAiChat,
            );
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return error_to_http_response(
            &CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
                status.as_u16(),
                format!("Refresh Token 兑换失败 ({status}): {text}"),
            ),
            Protocol::OpenAiChat,
        );
    }
    let val: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            return error_to_http_response(
                &CanonicalError::codec(format!("OAuth 响应解析失败: {e}")),
                Protocol::OpenAiChat,
            );
        }
    };
    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if access_token.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("Refresh Token 未返回有效 access_token"),
            Protocol::OpenAiChat,
        );
    }
    let next_rt = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| rt.to_string());
    let expires_in = val.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
    let expires_at_epoch_secs = Utc::now().timestamp() + expires_in;
    let (jwt_acc, jwt_email, jwt_plan) = val
        .get("id_token")
        .and_then(Value::as_str)
        .map(extract_openai_jwt_claims)
        .unwrap_or((None, None, None));
    let (atk_acc, atk_email, atk_plan) = extract_openai_jwt_claims(&access_token);
    let account_id = val
        .get("account")
        .and_then(|a| a.get("uuid"))
        .and_then(Value::as_str)
        .or_else(|| val.get("account_id").and_then(Value::as_str))
        .map(str::to_string)
        .or(jwt_acc)
        .or(atk_acc);
    let mut email = val
        .get("account")
        .and_then(|a| a.get("email_address"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(jwt_email)
        .or(atk_email);
    let mut plan_type = jwt_plan.or(atk_plan);
    let mut subscription_expires_at = None;
    if tok_url == CODEX_TOKEN_URL {
        let (ep, ee, es) = enrich_openai_oauth_metadata(
            &client,
            &access_token,
            account_id.as_deref(),
            plan_type.as_deref(),
            email.as_deref(),
        )
        .await;
        plan_type = ep.or(plan_type);
        email = ee.or(email);
        subscription_expires_at = es;
    }

    Json(json!({
        "access_token": access_token,
        "refresh_token": next_rt,
        "expires_at_epoch_secs": expires_at_epoch_secs,
        "token_url": tok_url,
        "client_id": cid,
        "account_id": account_id,
        "email": email,
        "plan_type": plan_type,
        "subscription_expires_at": subscription_expires_at,
        "default_base_url": CODEX_BASE_URL,
    }))
    .into_response()
}

async fn admin_oauth_refresh_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthRefreshTokenExchangeReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    oauth_refresh_token_inner(state, req, false).await
}

async fn refresh_account_oauth_inner(state: AppState, id: String) -> Response {
    // `CredentialManager` takes the cross-replica refresh lease itself; taking
    // it here as well would make this replica look like a busy peer.
    let res = state.creds.force_refresh(&id).await;
    let updated = state.apply_oauth_refresh_updates().await;
    match res {
        Ok(mut tok) => {
            if let Some(AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                ..
            }) = state.creds.get(&id).await
            {
                let proxy_cfg = state
                    .records
                    .read()
                    .await
                    .accounts
                    .get(&id)
                    .map(|a| a.runtime.proxy.clone())
                    .unwrap_or_default();
                if let Ok(client) = state.clients.client_for(&proxy_cfg).await {
                    let (ep, ee, es) = enrich_openai_oauth_metadata(
                        &client,
                        &tok.access_token,
                        tok.account_id.as_deref(),
                        tok.plan_type.as_deref(),
                        tok.email.as_deref(),
                    )
                    .await;
                    let mut changed = false;
                    if tok.plan_type.is_none() && ep.is_some() {
                        tok.plan_type = ep;
                        changed = true;
                    }
                    if tok.email.is_none() && ee.is_some() {
                        tok.email = ee;
                        changed = true;
                    }
                    if es.is_some() && tok.subscription_expires_at != es {
                        tok.subscription_expires_at = es;
                        changed = true;
                    }
                    if changed {
                        state
                            .creds
                            .update_oauth_metadata(&id, OAuthProvider::ChatGptCodex, &tok)
                            .await;
                    }
                }
            }
            state.persist_site_state().await;
            Json(json!({
                "ok": true,
                "expires_at_epoch_secs": tok.expires_at_epoch_secs,
                "account_id": tok.account_id,
                "email": tok.email,
                "plan_type": tok.plan_type,
                "subscription_expires_at": tok.subscription_expires_at,
            }))
            .into_response()
        }
        Err(e) => {
            if updated {
                state.persist_site_state().await;
            }
            error_to_http_response(&e, Protocol::OpenAiChat)
        }
    }
}

async fn admin_refresh_account_oauth(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    refresh_account_oauth_inner(state, id).await
}

async fn admin_replace_oauth_credential(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(credential): Json<AccountCredential>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    if let Err(error) = validate_new_account_credential(Some(&credential)) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    let AccountCredential::OAuth { provider, state: ref token } = credential else {
        return error_to_http_response(&CanonicalError::bad_request("需要 OAuth 凭据"), Protocol::OpenAiChat);
    };
    if token.access_token.trim().is_empty() || token.expires_at_epoch_secs <= Utc::now().timestamp() {
        return error_to_http_response(&CanonicalError::bad_request("OAuth 凭据为空或已过期"), Protocol::OpenAiChat);
    }
    {
        let mut records = state.records.write().await;
        let Some(account) = records.accounts.get_mut(&id).filter(|account| {
            account.credential_kind == format!("oauth:{provider:?}")
        }) else {
            return error_to_http_response(&CanonicalError::bad_request("渠道不存在或 OAuth 平台不匹配"), Protocol::OpenAiChat);
        };
        state.creds.upsert(id.clone(), credential).await;
        account.oauth_quota = None;
        account.auth_error = None;
        if account.owner_tenant_id.is_none() {
            if account.enabled && state.router.get_account(&id).is_some_and(|slot| matches!(slot.health, AccountHealth::AuthExpired { .. })) {
                state.router.clear_account_blocks(&id);
            }
            state.sync_account_constraints_to_router(account);
        }
    }
    state.persist_site_state().await;
    Json(json!({ "ok": true })).into_response()
}

async fn probe_account_usage_inner(state: AppState, id: String) -> Response {
    match probe_account_usage_for_id(&state, &id).await {
        Ok(val) => Json(val).into_response(),
        Err(err) => error_to_http_response(&err, Protocol::OpenAiResponses),
    }
}

#[derive(Serialize)]
struct CodexResetCredits {
    available_count: u64,
    expirations: Vec<DateTime<Utc>>,
}

fn parse_codex_reset_credits(data: &Value) -> Option<CodexResetCredits> {
    let data = data.get("rate_limit_reset_credits").filter(|value| !value.is_null()).unwrap_or(data);
    let count = data.get("available_count").or_else(|| data.get("availableCount"))
        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.trim().parse().ok()));
    let list = data.as_array().or_else(|| {
        ["credits", "items", "data"].iter().find_map(|key| data.get(key)?.as_array())
    });
    let mut available = 0;
    let mut expirations = Vec::new();
    for credit in list.into_iter().flatten().filter(|credit| credit.is_object()) {
        let matches = |field: Option<&Value>, expected: &str| {
            field.and_then(Value::as_str).map(str::trim)
                .is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case(expected))
        };
        if !matches(credit.get("reset_type").or_else(|| credit.get("resetType")), "codex_rate_limits")
            || !matches(credit.get("status"), "available")
        {
            continue;
        }
        available += 1;
        if let Some(expiration) = credit.get("expires_at").or_else(|| credit.get("expiresAt"))
            .and_then(Value::as_str).and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        {
            expirations.push(expiration.with_timezone(&Utc));
        }
    }
    expirations.sort_unstable();
    let available_count = count.or_else(|| list.map(|_| available))?;
    Some(CodexResetCredits { available_count, expirations })
}

async fn query_codex_reset_credits(state: &AppState, id: &str) -> Result<CodexResetCredits, CanonicalError> {
    let proxy = state.records.read().await.accounts.get(id)
        .map(|account| account.runtime.proxy.clone())
        .ok_or_else(|| CanonicalError::bad_request("未找到对应账号"))?;
    if !matches!(state.creds.get(id).await, Some(AccountCredential::OAuth { provider: OAuthProvider::ChatGptCodex, .. })) {
        return Err(CanonicalError::bad_request("仅 Codex OAuth 账号支持查询重置次数"));
    }
    let headers = state.creds.resolve_auth_headers(id, Protocol::OpenAiResponses, false).await?;
    let client = state.clients.client_for(&proxy).await?;
    let mut upstream_status = None;
    for path in ["rate-limit-reset-credits", "usage"] {
        let mut request = client
            .get(format!("https://chatgpt.com/backend-api/wham/{path}"))
            .header("User-Agent", current_codex_user_agent())
            .header("Originator", "Codex Desktop")
            .header("OpenAI-Beta", "codex-1")
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(12));
        for (key, value) in &headers {
            request = request.header(key, value);
        }
        if let Ok(response) = request.send().await {
            upstream_status = Some(response.status());
            if response.status().is_success()
                && let Ok(data) = response.json::<Value>().await
                && let Some(credits) = parse_codex_reset_credits(&data)
            {
                return Ok(credits);
            }
        }
    }
    let message = match upstream_status {
        Some(status) if status.is_success() => "上游未返回 Codex 重置次数".to_string(),
        Some(status) => format!("查询 Codex 重置次数失败（HTTP {}）", status.as_u16()),
        None => "无法连接上游查询 Codex 重置次数".to_string(),
    };
    Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, message))
}

async fn admin_account_reset_credits(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    match query_codex_reset_credits(&state, &id).await {
        Ok(credits) => Json(credits).into_response(),
        Err(error) => error_to_http_response(&error, Protocol::OpenAiResponses),
    }
}

pub async fn probe_account_usage_for_id(state: &AppState, id: &str) -> Result<Value, CanonicalError> {
    let (acc, proxy_cfg) = {
        let guard = state.records.read().await;
        let Some(acc) = guard.accounts.get(id).cloned() else {
            return Err(CanonicalError::bad_request("未找到对应账号"));
        };
        (acc.clone(), acc.runtime.proxy)
    };

    let Some(cred) = state.creds.get(id).await else {
        return Err(CanonicalError::bad_request("未找到账号凭据"));
    };
    let AccountCredential::OAuth {
        provider,
        state: mut tok,
    } = cred
    else {
        return Err(CanonicalError::bad_request(
            "仅 OAuth 授权账号支持主动查询 5h/7d 窗口额度",
        ));
    };

    if tok.is_expiring_for(provider, Utc::now().timestamp()) && !tok.refresh_token.trim().is_empty() {
        match state.creds.force_refresh(id).await {
            Ok(refreshed) => tok = refreshed,
            Err(error) if provider == OAuthProvider::ChatGptCodex => return Err(error),
            Err(_) => {}
        }
    }

    let client = state.clients.client_for(&proxy_cfg).await?;
    let now = Utc::now();
    let mut quota = acc.oauth_quota.unwrap_or_default();

    let apply_window_sample =
        |pct_slot: &mut Option<u32>,
         reset_slot: &mut Option<DateTime<Utc>>,
         raw_pct: Option<f64>,
         raw_reset: Option<DateTime<Utc>>| {
            if let Some(p) = raw_pct {
                if p <= 0.0 {
                    *pct_slot = Some(0);
                    *reset_slot = None;
                } else {
                    *pct_slot = Some((p.clamp(0.0, 999.0).round() as u32).max(1));
                    *reset_slot = raw_reset.filter(|r| *r > now);
                }
            } else if let Some(r) = raw_reset {
                *reset_slot = (r > now).then_some(r);
            }
        };

    match provider {
        OAuthProvider::Claude => {
            let resp = client
                .get("https://api.anthropic.com/api/oauth/usage")
                .header("Authorization", format!("Bearer {}", tok.access_token))
                .header("anthropic-beta", "oauth-2025-04-20")
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .await
                .map_err(|e| {
                    CanonicalError::new(
                        ErrorKind::UpstreamUnavailable,
                        502,
                        format!("查询 Claude OAuth 额度失败: {e}"),
                    )
                })?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    status.as_u16(),
                    format!("Claude OAuth 额度查询返回 {status}: {text}"),
                ));
            }
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                quota.window_5h_absent = false;
                let u5 = val.pointer("/five_hour/utilization").and_then(Value::as_f64);
                let r5 = val
                    .pointer("/five_hour/resets_at")
                    .and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                apply_window_sample(
                    &mut quota.window_5h_used_pct,
                    &mut quota.window_5h_reset_at,
                    u5,
                    r5,
                );

                let u7 = val.pointer("/seven_day/utilization").and_then(Value::as_f64);
                let r7 = val
                    .pointer("/seven_day/resets_at")
                    .and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                apply_window_sample(
                    &mut quota.window_7d_used_pct,
                    &mut quota.window_7d_reset_at,
                    u7,
                    r7,
                );
            }
        }
        OAuthProvider::ChatGptCodex => {
            let query_usage = |token: &refract_upstream::OAuthTokenState| {
                let mut request = client
                    .get("https://chatgpt.com/backend-api/wham/usage")
                    .bearer_auth(&token.access_token)
                    .header("User-Agent", current_codex_user_agent())
                    .header("Originator", "Codex Desktop")
                    .header("OpenAI-Beta", "codex-1")
                    .header("Accept", "application/json")
                    .timeout(std::time::Duration::from_secs(15));
                if let Some(ref account_id) = token.account_id {
                    request = request.header("ChatGPT-Account-Id", account_id);
                }
                request.send()
            };
            let unavailable = |_| CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, "查询 Codex 额度失败");
            let mut resp = query_usage(&tok).await.map_err(unavailable)?;
            if resp.status() == StatusCode::UNAUTHORIZED
                && state.creds.refresh_after_unauthorized(id, &tok.access_token).await?
                && let Some(AccountCredential::OAuth { provider: OAuthProvider::ChatGptCodex, state: refreshed }) =
                    state.creds.get(id).await
            {
                resp = query_usage(&refreshed).await.map_err(unavailable)?;
            }
            let status = resp.status();
            if !status.is_success() {
                return Err(CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    status.as_u16(),
                    format!("Codex /wham/usage 返回 {status}"),
                ));
            }
            let text = resp.text().await.unwrap_or_default();
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                let rate_limit = val.get("rate_limit").unwrap_or(&val);
                let parse_win = |win: &Value| -> (Option<f64>, Option<DateTime<Utc>>) {
                    let pct = win.get("used_percent").and_then(Value::as_f64);
                    let reset = win
                        .get("reset_at")
                        .and_then(|v| {
                            v.as_i64()
                                .or_else(|| v.as_f64().map(|f| f as i64))
                                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
                                .or_else(|| {
                                    v.as_str()
                                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                        .map(|d| d.with_timezone(&Utc))
                                })
                        })
                        .or_else(|| {
                            win.get("reset_after_seconds")
                                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
                                .map(|s| now + chrono::Duration::seconds(s.max(0)))
                        });
                    (pct, reset)
                };

                let pri_opt = rate_limit.get("primary_window").filter(|v| !v.is_null());
                let sec_opt = rate_limit.get("secondary_window").filter(|v| !v.is_null());

                let pri_secs = pri_opt.and_then(|w| {
                    w.get("limit_window_seconds")
                        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
                });
                let only_weekly_window =
                    pri_opt.is_some() && sec_opt.is_none() && pri_secs.is_some_and(|s| s >= 86_400);
                if only_weekly_window {
                    quota.window_5h_absent = true;
                    quota.window_5h_used_pct = None;
                    quota.window_5h_reset_at = None;
                } else if pri_opt.is_some() || sec_opt.is_some() {
                    quota.window_5h_absent = false;
                }

                let mut apply_wham_window =
                    |win: &Value, is_primary_fallback: bool| {
                        let (pct, reset) = parse_win(win);
                        let secs = win
                            .get("limit_window_seconds")
                            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
                        let is_7d = match secs {
                            Some(s) if s >= 86_400 => true,
                            Some(s) if s > 0 && s <= 21_600 => false,
                            _ => !is_primary_fallback,
                        };
                        if is_7d {
                            apply_window_sample(
                                &mut quota.window_7d_used_pct,
                                &mut quota.window_7d_reset_at,
                                pct,
                                reset,
                            );
                        } else {
                            apply_window_sample(
                                &mut quota.window_5h_used_pct,
                                &mut quota.window_5h_reset_at,
                                pct,
                                reset,
                            );
                        }
                    };
                if let Some(pri) = pri_opt {
                    apply_wham_window(pri, true);
                }
                if let Some(sec) = sec_opt {
                    apply_wham_window(sec, false);
                }
            }
            let (ep, ee, es) = enrich_openai_oauth_metadata(
                &client,
                &tok.access_token,
                tok.account_id.as_deref(),
                tok.plan_type.as_deref(),
                tok.email.as_deref(),
            )
            .await;
            let mut cred_changed = false;
            if tok.plan_type.is_none() && ep.is_some() {
                tok.plan_type = ep;
                cred_changed = true;
            }
            if tok.email.is_none() && ee.is_some() {
                tok.email = ee;
                cred_changed = true;
            }
            if es.is_some() && tok.subscription_expires_at != es {
                tok.subscription_expires_at = es;
                cred_changed = true;
            }
            if cred_changed {
                state
                    .creds
                    .update_oauth_metadata(id, OAuthProvider::ChatGptCodex, &tok)
                    .await;
            }
        }
        OAuthProvider::Gemini => {
            return Ok(json!({ "ok": true, "oauth_quota": quota.normalized_for_display(now) }));
        }
        OAuthProvider::Antigravity => {
            let Some(context) = refract_upstream::AntigravityContext::from_parts(
                tok.project_id.as_deref(),
                tok.device_os.as_deref(),
                tok.device_arch.as_deref(),
            ) else {
                return Err(CanonicalError::bad_request(
                    "该账号尚未完成项目发现，请重新登录授权",
                ));
            };
            let summary = refract_upstream::antigravity::retrieve_quota_summary(
                &client,
                &tok.access_token,
                &context.project_id,
                context.device,
            )
            .await?;
            let buckets = collect_antigravity_buckets(&summary);
            if buckets.is_empty() {
                return Err(CanonicalError::new(
                    ErrorKind::UpstreamUnavailable,
                    502,
                    "Antigravity 额度接口未返回任何窗口",
                ));
            }
            let mut has_5h = false;
            let mut has_7d = false;
            for bucket in &buckets {
                let Some(window) = bucket.window() else { continue };
                let Some(used_pct) = bucket.used_pct() else { continue };
                let reset = bucket.reset_at();
                if window == "5h" {
                    has_5h = true;
                    apply_window_sample(
                        &mut quota.window_5h_used_pct,
                        &mut quota.window_5h_reset_at,
                        Some(used_pct),
                        reset,
                    );
                } else if window == "weekly" {
                    has_7d = true;
                    apply_window_sample(
                        &mut quota.window_7d_used_pct,
                        &mut quota.window_7d_reset_at,
                        Some(used_pct),
                        reset,
                    );
                }
            }
            quota.window_5h_absent = !has_5h;
            if !has_7d {
                quota.window_7d_used_pct = None;
                quota.window_7d_reset_at = None;
            }
            if tok.plan_type.is_none()
                && let Some(plan) = summary
                    .get("tier")
                    .and_then(Value::as_str)
                    .and_then(refract_upstream::antigravity::plan_type_from_tier)
            {
                tok.plan_type = Some(plan);
                state
                    .creds
                    .update_oauth_metadata(id, OAuthProvider::Antigravity, &tok)
                    .await;
            }
        }
    }

    quota.updated_at = Some(now);
    let normalized = quota.normalized_for_display(now);
    {
        let mut guard = state.records.write().await;
        if !matches!(state.creds.get(id).await, Some(AccountCredential::OAuth { state: current, .. }) if current.access_token == tok.access_token && current.refresh_token == tok.refresh_token) {
            return Err(CanonicalError::bad_request("渠道授权已更新，请重新查询额度"));
        }
        if let Some(rec) = guard.accounts.get_mut(id) {
            rec.oauth_quota = Some(normalized.clone());
            if rec.owner_tenant_id.is_none() {
                state.sync_account_constraints_to_router(rec);
            }
            if provider == OAuthProvider::ChatGptCodex {
                let expires = parse_subscription_expiry(tok.subscription_expires_at.as_deref());
                crate::subscription_cost::sync_periods(&mut guard.subscription_costs, id, None, expires, now);
            }
        }
    }
    state.persist_site_state().await;
    Ok(json!({
        "ok": true,
        "oauth_quota": normalized,
        "oauth_subscription_expires_at": tok.subscription_expires_at,
        "oauth_plan_type": tok.plan_type,
        "oauth_email": tok.email,
    }))
}

async fn admin_probe_account_usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    probe_account_usage_inner(state, id).await
}

async fn admin_oauth_exchange(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthExchangeReq>,
) -> Response {
    if let Err(r) = check_admin(&state, &headers).await {
        return r;
    }
    oauth_exchange_inner(state, req, None).await
}

async fn require_self_account_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(refract_store::ApiKeySnapshot, TenantRecord), Response> {
    let snap = resolve_console_snapshot(state, headers).await?;
    let guard = state.records.read().await;
    let Some(tenant) = guard.tenants.get(&snap.tenant_id).cloned() else {
        return Err(error_to_http_response(
            &CanonicalError::new(ErrorKind::Unauthorized, 401, "未找到对应用户账号"),
            Protocol::OpenAiChat,
        ));
    };
    if !tenant.active {
        return Err(error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "账号已被禁用"),
            Protocol::OpenAiChat,
        ));
    }
    if !tenant.allow_self_accounts {
        return Err(error_to_http_response(
            &CanonicalError::new(
                ErrorKind::Forbidden,
                403,
                "管理员尚未为您开启「自建账号」权限，如需使用请联系管理员开通",
            ),
            Protocol::OpenAiChat,
        ));
    }
    Ok((snap, tenant))
}

fn account_members_response(records: &crate::state::LocalRuntimeRecords, account_id: &str, owner: Uuid) -> Response {
    let Some(account) = records.accounts.get(account_id).filter(|account| account.owner_tenant_id == Some(owner)) else {
        return error_to_http_response(&CanonicalError::new(ErrorKind::Forbidden, 403, "只有账号所有者可以管理使用者"), Protocol::OpenAiChat);
    };
    let items: Vec<_> = account.member_tenant_ids.iter().filter_map(|id| records.tenants.get(id))
        .map(|tenant| json!({"id": tenant.id, "username": tenant.username, "available": tenant.active && tenant.allow_self_accounts}))
        .collect();
    Json(json!({"items": items})).into_response()
}

async fn user_list_account_members(State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let (_, owner) = match require_self_account_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let records = state.records.read().await;
    account_members_response(&records, &id, owner.id)
}

#[derive(Deserialize)]
struct AddAccountMember { identifier: String }

async fn user_add_account_member(
    State(state): State<AppState>, Path(id): Path<String>, headers: HeaderMap, Json(req): Json<AddAccountMember>,
) -> Response {
    let (_, owner) = match require_self_account_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let identifier = req.identifier.trim();
    if identifier.is_empty() || identifier.len() > 254 {
        return error_to_http_response(&CanonicalError::bad_request("请输入完整的用户名或邮箱"), Protocol::OpenAiChat);
    }
    {
        let mut records = state.records.write().await;
        if records.accounts.get(&id).is_none_or(|account| account.owner_tenant_id != Some(owner.id)) {
            return account_members_response(&records, &id, owner.id);
        }
        let mut matches = records.tenants.values().filter(|tenant| tenant.active && tenant.allow_self_accounts
            && (tenant.username.eq_ignore_ascii_case(identifier)
                || tenant.email.as_deref().is_some_and(|email| email.eq_ignore_ascii_case(identifier))));
        let member = match (matches.next(), matches.next()) {
            (Some(tenant), None) if tenant.id != owner.id => tenant.id,
            _ => return error_to_http_response(&CanonicalError::bad_request("未找到可添加的用户，请核对用户名或邮箱及自建账号权限"), Protocol::OpenAiChat),
        };
        let account = records.accounts.get_mut(&id).expect("owner checked while holding records lock");
        if !account.member_tenant_ids.contains(&member) {
            account.member_tenant_ids.push(member);
        }
    }
    persist_account_members(&state, &id, owner.id).await
}

async fn user_remove_account_member(
    State(state): State<AppState>, Path((id, member)): Path<(String, Uuid)>, headers: HeaderMap,
) -> Response {
    let (_, owner) = match require_self_account_user(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    {
        let mut records = state.records.write().await;
        let Some(account) = records.accounts.get_mut(&id).filter(|account| account.owner_tenant_id == Some(owner.id)) else {
            return account_members_response(&records, &id, owner.id);
        };
        account.member_tenant_ids.retain(|id| *id != member);
    }
    persist_account_members(&state, &id, owner.id).await
}

async fn persist_account_members(state: &AppState, id: &str, owner: Uuid) -> Response {
    if !state.persist_site_state_checked().await {
        return error_to_http_response(&CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "使用者配置暂时无法保存"), Protocol::OpenAiChat);
    }
    let records = state.records.read().await;
    account_members_response(&records, id, owner)
}

async fn user_list_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let win_map = compute_account_window_stats_map(&state).await;
    let balance_win_map = compute_balance_window_stats(&state).await;
    let ids = state.records.read().await.accounts.values()
        .filter(|account| account.owner_tenant_id == Some(snap.tenant_id))
        .map(|account| account.id.clone())
        .collect();
    let antigravity = crate::antigravity_usage::read_account_snapshots(&state, ids).await;
    let guard = state.records.read().await;
    let mut items: Vec<Value> = Vec::new();
    for acc in guard
        .accounts
        .values()
        .filter(|a| a.usable_by_tenant(snap.tenant_id))
    {
        if acc.owner_tenant_id != Some(snap.tenant_id) {
            items.push(json!({
                "shared": true,
                "account": {
                    "id": acc.id,
                    "name": acc.name,
                    "platform": acc.platform,
                    "enabled": acc.enabled,
                    "priority": acc.priority,
                    "allowed_models": acc.allowed_models,
                    "upstream_models": acc.upstream_models,
                    "model_mapping": acc.model_mapping.keys().map(|model| (model, model)).collect::<BTreeMap<_, _>>(),
                },
            }));
            continue;
        }
        let (oauth_expires_at, oauth_has_refresh_token, oauth_email, oauth_plan_type, oauth_subscription_expires_at) =
            match state.creds.get(&acc.id).await {
                Some(AccountCredential::OAuth { state: st, provider }) => (
                    (st.expires_at_epoch_secs > 0).then_some(st.expires_at_epoch_secs),
                    Some(!st.refresh_token.trim().is_empty()),
                    st.email.or_else(|| (provider == OAuthProvider::ChatGptCodex)
                        .then(|| extract_openai_jwt_claims(&st.access_token).1).flatten()),
                    st.plan_type,
                    st.subscription_expires_at,
                ),
                _ => (None, None, None, None, None),
            };
        let (w5, w7) = win_map.get(&acc.id).cloned().unwrap_or_default();
        let now_utc = Utc::now();
        let mut acc_view = acc.clone();
        acc_view.member_tenant_ids.clear();
        redact_a6_balance_token(&mut acc_view);
        clear_expired_account_blocks_for_view(&mut acc_view, now_utc);
        acc_view.runtime.proxy = AccountProxyConfig::Direct;
        acc_view.balance_probe = acc.balance_probe_config();
        acc_view.oauth_quota = acc_view
            .oauth_quota
            .as_ref()
            .map(|q| q.normalized_for_display(now_utc));
        items.push(json!({
            "account": acc_view,
            "health": if let Some(reason) = &acc.auth_error {
                json!({ "status": "auth_expired", "reason": reason })
            } else if acc.enabled {
                json!({ "status": "healthy" })
            } else {
                json!({ "status": "disabled", "reason": "用户已暂停" })
            },
            "active_concurrency": state.active_account_conc(&acc.id),
            "oauth_expires_at": oauth_expires_at,
            "oauth_has_refresh_token": oauth_has_refresh_token,
            "oauth_email": oauth_email,
            "oauth_plan_type": oauth_plan_type,
            "oauth_subscription_expires_at": oauth_subscription_expires_at,
            "exhausted_provider_windows": exhausted_provider_windows(acc, now_utc),
            "managed_command_code_balance": acc.manages_command_code_balance(),
            "balance_window_stats": balance_win_map.get(&acc.id),
            "window_5h_stats": w5,
            "window_7d_stats": w7,
            "antigravity_usage": antigravity.get(&acc.id),
        }));
    }
    items.sort_by(|a, b| {
        a["account"]["priority"]
            .as_u64()
            .cmp(&b["account"]["priority"].as_u64())
    });
    Json(json!({ "items": items })).into_response()
}

async fn user_upsert_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertAccountReq>,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let clean_name = req.name.trim().to_string();
    if clean_name.is_empty() {
        return error_to_http_response(
            &CanonicalError::bad_request("账号名称不能为空"),
            Protocol::OpenAiChat,
        );
    }
    let updating = req.id.is_some();
    let id = req.id.unwrap_or_else(|| Uuid::now_v7().to_string());
    let existing = {
        let guard = state.records.read().await;
        guard.accounts.get(&id).cloned()
    };
    if updating && existing.as_ref().is_none_or(|prev| prev.owner_tenant_id != Some(snap.tenant_id))
    {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权操作其他账号"),
            Protocol::OpenAiChat,
        );
    }

    let mut endpoint = ProtocolEndpointConfig::new(req.base_url);
    endpoint.codex_request_compression = req.codex_request_compression.unwrap_or_else(|| {
        existing.as_ref().is_some_and(|account| account.runtime.endpoint.codex_request_compression)
    });
    endpoint.codex_service_tier = match saved_codex_service_tier(req.codex_service_tier.as_deref(), existing.as_ref()) {
        Ok(tier) => tier,
        Err(error) => return error_to_http_response(&error, Protocol::OpenAiChat),
    };
    for (p, u) in req.protocol_overrides {
        endpoint = endpoint.with_override(p, u);
    }
    let protos = if req.enabled_protocols.is_empty() {
        default_platforms_protocols(&req.platform)
    } else {
        req.enabled_protocols
    };
    for p in protos {
        endpoint = endpoint.with_enabled_protocol(p);
    }

    for url in std::iter::once(&endpoint.base_url).chain(endpoint.overrides.values()) {
        if let Err(error) = refract_upstream::proxy::validate_public_url(url) {
            return error_to_http_response(&error, Protocol::OpenAiChat);
        }
    }
    let mut credential = req.credential;
    if let Err(error) = validate_new_account_credential(credential.as_ref()) {
        return error_to_http_response(&error, Protocol::OpenAiChat);
    }
    if let Some(cred) = &mut credential {
        crate::state::use_provider_oauth_endpoint(cred);
    }
    let cred_supplied = credential.is_some();
    let cred_kind = if let Some(cred) = &credential {
        match cred {
            AccountCredential::ApiKey { .. } => "api_key".to_string(),
            AccountCredential::OAuth { provider, .. } => format!("oauth:{provider:?}"),
        }
    } else if let Some(prev) = &existing {
        prev.credential_kind.clone()
    } else {
        return error_to_http_response(
            &CanonicalError::bad_request("新建自建账号必须提供 API Key 或 OAuth 凭据"),
            Protocol::OpenAiChat,
        );
    };

    let upstream_models = saved_account_models(req.upstream_models, existing.as_ref());
    let mut rec = AccountAdminRecord {
        id: id.clone(),
        group_id: String::new(),
        group_ids: Vec::new(),
        name: clean_name,
        note: req
            .note
            .map(|note| note.trim().to_string())
            .or_else(|| existing.as_ref().map(|account| account.note.clone()))
            .unwrap_or_default(),
        platform: req.platform,
        account_type: req.account_type,
        extra_meta: req.extra_meta,
        role: req.role,
        priority: req.priority,
        weight: req.weight,
        concurrency_limit: saved_account_concurrency(req.concurrency_limit, existing.as_ref()),
        responses_websocket: req
            .responses_websocket
            .unwrap_or_else(|| existing.as_ref().is_none_or(|e| e.responses_websocket)),
        credential_kind: cred_kind,
        auth_error: existing.as_ref().filter(|_| !cred_supplied).and_then(|account| account.auth_error.clone()),
        balance_probe: req.balance_probe.or_else(|| existing.as_ref().and_then(|account| account.balance_probe.clone())),
        last_balance: existing.as_ref().and_then(|e| e.last_balance.clone()),
        probe_results: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint))
            .map(|account| account.probe_results.clone()).unwrap_or_default(),
        protocol_probe_models: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint))
            .map(|account| account.protocol_probe_models.clone()).unwrap_or_default(),
        model_protocol_checks: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint)
                && account.runtime.profile == req.profile)
            .map(|account| account.model_protocol_checks.clone()).unwrap_or_default(),
        model_protocol_modes: existing.as_ref()
            .filter(|account| !cred_supplied && account.runtime.endpoint.same_protocol_routes(&endpoint)
                && account.runtime.profile == req.profile)
            .map(|account| account.model_protocol_modes.clone()).unwrap_or_default(),
        cost_multiplier_bps: 10000,
        declared_multiplier_bps: None,
        model_cost_multipliers_bps: BTreeMap::new(),
        web_tool_costs: WebToolCosts::default(),
        allowed_models: req.allowed_models,
        upstream_models,
        model_mapping: req.model_mapping,
        proxy_id: None,
        admin_managed_proxy: false,
        oauth_quota: req
            .oauth_quota
            .or_else(|| existing.as_ref().and_then(|e| e.oauth_quota.clone())),
        enabled: req.enabled,
        owner_tenant_id: Some(snap.tenant_id),
        member_tenant_ids: Vec::new(),
        fingerprint_monitor: None,
        pool_mode: req.pool_mode,
        pool_mode_retry_count: req.pool_mode_retry_count.max(1),
        pool_mode_retry_status_codes: if req.pool_mode_retry_status_codes.is_empty() {
            vec![401, 403, 429]
        } else {
            req.pool_mode_retry_status_codes
        },
        temp_unschedulable_enabled: req.temp_unschedulable_enabled,
        temp_unschedulable_rules: req.temp_unschedulable_rules,
        temp_unschedulable_until: existing.as_ref().and_then(|e| e.temp_unschedulable_until),
        temp_unschedulable_reason: existing
            .as_ref()
            .and_then(|e| e.temp_unschedulable_reason.clone()),
        rate_limit_reset_at: existing.as_ref().and_then(|e| e.rate_limit_reset_at),
        overload_until: existing.as_ref().and_then(|e| e.overload_until),
        model_rate_limits: existing
            .as_ref()
            .map(|e| e.model_rate_limits.clone())
            .unwrap_or_default(),
        auto_pause_5h_threshold: req.auto_pause_5h_threshold,
        auto_pause_7d_threshold: req.auto_pause_7d_threshold,
        compact_model_mapping: req.compact_model_mapping,
        intercept_warmup: req.intercept_warmup,
        blocked_betas: req.blocked_betas,
        last_balance_checked_at: existing.as_ref().and_then(|e| e.last_balance_checked_at),
        last_balance_error: existing.as_ref().and_then(|e| e.last_balance_error.clone()),
        balance_alert_cycle: existing.as_ref().map(|account| account.balance_alert_cycle.clone()).unwrap_or_default(),
        openai_403_strikes: existing
            .as_ref()
            .map(|e| e.openai_403_strikes.clone())
            .unwrap_or_default(),

        runtime: AccountRuntimeDto {
            endpoint,
            capabilities: req.capabilities,
            proxy: AccountProxyConfig::Direct,
            profile: req.profile,
            device: req.device,
        },
    };

    let refresh_metadata = req.enabled && (cred_supplied || existing.as_ref().is_none_or(|account|
        !account.enabled || account.runtime.endpoint.base_url != rec.runtime.endpoint.base_url));
    let need_fetch_models = rec.upstream_models.is_empty();

    {
        let mut guard = state.records.write().await;
        let valid_owner = if updating {
            guard.accounts.get(&id).is_some_and(|account| account.owner_tenant_id == Some(snap.tenant_id))
        } else {
            !guard.accounts.contains_key(&id) && !guard.deleted_accounts.contains_key(&id)
        };
        if !valid_owner || !guard.tenants.get(&snap.tenant_id).is_some_and(|tenant| tenant.active && tenant.allow_self_accounts) {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Forbidden, 403, "无权操作该自建账号"),
                Protocol::OpenAiChat,
            );
        }
        if let Some(current) = guard.accounts.get(&id) {
            if current.admin_managed_proxy {
                let saved = &current.runtime.endpoint;
                let submitted = &mut rec.runtime.endpoint;
                if submitted.base_url != saved.base_url
                    || (!submitted.overrides.is_empty() && submitted.overrides != saved.overrides)
                {
                    return error_to_http_response(&CanonicalError::bad_request("此账号的上游地址由管理员管理"), Protocol::OpenAiChat);
                }
                submitted.overrides.clone_from(&saved.overrides);
                rec.proxy_id.clone_from(&current.proxy_id);
                rec.runtime.proxy.clone_from(&current.runtime.proxy);
                rec.admin_managed_proxy = true;
            }
            rec.member_tenant_ids.clone_from(&current.member_tenant_ids);
            rec.fingerprint_monitor.clone_from(&current.fingerprint_monitor);
        }
        if let Some(credential) = credential {
            state.creds.upsert(id.clone(), credential).await;
        }
        guard.runtimes.insert(id.clone(), rec.upstream_runtime());
        guard.accounts.insert(id.clone(), rec.clone());
    }
    state.persist_site_state().await;
    if refresh_metadata && !rec.runtime.endpoint.base_url.trim().is_empty() {
        let bg_state = state.clone();
        let bg_id = id.clone();
        tokio::spawn(async move {
            refresh_new_account_metadata(bg_state, bg_id, need_fetch_models).await;
        });
    }
    let mut view = rec;
    view.runtime.proxy = AccountProxyConfig::Direct;
    view.member_tenant_ids.clear();
    Json(view).into_response()
}

async fn user_delete_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut guard = state.records.write().await;
    let Some(existing) = guard.accounts.get(&id) else {
        return error_to_http_response(
            &CanonicalError::bad_request("未找到对应自建账号"),
            Protocol::OpenAiChat,
        );
    };
    if existing.owner_tenant_id != Some(snap.tenant_id) {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权删除他人的账号"),
            Protocol::OpenAiChat,
        );
    }
    guard.accounts.remove(&id);
    guard.runtimes.remove(&id);
    for k in guard.api_keys.values_mut() {
        if k.tenant_id == snap.tenant_id {
            k.self_account_ids.retain(|aid| aid != &id);
        }
    }
    drop(guard);
    state.cache.invalidate_all().await;
    state.persist_site_state().await;
    Json(json!({ "deleted": id })).into_response()
}

async fn user_test_account_connection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<TestAccountConnectionReq>,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let is_owner = state
        .records
        .read()
        .await
        .accounts
        .get(&id)
        .is_some_and(|a| a.owner_tenant_id == Some(snap.tenant_id));
    if !is_owner {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权测试该账号"),
            Protocol::OpenAiChat,
        );
    }
    test_account_connection_inner(state, id, req).await
}

async fn user_fetch_account_models(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FetchAccountModelsReq>,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Some(ref aid) = req.account_id {
        let is_owner = state
            .records
            .read()
            .await
            .accounts
            .get(aid)
            .is_some_and(|a| a.owner_tenant_id == Some(snap.tenant_id));
        if !is_owner {
            return error_to_http_response(
                &CanonicalError::new(ErrorKind::Forbidden, 403, "无权拉取该账号的模型列表"),
                Protocol::OpenAiChat,
            );
        }
    }
    fetch_account_models_inner(state, req, true).await
}

async fn user_oauth_generate_url(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthGenerateUrlReq>,
) -> Response {
    let (_, tenant) = match require_self_account_user(&state, &headers).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    oauth_generate_url_inner(state, req, Some(tenant.id)).await
}

async fn user_oauth_exchange(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthExchangeReq>,
) -> Response {
    let (_, tenant) = match require_self_account_user(&state, &headers).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    oauth_exchange_inner(state, req, Some(tenant.id)).await
}

async fn user_oauth_refresh_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OAuthRefreshTokenExchangeReq>,
) -> Response {
    if let Err(r) = require_self_account_user(&state, &headers).await {
        return r;
    }
    oauth_refresh_token_inner(state, req, true).await
}

async fn user_refresh_account_oauth(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let is_owner = state
        .records
        .read()
        .await
        .accounts
        .get(&id)
        .is_some_and(|a| a.owner_tenant_id == Some(snap.tenant_id));
    if !is_owner {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权操作其他账号"),
            Protocol::OpenAiChat,
        );
    }
    refresh_account_oauth_inner(state, id).await
}

async fn user_probe_account_usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (snap, _tenant) = match require_self_account_user(&state, &headers).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let is_owner = state
        .records
        .read()
        .await
        .accounts
        .get(&id)
        .is_some_and(|a| a.owner_tenant_id == Some(snap.tenant_id));
    if !is_owner {
        return error_to_http_response(
            &CanonicalError::new(ErrorKind::Forbidden, 403, "无权查询其他账号额度"),
            Protocol::OpenAiChat,
        );
    }
    probe_account_usage_inner(state, id).await
}

fn saved_codex_service_tier(
    requested: Option<&str>,
    existing: Option<&AccountAdminRecord>,
) -> Result<Option<refract_ir::OpenAiServiceTier>, CanonicalError> {
    match requested.map(str::trim) {
        None => Ok(existing.and_then(|account| account.runtime.endpoint.codex_service_tier)),
        Some("") => Ok(None),
        Some(value) => refract_ir::OpenAiServiceTier::from_request(value)
            .map(Some)
            .ok_or_else(|| CanonicalError::bad_request("OAuth 服务档位须为跟随请求、Fast 或 Ultra Fast")),
    }
}

#[cfg(test)]
mod tests {
    async fn console_auth(state: &crate::state::AppState) -> String {
        let (token, _, _) = state.login_with_password("admin", "refract123456", false).await.unwrap();
        format!("Bearer {token}")
    }

    #[tokio::test]
    async fn tenant_reserve_summary_counts_positive_balances_and_successful_activity() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use tower::ServiceExt;

        let state = super::AppState::new_local("test-admin");
        let ids = {
            let mut records = state.records.write().await;
            let template = records.tenants.values().next().unwrap().clone();
            records.tenants.clear();
            [("admin", 500), ("user", 200), ("user", 100), ("user", -50)].map(|(role, balance)| {
                let id = uuid::Uuid::now_v7();
                records.tenants.insert(id, super::TenantRecord {
                    id, role: role.into(), balance_nano_cny: balance, ..template.clone()
                });
                id
            })
        };
        let log = |tenant_id, days, status_code, upstream_cost_nano_cny, error_kind: Option<&str>| {
            let at = chrono::Utc::now() - chrono::Duration::days(days) - chrono::Duration::seconds(5);
            let timestamp = uuid::Timestamp::from_unix(uuid::NoContext, at.timestamp() as u64, 0);
            super::RequestChargeEvent {
                request_id: uuid::Uuid::new_v7(timestamp),
                tenant_id,
                api_key_id: uuid::Uuid::nil(),
                api_key_name: String::new(),
                group_id: uuid::Uuid::nil(),
                account_id: None,
                model: "test-model".into(),
                ingress_protocol: refract_ir::Protocol::OpenAiChat,
                upstream_protocol: refract_ir::Protocol::OpenAiChat,
                execution_path: refract_ir::ExecutionPath::FastPath,
                status_code,
                usage: Default::default(),
                metrics: refract_ir::RequestMetrics { ttft_ms: None, total_duration_ms: 0 },
                cost: Default::default(),
                upstream_cost_nano_cny,
                a6_cost_pending: false,
                failover_compensated: false,
                compensated_cost_nano_cny: 0,
                profit_nano_cny: 0,
                error_kind: error_kind.map(str::to_owned),
                request_mode: None,
                reasoning_effort: None,
                upstream_status_code: None,
                upstream_error_message: None,
                upstream_error_detail: None,
                is_self_account: false,
                client_ip: None,
            }
        };
        state.mem_logs.batches.lock().await.push(vec![
            log(ids[0], 0, 200, 10, None),
            log(ids[1], 2, 200, 20, None),
            log(ids[1], 0, 200, 15, None),
            log(ids[2], 0, 502, 5, Some("UpstreamUnavailable")),
            log(ids[2], 8, 200, 50, None),
            log(ids[2], 0, 200, 50, Some("RouteFailover")),
        ]);

        let app = super::build_app(state);
        let path = "/admin/tenants/reserve-summary";
        let denied = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        let response = app.oneshot(Request::get(path).header("Authorization", "Bearer test-admin")
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let summary: serde_json::Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(summary["upstream_cost_24h_nano_cny"], 30);
        assert_eq!(summary["upstream_cost_7d_nano_cny"], 50);
        assert_eq!(summary["total_balance_nano_cny"], 800);
        assert_eq!(summary["non_admin_balance_nano_cny"], 300);
        assert_eq!(summary["active_user_balance_7d_nano_cny"], 200);
        assert_eq!(summary["active_users_7d"], 1);
    }

    #[tokio::test]
    async fn group_deletion_clears_tenant_overrides_and_stale_edits_cannot_readd_them() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use serde_json::{Value, json};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("test-admin");
        let (removed_id, kept_id, overrides) = {
            let mut records = state.records.write().await;
            let removed_id = records.groups[0].id.clone();
            let removed_slug = records.groups[0].slug.clone();
            let mut kept = records.groups[0].clone();
            kept.id = uuid::Uuid::now_v7().to_string();
            kept.slug = "kept".into();
            let kept_id = kept.id.clone();
            records.groups.push(kept);
            let mut overrides = std::collections::BTreeMap::new();
            overrides.insert(removed_id.clone(), 0);
            overrides.insert(removed_slug, 0);
            overrides.insert(kept_id.clone(), 2500);
            (removed_id, kept_id, overrides)
        };
        let app = super::build_app(state);
        let request = |method, uri: String, payload: Value| {
            app.clone().oneshot(Request::builder().method(method).uri(uri)
                .header("Authorization", "Bearer test-admin")
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())).unwrap())
        };
        let read = |response: axum::response::Response| async {
            assert_eq!(response.status(), StatusCode::OK);
            serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 65_536).await.unwrap()).unwrap()
        };
        let user = read(request("POST", "/admin/tenants".into(), json!({
            "username":"fixture", "group_multipliers_bps":overrides,
        })).await.unwrap()).await;
        assert_eq!(user["group_multipliers_bps"].as_object().unwrap().len(), 3);
        let user_path = format!("/admin/tenants/{}", user["id"].as_str().unwrap());
        let group_path = format!("/admin/groups/{removed_id}");
        read(request("DELETE", group_path.clone(), Value::Null).await.unwrap()).await;
        let expected = json!({(kept_id):2500});
        let detail_path = format!("{user_path}/detail");
        let detail = read(request("GET", detail_path.clone(), Value::Null).await.unwrap()).await;
        assert_eq!(detail["user"]["group_multipliers_bps"], expected);
        let updated = read(request("PUT", user_path, json!({
            "group_multipliers_bps":overrides,
        })).await.unwrap()).await;
        assert_eq!(updated["group_multipliers_bps"], expected);
        read(request("POST", format!("{group_path}/restore"), Value::Null).await.unwrap()).await;
        let detail = read(request("GET", detail_path, Value::Null).await.unwrap()).await;
        assert_eq!(detail["user"]["group_multipliers_bps"], expected);
    }

    #[tokio::test]
    async fn node_name_is_local_to_each_admin_settings_response() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use tower::ServiceExt;

        let mut japan = crate::state::AppState::new_local("test-admin");
        japan.node_name = Some("日本橙子".into());
        let mut chicago = japan.clone();
        chicago.node_name = Some("美国芝加哥".into());
        for (state, name) in [(japan, "日本橙子"), (chicago, "美国芝加哥")] {
            let app = super::build_app(state);
            let request = Request::get("/admin/settings").header("Authorization", "Bearer test-admin")
                .body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            let body = to_bytes(response.into_body(), 65_536).await.unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["node_name"], name);
            assert!(value["site"].get("node_name").is_none());

            let request = Request::get("/admin/settings").body(Body::empty()).unwrap();
            assert_eq!(app.clone().oneshot(request).await.unwrap().status(), StatusCode::UNAUTHORIZED);
            for path in ["/api/public/version", "/healthz"] {
                let response = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
                let body = to_bytes(response.into_body(), 8192).await.unwrap();
                let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert!(value.get("node_name").is_none());
            }
        }
    }

    #[tokio::test]
    async fn readiness_fails_closed_without_production_dependencies() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let app = super::build_app(crate::state::AppState::new_local("test-admin"));
        let request = Request::get("/readyz").body(Body::empty()).unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["cache-control"], "no-store");
    }

    #[tokio::test]
    async fn voiding_subscription_cost_keeps_the_paid_period_and_removes_the_wrong_cost() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use chrono::{TimeDelta, Utc};
        use serde_json::Value;
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("test-admin");
        let now = Utc::now();
        let previous = crate::subscription_cost::new_period(
            "cc", "Command Code", now - TimeDelta::days(31), now - TimeDelta::days(1), 75_000_000_000, None,
        );
        let wrong = crate::subscription_cost::new_period(
            "cc", "Command Code", previous.ends_at, now + TimeDelta::days(30), 75_000_000_000, None,
        );
        let wrong_id = wrong.id;
        state.records.write().await.subscription_costs.extend([previous, wrong]);
        let app = crate::build_app(state.clone());
        let request = |token| {
            Request::post(format!("/admin/subscription-costs/{wrong_id}/void"))
                .header("Authorization", token).body(Body::empty()).unwrap()
        };
        assert_eq!(app.clone().oneshot(request("Bearer invalid")).await.unwrap().status(), StatusCode::UNAUTHORIZED);
        for _ in 0..2 {
            assert_eq!(app.clone().oneshot(request("Bearer test-admin")).await.unwrap().status(), StatusCode::OK);
        }
        let response = app.oneshot(Request::get("/admin/subscription-costs")
            .header("Authorization", "Bearer test-admin").body(Body::empty()).unwrap()).await.unwrap();
        let content = axum::body::to_bytes(response.into_body(), 65536).await.unwrap();
        let payload: Value = serde_json::from_slice(&content).unwrap();
        let items = payload["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["paid_nano_cny"], 0);
        assert_eq!(items[0]["remaining_nano_cny"], 0);
        assert_eq!(items[1]["paid_nano_cny"], 75_000_000_000_i64);
        let records = state.records.read().await;
        assert_eq!(records.subscription_costs[1].accrued_cost(now - TimeDelta::days(1), now, now), 0);
    }

    #[tokio::test]
    async fn websocket_rechecks_live_key_balance_quota_and_revocation() {
        use crate::state::{AppState, DEFAULT_LOCAL_DEV_KEY};
        use refract_store::hash_secret;

        let state = AppState::new_local("test-admin");
        let hash = hash_secret(DEFAULT_LOCAL_DEV_KEY);
        let initial = super::authenticate_responses_ws_key(&state, &hash).await.unwrap();
        assert!(initial.balance_nano_cny > 0);
        state.authenticate_api_key(DEFAULT_LOCAL_DEV_KEY).await.unwrap();

        {
            let mut records = state.records.write().await;
            records.tenants.get_mut(&initial.tenant_id).unwrap().balance_nano_cny = 0;
            let key = records.api_keys.get_mut(&hash).unwrap();
            key.quota_nano_cny = Some(10);
            key.spent_nano_cny = 10;
            key.rpm_limit = Some(2);
        }
        let current = super::authenticate_responses_ws_key(&state, &hash).await.unwrap();
        assert_eq!(current.balance_nano_cny, 0);
        assert_eq!(current.spent_nano_cny, current.quota_nano_cny.unwrap());
        assert_eq!(current.rpm_limit, Some(2));

        state.records.write().await.api_keys.get_mut(&hash).unwrap().deleted = true;
        assert_eq!(super::authenticate_responses_ws_key(&state, &hash).await.unwrap_err().http_status, 401);
    }

    #[tokio::test]
    async fn inference_requests_share_the_key_rpm_limit() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use crate::state::{AppState, DEFAULT_LOCAL_DEV_KEY};
        use refract_store::hash_secret;
        use tower::ServiceExt;

        let state = AppState::new_local("test-admin");
        let hash = hash_secret(DEFAULT_LOCAL_DEV_KEY);
        state.records.write().await.api_keys.get_mut(&hash).unwrap().rpm_limit = Some(1);
        let app = crate::build_app(state);
        let request = |path: &str| {
            Request::post(path)
                .header("authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"model":"gpt-4o","input":"hello"}"#))
                .unwrap()
        };
        assert_eq!(app.clone().oneshot(request("/v1/responses/input_tokens")).await.unwrap().status(), StatusCode::OK);
        let rejected = app.oneshot(request("/v1/responses")).await.unwrap();
        assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(rejected.headers().contains_key("retry-after"));
    }

    #[tokio::test]
    async fn unknown_response_ids_are_rejected_before_contacting_upstream() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use crate::state::{AppState, DEFAULT_LOCAL_DEV_KEY};
        use tower::ServiceExt;

        let state = AppState::new_local("test-admin");
        let request = Request::get("/v1/responses/resp_unbound")
            .header("authorization", format!("Bearer {DEFAULT_LOCAL_DEV_KEY}"))
            .body(Body::empty()).unwrap();
        let response = crate::build_app(state).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn oauth_tier_settings_validate_and_old_endpoints_keep_following_requests() {
        use refract_ir::{OpenAiServiceTier, ProtocolEndpointConfig};
        assert_eq!(super::saved_codex_service_tier(None, None).unwrap(), None);
        assert_eq!(super::saved_codex_service_tier(Some(""), None).unwrap(), None);
        assert_eq!(super::saved_codex_service_tier(Some("priority"), None).unwrap(), Some(OpenAiServiceTier::Priority));
        assert_eq!(super::saved_codex_service_tier(Some("ultrafast"), None).unwrap(), Some(OpenAiServiceTier::Ultrafast));
        assert!(super::saved_codex_service_tier(Some("turbo"), None).is_err());
        let legacy: ProtocolEndpointConfig = serde_json::from_value(serde_json::json!({"base_url":"https://example.com"})).unwrap();
        assert_eq!(legacy.codex_service_tier, None);
        let configured = ProtocolEndpointConfig { codex_service_tier: Some(OpenAiServiceTier::Ultrafast), ..legacy };
        let restored: ProtocolEndpointConfig = serde_json::from_value(serde_json::to_value(configured).unwrap()).unwrap();
        assert_eq!(restored.codex_service_tier, Some(OpenAiServiceTier::Ultrafast));
    }

    #[test]
    fn payment_amount_matches_exact_nano_value() {
        let amount = 50_010_000_000;
        assert!(super::payment_amount_matches(Some("50.01"), amount));
        assert!(super::payment_amount_matches(Some("50.0100000000"), amount));
        for value in [None, Some("50"), Some("50.0100000001"), Some("5e1"), Some("-50.01")] {
            assert!(!super::payment_amount_matches(value, amount));
        }
    }

    #[tokio::test]
    async fn inference_key_cannot_list_console_credentials() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use tower::ServiceExt;
        let state = crate::state::AppState::new_local("test-admin");
        let app = super::build_app(state.clone());
        for (token, status) in [
            (format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY), StatusCode::UNAUTHORIZED),
            (console_auth(&state).await, StatusCode::OK),
        ] {
            let response = app.clone().oneshot(Request::builder().uri("/api/user/keys")
                .header("Authorization", token).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), status);
        }
    }

    #[test]
    fn heatmap_uses_actual_bounds_and_includes_the_end_of_the_range() {
        let utc = |value: &str| chrono::DateTime::parse_from_rfc3339(value).unwrap().to_utc();
        let start = utc("2026-12-09T23:58:29+08:00");
        let end = utc("2026-12-10T00:02:52+08:00");
        let range = super::HeatmapRange::new(start, end, 8 * 3600);
        assert_eq!(range.boundary(0), start);
        assert_eq!(range.boundary(range.count), end);
        assert!(range.count <= super::MAX_HEATMAP_CELLS as usize);
        assert_eq!(range.index(end), range.count - 1);
        let midnight = utc("2026-12-10T00:00:00+08:00");
        assert_eq!(range.boundary(range.index(midnight)), midnight);

        let short = super::HeatmapRange::new(midnight, midnight + chrono::Duration::seconds(12), 8 * 3600);
        assert_eq!(short.boundary(0), midnight);
        assert_eq!(short.count, 12);
    }

    #[test]
    fn gemini_proxy_probe_distinguishes_ok_rate_limit_and_challenge() {
        use super::{GeminiProxyWarning, HeaderMap, HeaderValue, StatusCode};

        let mut headers = HeaderMap::new();
        assert_eq!(super::classify_gemini_probe(StatusCode::OK, &headers, b"{}"), (true, None));
        assert_eq!(super::classify_gemini_probe(StatusCode::UNAUTHORIZED, &headers, b"{}"), (false, None));
        assert_eq!(super::classify_gemini_probe(StatusCode::FORBIDDEN, &headers, b"{}"), (false, None));
        assert_eq!(super::classify_gemini_probe(StatusCode::TOO_MANY_REQUESTS, &headers, b"{}"),
            (false, Some(GeminiProxyWarning::RateLimited)));
        headers.insert("cf-mitigated", HeaderValue::from_static("challenge"));
        assert_eq!(super::classify_gemini_probe(StatusCode::FORBIDDEN, &headers, b""),
            (false, Some(GeminiProxyWarning::Challenge)));
    }

    #[test]
    fn oauth_platform_validation_rejects_retired_and_unknown_flows() {
        for platform in ["gemini", "unknown"] {
            assert!(super::validate_oauth_entry(platform, None).is_err());
        }
        // Subscription flows: Claude Code and Antigravity/Cloud Code.
        assert!(super::validate_oauth_entry("antigravity", None).is_ok());
        assert!(super::validate_oauth_entry("antigravity", Some("oauth")).is_ok());
        assert!(super::validate_oauth_entry("claude", None).is_ok());
        assert!(super::validate_oauth_entry("anthropic", Some("oauth")).is_ok());
        assert!(super::validate_oauth_entry("openai", Some("setup_token")).is_err());
        assert!(super::validate_oauth_entry("codex", Some("oauth")).is_ok());
        assert!(super::validate_oauth_entry("openai", None).is_ok());
    }

    #[test]
    fn antigravity_is_the_only_new_oauth_credential_accepted() {
        let state = refract_upstream::OAuthTokenState {
            access_token: "at".into(),
            refresh_token: "rt".into(),
            expires_at_epoch_secs: 0,
            account_id: None,
            token_url: refract_upstream::antigravity::TOKEN_URL.into(),
            client_id: Some("fixture-client".into()),
            email: None,
            plan_type: None,
            subscription_expires_at: None,
            project_id: Some("proj-1".into()),
            device_os: Some("windows".into()),
            device_arch: Some("amd64".into()),
        };
        let antigravity = super::AccountCredential::OAuth {
            provider: super::OAuthProvider::Antigravity,
            state: state.clone(),
        };
        assert!(super::validate_new_account_credential(Some(&antigravity)).is_ok());

        let gemini = super::AccountCredential::OAuth {
            provider: super::OAuthProvider::Gemini,
            state,
        };
        assert!(super::validate_new_account_credential(Some(&gemini)).is_err());

        let claude = super::AccountCredential::OAuth {
            provider: super::OAuthProvider::Claude,
            state: refract_upstream::OAuthTokenState {
                access_token: "at".into(),
                refresh_token: "rt".into(),
                expires_at_epoch_secs: 0,
                account_id: None,
                token_url: refract_upstream::auth::CLAUDE_TOKEN_URL.into(),
                client_id: Some(refract_upstream::auth::CLAUDE_OAUTH_CLIENT_ID.into()),
                email: None,
                plan_type: None,
                subscription_expires_at: None,
                project_id: None,
                device_os: None,
                device_arch: None,
            },
        };
        assert!(super::validate_new_account_credential(Some(&claude)).is_ok());
    }

    #[tokio::test]
    async fn oauth_callback_can_only_exchange_one_token() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let upstream_calls = calls.clone();
        let upstream = super::Router::new().route(
            "/token",
            super::post(move || {
                let upstream_calls = upstream_calls.clone();
                async move {
                    upstream_calls.fetch_add(1, Ordering::SeqCst);
                    super::Json(serde_json::json!({"access_token": "mock"}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let token_url = format!("http://{}/token", listener.local_addr().unwrap());
        let upstream_task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let state = crate::state::AppState::new_local("test-admin");
        let session_id = "test-session".to_string();
        state.oauth_sessions.lock().unwrap().insert(
            session_id.clone(),
            crate::state::OAuthPkceSession {
                owner_tenant_id: None,
                session_id: session_id.clone(),
                state: "expected".to_string(),
                code_verifier: "test-verifier".to_string(),
                client_id: "test-client".to_string(),
                redirect_uri: "https://example.com/callback".to_string(),
                token_url,
                provider: refract_upstream::OAuthProvider::ChatGptCodex,
                proxy_id: None,
                created_at: chrono::Utc::now(),
            },
        );
        let exchange = |callback_input: &str| {
            super::oauth_exchange_inner(
                state.clone(),
                super::OAuthExchangeReq {
                    session_id: session_id.clone(),
                    callback_input: callback_input.to_string(),
                },
                None,
            )
        };
        assert_eq!(exchange("mock-code#wrong").await.status(), 400);
        let (first, second) = tokio::join!(
            exchange("mock-code#expected"),
            exchange("mock-code#expected"),
        );
        assert_eq!(first.status(), 200);
        assert_eq!(second.status(), 400);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        upstream_task.abort();
    }

    #[tokio::test]
    async fn responses_websocket_probe_requires_a_completed_turn() {
        use axum::{Router, extract::ws::{Message, WebSocketUpgrade}, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().route("/v1/responses", get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut socket| async move {
                let Some(Ok(Message::Text(text))) = socket.recv().await else { return; };
                let body: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(body["type"], "response.create");
                let event = if body["model"] == "supported" {
                    socket.send(Message::Text(
                        serde_json::json!({"type": "response.output_text.delta", "delta": "实际回复"}).to_string().into(),
                    )).await.unwrap();
                    "response.completed"
                } else {
                    "response.failed"
                };
                socket.send(Message::Text(serde_json::json!({"type": event}).to_string().into())).await.unwrap();
            })
        }));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap(); });
        let client = reqwest::Client::new();
        let base = format!("http://{address}/v1/responses");
        let reply = super::probe_responses_websocket(&client, &base, &[], "supported", "test").await.unwrap();
        assert_eq!(reply.as_deref(), Some("实际回复"));
        assert!(super::probe_responses_websocket(&client, &base, &[], "unsupported", "test").await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn lm_model_sample_stops_at_target_without_waiting_for_upstream_completion() {
        use axum::{Router, body::{Body, to_bytes}, routing::post};
        use bytes::Bytes;
        use futures_util::StreamExt;
        use serde_json::{Value, json};
        use std::time::Duration;

        let target = 300;
        let prefix = "1, ".repeat(target - 1);
        let frames = [format!("{prefix}3"), "55, 9, 10".into()].map(|delta| {
            let event = json!({"choices":[{"index":0,"delta":{"content":delta}}]});
            Ok::<_, std::convert::Infallible>(Bytes::from(format!("data: {event}\n\n")))
        });
        let upstream = Router::new().route("/test", post(move || {
            let frames = frames.clone();
            async move {
                let body = Body::from_stream(futures_util::stream::iter(frames)
                    .chain(futures_util::stream::pending()));
                ([("content-type", "text/event-stream")], body)
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/test", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap(); });
        let builder = reqwest::Client::new().post(url);
        let response = super::stream_account_model_sample(
            "fixture".into(), builder, refract_ir::Protocol::OpenAiChat, "chat".into(), "fixture".into(),
            std::time::Instant::now(), Some(target as u64),
        ).await;
        let body = tokio::time::timeout(Duration::from_secs(2), to_bytes(response.into_body(), 8192))
            .await.expect("must finish while upstream is still open").unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        let result = text.split("event: result\n").nth(1).unwrap();
        let result: Value = serde_json::from_str(result.strip_prefix("data: ").unwrap().trim()).unwrap();
        assert_eq!(result["ok"], true);
        let output = result["output_text"].as_str().unwrap();
        assert_eq!(output, format!("{prefix}355"));
        assert_eq!(lmfpd::parse_numbers(output).len(), target);
        task.abort();
    }

    #[tokio::test]
    async fn model_sample_preserves_input_and_uses_normal_protocol_limits() {
        use axum::{
            Json, Router,
            body::{Body, to_bytes},
            response::IntoResponse,
            routing::post,
        };
        use futures_util::StreamExt;
        use serde_json::{Value, json};
        use std::sync::Arc;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let complete = Arc::new(tokio::sync::Notify::new());
        let upstream_complete = complete.clone();
        let mock_upstream = Router::new()
        .route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let upstream_complete = upstream_complete.clone();
                async move {
                    let prompt = body["messages"][0]["content"].as_str().unwrap();
                    let budget = body["max_tokens"].as_u64();
                    if body["stream"] == true {
                        assert!(budget.is_none());
                        assert_eq!(body["stream_options"]["include_usage"], true);
                        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
                        let stream = futures_util::stream::once(async {
                            Ok::<_, std::convert::Infallible>(bytes::Bytes::from_static(
                                b"data: {\"id\":\"fixture\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"live reply\"}}]}\n\n",
                            ))
                        }).chain(futures_util::stream::once(async move {
                            upstream_complete.notified().await;
                            Ok(bytes::Bytes::from_static(b"data: [DONE]\n\n"))
                        }));
                        let body = match prompt {
                            "empty" => Body::from("data: [DONE]\n\n"),
                            "limited" => Body::from(concat!(
                                "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking\"},",
                                "\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
                            )),
                            _ => Body::from_stream(stream),
                        };
                        return ([("Content-Type", "text/event-stream")], body).into_response();
                    }
                    let limit = budget.map_or_else(|| "default".into(), |value| value.to_string());
                    Json(json!({"choices": [{"message": {"content": format!("{prompt} / {limit}")}}]})).into_response()
                }
            }),
        )
        .route(
            "/v1/responses",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["instructions"], "sample system");
                assert_eq!(body["input"][0]["content"], "fixture");
                assert!(body.get("max_output_tokens").is_none());
                (
                    [("Content-Type", "text/event-stream")],
                    concat!(
                        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"fixture\"}}\n\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[",
                        "{\"content\":[{\"type\":\"output_text\",\"text\":\"complete reply\"}]}]}}\n\n",
                    ),
                )
            }),
        )
        .route(
            "/v1/messages",
            post(|Json(body): Json<Value>| async move {
                let prompt = body["messages"][0]["content"].as_str().unwrap_or_default();
                let stop_index = if matches!(prompt, "late-stop" | "ignored-stop") { 0 } else { 2 };
                let kind = if prompt == "ignored-stop" { "web_search_tool_result" } else { "thinking" };
                (
                    [("Content-Type", "text/event-stream")],
                    format!(concat!(
                        "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"fixture\"}}}}\n\n",
                        "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"{}\"}}}}\n\n",
                        "data: {{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{{\"type\":\"text\"}}}}\n\n",
                        "data: {{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{{\"type\":\"text_delta\",\"text\":\"184, 77, \"}}}}\n\n",
                        "data: {{\"type\":\"content_block_stop\",\"index\":{}}}\n\n",
                        "data: {{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{{\"type\":\"text_delta\",\"text\":\"312\"}}}}\n\n",
                        "data: {{\"type\":\"content_block_stop\",\"index\":1}}\n\n",
                        "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}}}}\n\n",
                        "data: {{\"type\":\"message_stop\"}}\n\n",
                    ), kind, stop_index),
                )
            }),
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, mock_upstream).await.unwrap();
        });
        let runtime = refract_upstream::UpstreamAccountRuntime {
            account_id: "model-sample-fixture".to_string(),
            public_only: false,
            endpoint: refract_ir::ProtocolEndpointConfig::new(format!("http://{address}")),
            capabilities: refract_ir::CapabilityFlags::default(),
            proxy: refract_upstream::AccountProxyConfig::default(),
            profile: refract_upstream::ProfileKind::default(),
            device: refract_upstream::transport::DeviceProfile::default(),
        };
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for (model_sample, expected) in [(false, " fixture \n / 32"), (true, " fixture \n / default")] {
            let outcome = super::run_single_account_test(
                &client,
                &runtime,
                &[],
                refract_ir::Protocol::OpenAiChat,
                "gpt-4o",
                super::AccountTestPrompt::new(" fixture \n", None),
                model_sample,
            )
            .await;
            assert!(outcome.ok, "{:?}", outcome.error);
            assert_eq!(outcome.output_text.as_deref(), Some(expected));
        }
        for prompt in ["fixture", "empty", "limited"] {
            let proto = refract_ir::Protocol::OpenAiChat;
            let (_, builder) = super::account_test_request(
                &client,
                &runtime,
                &[],
                proto,
                "gpt-4o",
                super::AccountTestPrompt::new(prompt, None),
                super::AccountTestKind::StreamingSample,
            );
            let response = super::stream_account_model_sample(
                runtime.account_id.clone(),
                builder,
                proto,
                "chat".into(),
                "gpt-4o".into(),
                std::time::Instant::now(),
                None,
            )
            .await;
            assert_eq!(response.headers()["content-type"], "text/event-stream");
            if prompt != "fixture" {
                let body = to_bytes(response.into_body(), 4096).await.unwrap();
                let text = std::str::from_utf8(&body).unwrap();
                let expected = if prompt == "limited" {
                    "上游达到输出额度上限，未返回正文"
                } else {
                    "上游未返回可复制的文本"
                };
                assert!(text.contains("\"ok\":false") && text.contains(expected));
            } else {
                let mut stream = response.into_body().into_data_stream();
                let chunk = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let text = std::str::from_utf8(&chunk).unwrap();
                assert!(text.contains("event: delta") && text.contains("live reply"));
                complete.notify_one();
                let rest: Vec<_> = stream.collect().await;
                assert!(rest.iter().any(|chunk| {
                    std::str::from_utf8(chunk.as_ref().unwrap())
                        .unwrap()
                        .contains("\"ok\":true")
                }));
            }
        }
        let proto = refract_ir::Protocol::OpenAiResponses;
        let (_, builder) = super::account_test_request(
            &client,
            &runtime,
            &[],
            proto,
            "gpt-4o",
            super::AccountTestPrompt::new("fixture", Some("sample system")),
            super::AccountTestKind::StreamingSample,
        );
        let response = super::stream_account_model_sample(
            runtime.account_id.clone(),
            builder,
            proto,
            "responses".into(),
            "gpt-4o".into(),
            std::time::Instant::now(),
            None,
        )
        .await;
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(text.contains("complete reply") && text.contains("\"ok\":true"));
        for (prompt, expected) in [("late-stop", "\"ok\":true"), ("ignored-stop", "\"ok\":true"), ("unknown-stop", "expected 1, got 2")] {
            let proto = refract_ir::Protocol::AnthropicMessages;
            let (_, builder) = super::account_test_request(
                &client, &runtime, &[], proto, "fixture", super::AccountTestPrompt::new(prompt, None),
                super::AccountTestKind::StreamingSample,
            );
            let response = super::stream_account_model_sample(
                runtime.account_id.clone(), builder, proto, "anthropic".into(), "fixture".into(),
                std::time::Instant::now(), None,
            ).await;
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            let text = std::str::from_utf8(&body).unwrap();
            assert!(text.contains(expected), "{text}");
            if matches!(prompt, "late-stop" | "ignored-stop") {
                assert!(text.contains("184, 77, ") && text.contains("312"), "{text}");
            }
        }
        for proto in [refract_ir::Protocol::AnthropicMessages, refract_ir::Protocol::GeminiGenAi] {
            let (_, builder) = super::account_test_request(
                &client, &runtime, &[], proto, "fixture", super::AccountTestPrompt::new("fixture", None),
                super::AccountTestKind::StreamingSample,
            );
            let request = builder.build().unwrap();
            let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            if proto == refract_ir::Protocol::AnthropicMessages {
                assert_eq!(body["max_tokens"], 8192);
                assert!(body.get("system").is_none());
            } else {
                assert!(body.get("generationConfig").is_none());
                assert!(body.get("systemInstruction").is_none());
            }
        }
        task.abort();
    }

    #[tokio::test]
    async fn model_test_reports_revoked_oauth_without_disabling_the_channel() {
        use axum::{
            Json, Router,
            body::{Body, to_bytes},
            http::{Request, StatusCode},
            routing::post,
        };
        use serde_json::json;
        use tower::ServiceExt;

        let upstream = Router::new().route(
            "/backend-api/codex/responses",
            post(|Json(body): Json<serde_json::Value>| async move {
                let input = body["input"].as_array().unwrap();
                assert!(matches!(
                    input.last().unwrap()["content"][0]["text"].as_str(),
                    Some(" chat \n" | " responses \n")
                ));
                assert_eq!(input.last().unwrap()["role"], "user");
                if body["model"] == "gpt-6.2-sol" {
                    assert!(body.get("instructions").is_none());
                    assert_eq!(input[0]["role"], "developer");
                    assert!(input[0]["content"][0]["text"].as_str().unwrap().len() > 1000);
                    assert_eq!(input[1]["role"], "developer");
                    assert_eq!(input[1]["content"][0]["text"], "Use the sample format.");
                    assert_eq!(input.len(), 3);
                } else {
                    assert!(body["instructions"].as_str().unwrap().len() > 1000);
                    assert_eq!(input.len(), 1);
                }
                assert_eq!(body["stream"], true);
                assert_eq!(body["store"], false);
                assert!(body.get("max_output_tokens").is_none());
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": {"code": "token_revoked", "message": "Invalid credentials"}})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let state = crate::state::AppState::new_local("test-admin");
        let app = super::build_app(state.clone());
        let request = |path: &str, body: serde_json::Value| {
            Request::post(path)
                .header("Authorization", "Bearer test-admin")
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let response = app.clone().oneshot(request("/admin/accounts", json!({
            "id":"oauth-test-fixture", "name":"OAuth fixture", "platform":"openai",
            "role":"primary", "priority":5,
            "base_url": format!("http://{address}/backend-api/codex"),
            "enabled_protocols":["open_ai_responses"],
            "credential":{"kind":"oauth","provider":"chat_gpt_codex","state":{
                "access_token":"fixture-token","refresh_token":"fixture-refresh",
                "expires_at_epoch_secs":chrono::Utc::now().timestamp()+7200,
                "token_url": "https://example.invalid/token"
            }}
        }))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        for mode in ["chat", "responses"] {
            for stream in [true, false] {
                let response = app.clone().oneshot(request("/admin/accounts/oauth-test-fixture/test", json!({
                    "mode":mode, "model":if stream { "gpt-6.2-sol" } else { "gpt-5.5" },
                    "prompt":format!(" {mode} \n"),
                    "system_prompt":stream.then_some("Use the sample format."),
                    "model_sample":true, "stream_sample":stream
                }))).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = to_bytes(response.into_body(), 8192).await.unwrap();
                let body = std::str::from_utf8(&body).unwrap();
                assert!(body.contains("\"ok\":false") && body.contains("token_revoked"), "{body}");
                assert!(state.records.read().await.accounts["oauth-test-fixture"].auth_error.is_none());
            }
        }
        task.abort();
    }

    #[tokio::test]
    async fn open_design_balance_settings_preserve_saved_key_when_field_is_empty() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use serde_json::{Value, json};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state.clone());
        let request = |method: &str, uri: &str, payload: Value| {
            Request::builder()
                .method(method)
                .uri(uri)
                .header("Authorization", "Bearer adm-secret")
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap()
        };
        let created = app.clone().oneshot(request("POST", "/admin/accounts", json!({
            "name":"Open Design", "platform":"open_design", "role":"primary", "priority":0,
            "base_url":"https://amr-link.open-design.ai/v1", "enabled":false,
            "credential":{"kind":"api_key", "key":"inference-key-fixture"}
        }))).await.unwrap();
        assert_eq!(created.status(), StatusCode::OK);
        let created: Value = serde_json::from_slice(&to_bytes(created.into_body(), 16384).await.unwrap()).unwrap();
        let id = created["id"].as_str().unwrap();
        let uri = format!("/admin/accounts/{id}/balance-probe");
        let mut config = super::balance_probe_preset("open_design").unwrap();

        let save = |config: &super::BalanceProbeConfig| {
            app.clone().oneshot(request("PUT", &uri, json!(config)))
        };
        assert_eq!(save(&config).await.unwrap().status(), StatusCode::BAD_REQUEST);
        config.extra_headers = vec![("Authorization".into(), "Bearer vela_ctrl_fixture".into())];
        assert_eq!(save(&config).await.unwrap().status(), StatusCode::OK);

        config.extra_headers.clear();
        config.interval_secs = 900;
        config.low_balance_threshold = Some(2.5);
        assert_eq!(save(&config).await.unwrap().status(), StatusCode::OK);
        {
            let records = state.records.read().await;
            let saved = records.accounts[id].balance_probe.as_ref().unwrap();
            assert_eq!(saved.interval_secs, 900);
            assert_eq!(saved.low_balance_threshold, Some(2.5));
            assert_eq!(refract_upstream::open_design::control_key(&saved.extra_headers), Some("vela_ctrl_fixture"));
        }

        let cleared = app.oneshot(request("PUT", &uri, Value::Null)).await.unwrap();
        assert_eq!(cleared.status(), StatusCode::OK);
        assert!(state.records.read().await.accounts[id].balance_probe.is_none());
    }

    #[tokio::test]
    async fn a6_balance_can_be_configured_independently_of_the_inference_host() {
        use super::{AppState, balance_probe_preset, build_app};
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use serde_json::{Value, json};
        use tower::ServiceExt;

        let state = AppState::new_local("adm-secret");
        let app = build_app(state.clone());
        let request = |method: &str, uri: &str, payload: Value| {
            Request::builder().method(method).uri(uri)
                .header("Authorization", "Bearer adm-secret")
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())).unwrap()
        };
        for (id, base_url, expects_receipts) in [
            ("a6-mirror", "https://api-a6api.asia", true),
            ("a6-custom", "https://gateway.example.test/v1", false),
        ] {
            let response = app.clone().oneshot(request("POST", "/admin/accounts", json!({
                "id": id, "name": id, "role": "primary", "priority": 0,
                "base_url": base_url, "enabled": false,
                "credential": {"kind": "api_key", "key": "inference-fixture"}
            }))).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);

            let mut config = balance_probe_preset("a6api").unwrap();
            config.extra_headers = vec![
                ("Authorization".into(), "wallet-fixture-token".into()),
                ("New-Api-User".into(), "123".into()),
            ];
            let response = app.clone().oneshot(request(
                "PUT", &format!("/admin/accounts/{id}/balance-probe"), json!(config),
            )).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), 32_768).await.unwrap();
            let view: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(view["balance_probe"]["url_template"], "https://a6api.vip/api/user/self");
            assert!(!String::from_utf8_lossy(&body).contains("wallet-fixture-token"));

            let records = state.records.read().await;
            let account = &records.accounts[id];
            assert_eq!(crate::a6_reconciliation::uses_actual_cost(account), expects_receipts);
        }
    }

    #[test]
    fn error_sanitization_hides_upstream_urls_and_keys() {
        let raw = "upstream https://api.upstream-example.com/v1 returned 429 using sk-secret12345 rate limit exceeded";
        let redacted = crate::pipeline::redact_sensitive_text(raw);
        assert!(!redacted.contains("api.upstream-example.com"));
        assert!(!redacted.contains("sk-secret12345"));

        let (cat, user_msg) = crate::pipeline::sanitize_user_error(
            429,
            Some("RateLimited"),
            Some(&redacted),
        );
        assert_eq!(cat, "rate_limit");
        assert!(!user_msg.contains("api.upstream-example.com"));
        assert!(!user_msg.contains("sk-"));
    }

    #[test]
    fn extract_reasoning_effort_parses_openai_and_anthropic_payloads() {
        let openai = br#"{"model":"gpt-6.2-sol","reasoning":{"effort":"xhigh"}}"#;
        assert_eq!(
            crate::pipeline::extract_reasoning_effort(openai).as_deref(),
            Some("xhigh")
        );
        let anthropic = br#"{"model":"claude-sonnet-4","thinking":{"budget_tokens":10000}}"#;
        assert_eq!(
            crate::pipeline::extract_reasoning_effort(anthropic).as_deref(),
            Some("high")
        );
    }

    #[test]
    fn extract_reasoning_effort_tracks_codex_persistent_mode_switches() {
        use serde_json::{Value, json};

        let developer_instruction = |text: &str| {
            json!({"type":"message", "role":"developer", "content":[{"type":"input_text", "text":text}]})
        };
        let enable = developer_instruction("<persistent_mode>\n## Proactivity\n</persistent_mode>");
        let disable = developer_instruction(
            "<persistent_mode>\nThe previously provided persistent-mode instructions no longer apply.\n</persistent_mode>",
        );
        let mut request = json!({
            "model":"gpt-6.3-astra",
            "reasoning":{"effort":"disabled", "context":"all_turns"},
            "input":[],
        });
        let extract = |request: &Value| {
            crate::pipeline::extract_reasoning_effort(&serde_json::to_vec(request).unwrap())
        };
        assert_eq!(extract(&request).as_deref(), Some("disabled"));
        request["input"] = json!([enable, {"role":"user", "content":"Continue"}]);
        assert_eq!(extract(&request).as_deref(), Some("persistent"));
        request["input"].as_array_mut().unwrap().push(disable);
        assert_eq!(extract(&request).as_deref(), Some("disabled"));
        request["input"].as_array_mut().unwrap().push(enable);
        assert_eq!(extract(&request).as_deref(), Some("persistent"));
        request["reasoning"]["effort"] = json!("none");
        assert_eq!(extract(&request).as_deref(), Some("none"));
    }

    #[test]
    fn client_availability_ignores_model_unsupported_and_account_supports_model_filters_upstream() {
        assert!(crate::pipeline::is_model_unsupported_error(
            400,
            "Model \"deepseek-v4.1-flash\" is not available for this group"
        ));
        assert!(crate::pipeline::is_client_availability_ignored_error(
            400,
            Some("BadRequest"),
            Some("Model \"deepseek-v4.1-flash\" is not available for this group")
        ));
        assert!(crate::pipeline::is_client_availability_ignored_error(
            502,
            Some("UpstreamUnavailable"),
            Some("Input is too long: the request exceeds the model's token context limit. Compact the conversation and retry.")
        ));
        assert!(!crate::pipeline::is_client_availability_ignored_error(
            503,
            Some("UpstreamUnavailable"),
            Some("upstream service unavailable")
        ));
        for (status, message) in [
            (403, "Forbidden by provider"),
            (429, "Rate limit exceeded"),
            (529, "Provider overloaded"),
        ] {
            assert!(!crate::pipeline::is_client_availability_ignored_error(status, None, Some(message)));
        }
    }

    #[test]
    fn upstream_billing_probe_strips_v1_and_reads_effective_multiplier() {
        assert_eq!(
            super::normalize_upstream_root("https://api.upstream-example.com/v1"),
            "https://api.upstream-example.com"
        );
        assert_eq!(
            super::normalize_upstream_root("https://api.upstream-example.com/v1/"),
            "https://api.upstream-example.com"
        );
        let sample = serde_json::json!({
            "object": "sub2api.key_billing",
            "schema_version": 1,
            "billing_scope": "token",
            "group_rate_multiplier": 0.06,
            "resolved_rate_multiplier": 0.06,
            "effective_rate_multiplier": 0.06
        });
        assert_eq!(
            super::extract_upstream_multiplier_from_json(&sample),
            Some(0.06)
        );
    }

    #[tokio::test]
    async fn configured_web_tools_select_channels_independently_of_chat() {
        use super::*;
        use axum::body::Body;
        use refract_router::RouteRequest;
        use tower::ServiceExt;

        let state = AppState::new_local("tool-route-test");
        let app = build_app(state.clone());
        let main_group = "01930000-0000-7000-8000-000000000001";
        let tools_group = "01930000-0000-7000-8000-000000000002";
        let post = |path: &str, payload: Value| {
            app.clone().oneshot(Request::post(path).header("Authorization", "Bearer tool-route-test")
                .header("Content-Type", "application/json").body(Body::from(payload.to_string())).unwrap())
        };
        for (id, group, url) in [
            ("chat", main_group, "https://model.example.test"),
            ("search", tools_group, "https://search.example.test/compat/v1"),
            ("fetch", tools_group, "https://fetch.example.test"),
        ] {
            let response = post("/admin/accounts", json!({
                "id": id, "name": id, "group_id": group, "role": "primary", "priority": 0,
                "base_url": url, "enabled_protocols": ["open_ai_chat"],
                "allowed_models": [if group == main_group { "deepseek-flash" } else { "other-chat-model" }],
                "credential": {"kind": "api_key", "key":"fixture"}
            })).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }

        let mut group = json!({
            "id":main_group, "name":"High cache", "slug":"high-cache", "category":"open_ai",
            "rate_multiplier_bps":10000, "supported_models":["deepseek-flash"],
            "restrict_models":true, "fallback_protocols":["open_ai_chat"],
            "web_tool_channels":{"search":"search","fetch":"fetch"}
        });
        assert_eq!(post("/admin/groups",group.clone()).await.unwrap().status(),StatusCode::OK);
        let request = RouteRequest {
            group_id: main_group.into(), ingress_protocol: Protocol::OpenAiChat,
            requested_model: "deepseek-flash".into(), sticky_key: None,
            required_account_id: None, require_thinking: false, require_vision: false, require_image: false,
        };
        let select = |suffix, excluded| state.select_route_account(
            &request, excluded, std::time::Instant::now(), None, suffix, None, false,
        );
        for (suffix, account) in [(None, "chat"), (Some("/tools/search"), "search"), (Some("/tools/fetch"), "fetch")] {
            let result = select(suffix, &[]).await.unwrap();
            assert_eq!(result.account_id, account);
            assert_eq!(result.group_id, main_group);
        }
        let excluded = ["fetch".to_owned()];
        assert_eq!(select(Some("/tools/fetch"), &excluded).await.unwrap_err().http_status, 503);

        group.as_object_mut().unwrap().remove("web_tool_channels");
        assert_eq!(post("/admin/groups",group.clone()).await.unwrap().status(),StatusCode::OK);
        assert_eq!(select(Some("/tools/search"), &[]).await.unwrap().account_id,"search");
        group["web_tool_channels"]=json!({});
        assert_eq!(post("/admin/groups",group).await.unwrap().status(),StatusCode::OK);
        assert_eq!(select(Some("/tools/search"), &[]).await.unwrap_err().http_status,503);
    }

    #[tokio::test]
    async fn native_fetch_requires_auth_and_a_public_url() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use tower::ServiceExt;

        let app = super::build_app(crate::state::AppState::new_local("adm-secret"));
        for (body, key, expected) in [
            (r#"{"url":"https://example.com/"}"#, None, StatusCode::UNAUTHORIZED),
            (r#"{"url":"http://127.0.0.1/"}"#, Some(crate::state::DEFAULT_LOCAL_DEV_KEY), StatusCode::BAD_REQUEST),
        ] {
            let mut request = Request::post("/v1/tools/fetch");
            if let Some(key) = key { request = request.header("Authorization", format!("Bearer {key}")); }
            let response = app.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap();
            assert_eq!(response.status(), expected);
        }
        let (body, model) = super::prepare_native_web_request(
            super::NativeWebTool::Fetch, br#"{"url":"https://example.com/","model":" deepseek-flash "}"#,
        ).unwrap();
        assert_eq!(model, "deepseek-flash");
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap(), serde_json::json!({"url": "https://example.com/"}));
    }

    #[tokio::test]
    async fn async_and_batch_image_routes_and_token_count_routes_work() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state);

        // 1. POST /v1/images/generations/async -> 202 Accepted + GET /v1/images/tasks/{id}
        let req_async = Request::builder()
            .method("POST")
            .uri("/v1/images/generations/async")
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .header("Content-Type", "application/json")
            .body(Body::from(r#"{"model":"gpt-image-1","prompt":"neon city"}"#))
            .unwrap();
        let resp_async = app.clone().oneshot(req_async).await.unwrap();
        assert_eq!(resp_async.status(), axum::http::StatusCode::ACCEPTED);
        let bytes = axum::body::to_bytes(resp_async.into_body(), 16384).await.unwrap();
        let task_val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let task_id = task_val["id"].as_str().unwrap().to_string();
        assert!(task_id.starts_with("imgtask_"));

        let req_task = Request::builder()
            .method("GET")
            .uri(format!("/v1/images/tasks/{task_id}"))
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .body(Body::empty())
            .unwrap();
        let resp_task = app.clone().oneshot(req_task).await.unwrap();
        assert_eq!(resp_task.status(), axum::http::StatusCode::OK);

        // 2. POST /v1/images/batches -> 202 Accepted + GET /v1/images/batches/{id}
        let req_batch = Request::builder()
            .method("POST")
            .uri("/v1/images/batches")
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .header("Content-Type", "application/json")
            .body(Body::from(r#"{"requests":[{"model":"gpt-image-1","prompt":"sunset"},{"model":"gpt-image-1","prompt":"mountain"}]}"#))
            .unwrap();
        let resp_batch = app.clone().oneshot(req_batch).await.unwrap();
        assert_eq!(resp_batch.status(), axum::http::StatusCode::ACCEPTED);
        let bbytes = axum::body::to_bytes(resp_batch.into_body(), 16384).await.unwrap();
        let batch_val: serde_json::Value = serde_json::from_slice(&bbytes).unwrap();
        let batch_id = batch_val["id"].as_str().unwrap().to_string();
        assert!(batch_id.starts_with("imgbatch_"));
        assert_eq!(batch_val["total"], 2);

        let req_get_batch = Request::builder()
            .method("GET")
            .uri(format!("/v1/images/batches/{batch_id}"))
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .body(Body::empty())
            .unwrap();
        let resp_get_batch = app.clone().oneshot(req_get_batch).await.unwrap();
        assert_eq!(resp_get_batch.status(), axum::http::StatusCode::OK);

        // 3. POST /v1/messages/count_tokens + /v1/responses/input_tokens + GET /v1beta/models/{id}
        let req_ct = Request::builder()
            .method("POST")
            .uri("/v1/messages/count_tokens")
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .body(Body::from(r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"hello world"}]}"#))
            .unwrap();
        let resp_ct = app.clone().oneshot(req_ct).await.unwrap();
        assert_eq!(resp_ct.status(), axum::http::StatusCode::OK);
        let ct_val: serde_json::Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_ct.into_body(), 8192).await.unwrap())
                .unwrap();
        assert!(ct_val["input_tokens"].as_u64().unwrap() >= 1);

        let req_rt = Request::builder()
            .method("POST")
            .uri("/v1/responses/input_tokens")
            .header("Authorization", format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY))
            .body(Body::from(r#"{"model":"gpt-5.2","input":"hello responses"}"#))
            .unwrap();
        let resp_rt = app.clone().oneshot(req_rt).await.unwrap();
        assert_eq!(resp_rt.status(), axum::http::StatusCode::OK);
        let rt_val: serde_json::Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_rt.into_body(), 8192).await.unwrap())
                .unwrap();
        assert_eq!(rt_val["object"], "response.input_tokens");

        let req_gm = Request::builder()
            .method("GET")
            .uri(format!(
                "/v1beta/models/gemini-2.5-pro?key={}",
                crate::state::DEFAULT_LOCAL_DEV_KEY
            ))
            .body(Body::empty())
            .unwrap();
        let resp_gm = app.oneshot(req_gm).await.unwrap();
        assert_eq!(resp_gm.status(), axum::http::StatusCode::OK);
        let gm_val: serde_json::Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_gm.into_body(), 8192).await.unwrap())
                .unwrap();
        assert_eq!(gm_val["name"], "models/gemini-2.5-pro");
    }

    #[tokio::test]
    async fn transferred_account_uses_the_admin_proxy_and_keeps_its_approved_endpoint() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tower::ServiceExt;

        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
        let proxy_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = proxy.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                assert!(request.starts_with(b"GET http://upstream.example.com/v1/models HTTP/1.1\r\n"));
                let body = r#"{"data":[{"id":"fixture-model"}]}"#;
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        let state = crate::state::AppState::new_local("adm-secret");
        let owner = uuid::Uuid::parse_str("01930000-0000-7000-8000-000000000101").unwrap();
        let (member_token, member, _) = state.register_user(
            "Shared member", Some("shared@example.com".into()), "fixture-password", None, None,
        ).await.unwrap();
        {
            let mut records = state.records.write().await;
            records.tenants.get_mut(&owner).unwrap().allow_self_accounts = true;
            records.tenants.get_mut(&member.id).unwrap().allow_self_accounts = true;
        }
        let session = console_auth(&state).await;
        let app = super::build_app(state.clone());
        let call = |method, uri: String, auth: String, payload: Option<serde_json::Value>| {
            let request = Request::builder().method(method).uri(uri)
                .header("Authorization", auth).header("Content-Type", "application/json")
                .body(payload.map_or_else(Body::empty, |value| Body::from(value.to_string()))).unwrap();
            app.clone().oneshot(request)
        };
        let json_response = |response: axum::response::Response| async {
            let status = response.status();
            let body = to_bytes(response.into_body(), 16_384).await.unwrap();
            assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()
        };
        let admin = "Bearer adm-secret".to_string();
        let group = "01930000-0000-7000-8000-000000000001";
        let account = json_response(call("POST", "/admin/accounts".into(), admin.clone(), Some(serde_json::json!({
            "name":"Proxy transfer fixture", "enabled":false, "group_id":group,
            "role":"primary", "priority":5, "base_url":"http://upstream.example.com/v1",
            "credential":{"kind":"api_key","key":"fixture-key"},
            "proxy":{"mode":"static_proxy","url":proxy_url},
        }))).await.unwrap()).await;
        let id = account["id"].as_str().unwrap();
        let assignment_path = format!("/admin/accounts/{id}/assignment");
        let preview = json_response(call("GET", assignment_path.clone(), admin.clone(), None).await.unwrap()).await;
        assert_eq!(preview["keeps_proxy"], true);
        json_response(call("PUT", assignment_path.clone(), admin.clone(), Some(serde_json::json!({
            "owner_tenant_id":owner,"transfer_preview":preview["revision"],
        }))).await.unwrap()).await;
        assert!(state.router.get_account(id).is_none());
        let runtime = state.records.read().await.runtimes.get(id).unwrap().clone();
        assert!(runtime.public_only && matches!(runtime.proxy, refract_upstream::AccountProxyConfig::StaticProxy { .. }));
        let proxied = runtime.client(&state.clients).await.unwrap()
            .get("http://upstream.example.com/v1/models").timeout(std::time::Duration::from_secs(3))
            .send().await.unwrap();
        assert_eq!(proxied.status(), StatusCode::OK);
        let fetched = tokio::time::timeout(std::time::Duration::from_secs(3), call(
            "POST", "/api/user/accounts/fetch-models".into(), session.clone(),
            Some(serde_json::json!({"account_id":id})),
        )).await.unwrap().unwrap();
        assert_eq!(json_response(fetched).await["models"], serde_json::json!(["fixture-model"]));
        proxy_task.await.unwrap();

        let retargeted = call("POST", "/api/user/accounts".into(), session.clone(), Some(serde_json::json!({
            "id":id, "name":"Changed endpoint", "role":"primary", "priority":5,
            "base_url":"https://different.example.com",
        }))).await.unwrap();
        assert_eq!(retargeted.status(), StatusCode::BAD_REQUEST);

        let members_path = format!("/api/user/accounts/{id}/members");
        let member_auth = format!("Bearer {member_token}");
        let add_member = serde_json::json!({"identifier":"SHARED@example.com"});
        let added = json_response(call("POST", members_path.clone(), session.clone(), Some(add_member)).await.unwrap()).await;
        assert_eq!(added["items"][0]["id"], member.id.to_string());
        assert!(added["items"][0].get("email").is_none());
        assert!(state.records.read().await.accounts[id].usable_by_tenant(member.id));
        for method in ["GET", "POST"] {
            let body = (method == "POST").then(|| serde_json::json!({"identifier":"Admin"}));
            assert_eq!(call(method, members_path.clone(), member_auth.clone(), body).await.unwrap().status(), StatusCode::FORBIDDEN);
        }
        let member_path = format!("{members_path}/{}", member.id);
        assert_eq!(call("DELETE", member_path.clone(), member_auth, None).await.unwrap().status(), StatusCode::FORBIDDEN);
        let removed = json_response(call("DELETE", member_path, session.clone(), None).await.unwrap()).await;
        assert_eq!(removed["items"], serde_json::json!([]));
        assert!(!state.records.read().await.accounts[id].usable_by_tenant(member.id));

        json_response(call("PUT", assignment_path.clone(), admin.clone(), Some(serde_json::json!({
            "owner_tenant_id":member.id,"member_tenant_ids":[owner],
        }))).await.unwrap()).await;
        assert_eq!(call("GET", members_path.clone(), session.clone(), None).await.unwrap().status(), StatusCode::FORBIDDEN);
        json_response(call("PUT", assignment_path, admin.clone(), Some(serde_json::json!({
            "owner_tenant_id":owner,"member_tenant_ids":[member.id],
        }))).await.unwrap()).await;
        let platform_path = format!("/admin/accounts/{id}/platform");
        for _ in 0..2 {
            json_response(call("PUT", platform_path.clone(), admin.clone(), Some(serde_json::json!({
                "group_ids":[group], "role":"backup", "priority":8,
            }))).await.unwrap()).await;
        }
        let slot = state.router.get_account(id).unwrap();
        assert_eq!(slot.group_ids, [group]);
        assert_eq!(slot.role, refract_router::AccountRole::Backup);
        assert_eq!(slot.priority, 8);
        assert!(matches!(slot.health, refract_router::AccountHealth::Disabled { .. }));
        {
            let records = state.records.read().await;
            let account = &records.accounts[id];
            assert!(account.owner_tenant_id.is_none() && account.member_tenant_ids.is_empty());
            assert!(!account.enabled && !records.runtimes[id].public_only);
            assert!(matches!(&records.runtimes[id].proxy, refract_upstream::AccountProxyConfig::StaticProxy { url } if url == &proxy_url));
        }
        assert!(matches!(state.creds.get(id).await, Some(refract_upstream::AccountCredential::ApiKey { key, .. }) if key == "fixture-key"));
        assert_eq!(call("GET", members_path, session, None).await.unwrap().status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn account_recovery_clears_router_blocks_and_requires_self_account_ownership() {
        use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
        use chrono::{Duration, Utc};
        use serde_json::json;
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state.clone());
        let request = Request::post("/admin/accounts").header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json").body(Body::from(json!({
                "name":"Recovery fixture", "group_id":"01930000-0000-7000-8000-000000000001",
                "role":"primary", "priority":5, "enabled":false, "base_url":"https://upstream.example.com",
                "credential":{"kind":"api_key","key":"fixture-key"},
            }).to_string())).unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 16_384).await.unwrap();
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let id = value["id"].as_str().unwrap();
        let recover = |scope: &str, auth: &str| {
            app.clone().oneshot(Request::post(format!("{scope}/accounts/{id}/clear-status"))
                .header("Authorization", auth).body(Body::empty()).unwrap())
        };
        assert_eq!(recover("/admin", "Bearer adm-secret").await.unwrap().status(), StatusCode::BAD_REQUEST);
        let tenant_id = uuid::Uuid::parse_str("01930000-0000-7000-8000-000000000101").unwrap();
        let deadline = Utc::now() + Duration::minutes(10);
        {
            let mut records = state.records.write().await;
            records.tenants.get_mut(&tenant_id).unwrap().allow_self_accounts = true;
            let account = records.accounts.get_mut(id).unwrap();
            account.enabled = true;
            account.auth_error = Some("上游账号或计费异常（HTTP 402），请检查上游账号".into());
            account.rate_limit_reset_at = Some(deadline);
            account.overload_until = Some(deadline);
            account.model_rate_limits.insert("fixture-model".into(), deadline);
            account.oauth_quota = Some(crate::state::OAuthQuotaSnapshot {
                window_5h_used_pct: Some(100),
                window_5h_reset_at: Some(deadline),
                ..Default::default()
            });
            state.sync_account_constraints_to_router(account);
            let limits = state.router.get_constraints(id).unwrap();
            assert_eq!(limits.quota_5h_used_pct, Some(100.0));
            assert!(limits.model_rate_limits_epoch.contains_key("fixture-model"));
            account.model_rate_limits.clear();
            account.oauth_quota.as_mut().unwrap().window_5h_absent = true;
            state.sync_account_constraints_to_router(account);
            let limits = state.router.get_constraints(id).unwrap();
            assert!(limits.model_rate_limits_epoch.is_empty());
            assert_eq!(limits.quota_5h_used_pct, None);
            assert_eq!(limits.quota_5h_reset_at_epoch, None);
            account.model_rate_limits.insert("fixture-model".into(), deadline);
            state.sync_account_constraints_to_router(account);
            let mut slot = state.router.get_account(id).unwrap();
            slot.health = refract_router::AccountHealth::AuthExpired {
                since: std::time::Instant::now(), reason: "fixture".into(),
            };
            state.router.upsert_account(slot);
        }
        let session = console_auth(&state).await;
        assert_eq!(recover("/api/user", &session).await.unwrap().status(), StatusCode::FORBIDDEN);
        assert_eq!(recover("/admin", "Bearer adm-secret").await.unwrap().status(), StatusCode::OK);
        let constraints = state.router.get_constraints(id).unwrap();
        assert!(!constraints.auth_error && constraints.model_rate_limits_epoch.is_empty());
        assert!(constraints.rate_limit_reset_at_epoch.is_none() && constraints.overload_until_epoch.is_none());
        assert_eq!(state.router.get_account(id).unwrap().health, refract_router::AccountHealth::Healthy);
        {
            let mut records = state.records.write().await;
            let account = records.accounts.get_mut(id).unwrap();
            assert!(account.auth_error.is_none() && account.model_rate_limits.is_empty());
            account.owner_tenant_id = Some(tenant_id);
            account.apply_billing_cooldown(Utc::now());
            state.router.remove_account(id);
        }
        assert_eq!(recover("/api/user", &session).await.unwrap().status(), StatusCode::OK);
        let records = state.records.read().await;
        assert!(records.accounts[id].temp_unschedulable_until.is_none());
        assert!(records.accounts[id].temp_unschedulable_reason.is_none());
    }

    #[tokio::test]
    async fn self_account_edit_preserves_admin_assigned_proxy_and_note() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let tenant_id = uuid::Uuid::parse_str("01930000-0000-7000-8000-000000000101").unwrap();
        {
            let mut guard = state.records.write().await;
            guard.tenants.get_mut(&tenant_id).unwrap().allow_self_accounts = true;
            guard.managed_proxies.push(crate::state::ManagedProxyRecord {
                id: "proxy-jp-1".to_string(),
                name: "JP Node".to_string(),
                kind: "static".to_string(),
                server: "127.0.0.1".to_string(),
                port: 7890,
                protocol: "http".to_string(),
                country: "JP".to_string(),
                source_subscription_id: None,
                proxy_url: Some("http://127.0.0.1:7890".to_string()),
                username: None,
                password: None,
                enabled: true,
                latency_ms: None,
                last_ok: None,
                last_error: None,
                last_checked_at: None,
                exit_ip: None,
                exit_country: None,
                platform_checks: Default::default(),
                gemini_warning: None,
            });
        }
        let app = super::build_app(state.clone());

        // User creates a BYO self-account
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/user/accounts")
            .header("Authorization", console_auth(&state).await)
            .header("Content-Type", "application/json")
            .body(Body::from(
                r#"{"name":"MyBYO","note":"  Team subscription  ","platform":"openai","role":"primary","priority":1,"proxy_id":"proxy-jp-1","base_url":"https://api.openai.com","credential":{"kind":"api_key","key":"sk-byo-1"}}"#,
            ))
            .unwrap();
        let create_resp = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_resp.status(), axum::http::StatusCode::OK);
        let acc_val: serde_json::Value =
            serde_json::from_slice(&axum::body::to_bytes(create_resp.into_body(), 16384).await.unwrap())
                .unwrap();
        assert_eq!(acc_val["concurrency_limit"], 5);
        assert_eq!(acc_val["admin_managed_proxy"], false);
        assert!(acc_val["proxy_id"].is_null());
        let acc_id = acc_val["id"].as_str().unwrap().to_string();

        // Admin assigns proxy-jp-1 to the user's self-added account
        let assign_req = Request::builder()
            .method("PUT")
            .uri(format!("/admin/accounts/{acc_id}/proxy"))
            .header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(r#"{"proxy_id":"proxy-jp-1"}"#))
            .unwrap();
        let assign_resp = app.clone().oneshot(assign_req).await.unwrap();
        assert_eq!(assign_resp.status(), axum::http::StatusCode::OK);

        // User subsequently edits the account name without passing proxy_id
        let edit_req = Request::builder()
            .method("POST")
            .uri("/api/user/accounts")
            .header("Authorization", console_auth(&state).await)
            .header("Content-Type", "application/json")
            .body(Body::from(format!(
                r#"{{"id":"{acc_id}","name":"MyBYO-Renamed","platform":"openai","role":"primary","priority":2,"concurrency_limit":3,"base_url":"https://api.openai.com"}}"#
            )))
            .unwrap();
        let edit_resp = app.oneshot(edit_req).await.unwrap();
        assert_eq!(edit_resp.status(), axum::http::StatusCode::OK);

        let guard = state.records.read().await;
        let saved = guard.accounts.get(&acc_id).unwrap();
        assert_eq!(saved.note, "Team subscription");
        assert_eq!(saved.priority, 2);
        assert_eq!(saved.concurrency_limit, Some(3));
        assert_eq!(saved.proxy_id.as_deref(), Some("proxy-jp-1"));
        assert!(saved.admin_managed_proxy);
        assert!(matches!(
            saved.runtime.proxy,
            refract_upstream::AccountProxyConfig::StaticProxy { .. }
        ));
    }

    #[test]
    fn normalize_account_groups_allows_empty_unbound_channel() {
        let (primary, ids) = super::normalize_account_groups(None, Vec::new());
        assert!(primary.is_empty());
        assert!(ids.is_empty());

        let (primary2, ids2) =
            super::normalize_account_groups(Some("  ".to_string()), vec!["".to_string()]);
        assert!(primary2.is_empty());
        assert!(ids2.is_empty());

        let (primary3, ids3) = super::normalize_account_groups(
            Some("grp-1".to_string()),
            vec!["grp-1".to_string(), "grp-2".to_string()],
        );
        assert_eq!(primary3, "grp-1");
        assert_eq!(ids3, vec!["grp-1", "grp-2"]);
    }

    #[test]
    fn codex_reset_credits_accepts_detail_and_usage_shapes() {
        let summary = super::parse_codex_reset_credits(&serde_json::json!({
            "rate_limit_reset_credits": {"available_count": "0"},
        })).unwrap();
        assert_eq!(summary.available_count, 0);
        assert!(summary.expirations.is_empty());

        let details = super::parse_codex_reset_credits(&serde_json::json!({
            "items": [
                {"resetType": "codex_rate_limits", "status": "available", "expiresAt": "2027-01-08T08:00:00Z"},
                {"reset_type": "codex_rate_limits", "status": "consumed", "expires_at": "2027-01-07T08:00:00Z"},
                {"reset_type": "other", "status": "available"},
                {"status": "available", "expires_at": "2026-12-31T00:00:00Z"},
            ]
        })).unwrap();
        assert_eq!(details.available_count, 2);
        assert_eq!(details.expirations[0].to_rfc3339(), "2026-12-31T00:00:00+00:00");
        assert!(super::parse_codex_reset_credits(&serde_json::json!({"rate_limit": {}})).is_none());
    }

    #[tokio::test]
    async fn model_catalog_keeps_exclusive_groups_and_prices_with_authorized_sessions() {
        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let (unauthorized, _, _) = state.register_user("catalog-viewer", None, "test-password", None, None).await.unwrap();
        let (authorized, tenant, _) = state.register_user("catalog-member", None, "test-password", None, None).await.unwrap();
        let app = super::build_app(state.clone());
        let id = state.records.read().await.groups[0].id.clone();
        let model = "gpt-6.2-sol";
        let response = app.clone().oneshot(
            Request::post("/admin/accounts").header("Authorization", "Bearer adm-secret")
                .header("Content-Type", "application/json")
                .body(Body::from(serde_json::json!({
                    "group_id": id, "name": "Catalog fixture", "role": "primary", "priority": 10,
                    "base_url": "https://example.com", "credential": {"kind": "api_key", "key": "fixture"},
                    "allowed_models": [model],
                }).to_string())).unwrap(),
        ).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let mut prices = state.cache.pricing_snapshot().await;
        let (exclusive, empty_group) = {
            let mut records = state.records.write().await;
            let group = records.groups.iter_mut().find(|group| group.id == id).unwrap();
            group.visibility = refract_router::GroupVisibility::Exclusive;
            let mut empty = group.clone();
            empty.id = uuid::Uuid::now_v7().to_string();
            empty.slug = "empty-fixture".into();
            empty.visibility = refract_router::GroupVisibility::Public;
            let empty_id = empty.id.clone();
            records.groups.push(empty);
            records.tenants.get_mut(&tenant.id).unwrap().allowed_exclusive_groups.push(id.clone());
            (id, empty_id)
        };
        prices.upsert(serde_json::from_value(serde_json::json!({
            "id": "exclusive-only-pricing", "model_id": model, "name": "exclusive-only-pricing",
            "enabled": true, "group_ids": [exclusive], "mode": {
                "mode": "per_token", "input_per_m_nano": 1, "output_per_m_nano": 1,
                "cache_read_per_m_nano": 0, "cache_write_5m_per_m_nano": 0, "cache_write_1h_per_m_nano": 0,
            },
        })).unwrap());
        state.cache.replace_pricing(prices).await;
        for (path, token, permitted) in [
            ("/api/public/catalog", None, false),
            ("/api/public/catalog", Some(authorized.as_str()), false),
            ("/api/user/catalog", Some(unauthorized.as_str()), false),
            ("/api/user/catalog", Some(authorized.as_str()), true),
            ("/api/user/catalog", Some("adm-secret"), true),
        ] {
            let mut request = Request::get(path);
            if let Some(token) = token {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
            let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let groups = data["groups"].as_array().unwrap();
            assert_eq!(groups.iter().any(|group| group["id"] == exclusive), permitted);
            assert!(!groups.iter().any(|group| group["id"] == empty_group));
            assert_eq!(data["models"].as_array().unwrap().iter().any(|model| {
                model["rule"]["id"] == "exclusive-only-pricing"
            }), permitted);
        }
        let unauthorized = app.oneshot(
            Request::get("/api/user/catalog").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(unauthorized.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn agent_setup_prompt_is_served_as_utf8() {
        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;

        let mut state = crate::state::AppState::new_local("adm-secret");
        let web_dir = std::env::temp_dir().join(format!("refract-web-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(web_dir.join("agent-setup")).unwrap();
        std::fs::write(web_dir.join("index.html"), "<html></html>").unwrap();
        std::fs::write(web_dir.join("agent-setup/prompt.md"), "# 接入指南").unwrap();
        state.web_dir = Some(web_dir.clone());
        let app = super::build_app(state);
        for method in ["GET", "HEAD"] {
            let response = app.clone().oneshot(
                Request::builder().method(method).uri("/agent-setup/prompt.md").body(Body::empty()).unwrap(),
            ).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            assert_eq!(response.headers()["content-type"], "text/plain; charset=utf-8");
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(&body[..], if method == "GET" { "# 接入指南".as_bytes() } else { b"" });
        }
        std::fs::remove_file(web_dir.join("agent-setup/prompt.md")).unwrap();
        std::fs::remove_file(web_dir.join("index.html")).unwrap();
        std::fs::remove_dir(web_dir.join("agent-setup")).unwrap();
        std::fs::remove_dir(web_dir).unwrap();
    }

    #[tokio::test]
    async fn disabled_fixed_group_blocks_inference_but_remains_visible_on_the_key() {
        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let raw_key = crate::state::DEFAULT_LOCAL_DEV_KEY;
        let key = state.authenticate_api_key(raw_key).await.unwrap();
        let session = console_auth(&state).await;
        // Warm the authentication cache before disabling the group.
        let mut records = state.records.write().await;
        let group = records.groups.iter_mut().find(|group| group.id == key.group_id.to_string()).unwrap();
        group.enabled = false;
        state.router.register_group(group.clone());
        drop(records);
        let app = super::build_app(state);
        let call = |method: &str, uri: &str, auth: String, body: &'static str| {
            app.clone().oneshot(Request::builder().method(method).uri(uri).header("Authorization", auth)
                .header("Content-Type", "application/json").body(Body::from(body)).unwrap())
        };
        for (uri, body) in [
            ("/v1/responses", r#"{"model":"gpt-6.2-sol","input":"test"}"#),
            ("/v1/chat/completions", r#"{"model":"gpt-6.2-sol","messages":[]}"#),
            ("/v1/images/generations", r#"{"model":"gpt-image-1","prompt":"test"}"#),
            ("/v1/embeddings", r#"{"model":"text-embedding-3-small","input":"test"}"#),
        ] {
            let response = call("POST", uri, format!("Bearer {raw_key}"), body).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN, "{uri}");
        }
        let response = call("GET", "/api/user/keys", session, "").await.unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(data["items"][0]["group_status"], "disabled");
        let response = call("GET", "/v1/models", format!("Bearer {raw_key}"), "").await.unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(data["data"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn self_account_usage_is_owned_and_excluded_from_platform_group_stats() {
        use axum::{body::{Body, to_bytes}, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let key = crate::state::DEFAULT_LOCAL_DEV_KEY;
        let snap = state.authenticate_api_key(key).await.unwrap();
        let console = console_auth(&state).await;
        let app = super::build_app(state.clone());
        let request = |method: &str, uri: &str, body: Body| {
            let authorization = if uri.starts_with("/api/user/accounts") {
                console.clone()
            } else {
                format!("Bearer {key}")
            };
            Request::builder().method(method).uri(uri)
                .header("Authorization", authorization)
                .header("Content-Type", "application/json")
                .body(body).unwrap()
        };
        let read = |response: axum::response::Response| async {
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert!(status.is_success(), "{status}: {}", String::from_utf8_lossy(&body));
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()
        };
        let created = read(app.clone().oneshot(request(
            "POST", "/api/user/accounts", Body::from(
                r#"{"name":"Personal channel","platform":"openai","role":"primary","priority":1,"base_url":"https://example.invalid","credential":{"kind":"api_key","key":"sk-test"}}"#,
            ),
        )).await.unwrap()).await;
        let account_id = created["id"].as_str().unwrap();
        let event = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(),
            tenant_id: snap.tenant_id,
            api_key_id: snap.api_key_id,
            api_key_name: "test".to_string(),
            group_id: snap.group_id,
            account_id: Some(account_id.parse().unwrap()),
            model: "gpt-test".to_string(),
            ingress_protocol: refract_ir::Protocol::OpenAiResponses,
            upstream_protocol: refract_ir::Protocol::OpenAiResponses,
            execution_path: refract_ir::ExecutionPath::FastPath,
            status_code: 200,
            usage: Default::default(),
            metrics: refract_ir::RequestMetrics { ttft_ms: Some(200), total_duration_ms: 500 },
            cost: Default::default(),
            upstream_cost_nano_cny: 0,
            a6_cost_pending: false,
            failover_compensated: false,
            compensated_cost_nano_cny: 0,
            profit_nano_cny: 0,
            error_kind: None,
            request_mode: None,
            reasoning_effort: None,
            upstream_status_code: None,
            upstream_error_message: None,
            upstream_error_detail: None,
            is_self_account: true,
            client_ip: None,
        };
        let excluded = uuid::Uuid::now_v7();
        {
            let mut records = state.records.write().await;
            let mut tenant = records.tenants[&snap.tenant_id].clone();
            tenant.id = excluded;
            records.tenants.insert(excluded, tenant);
        }
        let platform_event = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(), account_id: None, is_self_account: false,
            tenant_id: excluded,
            usage: refract_ir::NormalizedUsage { uncached_input_tokens: 10, cache_read_tokens: 90, ..Default::default() },
            ..event.clone()
        };
        let low_cache_event = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(),
            tenant_id: snap.tenant_id,
            usage: refract_ir::NormalizedUsage { uncached_input_tokens: 95, cache_read_tokens: 5, ..Default::default() },
            ..platform_event.clone()
        };
        let threshold_event = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(),
            tenant_id: snap.tenant_id,
            usage: refract_ir::NormalizedUsage { uncached_input_tokens: 90, cache_read_tokens: 10, ..Default::default() },
            ..platform_event.clone()
        };
        state.mem_logs.batches.lock().await.push(vec![event, platform_event, low_cache_event.clone(), threshold_event]);

        let usage = read(app.clone().oneshot(request(
            "GET", "/api/user/usage?group_id=self_account", Body::empty(),
        )).await.unwrap()).await;
        assert_eq!(usage["items"].as_array().unwrap().len(), 1);
        assert_eq!(usage["items"][0]["group_name"], "自建账号");

        let groups = read(app.clone().oneshot(request(
            "GET", "/api/monitor/groups?range=90m", Body::empty(),
        )).await.unwrap()).await;
        let group_id = snap.group_id.to_string();
        let group = groups["items"].as_array().unwrap().iter().find(|item| item["id"] == group_id).unwrap();
        assert_eq!(group["total_requests"], 3);
        assert_eq!(group["success_count"], 3);
        assert_eq!(group["cache_hit_rate"], 0.5);
        let last_bucket = &group["buckets"][17];
        assert_eq!(last_bucket["success"], 3);
        assert_eq!(last_bucket["cache_hit_rate"], 0.5);

        let update = Request::builder().method("PUT").uri("/admin/settings/general")
            .header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(serde_json::json!({"channel_cache_excluded_user_ids": [excluded]}).to_string())).unwrap();
        let settings = read(app.clone().oneshot(update).await.unwrap()).await;
        assert_eq!(settings["site"]["channel_cache_excluded_user_ids"], serde_json::json!([excluded]));
        let groups = read(app.clone().oneshot(request(
            "GET", "/api/monitor/groups?range=90m", Body::empty(),
        )).await.unwrap()).await;
        let group = groups["items"].as_array().unwrap().iter().find(|item| item["id"] == group_id).unwrap();
        let last_bucket = &group["buckets"][17];
        assert_eq!(group["total_requests"], 3);
        assert_eq!(group["success_count"], 3);
        assert_eq!(group["avg_ttft_ms"], 200.0);
        assert_eq!(group["cache_hit_rate"], 0.1);
        assert_eq!(last_bucket["success"], 3);
        assert_eq!(last_bucket["cache_hit_rate"], 0.1);

        let update = Request::builder().method("PUT").uri("/admin/settings/general")
            .header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(r#"{"channel_cache_min_hit_pct":0,"channel_cache_excluded_user_ids":[]}"#)).unwrap();
        let settings = read(app.clone().oneshot(update).await.unwrap()).await;
        assert_eq!(settings["site"]["channel_cache_min_hit_pct"], 0);
        let groups = read(app.clone().oneshot(request(
            "GET", "/api/monitor/groups?range=90m", Body::empty(),
        )).await.unwrap()).await;
        let group = groups["items"].as_array().unwrap().iter().find(|item| item["id"] == group_id).unwrap();
        assert_eq!(group["total_requests"], 3);
        assert!((group["cache_hit_rate"].as_f64().unwrap() - 0.35).abs() < 1e-10);

        let stats_url = format!("/api/user/accounts/{account_id}/stats?range=90m");
        let stats = read(app.clone().oneshot(request("GET", &stats_url, Body::empty())).await.unwrap()).await;
        assert_eq!(stats["windows"]["90m"]["requests"], 1);
        assert_eq!(stats["windows"]["90m"]["avg_ttft_ms"], 200);
        assert_eq!(stats["buckets"].as_array().unwrap().len(), 18);

        {
            let mut records = state.records.write().await;
            let index = records.groups.iter().position(|group| group.id == group_id).unwrap();
            let mut deleted = records.groups.remove(index);
            deleted.name = "DeepSeek-OD".into();
            records.deleted_groups.insert(group_id.clone(), deleted);
        }
        let historical = read(app.clone().oneshot(request(
            "GET", &format!("/api/user/usage?group_id={group_id}"), Body::empty(),
        )).await.unwrap()).await;
        assert!(historical["filter_options"]["groups"].as_array().unwrap().iter()
            .any(|group| group["id"] == group_id && group["name"] == "DeepSeek-OD"));
        let items = historical["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|row| row["group_name"] == "DeepSeek-OD"));

        let mut cancelled = low_cache_event;
        cancelled.request_id = uuid::Uuid::now_v7();
        cancelled.status_code = 499;
        cancelled.error_kind = Some("StreamInterrupted".to_string());
        let mut empty = cancelled.clone();
        empty.request_id = uuid::Uuid::now_v7();
        empty.usage = Default::default();
        state.enqueue_charge(empty).await;
        cancelled.upstream_error_message = Some("client cancelled".to_string());
        state.enqueue_charge(cancelled).await;
        state.shutdown_ledger().await;
        let details = read(app.clone().oneshot(request(
            "GET", "/api/user/usage?view=details", Body::empty(),
        )).await.unwrap()).await;
        let cancelled: Vec<_> = details["items"].as_array().unwrap().iter()
            .filter(|row| row["status_code"] == 499).collect();
        assert_eq!(cancelled.len(), 1);
        assert!(cancelled[0]["error_kind"].is_null());
        let errors = read(app.clone().oneshot(request(
            "GET", "/api/user/usage?view=errors", Body::empty(),
        )).await.unwrap()).await;
        assert!(errors["items"].as_array().unwrap().is_empty());

        let rejected = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(),
            status_code: 400,
            error_kind: Some("ModelNotFound".into()),
            upstream_status_code: Some(400),
            upstream_error_message: Some("Unsupported value: 'none' for reasoning.effort at (https://upstream.example.com/v1?key=secret), origin api.internal and 192.0.2.4".into()),
            upstream_error_detail: Some(r#"{"kind":"BadRequest","upstream_type":"invalid_request_error","internal":"admin-only"}"#.into()),
            ..state.mem_logs.batches.lock().await[0][0].clone()
        };
        let blocked = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(), status_code: 502,
            error_kind: Some("UpstreamUnavailable".into()),
            upstream_error_message: Some("private provider diagnostics".into()),
            ..rejected.clone()
        };
        let policy_rejection = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(), status_code: 502,
            error_kind: Some("UpstreamUnavailable".into()),
            upstream_status_code: Some(502),
            upstream_error_message: Some("Invalid prompt: your prompt was flagged as potentially violating our usage policy. Please try again with a different prompt: https://upstream.example.com/v1?key=secret".into()),
            upstream_error_detail: Some(r#"{"kind":"UpstreamUnavailable","upstream_type":"upstream_error","internal":"admin-only"}"#.into()),
            ..rejected.clone()
        };
        let policy_id = policy_rejection.request_id.to_string();
        let blocked_id = blocked.request_id.to_string();
        let proxy_failure = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(), status_code: 502, upstream_status_code: Some(502),
            error_kind: Some("UpstreamUnavailable".into()),
            upstream_error_message: Some(r#"{"type":"[upstream-url-redacted] 502: Bad gateway","detail":"Internal response","error_name":"origin_bad_gateway","ray_id":"a6e6ca4d1f12d753","zone":"api.hyhawang.com","cloudflare_error":true}"#.into()),
            upstream_error_detail: Some(r#"{"kind":"UpstreamUnavailable","upstream_type":"upstream_error","zone":"api.hyhawang.com"}"#.into()),
            ..rejected.clone()
        };
        let proxy_id = proxy_failure.request_id.to_string();
        state.mem_logs.batches.lock().await.push(vec![rejected, blocked, policy_rejection, proxy_failure]);
        let errors = read(app.clone().oneshot(request(
            "GET", "/api/user/usage?group_id=self_account&view=errors", Body::empty(),
        )).await.unwrap()).await;
        let rows = errors["items"].as_array().unwrap();
        let rejected = rows.iter().find(|row| row["status_code"] == 400).unwrap();
        let original = &rejected["user_error_original"];
        let message = original["message"].as_str().unwrap();
        assert_eq!(original["kind"], "BadRequest");
        assert_eq!(original["http_status"], 400);
        assert_eq!(original["upstream_type"], "invalid_request_error");
        assert!(original["upstream_code"].is_null());
        assert!(original.get("internal").is_none());
        assert!(message.contains("reasoning.effort") && message.contains("***"));
        assert!(!["upstream.example.com", "secret", "api.internal", "192.0.2.4"].iter().any(|value| message.contains(value)));
        assert!(rejected.get("upstream_error_detail").is_none());
        let blocked = rows.iter().find(|row| row["id"] == blocked_id).unwrap();
        assert!(blocked.get("user_error_original").is_none());
        assert_eq!(blocked["affects_channel_availability"], true);
        let policy = rows.iter().find(|row| row["id"] == policy_id).unwrap();
        assert_eq!(policy["error_source"], "request");
        assert_eq!(policy["affects_channel_availability"], false);
        assert_eq!(policy["user_error_original"]["http_status"], 502);
        assert_eq!(policy["user_error_original"]["message"], "Invalid prompt: your prompt was flagged as potentially violating our usage policy. Please try again with a different prompt: ***");
        assert!(policy["user_error_original"].get("internal").is_none());
        let proxy = rows.iter().find(|row| row["id"] == proxy_id).unwrap();
        assert_eq!(proxy["user_error_original"]["http_status"], 502);
        assert_eq!(proxy["user_error_original"]["upstream_code"], "origin_bad_gateway");
        assert_eq!(proxy["user_error_original"]["message"], "The origin web server returned an invalid or incomplete response.");
        assert!(!proxy.to_string().contains("api.hyhawang.com"));
        assert!(!proxy.to_string().contains("a6e6ca4d1f12d753"));
        let html = super::RequestChargeEvent {
            request_id: uuid::Uuid::now_v7(), status_code: 422,
            upstream_error_message: Some("HTTP 422: &lt;html&gt;private origin&lt;/html&gt;".into()),
            ..state.mem_logs.batches.lock().await.last().unwrap()[0].clone()
        };
        assert!(crate::pipeline::user_error_original(&html).is_none());
        assert_eq!(crate::pipeline::sanitize_user_error(html.status_code, html.error_kind.as_deref(), html.upstream_error_message.as_deref()).0, "upstream");

        for uri in ["/api/channel-monitor", "/admin/channel-monitor?scope=self_accounts"] {
            let response = app.clone().oneshot(request("GET", uri, Body::empty())).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
        }
        for (scope, includes_personal_channel) in [("platform", false), ("self_accounts", true)] {
            let req = Request::builder()
                .uri(format!("/admin/channel-monitor?scope={scope}"))
                .header("Authorization", "Bearer adm-secret")
                .body(Body::empty()).unwrap();
            let response = read(app.clone().oneshot(req).await.unwrap()).await;
            let nodes = response["items"].as_array().unwrap();
            let personal = nodes.iter().find(|node| node["id"] == account_id);
            assert_eq!(personal.is_some(), includes_personal_channel);
            if let Some(node) = personal {
                assert!(node["owner_username"].is_string());
                assert_eq!(node["health"], "untested");
            }
        }

        let now = chrono::Utc::now();
        let old_event = |days, model: &str, template: &super::RequestChargeEvent| {
            let at = now - chrono::Duration::days(days);
            let id = uuid::Uuid::new_v7(uuid::Timestamp::from_unix_time(
                at.timestamp() as u64, at.timestamp_subsec_nanos(), 0, 0,
            ));
            super::RequestChargeEvent { request_id: id, model: model.into(), ..template.clone() }
        };
        {
            let mut batches = state.mem_logs.batches.lock().await;
            let template = &batches[0][0];
            let historical = vec![old_event(2, "model-from-this-week", template), old_event(8, "older-model", template)];
            batches.push(historical);
        }
        let stats = read(app.clone().oneshot(Request::builder()
            .uri(format!("/admin/accounts/{account_id}/stats"))
            .header("Authorization", "Bearer adm-secret")
            .body(Body::empty()).unwrap()).await.unwrap()).await;
        let recent = stats["windows"]["24h"]["requests"].as_u64().unwrap();
        assert_eq!(stats["windows"]["7d"]["requests"], recent + 1);
        assert_eq!(stats["windows"]["all"]["requests"], recent + 2);
        assert_eq!(stats["top_models_by_window"]["24h"].as_array().unwrap().len(), 1);
        assert_eq!(stats["top_models_by_window"]["7d"].as_array().unwrap().len(), 2);
        assert_eq!(stats["top_models_by_window"]["all"].as_array().unwrap().len(), 3);

        state.records.write().await.accounts.get_mut(account_id).unwrap().owner_tenant_id = Some(uuid::Uuid::now_v7());
        let response = app.oneshot(request("GET", &stats_url, Body::empty())).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    }



    #[tokio::test]
    async fn non_ws_get_responses_returns_clear_405_and_self_account_defaults_ws_true() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state.clone());

        // Plain GET /v1/responses (e.g. after 301 http->https downgrade) returns 405 JSON guidance
        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/responses")
                    .header(
                        "Authorization",
                        format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
        let body_bytes = axum::body::to_bytes(get_resp.into_body(), 16384).await.unwrap();
        let body_str = String::from_utf8_lossy(&body_bytes);
        assert!(body_str.contains("WebSocket"));
        assert!(body_str.contains("POST"));

        // Self account created without responses_websocket defaults to true
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/user/accounts")
            .header(
                "Authorization",
                console_auth(&state).await,
            )
            .header("Content-Type", "application/json")
            .body(Body::from(
                r#"{"name":"SelfWSDefault","platform":"openai","role":"primary","priority":1,"base_url":"https://chatgpt.com/backend-api/codex","credential":{"kind":"api_key","key":"sk-self-test"}}"#,
            ))
            .unwrap();
        let create_resp = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_resp.status(), axum::http::StatusCode::OK);
        let acc_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        let acc_id = acc_val["id"].as_str().unwrap();
        assert_eq!(acc_val["responses_websocket"], serde_json::json!(true));
        let guard = state.records.read().await;
        assert!(guard.accounts.get(acc_id).unwrap().responses_websocket);
    }

    #[tokio::test]
    async fn api_key_balance_endpoints_return_sub2api_and_openai_schemas() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state);

        // Unauthorized without key
        let no_key = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/usage")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_key.status(), axum::http::StatusCode::UNAUTHORIZED);

        // /v1/usage
        let usage_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/usage")
                    .header(
                        "Authorization",
                        format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(usage_resp.status(), axum::http::StatusCode::OK);
        let usage_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(usage_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        assert_eq!(usage_val["isValid"], serde_json::json!(true));
        assert_eq!(usage_val["mode"], serde_json::json!("unrestricted"));
        assert!(usage_val["remaining"].as_f64().is_some());
        assert!(usage_val["balance"].as_f64().is_some());

        // /v1/sub2api/billing
        let billing_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/sub2api/billing")
                    .header("x-api-key", crate::state::DEFAULT_LOCAL_DEV_KEY)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(billing_resp.status(), axum::http::StatusCode::OK);
        let billing_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(billing_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        assert_eq!(billing_val["object"], serde_json::json!("sub2api.key_billing"));
        assert!(billing_val["effective_rate_multiplier"].as_f64().is_some());

        // /v1/dashboard/billing/subscription & /api/v1/user/balance
        let sub_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/dashboard/billing/subscription")
                    .header(
                        "Authorization",
                        format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sub_resp.status(), axum::http::StatusCode::OK);
        let sub_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(sub_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        assert_eq!(sub_val["object"], serde_json::json!("billing_subscription"));
        assert!(sub_val["hard_limit_usd"].as_f64().is_some());

        let bal_resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/user/balance")
                    .header(
                        "Authorization",
                        format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bal_resp.status(), axum::http::StatusCode::OK);
        let bal_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(bal_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        assert_eq!(bal_val["code"], serde_json::json!(0));
        assert!(bal_val["data"]["remaining"].as_f64().is_some());
    }

    #[tokio::test]
    async fn group_probe_resolves_mapped_alias_and_does_not_guess_image_model() {
        use super::*;
        use axum::body::Body;
        use tower::ServiceExt;

        let state = AppState::new_local("probe-test-admin");
        let mut group: GroupConfig = serde_json::from_value(json!({
            "id": Uuid::now_v7(), "slug": "probe-alias", "name": "Probe alias",
            "category": "open_ai", "rate_multiplier_bps": 10000, "restrict_models": true,
            "supported_models": [], "fallback_protocols": [], "model_mapping": {"client-model": "group-model"}
        })).unwrap();
        let id = group.id.clone();
        state.records.write().await.groups.push(group.clone());
        let app = build_app(state.clone());
        let req = Request::builder().method("POST").uri("/admin/accounts")
            .header("Authorization", "Bearer probe-test-admin")
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "group_id": id, "name": "Probe fixture", "role": "primary", "priority": 10,
                "base_url": "https://example.com", "enabled": false,
                "credential": {"kind": "api_key", "key": "probe-fixture"},
                "model_mapping": {"group-model": "provider-model"},
                "upstream_models": ["provider-model", "gpt-image-1"]
            }).to_string())).unwrap();
        let response = app.oneshot(req).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 16_384).await.unwrap();
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let records = state.records.read().await;
        let account = records.accounts.values().find(|account| account.name == "Probe fixture").unwrap();
        assert_eq!(group_probe_models_for_account(account, &[group.clone()]), ["provider-model"]);
        assert_eq!(pick_probe_model_for_bound_groups(account, &[group.clone()], Protocol::OpenAiImage, None, None), None);
        assert_eq!(pick_probe_model_for_bound_groups(account, &[group.clone()], Protocol::OpenAiChat, None, None).as_deref(), Some("provider-model"));
        assert_eq!(pick_probe_model_for_bound_groups(account, std::slice::from_ref(&group),
            Protocol::OpenAiResponses, Some("client-model"), None).as_deref(), Some("provider-model"));
        group.model_mapping.clear();
        assert!(group_probe_models_for_account(account, &[group]).is_empty());
        let mut account = account.clone();
        let responses = Protocol::OpenAiResponses;
        let chat = Protocol::OpenAiChat;
        account.runtime.endpoint.enabled_protocols.extend([responses, chat]);
        account.record_protocol("provider-model", responses.id(),
            ProtocolProbeStatus::Inconclusive { reason: "验证超时".into() }, Default::default());
        let direct = Some((responses, ExecutionPath::FastPath));
        assert_eq!(account.select_model_protocol(responses, &[chat], "provider-model"), direct);
        account.record_protocol("provider-model", chat.id(), ProtocolProbeStatus::Supported, Default::default());
        assert_eq!(account.select_model_protocol(responses, &[chat], "provider-model"),
            Some((chat, ExecutionPath::IrPath)));
        assert_eq!(account.select_model_protocol(responses, &[], "provider-model"), direct);
        assert_eq!(account.select_model_protocol(responses, &[chat], "another-model"), direct);
        account.protocol_probe_models.insert(responses, "legacy".into());
        account.record_protocol("legacy", chat.id(), ProtocolProbeStatus::Supported, Default::default());
        for (reason, expected) in [
            ("request failed: error sending request for url (https://example.com)", Some((chat, ExecutionPath::IrPath))),
            ("HTTP 502 Bad Gateway: upstream unavailable", Some((chat, ExecutionPath::IrPath))),
            ("HTTP 400 Bad Request: invalid parameter", direct),
            ("HTTP 429 Too Many Requests: request failed: rate limited", direct),
        ] {
            account.probe_results.insert(responses, ProtocolProbeStatus::Unsupported { reason: reason.into() });
            assert_eq!(account.select_model_protocol(responses, &[chat], "legacy"), expected);
            assert_eq!(account.select_model_protocol(responses, &[], "legacy"), direct);
        }
        account.probe_results.insert(responses, ProtocolProbeStatus::Unsupported { reason: "request failed: timeout".into() });
        account.record_protocol("legacy", responses.id(), ProtocolProbeStatus::Supported, Default::default());
        assert_eq!(account.select_model_protocol(responses, &[chat], "legacy"), direct);
    }

    #[tokio::test]
    async fn smtp_preview_uses_escaped_variables_and_balance_defaults() {
        use super::*;
        use axum::body::{Body, to_bytes};
        use tower::ServiceExt;

        let state = AppState::new_local("preview-test-admin");
        let app = build_app(state);
        let request = |authorized: bool, template_key: &str| {
            let mut builder = Request::builder().method("POST").uri("/admin/settings/preview-email")
                .header("Content-Type", "application/json");
            if authorized {
                builder = builder.header("Authorization", "Bearer preview-test-admin");
            }
            builder.body(Body::from(json!({
                "template_key": template_key, "site_name": "A < B & C", "html_override": ""
            }).to_string())).unwrap()
        };
        assert!(app.clone().oneshot(request(false, "low_balance")).await.unwrap().status().is_client_error());
        for (key, balance, threshold) in [("low_balance", "4.37", "5.00"), ("channel_low_balance", "8.42", "10.00")] {
            let response = app.clone().oneshot(request(true, key)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let preview: Value = serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap()).unwrap();
            let html = preview["html"].as_str().unwrap();
            assert!(html.contains("A &lt; B &amp; C"));
            assert!(html.contains(balance) && html.contains(threshold));
            assert!(!html.contains("{{channel_name}}"));
        }
    }

    #[tokio::test]
    async fn balance_alert_settings_and_card_purchase_link_follow_wallet_state() {
        use super::{AppState, Method, NANO_PER_CNY, Request, StatusCode, Value, build_app, json};
        use axum::body::Body;
        use tower::ServiceExt;

        let state = AppState::new_local("adm-secret");
        let (session, user, _) = state.login_with_password("admin", "refract123456", false).await.unwrap();
        let app = build_app(state.clone());
        let request = |method: Method, path: &str, token: &str, body: Value| {
            Request::builder().method(method).uri(path)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string())).unwrap()
        };
        let profile = app.clone().oneshot(request(Method::GET, "/api/user/profile", &session, Value::Null)).await.unwrap();
        let profile: Value = serde_json::from_slice(&axum::body::to_bytes(profile.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(profile["balance_alert"]["threshold_nano_cny"], 5 * NANO_PER_CNY);
        assert_eq!(profile["balance_alert"]["enabled"], true);

        {
            let mut guard = state.records.write().await;
            guard.tenants.get_mut(&user.id).unwrap().balance_nano_cny = 10 * NANO_PER_CNY;
        }
        let response = app.clone().oneshot(request(Method::POST, &format!("/admin/tenants/{}/adjust-balance", user.id),
            "adm-secret", json!({"delta_nano_cny": -7 * NANO_PER_CNY}))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        {
            let mut guard = state.records.write().await;
            let tenant = guard.tenants.get_mut(&user.id).unwrap();
            assert!(tenant.balance_alert.cycle.pending_since.is_none());
            tenant.adjust_balance(7 * NANO_PER_CNY);
            tenant.adjust_balance(-7 * NANO_PER_CNY);
            let due = tenant.balance_alert.cycle.due(super::Utc::now()).unwrap();
            assert!(tenant.balance_alert.cycle.complete(due, true));
            tenant.adjust_balance(-NANO_PER_CNY);
            assert!(tenant.balance_alert.cycle.pending_since.is_none());
            tenant.adjust_balance(9 * NANO_PER_CNY);
            assert!(tenant.balance_alert.cycle.pending_since.is_none());
            assert!(!tenant.balance_alert.cycle.notified);
            tenant.adjust_balance(-9 * NANO_PER_CNY);
            assert!(tenant.balance_alert.cycle.pending_since.is_some());
        }

        for (url, status) in [("javascript:alert(1)", StatusCode::BAD_REQUEST), ("https://cards.example.com/shop", StatusCode::OK)] {
            let response = app.clone().oneshot(request(Method::PUT, "/admin/settings/general", "adm-secret",
                json!({"payment": {"redeem_purchase_url": url}}))).await.unwrap();
            assert_eq!(response.status(), status);
        }
        let profile = app.clone().oneshot(request(Method::GET, "/api/user/profile", &session, Value::Null)).await.unwrap();
        let profile: Value = serde_json::from_slice(&axum::body::to_bytes(profile.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(profile["payment_info"]["redeem_purchase_url"], "https://cards.example.com/shop");
        assert_eq!(profile["payment_info"]["enabled"], false);

        let threshold = 6 * NANO_PER_CNY;
        for enabled in [false, true] {
            let response = app.clone().oneshot(request(Method::PUT, "/api/user/balance-alert", &session,
                json!({"enabled": enabled, "threshold_nano_cny": threshold}))).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let mut guard = state.records.write().await;
            let tenant = guard.tenants.get_mut(&user.id).unwrap();
            let desired_balance = threshold - NANO_PER_CNY;
            tenant.adjust_balance(-NANO_PER_CNY);
            tenant.adjust_balance(desired_balance - tenant.balance_nano_cny);
            assert_eq!(tenant.balance_alert.cycle.pending_since.is_some(), enabled);
            if enabled {
                tenant.balance_alert.cycle.notified = true;
                tenant.balance_alert.cycle.pending_since = None;
                tenant.adjust_balance(-NANO_PER_CNY);
                assert!(tenant.balance_alert.cycle.pending_since.is_none());
                tenant.adjust_balance(2 * NANO_PER_CNY);
                assert!(!tenant.balance_alert.cycle.notified);
                tenant.adjust_balance(-NANO_PER_CNY);
                assert!(tenant.balance_alert.cycle.pending_since.is_some());
            }
        }
    }

    #[tokio::test]
    async fn balance_compensation_is_idempotent_and_separate_from_recharge() {
        use axum::{body::Body, http::{Request, StatusCode}};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let (tenant, record) = state.records.read().await.tenants.iter()
            .next().map(|(id, record)| (*id, record.clone())).unwrap();
        let before = record.balance_nano_cny;
        let app = super::build_app(state.clone());
        let request = |amount| Request::post(format!("/admin/tenants/{tenant}/adjust-balance"))
            .header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(serde_json::json!({
                "compensation": true, "delta_nano_cny": amount, "reason": "缓存差额补偿",
                "ref_id": "compensation:cache-fixture",
            }).to_string())).unwrap();
        for (amount, expected) in [(12345, StatusCode::OK), (12345, StatusCode::OK), (54321, StatusCode::CONFLICT)] {
            let response = app.clone().oneshot(request(amount)).await.unwrap();
            assert_eq!(response.status(), expected);
        }
        let records = state.records.read().await;
        assert_eq!(records.tenants[&tenant].balance_nano_cny, before + 12345);
        assert_eq!(records.balance_ledger.len(), 1);
        assert_eq!(records.balance_ledger[0].kind, "compensation");
        assert!(records.aff_commissions.is_empty());
    }

    #[tokio::test]
    async fn admin_adjust_balance_and_redeem_update_runtime_tenant_and_usage_balance() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let app = super::build_app(state.clone());

        let tid = {
            let guard = state.records.read().await;
            *guard.tenants.keys().next().unwrap()
        };
        let initial_bal = state.records.read().await.tenants.get(&tid).unwrap().balance_nano_cny;

        {
            let mut records = state.records.write().await;
            records.site_settings.aff_enabled = true;
            records.site_settings.aff_rate_bps = 1000;
            let mut inviter = records.tenants[&tid].clone();
            inviter.id = uuid::Uuid::now_v7();
            inviter.username = "inviter".into();
            inviter.email = None;
            inviter.role = "user".into();
            records.tenants.get_mut(&tid).unwrap().invited_by = Some(inviter.id);
            records.tenants.insert(inviter.id, inviter);
        }
        // 1. Admin recharge +12.5 CNY
        let delta: i64 = 12_500_000_000;
        let adj_req = Request::builder()
            .method("POST")
            .uri(format!("/admin/tenants/{tid}/adjust-balance"))
            .header("Authorization", "Bearer adm-secret")
            .header("Content-Type", "application/json")
            .body(Body::from(format!(r#"{{"delta_nano_cny":{delta},"reason":"test_topup"}}"#)))
            .unwrap();
        let adj_resp = app.clone().oneshot(adj_req).await.unwrap();
        assert_eq!(adj_resp.status(), axum::http::StatusCode::OK);
        let adj_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(adj_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        assert_eq!(adj_val["balance_after_nano_cny"], initial_bal + delta);

        // 2. Verify /v1/usage sees updated balance immediately
        let usage_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/usage")
                    .header(
                        "Authorization",
                        format!("Bearer {}", crate::state::DEFAULT_LOCAL_DEV_KEY),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(usage_resp.status(), axum::http::StatusCode::OK);
        let usage_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(usage_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        let expected_cny = (initial_bal + delta) as f64 / 1_000_000_000.0;
        assert!((usage_val["balance"].as_f64().unwrap() - expected_cny).abs() < 1e-6);

        // 3. Generate & redeem a 5 CNY code
        let gen_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/redeem-codes")
                    .header("Authorization", "Bearer adm-secret")
                    .header("Content-Type", "application/json")
                    .body(Body::from(r#"{"count":1,"amount_nano_cny":5000000000}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gen_resp.status(), axum::http::StatusCode::OK);
        let gen_val: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(gen_resp.into_body(), 16384).await.unwrap(),
        )
        .unwrap();
        let code = gen_val["codes"][0]["code"].as_str().unwrap();

        let redeem_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/user/redeem")
                    .header(
                        "Authorization",
                        console_auth(&state).await,
                    )
                    .header("Content-Type", "application/json")
                    .body(Body::from(format!(r#"{{"code":"{code}"}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(redeem_resp.status(), axum::http::StatusCode::OK);
        let after_redeem = state.records.read().await.tenants.get(&tid).unwrap().balance_nano_cny;
        assert_eq!(after_redeem, initial_bal + delta + 5_000_000_000);
        assert!(state.records.read().await.aff_commissions.is_empty());
    }

    #[tokio::test]
    async fn historical_online_payment_is_labeled_separately_from_manual_credit() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let state = crate::state::AppState::new_local("adm-secret");
        let tenant_id = *state.records.read().await.tenants.keys().next().unwrap();
        for (ref_id, reason) in [
            ("admin:fixture", "管理员充值"), ("pay:fixture", "在线充值 (支付宝官方)"),
            ("compensation:vendor-low-cache", "vendor 低缓存补偿。北京时间 21:05"),
        ] {
            state.records.write().await.balance_ledger.push(crate::state::BalanceLedgerEntry {
                id: uuid::Uuid::now_v7(), tenant_id, delta_nano_cny: 1_000_000_000,
                balance_after_nano_cny: 1_000_000_000, kind: "recharge".into(),
                reason: reason.into(), ref_id: ref_id.into(), created_at: chrono::Utc::now(),
            });
        }
        let user_auth = console_auth(&state).await;
        let app = super::build_app(state);
        for (path, authorization, field) in [
            ("/api/user/profile".to_owned(), user_auth, "billing_records"),
            (
                format!("/admin/tenants/{tenant_id}/detail"),
                "Bearer adm-secret".to_owned(),
                "recharge_records",
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::get(&path)
                        .header("Authorization", authorization)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
            assert!(
                status.is_success(),
                "{path} returned {status}: {}",
                String::from_utf8_lossy(&bytes)
            );
            let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let ledger = record[field].as_array().unwrap();
            let compensation = ledger.iter().find(|e| e["kind"] == "compensation").unwrap();
            assert_eq!(compensation["reason"], "低缓存补偿");
            assert_eq!(compensation["ref_id"], compensation["id"]);
            assert!(!record.to_string().contains("vendor"));
            for (ref_id, expected) in [("admin:fixture", "recharge"), ("pay:fixture", "payment")] {
                let entry = ledger.iter().find(|item| item["ref_id"] == ref_id).unwrap();
                assert_eq!(entry["kind"], expected);
                assert_eq!(entry["delta_nano_cny"], 1_000_000_000);
            }
        }
    }
}
