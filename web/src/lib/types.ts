export type Protocol =
  | 'open_ai_chat'
  | 'open_ai_responses'
  | 'anthropic_messages'
  | 'gemini_gen_ai'
  | 'open_ai_image'
  | 'gemini_image';

export interface SubscriptionCostPeriod {
  starts_at: string;
  ends_at: string;
}

export interface WebToolCosts {
  search: number | null;
  fetch: number | null;
}

export interface AccountCostSettings {
  web_tool_costs?: WebToolCosts;
  effective_web_tool_costs?: WebToolCosts;
  plan: { amount_nano_cny: number; auto_renew: boolean } | null;
  latest: (SubscriptionCostPeriod & {
    amount_nano_cny: number;
    used_nano_cny: number;
    idle_nano_cny: number;
    remaining_nano_cny: number;
    time_prorated: boolean;
    settled: boolean;
    settled_at: string | null;
  }) | null;
  detected_period: SubscriptionCostPeriod | null;
}

export type SaveAccountCostSettings =
  | { mode: 'web_tools'; web_tool_costs: WebToolCosts }
  | { mode: 'multiplier'; cost_multiplier_bps: number; model_cost_multipliers_bps: Record<string, number> }
  | { mode: 'monthly'; amount_nano_cny: number; auto_renew: boolean; new_period?: SubscriptionCostPeriod };

export type GroupCategory =
  | 'open_ai'
  | 'claude'
  | 'gemini'
  | 'deep_seek'
  | { custom: string };

/** One client-facing protocol a model can be called on (from `/v1/models`). */
export interface ProtocolModes {
  stream: boolean | null;
  sync: boolean | null;
}

export interface ModelProtocolSupport {
  modes?: ProtocolModes;
  protocol: Protocol | string;
  endpoint: EndpointKind;
  /** true = the gateway translates this protocol to the channel's protocol. */
  converted: boolean;
  mixed?: boolean;
  upstream_protocol?: string;
  /** `supported` = confirmed by a stored upstream probe, `untested` = config only. */
  probe?: 'supported' | 'untested' | string;
}

export interface FailbackPolicy {
  intervals_secs: number[];
}

export type GroupVisibility = 'public' | 'exclusive';

/** The caller-facing endpoint a model is served on (mirrors refract_ir::EndpointKind). */
export type EndpointKind =
  | 'chat'
  | 'responses'
  | 'messages'
  | 'gemini'
  | 'image'
  | 'embeddings';

/** Short Chinese label per endpoint, for badges. */
export const ENDPOINT_LABELS: Record<EndpointKind, string> = {
  chat: '对话',
  responses: '响应',
  messages: '消息',
  gemini: 'Gemini',
  image: '生图',
  embeddings: '向量',
};

export const ENDPOINT_KINDS: { id: EndpointKind; label: string }[] = [
  { id: 'chat', label: 'Chat' },
  { id: 'responses', label: 'Responses' },
  { id: 'messages', label: 'Messages' },
  { id: 'gemini', label: 'Gemini' },
  { id: 'image', label: 'Image' },
  { id: 'embeddings', label: 'Embeddings' },
];

export interface GroupConfig {
  restrict_models?: boolean;
  id: string;
  slug: string;
  name: string;
  description?: string;
  category: GroupCategory;
  rate_multiplier_bps: number;
  supported_models: string[];
  fallback_protocols: Protocol[];
  failback_policy: FailbackPolicy;
  visibility?: GroupVisibility;
  min_profit_margin_bps?: number;
  model_mapping?: Record<string, string>;
  system_prompt_enabled?: boolean;
  system_prompt?: string;
  enabled?: boolean;
  sort_order?: number;
  web_search_price_per_call_nano?: number | null;
  web_fetch_price_per_call_nano?: number | null;
  web_tool_channels?: { search?: string; fetch?: string; responses?: boolean };
  deepseek_chat_compatibility?: {
    enabled: boolean;
    reference_fingerprints: Record<string, string>;
  };
  model_routing?: Record<string, string[]>;
  fallback_group_id?: string | null;
  /** Per-model endpoint allowlist (`model pattern -> allowed endpoints`). */
  model_endpoints?: Record<string, EndpointKind[]>;
}

export interface TempUnschedulableRule {
  error_code: number;
  keywords: string[];
  duration_minutes: number;
  description: string;
}

export interface ErrorPassthroughRule {
  id: string;
  name: string;
  enabled: boolean;
  priority: number;
  error_codes: number[];
  keywords: string[];
  match_mode: 'any' | 'all';
  platforms: string[];
  passthrough_code: boolean;
  response_code?: number | null;
  passthrough_body: boolean;
  custom_message?: string | null;
  skip_monitoring: boolean;
}

export type AccountRole = 'primary' | 'backup';

export type AccountProxyConfig =
  | { mode: 'direct' }
  | { mode: 'static_proxy'; url: string }
  | { mode: 'clash_node'; proxy_name: string }
  | { mode: 'clash_group'; group_name: string };

export type ProfileKind = 'generic' | 'claude_code' | 'codex_cli' | 'cursor' | 'antigravity';

export type OAuthProvider = 'chat_gpt_codex' | 'claude' | 'gemini' | 'antigravity';

export type AccountCredential =
  | { kind: 'api_key'; key: string; header_style?: string | null }
  | {
      kind: 'oauth';
      provider: OAuthProvider;
      state: {
        access_token: string;
        refresh_token: string;
        expires_at_epoch_secs: number;
        account_id?: string | null;
        token_url: string;
        client_id?: string | null;
        email?: string | null;
        plan_type?: string | null;
        subscription_expires_at?: string | null;
        project_id?: string | null;
        device_os?: string | null;
        device_arch?: string | null;
      };
    };

export interface BalanceProbeConfig {
  url_template: string;
  method: string;
  extra_headers: [string, string][];
  used_path?: string | null;
  limit_path?: string | null;
  remaining_path?: string | null;
  unit_divisor: number;
  template?: string | null;
  interval_secs?: number;
  low_balance_threshold?: number | null;
  follow_upstream_multiplier?: boolean;
}

export type BalanceQuotaPeriod = '5h' | '7d' | 'monthly';

export interface BalanceProbeResult {
  used: number | null;
  limit: number | null;
  remaining: number | null;
  unlimited?: boolean;
  currency?: string;
  window_error?: string;
  account_email?: string | null;
  subscription_period_end?: string | null;
  subscription_expires_at?: string | null;
  windows?: { period: BalanceQuotaPeriod; used: number; limit: number; unit?: 'credits'; starts_at?: string | null; resets_at: string | null }[];
  raw: unknown;
}

export type ProtocolProbeStatus =
  | { status: 'untested' }
  | { status: 'supported' }
  | { status: 'inconclusive'; reason: string }
  | { status: 'unsupported'; reason: string };

export interface ProtocolEndpointConfig {
  base_url: string;
  overrides: Partial<Record<Protocol, string>>;
  enabled_protocols: Protocol[];
  codex_request_compression?: boolean;
  codex_service_tier?: 'priority' | 'ultrafast' | null;
}

export interface CapabilityFlags {
  streaming: boolean;
  thinking: boolean;
  thinking_signature: boolean;
  tool_calling: boolean;
  parallel_tool_calls: boolean;
  strict_tool_schema: boolean;
  vision: boolean;
  document_pdf: boolean;
  prompt_cache_breakpoints: boolean;
  prompt_cache_key: boolean;
  json_schema_output: boolean;
  image_generation: boolean;
}

export interface OAuthQuotaSnapshot {
  window_5h_used_pct?: number | null;
  window_5h_reset_at?: string | null;
  window_7d_used_pct?: number | null;
  window_7d_reset_at?: string | null;
  window_5h_absent?: boolean;
  updated_at?: string | null;
}

export interface ManagedProxyRecord {
  id: string;
  name: string;
  kind: string;
  server: string;
  port: number;
  protocol: string;
  country: string;
  source_subscription_id?: string | null;
  proxy_url?: string | null;
  username?: string | null;
  password?: string | null;
  enabled: boolean;
  latency_ms?: number | null;
  last_ok?: boolean | null;
  last_error?: string | null;
  last_checked_at?: string | null;
  exit_ip?: string | null;
  exit_country?: string | null;
  platform_checks?: Record<string, boolean>;
  gemini_warning?: 'rate_limited' | 'challenge';
}

export interface ClashSubscriptionRecord {
  id: string;
  name: string;
  url?: string | null;
  raw_content?: string | null;
  enabled: boolean;
  node_count: number;
  upload_bytes?: number | null;
  download_bytes?: number | null;
  total_bytes?: number | null;
  expire_at?: string | null;
  updated_at: string;
  last_error?: string | null;
  filter_info_nodes?: boolean;
  include_keywords?: string[];
  exclude_keywords?: string[];
  filtered_out_count?: number;
  remaining_bytes_hint?: number | null;
}

export interface ProxyPoolState {
  configured: boolean;
  proxies: Record<string, unknown>;
  pool_items?: ManagedProxyRecord[];
  clash_subscriptions?: ClashSubscriptionRecord[];
  bound_counts?: Record<string, number>;
  traffic?: Record<string, { today_bytes: number; total_bytes: number; active_connections: number; daily: { date: string; bytes: number }[] }>;
}

export interface FingerprintSettings {
  model: string;
  reference_model: string;
  protocol: Protocol;
  interval_minutes: number;
}

export interface FingerprintReview {
  verdict: 'match' | 'mismatch' | 'inconclusive';
  reason: string;
  valid_samples: number;
  candidates: { model: string; probability?: number | null }[];
  reference_built_at?: string | null;
  reference_version?: string | null;
  tested_at: string;
}

export interface FingerprintMonitor {
  settings: FingerprintSettings;
  next_at: string;
  last?: FingerprintReview | null;
  paused_model?: string | null;
  mismatch_streak: number;
}

export interface FingerprintCatalog {
  models: { id: string; display_name: string; family: string }[];
  built_at: string;
  challenges: { id: string; prompt: string; expected_count: number }[];
}

export interface AccountTransferImpact {
  revision: string;
  groups: {
    id: string;
    name: string;
    bound: boolean;
    pinned_models: string[];
    loses_all_channels: boolean;
    loses_models: string[];
  }[];
  has_monthly_cost: boolean;
  clears_balance_probe: boolean;
  keeps_proxy?: boolean;
}

export interface AccountAdminRecord {
  id: string;
  group_id: string;
  group_ids?: string[];
  name: string;
  note?: string;
  platform?: string;
  account_type?: string;
  extra_meta?: Record<string, string>;
  role: AccountRole;
  priority: number;
  weight: number;
  concurrency_limit?: number | null;
  responses_websocket?: boolean;
  credential_kind: string;
  balance_probe: BalanceProbeConfig | null;
  last_balance: BalanceProbeResult | null;
  probe_results: Partial<Record<Protocol, ProtocolProbeStatus>>;
  protocol_probe_models?: Partial<Record<Protocol, string>>;
  model_protocol_modes?: Record<string, Partial<Record<Protocol, ProtocolModes>>>;
  model_protocol_checks?: Record<string, Partial<Record<Protocol, ProtocolProbeStatus>>>;
  cost_multiplier_bps?: number;
  declared_multiplier_bps?: number | null;
  model_cost_multipliers_bps?: Record<string, number>;
  allowed_models?: string[];
  upstream_models?: string[];
  model_mapping?: Record<string, string>;
  proxy_id?: string | null;
  admin_managed_proxy?: boolean;
  oauth_quota?: OAuthQuotaSnapshot | null;
  enabled?: boolean;
  owner_tenant_id?: string | null;
  member_tenant_ids?: string[];
  fingerprint_monitor?: FingerprintMonitor | null;
  pool_mode?: boolean;
  pool_mode_retry_count?: number;
  pool_mode_retry_status_codes?: number[];
  temp_unschedulable_enabled?: boolean;
  temp_unschedulable_rules?: TempUnschedulableRule[];
  temp_unschedulable_until?: string | null;
  temp_unschedulable_reason?: string | null;
  auth_error?: string | null;
  rate_limit_reset_at?: string | null;
  overload_until?: string | null;
  model_rate_limits?: Record<string, string>;
  auto_pause_5h_threshold?: number | null;
  auto_pause_7d_threshold?: number | null;
  compact_model_mapping?: Record<string, string>;
  intercept_warmup?: boolean;
  blocked_betas?: string[];
  last_balance_checked_at?: string | null;
  last_balance_error?: string | null;
  runtime: {
    endpoint: ProtocolEndpointConfig;
    capabilities: CapabilityFlags;
    proxy: AccountProxyConfig;
    profile: ProfileKind;
  };
}

export interface AccountHealth {
  status: 'healthy' | 'cooldown' | 'probing_failback' | 'auth_expired' | 'disabled';
  failures?: number;
  attempt?: number;
  reason?: string;
  probe_error?: string | null;
  next_probe_at?: string | null;
  until?: string;
}

export interface AccountQuotaWindowStats {
  requests: number;
  total_tokens: number;
  value_nano_cny?: number | null;
}

export interface AntigravityUsageSnapshot {
  checked_at: string;
  groups: {
    name: string;
    buckets: {
      id: string;
      name: string;
      window: '5h' | 'weekly';
      remaining_fraction: number | null;
      reset_time: string | null;
    }[];
  }[];
}

export interface AccountWithHealth {
  responses_chat_fallbacks?: string[];
  exhausted_provider_windows?: (string | null)[];
  monthly_cost?: boolean;
  a6_actual_cost?: boolean;
  account: AccountAdminRecord;
  health: AccountHealth;
  active_concurrency?: number;
  effective_temp_unschedulable?: boolean;
  effective_rate_limited?: boolean;
  effective_overloaded?: boolean;
  temp_unschedulable_until?: string | null;
  temp_unschedulable_reason?: string | null;
  rate_limit_reset_at?: string | null;
  overload_until?: string | null;
  last_balance_checked_at?: string | null;
  last_balance_error?: string | null;
  owner_tenant_id?: string | null;
  owner_username?: string | null;
  oauth_expires_at?: number | null;
  oauth_has_refresh_token?: boolean | null;
  oauth_email?: string | null;
  managed_command_code_balance?: boolean;
  oauth_plan_type?: string | null;
  oauth_subscription_expires_at?: string | null;
  window_5h_stats?: AccountQuotaWindowStats | null;
  balance_window_stats?: Partial<Record<BalanceQuotaPeriod, AccountQuotaWindowStats>> | null;
  window_7d_stats?: AccountQuotaWindowStats | null;
  antigravity_usage?: AntigravityUsageSnapshot | null;
}

export type UserSelfAccount = (AccountWithHealth & { shared?: false }) | {
  shared: true;
  account: Pick<AccountAdminRecord,
    'id' | 'name' | 'platform' | 'enabled' | 'priority' | 'allowed_models' | 'upstream_models' | 'model_mapping'>;
};

export interface AccountWindowStats {
  requests: number;
  ok_requests: number;
  error_requests: number;
  success_rate: number;
  total_tokens: number;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  image_count: number;
  cost_nano_cny: number;
  upstream_cost_nano_cny: number;
  profit_nano_cny: number;
  avg_ttft_ms: number | null;
  avg_duration_ms: number | null;
  avg_tps: number | null;
  cache_hit_rate: number;
}

export interface AccountUsageStats {
  account_id: string;
  account_name: string;
  windows: {
    '24h': AccountWindowStats;
    '7d': AccountWindowStats;
    all: AccountWindowStats;
  };
  top_models: {
    model: string;
    requests: number;
    ok_requests: number;
    tokens: number;
    cost_nano_cny: number;
  }[];
  top_models_by_window?: Record<'24h' | '7d' | 'all', AccountUsageStats['top_models']>;
  recent_errors: {
    id: string;
    created_at: string;
    model: string;
    status_code: number;
    message: string;
  }[];
}

export type SelfAccountStatsRange = '90m' | '24h' | '7d';

export interface SelfAccountUsageStats extends AccountUsageStats {
  windows: AccountUsageStats['windows'] & { '90m': AccountWindowStats };
  buckets: Array<{
    start_at: string;
    end_at: string;
    total: number;
    success: number;
    avg_ttft_ms: number | null;
  }>;
}

export interface TokenPriceCny {
  input_per_m_nano: number;
  cache_read_per_m_nano: number;
  cache_write_5m_per_m_nano: number;
  cache_write_1h_per_m_nano: number;
  output_per_m_nano: number;
  reasoning_per_m_nano?: number | null;
}

export interface ImagePriceCny {
  image_operation?: 'generate' | 'edit';
  strict_resolution?: boolean;
  default_per_image_nano: number;
  tier_overrides: Record<string, number>;
  ref_image_overrides?: Record<string, number>;
  extra_per_ref_image_nano?: number;
}

export type PricingMode =
  | ({ mode: 'per_token' } & TokenPriceCny)
  | ({ mode: 'per_image' } & ImagePriceCny)
  | { mode: 'hybrid'; token: TokenPriceCny; image: ImagePriceCny };

export interface TimeWindowMultiplier {
  weekdays_only?: boolean;
  label: string;
  start_hour: number;
  end_hour: number;
  multiplier_bps: number;
}

export interface ContextLengthTier {
  min_prompt_tokens: number;
  token_price: TokenPriceCny;
}

export interface OriginalPriceDisplay {
  currency: 'cny' | 'usd';
}

export interface ModelPriceRule {
  id?: string;
  model_id: string;
  name?: string;
  enabled: boolean;
  mode: PricingMode;
  original_price_display?: OriginalPriceDisplay | null;
  model_aliases?: string[];
  group_ids?: string[];
  usage_scope?: 'both' | 'user' | 'upstream' | string;
  account_ids?: string[];
  time_windows?: TimeWindowMultiplier[];
  context_tiers?: ContextLengthTier[];
  web_search_price_per_call_nano?: number | null;
  priority_tier_multiplier_bps?: number | null;
  ultrafast_tier_multiplier_bps?: number | null;
  flex_tier_multiplier_bps?: number | null;
}

export interface BalanceLedgerEntry {
  id: string;
  tenant_id: string;
  delta_nano_cny: number;
  balance_after_nano_cny: number;
  kind: string;
  reason: string;
  ref_id: string;
  created_at: string;
}

export interface TenantReserveSummary {
  as_of: string;
  upstream_cost_24h_nano_cny: number;
  upstream_cost_7d_nano_cny: number;
  total_balance_nano_cny: number;
  non_admin_balance_nano_cny: number;
  active_user_balance_7d_nano_cny: number;
  active_users_7d: number;
  pending_a6_requests_7d: number;
  request_log_retention_days: number | null;
}

export interface TenantRecord {
  id: string;
  username: string;
  email?: string | null;
  role?: string;
  balance_nano_cny: number;
  rate_multiplier_bps: number;
  active: boolean;
  created_at: string;
  last_used_at?: string | null;
  allowed_exclusive_groups?: string[];
  restrict_public_groups?: boolean;
  allowed_public_groups?: string[];
  group_multipliers_bps?: Record<string, number>;
  note?: string | null;
  concurrency_limit?: number | null;
  allow_self_accounts?: boolean;
  qq_membership_status?: QqRewardMembership['status'];
  aff_rate_override_bps?: number | null;
  aff_rate_bps?: number;
  key_count?: number;
  spent_nano_cny?: number;
}

export interface AuthUser {
  id: string;
  username: string;
  email?: string | null;
  role: 'admin' | 'user' | string;
  balance_nano_cny: number;
  rate_multiplier_bps: number;
  concurrency_limit?: number | null;
  allow_self_accounts?: boolean;
}

export interface LoginResponse {
  token: string;
  user: AuthUser;
  default_api_key?: string | null;
}

export interface ApiKeyRecord {
  id: string;
  tenant_id: string;
  group_id: string;
  group_slug: string;
  name: string;
  key_prefix: string;
  key_hash: string;
  quota_nano_cny: number | null;
  spent_nano_cny: number;
  concurrency_limit: number | null;
  rpm_limit: number | null;
  active: boolean;
}

export interface RedeemCodeRecord {
  code_prefix: string;
  code_hash: string;
  amount_nano_cny: number;
  used_by_tenant_id: string | null;
  used_by_user?: { name: string; email: string | null } | null;
  used_at: string | null;
  note: string | null;
  created_at?: string | null;
  destroyed_at?: string | null;
  can_copy?: boolean;
}

export interface ChargeLogItem {
  id: string;
  tenant_id?: string;
  api_key_id?: string;
  api_key_name?: string;
  group_id?: string;
  account_id?: string | null;
  model: string;
  ingress_protocol: string;
  upstream_protocol: string;
  execution_path: string;
  status_code: number;
  cost_nano_cny: number;
  cost_cny?: string;
  upstream_cost_nano_cny?: number;
  a6_cost_pending?: boolean;
  failover_compensated?: boolean;
  compensated_cost_nano_cny?: number;
  upstream_cost_cny?: string;
  profit_nano_cny?: number;
  profit_cny?: string;
  group_multiplier_bps: number;
  user_multiplier_bps: number;
  uncached_input_tokens: number;
  cache_read_tokens: number;
  cache_write_5m_tokens: number;
  cache_write_1h_tokens: number;
  output_tokens: number;
  reasoning_tokens: number;
  image_count: number;
  cache_hit_rate: number;
  ttft_ms: number | null;
  total_duration_ms: number;
  tps: number;
  error_kind: string | null;
  created_at?: string;
}

export interface OverviewSeriesPoint {
  label: string;
  requests: number;
  cost_cny: number;
  revenue_cny?: number;
  upstream_cost_cny?: number;
  profit_cny?: number;
  tokens: number;
  avg_ttft_ms: number;
  cache_hit_pct: number;
}

export interface OverviewModelStat {
  model: string;
  requests: number;
  cost_nano_cny: number;
  cost_cny: number;
  revenue_cny?: number;
  upstream_cost_cny?: number;
  profit_cny?: number;
  margin_pct?: number;
  tokens: number;
  avg_ttft_ms: number | null;
}

export interface OverviewProtocolStat {
  protocol: string;
  count: number;
}

export interface OverviewData {
  total_requests: number;
  total_cost_nano_cny: number;
  total_cost_cny: string;
  total_revenue_nano_cny?: number;
  total_revenue_cny?: string;
  total_upstream_cost_nano_cny?: number;
  a6_cost_pending_requests?: number | null;
  total_upstream_cost_cny?: string;
  total_profit_nano_cny?: number;
  total_profit_cny?: string;
  profit_margin_pct?: number;
  total_tokens?: number;
  avg_ttft_ms: number | null;
  avg_cache_hit_rate: number;
  fast_path_count?: number;
  ir_path_count?: number;
  error_count?: number;
  group_count: number;
  account_count: number;
  healthy_primary_count: number;
  backup_count: number;
  probing_failback_accounts: {
    id: string;
    name: string;
    attempt: number;
    reason: string;
  }[];
  tenant_count: number;
  log_retention_days: number;
  series?: OverviewSeriesPoint[];
  by_model?: OverviewModelStat[];
  by_protocol?: OverviewProtocolStat[];
}

export interface PublicCatalogModelIdentity {
  model_id: string;
  vendor: 'openai' | 'anthropic' | 'google' | 'deepseek' | 'refract' | string;
  category: 'chat' | 'image' | 'hybrid' | string;
}

export interface PublicCatalogModel extends PublicCatalogModelIdentity {
  rule: ModelPriceRule;
}

export interface ApiEndpointConfig {
  id: string;
  name: string;
  description: string;
  url: string;
  is_default?: boolean;
}

export interface EmailTemplateConfig {
  subject: string;
  html: string;
}

export interface SmtpSettings {
  host: string;
  port: number;
  username: string;
  password: string;
  from_name: string;
  from_email: string;
  tls_mode: 'implicit_tls' | 'starttls' | 'none' | string;
  verify_email_subject: string;
  verify_email_html_template: string;
  email_templates?: Record<string, EmailTemplateConfig>;
}

export interface PaymentProviderInstance {
  id: string;
  name: string;
  provider_type: 'alipay' | 'epay' | 'wechat' | 'stripe' | 'airwallex' | string;
  enabled: boolean;
  allow_refund: boolean;
  app_id: string;
  private_key: string;
  public_key: string;
  sandbox: boolean;
  weight: number;
  endpoint_url: string;
  merchant_id: string;
  merchant_key: string;
  private_key_set?: boolean;
  merchant_key_set?: boolean;
}

export interface PaymentSettings {
  enabled: boolean;
  alipay_enabled: boolean;
  alipay_app_id: string;
  alipay_private_key: string;
  alipay_public_key: string;
  alipay_notify_url: string;
  alipay_min_amount_cny: number;
  alipay_max_amount_cny: number;
  alipay_sandbox: boolean;
  max_pending_orders: number;
  load_balance_strategy: 'round_robin' | 'weight' | string;
  cancel_rate_limit_enabled: boolean;
  cancel_rate_limit_window_value: number;
  cancel_rate_limit_window_unit: 'minute' | 'hour' | 'day' | string;
  cancel_rate_limit_max_count: number;
  alipay_force_qr: boolean;
  alipay_mobile_f2f_deeplink: boolean;
  enabled_provider_types: string[];
  help_image_data_url: string;
  help_text: string;
  redeem_purchase_url?: string;
  providers: PaymentProviderInstance[];
}

export interface PanelRateLimitSettings {
  enabled: boolean;
  user_rpm: number;
  heavy_rpm: number;
  public_ip_rpm: number;
  exempt_admin: boolean;
}

export interface RectifierSettings {
  enabled: boolean;
  thinking_signature_enabled: boolean;
  thinking_budget_enabled: boolean;
  custom_signature_patterns: string[];
}

export interface RiskControlSettings {
  enabled: boolean;
  cyber_session_block_enabled: boolean;
  cyber_session_block_ttl_secs: number;
  cyber_keywords: string[];
}

export interface UpstreamRateProbeSettings {
  enabled: boolean;
  interval_minutes: number;
  max_auto_multiplier: number;
}

export interface CyberBlockedSession {
  session_key: string;
  api_key_id: string;
  reason: string;
  blocked_at: string;
  expires_at: string;
}

export interface UpstreamProbeAccountResult {
  account_id: string;
  account_name: string;
  status: 'synced' | 'ok' | 'unsupported' | 'failed' | string;
  previous_bps: number;
  synced_bps?: number | null;
  message: string;
}

export interface UpstreamProbeRuntimeStatus {
  last_run_at?: string | null;
  probed_count: number;
  synced_count: number;
  results: UpstreamProbeAccountResult[];
}

export interface RewardSettings {
  enabled: boolean;
  group_id: string | null;
  models: string[];
  starts_on: string | null;
  qualifying_requests: number;
  daily_tokens: number;
  daily_requests: number | null;
  invite_tokens: number;
}

export interface RewardReminderData {
  day: string;
  tokens: number;
  requests: number | null;
}

export interface AdminRewardStats {
  day: string;
  claimed_users: number;
  successful_requests: number;
  used_tokens: number;
  upstream_cost_nano_cny: number;
  pending_a6_requests: number;
}

export interface RewardView {
  settings: RewardSettings;
  qq?: QqRewardMembership | null;
  active: boolean;
  claimed: boolean;
  period: { number: number; starts_on: string; ends_on: string } | null;
  qualified_requests: number;
  daily_remaining: number;
  daily_tokens_total: number | null;
  daily_requests_total: number | null;
  daily_requests_remaining: number | null;
  invite_remaining: number;
  invite_count: number;
  invite_tokens_earned: number;
  invites: { id: string; name: string; tokens: number; granted_at: string }[];
  key_id: string | null;
  key_prefix: string | null;
  raw_key: string | null;
  aff_code: string | null;
  primary_api_url: string;
  group_name: string | null;
  group_status?: GroupRoutingStatus;
}

export interface QqRewardMembership {
  status: 'unbound' | 'joined' | 'left';
  group_number: string;
  join_url: string;
}

export interface QqRewardSettings {
  enabled: boolean;
  app_id: string;
  secret_configured: boolean;
  group_number: string;
  group_openid: string;
  join_url: string;
  welcome_message: string;
  use_gateway: boolean;
  gateway_connected: boolean;
  callback_path: string;
  observed_group_openid?: string | null;
}

export interface BalanceAlertConfig {
  enabled: boolean;
  threshold_nano_cny: number;
}

export interface SiteSettings {
  site_name: string;
  site_title?: string;
  site_subtitle: string;
  site_logo_data_url: string;
  contact_text: string;
  qq_group_join_url?: string;
  status_page_url?: string;
  primary_api_url: string;
  extra_endpoints: ApiEndpointConfig[];
  aff_enabled: boolean;
  aff_rate_bps: number;
  aff_max_per_user_nano_cny: number;
  rewards?: RewardSettings;
  rewards_enabled?: boolean;
  registration_enabled?: boolean;
  email_verify_enabled?: boolean;
  email_whitelist_enabled?: boolean;
  email_allowed_domains?: string[];
  email_alias_dedup_enabled?: boolean;
  default_user_balance_nano_cny?: number;
  default_user_concurrency_limit?: number;
  default_user_rpm_limit?: number;
  smtp?: SmtpSettings;
  smtp_password_set?: boolean;
  payment?: PaymentSettings;
  alipay_private_key_set?: boolean;
  alipay_enabled?: boolean;
  alipay_min_amount_cny?: number;
  alipay_max_amount_cny?: number;
  payment_enabled?: boolean;
  enabled_provider_types?: string[];
  payment_help_text?: string;
  payment_help_image_url?: string;
  panel_rate_limit?: PanelRateLimitSettings;
  rectifier?: RectifierSettings;
  risk_control?: RiskControlSettings;
  upstream_rate_probe?: UpstreamRateProbeSettings;
  channel_balance_alert?: BalanceAlertConfig & { usd_to_cny: number };
  notification_admin_ids?: string[];
  channel_cache_min_hit_pct?: number;
  channel_cache_excluded_user_ids?: string[];
  openai_codex_client_version?: string;
  openai_codex_client_version_synced?: string;
  openai_codex_client_version_effective?: string;
  openai_codex_version_auto_sync_enabled?: boolean;
  openai_codex_version_synced_at?: string | null;
}

export interface CodexVersionSyncResult {
  synced: boolean;
  previous: string;
  version: string;
  effective: string;
  synced_at?: string | null;
}

export interface AnnouncementRecord {
  id: string;
  title: string;
  content_markdown: string;
  status: 'draft' | 'published' | 'archived' | string;
  notify_mode: 'silent' | 'popup' | string;
  starts_at?: string | null;
  ends_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface AffInviteItem {
  id: string;
  inviter_id: string;
  inviter_username?: string;
  inviter_email?: string | null;
  invitee_id: string;
  invitee_username: string;
  invitee_email?: string | null;
  aff_code: string;
  created_at: string;
}

export interface AffCommissionItem {
  id: string;
  inviter_id: string;
  inviter_username?: string;
  invitee_id: string;
  invitee_username: string;
  source_kind: string;
  recharge_nano_cny: number;
  commission_nano_cny: number;
  created_at: string;
}

export interface AffTransferItem {
  id: string;
  tenant_id: string;
  username?: string;
  email?: string | null;
  amount_nano_cny: number;
  balance_after_nano_cny: number;
  created_at: string;
}

export interface UserAffData {
  aff_enabled: boolean;
  aff_rate_bps: number;
  aff_max_per_user_nano_cny: number;
  aff_code: string;
  aff_balance_nano_cny: number;
  aff_total_earned_nano_cny: number;
  invite_count: number;
  invites: AffInviteItem[];
  commissions: AffCommissionItem[];
  transfers: AffTransferItem[];
}

export interface AdminAffOverview {
  invites: AffInviteItem[];
  commissions: AffCommissionItem[];
  transfers: AffTransferItem[];
}

export interface PublicCatalog {
  service: string;
  version: string;
  status: string;
  site?: SiteSettings;
  protocols: { id: string; name: string; endpoint: string }[];
  groups: {
    id?: string;
    slug: string;
    name: string;
    category: GroupCategory;
    visibility?: 'public' | 'exclusive';
    rate_multiplier_bps: number;
    sort_order?: number;
    available_models?: string[];
    /** model id -> protocols it accepts (native or translated). */
    model_protocols?: Record<string, ModelProtocolSupport[]>;
    unpriced_models?: PublicCatalogModelIdentity[];
  }[];
  models: PublicCatalogModel[];
}

export type GroupRoutingStatus = 'enabled' | 'disabled' | 'deleted' | 'unavailable';

export interface UserApiKeyItem {
  id: string;
  created_at?: string | null;
  name: string;
  reward_key?: boolean;
  key_prefix: string;
  raw_key?: string | null;
  group_id: string;
  group_slug: string;
  group_name?: string | null;
  group_status?: GroupRoutingStatus | null;
  routing_mode?: 'fixed_group' | 'auto_best_value' | 'self_only' | 'self_first' | string;
  allowed_models?: string[];
  expires_at?: string | null;
  quota_nano_cny: number | null;
  spent_nano_cny: number;
  spent_cny?: string;
  rpm_limit?: number | null;
  active: boolean;
  self_account_ids?: string[];
}

export interface UserKeyActivity {
  id: string;
  current_concurrency: number;
  today_requests: number;
  month_requests: number;
  today_nano_cny: number;
  month_nano_cny: number;
}

export type ChannelMonitorScope = 'platform' | 'self_accounts';

export interface MonitorHistoricalReference {
  cache_hit_rate?: number;
  success_rate?: number;
  avg_ttft_ms?: number;
}

export interface ChannelMonitorItem {
  id: string;
  name: string;
  platform: string;
  group_id: string;
  group_ids?: string[];
  group_name: string;
  group_names?: string[];
  owner_username?: string | null;
  role: AccountRole;
  enabled: boolean;
  health: string;
  base_url?: string;
  availability_pct: number;
  total_checks: number;
  success_checks: number;
  fail_429: number;
  fail_503: number;
  fail_other: number;
  last_latency_ms: number | null;
  last_checked_at: string | null;
  last_error?: string | null;
  last_ok: boolean | null;
  recent_requests?: number;
  avg_cache_hit_rate?: number;
  avg_ttft_ms?: number | null;
  avg_duration_ms?: number | null;
  total_requests?: number;
  success_rate?: number | null;
  cache_hit_rate?: number | null;
  buckets?: GroupStatusBucket[];
  historical_reference?: MonitorHistoricalReference;
}

export interface UsageDimensionItem {
  model?: string;
  group_id?: string;
  group_name?: string;
  endpoint?: string;
  requests: number;
  tokens: number;
  actual_cost_nano_cny: number;
  standard_cost_nano_cny: number;
}

export interface UsageSeriesPoint {
  label: string;
  start_at?: string;
  requests: number;
  cache_read_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cache_write_tokens: number;
  total_tokens: number;
  actual_cost_cny: number;
}

export interface UsageUserRankItem {
  tenant_id: string;
  username: string;
  email?: string;
  requests: number;
  ok_requests: number;
  tokens: number;
  actual_cost_nano_cny: number;
  standard_cost_nano_cny: number;
  success_rate: number;
}

export interface UsageHeatmapCell {
  key: string;
  date: string;
  start_at?: string;
  end_at?: string;
  hour?: number;
  label: string;
  requests: number;
  tokens: number;
  actual_cost_nano_cny: number;
  actual_cost_cny: number;
}

export interface UsageRecordItem {
  a6_cost_pending?: boolean;
  failover_compensated?: boolean;
  compensated_cost_nano_cny?: number;
  original_price_display?: OriginalPriceDisplay | null;
  id: string;
  created_at: string;
  model: string;
  api_key_name?: string;
  group_id?: string;
  group_name?: string;
  endpoint: string;
  request_type: string;
  ingress_protocol?: string;
  upstream_protocol?: string;
  execution_path?: 'fast_path' | 'ir_path' | string;
  billing_type?: 'token' | 'image' | string;
  aggregated_stream?: boolean;
  request_mode?: 'stream' | 'sync' | 'compact' | 'image' | string;
  reasoning_effort?: string | null;
  status_code: number;
  error_kind: string | null;
  error_category?: string | null;
  error_source?: 'upstream' | 'request' | 'configuration' | 'gateway' | null;
  affects_channel_availability?: boolean | null;
  user_error_message?: string | null;
  user_error_original?: {
    http_status: number;
    kind: string | null;
    message: string;
    upstream_code: string | null;
    upstream_type: string | null;
  } | null;
  upstream_status_code?: number | null;
  upstream_error_message?: string | null;
  upstream_error_detail?: string | null;
  uncached_input_tokens: number;
  cache_read_tokens: number;
  cache_write_5m_tokens: number;
  cache_write_1h_tokens: number;
  output_tokens: number;
  reasoning_tokens: number;
  image_count: number;
  cache_hit_rate: number;
  ttft_ms: number | null;
  total_duration_ms: number;
  tps: number;
  cost_nano_cny: number;
  reward_tokens?: number;
  reward_discount_nano_cny?: number;
  base_cost_nano_cny: number;
  input_cost_nano_cny: number;
  cache_read_cost_nano_cny: number;
  cache_write_cost_nano_cny: number;
  output_cost_nano_cny: number;
  input_unit_price_per_m_nano_cny?: number | null;
  output_unit_price_per_m_nano_cny?: number | null;
  input_original_unit_price_per_m_nano_cny?: number | null;
  output_original_unit_price_per_m_nano_cny?: number | null;
  image_cost_nano_cny: number;
  web_search_calls?: number;
  web_search_cost_nano_cny?: number;
  web_fetch_calls?: number;
  web_fetch_cost_nano_cny?: number;
  service_tier?: string | null;
  billing_service_tier?: string | null;
  service_tier_multiplier_bps?: number;
  is_self_account?: boolean;
  client_ip?: string | null;
  group_multiplier_bps: number;
  user_multiplier_bps: number;
  tenant_id?: string;
  username?: string;
  email?: string;
  account_id?: string | null;
  account_name?: string | null;
  upstream_cost_nano_cny?: number;
  profit_nano_cny?: number;
}

export interface PaymentOrderRecord {
  wechat_collection?: { requested_nano_cny: number; fixed_qr: boolean };
  id: string;
  out_trade_no: string;
  trade_no?: string | null;
  tenant_id: string;
  username: string;
  email?: string | null;
  provider_id: string;
  provider_name: string;
  provider_type: string;
  amount_nano_cny: number;
  amount_cny: string;
  status: 'pending' | 'paid' | 'cancelled' | 'expired' | 'refunding' | 'refunded' | 'refund_failed' | string;
  qr_code?: string | null;
  pay_url?: string | null;
  notify_url: string;
  refund_amount_nano_cny: number;
  refund_reason?: string | null;
  refunded_at?: string | null;
  force_refund: boolean;
  refund_error?: string | null;
  created_at: string;
  paid_at?: string | null;
  expires_at: string;
}

export interface WechatPaymentSettings {
  enabled: boolean;
  account_id: string;
  generic_qr: string;
  fixed_qrs: Record<string, string>;
  timeout_minutes: number;
  offline_alert_enabled: boolean;
}

export interface WechatPaymentStatus {
  installed: boolean;
  available: boolean;
  version: string;
  accounts: { id: string; alias?: string | null; online: boolean }[];
  unmatched: { id: string; cents: number; at: string }[];
  settings: WechatPaymentSettings;
}

export interface AdminPaymentOrderItem {
  order: PaymentOrderRecord;
  allow_refund: boolean;
  current_balance_nano_cny: number;
  current_balance_cny: string;
}

export interface UsageReportData {
  summary: {
    total_requests: number;
    error_requests?: number;
    detail_count: number;
    error_count: number;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
    cache_read_tokens: number;
    cache_write_tokens: number;
    actual_cost_nano_cny: number;
    standard_cost_nano_cny: number;
    avg_duration_ms: number | null;
    avg_ttft_ms: number | null;
    avg_cache_hit_rate: number;
  };
  by_model: UsageDimensionItem[];
  by_group: UsageDimensionItem[];
  by_endpoint?: UsageDimensionItem[];
  by_user?: UsageUserRankItem[];
  heatmap?: UsageHeatmapCell[];
  heatmap_ticks?: string[];
  heatmap_tick_times?: string[];
  heatmap_granularity?: 'hour' | 'day';
  filter_options?: {
    models: string[];
    groups: { id: string; name: string }[];
  };
  series: UsageSeriesPoint[];
}

export interface UserGroupOption {
  id: string;
  slug: string;
  name: string;
  description?: string;
  category?: GroupCategory;
  visibility?: GroupVisibility;
  rate_multiplier_bps: number;
  user_multiplier_bps?: number;
  effective_multiplier_bps?: number;
  sort_order?: number;
  recent_requests_24h?: number;
  cache_hit_rate_sample?: { hit_rate: number; requests: number; sampled_at: string } | null;
  success_rate_24h?: number | null;
  account_count?: number;
  healthy_account_count?: number;
  available_models?: string[];
}

export interface GroupStatusBucket {
  start_at: string;
  end_at: string;
  total: number;
  success: number;
  error: number;
  success_rate: number | null;
  cache_hit_rate: number | null;
  avg_ttft_ms: number | null;
}

export interface GroupStatusItem {
  id: string;
  slug: string;
  name: string;
  description: string;
  category: GroupCategory;
  sort_order: number;
  visibility: GroupVisibility;
  rate_multiplier_bps: number;
  user_multiplier_bps: number;
  effective_multiplier_bps: number;
  account_count: number;
  healthy_account_count: number;
  total_requests: number;
  success_count: number;
  success_rate: number | null;
  cache_hit_rate: number | null;
  avg_ttft_ms: number | null;
  sample_sufficient: boolean;
  buckets: GroupStatusBucket[];
  historical_reference?: MonitorHistoricalReference;
}

export interface GroupStatusMonitorResponse {
  range: '90m' | '24h' | '7d' | '30d' | string;
  items: GroupStatusItem[];
}

export interface AccountTestResult {
  ok: boolean;
  mode: string;
  used_protocol?: string;
  fallback_note?: string | null;
  status_code?: number;
  latency_ms: number;
  model?: string;
  endpoint?: string;
  output_text?: string | null;
  image_data_url?: string | null;
  error?: string | null;
  protocol_results?: Partial<Record<Protocol, ProtocolProbeStatus>>;
  responses_via_chat?: boolean;
}

export interface UserAnalyticsData {
  summary: {
    total_requests: number;
    total_cost_nano_cny: number;
    total_cost_cny: string;
    total_tokens: number;
    avg_ttft_ms: number | null;
    avg_cache_hit_rate: number;
    fast_path_count: number;
    ir_path_count: number;
    error_count: number;
  };
  series: OverviewSeriesPoint[];
  by_model: OverviewModelStat[];
  by_protocol: OverviewProtocolStat[];
}

export interface SettingsData {
  notification_admins?: { id: string; username: string; email: string }[];
  channel_cache_users?: Pick<TenantRecord, 'id' | 'username' | 'email'>[];
  node_name?: string | null;
  log_retention_days: number;
  has_pg: boolean;
  has_redis: boolean;
  pg_connected?: boolean;
  redis_connected?: boolean;
  storage_mode?: string;
  version?: string;
  repo_url?: string;
  has_mihomo: boolean;
  site?: SiteSettings;
  upstream_probe_status?: UpstreamProbeRuntimeStatus;
}

export interface VersionCheckResult {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  repo_url: string;
  release_url: string;
  release_notes?: string | null;
  published_at?: string | null;
  checked_at: string;
  check_error?: string | null;
}

export interface UserBillingRecord extends Omit<BalanceLedgerEntry, 'tenant_id'> {
  delta_cny: string;
  balance_after_cny: string;
}

export interface UserPaymentInfo {
  enabled: boolean;
  enabled_provider_types: string[];
  min_amount_cny: number;
  max_amount_cny: number;
  alipay_force_qr?: boolean;
  help_text?: string;
  help_image_data_url?: string;
  redeem_purchase_url?: string;
  active_providers?: {
    available?: boolean;
    id: string;
    name: string;
    provider_type: string;
    sandbox?: boolean;
  }[];
}

export interface UserProfileData {
  tenant_id: string;
  group_id: string;
  group_slug: string;
  balance_nano_cny: number;
  balance_cny: string;
  group_multiplier_bps: number;
  user_multiplier_bps: number;
  spent_nano_cny: number;
  spent_cny: string;
  concurrency_limit?: number;
  rpm_limit?: number;
  billing_records?: UserBillingRecord[];
  payment_orders?: PaymentOrderRecord[];
  allow_self_accounts?: boolean;
  payment_info?: UserPaymentInfo;
  balance_alert?: BalanceAlertConfig & { available: boolean };
}

export interface SandboxResult {
  status: number;
  executionPath: string;
  latencyMs: number;
  bodyText: string;
}

export interface StudioJobRefImage {
  name: string;
  src: string;
}

export interface StudioJobRecord {
  id: string;
  tenant_id: string;
  status: 'pending' | 'completed' | 'failed';
  model: string;
  prompt: string;
  revised_prompt?: string | null;
  size: string;
  quality: string;
  n: number;
  complexity?: string | null;
  output_format?: string | null;
  background?: string | null;
  moderation?: string | null;
  aspect_ratio?: string | null;
  resolution?: string | null;
  thinking_level?: string | null;
  source: 'studio' | 'agent' | string;
  key_name: string;
  reference_images: StudioJobRefImage[];
  images: string[];
  error?: string | null;
  latency_ms: number;
  elapsed_ms?: number;
  created_at: string;
  completed_at?: string | null;
}
