import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Activity,
  Check,
  CheckCircle2,
  Copy,
  Cpu,
  Edit3,
  ExternalLink,
  FlaskConical,
  KeyRound,
  Loader2,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Trash2,
} from 'lucide-react';
import { AccountUsageWindow } from '../components/AccountUsageWindow';
import { ModelIcon } from '../components/ModelIcon';
import { PlatformIcon } from '../components/PlatformIcon';
import { SelfAccountStatsDialog } from '../components/SelfAccountStatsDialog';
import { Dialog } from '../components/ui/Dialog';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import {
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
import { PROTOCOL_SHORT_LABELS } from '../lib/format';
import type { AccountTestResult, AccountWithHealth, Protocol } from '../lib/types';

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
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
    supportsOAuth: true,
  },
  {
    id: 'deepseek',
    label: 'DeepSeek',
    defaultUrl: 'https://api.deepseek.com',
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
  const [items, setItems] = useState<AccountWithHealth[]>([]);
  const [loading, setLoading] = useState(true);
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const [statsTarget, setStatsTarget] = useState<{ id: string; name: string } | null>(null);

  // Add/Edit Dialog
  const [modalOpen, setModalOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [platform, setPlatform] = useState('openai');
  const [authType, setAuthType] = useState<'api_key' | 'oauth'>('api_key');
  const [baseUrl, setBaseUrl] = useState('https://api.openai.com');
  const [apiKey, setApiKey] = useState('');
  const [oauthMode, setOauthMode] = useState<'browser' | 'refresh_token' | 'manual'>('browser');
  const [oauthSessionId, setOauthSessionId] = useState('');
  const [oauthAuthUrl, setOauthAuthUrl] = useState('');
  const [oauthCallbackInput, setOauthCallbackInput] = useState('');
  const [oauthAccess, setOauthAccess] = useState('');
  const [oauthRefresh, setOauthRefresh] = useState('');
  const [oauthExpiresAt, setOauthExpiresAt] = useState<number | null>(null);
  const [oauthAccountId, setOauthAccountId] = useState('');
  const [oauthTokenUrl, setOauthTokenUrl] = useState('');
  const [oauthClientId, setOauthClientId] = useState('');
  const [oauthEmail, setOauthEmail] = useState('');
  const [oauthPlanType, setOauthPlanType] = useState('');
  const [oauthSubExpiresAt, setOauthSubExpiresAt] = useState<string | null>(null);
  const [oauthBusy, setOauthBusy] = useState(false);
  const [restrictModels, setRestrictModels] = useState(false);
  const [selectedAllowedModels, setSelectedAllowedModels] = useState<string[]>([]);
  const [modelSearch, setModelSearch] = useState('');
  const [customModelDraft, setCustomModelDraft] = useState('');
  const [upstreamModels, setUpstreamModels] = useState<string[]>([]);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [responsesWs, setResponsesWs] = useState(true);
  const [enabled, setEnabled] = useState(true);
  const [saving, setSaving] = useState(false);

  // Test Modal
  const [testTarget, setTestTarget] = useState<AccountWithHealth | null>(null);
  const [testMode, setTestMode] = useState<'chat' | 'responses' | 'image' | 'anthropic' | 'gemini' | 'protocol'>('chat');
  const [testModel, setTestModel] = useState('');
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<AccountTestResult | null>(null);

  const load = useCallback(async (silent = false) => {
    if (!silent) {
      setLoading(true);
    }
    try {
      setItems(await listUserSelfAccounts());
    } catch (e) {
      if (!silent) {
        onNotify(normalizeErrorMessage((e as Error).message), 'error');
      }
    } finally {
      if (!silent) {
        setLoading(false);
      }
    }
  }, [onNotify]);

  useEffect(() => {
    void load();
  }, [load]);

  const hasOAuthAccounts = items.some(
    (item) =>
      item.account.credential_kind?.startsWith('oauth') ||
      item.account.account_type === 'oauth',
  );

  useEffect(() => {
    if (!hasOAuthAccounts) return;
    const id = window.setInterval(() => {
      void load(true);
    }, 60_000);
    return () => window.clearInterval(id);
  }, [hasOAuthAccounts, load]);

  useEffect(() => {
    if (!pendingDeleteId) return;
    const t = window.setTimeout(() => setPendingDeleteId(null), 3500);
    return () => window.clearTimeout(t);
  }, [pendingDeleteId]);

  function openCreate() {
    setEditingId(null);
    setName('');
    setPlatform('openai');
    setAuthType('api_key');
    setOauthMode('browser');
    setBaseUrl('https://api.openai.com');
    setApiKey('');
    setOauthSessionId('');
    setOauthAuthUrl('');
    setOauthCallbackInput('');
    setOauthAccess('');
    setOauthRefresh('');
    setOauthExpiresAt(null);
    setOauthAccountId('');
    setOauthTokenUrl('');
    setOauthClientId('');
    setOauthEmail('');
    setOauthPlanType('');
    setOauthSubExpiresAt(null);
    setRestrictModels(false);
    setSelectedAllowedModels([]);
    setModelSearch('');
    setCustomModelDraft('');
    setUpstreamModels([]);
    setResponsesWs(true);
    setEnabled(true);
    setModalOpen(true);
  }

  function openEdit(entry: AccountWithHealth) {
    const acc = entry.account;
    setEditingId(acc.id);
    setName(acc.name);
    setPlatform(acc.platform || 'openai');
    setAuthType(acc.credential_kind.startsWith('oauth') ? 'oauth' : 'api_key');
    setOauthMode('browser');
    setBaseUrl(acc.runtime.endpoint.base_url || '');
    setApiKey('');
    setOauthSessionId('');
    setOauthAuthUrl('');
    setOauthCallbackInput('');
    setOauthAccess('');
    setOauthRefresh('');
    setOauthExpiresAt(entry.oauth_expires_at ?? null);
    setOauthAccountId('');
    setOauthTokenUrl('');
    setOauthClientId('');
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

  async function handleGenOAuth() {
    setOauthBusy(true);
    try {
      const res = await generateUserOAuthUrl({ platform });
      setOauthSessionId(res.session_id);
      setOauthAuthUrl(res.auth_url);
      setOauthTokenUrl(res.token_url);
      setOauthClientId(res.client_id);
      if (res.default_base_url && (!editingId || baseUrl === 'https://api.openai.com' || baseUrl === 'https://api.anthropic.com')) {
        setBaseUrl(res.default_base_url);
      }
      onNotify('授权链接已生成，请在浏览器中完成授权后粘贴回调链接或 Code', 'info');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setOauthBusy(false);
    }
  }

  async function handleExchangeOAuth() {
    if (!oauthSessionId || !oauthCallbackInput.trim()) {
      onNotify('请先生成授权链接并粘贴回调 URL / Code', 'error');
      return;
    }
    setOauthBusy(true);
    try {
      const tok = await exchangeUserOAuthCode({
        session_id: oauthSessionId,
        callback_input: oauthCallbackInput.trim(),
      });
      setOauthAccess(tok.access_token);
      setOauthRefresh(tok.refresh_token);
      setOauthExpiresAt(tok.expires_at_epoch_secs);
      setOauthAccountId(tok.account_id || '');
      setOauthTokenUrl(tok.token_url);
      setOauthClientId(tok.client_id);
      setOauthEmail(tok.email || '');
      setOauthPlanType(tok.plan_type || '');
      setOauthSubExpiresAt(tok.subscription_expires_at ?? null);
      if (tok.default_base_url && (!editingId || baseUrl === 'https://api.openai.com')) {
        setBaseUrl(tok.default_base_url);
      }
      onNotify('OAuth 授权交换成功', 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setOauthBusy(false);
    }
  }

  async function handleExchangeRefreshToken() {
    if (!oauthRefresh.trim()) {
      onNotify('请先填写 Refresh Token', 'error');
      return;
    }
    setOauthBusy(true);
    try {
      const tok = await refreshUserOAuthToken({
        platform,
        refresh_token: oauthRefresh.trim(),
      });
      setOauthAccess(tok.access_token);
      setOauthRefresh(tok.refresh_token);
      setOauthExpiresAt(tok.expires_at_epoch_secs);
      setOauthAccountId(tok.account_id || '');
      setOauthTokenUrl(tok.token_url);
      setOauthClientId(tok.client_id);
      setOauthEmail(tok.email || '');
      setOauthPlanType(tok.plan_type || '');
      setOauthSubExpiresAt(tok.subscription_expires_at ?? null);
      if (tok.default_base_url && (!editingId || baseUrl === 'https://api.openai.com')) {
        setBaseUrl(tok.default_base_url);
      }
      onNotify('Refresh Token 兑换登录成功', 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setOauthBusy(false);
    }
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
    const spec = SELF_PLATFORMS.find((p) => p.id === platform) ?? SELF_PLATFORMS[4];
    let credential: Record<string, unknown> | undefined;
    if (authType === 'oauth') {
      if (oauthAccess.trim()) {
        const provider =
          platform === 'anthropic'
            ? 'claude'
            : platform === 'gemini'
              ? 'gemini'
              : 'chat_gpt_codex';
        credential = {
          kind: 'oauth',
          provider,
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
        platform,
        account_type: authType,
        role: 'primary',
        priority: 0,
        weight: 100,
        base_url: baseUrl.trim(),
        enabled_protocols: defaultProtocols,
        allowed_models: allowedModels,
        upstream_models: upstreamModels,
        responses_websocket: responsesWs,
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

  async function handleDelete(entry: AccountWithHealth) {
    if (pendingDeleteId !== entry.account.id) {
      setPendingDeleteId(entry.account.id);
      return;
    }
    setPendingDeleteId(null);
    try {
      await deleteUserSelfAccount(entry.account.id);
      onNotify(`已删除自建账号「${entry.account.name}」`, 'info');
      await load();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function runTest() {
    if (!testTarget) return;
    setTesting(true);
    setTestResult(null);
    try {
      const res = await testUserSelfAccountConnection(testTarget.account.id, {
        mode: testMode,
        model: testModel.trim() || undefined,
      });
      setTestResult(res);
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setTesting(false);
    }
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

      {items.length === 0 ? (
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
            const acc = entry.account;
            const enabledFlag = acc.enabled ?? true;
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
                        <div className="font-mono-num mt-0.5 truncate text-[11px] text-neutral-400">
                          {acc.runtime.endpoint.base_url}
                        </div>
                      </div>
                    </div>
                    <Switch
                      size="sm"
                      checked={enabledFlag}
                      onChange={() => void handleToggle(entry)}
                    />
                  </div>

                  <div className="mt-3.5 flex flex-wrap items-center gap-1.5">
                    <span className="rounded bg-cyan-500/12 px-2 py-0.5 text-[10px] font-medium text-cyan-700 dark:text-cyan-300">
                      {acc.credential_kind.startsWith('oauth') ? 'OAuth 授权' : 'API Key'}
                    </span>
                    <span className="rounded bg-neutral-100 px-2 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                      模型 {acc.allowed_models?.length ? acc.allowed_models.length : acc.upstream_models?.length || '全部'}
                    </span>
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

                  <div className="mt-3">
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
                  </div>
                </div>

                <div className="mt-4 flex flex-wrap items-center justify-end gap-1.5 border-t border-neutral-200/70 pt-3 dark:border-white/8">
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
                    onClick={() => {
                      const isCodex = (acc.runtime.endpoint.base_url || '')
                        .toLowerCase()
                        .includes('/backend-api/codex');
                      const nonImage = (acc.upstream_models || []).find(
                        (m) =>
                          !/gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(
                            m,
                          ),
                      );
                      setTestTarget(entry);
                      setTestMode(isCodex ? 'responses' : 'chat');
                      setTestModel(nonImage || (isCodex ? 'gpt-5.4' : acc.upstream_models?.[0] || ''));
                      setTestResult(null);
                    }}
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

      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingId ? '编辑自建账号' : '添加自建账号'}
        description="凭据仅用于您自己的密钥直连与「优先自建」路由，平台余额 0 扣费"
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4 text-xs">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                账号名称
              </label>
              <input
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="例如：我的 Claude Pro"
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
                onChange={(next) => {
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
            <input
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder="https://api.openai.com"
              className="input-field font-mono-num h-9.5 px-3 text-xs"
            />
          </div>

          {authType === 'api_key' ? (
            <div>
              <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                {editingId ? 'API Key（留空保持不变）' : 'API Key'}
              </label>
              <input
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder="sk-..."
                className="input-field font-mono-num h-9.5 px-3 text-xs"
              />
            </div>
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
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] text-neutral-500">
                      第一步：生成官方 PKCE 授权链接并登录，完成后粘贴回调 URL 或 Code
                    </span>
                    <button
                      type="button"
                      disabled={oauthBusy}
                      onClick={() => void handleGenOAuth()}
                      className="btn-secondary h-8 px-3 text-[11px]"
                    >
                      {oauthBusy ? <Loader2 className="h-3 w-3 animate-spin" /> : <ShieldCheck className="h-3 w-3 text-emerald-500" />}
                      生成授权链接
                    </button>
                  </div>
                  {oauthAuthUrl && (
                    <div className="flex flex-wrap items-center gap-2">
                      <a
                        href={oauthAuthUrl}
                        target="_blank"
                        rel="noreferrer"
                        className="inline-flex items-center gap-1 text-[11px] font-medium text-sky-600 hover:underline dark:text-sky-400"
                      >
                        <ExternalLink className="h-3 w-3" />
                        打开官方授权页完成登录
                      </a>
                      <button
                        type="button"
                        className="btn-secondary h-7 px-2.5 text-[11px]"
                        onClick={async () => {
                          try {
                            await navigator.clipboard.writeText(oauthAuthUrl);
                            onNotify('授权链接已复制', 'success');
                          } catch {
                            onNotify('无法读取剪贴板权限，可右键复制授权链接', 'error');
                          }
                        }}
                      >
                        <Copy className="h-3 w-3" />
                        复制链接
                      </button>
                    </div>
                  )}
                  <div className="flex gap-2">
                    <input
                      value={oauthCallbackInput}
                      onChange={(e) => setOauthCallbackInput(e.target.value)}
                      placeholder="粘贴授权成功后的完整回调链接或 Code#State"
                      className="input-field font-mono-num h-8.5 flex-1 px-2.5 text-[11px]"
                    />
                    <button
                      type="button"
                      disabled={oauthBusy || !oauthSessionId}
                      onClick={() => void handleExchangeOAuth()}
                      className="btn-primary h-8.5 px-3 text-[11px] disabled:opacity-50"
                    >
                      换取令牌
                    </button>
                  </div>
                </div>
              )}

              {oauthMode === 'refresh_token' && (
                <div className="space-y-2">
                  <div className="flex gap-2">
                    <input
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
                  <input
                    type="password"
                    value={oauthAccess}
                    onChange={(e) => setOauthAccess(e.target.value)}
                    placeholder="Access Token"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <input
                    type="password"
                    value={oauthRefresh}
                    onChange={(e) => setOauthRefresh(e.target.value)}
                    placeholder="Refresh Token"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <input
                    value={oauthAccountId}
                    onChange={(e) => setOauthAccountId(e.target.value)}
                    placeholder="Account ID / ChatGPT Account ID"
                    className="input-field font-mono-num h-8.5 px-2.5 text-[11px]"
                  />
                  <input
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
                  <input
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
              <input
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
              <div>支持 Responses WebSocket 透传</div>
              <div className="text-[11px] text-neutral-400">
                允许通过 WebSocket 持久连接调用 `/v1/responses`（默认开启）
              </div>
            </div>
            <Switch size="sm" checked={responsesWs} onChange={setResponsesWs} />
          </div>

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

      {/* Test Connection Modal */}
      <Dialog
        open={Boolean(testTarget)}
        onClose={() => setTestTarget(null)}
        title={`连接测试 · ${testTarget?.account.name || ''}`}
        maxWidthClass="max-w-md"
      >
        {testTarget && (
          <div className="space-y-4 text-xs">
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                  测试模式
                </label>
                <Select
                  size="sm"
                  value={testMode}
                  onChange={(v) => setTestMode(v as typeof testMode)}
                  options={[
                    { value: 'chat', label: 'Chat Completions' },
                    { value: 'responses', label: 'Responses API' },
                    { value: 'image', label: '图像生成 (Images)' },
                    { value: 'anthropic', label: 'Anthropic Messages' },
                    { value: 'gemini', label: 'Gemini GenAI' },
                    { value: 'protocol', label: '自动协议探测' },
                  ]}
                />
              </div>
              <div>
                <label className="mb-1.5 block font-medium text-neutral-600 dark:text-neutral-300">
                  测试模型
                </label>
                <input
                  value={testModel}
                  onChange={(e) => setTestModel(e.target.value)}
                  placeholder="留空自动挑选"
                  className="input-field font-mono-num h-9 px-2.5 text-xs"
                />
              </div>
            </div>
            {testResult && (
              <div
                className={`rounded-xl border p-3 text-[11px] ${
                  testResult.ok
                    ? 'border-emerald-500/30 bg-emerald-500/8 text-emerald-700 dark:text-emerald-300'
                    : 'border-rose-500/30 bg-rose-500/8 text-rose-700 dark:text-rose-300'
                }`}
              >
                <div className="font-semibold">
                  {testResult.ok ? '✓ 连接正常' : '✕ 测试失败'} · 耗时 {testResult.latency_ms}ms
                </div>
                {testResult.output_text && (
                  <div className="mt-1 line-clamp-3 text-neutral-600 dark:text-neutral-300">
                    {testResult.output_text}
                  </div>
                )}
                {testResult.error && <div className="mt-1">{testResult.error}</div>}
              </div>
            )}
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setTestTarget(null)}
                className="btn-secondary h-8.5 px-3.5 text-xs"
              >
                关闭
              </button>
              <button
                type="button"
                disabled={testing}
                onClick={() => void runTest()}
                className="btn-primary h-8.5 px-4 text-xs"
              >
                {testing ? '测试中...' : '开始测试'}
              </button>
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}
