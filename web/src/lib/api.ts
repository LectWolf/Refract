import { saveOfflineSiteInfo } from './publicSite';
import type {
  AccountAdminRecord,
  AntigravityUsageSnapshot,
  AccountCostSettings,
  AccountProxyConfig,
  AccountTestResult,
  AccountUsageStats,
  AccountWithHealth,
  AccountTransferImpact,
  FingerprintCatalog,
  FingerprintMonitor,
  FingerprintReview,
  FingerprintSettings,
  UserSelfAccount,
  AdminAffOverview,
  AdminPaymentOrderItem,
  AnnouncementRecord,
  ApiEndpointConfig,
  ApiKeyRecord,
  AuthUser,
  BalanceProbeConfig,
  BalanceProbeResult,
  ChannelMonitorItem,
  ChannelMonitorScope,
  ChargeLogItem,
  ClashSubscriptionRecord,
  CyberBlockedSession,
  ErrorPassthroughRule,
  GroupConfig,
  GroupStatusMonitorResponse,
  LoginResponse,
  ManagedProxyRecord,
  ModelPriceRule,
  OriginalPriceDisplay,
  OverviewData,
  PanelRateLimitSettings,
  PaymentOrderRecord,
  PaymentSettings,
  Protocol,
  ProtocolProbeStatus,
  ProxyPoolState,
  PublicCatalog,
  RectifierSettings,
  RedeemCodeRecord,
  RiskControlSettings,
  SaveAccountCostSettings,
  SelfAccountStatsRange,
  SelfAccountUsageStats,
  SettingsData,
  SiteSettings,
  RewardView,
  QqRewardSettings,
  RewardReminderData,
  AdminRewardStats,
  SmtpSettings,
  StudioJobRecord,
  StudioJobRefImage,
  TenantRecord,
  TenantReserveSummary,
  UpstreamProbeRuntimeStatus,
  UpstreamRateProbeSettings,
  UsageRecordItem,
  UsageReportData,
  UserAffData,
  UserAnalyticsData,
  UserApiKeyItem,
  UserKeyActivity,
  UserGroupOption,
  UserProfileData,
} from './types';

const PENDING_AFF_KEY = 'refract_pending_aff';

export function getPendingAffCode(): string {
  if (typeof window === 'undefined') return '';
  try {
    const ls = localStorage.getItem(PENDING_AFF_KEY) || '';
    if (ls.trim()) return ls.trim().toUpperCase();
    const match = document.cookie
      .split(';')
      .map((c) => c.trim())
      .find((c) => c.startsWith(`${PENDING_AFF_KEY}=`));
    if (match) return decodeURIComponent(match.slice(PENDING_AFF_KEY.length + 1)).trim().toUpperCase();
  } catch {
    // ignore storage errors
  }
  return '';
}

export function setPendingAffCode(code: string): void {
  const clean = code.trim().toUpperCase();
  if (!clean || typeof window === 'undefined') return;
  try {
    localStorage.setItem(PENDING_AFF_KEY, clean);
    document.cookie = `${PENDING_AFF_KEY}=${encodeURIComponent(clean)}; Max-Age=${30 * 86400}; Path=/; SameSite=Lax`;
  } catch {
    // ignore storage errors
  }
}

export function clearPendingAffCode(): void {
  if (typeof window === 'undefined') return;
  try {
    localStorage.removeItem(PENDING_AFF_KEY);
    document.cookie = `${PENDING_AFF_KEY}=; Max-Age=0; Path=/; SameSite=Lax`;
  } catch {
    // ignore storage errors
  }
}

const SESSION_TOKEN_KEY = 'refract_session_token';
const ADMIN_TOKEN_KEY = 'refract_admin_token';
const USER_KEY_STORAGE = 'refract_user_key';
const STUDIO_KEY_STORAGE = 'refract_studio_key';

const SESSION_COOKIE_MAX_AGE = 180 * 86400; // 180 days persistent session

function readSessionCookie(): string {
  if (typeof document === 'undefined') return '';
  const match = document.cookie
    .split(';')
    .map((c) => c.trim())
    .find((c) => c.startsWith(`${SESSION_TOKEN_KEY}=`));
  if (!match) return '';
  try {
    return decodeURIComponent(match.slice(SESSION_TOKEN_KEY.length + 1));
  } catch {
    return '';
  }
}

export function getSessionToken(): string {
  const stored = localStorage.getItem(SESSION_TOKEN_KEY) || '';
  if (stored) return stored;
  const fromCookie = readSessionCookie();
  if (fromCookie) {
    localStorage.setItem(SESSION_TOKEN_KEY, fromCookie);
    return fromCookie;
  }
  return '';
}

export function setSessionToken(token: string): void {
  if (token) {
    localStorage.setItem(SESSION_TOKEN_KEY, token);
    if (typeof document !== 'undefined') {
      document.cookie = `${SESSION_TOKEN_KEY}=${encodeURIComponent(token)}; Path=/; Max-Age=${SESSION_COOKIE_MAX_AGE}; SameSite=Lax`;
    }
  } else {
    localStorage.removeItem(SESSION_TOKEN_KEY);
    if (typeof document !== 'undefined') {
      document.cookie = `${SESSION_TOKEN_KEY}=; Path=/; Max-Age=0; SameSite=Lax`;
    }
  }
}

export function getAdminToken(): string {
  return getSessionToken() || localStorage.getItem(ADMIN_TOKEN_KEY) || '';
}

export function setAdminToken(token: string): void {
  localStorage.setItem(ADMIN_TOKEN_KEY, token.trim());
}

export function getUserApiKey(): string {
  return localStorage.getItem(USER_KEY_STORAGE) || '';
}

export function setUserApiKey(key: string): void {
  const clean = key.trim();
  if (clean) {
    localStorage.setItem(USER_KEY_STORAGE, clean);
  } else {
    localStorage.removeItem(USER_KEY_STORAGE);
  }
}

export function getStudioApiKey(): string {
  return localStorage.getItem(STUDIO_KEY_STORAGE) || '';
}

export function setStudioApiKey(key: string): void {
  const clean = key.trim();
  if (clean) {
    localStorage.setItem(STUDIO_KEY_STORAGE, clean);
  } else {
    localStorage.removeItem(STUDIO_KEY_STORAGE);
  }
}

export class ApiError extends Error {
  status: number;
  constructor(message: string, status: number) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }
}

export function normalizeErrorMessage(raw: string, status?: number): string {
  const lower = raw.toLowerCase();
  if (lower.includes('invalid admin token') || lower.includes('invalid or expired session')) {
    return '登录状态已失效，请重新登录';
  }
  if (lower.includes('missing session token') || lower.includes('missing credentials')) {
    return '请先登录账号';
  }
  if (lower.includes('missing api key')) {
    return '缺少 API 密钥';
  }
  if (lower.includes('invalid api key')) {
    return '无效的 API 密钥';
  }
  if ((status === undefined || status === 0) && (
    lower.includes('failed to fetch') || lower.includes('networkerror')
    || lower === 'network error' || lower === 'load failed'
  )) {
    return '暂时无法连接站点，请检查网络连接后重试';
  }
  if (lower.includes('tenant not found') || lower.includes('user not found')) {
    return '未找到该用户账号';
  }
  if (lower.includes('account not found')) {
    return '未找到该上游账户';
  }
  if (lower.includes('redeem code not found')) {
    return '兑换码不存在，请核对后重试';
  }
  if (lower.includes('redeem code already used')) {
    return '该兑换码已被核销使用';
  }
  if (status === 401 && /^http 401/i.test(raw)) {
    return '身份认证失败，请重新登录';
  }
  return raw;
}

async function apiFetch<T>(
  path: string,
  options: RequestInit = {},
  authMode: 'admin' | 'user' | 'none' = 'admin',
  readSuccess?: (response: Response) => Promise<T>,
): Promise<T> {
  const headers = new Headers(options.headers);
  if (options.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  if (authMode === 'admin') {
    const tok = getAdminToken();
    if (tok) headers.set('Authorization', `Bearer ${tok}`);
  } else if (authMode === 'user') {
    const tok = getSessionToken() || getUserApiKey();
    if (tok) headers.set('Authorization', `Bearer ${tok}`);
  }

  let res: Response;
  try {
    res = await fetch(path, { ...options, headers });
  } catch (e) {
    throw new ApiError(normalizeErrorMessage(e instanceof Error ? e.message : String(e), 0), 0);
  }
  if (res.ok && readSuccess) return readSuccess(res);
  const text = await res.text();
  let json: Record<string, unknown> | null = null;
  if (text) {
    try {
      json = JSON.parse(text) as Record<string, unknown>;
    } catch {
      json = null;
    }
  }
  if (!res.ok) {
    const errObj = json?.error as { message?: string } | undefined;
    const rawMsg = errObj?.message || `请求失败 (${res.status})`;
    throw new ApiError(normalizeErrorMessage(rawMsg, res.status), res.status);
  }
  return (json ?? {}) as T;
}

export async function loginWithPassword(
  identifier: string,
  password: string,
  rememberMe = true,
): Promise<LoginResponse> {
  const res = await apiFetch<LoginResponse>(
    '/api/auth/login',
    {
      method: 'POST',
      body: JSON.stringify({ identifier, password, remember_me: rememberMe }),
    },
    'none',
  );
  setSessionToken(res.token);
  if (res.default_api_key) {
    setUserApiKey(res.default_api_key);
  }
  return res;
}

export async function registerUser(
  username: string,
  email: string,
  password: string,
  affCode?: string,
  emailCode?: string,
): Promise<LoginResponse> {
  const res = await apiFetch<LoginResponse>(
    '/api/auth/register',
    {
      method: 'POST',
      body: JSON.stringify({
        username,
        email: email.trim() || undefined,
        password,
        aff_code: affCode?.trim() || undefined,
        email_code: emailCode?.trim() || undefined,
      }),
    },
    'none',
  );
  setSessionToken(res.token);
  if (res.default_api_key) {
    setUserApiKey(res.default_api_key);
  }
  return res;
}

export async function sendEmailVerifyCode(
  email: string,
): Promise<{ ok: boolean; cooldown_seconds: number }> {
  return apiFetch(
    '/api/auth/send-verify-code',
    {
      method: 'POST',
      body: JSON.stringify({ email: email.trim() }),
    },
    'none',
  );
}

export async function sendForgotPasswordCode(
  email: string,
): Promise<{ ok: boolean; cooldown_seconds: number }> {
  return apiFetch(
    '/api/auth/forgot-password/send-code',
    {
      method: 'POST',
      body: JSON.stringify({ email: email.trim() }),
    },
    'none',
  );
}

export async function resetForgotPassword(payload: {
  email: string;
  email_code: string;
  new_password: string;
}): Promise<{ ok: boolean }> {
  return apiFetch(
    '/api/auth/forgot-password/reset',
    {
      method: 'POST',
      body: JSON.stringify({
        email: payload.email.trim(),
        email_code: payload.email_code.trim(),
        new_password: payload.new_password,
      }),
    },
    'none',
  );
}

let catalogRequest: Promise<PublicCatalog> | undefined;
let catalogSnapshot: { value: PublicCatalog; loadedAt: number } | undefined;

export function getUserModelCatalog(signal: AbortSignal): Promise<PublicCatalog> {
  return apiFetch('/api/user/catalog', { cache: 'no-store', signal });
}

export function getPublicCatalog(force = false): Promise<PublicCatalog> {
  if (catalogRequest && !force) return catalogRequest;
  if (!force && catalogSnapshot && Date.now() - catalogSnapshot.loadedAt < 30_000) {
    return Promise.resolve(catalogSnapshot.value);
  }
  const request = apiFetch<PublicCatalog>('/api/public/catalog', { cache: 'no-cache' }, 'none')
    .then((value) => {
      if (catalogRequest === request) {
        catalogSnapshot = { value, loadedAt: Date.now() };
        if (value.site) saveOfflineSiteInfo(value.site);
      }
      return value;
    })
    .finally(() => {
      if (catalogRequest === request) catalogRequest = undefined;
    });
  catalogRequest = request;
  return request;
}

export interface ModelTokenEstimate {
  million_tokens_per_yuan: number;
  requests: number;
}

export type GroupModelTokenEstimates = Record<string, Record<string, ModelTokenEstimate>>;

export function getModelTokenEstimates(signal: AbortSignal) {
  return apiFetch<{ items: GroupModelTokenEstimates }>('/api/public/model-token-estimates', { signal }, 'none');
}

export interface PerformanceMetric {
  value: number;
  samples: number;
  window: '24h' | '7d';
}

export interface ModelPerformance {
  success: PerformanceMetric | null;
  cache: PerformanceMetric | null;
  latency: (PerformanceMetric & { kind: 'first_token' | 'image' | 'embedding' }) | null;
}

export interface MarketplacePerformance {
  sampled_at: string;
  cache_threshold: number;
  group: ModelPerformance;
  models: Record<string, ModelPerformance>;
  trend: { requests: number; successes: number }[];
}

export function getMarketplacePerformance(groupId: string, signal: AbortSignal) {
  return apiFetch<MarketplacePerformance>(
    `/api/public/model-performance/${encodeURIComponent(groupId)}`, { signal }, 'none',
  );
}

export async function listUserKeys(): Promise<{
  items: UserApiKeyItem[];
  groups: UserGroupOption[];
  pricing_rules?: ModelPriceRule[];
  allow_self_accounts?: boolean;
  site?: {
    primary_api_url?: string;
    extra_endpoints?: ApiEndpointConfig[];
  };
}> {
  return apiFetch('/api/user/keys', {}, 'user');
}

export function getUserRewards(signal?: AbortSignal): Promise<RewardView> {
  return apiFetch('/api/user/rewards', { signal, cache: 'no-store' }, 'user');
}

export function getRewardReminder(signal: AbortSignal): Promise<RewardReminderData | null> {
  return apiFetch('/api/user/rewards/reminder', { signal, cache: 'no-store' }, 'user', async (response) => {
    const reminder: Partial<RewardReminderData> | null = await response.json();
    if (!reminder) return null;

    const { day, tokens, requests = null } = reminder;
    if (typeof day !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
    if (typeof tokens !== 'number' || !Number.isSafeInteger(tokens) || tokens <= 0) return null;
    if (requests !== null && (!Number.isSafeInteger(requests) || requests <= 0)) return null;
    return { day, tokens, requests };
  });
}

export function getAdminRewardStats(signal: AbortSignal): Promise<AdminRewardStats> {
  return apiFetch('/admin/rewards/stats', { signal, cache: 'no-store' });
}

export function claimUserReward(): Promise<RewardView> {
  return apiFetch('/api/user/rewards/claim', { method: 'POST' }, 'user');
}

export function getQqRewardSettings(signal?: AbortSignal): Promise<QqRewardSettings> {
  return apiFetch('/admin/rewards/qq', { signal, cache: 'no-store' });
}

export function saveQqRewardSettings(settings: Pick<QqRewardSettings, 'enabled' | 'app_id' | 'group_number' | 'group_openid' | 'join_url' | 'welcome_message' | 'use_gateway'> & { app_secret: string }): Promise<QqRewardSettings> {
  return apiFetch('/admin/rewards/qq', {
    method: 'PUT', body: JSON.stringify(settings),
  });
}

export function issueQqRewardCode(): Promise<{ code: string; expires_at: number }> {
  return apiFetch('/api/user/rewards/qq/code', { method: 'POST', cache: 'no-store' }, 'user');
}

export function verifyQqRewardMembership(signal?: AbortSignal): Promise<import('./types').QqRewardMembership | null> {
  return apiFetch('/api/user/rewards/qq/verify', { method: 'POST', cache: 'no-store', signal }, 'user');
}

export async function listUserKeyActivity(concurrencyOnly = false): Promise<UserKeyActivity[]> {
  const response = await apiFetch<{ items: UserKeyActivity[] }>(`/api/user/keys/activity${concurrencyOnly ? '?concurrency_only=1' : ''}`, {}, 'user');
  return response.items;
}

export async function createUserKey(payload: {
  name: string;
  group_slug?: string;
  routing_mode?: 'fixed_group' | 'auto_best_value' | 'self_only' | 'self_first';
  quota_nano_cny?: number | null;
  rpm_limit?: number | null;
  allowed_models?: string[];
  expires_in_days?: number | null;
  expires_at?: string;
  self_account_ids?: string[];
}): Promise<{ raw_key: string; record: UserApiKeyItem }> {
  return apiFetch(
    '/api/user/keys',
    {
      method: 'POST',
      body: JSON.stringify(payload),
    },
    'user',
  );
}

export async function updateUserKey(
  id: string,
  payload: {
    name?: string;
    group_slug?: string;
    routing_mode?: 'fixed_group' | 'auto_best_value' | 'self_only' | 'self_first';
    quota_nano_cny?: number | null;
    clear_quota?: boolean;
    rpm_limit?: number | null;
    clear_rpm?: boolean;
    allowed_models?: string[];
    expires_in_days?: number | null;
    expires_at?: string;
    reset_quota_usage?: boolean;
    clear_expiry?: boolean;
    active?: boolean;
    self_account_ids?: string[];
  },
): Promise<UserApiKeyItem> {
  return apiFetch(
    `/api/user/keys/${encodeURIComponent(id)}`,
    {
      method: 'PUT',
      body: JSON.stringify(payload),
    },
    'user',
  );
}

export async function deleteUserKey(id: string): Promise<{ deleted: string }> {
  return apiFetch(`/api/user/keys/${encodeURIComponent(id)}`, { method: 'DELETE' }, 'user');
}

export async function restoreUserKey(id: string): Promise<UserApiKeyItem> {
  return apiFetch(`/api/user/keys/${encodeURIComponent(id)}/restore`, { method: 'POST' }, 'user');
}

export async function toggleUserKey(id: string): Promise<{ id: string; active: boolean }> {
  return apiFetch(`/api/user/keys/${encodeURIComponent(id)}/toggle`, { method: 'POST' }, 'user');
}

export async function getUserAnalytics(): Promise<UserAnalyticsData> {
  return apiFetch('/api/user/analytics', {}, 'user');
}

export interface UsageReportParams {
  start?: string;
  end?: string;
  timezone_offset_minutes?: number;
  granularity?: 'hour' | 'day';
  scope?: 'self' | 'all';
  user_q?: string;
  api_key_q?: string;
  model?: string;
  group_id?: string;
  account_q?: string;
  status?: 'all' | 'ok' | 'err';
  request_type?: 'all' | 'chat' | 'image';
  protocol?: string;
  billing_type?: 'all' | 'token' | 'image';
  execution_path?: 'all' | 'fast_path' | 'ir_path';
}

type UsageQueryView =
  | { view: 'summary' }
  | { view: 'details' | 'errors'; page: number; page_size: number };

function fetchUsage<T>(params: UsageReportParams, view: UsageQueryView, signal?: AbortSignal): Promise<T> {
  const sp = new URLSearchParams();
  sp.set('view', view.view);
  if ('page' in view) {
    sp.set('page', String(view.page));
    sp.set('page_size', String(view.page_size));
  }
  if (params.start) sp.set('start', params.start);
  if (params.end) sp.set('end', params.end);
  if (params.granularity) sp.set('granularity', params.granularity);
  sp.set('timezone_offset_minutes', String(params.timezone_offset_minutes ?? -new Date(params.start ?? Date.now()).getTimezoneOffset()));
  if (params.scope) sp.set('scope', params.scope);
  if (params.user_q) sp.set('user_q', params.user_q);
  if (params.api_key_q) sp.set('api_key_q', params.api_key_q);
  if (params.model && params.model !== 'all') sp.set('model', params.model);
  if (params.group_id && params.group_id !== 'all') sp.set('group_id', params.group_id);
  if (params.account_q) sp.set('account_q', params.account_q);
  if (params.status && params.status !== 'all') sp.set('status', params.status);
  if (params.request_type && params.request_type !== 'all') {
    sp.set('request_type', params.request_type);
  }
  if (params.protocol && params.protocol !== 'all') sp.set('protocol', params.protocol);
  if (params.billing_type && params.billing_type !== 'all') {
    sp.set('billing_type', params.billing_type);
  }
  if (params.execution_path && params.execution_path !== 'all') {
    sp.set('execution_path', params.execution_path);
  }
  const qs = sp.toString();
  return apiFetch(`/api/user/usage${qs ? `?${qs}` : ''}`, { signal }, 'user');
}

export function getUsageReport(params: UsageReportParams, signal?: AbortSignal) {
  return fetchUsage<UsageReportData>(params, { view: 'summary' }, signal);
}

export function getUsagePage(
  params: UsageReportParams,
  view: 'details' | 'errors',
  page: number,
  pageSize: number,
  signal?: AbortSignal,
) {
  return fetchUsage<{ items: UsageRecordItem[] }>(params, { view, page, page_size: pageSize }, signal);
}
export async function getV1Models(apiKey?: string): Promise<{
  object: string;
  data: { id: string; object: string; created: number; owned_by: string }[];
}> {
  const token = apiKey?.trim() || getUserApiKey();
  const res = await fetch('/v1/models', {
    headers: { Authorization: `Bearer ${token}` },
  });
  const text = await res.text();
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${text}`);
  }
  return JSON.parse(text);
}

export async function getAuthMe(): Promise<{ user: AuthUser; renewed_token?: string | null }> {
  const session = getSessionToken();
  const res = await apiFetch<{ user: AuthUser; renewed_token?: string | null }>(
    '/api/auth/me',
    {},
    'user',
  );
  if (res.renewed_token && getSessionToken() === session) {
    setSessionToken(res.renewed_token);
  }
  return res;
}

export async function logoutSession(): Promise<void> {
  try {
    await apiFetch('/api/auth/logout', { method: 'POST' }, 'user');
  } finally {
    setSessionToken('');
  }
}

export async function getHealth(): Promise<{ status: string; service: string }> {
  return apiFetch('/healthz', {}, 'none');
}

export async function getOverview(range?: '24h' | '7d' | '30d', signal?: AbortSignal): Promise<OverviewData> {
  return apiFetch(range ? `/admin/overview?range=${range}` : '/admin/overview', { signal });
}

export function listSubscriptionCosts<T>(): Promise<T> {
  return apiFetch('/admin/subscription-costs');
}

export function saveSubscriptionCost(payload: object): Promise<unknown> {
  return apiFetch('/admin/subscription-costs', { method: 'POST', body: JSON.stringify(payload) });
}

export function voidSubscriptionCost(id: string): Promise<{ ok: boolean }> {
  return apiFetch(`/admin/subscription-costs/${encodeURIComponent(id)}/void`, { method: 'POST' });
}

export function getAccountCostSettings(id: string): Promise<AccountCostSettings> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/cost-settings`);
}

export function saveAccountCostSettings(id: string, payload: SaveAccountCostSettings): Promise<{ ok: boolean }> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/cost-settings`, { method: 'PUT', body: JSON.stringify(payload) });
}

export async function listGroups(): Promise<GroupConfig[]> {
  const res = await apiFetch<{ items: GroupConfig[] }>('/admin/groups');
  return res.items;
}

export async function listRewardModels(groupId: string, signal: AbortSignal): Promise<string[]> {
  const response = await apiFetch<{ items: string[] }>(`/admin/groups/${encodeURIComponent(groupId)}/reward-models`, { signal });
  return response.items;
}

export async function upsertGroup(payload: {
  id?: string;
  slug: string;
  name: string;
  description?: string;
  category: GroupConfig['category'];
  rate_multiplier_bps: number;
  supported_models: string[];
  restrict_models?: boolean;
  fallback_protocols: Protocol[];
  failback_intervals_secs?: number[];
  visibility?: 'public' | 'exclusive';
  min_profit_margin_bps?: number;
  web_search_price_per_call_nano?: number | null;
  web_fetch_price_per_call_nano?: number | null;
  model_mapping?: Record<string, string>;
  system_prompt_enabled?: boolean;
  system_prompt?: string;
  enabled?: boolean;
  web_tool_channels?: GroupConfig["web_tool_channels"];
  deepseek_chat_compatibility?: GroupConfig["deepseek_chat_compatibility"];
  model_routing?: Record<string, string[]>;
  fallback_group_id?: string | null;
  model_endpoints?: Record<string, import('./types').EndpointKind[]>;
}): Promise<GroupConfig> {
  return apiFetch('/admin/groups', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function sampleDeepSeekFingerprint(accountId: string, model: string) {
  return apiFetch<{ model: string; fingerprint: string }>('/admin/groups/deepseek-fingerprint', {
    method: 'POST',
    body: JSON.stringify({ account_id: accountId, model }),
  });
}

export interface ProbeTarget {
  account_id: string;
  model: string;
  protocol: string;
}

export interface GroupModelProtocolItem {
  targets: ProbeTarget[];
  checks: GroupModelCheck[];
  model: string;
  protocols: import('./types').ModelProtocolSupport[];
  endpoints: import('./types').EndpointKind[] | null;
  batch_eligible: boolean;
}

/** Per-model protocol matrix for a group (which protocols, and which are translated). */
export async function adminGroupModelProtocols(id: string, model?: string): Promise<GroupModelProtocolItem[]> {
  const query = model ? '?' + new URLSearchParams({ model }) : '';
  const res = await apiFetch<{ items: GroupModelProtocolItem[] }>(
    `/admin/groups/${encodeURIComponent(id)}/model-protocols${query}`,
  );
  return res.items ?? [];
}

export interface GroupModelCheck {
  account_id: string;
  account_name: string;
  protocol: import('./types').ModelProtocolSupport;
  error: string | null;
}

export function adminVerifyGroupModel(id: string, model: string, whitelistOnly: boolean, targets: ProbeTarget[]) {
  return apiFetch<{ item: GroupModelProtocolItem; checks: GroupModelCheck[] }>(
    `/admin/groups/${encodeURIComponent(id)}/model-protocols`,
    { method: 'POST', body: JSON.stringify({ model, whitelist_only: whitelistOnly, targets }) },
  );
}

export async function deleteGroup(id: string): Promise<{ deleted: string }> {
  return apiFetch(`/admin/groups/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function restoreGroup(id: string): Promise<GroupConfig> {
  return apiFetch(`/admin/groups/${encodeURIComponent(id)}/restore`, { method: 'POST' });
}

export async function reorderGroups(ids: string[]): Promise<GroupConfig[]> {
  const res = await apiFetch<{ items: GroupConfig[] }>('/admin/groups/reorder', {
    method: 'POST',
    body: JSON.stringify({ ids }),
  });
  return res.items;
}

export async function listAccounts(): Promise<AccountWithHealth[]> {
  const res = await apiFetch<{ items: AccountWithHealth[] }>('/admin/accounts');
  return res.items;
}

export async function upsertAccount(payload: Record<string, unknown>): Promise<AccountAdminRecord> {
  return apiFetch('/admin/accounts', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function getAccountTransferImpact(id: string) {
  return apiFetch<AccountTransferImpact>(`/admin/accounts/${encodeURIComponent(id)}/assignment`);
}

export async function assignSelfAccount(id: string, ownerTenantId: string, memberTenantIds: string[], transferPreview?: string): Promise<void> {
  await apiFetch(`/admin/accounts/${encodeURIComponent(id)}/assignment`, {
    method: 'PUT',
    body: JSON.stringify({ owner_tenant_id: ownerTenantId, member_tenant_ids: memberTenantIds, transfer_preview: transferPreview }),
  });
}

export async function restorePlatformAccount(id: string, groupIds: string[], role: AccountAdminRecord['role'], priority: number): Promise<void> {
  await apiFetch(`/admin/accounts/${encodeURIComponent(id)}/platform`, {
    method: 'PUT', body: JSON.stringify({ group_ids: groupIds, role, priority }),
  });
}

export interface SelfAccountMember { id: string; username: string; available: boolean }

export function manageSelfAccountMembers(id: string, action?: { add: string } | { remove: string }) {
  const path = `/api/user/accounts/${encodeURIComponent(id)}/members`;
  if (!action) return apiFetch<{ items: SelfAccountMember[] }>(path, {}, 'user');
  if ('add' in action) {
    return apiFetch<{ items: SelfAccountMember[] }>(path, { method: 'POST', body: JSON.stringify({ identifier: action.add }) }, 'user');
  }
  return apiFetch<{ items: SelfAccountMember[] }>(`${path}/${encodeURIComponent(action.remove)}`, { method: 'DELETE' }, 'user');
}

export function getFingerprintCatalog(signal?: AbortSignal) {
  return apiFetch<FingerprintCatalog>('/api/user/fingerprint/catalog', { signal }, 'user');
}

export function scoreFingerprint(expected: string, outputs: { text: string; expected_count: number }[], signal?: AbortSignal) {
  return apiFetch<FingerprintReview>('/api/user/fingerprint/score', {
    method: 'POST', body: JSON.stringify({ expected, outputs }), signal,
  }, 'user');
}

export function updateFingerprintMonitor(
  id: string, self: boolean, action: 'enable' | 'disable' | 'recover', settings?: FingerprintSettings,
) {
  return apiFetch<{ monitor: FingerprintMonitor | null }>(
    `${self ? '/api/user' : '/admin'}/accounts/${encodeURIComponent(id)}/fingerprint-monitor`,
    { method: 'PUT', body: JSON.stringify({ action, settings }) }, self ? 'user' : 'admin',
  );
}

export async function deleteAccount(id: string): Promise<void> {
  await apiFetch(`/admin/accounts/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function restoreAccount(id: string): Promise<AccountAdminRecord> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/restore`, { method: 'POST' });
}

export async function duplicateAccount(id: string): Promise<AccountAdminRecord> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/duplicate`, { method: 'POST' });
}

export async function batchAccounts(payload: {
  ids: string[];
  enabled?: boolean;
  role?: 'primary' | 'backup';
  priority?: number;
}): Promise<{ updated: number }> {
  return apiFetch('/admin/accounts/batch', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function exportAccounts(): Promise<{
  exported_at: string;
  count: number;
  items: Record<string, unknown>[];
}> {
  return apiFetch('/admin/accounts/export');
}

export async function importAccounts(
  items: Record<string, unknown>[],
): Promise<{ imported: number }> {
  return apiFetch('/admin/accounts/import', {
    method: 'POST',
    body: JSON.stringify({ items }),
  });
}

export async function getGroupStatusMonitor(
  range: '90m' | '24h' | '7d' | '30d' = '24h',
  signal?: AbortSignal,
): Promise<GroupStatusMonitorResponse> {
  return apiFetch(`/api/monitor/groups?range=${encodeURIComponent(range)}`, { signal }, 'user');
}

interface AccountTestRequest {
  mode: 'chat' | 'responses' | 'responses_ws' | 'anthropic' | 'gemini' | 'image' | 'protocol';
  model?: string;
  prompt?: string;
  system_prompt?: string;
  model_sample?: boolean;
  sample_expected_count?: number;
}

interface AccountTestStreamOptions {
  onDelta: (text: string) => void;
  signal: AbortSignal;
}

function sendAccountTest(
  path: string,
  payload: AccountTestRequest,
  auth: 'admin' | 'user',
  stream?: AccountTestStreamOptions,
): Promise<AccountTestResult> {
  return apiFetch(path, {
    method: 'POST',
    body: JSON.stringify(stream ? { ...payload, stream_sample: true } : payload),
    signal: stream?.signal,
  }, auth, stream && (async (response) => {
    // Older servers return the complete result as JSON.
    if (!response.headers.get('Content-Type')?.includes('text/event-stream')) {
      return response.json() as Promise<AccountTestResult>;
    }
    if (!response.body) throw new Error('未收到模型测试响应');
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    let output = '';
    try {
      while (true) {
        const { value, done } = await reader.read();
        buffer += decoder.decode(value, { stream: !done });
        const frames = buffer.split(/\r?\n\r?\n/);
        buffer = frames.pop() ?? '';
        for (const frame of frames) {
          const lines = frame.split(/\r?\n/);
          const type = lines.find((line) => line.startsWith('event:'))?.slice(6).trim();
          const data = lines.filter((line) => line.startsWith('data:')).map((line) => line.slice(5).trimStart()).join('\n');
          if (!data) continue;
          if (type === 'delta') {
            const event = JSON.parse(data) as { text: string };
            output += event.text;
            stream.onDelta(event.text);
          } else if (type === 'result') {
            const result = JSON.parse(data) as AccountTestResult;
            return { ...result, output_text: result.output_text ?? (output || undefined) };
          }
        }
        if (done) throw new Error('模型测试在完成前断开');
      }
    } finally {
      await reader.cancel().catch(() => undefined);
      reader.releaseLock();
    }
  }));
}

export async function testAccountConnection(
  id: string,
  payload: AccountTestRequest,
  stream?: AccountTestStreamOptions,
): Promise<AccountTestResult> {
  return sendAccountTest(`/admin/accounts/${encodeURIComponent(id)}/test`, payload, 'admin', stream);
}

export async function getAccountStats(id: string): Promise<AccountUsageStats> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/stats`);
}

export async function listChannelMonitor(scope: ChannelMonitorScope, range: string, signal?: AbortSignal): Promise<ChannelMonitorItem[]> {
  const res = await apiFetch<{ items: ChannelMonitorItem[] }>(`/admin/channel-monitor?scope=${scope}&range=${encodeURIComponent(range)}`, { signal });
  return res.items;
}

export async function checkChannelMonitorOne(id: string): Promise<{
  id: string;
  ok: boolean;
  latency_ms: number;
  error?: string | null;
}> {
  return apiFetch(`/admin/channel-monitor/${encodeURIComponent(id)}/check`, { method: 'POST' });
}

export async function checkChannelMonitorAll(scope: ChannelMonitorScope): Promise<{
  results: { id: string; ok: boolean; latency_ms?: number; error?: string | null }[];
}> {
  return apiFetch(`/admin/channel-monitor/check-all?scope=${scope}`, { method: 'POST' });
}

export async function toggleAccountProtocol(
  id: string,
  protocol: Protocol,
  enabled: boolean,
): Promise<{ account_id: string; enabled_protocols: Protocol[] }> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/toggle-protocol`, {
    method: 'POST',
    body: JSON.stringify({ protocol, enabled }),
  });
}

export async function probeAccountProtocols(
  id: string,
  models: Partial<Record<Protocol, string>>,
  autoEnableSupported: boolean,
  model?: string,
): Promise<{
  account_id: string;
  results: Partial<Record<Protocol, ProtocolProbeStatus>>;
  used_models?: Partial<Record<Protocol, string>>;
  responses_via_chat?: boolean;
}> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/probe-protocols`, {
    method: 'POST',
    body: JSON.stringify({
      models,
      auto_enable_supported: autoEnableSupported,
      ...(model?.trim() ? { model: model.trim() } : {}),
    }),
  });
}

export async function probeAccountBalance(
  id: string,
  overrideCfg?: BalanceProbeConfig,
): Promise<BalanceProbeResult> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/probe-balance`, {
    method: 'POST',
    body: overrideCfg ? JSON.stringify(overrideCfg) : undefined,
  });
}

export async function setAccountBalanceProbe(
  id: string,
  cfg: BalanceProbeConfig | null,
): Promise<AccountAdminRecord> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/balance-probe`, {
    method: 'PUT',
    body: JSON.stringify(cfg),
  });
}

export function startOpenDesignAuthorization(
  id: string,
  settings: Pick<BalanceProbeConfig, 'interval_secs' | 'low_balance_threshold'>,
  signal: AbortSignal,
): Promise<{ session_id: string; activation_url: string; user_code: string; expires_at: string; poll_interval_secs: number }> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/open-design/authorize`, {
    method: 'POST',
    body: JSON.stringify(settings),
    signal,
  });
}

export function pollOpenDesignAuthorization(
  id: string,
  sessionId: string,
  signal: AbortSignal,
): Promise<{ status: 'pending' | 'ended' } | { status: 'approved'; balance?: BalanceProbeResult; balance_error?: string }> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/open-design/authorize/${encodeURIComponent(sessionId)}`, {
    method: 'POST',
    signal,
  });
}

export async function probeAllAccountBalances(accountIds?: string[]): Promise<{
  probed: number;
  ok_count: number;
  err_count: number;
  results: {
    account_id: string;
    ok: boolean;
    balance?: BalanceProbeResult;
    error?: string;
  }[];
}> {
  return apiFetch('/admin/accounts/probe-balances', {
    method: 'POST',
    body: JSON.stringify(accountIds?.length ? { account_ids: accountIds } : {}),
  });
}

export async function clearAccountStatus(id: string, selfAccount = false): Promise<{ ok: boolean; account_id: string }> {
  return apiFetch(`${selfAccount ? '/api/user' : '/admin'}/accounts/${encodeURIComponent(id)}/clear-status`, {
    method: 'POST',
  }, selfAccount ? 'user' : 'admin');
}

export async function updateAccountProxy(
  id: string,
  payload: { proxy_id?: string | null; proxy?: AccountProxyConfig | null },
): Promise<{
  ok: boolean;
  account_id: string;
  proxy_id?: string | null;
  proxy: AccountProxyConfig;
}> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/proxy`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export async function listErrorPassthroughRules(): Promise<ErrorPassthroughRule[]> {
  const res = await apiFetch<{ items: ErrorPassthroughRule[] }>('/admin/error-passthrough-rules');
  return res.items;
}

export async function createErrorPassthroughRule(
  payload: Omit<ErrorPassthroughRule, 'id'>,
): Promise<ErrorPassthroughRule> {
  return apiFetch('/admin/error-passthrough-rules', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function updateErrorPassthroughRule(
  id: string,
  payload: Omit<ErrorPassthroughRule, 'id'>,
): Promise<ErrorPassthroughRule> {
  return apiFetch(`/admin/error-passthrough-rules/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export async function deleteErrorPassthroughRule(
  id: string,
): Promise<{ deleted: string }> {
  return apiFetch(`/admin/error-passthrough-rules/${encodeURIComponent(id)}`, {
    method: 'DELETE',
  });
}

export async function fetchAccountModels(payload: {
  account_id?: string;
  base_url?: string;
  api_key?: string;
  proxy_id?: string | null;
  chatgpt_account_id?: string;
}): Promise<{ models: string[]; count: number; declared_multiplier_bps?: number | null }> {
  return apiFetch('/admin/accounts/fetch-models', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export interface OAuthTokenExchangeResult {
  access_token: string;
  refresh_token: string;
  expires_at_epoch_secs: number;
  token_url: string;
  client_id: string;
  account_id?: string | null;
  email?: string | null;
  plan_type?: string | null;
  subscription_expires_at?: string | null;
  project_id?: string | null;
  device_os?: string | null;
  device_arch?: string | null;
  default_base_url?: string | null;
}

export async function generateOAuthUrl(payload: {
  platform: string;
  mode?: string;
  redirect_uri?: string;
  proxy_id?: string | null;
}): Promise<{
  session_id: string;
  auth_url: string;
  redirect_uri: string;
  token_url: string;
  client_id: string;
  provider?: string;
  default_base_url?: string;
}> {
  return apiFetch('/admin/oauth/generate-url', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function exchangeOAuthCode(payload: {
  session_id: string;
  callback_input: string;
}): Promise<OAuthTokenExchangeResult> {
  return apiFetch('/admin/oauth/exchange', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function refreshOAuthToken(payload: {
  platform: string;
  refresh_token: string;
  proxy_id?: string | null;
}): Promise<OAuthTokenExchangeResult> {
  return apiFetch('/admin/oauth/refresh-token', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function refreshAccountOAuth(id: string): Promise<{
  ok: boolean;
  expires_at_epoch_secs: number;
  account_id?: string | null;
  email?: string | null;
  plan_type?: string | null;
  subscription_expires_at?: string | null;
}> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/refresh-oauth`, {
    method: 'POST',
  });
}

export async function probeAccountUsage(id: string): Promise<{
  ok: boolean;
  oauth_quota: import('./types').OAuthQuotaSnapshot;
  oauth_subscription_expires_at?: string | null;
  oauth_plan_type?: string | null;
  oauth_email?: string | null;
}> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/probe-usage`, {
    method: 'POST',
  });
}

export async function getAccountResetCredits(id: string, signal?: AbortSignal): Promise<{
  available_count: number;
  expirations: string[];
}> {
  return apiFetch(`/admin/accounts/${encodeURIComponent(id)}/quota-reset-credits`, { signal });
}

export function getAntigravityUsage(signal: AbortSignal): Promise<{ snapshot: AntigravityUsageSnapshot | null }> {
  return apiFetch('/admin/antigravity/usage', { signal, cache: 'no-store' });
}

export async function replaceAccountOAuth(id: string, provider: string, token: OAuthTokenExchangeResult): Promise<void> {
  await apiFetch(`/admin/accounts/${encodeURIComponent(id)}/oauth-credential`, {
    method: 'PUT',
    body: JSON.stringify({ kind: 'oauth', provider, state: token }),
  });
}

export async function listPrices(): Promise<ModelPriceRule[]> {
  const res = await apiFetch<{ items: ModelPriceRule[] }>('/admin/prices');
  return res.items;
}

export async function upsertPrice(rule: ModelPriceRule): Promise<ModelPriceRule> {
  return apiFetch('/admin/prices', {
    method: 'POST',
    body: JSON.stringify(rule),
  });
}

export async function updateOriginalPriceDisplay(id: string, display: OriginalPriceDisplay): Promise<ModelPriceRule> {
  const rule = await apiFetch<ModelPriceRule>(`/admin/prices/${encodeURIComponent(id)}/original-price-display`, {
    method: 'PUT',
    body: JSON.stringify(display),
  });
  catalogRequest = undefined;
  catalogSnapshot = undefined;
  return rule;
}

export async function deletePrice(modelId: string): Promise<void> {
  await apiFetch(`/admin/prices/${encodeURIComponent(modelId)}`, { method: 'DELETE' });
}

export async function restorePrice(modelId: string): Promise<ModelPriceRule> {
  return apiFetch('/admin/prices/restore', {
    method: 'POST',
    body: JSON.stringify({ model_id: modelId }),
  });
}

export function getTenantReserveSummary(signal?: AbortSignal) {
  return apiFetch<TenantReserveSummary>('/admin/tenants/reserve-summary', { signal });
}

export async function listTenants(): Promise<TenantRecord[]> {
  const res = await apiFetch<{ items: TenantRecord[] }>('/admin/tenants');
  return res.items;
}

export async function createTenant(payload: {
  username: string;
  email?: string;
  password?: string;
  role?: 'admin' | 'user';
  balance_nano_cny?: number;
  rate_multiplier_bps?: number;
  allowed_exclusive_groups?: string[];
  group_multipliers_bps?: Record<string, number>;
  note?: string;
  concurrency_limit?: number | null;
  allow_self_accounts?: boolean;
}): Promise<TenantRecord> {
  return apiFetch('/admin/tenants', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function updateTenant(
  id: string,
  payload: {
    username?: string;
    email?: string;
    password?: string;
    role?: 'admin' | 'user';
    active?: boolean;
    aff_rate_override_bps?: number | null;
    rate_multiplier_bps?: number;
    allowed_exclusive_groups?: string[];
    restrict_public_groups?: boolean;
    allowed_public_groups?: string[];
    group_multipliers_bps?: Record<string, number>;
    note?: string;
    concurrency_limit?: number | null;
    allow_self_accounts?: boolean;
  },
): Promise<TenantRecord> {
  return apiFetch(`/admin/tenants/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export async function deleteTenant(id: string): Promise<{ deleted: string }> {
  return apiFetch(`/admin/tenants/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function restoreTenant(id: string): Promise<TenantRecord> {
  return apiFetch(`/admin/tenants/${encodeURIComponent(id)}/restore`, { method: 'POST' });
}

export async function getTenantDetail(id: string, signal?: AbortSignal): Promise<{
  user: TenantRecord;
  keys: {
    id: string;
    name: string;
    key_prefix: string;
    group_slug: string;
    routing_mode?: string;
    spent_nano_cny: number;
    active: boolean;
  }[];
  recent_logs: ChargeLogItem[];
  recharge_records?: import('./types').BalanceLedgerEntry[];
}> {
  return apiFetch(`/admin/tenants/${encodeURIComponent(id)}/detail`, { signal });
}

export async function adjustTenantBalance(
  tenantId: string,
  deltaNanoCny: number,
  reason: string,
): Promise<void> {
  await apiFetch(`/admin/tenants/${encodeURIComponent(tenantId)}/adjust-balance`, {
    method: 'POST',
    body: JSON.stringify({ delta_nano_cny: deltaNanoCny, reason }),
  });
}

export async function listApiKeys(): Promise<ApiKeyRecord[]> {
  const res = await apiFetch<{ items: ApiKeyRecord[] }>('/admin/api-keys');
  return res.items;
}

export async function createApiKey(payload: {
  tenant_id: string;
  group_id: string;
  group_slug: string;
  name: string;
  quota_nano_cny?: number | null;
  concurrency_limit?: number | null;
}): Promise<{ raw_key: string; record: ApiKeyRecord }> {
  return apiFetch('/admin/api-keys', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function listRedeemCodes(): Promise<RedeemCodeRecord[]> {
  const res = await apiFetch<{ items: RedeemCodeRecord[] }>('/admin/redeem-codes');
  return res.items;
}

export async function generateRedeemCodes(payload: {
  prefix: string;
  count: number;
  amount_nano_cny: number;
  note?: string;
}): Promise<{ codes: { code: string; code_hash: string; amount_nano_cny: number }[] }> {
  return apiFetch('/admin/redeem-codes', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function copyRedeemCodes(codeHashes: string[]): Promise<{ codes: string[] }> {
  return apiFetch('/admin/redeem-codes/copy', {
    method: 'POST',
    body: JSON.stringify({ code_hashes: codeHashes }),
  });
}

export function destroyRedeemCodes(codeHashes: string[]): Promise<{ destroyed: string[] }> {
  return apiFetch('/admin/redeem-codes/destroy', {
    method: 'POST',
    body: JSON.stringify({ code_hashes: codeHashes }),
  });
}

export async function listAdminLogs(limit = 100): Promise<ChargeLogItem[]> {
  const res = await apiFetch<{ items: ChargeLogItem[] }>(`/admin/logs?limit=${limit}`);
  return res.items;
}

export async function deletePaymentProvider(id: string): Promise<void> {
  await apiFetch(`/admin/settings/payment-providers/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function getSettings(): Promise<SettingsData> {
  return apiFetch('/admin/settings');
}

export async function getPublicVersion(): Promise<{ version: string; repo_url: string }> {
  return apiFetch('/api/public/version', {}, 'none');
}

export async function checkAdminVersion(
  force = false,
): Promise<import('./types').VersionCheckResult> {
  return apiFetch(`/admin/system/version-check${force ? '?force=true' : ''}`);
}

export async function updateGeneralSettings(
  payload: Partial<
    Omit<SiteSettings, 'smtp' | 'payment'> & {
      smtp?: Partial<SmtpSettings>;
      payment?: Partial<PaymentSettings>;
      panel_rate_limit?: PanelRateLimitSettings;
      rectifier?: RectifierSettings;
      risk_control?: RiskControlSettings;
      upstream_rate_probe?: UpstreamRateProbeSettings;
      openai_codex_client_version?: string;
      openai_codex_version_auto_sync_enabled?: boolean;
    }
  >,
): Promise<{ site: SiteSettings }> {
  return apiFetch('/admin/settings/general', {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export async function syncCodexClientVersion(): Promise<{
  result: import('./types').CodexVersionSyncResult;
  site: SiteSettings;
}> {
  return apiFetch('/admin/settings/codex-version/sync', {
    method: 'POST',
  });
}

export interface EmailPreviewInput {
  template_key?: string;
  subject_override?: string;
  html_override?: string;
  site_name?: string;
  contact_text?: string;
}

const WECHAT_PAYMENT_SETTINGS = '/admin/settings/wechat-payment';

export function getWechatPaymentSettings() {
  return apiFetch<import('./types').WechatPaymentStatus>(WECHAT_PAYMENT_SETTINGS);
}

export function saveWechatPaymentSettings(settings: import('./types').WechatPaymentSettings) {
  return apiFetch<import('./types').WechatPaymentSettings>(WECHAT_PAYMENT_SETTINGS, { method: 'PUT', body: JSON.stringify(settings) });
}

export function installWechatPaymentRuntime() {
  return apiFetch<{ installed: boolean }>(WECHAT_PAYMENT_SETTINGS + '/install', { method: 'POST' });
}

export function createWechatPaymentAccount() {
  return apiFetch<{ id: string }>(WECHAT_PAYMENT_SETTINGS + '/accounts', { method: 'POST' });
}

function wechatPaymentLoginPath(account: string) {
  return WECHAT_PAYMENT_SETTINGS + '/accounts/' + encodeURIComponent(account) + '/login';
}

export function startWechatPaymentLogin(account: string) {
  return apiFetch<{ id: string }>(wechatPaymentLoginPath(account), { method: 'POST' });
}

export function getWechatPaymentLogin(account: string, attempt: string, signal?: AbortSignal) {
  return apiFetch<{ state: string; image: string | null; pending: boolean }>(wechatPaymentLoginPath(account) + '/' + encodeURIComponent(attempt), { signal });
}

export function getWechatPaymentAvailability(signal?: AbortSignal) {
  return apiFetch<{ available: boolean }>('/api/payments/wechat-status', { signal }, 'user');
}

export function previewEmail(payload: EmailPreviewInput, signal: AbortSignal) {
  return apiFetch<{ subject: string; html: string }>('/admin/settings/preview-email', {
    method: 'POST', body: JSON.stringify(payload), signal,
  });
}

export async function testSmtpEmail(payload: EmailPreviewInput & {
  to_email: string;
  smtp?: Partial<SmtpSettings>;
}): Promise<{ ok: boolean; message: string }> {
  return apiFetch('/admin/settings/test-email', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function listRiskControlBlocks(): Promise<CyberBlockedSession[]> {
  const res = await apiFetch<{ items: CyberBlockedSession[] }>('/admin/risk-control/blocks');
  return res.items || [];
}

export async function unblockRiskControlSession(sessionKey: string): Promise<void> {
  await apiFetch(`/admin/risk-control/blocks/${encodeURIComponent(sessionKey)}`, {
    method: 'DELETE',
  });
}

export async function clearRiskControlBlocks(): Promise<void> {
  await apiFetch('/admin/risk-control/blocks', { method: 'DELETE' });
}

export async function getUpstreamProbeStatus(): Promise<UpstreamProbeRuntimeStatus> {
  return apiFetch('/admin/settings/upstream-probe-status');
}

export async function triggerUpstreamRateProbe(): Promise<UpstreamProbeRuntimeStatus> {
  return apiFetch('/admin/settings/probe-upstream-rates', { method: 'POST' });
}

export async function listPublicAnnouncements(): Promise<AnnouncementRecord[]> {
  const res = await apiFetch<{ items: AnnouncementRecord[] }>('/api/announcements', {}, 'none');
  return res.items || [];
}

export async function listAdminAnnouncements(): Promise<AnnouncementRecord[]> {
  const res = await apiFetch<{ items: AnnouncementRecord[] }>('/admin/announcements');
  return res.items || [];
}

export async function upsertAnnouncement(payload: {
  id?: string;
  title: string;
  content_markdown: string;
  status: 'draft' | 'published' | 'archived' | string;
  notify_mode: 'silent' | 'popup' | string;
  starts_at?: string | null;
  ends_at?: string | null;
}): Promise<AnnouncementRecord> {
  return apiFetch('/admin/announcements', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function deleteAnnouncement(id: string): Promise<void> {
  await apiFetch(`/admin/announcements/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function validateAffCode(code: string): Promise<{ valid: boolean; code: string }> {
  return apiFetch(`/api/aff/validate?code=${encodeURIComponent(code)}`, {}, 'none');
}

export async function getUserAff(): Promise<UserAffData> {
  return apiFetch('/api/user/aff', {}, 'user');
}

export async function transferAffToBalance(): Promise<{
  ok: boolean;
  transferred_nano_cny: number;
  balance_after_nano_cny: number;
}> {
  return apiFetch('/api/user/aff/transfer', { method: 'POST' }, 'user');
}

export async function getAdminAffOverview(): Promise<AdminAffOverview> {
  return apiFetch('/admin/aff/overview');
}

export async function setLogRetention(
  days: number,
  purgeNow: boolean,
): Promise<{
  log_retention_days: number;
  dropped_partitions: string[];
  purged_logs?: number;
  preserved_ledgers?: string[];
}> {
  return apiFetch('/admin/settings/log-retention', {
    method: 'PUT',
    body: JSON.stringify({ days, purge_now: purgeNow }),
  });
}

export async function listProxies(): Promise<ProxyPoolState> {
  return apiFetch('/admin/proxies');
}

export async function selectProxy(group: string, node: string): Promise<void> {
  await apiFetch(`/admin/proxies/${encodeURIComponent(group)}`, {
    method: 'PUT',
    body: JSON.stringify({ node }),
  });
}

export async function addStaticProxy(payload: {
  id?: string;
  name?: string;
  url?: string;
  protocol?: string;
  server?: string;
  port?: number;
  username?: string;
  password?: string;
  country?: string;
}): Promise<ManagedProxyRecord> {
  return apiFetch('/admin/proxies/static', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function deleteProxyItem(id: string): Promise<void> {
  await apiFetch(`/admin/proxies/static/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export async function toggleProxyItem(id: string): Promise<ManagedProxyRecord> {
  return apiFetch(`/admin/proxies/${encodeURIComponent(id)}/toggle`, { method: 'POST' });
}

export async function testProxyItem(id: string): Promise<ManagedProxyRecord> {
  return apiFetch(`/admin/proxies/${encodeURIComponent(id)}/test`, { method: 'POST' });
}

export async function addClashSubscription(payload: {
  name: string;
  url?: string;
  raw_content?: string;
  filter_info_nodes?: boolean;
  include_keywords?: string[];
  exclude_keywords?: string[];
}): Promise<ClashSubscriptionRecord> {
  return apiFetch('/admin/proxies/clash/subscriptions', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function updateClashSubscriptionFilters(
  id: string,
  payload: {
    filter_info_nodes?: boolean;
    include_keywords?: string[];
    exclude_keywords?: string[];
  },
): Promise<ClashSubscriptionRecord> {
  return apiFetch(`/admin/proxies/clash/subscriptions/${encodeURIComponent(id)}/filters`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export async function deleteClashSubscription(id: string): Promise<void> {
  await apiFetch(`/admin/proxies/clash/subscriptions/${encodeURIComponent(id)}`, {
    method: 'DELETE',
  });
}

export async function refreshClashSubscription(id: string): Promise<ClashSubscriptionRecord> {
  return apiFetch(`/admin/proxies/clash/subscriptions/${encodeURIComponent(id)}/refresh`, {
    method: 'POST',
  });
}

export async function getUserProfile(): Promise<UserProfileData> {
  return apiFetch('/api/user/profile', {}, 'user');
}

export function updateUserBalanceAlert(enabled: boolean, thresholdNanoCny: number): Promise<{ ok: boolean }> {
  return apiFetch('/api/user/balance-alert', {
    method: 'PUT',
    body: JSON.stringify({ enabled, threshold_nano_cny: thresholdNanoCny }),
  }, 'user');
}

export function getWalletSummary(): Promise<{ balance_nano_cny: number; today_nano_cny: number }> {
  return apiFetch('/api/user/wallet-summary', {}, 'user');
}

export async function listUserLogs(limit = 50): Promise<ChargeLogItem[]> {
  const res = await apiFetch<{ items: ChargeLogItem[] }>(`/api/user/logs?limit=${limit}`, {}, 'user');
  return res.items;
}

export async function redeemUserCode(
  code: string,
): Promise<{ balance_cny?: string; delta_nano_cny: number }> {
  return apiFetch(
    '/api/user/redeem',
    {
      method: 'POST',
      body: JSON.stringify({ code }),
    },
    'user',
  );
}

function parseGatewayErrorText(text: string, status: number): string {
  try {
    const parsed = JSON.parse(text) as { error?: { message?: string } };
    const msg = parsed?.error?.message || `请求失败 (${status})`;
    return normalizeErrorMessage(msg, status);
  } catch {
    return normalizeErrorMessage(text || `请求失败 (${status})`, status);
  }
}

export async function callStudioPromptAgent(
  apiKey: string,
  idea: string,
  textModel = 'gpt-4o-mini',
): Promise<{ prompt: string }> {
  const res = await fetch('/v1/chat/completions', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${apiKey.trim()}`,
    },
    body: JSON.stringify({
      model: textModel,
      stream: false,
      max_tokens: 320,
      messages: [
        {
          role: 'system',
          content:
            'You are a creative visual prompt engineer for AI image generation. Expand the user concept into one vivid, detailed English image prompt with composition, lighting, materials, lens, color palette, and mood. Output ONLY the final prompt text with no quotes or explanation.',
        },
        {
          role: 'user',
          content: idea.trim(),
        },
      ],
    }),
  });
  const text = await res.text();
  if (!res.ok) {
    throw new ApiError(parseGatewayErrorText(text, res.status), res.status);
  }
  const data = JSON.parse(text) as {
    choices?: { message?: { content?: string } }[];
  };
  const prompt = data.choices?.[0]?.message?.content?.trim() || '';
  if (!prompt) {
    throw new Error('提示词 Agent 未返回有效内容');
  }
  return { prompt };
}

export interface GatewayModelItem {
  id: string;
  object?: string;
  created?: number;
  owned_by?: string;
  category?: string;
}

export async function listPlatformModels(apiKey: string): Promise<GatewayModelItem[]> {
  const res = await fetch('/v1/models', {
    method: 'GET',
    headers: {
      Authorization: `Bearer ${apiKey.trim()}`,
    },
  });
  const text = await res.text();
  if (!res.ok) {
    throw new ApiError(parseGatewayErrorText(text, res.status), res.status);
  }
  const data = JSON.parse(text) as { data?: GatewayModelItem[] };
  return Array.isArray(data.data) ? data.data : [];
}

export async function callStudioImageGenerate(
  apiKey: string,
  payload: {
    model: string;
    prompt: string;
    size: string;
    quality: string;
    n: number;
    complexity?: string;
    output_format?: string;
    background?: string;
    moderation?: string;
    aspect_ratio?: string;
    resolution?: string;
    thinking_level?: string;
    referenceImageBase64?: string;
    referenceImages?: string[];
  },
): Promise<{ images: string[]; revised_prompt?: string; latencyMs: number }> {
  const started = performance.now();
  const refs = payload.referenceImages?.length
    ? payload.referenceImages
    : payload.referenceImageBase64
      ? [payload.referenceImageBase64]
      : [];
  const url = refs.length > 0 ? '/v1/images/edits' : '/v1/images/generations';
  const body: Record<string, unknown> = {
    model: payload.model,
    prompt: payload.prompt,
    size: payload.size,
    quality: payload.quality,
    n: payload.n,
    response_format: 'b64_json',
  };
  if (payload.complexity && payload.complexity !== 'auto') {
    body.complexity = payload.complexity;
  }
  if (payload.output_format) {
    body.output_format = payload.output_format;
  }
  if (payload.background && payload.background !== 'auto') {
    body.background = payload.background;
  }
  if (payload.moderation && payload.moderation !== 'auto') {
    body.moderation = payload.moderation;
  }
  if (payload.aspect_ratio && payload.aspect_ratio !== 'auto') {
    body.aspect_ratio = payload.aspect_ratio;
  }
  if (payload.resolution) {
    body.resolution = payload.resolution;
  }
  if (payload.thinking_level && payload.thinking_level !== 'auto') {
    body.thinking_level = payload.thinking_level;
  }
  if (refs.length === 1) {
    body.image = refs[0];
  } else if (refs.length > 1) {
    body.image = refs;
  }
  const res = await fetch(url, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${apiKey.trim()}`,
    },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) {
    throw new ApiError(parseGatewayErrorText(text, res.status), res.status);
  }
  const data = JSON.parse(text) as {
    data?: { b64_json?: string; url?: string; revised_prompt?: string }[];
  };
  const items = Array.isArray(data.data) ? data.data : [];
  const images = items
    .map((item) => {
      if (item.b64_json) {
        return item.b64_json.startsWith('data:')
          ? item.b64_json
          : `data:image/png;base64,${item.b64_json}`;
      }
      return item.url || '';
    })
    .filter(Boolean);
  if (images.length === 0) {
    throw new Error('未收到可用图像结果');
  }
  return {
    images,
    revised_prompt: items.find((i) => i.revised_prompt)?.revised_prompt,
    latencyMs: Math.round(performance.now() - started),
  };
}

export interface StudioAgentQuestion {
  id: string;
  question: string;
  type: 'single' | 'multiple';
  allow_custom?: boolean;
  options: string[];
}

export interface StudioAgentTaskSpec {
  title?: string;
  prompt: string;
  model?: string;
  size?: string;
  aspect_ratio?: string;
  quality?: string;
  complexity?: string;
  n?: number;
  output_format?: string;
  background?: string;
}

export interface StudioAgentChatResult {
  reply: string;
  questionIntro?: string;
  questions?: StudioAgentQuestion[];
  tasks?: StudioAgentTaskSpec[];
}

function extractChatTextContent(val: unknown): string {
  if (typeof val === 'string') return val.trim();
  if (Array.isArray(val)) {
    return val
      .map((part) => {
        if (typeof part === 'string') return part;
        if (part && typeof part === 'object' && 'text' in part) {
          return String((part as { text?: unknown }).text ?? '');
        }
        return '';
      })
      .join('\n')
      .trim();
  }
  return '';
}

export async function callStudioAgentChat(
  apiKey: string,
  messages: {
    role: 'user' | 'assistant';
    content: string;
    referenceImages?: StudioJobRefImage[];
  }[],
  textModel = 'gpt-4o-mini',
  context?: {
    availableImageModels?: string[];
    defaultImageModel?: string;
  },
): Promise<StudioAgentChatResult> {
  const imageModelsList = context?.availableImageModels?.filter(Boolean) ?? [];
  const defaultImg = context?.defaultImageModel || imageModelsList[0];
  const refCount = messages.at(-1)?.referenceImages?.length ?? 0;

  const systemPrompt = [
    '你是 Refract 生图工作台的对话生图助手，支持多轮深度对话、结构化向用户提问，以及自主决策生图参数。',
    '请遵循以下工作准则：',
    '1. 如果用户的画面需求比较宽泛（例如「画一只猫」「设计一个Logo」「做张海报」），不要急于盲目出图，而是优先调用 `ask_user_questions` 工具向用户提出 2~4 个高质量选择题（支持 single 单选、multiple 多选、allow_custom 自定义补充），涵盖风格、构图/场景、色调/氛围、比例等维度。',
    '2. 提交生图方案后，必须由用户点击确认，才会发送生成请求。不要声称图片已在生成。默认情况下，每个方案仅包含 1 张图片（调用 `generate_images` 时 `tasks` 长度设为 1 且 `n = 1`）；仅在用户明确要求「多张」「多风格对比」或指定数量时，才设置多个 `tasks` 或 `n > 1`。',
    defaultImg
      ? `3. 图像模型请从以下可用模型中选择（默认 ${defaultImg}）：${imageModelsList.join(', ') || defaultImg}。`
      : '3. 当前没有适合本轮的生图模型，请说明情况并继续协助构思。',
    '4. 请根据画面题材自主决策合理参数：size（如 1024x1024 / 1536x1024 / 1024x1536 / 2048x2048 / 2560x1440）、quality（low / medium / high / xhigh / max）、complexity（auto / low / medium / high）、output_format（png / jpeg / webp）、background（auto / transparent / opaque）。',
    '5. 生图提示词用英文，面向用户的说明用简明中文。',
    refCount > 0
      ? `6. 本轮消息中附有 ${refCount} 张原图，按图1、图2等编号。检查图像内容；用户要求编辑或依图生成时，调用 generate_images，并在提示词中说明要保留和修改的内容。用户确认后，工作台会使用本轮全部参考图生成。用户仅要求分析图片时，直接回答，不提交生成任务。`
      : '6. 本轮没有附图。需要编辑原图时，请用户先附加参考图。',
  ].join('\n');

  const tools = [
    {
      type: 'function',
      function: {
        name: 'ask_user_questions',
        description:
          '向用户弹出多题结构化选择题（支持单选 single、多选 multiple 与自定义补充 allow_custom），收集清楚偏好后再进入生图。',
        parameters: {
          type: 'object',
          properties: {
            intro: { type: 'string', description: '简洁的提问引导语' },
            questions: {
              type: 'array',
              minItems: 1,
              maxItems: 5,
              items: {
                type: 'object',
                properties: {
                  id: { type: 'string' },
                  question: { type: 'string' },
                  type: { type: 'string', enum: ['single', 'multiple'] },
                  allow_custom: { type: 'boolean' },
                  options: { type: 'array', items: { type: 'string' }, minItems: 2 },
                },
                required: ['id', 'question', 'type', 'options'],
              },
            },
          },
          required: ['questions'],
        },
      },
    },
    {
      type: 'function',
      function: {
        name: 'generate_images',
        description:
          '根据沟通结果自主决策模型、尺寸、质量、复杂度与背景并提出待用户确认的生图方案。默认生成 1 张（tasks 仅 1 项且 n=1），仅当用户明确要求多张或对比方案时才生成多张。',
        parameters: {
          type: 'object',
          properties: {
            summary: { type: 'string', description: '向用户说明本次创作方案与参数选择的简短中文总结' },
            tasks: {
              type: 'array',
              minItems: 1,
              maxItems: 4,
              items: {
                type: 'object',
                properties: {
                  title: { type: 'string', description: '该组出图的简短中文标题' },
                  prompt: { type: 'string', description: '高质量英文生图提示词' },
                  model: { type: 'string' },
                  size: { type: 'string', description: '如 1024x1024, 1536x1024, 1024x1536, 2048x2048' },
                  aspect_ratio: { type: 'string', description: '如 1:1, 3:2, 2:3, 16:9, 9:16, 4:3, 3:4' },
                  quality: { type: 'string', enum: ['auto', 'low', 'medium', 'high', 'xhigh', 'max'] },
                  complexity: { type: 'string', enum: ['auto', 'low', 'medium', 'high'] },
                  n: { type: 'integer', minimum: 1, maximum: 4 },
                  output_format: { type: 'string', enum: ['png', 'jpeg', 'webp'] },
                  background: { type: 'string', enum: ['auto', 'transparent', 'opaque'] },
                },
                required: ['prompt'],
              },
            },
          },
          required: ['tasks'],
        },
      },
    },
  ];

  const res = await fetch('/v1/chat/completions', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${apiKey.trim()}`,
    },
    body: JSON.stringify({
      model: textModel,
      stream: false,
      max_tokens: 2048,
      messages: [
        { role: 'system', content: systemPrompt },
        ...messages.map(({ role, content, referenceImages }) => ({
          role,
          content: role === 'user' && referenceImages?.length
            ? [
                { type: 'text', text: content },
                ...referenceImages.flatMap(({ src }, index) => [
                  { type: 'text', text: `参考图${index + 1}` },
                  { type: 'image_url', image_url: { url: src } },
                ]),
              ]
            : content,
        })),
      ],
      tools,
      tool_choice: 'auto',
    }),
  });
  const text = await res.text();
  if (!res.ok) {
    throw new ApiError(parseGatewayErrorText(text, res.status), res.status);
  }
  const data = JSON.parse(text) as {
    error?: unknown;
    choices?: Array<{
      message?: {
        content?: unknown;
        tool_calls?: Array<{
          function?: { name?: string; arguments?: string };
        }>;
        function_call?: { name?: string; arguments?: string };
      };
    }>;
    output?: Array<{
      type?: string;
      content?: unknown;
      name?: string;
      arguments?: string;
    }>;
  };
  if (data.error) {
    throw new Error(parseGatewayErrorText(text, res.status));
  }

  const textParts: string[] = [];
  const toolCalls: Array<{ name: string; arguments: string }> = [];

  for (const ch of data.choices ?? []) {
    const content = extractChatTextContent(ch.message?.content);
    if (content) textParts.push(content);
    for (const tc of ch.message?.tool_calls ?? []) {
      const name = tc.function?.name?.trim();
      if (name) {
        toolCalls.push({ name, arguments: tc.function?.arguments ?? '{}' });
      }
    }
    if (ch.message?.function_call?.name) {
      toolCalls.push({
        name: ch.message.function_call.name.trim(),
        arguments: ch.message.function_call.arguments ?? '{}',
      });
    }
  }
  for (const outItem of data.output ?? []) {
    if (outItem.type === 'message') {
      const content = extractChatTextContent(outItem.content);
      if (content) textParts.push(content);
    } else if (outItem.type === 'function_call' && outItem.name) {
      toolCalls.push({ name: outItem.name.trim(), arguments: outItem.arguments ?? '{}' });
    }
  }

  let reply = textParts.join('\n\n').trim();
  let questionIntro: string | undefined;
  let questions: StudioAgentQuestion[] | undefined;
  let tasks: StudioAgentTaskSpec[] | undefined;

  for (const tc of toolCalls) {
    try {
      const args = JSON.parse(tc.arguments) as Record<string, unknown>;
      if (tc.name === 'ask_user_questions' && Array.isArray(args.questions)) {
        const parsedQs: StudioAgentQuestion[] = [];
        for (let idx = 0; idx < args.questions.length; idx += 1) {
          const rawQ = args.questions[idx] as Record<string, unknown>;
          const qText = String(rawQ.question ?? '').trim();
          const opts = Array.isArray(rawQ.options)
            ? rawQ.options.map((o) => String(o ?? '').trim()).filter(Boolean)
            : [];
          if (!qText || opts.length === 0) continue;
          parsedQs.push({
            id: String(rawQ.id ?? `q_${idx + 1}`),
            question: qText,
            type: rawQ.type === 'multiple' ? 'multiple' : 'single',
            allow_custom: rawQ.allow_custom !== false,
            options: opts,
          });
        }
        if (parsedQs.length > 0) {
          questions = parsedQs;
          if (typeof args.intro === 'string' && args.intro.trim()) {
            questionIntro = args.intro.trim();
          }
        }
      } else if (tc.name === 'generate_images' && Array.isArray(args.tasks)) {
        const parsedTasks: StudioAgentTaskSpec[] = [];
        for (const rawT of args.tasks) {
          const obj = rawT as Record<string, unknown>;
          const p = String(obj.prompt ?? '').trim();
          if (!p) continue;
          parsedTasks.push({
            title: typeof obj.title === 'string' ? obj.title.trim() : undefined,
            prompt: p,
            model: typeof obj.model === 'string' ? obj.model.trim() : undefined,
            size: typeof obj.size === 'string' ? obj.size.trim() : undefined,
            aspect_ratio: typeof obj.aspect_ratio === 'string' ? obj.aspect_ratio.trim() : undefined,
            quality: typeof obj.quality === 'string' ? obj.quality.trim() : undefined,
            complexity: typeof obj.complexity === 'string' ? obj.complexity.trim() : undefined,
            n: typeof obj.n === 'number' && Number.isFinite(obj.n) ? obj.n : undefined,
            output_format:
              typeof obj.output_format === 'string' ? obj.output_format.trim() : undefined,
            background: typeof obj.background === 'string' ? obj.background.trim() : undefined,
          });
        }
        if (parsedTasks.length > 0) {
          tasks = parsedTasks;
          if (!reply && typeof args.summary === 'string' && args.summary.trim()) {
            reply = args.summary.trim();
          }
        }
      }
    } catch {
      // Ignore malformed tool JSON arguments
    }
  }

  // Legacy text tag fallback
  if (!tasks) {
    const match = reply.match(/<IMAGE_PROMPT>([\s\S]*?)<\/IMAGE_PROMPT>/i);
    if (match?.[1]?.trim()) {
      tasks = [{ prompt: match[1].trim(), model: defaultImg }];
      reply = reply.replace(/<IMAGE_PROMPT>[\s\S]*?<\/IMAGE_PROMPT>/gi, '').trim();
    }
  }

  if (!reply && !questions && !tasks) {
    throw new Error('对话 Agent 未返回有效内容，请重试');
  }

  return {
    reply:
      reply ||
      (questions
        ? questionIntro || '为了更精准地还原你的想法，请先确认下面几个细节：'
        : tasks
          ? '已准备好生图方案，可以先查看参数和预计价格。'
          : ''),
    questionIntro,
    questions,
    tasks,
  };
}

export interface StudioImageEstimateInput {
  model: string;
  size: string;
  quality: string;
  n: number;
  reference_image_count: number;
}

export interface StudioImageEstimate {
  estimated_nano_cny: number | null;
  token_usage_extra: boolean;
  may_use_self_account: boolean;
}

export function estimateStudioImage(apiKey: string, input: StudioImageEstimateInput, signal: AbortSignal) {
  return apiFetch<StudioImageEstimate>('/api/studio/estimate', {
    method: 'POST',
    body: JSON.stringify({ ...input, api_key: apiKey }),
    signal,
  }, 'user');
}

export async function createStudioJob(payload: {
  api_key?: string;
  model: string;
  prompt: string;
  size: string;
  quality: string;
  n: number;
  complexity?: string;
  output_format?: string;
  background?: string;
  moderation?: string;
  aspect_ratio?: string;
  resolution?: string;
  thinking_level?: string;
  source?: 'studio' | 'agent';
  reference_images?: StudioJobRefImage[];
}): Promise<StudioJobRecord> {
  return apiFetch<StudioJobRecord>(
    '/api/studio/jobs',
    {
      method: 'POST',
      body: JSON.stringify(payload),
    },
    'user',
  );
}

export async function listStudioJobs(): Promise<StudioJobRecord[]> {
  const res = await apiFetch<{ items: StudioJobRecord[] }>('/api/studio/jobs', {}, 'user');
  return res.items || [];
}

export async function ackStudioJob(id: string): Promise<{ deleted: string; removed: boolean }> {
  return apiFetch(`/api/studio/jobs/${encodeURIComponent(id)}/ack`, { method: 'POST' }, 'user');
}

export async function createPaymentOrder(payload: {
  amount_cny: number;
  provider_type?: string;
}): Promise<{
  order: PaymentOrderRecord;
  qr_code?: string | null;
  pay_url?: string | null;
}> {
  return apiFetch(
    '/api/payments/orders',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function getPaymentOrder(outTradeNo: string): Promise<{ order: PaymentOrderRecord }> {
  return apiFetch(`/api/payments/orders/${encodeURIComponent(outTradeNo)}`, {}, 'user');
}

export async function cancelPaymentOrder(
  outTradeNo: string,
): Promise<{ order: PaymentOrderRecord }> {
  return apiFetch(
    `/api/payments/orders/${encodeURIComponent(outTradeNo)}/cancel`,
    { method: 'POST' },
    'user',
  );
}

export async function listAdminPaymentOrders(): Promise<AdminPaymentOrderItem[]> {
  const res = await apiFetch<{ items: AdminPaymentOrderItem[] }>('/admin/payments/orders');
  return res.items || [];
}

export async function refundAdminPaymentOrder(
  id: string,
  payload: {
    refund_amount_cny?: number;
    reason?: string;
    deduct_balance?: boolean;
    force?: boolean;
  },
): Promise<{
  success: boolean;
  require_force?: boolean;
  warning?: string;
  current_balance_cny?: string;
  refund_amount_cny?: string;
  order?: PaymentOrderRecord;
}> {
  return apiFetch(`/admin/payments/orders/${encodeURIComponent(id)}/refund`, {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export async function listUserSelfAccounts(): Promise<UserSelfAccount[]> {
  const res = await apiFetch<{ items: UserSelfAccount[] }>('/api/user/accounts', {}, 'user');
  return res.items || [];
}

export async function getSelfAccountStats(
  id: string,
  range: SelfAccountStatsRange,
  signal?: AbortSignal,
): Promise<SelfAccountUsageStats> {
  return apiFetch(`/api/user/accounts/${encodeURIComponent(id)}/stats?range=${range}`, { signal }, 'user');
}

export async function upsertUserSelfAccount(
  payload: Record<string, unknown>,
): Promise<AccountAdminRecord> {
  return apiFetch(
    '/api/user/accounts',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function deleteUserSelfAccount(id: string): Promise<void> {
  await apiFetch(`/api/user/accounts/${encodeURIComponent(id)}`, { method: 'DELETE' }, 'user');
}

export async function testUserSelfAccountConnection(
  id: string,
  payload: AccountTestRequest,
  stream?: AccountTestStreamOptions,
): Promise<AccountTestResult> {
  return sendAccountTest(`/api/user/accounts/${encodeURIComponent(id)}/test`, payload, 'user', stream);
}

export async function fetchUserAccountModels(payload: {
  account_id?: string;
  base_url?: string;
  api_key?: string;
  chatgpt_account_id?: string;
}): Promise<{ models: string[]; count: number }> {
  return apiFetch(
    '/api/user/accounts/fetch-models',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function generateUserOAuthUrl(payload: {
  platform: string;
  mode?: string;
  redirect_uri?: string;
}): Promise<{
  session_id: string;
  auth_url: string;
  redirect_uri: string;
  token_url: string;
  client_id: string;
  default_base_url?: string;
}> {
  return apiFetch(
    '/api/user/oauth/generate-url',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function exchangeUserOAuthCode(payload: {
  session_id: string;
  callback_input: string;
}): Promise<OAuthTokenExchangeResult> {
  return apiFetch(
    '/api/user/oauth/exchange',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function refreshUserOAuthToken(payload: {
  platform: string;
  refresh_token: string;
}): Promise<OAuthTokenExchangeResult> {
  return apiFetch(
    '/api/user/oauth/refresh-token',
    { method: 'POST', body: JSON.stringify(payload) },
    'user',
  );
}

export async function refreshUserAccountOAuth(id: string): Promise<{
  ok: boolean;
  expires_at_epoch_secs: number;
  account_id?: string | null;
  email?: string | null;
  plan_type?: string | null;
  subscription_expires_at?: string | null;
}> {
  return apiFetch(
    `/api/user/accounts/${encodeURIComponent(id)}/refresh-oauth`,
    { method: 'POST' },
    'user',
  );
}

export async function probeUserAccountUsage(id: string): Promise<{
  ok: boolean;
  oauth_quota: import('./types').OAuthQuotaSnapshot;
  oauth_subscription_expires_at?: string | null;
  oauth_plan_type?: string | null;
  oauth_email?: string | null;
}> {
  return apiFetch(
    `/api/user/accounts/${encodeURIComponent(id)}/probe-usage`,
    { method: 'POST' },
    'user',
  );
}
