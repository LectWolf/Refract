import { FingerprintMonitorStatus } from '../components/FingerprintMonitorStatus';
import { AccountRecoveryButton } from '../components/AccountRecoveryButton';
import { OAuthServiceTierSelect } from '../components/OAuthServiceTierSelect';
import { oauthTokenFields, useOAuthDraft } from '../lib/oauthDraft';
import type { OAuthTokenExchangeResult } from '../lib/api';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import { accountFailureLabel, oauthAccountIssue, useAccountStatusClock } from '../lib/accountStatus';
import type { ToastAction } from '../components/ui/Toast';
import {
  Activity,
  Check,
  CheckCircle2,
  Cpu,
  Edit3,
  FlaskConical,
  KeyRound,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from 'lucide-react';
import { AccountUsageWindow, BalanceUsageWindows } from '../components/AccountUsageWindow';
import { AntigravityAccountUsage } from '../components/AntigravityUsageCard';
import { ChannelTestModal } from '../components/ChannelTestModal';
import { ModelIcon } from '../components/ModelIcon';
import { PlatformIcon } from '../components/PlatformIcon';
import { SelfAccountStatsDialog } from '../components/SelfAccountStatsDialog';
import { SelfAccountMembersDialog } from '../components/SelfAccountMembersDialog';
import { Dialog } from '../components/ui/Dialog';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import {
  clearAccountStatus,
  deleteUserSelfAccount,
  exchangeUserOAuthCode,
  fetchUserAccountModels,
  generateUserOAuthUrl,
  listUserSelfAccounts,
  normalizeErrorMessage,
  probeUserAccountUsage,
  refreshUserAccountOAuth,
  refreshUserOAuthToken,
  testUserSelfAccountConnection,
  upsertUserSelfAccount,
} from '../lib/api';
import { compareAccountNames, PROTOCOL_SHORT_LABELS } from '../lib/format';
import type { AccountWithHealth, Protocol, UserSelfAccount } from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';
import { OAuthBrowserAuthorization } from '../components/OAuthBrowserAuthorization';

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

const SELF_PLATFORMS: {
  id: string;
  label: string;
  defaultUrl: string;
  defaultProtocols: Protocol[];
  supportsOAuth?: boolean;
}[] = [
  {
    id: 'openai',
    label: 'OpenAI / Codex',
    defaultUrl: 'https://api.openai.com',
    defaultProtocols: ['open_ai_chat', 'open_ai_responses', 'open_ai_image'],
    supportsOAuth: true,
  },
  {
    id: 'anthropic',
    label: 'Anthropic Claude',
    defaultUrl: 'https://api.anthropic.com',
    defaultProtocols: ['anthropic_messages', 'open_ai_chat'],
    supportsOAuth: true,
  },
  {
    id: 'gemini',
    label: 'Google Gemini',
    defaultUrl: 'https://generativelanguage.googleapis.com',
    defaultProtocols: ['gemini_gen_ai', 'gemini_image', 'open_ai_chat'],
  },
  {
    id: 'antigravity',
    label: 'Antigravity（Google 订阅）',
    defaultUrl: 'https://cloudcode-pa.googleapis.com',
    defaultProtocols: ['gemini_gen_ai', 'gemini_image', 'open_ai_chat'],
    supportsOAuth: true,
  },
  {
    id: 'deepseek',
    label: 'DeepSeek',
    defaultUrl: 'https://api.deepseek.com',
    defaultProtocols: ['open_ai_chat', 'open_ai_responses', 'anthropic_messages'],
  },
  {
    id: 'command_code',
    label: 'Command Code',
    defaultUrl: 'https://api.commandcode.ai/provider/v1',
    defaultProtocols: ['open_ai_chat', 'open_ai_responses', 'anthropic_messages'],
  },
  {
    id: 'custom',
    label: 'OpenAI 兼容 / 自定义',
    defaultUrl: '',
    defaultProtocols: ['open_ai_chat', 'open_ai_responses'],
  },
];

export function MyAccountsPage({ onNotify }: Props) {
  const [loadedItems, setItems] = useState<UserSelfAccount[]>([]);
  const pending = usePendingDeletions();
  const items = useMemo(
    () => loadedItems.filter(({ account }) => !pending.has(`account:${account.id}`)),
    [loadedItems, pending],
  );
  const managedItems = useMemo(() => items.filter((item) => !item.shared), [items]);
  const statusNow = useAccountStatusClock(managedItems);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const loadRun = useRef(0);
  const manualLoading = useRef(false);
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const [recoveringId, setRecoveringId] = useState<string | null>(null);
  const [statsTarget, setStatsTarget] = useState<{ id: string; name: string } | null>(null);
  const [membersTarget, setMembersTarget] = useState<{ id: string; name: string } | null>(null);

  // Add/Edit Dialog
  const [modalOpen, setModalOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [note, setNote] = useState('');
  const [accountPriority, setAccountPriority] = useState('0');
  const [accountWeight, setAccountWeight] = useState('100');
  const [accountConcurrency, setAccountConcurrency] = useState('5');
  const [platform, setPlatform] = useState('openai');
  const [authType, setAuthType] = useState<'api_key' | 'oauth'>('api_key');
  const [baseUrl, setBaseUrl] = useState('https://api.openai.com');
  const managesOutbound = items.some((row) => !row.shared && row.account.id === editingId && row.account.admin_managed_proxy);
  const [apiKey, setApiKey] = useState('');
  const [oauthMode, setOauthMode] = useState<'browser' | 'refresh_token' | 'manual'>('browser');
  const {
    oauthSessionId, oauthAuthUrl, oauthCallbackInput, setOauthCallbackInput,
    invalidateOAuthLink, applyOAuthLink, runOAuthRequest,
  } = useOAuthDraft((message) => onNotify(message, 'error'));
  const [oauthAccess, setOauthAccess] = useState('');
  const [oauthRefresh, setOauthRefresh] = useState('');
  const [oauthExpiresAt, setOauthExpiresAt] = useState<number | null>(null);
  const [oauthAccountId, setOauthAccountId] = useState('');
  const [oauthTokenUrl, setOauthTokenUrl] = useState('');
  const [oauthClientId, setOauthClientId] = useState('');
  const [oauthEmail, setOauthEmail] = useState('');
  const [oauthPlanType, setOauthPlanType] = useState('');
  const [oauthSubExpiresAt, setOauthSubExpiresAt] = useState<string | null>(null);
  const [oauthProjectId, setOauthProjectId] = useState('');
  const [oauthBusy, setOauthBusy] = useState(false);
  const [restrictModels, setRestrictModels] = useState(false);
  const [selectedAllowedModels, setSelectedAllowedModels] = useState<string[]>([]);
  const [modelSearch, setModelSearch] = useState('');
  const [customModelDraft, setCustomModelDraft] = useState('');
  const [upstreamModels, setUpstreamModels] = useState<string[]>([]);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [responsesWs, setResponsesWs] = useState(true);
  const [codexCompression, setCodexCompression] = useState(false);
  const [codexServiceTier, setCodexServiceTier] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [saving, setSaving] = useState(false);

  // Test Modal
  const [testTarget, setTestTarget] = useState<AccountWithHealth['account'] | null>(null);

  const load = useCallback(async (silent = false) => {
    if (silent && manualLoading.current) return;
    const run = ++loadRun.current;
    if (!silent) {
      manualLoading.current = true;
      setLoading(true);
    }
    try {
      const accounts = await listUserSelfAccounts();
      if (run !== loadRun.current) return;
      setItems([...accounts].sort((a, b) => compareAccountNames(a.account, b.account)));
      setLoadError('');
    } catch (e) {
      if (run === loadRun.current && !silent) {
        const message = normalizeErrorMessage((e as Error).message);
        setLoadError(message);
        onNotify(message, 'error');
      }
    } finally {
      if (run === loadRun.current && !silent) {
        manualLoading.current = false;
        setLoading(false);
      }
    }
  }, [onNotify]);

  useEffect(() => {
    void load();
    return () => { loadRun.current += 1; };
  }, [load]);

  const hasAccountUsage = items.some(
    (item) => !item.shared && (item.account.credential_kind?.startsWith('oauth') ||
      item.account.account_type === 'oauth' || item.managed_command_code_balance || item.antigravity_usage || item.account.fingerprint_monitor),
  );
  const pendingCommandCodeBalance = items.some((row) => !row.shared && row.managed_command_code_balance
    && row.account.enabled && !row.account.last_balance_checked_at);

  useEffect(() => {
    if (!hasAccountUsage) return;
    const id = window.setInterval(() => {
      void load(true);
    }, pendingCommandCodeBalance ? 5_000 : 60_000);
    return () => window.clearInterval(id);
  }, [hasAccountUsage, load, pendingCommandCodeBalance]);

  useEffect(() => {
    if (!pendingDeleteId) return;
    const t = window.setTimeout(() => setPendingDeleteId(null), 3500);
    return () => window.clearTimeout(t);
  }, [pendingDeleteId]);

  function clearOAuthLink() {
    invalidateOAuthLink();
  }

  function resetOAuthDraft() {
    clearOAuthLink();
    setOauthBusy(false);
    setOauthAccess('');
    setOauthRefresh('');
    setOauthExpiresAt(null);
    setOauthAccountId('');
    setOauthTokenUrl('');
    setOauthClientId('');
    setOauthEmail('');
    setOauthPlanType('');
    setOauthSubExpiresAt(null);
    setOauthProjectId('');
  }

  function openCreate() {
    setEditingId(null);
    setName('');
    setNote('');
    setAccountPriority('10');
    setAccountWeight('100');
    setAccountConcurrency('5');
    setPlatform('openai');
    setAuthType('api_key');
    setOauthMode('browser');
    setBaseUrl('https://api.openai.com');
    setApiKey('');
    resetOAuthDraft();
    setRestrictModels(false);
    setSelectedAllowedModels([]);
    setModelSearch('');
    setCustomModelDraft('');
    setUpstreamModels([]);
    setResponsesWs(true);
    setCodexCompression(false);
    setCodexServiceTier('');
    setEnabled(true);
    setModalOpen(true);
  }

  function openEdit(entry: AccountWithHealth) {
    const acc = entry.account;
    setEditingId(acc.id);
    setName(acc.name);
    setNote(acc.note ?? '');
    setAccountPriority(String(acc.priority));
    setAccountWeight(String(Math.max(1, acc.weight ?? 100)));
    setAccountConcurrency(acc.concurrency_limit ? String(acc.concurrency_limit) : '');
    setPlatform(acc.platform || 'openai');
    setAuthType(acc.credential_kind.startsWith('oauth') ? 'oauth' : 'api_key');
    setOauthMode('browser');
    setBaseUrl(acc.runtime.endpoint.base_url || '');
    setApiKey('');
    resetOAuthDraft();
    setOauthExpiresAt(entry.oauth_expires_at ?? null);
    setOauthEmail(entry.oauth_email || '');
    setOauthPlanType(entry.oauth_plan_type || '');
    setOauthSubExpiresAt(entry.oauth_subscription_expires_at ?? null);
    const allowed = (acc.allowed_models || []).filter((m) => m !== '*');
    setRestrictModels(allowed.length > 0);
    setSelectedAllowedModels(allowed);
    setModelSearch('');
    setCustomModelDraft('');
    setUpstreamModels(acc.upstream_models || []);
    setResponsesWs(acc.responses_websocket ?? true);
    setCodexCompression(Boolean(acc.runtime.endpoint.codex_request_compression));
    setCodexServiceTier(acc.runtime.endpoint.codex_service_tier ?? '');
    setEnabled(acc.enabled ?? true);
    setModalOpen(true);
  }

  const selectableModels = useMemo(() => {
    const set = new Set<string>();
    for (const m of upstreamModels) {
      if (m && m !== '*') set.add(m);
    }
    for (const m of selectedAllowedModels) {
      if (m && m !== '*') set.add(m);
    }
    return Array.from(set).sort();
  }, [upstreamModels, selectedAllowedModels]);

  const filteredModels = useMemo(() => {
    const q = modelSearch.trim().toLowerCase();
    if (!q) return selectableModels;
    return selectableModels.filter((m) => m.toLowerCase().includes(q));
  }, [selectableModels, modelSearch]);

  async function handleFetchModels() {
    if (!baseUrl.trim()) {
      onNotify('请先填写上游基准 URL', 'error');
      return;
    }
    setFetchingModels(true);
    try {
      const res = await fetchUserAccountModels({
        account_id: editingId ?? undefined,
        base_url: baseUrl.trim(),
        api_key: apiKey.trim() || oauthAccess.trim() || undefined,
        chatgpt_account_id: oauthAccountId.trim() || undefined,
      });
      setUpstreamModels(res.models || []);
      onNotify(`成功拉取 ${res.count} 个模型`, 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setFetchingModels(false);
    }
  }

  function applyOAuthToken(token: OAuthTokenExchangeResult) {
    const fields = oauthTokenFields(token);
    setOauthAccess(fields.access);
    setOauthRefresh(fields.refresh);
    setOauthExpiresAt(fields.expiresAt);
    setOauthAccountId(fields.accountId);
    setOauthTokenUrl(fields.tokenUrl);
    setOauthClientId(fields.clientId);
    setOauthEmail(fields.email);
    setOauthPlanType(fields.planType);
    setOauthSubExpiresAt(fields.subscriptionExpiresAt);
    setOauthProjectId(fields.projectId);
  }

  async function handleGenOAuth() {
    clearOAuthLink();
    await runOAuthRequest(setOauthBusy, () => generateUserOAuthUrl({ platform }), (res) => {
      applyOAuthLink(res);
      setOauthTokenUrl(res.token_url);
      setOauthClientId(res.client_id);
      if (!managesOutbound && res.default_base_url && (!editingId || baseUrl === 'https://api.openai.com' || baseUrl === 'https://api.anthropic.com')) {
        setBaseUrl(res.default_base_url);
      }
      onNotify('授权链接已生成，请在浏览器中完成授权后粘贴回调链接或 Code', 'info');
    });
  }

  async function handleExchangeOAuth() {
    if (!oauthSessionId || !oauthCallbackInput.trim()) {
      onNotify('请先生成授权链接并粘贴回调 URL / Code', 'error');
      return;
    }
    await runOAuthRequest(setOauthBusy, () => exchangeUserOAuthCode({
        session_id: oauthSessionId,
        callback_input: oauthCallbackInput.trim(),
      }), (tok) => {
      applyOAuthToken(tok);
      if (!managesOutbound && tok.default_base_url && (!editingId || baseUrl === 'https://api.openai.com')) {
        setBaseUrl(tok.default_base_url);
      }
      onNotify('OAuth 授权交换成功', 'success');
    });
  }

  async function handleExchangeRefreshToken() {
    if (!oauthRefresh.trim()) {
      onNotify('请先填写 Refresh Token', 'error');
      return;
    }
    await runOAuthRequest(setOauthBusy, () => refreshUserOAuthToken({
        platform,
        refresh_token: oauthRefresh.trim(),
      }), (tok) => {
      applyOAuthToken(tok);
      if (!managesOutbound && tok.default_base_url && (!editingId || baseUrl === 'https://api.openai.com')) {
        setBaseUrl(tok.default_base_url);
      }
      onNotify('Refresh Token 兑换登录成功', 'success');
    });
  }

  async function handleSave() {
    if (!name.trim()) {
      onNotify('请填写账号名称', 'error');
      return;
    }
    if (!baseUrl.trim()) {
      onNotify('请填写上游基准 URL', 'error');
      return;
    }
    const spec = SELF_PLATFORMS.find((p) => p.id === platform)
      ?? SELF_PLATFORMS[SELF_PLATFORMS.length - 1];
    let credential: Record<string, unknown> | undefined;
    if (authType === 'oauth') {
      if (oauthAccess.trim()) {
        credential = {
          kind: 'oauth',
          provider: platform === 'antigravity'
            ? 'antigravity'
            : platform === 'anthropic'
              ? 'claude'
              : 'chat_gpt_codex',
          state: {
            access_token: oauthAccess.trim(),
            refresh_token: oauthRefresh.trim(),
            expires_at_epoch_secs: oauthExpiresAt || Math.floor(Date.now() / 1000) + 3600,
            account_id: oauthAccountId.trim() || null,
            token_url: oauthTokenUrl.trim() || 'https://auth.openai.com/oauth/token',
            client_id: oauthClientId.trim() || null,
            email: oauthEmail.trim() || null,
            plan_type: oauthPlanType.trim() || null,
            subscription_expires_at: oauthSubExpiresAt || null,
            project_id: oauthProjectId.trim() || null,
          },
        };
      } else if (!editingId) {
        onNotify('请先完成 OAuth 授权获取令牌', 'error');
        return;
      }
    } else if (apiKey.trim()) {
      credential = { kind: 'api_key', key: apiKey.trim() };
    } else if (!editingId) {
      onNotify('请填写 API Key 凭据', 'error');
      return;
    }

    const priority = Number(accountPriority);
    const weight = Number(accountWeight);
    const concurrency = accountConcurrency.trim() ? Number(accountConcurrency) : null;
    const max = 0xffffffff;
    if (!Number.isInteger(weight) || weight < 1 || weight > max) {
      onNotify('同级权重须为正整数', 'error');
      return;
    }
    if (!Number.isInteger(priority) || priority < 0 || priority > max ||
      (concurrency != null && (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > max))) {
      onNotify('优先级须为非负整数，并发上限须为正整数或留空', 'error');
      return;
    }
    const allowedModels = restrictModels ? selectedAllowedModels : [];
    const defaultProtocols: Protocol[] =
      platform === 'openai' && authType === 'oauth'
        ? ['open_ai_responses', 'open_ai_image']
        : spec.defaultProtocols;

    setSaving(true);
    try {
      await upsertUserSelfAccount({
        ...(editingId ? { id: editingId } : {}),
        name: name.trim(),
        note: note.trim(),
        platform,
        account_type: authType,
        role: 'primary',
        priority,
        concurrency_limit: concurrency,
        weight,
        base_url: baseUrl.trim(),
        enabled_protocols: defaultProtocols,
        allowed_models: allowedModels,
        upstream_models: upstreamModels,
        responses_websocket: responsesWs,
        codex_request_compression: codexCompression,
        codex_service_tier: codexServiceTier,
        enabled,
        ...(credential ? { credential } : {}),
      });
      setModalOpen(false);
      onNotify(editingId ? '自建账号配置已更新' : '自建账号已添加，后台将自动探测协议', 'success');
      await load();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSaving(false);
    }
  }

  async function handleToggle(entry: AccountWithHealth) {
    const acc = entry.account;
    try {
      await upsertUserSelfAccount({
        id: acc.id,
        name: acc.name,
        platform: acc.platform || 'openai',
        account_type: acc.account_type || 'api_key',
        role: acc.role,
        priority: acc.priority,
        concurrency_limit: acc.concurrency_limit ?? null,
        weight: acc.weight,
        base_url: acc.runtime.endpoint.base_url,
        enabled_protocols: acc.runtime.endpoint.enabled_protocols,
        allowed_models: acc.allowed_models ?? [],
        upstream_models: acc.upstream_models ?? [],
        responses_websocket: acc.responses_websocket ?? true,
        enabled: !(acc.enabled ?? true),
      });
      await load();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleRecover(id: string) {
    setRecoveringId(id);
    try {
      await clearAccountStatus(id, true);
      onNotify('已清除账号的调度异常标记', 'success');
      await load();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setRecoveringId(null);
    }
  }

  function handleDelete(entry: AccountWithHealth) {
    if (pendingDeleteId !== entry.account.id) {
      setPendingDeleteId(entry.account.id);
      return;
    }
    setPendingDeleteId(null);
    scheduleDeletion({
      keys: [`account:${entry.account.id}`],
      label: `自建账号「${entry.account.name}」`,
      remove: () => deleteUserSelfAccount(entry.account.id),
      refresh: () => load(true),
      notify: onNotify,
    });
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            我的自建账号
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            接入您的私有 API Key 或 OAuth 账号；搭配「仅用自建账号 / 优先自建账号」密钥调用时免计费且保留完整日志
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => void load()}
            className="btn-secondary h-9 px-3 text-xs"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            刷新
          </button>
          <button type="button" onClick={openCreate} className="btn-primary h-9 px-3.5 text-xs">
            <Plus className="h-3.5 w-3.5" />
            添加自建账号
          </button>
        </div>
      </div>

      {items.length === 0 && loading ? (
        <LoadingSkeleton layout="cards" label="正在加载我的自建账号" />
      ) : items.length === 0 && loadError ? (
        <div role="alert" className="surface-card rounded-2xl p-8 text-center text-xs text-rose-500">
          {loadError}
        </div>
      ) : items.length === 0 ? (
        <div className="surface-card rounded-2xl p-12 text-center">
          <KeyRound className="mx-auto h-9 w-9 text-neutral-400" />
          <p className="mt-3 text-sm font-medium text-neutral-800 dark:text-neutral-200">
            暂无自建上游账号
          </p>
          <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
            点击右上角「添加自建账号」，支持 OpenAI / Anthropic / Gemini / DeepSeek 及通用兼容接口
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {items.map((entry) => {
            if (entry.shared) {
              const { account } = entry;
              return (
                <div key={account.id} className="surface-card flex flex-col justify-between gap-4 rounded-2xl p-5">
                  <div className="flex items-start gap-2.5">
                    <PlatformIcon platform={account.platform || 'custom'} size={16} withBadge />
                    <div className="min-w-0">
                      <div className="wrap-anywhere text-sm font-semibold text-neutral-900 dark:text-neutral-50">{account.name}</div>
                      <div className="mt-1.5 flex flex-wrap gap-1.5 text-[11px]">
                        <span className="rounded bg-cyan-500/12 px-1.5 py-0.5 text-cyan-700 dark:text-cyan-300">共享使用</span>
                        {account.enabled === false && <span className="py-0.5 text-neutral-500 dark:text-neutral-400">已停用</span>}
                      </div>
                    </div>
                  </div>
                  <div className="flex justify-end border-t border-neutral-200/70 pt-3 dark:border-white/8">
                    <button type="button" className="btn-secondary h-7.5 px-2.5 text-[11px]"
                      onClick={() => setStatsTarget({ id: account.id, name: account.name })}>
                      <Activity className="h-3 w-3" />
                      查看我的用量
                    </button>
                  </div>
                </div>
              );
            }
            const acc = entry.account;
            const enabledFlag = acc.enabled ?? true;
            const now = Date.now();
            const activeUntil = (date?: string | null) => date != null && Date.parse(date) > Math.max(now, statusNow);
            const quotaReached = (used?: number | null, reset?: string | null, threshold = 100) =>
              threshold > 0 && used != null && used >= threshold && (!reset || activeUntil(reset));
            const quota = acc.oauth_quota;
            const quotaLimited = Boolean(quota && (
              (!quota.window_5h_absent && quotaReached(quota.window_5h_used_pct, quota.window_5h_reset_at, acc.auto_pause_5h_threshold ?? 100)) ||
              quotaReached(quota.window_7d_used_pct, quota.window_7d_reset_at, acc.auto_pause_7d_threshold ?? 100)
            ));
            const temporary = activeUntil(acc.temp_unschedulable_until);
            const rateLimited = activeUntil(acc.rate_limit_reset_at);
            const overloaded = activeUntil(acc.overload_until);
            const modelLimits = Object.entries(acc.model_rate_limits ?? {}).filter(([, until]) => activeUntil(until));
            const oauthIssue = oauthAccountIssue(entry, Math.max(now, statusNow));
            const recoverable = enabledFlag && Boolean(acc.auth_error || temporary || rateLimited || overloaded || modelLimits.length || acc.fingerprint_monitor?.paused_model);
            const accountStatus = !enabledFlag ? '已停用'
              : oauthIssue ? oauthIssue.label
              : acc.auth_error ? accountFailureLabel(acc.auth_error)
              : temporary ? (acc.temp_unschedulable_reason?.includes('HTTP 402') ? accountFailureLabel(acc.temp_unschedulable_reason) : '临时不可用')
              : rateLimited ? '限流'
              : overloaded ? '过载'
              : quotaLimited ? '额度已达上限'
              : '正常';
            const resumeAt = temporary ? acc.temp_unschedulable_until
              : accountStatus === '限流' ? acc.rate_limit_reset_at
              : accountStatus === '过载' ? acc.overload_until : undefined;
            const statusTip = oauthIssue?.reason || acc.auth_error || [
              temporary ? acc.temp_unschedulable_reason : undefined,
              resumeAt ? `预计恢复 ${new Date(resumeAt).toLocaleString()}` : undefined,
            ].filter(Boolean).join(' · ') || undefined;
            const supportedProtos = Object.entries(acc.probe_results || {})
              .filter(([, st]) => st?.status === 'supported')
              .map(([p]) => PROTOCOL_SHORT_LABELS[p as Protocol] ?? p);
            return (
              <div
                key={acc.id}
                className={`surface-card flex flex-col justify-between rounded-2xl p-5 transition ${
                  !enabledFlag ? 'opacity-65' : ''
                }`}
              >
                <div>
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2.5">
                      <PlatformIcon platform={acc.platform || 'custom'} size={16} withBadge />
                      <div className="min-w-0">
                        <div className="truncate text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                          {acc.name}
                        </div>
                        {(entry.oauth_email || acc.last_balance?.account_email) && (
                          <div className="mt-0.5 truncate text-[11px] text-neutral-500 dark:text-neutral-400">
                            {entry.oauth_email || acc.last_balance?.account_email}
                          </div>
                        )}
                      </div>
                    </div>
                    <Switch
                      size="sm"
                      checked={enabledFlag}
                      onChange={() => void handleToggle(entry)}
                    />
                  </div>

                  {acc.note && (
                    <p title={acc.note} className="mt-2 line-clamp-2 whitespace-pre-wrap break-words text-xs text-neutral-600 dark:text-neutral-300">
                      {acc.note}
                    </p>
                  )}

                  <div className="mt-3.5 flex flex-wrap items-center gap-1.5">
                    <span title={statusTip} className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${accountStatus === '正常'
                      ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                      : oauthIssue || acc.auth_error ? 'bg-rose-500/10 text-rose-600 dark:text-rose-400'
                      : 'bg-amber-500/10 text-amber-600 dark:text-amber-400'}`}>
                      {accountStatus}
                    </span>
                    {enabledFlag && oauthIssue?.requiresReauthorization ? (
                      <button type="button" onClick={() => openEdit(entry)} className="btn-secondary h-6 px-2 text-[10px]">重新授权</button>
                    ) : recoverable && !oauthIssue && <AccountRecoveryButton busy={recoveringId === acc.id} onRecover={() => void handleRecover(acc.id)} />}
                    <span className="rounded bg-cyan-500/12 px-2 py-0.5 text-[10px] font-medium text-cyan-700 dark:text-cyan-300">
                      {acc.credential_kind.startsWith('oauth') ? 'OAuth 授权' : 'API Key'}
                    </span>
                    <span className="rounded bg-neutral-100 px-2 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                      模型 {acc.allowed_models?.length ? acc.allowed_models.length : acc.upstream_models?.length || '全部'}
                    </span>
                    <span className="rounded bg-neutral-100 px-2 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                      P{acc.priority} · 权重 {Math.max(1, acc.weight ?? 100)} · 并发 {entry.active_concurrency ?? 0}/{acc.concurrency_limit || '∞'}
                    </span>
                    <FingerprintMonitorStatus monitor={acc.fingerprint_monitor} />
                    {supportedProtos.length > 0 ? (
                      supportedProtos.map((label) => (
                        <span
                          key={label}
                          className="inline-flex items-center gap-1 rounded bg-emerald-500/10 px-1.5 py-0.5 text-[10px] font-medium text-emerald-600 dark:text-emerald-400"
                        >
                          <CheckCircle2 className="h-2.5 w-2.5" />
                          {label}
                        </span>
                      ))
                    ) : (
                      <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-400 dark:bg-white/8">
                        待探测协议
                      </span>
                    )}
                  </div>

                  {(statusTip || modelLimits.length > 0) && <div className="mt-1.5 space-y-0.5 break-words text-[11px] text-neutral-500 dark:text-neutral-400">
                    {statusTip && <p>{statusTip}</p>}
                    {modelLimits.map(([model, until]) => <p key={model}>{model} 暂停至 {new Date(until).toLocaleString('zh-CN')}</p>)}
                  </div>}
                  <div className="mt-3">
                    {acc.last_balance && <BalanceUsageWindows result={acc.last_balance} stats={entry.balance_window_stats} />}
                    <AccountUsageWindow
                      isOAuth={acc.credential_kind.startsWith('oauth')}
                      quota={acc.oauth_quota}
                      window5hStats={entry.window_5h_stats}
                      window7dStats={entry.window_7d_stats}
                      oauthExpiresAt={entry.oauth_expires_at}
                      oauthEmail={entry.oauth_email}
                      oauthPlanType={entry.oauth_plan_type}
                      oauthSubscriptionExpiresAt={entry.oauth_subscription_expires_at}
                      onProbeUsage={async () => {
                        try {
                          await probeUserAccountUsage(acc.id);
                          onNotify('5h / 7d 窗口额度已刷新', 'success');
                          await load();
                        } catch (e) {
                          onNotify(normalizeErrorMessage((e as Error).message), 'error');
                        }
                      }}
                      onRefreshOAuth={async () => {
                        try {
                          await refreshUserAccountOAuth(acc.id);
                          onNotify('OAuth 访问令牌已刷新', 'success');
                          await load();
                        } catch (e) {
                          onNotify(normalizeErrorMessage((e as Error).message), 'error');
                        }
                      }}
                    />
                    <AntigravityAccountUsage snapshot={entry.antigravity_usage} />
                  </div>
                </div>

                <div className="mt-4 flex flex-wrap items-center justify-end gap-1.5 border-t border-neutral-200/70 pt-3 dark:border-white/8">
                  <button type="button" className="btn-secondary h-7.5 px-2.5 text-[11px]" onClick={() => setMembersTarget({ id: acc.id, name: acc.name })}>使用者</button>
                  <button
                    type="button"
                    onClick={() => setStatsTarget({ id: acc.id, name: acc.name })}
                    className="btn-secondary h-7.5 px-2.5 text-[11px]"
                  >
                    <Activity className="h-3 w-3" />
                    查看数据
                  </button>
                  <button
                    type="button"
                    onClick={() => setTestTarget(acc)}
                    className="btn-secondary h-7.5 px-2.5 text-[11px]"
                  >
                    <FlaskConical className="h-3 w-3 text-emerald-500" />
                    测试连接
                  </button>
                  <button
                    type="button"
                    onClick={() => openEdit(entry)}
                    className="btn-secondary h-7.5 px-2.5 text-[11px]"
                  >
                    <Edit3 className="h-3 w-3" />
                    编辑
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleDelete(entry)}
                    className={`h-7.5 rounded-lg px-2.5 text-[11px] font-medium transition ${
                      pendingDeleteId === acc.id
                        ? 'bg-rose-600 text-white'
                        : 'text-rose-500 hover:bg-rose-500/10'
                    }`}
                  >
                    <Trash2 className="inline h-3 w-3 mr-1" />
                    {pendingDeleteId === acc.id ? '确认删除' : '删除'}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Create / Edit Self Account Dialog */}
      {statsTarget && (
        <SelfAccountStatsDialog {...statsTarget} onClose={() => setStatsTarget(null)} />
      )}

      {membersTarget && <SelfAccountMembersDialog {...membersTarget} onClose={() => setMembersTarget(null)} />}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingId ? '编辑自建账号' : '添加自建账号'}
        description="凭据仅用于您自己的密钥直连与「优先自建」路由，平台余额 0 扣费"
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4 text-xs">
          <div className="grid grid-cols-2 gap-2.5 sm:gap-3 [&>*]:min-w-0">
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                账号名称
              </label>
              <FormInput
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="例如：我的 OpenAI 账号"
                className="input-field h-9.5 px-3 text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                平台类型
              </label>
              <Select
                size="sm"
                value={platform}
                disabled={oauthBusy}
                onChange={(next) => {
                  if (next === platform) return;
                  resetOAuthDraft();
                  setPlatform(next);
                  const spec = SELF_PLATFORMS.find((p) => p.id === next);
                  if (spec && !editingId && spec.defaultUrl) {
                    setBaseUrl(spec.defaultUrl);
                  }
                  if (!spec?.supportsOAuth) {
                    setAuthType('api_key');
                  }
                }}
                options={SELF_PLATFORMS.map((p) => ({
                  value: p.id,
                  label: p.label,
                  icon: <PlatformIcon platform={p.id} size={14} />,
                }))}
              />
            </div>
          </div>

          <label className="block space-y-1.5 text-neutral-600 dark:text-neutral-300">
            <span className="font-medium">备注（可选）</span>
            <FormTextarea
              value={note}
              onChange={(e) => setNote(e.target.value)}
              rows={2}
              placeholder="例如：团队订阅、用途或续费日期"
              className="input-field min-h-16 resize-y px-3 py-2 text-xs"
            />
          </label>

          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
            <label className="space-y-1.5">
              <span className="block font-medium text-neutral-600 dark:text-neutral-300">优先级</span>
              <FormInput type="number" min={0} step={1} value={accountPriority} onChange={(event) => setAccountPriority(event.target.value)}
                className="input-field h-9 px-3 text-xs" />
              <span className="block text-[11px] text-neutral-500">数字越小越优先</span>
            </label>
            <label className="space-y-1.5">
              <span className="block font-medium text-neutral-600 dark:text-neutral-300">同级权重</span>
              <FormInput type="number" min={1} step={1} value={accountWeight} onChange={(event) => setAccountWeight(event.target.value)}
                className="input-field h-9 px-3 text-xs" />
              <span className="block text-[11px] text-neutral-500">同级流量按权重和空闲并发分配</span>
            </label>
            <label className="space-y-1.5">
              <span className="block font-medium text-neutral-600 dark:text-neutral-300">账号并发上限</span>
              <FormInput type="number" min={1} step={1} value={accountConcurrency} onChange={(event) => setAccountConcurrency(event.target.value)}
                placeholder="不限" className="input-field h-9 px-3 text-xs" />
              <span className="block text-[11px] text-neutral-500">留空表示不限</span>
            </label>
          </div>

          {SELF_PLATFORMS.find((p) => p.id === platform)?.supportsOAuth && (
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                认证方式
              </label>
              <SegmentedControl
                size="sm"
                fullWidth
                value={authType}
                onChange={(v) => setAuthType(v as 'api_key' | 'oauth')}
                options={[
                  { value: 'api_key', label: 'API Key' },
                  { value: 'oauth', label: 'OAuth 授权' },
                ]}
              />
            </div>
          )}

          <div>
            <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
              上游基准 URL
            </label>
            <FormInput
              value={baseUrl}
              readOnly={managesOutbound}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder="https://api.openai.com"
              className="input-field font-mono-num h-9.5 px-3 text-xs"
            />
            {managesOutbound && <p className="mt-1 text-[11px] text-neutral-500">上游地址和出站代理由管理员维护。</p>}
          </div>

          {authType === 'api_key' ? (
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                {editingId ? 'API Key（留空保持不变）' : 'API Key'}
              </label>
              <FormInput
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder="sk-..."
                className="input-field font-mono-num h-9.5 px-3 text-xs"
              />
            </div>
          ) : platform !== 'openai' ? (
            <p className="text-xs text-neutral-500 dark:text-neutral-400">现有 OAuth 凭据随账号保留</p>
          ) : (
            <div className="space-y-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/10 dark:bg-white/[0.03]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium text-neutral-700 dark:text-neutral-200">
                  OAuth 账号认证
                </span>
                <SegmentedControl
                  size="sm"
                  value={oauthMode}
                  onChange={(v) => setOauthMode(v as 'browser' | 'refresh_token' | 'manual')}
                  options={[
                    { value: 'browser', label: '浏览器授权' },
                    { value: 'refresh_token', label: 'Refresh Token' },
                    { value: 'manual', label: '手动导入' },
                  ]}
                />
              </div>

              {oauthMode === 'browser' && (
                <div className="space-y-2">
                  <OAuthBrowserAuthorization
                    providerLabel={SELF_PLATFORMS.find((item) => item.id === platform)?.label ?? ''}
                    authorizationUrl={oauthAuthUrl}
                    callback={oauthCallbackInput}
                    generating={oauthBusy}
                    onGenerate={() => void handleGenOAuth()}
                    onChange={setOauthCallbackInput}
                    onNotify={onNotify}
                  />
                  <div className="flex justify-end">
                    <button
                      type="button"
                      disabled={oauthBusy || !oauthSessionId || !oauthCallbackInput.trim()}
                      onClick={() => void handleExchangeOAuth()}
                      className="btn-primary h-8.5 px-3 text-[11px]"
                    >
                      换取令牌
                    </button>
                  </div>
                </div>
              )}

              {oauthMode === 'refresh_token' && (
                <div className="space-y-2">
                  <div className="flex gap-2">
                    <FormInput
                      type="password"
                      value={oauthRefresh}
                      onChange={(e) => setOauthRefresh(e.target.value)}
                      placeholder="粘贴 Refresh Token 一键换取 Access Token"
                      className="input-field font-mono-num h-8.5 flex-1 px-2.5 text-[11px]"
                    />
                    <button
                      type="button"
                      disabled={oauthBusy || !oauthRefresh.trim()}
                      onClick={() => void handleExchangeRefreshToken()}
                      className="btn-primary h-8.5 px-3 text-[11px] disabled:opacity-50"
                    >
                      {oauthBusy ? '兑换中...' : '立即兑换'}
                    </button>
                  </div>
                </div>
              )}

              {oauthMode === 'manual' && (
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <FormInput
                    type="password"
                    value={oauthAccess}
                    onChange={(e) => setOauthAccess(e.target.value)}
                    placeholder="Access Token"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <FormInput
                    type="password"
                    value={oauthRefresh}
                    onChange={(e) => setOauthRefresh(e.target.value)}
                    placeholder="Refresh Token"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <FormInput
                    value={oauthAccountId}
                    onChange={(e) => setOauthAccountId(e.target.value)}
                    placeholder="Account ID / ChatGPT Account ID"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <FormInput
                    value={oauthTokenUrl}
                    onChange={(e) => setOauthTokenUrl(e.target.value)}
                    placeholder="Token 刷新地址"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                </div>
              )}

              {(oauthAccess || oauthExpiresAt) && (
                <div className="flex flex-wrap items-center gap-2 text-[11px] text-emerald-600 dark:text-emerald-400">
                  <span>✓ OAuth 凭据就绪</span>
                  {oauthEmail && <span className="text-neutral-500">{oauthEmail}</span>}
                  {oauthPlanType && (
                    <span className="rounded bg-violet-500/12 px-1.5 py-0.5 text-[10px] uppercase text-violet-600 dark:text-violet-300">
                      {oauthPlanType}
                    </span>
                  )}
                  {oauthSubExpiresAt && (
                    <span className="font-mono-num text-emerald-700 dark:text-emerald-300">
                      订阅到期：{new Date(oauthSubExpiresAt).toLocaleDateString('zh-CN')}
                    </span>
                  )}
                  {oauthExpiresAt && (
                    <span className="font-mono-num text-neutral-500">
                      令牌：{new Date(oauthExpiresAt * 1000).toLocaleString('zh-CN')}
                    </span>
                  )}
                </div>
              )}
            </div>
          )}

          <div className="space-y-2.5 rounded-xl border border-neutral-200/80 bg-[#F8F9FA]/60 p-3.5 dark:border-white/10 dark:bg-white/[0.02]">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2.5">
                <Switch
                  size="sm"
                  checked={restrictModels}
                  onChange={(on) => {
                    setRestrictModels(on);
                    if (!on) setSelectedAllowedModels([]);
                  }}
                />
                <span className="font-medium text-neutral-700 dark:text-neutral-200">
                  限制允许模型白名单
                </span>
              </div>
              <button
                type="button"
                disabled={fetchingModels}
                onClick={() => void handleFetchModels()}
                className="btn-secondary h-8 px-2.5 text-[11px]"
              >
                <Cpu className="h-3 w-3 text-emerald-500" />
                {fetchingModels ? '拉取中...' : '拉取上游模型'}
              </button>
            </div>

            {selectableModels.length > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="relative min-w-[180px] flex-1">
                  <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3 w-3 -translate-y-1/2 text-neutral-400" />
                  <FormInput
                    value={modelSearch}
                    onChange={(e) => setModelSearch(e.target.value)}
                    placeholder="搜索已拉取的模型..."
                    className="input-field h-8 pl-7 text-[11px]"
                  />
                </div>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      setRestrictModels(true);
                      setSelectedAllowedModels(selectableModels);
                    }}
                    className="btn-secondary h-8 px-2.5 text-[11px]"
                  >
                    全选
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setRestrictModels(true);
                      setSelectedAllowedModels((prev) =>
                        selectableModels.filter((m) => !prev.includes(m)),
                      );
                    }}
                    className="btn-secondary h-8 px-2.5 text-[11px]"
                  >
                    反选
                  </button>
                  <button
                    type="button"
                    onClick={() => setSelectedAllowedModels([])}
                    className="btn-secondary h-8 px-2.5 text-[11px]"
                  >
                    清空
                  </button>
                </div>
              </div>
            )}

            <div className="flex flex-wrap gap-1.5 max-h-36 overflow-y-auto pt-0.5">
              {filteredModels.map((m) => {
                const checked = restrictModels && selectedAllowedModels.includes(m);
                return (
                  <button
                    key={m}
                    type="button"
                    onClick={() => {
                      setRestrictModels(true);
                      setSelectedAllowedModels((prev) =>
                        prev.includes(m) ? prev.filter((x) => x !== m) : [...prev, m],
                      );
                    }}
                    className={`inline-flex items-center gap-1 rounded-lg border px-2 py-1 font-mono text-[11px] transition ${
                      checked
                        ? 'border-emerald-500/60 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                        : 'border-neutral-200/80 bg-white/70 text-neutral-600 hover:border-emerald-500/40 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300'
                    }`}
                  >
                    <ModelIcon model={m} size={12} />
                    {checked && <Check className="h-3 w-3" />}
                    {m}
                  </button>
                );
              })}
              {filteredModels.length === 0 && (
                <span className="text-[11px] text-neutral-400">
                  点击「拉取上游模型」即可勾选所需模型，或在下方手动添加
                </span>
              )}
            </div>

            <div className="flex gap-2">
              <FormInput
                value={customModelDraft}
                onChange={(e) => setCustomModelDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && customModelDraft.trim()) {
                    e.preventDefault();
                    const added = customModelDraft.trim();
                    setRestrictModels(true);
                    setSelectedAllowedModels((prev) =>
                      prev.includes(added) ? prev : [...prev, added],
                    );
                    setCustomModelDraft('');
                  }
                }}
                placeholder="手动输入模型 ID 后点击添加..."
                className="input-field font-mono-num h-8 flex-1 px-2.5 text-[11px]"
              />
              <button
                type="button"
                onClick={() => {
                  const added = customModelDraft.trim();
                  if (!added) return;
                  setRestrictModels(true);
                  setSelectedAllowedModels((prev) =>
                    prev.includes(added) ? prev : [...prev, added],
                  );
                  setCustomModelDraft('');
                }}
                className="btn-secondary h-8 px-3 text-[11px]"
              >
                添加模型
              </button>
            </div>
            {restrictModels && (
              <div className="text-[10px] text-emerald-600 dark:text-emerald-400">
                已选中 {selectedAllowedModels.length} 个允许模型（仅限白名单模型走此账号）
              </div>
            )}
          </div>

          <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/10">
            <div>
              <div>标记上游支持 Responses WebSocket</div>
              <div className="text-[11px] text-neutral-400">
                允许通过 WebSocket 持久连接调用 `/v1/responses`（默认开启）
              </div>
            </div>
            <Switch size="sm" checked={responsesWs} onChange={setResponsesWs} />
          </div>

          {platform === 'openai' && authType === 'oauth' && <OAuthServiceTierSelect value={codexServiceTier} onChange={setCodexServiceTier} />}

          {platform === 'openai' && authType === 'oauth' && (
            <div className="flex items-center justify-between gap-3 rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/10">
              <span>压缩 Codex HTTP 请求（zstd）</span>
              <Switch size="sm" checked={codexCompression} onChange={setCodexCompression} />
            </div>
          )}

          <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/10">
            <span>启用该自建账号</span>
            <Switch size="sm" checked={enabled} onChange={setEnabled} />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setModalOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleSave()}
              className="btn-primary h-9 px-4 text-xs disabled:opacity-50"
            >
              {saving ? '保存中...' : '保存账号'}
            </button>
          </div>
        </div>
      </Dialog>

      {testTarget && (
        <ChannelTestModal
          selfAccount
          account={testTarget}
          open
          accountLabel="自建账号"
          onClose={() => setTestTarget(null)}
          onProbed={() => void load(true)}
          onNotify={onNotify}
          testConnection={testUserSelfAccountConnection}
          fetchModels={(id) => fetchUserAccountModels({ account_id: id })}
        />
      )}
    </div>
  );
}
