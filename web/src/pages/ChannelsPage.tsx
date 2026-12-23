import { protocolModesLabel, ResponsesFallbackBadge } from '../components/ModelProtocolBadges';
import { FingerprintMonitorStatus } from '../components/FingerprintMonitorStatus';
import { AccountRecoveryButton } from '../components/AccountRecoveryButton';
import { AccountAssignmentDialog } from '../components/AccountAssignmentDialog';
import { OAuthServiceTierSelect } from '../components/OAuthServiceTierSelect';
import { oauthTokenFields, useOAuthDraft } from '../lib/oauthDraft';
import type { OAuthTokenExchangeResult } from '../lib/api';
import { paginate } from '../lib/pagination';
import { useEffect, useMemo, useRef, useState } from 'react';
import { deleteSelected, scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import { schedulingStatus, useAccountStatusClock } from '../lib/accountStatus';
import { createPortal } from 'react-dom';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  Coins,
  CalendarClock,
  Copy,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  FileJson,
  Globe,
  Info,
  KeyRound,
  Loader2,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Radar,
  RefreshCw,
  Search,
  Server,
  ShieldAlert,
  Sparkles,
  Trash2,
  Upload,
  Wallet,
} from 'lucide-react';
import { AccountUsageWindow, BalanceUsageWindows } from '../components/AccountUsageWindow';
import { AntigravityAccountUsage, AntigravityUsageCard } from '../components/AntigravityUsageCard';
import { ProxySelect } from '../components/ProxySelect';
import { ChannelTestModal } from '../components/ChannelTestModal';
import { ChannelMonthlyCost } from '../components/ChannelMonthlyCost';
import { ModelIcon } from '../components/ModelIcon';
import {
  getPlatformSpec,
  PLATFORM_CATALOG,
  PlatformIcon,
  platformDisplayName,
  resolvePlatformKey,
  type AccountTypeSpec,
  type PlatformKey,
} from '../components/PlatformIcon';
import { Checkbox } from '../components/ui/Checkbox';
import { ConfirmDialog } from '../components/ui/ConfirmDialog';
import { Dialog } from '../components/ui/Dialog';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import { Tooltip } from '../components/ui/Tooltip';
import {
  batchAccounts,
  clearAccountStatus,
  deleteAccount,
  duplicateAccount,
  exchangeOAuthCode,
  exportAccounts,
  fetchAccountModels,
  generateOAuthUrl,
  getAccountCostSettings,
  getAccountStats,
  getAccountResetCredits,
  importAccounts,
  normalizeErrorMessage,
  pollOpenDesignAuthorization,
  probeAccountBalance,
  probeAccountProtocols,
  probeAccountUsage,
  probeAllAccountBalances,
  refreshAccountOAuth,
  refreshOAuthToken,
  replaceAccountOAuth,
  saveAccountCostSettings,
  setAccountBalanceProbe,
  startOpenDesignAuthorization,
  updateAccountProxy,
  upsertAccount,
} from '../lib/api';
import { formatCnyShort, formatCompactTokens, formatMultiplier, formatPercent, PROTOCOL_SHORT_LABELS } from '../lib/format';
import { SubscriptionCosts } from '../components/SubscriptionCosts';
import type {
  AccountAdminRecord,
  AccountCostSettings,
  AccountUsageStats,
  AccountWithHealth,
  BalanceProbeConfig,
  BalanceProbeResult,
  GroupConfig,
  ModelPriceRule,
  Protocol,
  ProxyPoolState,
  SaveAccountCostSettings,
  TempUnschedulableRule,
} from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';
import { OAuthBrowserAuthorization } from '../components/OAuthBrowserAuthorization';

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  groups: GroupConfig[];
  accounts: AccountWithHealth[];
  prices: ModelPriceRule[];
  proxiesState: ProxyPoolState;
  initialGroupFilter?: string;
  onConsumeInitialGroupFilter?: () => void;
  onRefresh: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

type BalancePreset = 'general' | 'deepseek' | 'kimi' | 'newapi' | 'sub2api' | 'a6api' | 'command_code' | 'open_design' | 'custom';
type OAuthAddMethod = 'browser' | 'refresh_token' | 'token' | 'codex_json';

const channelNameOrder = new Intl.Collator('en-US');

function isUserOwnedChannel({ account, owner_tenant_id }: AccountWithHealth) {
  return Boolean(owner_tenant_id ?? account.owner_tenant_id);
}

function ChannelGroupBadge({ group }: { group: GroupConfig }) {
  return (
    <span className="inline-flex items-center gap-1 rounded-md border border-neutral-200/80 px-1.5 py-0.5 text-[10px] text-neutral-700 dark:border-white/10 dark:text-neutral-200">
      <PlatformIcon platform={group.category} size={11} />
      {group.name}
    </span>
  );
}

function ChannelGroupOverflow({ groups }: { groups: GroupConfig[] }) {
  const hiddenGroups = groups.slice(2);
  if (!hiddenGroups.length) return null;

  return (
    <Tooltip
      className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300"
      content={
        <ul className="flex flex-wrap gap-1">
          {hiddenGroups.map((group) => (
            <li key={group.id} className="min-w-0">
              <ChannelGroupBadge group={group} />
            </li>
          ))}
        </ul>
      }
    >
      +{hiddenGroups.length}
    </Tooltip>
  );
}

function formatBalanceAmount(amount: number, currency?: string) {
  const magnitude = Math.abs(amount);
  const number = magnitude !== 0 && magnitude < 0.005 ? String(magnitude) : magnitude.toFixed(2);
  const symbol = currency === 'USD' ? '$' : currency === 'CNY' ? '¥' : '';
  return `${amount < 0 ? '-' : ''}${symbol}${number}`;
}

function ChannelBalance({ account }: { account: AccountAdminRecord }) {
  if (!account.balance_probe) return null;
  const balance = account.last_balance;
  const amount = balance?.remaining ?? balance?.limit;
  const low = amount != null && account.balance_probe?.low_balance_threshold != null
    && amount < account.balance_probe.low_balance_threshold;
  const display = balance?.unlimited ? '∞' : amount == null ? '—' : formatBalanceAmount(amount, balance?.currency);
  const hint = account.last_balance_error || (display === '—' ? balance ? '上游未返回余额' : '尚未获取余额' : '上游余额');
  return (
    <Tooltip content={hint}>
      <span aria-label={`上游余额 ${display}`}
        className={`font-mono-num inline-flex items-center gap-1 text-[11px] font-medium ${low || account.last_balance_error ? 'text-rose-500' : 'text-neutral-600 dark:text-neutral-300'}`}>
        <Wallet aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />{display}
      </span>
    </Tooltip>
  );
}

function ChannelIdentity({ row, onAssign }: { row: AccountWithHealth; onAssign: () => void }) {
  const { account } = row;
  const platform = getPlatformSpec(account.platform || 'custom');
  const memberCount = account.member_tenant_ids?.length ?? 0;
  return (
    <div className="min-w-0 flex-1">
      <Tooltip content={account.name} truncate className="font-semibold text-neutral-900 dark:text-neutral-50">
        {account.name}
      </Tooltip>
      <div className="mt-1 flex flex-wrap items-center gap-1 text-[10px] font-medium">
        <span className={`rounded px-1.5 py-0.5 ${platform.badgeCls}`}>{platformDisplayName(platform.id)}</span>
        {isUserOwnedChannel(row) && (
          <button type="button" onClick={onAssign} aria-label={`设置账号归属 · ${account.name}`}
            className="max-w-full wrap-anywhere rounded bg-cyan-500/12 px-1.5 py-0.5 text-left text-cyan-700 transition hover:bg-cyan-500/20 dark:text-cyan-300">
            自建{row.owner_username ? ` · ${row.owner_username}` : ''}{memberCount > 0 ? ` +${memberCount}` : ''}
          </button>
        )}
        <span className={`rounded px-1.5 py-0.5 ${account.role === 'primary'
          ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
          : 'bg-sky-500/10 text-sky-600 dark:text-sky-400'}`}>
          {account.role === 'primary' ? '主' : '备'}·P{account.priority}
        </span>
      </div>
      {account.note && <Tooltip content={account.note} truncate className="mt-0.5 text-[11px] text-neutral-400">{account.note}</Tooltip>}
      <ChannelSubscription account={row} />
      <FingerprintMonitorStatus monitor={account.fingerprint_monitor} />
    </div>
  );
}

function ChannelSubscription({ account }: { account: AccountWithHealth }) {
  const balance = account.account.last_balance;
  const email = account.oauth_email || balance?.account_email;
  const plan = account.oauth_plan_type;
  const expiresAt = account.oauth_subscription_expires_at ?? balance?.subscription_expires_at;
  const periodEnd = balance?.subscription_period_end;
  const dateValue = expiresAt ?? periodEnd;
  const date = dateValue ? new Date(dateValue) : null;
  const expiry = date && Number.isFinite(date.getTime()) ? date : null;
  if (!email && !plan && !expiry) return null;
  const expired = Boolean(expiresAt && expiry && expiry.getTime() <= Date.now());
  return (
    <div className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[10px]">
      {email && <span className="max-w-full text-neutral-500 [overflow-wrap:anywhere] md:truncate dark:text-neutral-400" title={email}>{email}</span>}
      {plan && <span className="rounded bg-violet-500/12 px-1.5 font-medium uppercase text-violet-600 dark:text-violet-300">{plan}</span>}
      {expiry && (
        <span className={`font-mono-num inline-flex items-center gap-1 ${expired ? 'text-rose-500' : 'text-neutral-500 dark:text-neutral-400'}`}>
          <CalendarClock className="h-3 w-3" />
          {expiresAt ? expired ? '订阅已到期' : '订阅到期' : '本期至'} {expiry.toLocaleDateString('sv-SE')}
        </span>
      )}
    </div>
  );
}

function buildBalancePreset(preset: BalancePreset): BalanceProbeConfig {
  switch (preset) {
    case 'open_design':
      return {
        url_template: 'https://amr-api.open-design.ai/api/v1/workspaces/current',
        method: 'GET',
        extra_headers: [],
        unit_divisor: 1,
        template: 'open_design',
        interval_secs: 300,
        low_balance_threshold: null,
      };
    case 'command_code':
      return {
        url_template: 'https://api.commandcode.ai/alpha/billing/credits',
        method: 'GET',
        extra_headers: [],
        unit_divisor: 1,
        template: 'command_code',
        interval_secs: 300,
        low_balance_threshold: null,
      };
    case 'deepseek':
      return {
        url_template: '{{baseUrl}}/user/balance',
        method: 'GET',
        extra_headers: [['Authorization', 'Bearer {{apiKey}}']],
        used_path: '',
        limit_path: '',
        remaining_path: 'balance_infos.0.total_balance',
        unit_divisor: 1,
        template: 'deepseek',
        interval_secs: 300,
        low_balance_threshold: 1,
      };
    case 'kimi':
      return {
        url_template: '{{baseUrl}}/v1/users/me/balance',
        method: 'GET',
        extra_headers: [['Authorization', 'Bearer {{apiKey}}']],
        used_path: '',
        limit_path: '',
        remaining_path: 'data.available_balance',
        unit_divisor: 1,
        template: 'kimi',
        interval_secs: 300,
        low_balance_threshold: 1,
      };
    case 'newapi':
      return {
        url_template: '{{baseUrl}}/api/user/self',
        method: 'GET',
        extra_headers: [['Authorization', 'Bearer {{accessToken}}']],
        used_path: 'data.used_quota',
        limit_path: '',
        remaining_path: 'data.quota',
        unit_divisor: 500000,
        template: 'newapi',
        interval_secs: 300,
        low_balance_threshold: 1,
      };
    case 'a6api':
      return {
        url_template: 'https://a6api.vip/api/user/self',
        method: 'GET',
        extra_headers: [],
        used_path: 'data.used_quota',
        remaining_path: 'data.quota',
        unit_divisor: 1,
        template: 'a6api',
        interval_secs: 300,
        low_balance_threshold: null,
        follow_upstream_multiplier: false,
      };
    case 'sub2api':
      return {
        url_template: '{{baseUrl}}/v1/usage',
        method: 'GET',
        extra_headers: [['Authorization', 'Bearer {{apiKey}}']],
        used_path: 'quota.used',
        limit_path: 'quota.limit',
        remaining_path: 'remaining',
        unit_divisor: 1,
        template: 'sub2api',
        interval_secs: 300,
        low_balance_threshold: 1,
      };
    case 'general':
    default:
      return {
        url_template: '{{baseUrl}}/v1/dashboard/billing/subscription',
        method: 'GET',
        extra_headers: [['Authorization', 'Bearer {{apiKey}}']],
        used_path: '',
        limit_path: 'hard_limit_usd',
        remaining_path: '',
        unit_divisor: 1,
        template: 'general',
        interval_secs: 0,
        low_balance_threshold: null,
      };
  }
}

function detectBalancePreset(cfg?: BalanceProbeConfig | null): BalancePreset {
  if (!cfg) return 'general';
  if (cfg.template === 'command_code') return 'command_code';
  if (cfg.template === 'open_design') return 'open_design';
  if (cfg.template === 'a6api') return 'a6api';
  if (cfg.template === 'deepseek' || cfg.url_template.includes('/user/balance')) return 'deepseek';
  if (cfg.template === 'kimi' || cfg.url_template.includes('/users/me/balance')) return 'kimi';
  if (cfg.template === 'newapi' || cfg.url_template.includes('/api/user/self')) return 'newapi';
  if (cfg.template === 'sub2api' || cfg.url_template.includes('/v1/usage')) return 'sub2api';
  if (cfg.url_template.includes('billing/subscription')) return 'general';
  return 'custom';
}

function parseHeaderLines(text: string): [string, string][] {
  const rows: [string, string][] = [];
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const idx = trimmed.indexOf(':');
    if (idx > 0) {
      const k = trimmed.slice(0, idx).trim();
      const v = trimmed.slice(idx + 1).trim();
      if (k && v) rows.push([k, v]);
    }
  }
  return rows;
}

function formatHeaderLines(headers?: [string, string][]): string {
  if (!headers || headers.length === 0) return '';
  return headers.map(([k, v]) => `${k}: ${v}`).join('\n');
}

function typeCardIcon(authMode: AccountTypeSpec['authMode']) {
  if (authMode === 'oauth') {
    return <Sparkles className="h-4 w-4" />;
  }
  return <KeyRound className="h-4 w-4" />;
}


function ChannelSchedulingStatus({ row, now, clearing, refreshingOAuth, onRecover, onRefreshOAuth, onReauthorize, onUsage, onBalance }: {
  row: AccountWithHealth;
  now: number;
  clearing: boolean;
  refreshingOAuth: boolean;
  onRecover: () => void;
  onRefreshOAuth: () => void;
  onReauthorize: () => void;
  onUsage: () => void;
  onBalance: () => void;
}) {
  const status = schedulingStatus(row, now);
  const color = status.disabled ? 'bg-neutral-500/12 text-neutral-500 dark:text-neutral-400'
    : status.hard ? 'bg-rose-500/10 text-rose-600 dark:text-rose-400'
    : status.blocked || status.limited ? 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
    : 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400';
  return (
    <div className="min-w-0 max-w-72 space-y-1 whitespace-normal wrap-anywhere">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className={'rounded-full px-2 py-0.5 text-[10px] font-semibold ' + color}>{status.label}</span>
        {row.account.pool_mode && <span className="rounded-full bg-sky-500/12 px-2 py-0.5 text-[10px] font-semibold text-sky-600 dark:text-sky-300">池模式</span>}
        {status.oauth?.requiresReauthorization ? (
          <button type="button" onClick={onReauthorize} className="btn-secondary h-6 px-2 text-[10px]">重新授权</button>
        ) : status.oauth && (
          <button type="button" disabled={refreshingOAuth} onClick={onRefreshOAuth} className="btn-secondary h-6 px-2 text-[10px]">
            {refreshingOAuth ? '刷新中' : '刷新令牌'}
          </button>
        )}
        {status.canClear && <AccountRecoveryButton busy={clearing} onRecover={onRecover} />}
        {status.queryUsage && <button type="button" disabled={refreshingOAuth} onClick={onUsage}
          className="btn-secondary h-6 px-2 text-[10px]">复查额度</button>}
        {status.queryBalance && <button type="button" onClick={onBalance}
          className="btn-secondary h-6 px-2 text-[10px]">复查余额</button>}
      </div>
      {status.reasons.map((reason, index) => (
        <div key={index} className="text-[11px] text-neutral-600 dark:text-neutral-300">{reason}</div>
      ))}
    </div>
  );
}

export function ChannelsPage({
  groups,
  accounts,
  prices: _prices,
  proxiesState,
  initialGroupFilter,
  onConsumeInitialGroupFilter,
  onRefresh,
  onNotify,
}: Props) {
  const pending = usePendingDeletions();
  const statusNow = useAccountStatusClock(accounts);
  const [query, setQuery] = useState('');
  const [platformFilter, setPlatformFilter] = useState('all');
  const [groupFilter, setGroupFilter] = useState(initialGroupFilter || 'all');
  const [assignmentTarget, setAssignmentTarget] = useState<AccountWithHealth | null>(null);
  const [ownerFilter, setOwnerFilter] = useState<'all' | 'platform' | 'self'>('all');
  const [statusFilter, setStatusFilter] = useState<'all' | 'enabled' | 'disabled' | 'unhealthy' | 'blocked' | 'temporary' | 'limited'>('all');

  useEffect(() => {
    if (!initialGroupFilter) return;
    setGroupFilter(initialGroupFilter);
    setPage(1);
    onConsumeInitialGroupFilter?.();
  }, [initialGroupFilter, onConsumeInitialGroupFilter]);

  // High-density table selection & pagination (50-100+ channels)
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState<20 | 50 | 100>(20);
  const [batchDeletingOpen, setBatchDeletingOpen] = useState(false);

  const [probingId, setProbingId] = useState<string | null>(null);
  const [detailAccId, setDetailAccId] = useState<string | null>(null);
  const [detailProbeModel, setDetailProbeModel] = useState('');
  const [detailStats, setDetailStats] = useState<AccountUsageStats | null>(null);
  const [detailStatsLoading, setDetailStatsLoading] = useState(false);
  const [detailStatsWindow, setDetailStatsWindow] = useState<'24h' | '7d' | 'all'>('24h');
  const [testTargetAcc, setTestTargetAcc] = useState<AccountWithHealth['account'] | null>(null);
  const [moreMenuState, setMoreMenuState] = useState<{
    id: string;
    top: number;
    left: number;
  } | null>(null);
  const [pendingDeleteAccId, setPendingDeleteAccId] = useState<string | null>(null);
  const [pendingOAuthIds, setPendingOAuthIds] = useState<string[]>([]);
  const [creditTarget, setCreditTarget] = useState<AccountAdminRecord | null>(null);
  const [creditResult, setCreditResult] = useState<Awaited<ReturnType<typeof getAccountResetCredits>> | null>(null);
  const [creditError, setCreditError] = useState('');

  // Add/Edit Channel Dialog (default platform: 'custom' 通用中转, empty bound groups)
  const [modalOpen, setModalOpen] = useState(false);
  const [editingAccId, setEditingAccId] = useState<string | null>(null);
  const [reauthorizing, setReauthorizing] = useState(false);
  const [step, setStep] = useState<1 | 2>(1);

  const [aName, setAName] = useState('');
  const [aNote, setANote] = useState('');
  const [aPlatform, setAPlatform] = useState<PlatformKey>('custom');
  const [aAccountType, setAAccountType] = useState<string>('api_key');
  const [aOauthMethod, setAOauthMethod] = useState<OAuthAddMethod>('browser');

  const [aRole, setARole] = useState<'primary' | 'backup'>('primary');
  const [aPriority, setAPriority] = useState('0');
  const [aWeight, setAWeight] = useState('100');
  const [aConcurrency, setAConcurrency] = useState('');
  const [aEnabled, setAEnabled] = useState(true);
  const [aBaseUrl, setABaseUrl] = useState('https://api.openai.com/v1');
  const [showOverrides, setShowOverrides] = useState(false);
  const [aOverrideChat, setAOverrideChat] = useState('');
  const [aOverrideResp, setAOverrideResp] = useState('');
  const [aOverrideMessages, setAOverrideMessages] = useState('');
  const [aOverrideGemini, setAOverrideGemini] = useState('');

  // Credentials & platform extras
  const [aKey, setAKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [aOauthAccess, setAOauthAccess] = useState('');
  const [aOauthRefresh, setAOauthRefresh] = useState('');
  const [aOauthExpiresAt, setAOauthExpiresAt] = useState<number | null>(null);
  const [aOauthTokenUrl, setAOauthTokenUrl] = useState('https://auth.openai.com/oauth/token');
  const [aOauthClientId, setAOauthClientId] = useState('');
  const [aOauthEmail, setAOauthEmail] = useState('');
  const [aOauthPlanType, setAOauthPlanType] = useState('');
  const [aOauthSubExpiresAt, setAOauthSubExpiresAt] = useState<string | null>(null);
  const [aOauthAccountId, setAOauthAccountId] = useState('');
  const [aOauthProjectId, setAOauthProjectId] = useState('');
  const [aCodexJson, setACodexJson] = useState('');

  // Step 2 OAuth PKCE state
  const [oauthGenerating, setOauthGenerating] = useState(false);
  const [oauthExchanging, setOauthExchanging] = useState(false);
  const {
    oauthSessionId, oauthAuthUrl, oauthCallbackInput, setOauthCallbackInput,
    invalidateOAuthLink, applyOAuthLink, runOAuthRequest,
  } = useOAuthDraft((message) => onNotify(message, 'error'));

  const [aProxyId, setAProxyId] = useState('');
  const [aResponsesWs, setAResponsesWs] = useState(false);
  const [codexCompression, setCodexCompression] = useState(false);
  const [codexServiceTier, setCodexServiceTier] = useState('');

  // Models: fetched upstream + whitelist + mapping
  const [fetchingModels, setFetchingModels] = useState(false);
  const [aUpstreamModels, setAUpstreamModels] = useState<string[]>([]);
  const [aRestrictModels, setARestrictModels] = useState(false);
  const [aAllowedModels, setAAllowedModels] = useState<string[]>([]);
  const [modelSearch, setModelSearch] = useState('');
  const [customModelDraft, setCustomModelDraft] = useState('');

  const [aMappings, setAMappings] = useState<{ from: string; to: string }[]>([]);
  const [mapFromDraft, setMapFromDraft] = useState('');
  const [mapToDraft, setMapToDraft] = useState('');

  // Multipliers (declared_multiplier_bps is auto-fetched only; edited via standalone Cost Multiplier Modal)
  const [aDeclaredMulBps, setADeclaredMulBps] = useState<number | null>(null);
  const [aCostMul, setACostMul] = useState('1.000');
  const [aModelCostMuls, setAModelCostMuls] = useState<Record<string, number>>({});

  // Bound routing groups (placed at very bottom)
  const [aBoundGroupIds, setABoundGroupIds] = useState<string[]>([]);
  const [savingAcc, setSavingAcc] = useState(false);

  // Batch & Selective Import state
  const importFileRef = useRef<HTMLInputElement>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [costLedgerOpen, setCostLedgerOpen] = useState(false);
  const [importText, setImportText] = useState('');
  const [importSelectedIdxs, setImportSelectedIdxs] = useState<number[]>([]);

  const [costTarget, setCostTarget] = useState<AccountWithHealth['account'] | null>(null);
  const [costSettings, setCostSettings] = useState<AccountCostSettings | null>(null);
  const [costMode, setCostMode] = useState('multiplier');
  const [webToolCostDraft, setWebToolCostDraft] = useState({ search: '', fetch: '' });
  const [costLoadError, setCostLoadError] = useState('');
  const [costMulDraft, setCostMulDraft] = useState('1.000');
  const [costModelMulsDraft, setCostModelMulsDraft] = useState<Record<string, number>>({});
  const [costModelPick, setCostModelPick] = useState('');
  const [costModelRateDraft, setCostModelRateDraft] = useState('1.000');
  const [savingCostMul, setSavingCostMul] = useState(false);
  const costAccountId = costTarget?.id;
  const a6CostTarget = accounts.some(row => row.account.id === costAccountId && row.a6_actual_cost);

  useEffect(() => {
    if (!costAccountId) return;
    let active = true;
    getAccountCostSettings(costAccountId).then((settings) => {
      if (!active) return;
      setCostSettings(settings);
      const toDraft = (value: number | null | undefined) => value == null ? '' : String(value / 1_000_000_000);
      setWebToolCostDraft({
        search: toDraft(settings.web_tool_costs?.search),
        fetch: toDraft(settings.web_tool_costs?.fetch),
      });
      setCostMode(settings.plan ? 'monthly' : 'multiplier');
    }).catch((error: Error) => {
      if (active) setCostLoadError(normalizeErrorMessage(error.message));
    });
    return () => { active = false; };
  }, [costAccountId]);

  // Standalone Balance Protocol Modal
  const [balTarget, setBalTarget] = useState<AccountWithHealth['account'] | null>(null);
  const [balPreset, setBalPreset] = useState<BalancePreset>('general');
  const [balMethod, setBalMethod] = useState('GET');
  const [balUrl, setBalUrl] = useState('');
  const [balHeaders, setBalHeaders] = useState('');
  const [balControlKey, setBalControlKey] = useState('');
  const [balA6UserId, setBalA6UserId] = useState('');
  const [balUsedPath, setBalUsedPath] = useState('');
  const [balLimitPath, setBalLimitPath] = useState('');
  const [balRemPath, setBalRemPath] = useState('');
  const [balDivisor, setBalDivisor] = useState('1');
  const [balIntervalSecs, setBalIntervalSecs] = useState('0');
  const [balFollowMultiplier, setBalFollowMultiplier] = useState(true);
  const [balLowThreshold, setBalLowThreshold] = useState('');
  const [balTesting, setBalTesting] = useState(false);
  const [balSaving, setBalSaving] = useState(false);
  const [balResult, setBalResult] = useState<BalanceProbeResult | null>(null);
  const [designDevice, setDesignDevice] = useState<Awaited<ReturnType<typeof startOpenDesignAuthorization>> | null>(null);
  const [designAuthorizing, setDesignAuthorizing] = useState(false);
  const [designAuthorized, setDesignAuthorized] = useState(false);
  const [designAuthError, setDesignAuthError] = useState('');
  const designAbort = useRef<AbortController | null>(null);
  useEffect(() => () => designAbort.current?.abort(), []);

  // Phase 1-3: Pool mode, temp unschedulable, protocol advanced & quick actions
  const [aPoolMode, setAPoolMode] = useState(false);
  const [aPoolRetryCount, setAPoolRetryCount] = useState('3');
  const [aPoolRetryCodes, setAPoolRetryCodes] = useState('401, 403, 429');
  const [aTempUnschedEnabled, setATempUnschedEnabled] = useState(false);
  const [aTempUnschedRules, setATempUnschedRules] = useState<TempUnschedulableRule[]>([]);
  const [aAutoPause5h, setAAutoPause5h] = useState('');
  const [aAutoPause7d, setAAutoPause7d] = useState('');
  const [aCompactMappings, setACompactMappings] = useState<{ from: string; to: string }[]>([]);
  const [aInterceptWarmup, setAInterceptWarmup] = useState(false);
  const [aBlockedBetas, setABlockedBetas] = useState('');
  const [showAdvancedRouting, setShowAdvancedRouting] = useState(false);
  const [batchProbingBalances, setBatchProbingBalances] = useState(false);
  const [clearingStatusId, setClearingStatusId] = useState<string | null>(null);
  const [proxyTargetAcc, setProxyTargetAcc] = useState<AccountAdminRecord | null>(null);
  const [proxyDraftId, setProxyDraftId] = useState('');
  const [savingProxy, setSavingProxy] = useState(false);

  const detailItem = useMemo(
    () => (detailAccId ? accounts.find((a) => a.account.id === detailAccId) ?? null : null),
    [detailAccId, accounts],
  );

  useEffect(() => {
    if (!detailItem) {
      setDetailProbeModel('');
      return;
    }
    const candidates = Array.from(
      new Set([
        ...(detailItem.account.upstream_models ?? []),
        ...(detailItem.account.allowed_models ?? []),
        ...Object.values(detailItem.account.model_mapping ?? {}),
        ...Object.keys(detailItem.account.model_protocol_checks ?? {}),
        ...Object.values(detailItem.account.protocol_probe_models ?? {}),
      ]),
    ).filter((m) => m && !m.includes('*'));
    const nonImage = candidates.find(
      (m) => !/gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(m),
    );
    setDetailProbeModel((prev) =>
      prev && candidates.includes(prev) ? prev : nonImage || candidates[0] || '',
    );
  }, [detailAccId, detailItem]);

  useEffect(() => {
    if (!detailAccId) {
      setDetailStats(null);
      return;
    }
    let cancelled = false;
    setDetailStatsLoading(true);
    void getAccountStats(detailAccId)
      .then((res) => {
        if (!cancelled) setDetailStats(res);
      })
      .catch(() => {
        if (!cancelled) setDetailStats(null);
      })
      .finally(() => {
        if (!cancelled) setDetailStatsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [detailAccId]);

  useEffect(() => {
    if (!moreMenuState) {
      setPendingDeleteAccId(null);
      return;
    }
    const onDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (!target?.closest('[data-channel-more-wrap]') && !target?.closest('[data-channel-more-menu]')) {
        setMoreMenuState(null);
        setPendingDeleteAccId(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setMoreMenuState(null);
        setPendingDeleteAccId(null);
      }
    };
    const onScroll = (event: Event) => {
      if (event.target instanceof Element && event.target.closest('[data-channel-more-menu]')) return;
      setMoreMenuState(null);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [moreMenuState]);

  useEffect(() => {
    if (!creditTarget) return;
    const controller = new AbortController();
    getAccountResetCredits(creditTarget.id, controller.signal).then(
      (result) => { if (!controller.signal.aborted) setCreditResult(result); },
      (error: Error) => { if (!controller.signal.aborted) setCreditError(normalizeErrorMessage(error.message)); },
    );
    return () => controller.abort();
  }, [creditTarget]);

  function openMoreMenu(id: string, btnEl: HTMLButtonElement) {
    if (moreMenuState?.id === id) {
      setMoreMenuState(null);
      return;
    }
    const rect = btnEl.getBoundingClientRect();
    const menuW = 168;
    const oauth = accounts.find((row) => row.account.id === id)?.account.credential_kind.startsWith('oauth');
    const menuH = Math.min(oauth ? 330 : 230, window.innerHeight - 16);
    const spaceBelow = window.innerHeight - rect.bottom;
    const top = Math.max(8, Math.min(spaceBelow < menuH ? rect.top - menuH - 6 : rect.bottom + 6, window.innerHeight - menuH - 8));
    const left = Math.max(8, Math.min(rect.right - menuW, window.innerWidth - menuW - 8));
    setMoreMenuState({ id, top, left });
  }

  const selectedPlatformSpec = useMemo(() => getPlatformSpec(aPlatform), [aPlatform]);
  const selectedTypeSpec = useMemo(
    () =>
      selectedPlatformSpec.accountTypes.find((t) => t.id === aAccountType) ??
      selectedPlatformSpec.accountTypes[0],
    [selectedPlatformSpec, aAccountType],
  );
  const isOAuthBrowserFlow = selectedTypeSpec.authMode === 'oauth' && aOauthMethod === 'browser';
  const isLegacyOAuth = selectedTypeSpec.authMode !== 'oauth' && accounts.some(({ account }) =>
    account.id === editingAccId && account.platform === aPlatform
    && account.credential_kind.startsWith('oauth'),
  );
  const oauthProviderLabel = selectedTypeSpec.oauthProvider === 'chat_gpt_codex'
    ? 'OpenAI Codex'
    : selectedTypeSpec.oauthProvider === 'antigravity'
      ? 'Antigravity（Google）'
      : selectedTypeSpec.oauthProvider === 'claude'
        ? 'Claude（Anthropic 订阅）'
        : selectedPlatformSpec.label;

  const row1Platforms = useMemo(() => PLATFORM_CATALOG.filter((p) => p.row === 1), []);
  const row2Platforms = useMemo(() => PLATFORM_CATALOG.filter((p) => p.row === 2), []);

  const poolItems = proxiesState.pool_items ?? [];

  const groupMap = useMemo(() => {
    const map: Record<string, GroupConfig> = {};
    for (const g of groups) map[g.id] = g;
    return map;
  }, [groups]);

  const proxyMap = useMemo(() => {
    const map: Record<string, (typeof poolItems)[number]> = {};
    for (const p of poolItems) map[p.id] = p;
    return map;
  }, [poolItems]);

  const sortedGroups = useMemo(
    () =>
      [...groups].sort(
        (a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.name.localeCompare(b.name),
      ),
    [groups],
  );

  // Channel whitelist/mapping model pool comes strictly from fetched upstream models + saved channel models (never fixed/demo prices)
  const selectableModels = useMemo(() => {
    const set = new Set<string>();
    for (const m of aUpstreamModels) {
      if (m && m !== '*') set.add(m);
    }
    for (const m of aAllowedModels) {
      if (m && m !== '*') set.add(m);
    }
    return Array.from(set).sort();
  }, [aUpstreamModels, aAllowedModels]);

  const filteredSelectableModels = useMemo(() => {
    const q = modelSearch.trim().toLowerCase();
    if (!q) return selectableModels;
    return selectableModels.filter((m) => m.toLowerCase().includes(q));
  }, [selectableModels, modelSearch]);

  const filteredAccounts = useMemo(() => {
    const q = query.trim().toLowerCase();
    return accounts.filter((row) => {
      const { account: acc } = row;
      if (pending.has(`account:${acc.id}`)) return false;
      const isSelf = isUserOwnedChannel(row);
      if (ownerFilter === 'platform' && isSelf) return false;
      if (ownerFilter === 'self' && !isSelf) return false;
      const accPlat = resolvePlatformKey(acc.platform || 'custom');
      if (platformFilter !== 'all' && accPlat !== platformFilter) {
        return false;
      }
      if (groupFilter !== 'all') {
        const gids = (acc.group_ids?.length ? acc.group_ids : acc.group_id ? [acc.group_id] : []).filter(Boolean);
        if (!gids.includes(groupFilter)) return false;
      }
      const isEnabled = acc.enabled ?? true;
      if (statusFilter === 'enabled' && !isEnabled) return false;
      if (statusFilter === 'disabled' && isEnabled) return false;
      const status = schedulingStatus(row, statusNow);
      if (statusFilter === 'unhealthy' && !status.blocked && !status.limited) return false;
      if (statusFilter === 'blocked' && !status.blocked) return false;
      if (statusFilter === 'temporary' && !status.temporaryBlock) return false;
      if (statusFilter === 'limited' && !status.limited) return false;
      if (!q) return true;
      return (
        acc.name.toLowerCase().includes(q) ||
        (acc.note || '').toLowerCase().includes(q) ||
        acc.runtime.endpoint.base_url.toLowerCase().includes(q)
      );
    }).sort((a, b) =>
      Number(isUserOwnedChannel(a)) - Number(isUserOwnedChannel(b))
      || channelNameOrder.compare(a.account.name, b.account.name)
      || a.account.id.localeCompare(b.account.id),
    );
  }, [accounts, query, ownerFilter, platformFilter, groupFilter, statusFilter, pending, statusNow]);

  const { totalPages, safePage, items: pagedAccounts } = paginate(filteredAccounts, page, pageSize);

  useEffect(() => {
    setPage(1);
  }, [query, ownerFilter, platformFilter, groupFilter, statusFilter, pageSize]);

  useEffect(() => {
    const validIds = new Set(accounts.map((a) => a.account.id));
    setSelectedIds((prev) => prev.filter((id) => validIds.has(id)));
  }, [accounts]);

  const pendingCommandCodeBalance = accounts.some((row) => row.managed_command_code_balance
    && row.account.enabled && !row.last_balance_checked_at);

  useEffect(() => {
    const refresh = () => { if (!document.hidden) onRefresh(); };
    const timer = window.setInterval(refresh, pendingCommandCodeBalance ? 5_000 : 30_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [onRefresh, pendingCommandCodeBalance]);

  const parsedImportItems = useMemo(() => {
    if (!importText.trim()) return [];
    try {
      const parsed = JSON.parse(importText) as
        | { items?: Record<string, unknown>[] }
        | Record<string, unknown>[];
      const arr = Array.isArray(parsed) ? parsed : parsed.items;
      return Array.isArray(arr) ? arr.filter((x) => x && typeof x === 'object') : [];
    } catch {
      return [];
    }
  }, [importText]);

  useEffect(() => {
    setImportSelectedIdxs(parsedImportItems.map((_, idx) => idx));
  }, [parsedImportItems]);

  function clearOAuthLink() {
    invalidateOAuthLink();
    setOauthGenerating(false);
    setOauthExchanging(false);
  }

  function resetOAuthDraft() {
    clearOAuthLink();
    setAOauthAccess('');
    setAOauthRefresh('');
    setAOauthExpiresAt(null);
    setAOauthTokenUrl('https://auth.openai.com/oauth/token');
    setAOauthClientId('');
    setAOauthEmail('');
    setAOauthPlanType('');
    setAOauthSubExpiresAt(null);
    setAOauthAccountId('');
    setAOauthProjectId('');
    setACodexJson('');
  }

  function handleSelectPlatform(platId: PlatformKey) {
    if (platId === aPlatform) return;
    const spec = getPlatformSpec(platId);
    const defaultType = spec.accountTypes[0];
    resetOAuthDraft();
    setAPlatform(platId);
    setAAccountType(defaultType.id);
    if (!editingAccId) setABaseUrl(defaultType.defaultBaseUrl ?? spec.defaultBaseUrl);
    setAOauthMethod('browser');
  }

  function handleSelectAccountType(typeSpec: AccountTypeSpec) {
    if (typeSpec.id === aAccountType) return;
    resetOAuthDraft();
    setAAccountType(typeSpec.id);
    if (!editingAccId && typeSpec.defaultBaseUrl) {
      setABaseUrl(typeSpec.defaultBaseUrl);
    }
    setAOauthMethod('browser');
  }

  function openAddModal() {
    setEditingAccId(null);
    setReauthorizing(false);
    setStep(1);
    setAName('');
    setANote('');
    setAPlatform('custom');
    setAAccountType('api_key');
    setAOauthMethod('browser');
    setARole('primary');
    setAPriority('10');
    setAWeight('100');
    setAConcurrency('5');
    setAEnabled(true);
    setABaseUrl(getPlatformSpec('custom').defaultBaseUrl);
    setShowOverrides(false);
    setAOverrideChat('');
    setAOverrideResp('');
    setAOverrideMessages('');
    setAOverrideGemini('');
    setAKey('');
    setShowKey(false);
    resetOAuthDraft();
    setAProxyId('');
    setAResponsesWs(false);
    setCodexCompression(false);
    setCodexServiceTier('');
    setAUpstreamModels([]);
    setARestrictModels(false);
    setAAllowedModels([]);
    setModelSearch('');
    setCustomModelDraft('');
    setAMappings([]);
    setMapFromDraft('');
    setMapToDraft('');
    setADeclaredMulBps(null);
    setACostMul('1.000');
    setAModelCostMuls({});
    setAPoolMode(false);
    setAPoolRetryCount('3');
    setAPoolRetryCodes('401, 403, 429');
    setATempUnschedEnabled(false);
    setATempUnschedRules([]);
    setAAutoPause5h('');
    setAAutoPause7d('');
    setACompactMappings([]);
    setAInterceptWarmup(false);
    setABlockedBetas('');
    setShowAdvancedRouting(false);
    setABoundGroupIds([]);
    setModalOpen(true);
  }

  function openEditModal(item: AccountWithHealth, reauthorize = false) {
    setDetailAccId(null);
    const acc = item.account;
    const platKey = reauthorize ? 'openai' : resolvePlatformKey(acc.platform ?? 'custom');
    const spec = getPlatformSpec(platKey);
    const inferredType = reauthorize ? 'oauth' : (
      acc.account_type ||
      (acc.credential_kind.startsWith('oauth')
        ? spec.accountTypes.find((t) => t.authMode === 'oauth')?.id || spec.accountTypes[0].id
        : spec.accountTypes.find((t) => t.authMode !== 'oauth')?.id || spec.accountTypes[0].id)
    );

    setEditingAccId(acc.id);
    setReauthorizing(reauthorize);
    setStep(reauthorize ? 2 : 1);
    setAName(acc.name);
    setANote(acc.note ?? '');
    setAPlatform(platKey);
    setAAccountType(inferredType);
    setAOauthMethod(reauthorize ? 'browser' : 'token');
    setARole(acc.role);
    setAPriority(String(acc.priority));
    setAWeight(String(Math.max(1, acc.weight ?? 100)));
    setAConcurrency(acc.concurrency_limit != null ? String(acc.concurrency_limit) : '');
    setAEnabled(acc.enabled ?? true);
    setABaseUrl(acc.runtime.endpoint.base_url);
    const ov = acc.runtime.endpoint.overrides || {};
    setAOverrideChat(ov.open_ai_chat || '');
    setAOverrideResp(ov.open_ai_responses || '');
    setAOverrideMessages(ov.anthropic_messages || '');
    setAOverrideGemini(ov.gemini_gen_ai || '');
    setShowOverrides(
      Boolean(ov.open_ai_chat || ov.open_ai_responses || ov.anthropic_messages || ov.gemini_gen_ai),
    );
    setAKey('');
    setShowKey(false);
    resetOAuthDraft();
    setAOauthExpiresAt(item.oauth_expires_at ?? null);
    setAOauthEmail(item.oauth_email ?? '');
    setAOauthPlanType(item.oauth_plan_type ?? '');
    setAOauthSubExpiresAt(item.oauth_subscription_expires_at ?? null);
    setAProxyId(acc.proxy_id || '');
    setAResponsesWs(Boolean(acc.responses_websocket));
    setCodexCompression(Boolean(acc.runtime.endpoint.codex_request_compression));
    setCodexServiceTier(acc.runtime.endpoint.codex_service_tier ?? '');
    setAUpstreamModels(acc.upstream_models ?? []);
    const allowed = acc.allowed_models ?? [];
    setARestrictModels(allowed.length > 0 && !allowed.includes('*'));
    setAAllowedModels(allowed.filter((m) => m !== '*'));
    setModelSearch('');
    setCustomModelDraft('');
    setAMappings(
      Object.entries(acc.model_mapping || {}).map(([from, to]) => ({ from, to })),
    );
    setMapFromDraft('');
    setMapToDraft('');
    setADeclaredMulBps(acc.declared_multiplier_bps ?? null);
    setACostMul(((acc.cost_multiplier_bps ?? 10000) / 10000).toFixed(3));
    setAModelCostMuls(acc.model_cost_multipliers_bps ?? {});
    setAPoolMode(Boolean(acc.pool_mode));
    setAPoolRetryCount(String(acc.pool_mode_retry_count ?? 3));
    setAPoolRetryCodes((acc.pool_mode_retry_status_codes ?? [401, 403, 429]).join(', '));
    setATempUnschedEnabled(Boolean(acc.temp_unschedulable_enabled));
    setATempUnschedRules(acc.temp_unschedulable_rules ?? []);
    setAAutoPause5h(acc.auto_pause_5h_threshold != null ? String(acc.auto_pause_5h_threshold) : '');
    setAAutoPause7d(acc.auto_pause_7d_threshold != null ? String(acc.auto_pause_7d_threshold) : '');
    const cRows = Object.entries(acc.compact_model_mapping ?? {}).map(([from, to]) => ({ from, to }));
    setACompactMappings(cRows);
    setAInterceptWarmup(Boolean(acc.intercept_warmup));
    setABlockedBetas((acc.blocked_betas ?? []).join(', '));
    setShowAdvancedRouting(
      Boolean(
        acc.pool_mode ||
          acc.temp_unschedulable_enabled ||
          (acc.temp_unschedulable_rules?.length ?? 0) > 0 ||
          acc.auto_pause_5h_threshold != null ||
          acc.auto_pause_7d_threshold != null ||
          cRows.length > 0 ||
          acc.intercept_warmup ||
          (acc.blocked_betas?.length ?? 0) > 0,
      ),
    );
    setABoundGroupIds(
      (acc.group_ids && acc.group_ids.length > 0 ? acc.group_ids : acc.group_id ? [acc.group_id] : []).filter(Boolean),
    );
    setModalOpen(true);
  }

  function openCostModal(acc: AccountWithHealth['account']) {
    const models = Array.from(
      new Set([
        ...(acc.upstream_models ?? []),
        ...(acc.allowed_models ?? []),
        ...Object.keys(acc.model_mapping ?? {}),
      ]),
    ).filter((m) => m && m !== '*');
    setCostSettings(null);
    setCostLoadError('');
    setCostTarget(acc);
    setCostMulDraft(((acc.cost_multiplier_bps ?? 10000) / 10000).toFixed(3));
    setCostModelMulsDraft(acc.model_cost_multipliers_bps ?? {});
    setCostModelPick(models[0] ?? '');
    setCostModelRateDraft('1.000');
  }

  async function handleSaveCostModal(settings: SaveAccountCostSettings) {
    if (!costTarget) return;
    setSavingCostMul(true);
    try {
      await saveAccountCostSettings(costTarget.id, settings);
      onNotify(`已保存渠道「${costTarget.name}」的成本设置`, 'success');
      setCostTarget(null);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingCostMul(false);
    }
  }

  function saveWebToolCost() {
    const parse = (value: string) => value.trim() ? Math.round(Number(value) * 1_000_000_000) : null;
    const search = parse(webToolCostDraft.search);
    const fetch = parse(webToolCostDraft.fetch);
    if ([search, fetch].some((value) => value != null && (!Number.isSafeInteger(value) || value < 0))) {
      onNotify('请输入有效的联网工具单次成本', 'error');
      return;
    }
    void handleSaveCostModal({ mode: 'web_tools', web_tool_costs: { search, fetch } });
  }

  async function handleFetchModelsInModal() {
    if (!aBaseUrl.trim() && !editingAccId) {
      onNotify('请先填写上游基准 URL', 'error');
      return;
    }
    setFetchingModels(true);
    try {
      const res = await fetchAccountModels({
        account_id: editingAccId ?? undefined,
        base_url: aBaseUrl.trim(),
        api_key: aKey.trim() || aOauthAccess.trim() || undefined,
        proxy_id: aProxyId || null,
        chatgpt_account_id: aOauthAccountId.trim() || undefined,
      });
      setAUpstreamModels(res.models);
      if (res.declared_multiplier_bps != null) {
        setADeclaredMulBps(res.declared_multiplier_bps);
      }
      onNotify(`已成功获取 ${res.count} 个上游模型`, 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setFetchingModels(false);
    }
  }

  async function handleProbeProtocols(
    acc: AccountWithHealth['account'],
    explicitModel?: string,
  ) {
    setProbingId(acc.id);
    try {
      let probeModel = (explicitModel ?? '').trim();
      if (!probeModel && (acc.upstream_models?.length ?? 0) === 0) {
        try {
          const fetched = await fetchAccountModels({
            account_id: acc.id,
            base_url: acc.runtime.endpoint.base_url,
            proxy_id: acc.proxy_id || null,
          });
          const chatCandidate =
            fetched.models.find(
              (m) =>
                !/gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(m),
            ) || fetched.models[0];
          if (chatCandidate) {
            probeModel = chatCandidate;
            if (detailAccId === acc.id) {
              setDetailProbeModel(chatCandidate);
            }
          }
        } catch {
          // Fall back to server-side model candidate resolution when /v1/models fails
        }
      }
      const res = await probeAccountProtocols(
        acc.id,
        {},
        true,
        probeModel || undefined,
      );
      if (detailAccId === acc.id && res.used_models?.open_ai_responses) {
        setDetailProbeModel(res.used_models.open_ai_responses);
      }
      const supported = Object.entries(res.results)
        .filter(([, st]) => st?.status === 'supported')
        .map(([p]) => PROTOCOL_SHORT_LABELS[p as Protocol] ?? p);
      onNotify(
        supported.length > 0
          ? `直连通过 ${supported.join(' / ')}${res.responses_via_chat ? ' · Responses 转 Chat' : ''}`
          : '协议探测完成，未检测到额外直通协议',
        supported.length > 0 ? 'success' : 'info',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setProbingId(null);
    }
  }

  function buildCredentialPayload():
    | { kind: 'api_key'; key: string }
    | {
        kind: 'oauth';
        provider: NonNullable<AccountTypeSpec['oauthProvider']>;
        state: {
          access_token: string;
          refresh_token: string;
          expires_at_epoch_secs: number;
          account_id: string | null;
          token_url: string;
          client_id?: string | null;
          email?: string | null;
          plan_type?: string | null;
          subscription_expires_at?: string | null;
          project_id?: string | null;
          device_os?: string | null;
          device_arch?: string | null;
        };
      }
    | null {
    if (selectedTypeSpec.authMode === 'oauth') {
      if (aOauthMethod === 'codex_json' && aCodexJson.trim()) {
        const parsed = JSON.parse(aCodexJson) as {
          OPENAI_API_KEY?: string;
          tokens?: { access_token?: string; refresh_token?: string; account_id?: string };
        };
        const access = parsed.tokens?.access_token || parsed.OPENAI_API_KEY || '';
        const refresh = parsed.tokens?.refresh_token || '';
        if (!access) {
          throw new Error('Codex auth.json 中缺少 tokens.access_token');
        }
        return {
          kind: 'oauth',
          provider: selectedTypeSpec.oauthProvider ?? 'chat_gpt_codex',
          state: {
            access_token: access,
            refresh_token: refresh,
            expires_at_epoch_secs: Math.floor(Date.now() / 1000) + 3600,
            account_id: parsed.tokens?.account_id || aOauthAccountId.trim() || null,
            token_url: aOauthTokenUrl.trim() || 'https://auth.openai.com/oauth/token',
          },
        };
      }
      if (aOauthAccess.trim()) {
        return {
          kind: 'oauth',
          provider: selectedTypeSpec.oauthProvider ?? 'chat_gpt_codex',
          state: {
            access_token: aOauthAccess.trim(),
            refresh_token: aOauthRefresh.trim(),
            expires_at_epoch_secs: aOauthExpiresAt || Math.floor(Date.now() / 1000) + 3600,
            account_id: aOauthAccountId.trim() || null,
            token_url: aOauthTokenUrl.trim() || 'https://auth.openai.com/oauth/token',
            client_id: aOauthClientId.trim() || null,
            email: aOauthEmail.trim() || null,
            plan_type: aOauthPlanType.trim() || null,
            subscription_expires_at: aOauthSubExpiresAt || null,
            project_id: aOauthProjectId.trim() || null,
          },
        };
      }
      return null;
    }

    if (aKey.trim()) {
      return { kind: 'api_key', key: aKey.trim() };
    }
    return null;
  }

  async function persistChannel(overrideCred?: ReturnType<typeof buildCredentialPayload>) {
    if (!aName.trim() || !aBaseUrl.trim()) {
      onNotify('请填写账号名称和上游基准 URL', 'error');
      return;
    }

    let cred: ReturnType<typeof buildCredentialPayload> = null;
    try {
      cred = overrideCred ?? buildCredentialPayload();
    } catch (e) {
      onNotify((e as Error).message, 'error');
      return;
    }

    if (!editingAccId && !cred) {
      onNotify('请填写有效的凭据或密钥', 'error');
      return;
    }

    const weight = Number(aWeight);
    if (!Number.isInteger(weight) || weight < 1 || weight > 0xffffffff) {
      onNotify('同级权重须为正整数', 'error');
      return;
    }

    const overrides: Partial<Record<Protocol, string>> = {};
    if (aOverrideChat.trim()) overrides.open_ai_chat = aOverrideChat.trim();
    if (aOverrideResp.trim()) overrides.open_ai_responses = aOverrideResp.trim();
    if (aOverrideMessages.trim()) overrides.anthropic_messages = aOverrideMessages.trim();
    if (aOverrideGemini.trim()) overrides.gemini_gen_ai = aOverrideGemini.trim();

    const modelMapping: Record<string, string> = {};
    for (const row of aMappings) {
      if (row.from.trim() && row.to.trim()) {
        modelMapping[row.from.trim()] = row.to.trim();
      }
    }

    const extraMeta: Record<string, string> = {};

    const prevAcc = editingAccId
      ? accounts.find((a) => a.account.id === editingAccId)?.account
      : undefined;

    const payload: Record<string, unknown> = {
      id: editingAccId ?? undefined,
      group_id: aBoundGroupIds[0] ?? '',
      group_ids: aBoundGroupIds,
      name: aName.trim(),
      note: aNote.trim(),
      platform: aPlatform,
      account_type: isLegacyOAuth && !cred ? prevAcc?.account_type : selectedTypeSpec.id,
      extra_meta: extraMeta,
      role: aRole,
      priority: aPriority.trim() ? Number(aPriority) : 10,
      weight,
      concurrency_limit: aConcurrency.trim() ? Math.max(1, Number(aConcurrency) || 1) : null,
      responses_websocket: aResponsesWs,
      codex_request_compression: codexCompression,
      codex_service_tier: codexServiceTier,
      base_url: aBaseUrl.trim(),
      protocol_overrides: overrides,
      enabled_protocols: prevAcc?.runtime.endpoint.enabled_protocols ?? [],
      proxy_id: aProxyId || null,
      cost_multiplier_bps: Math.max(0, Math.round((Number(aCostMul) || 0) * 10000)),
      declared_multiplier_bps: aDeclaredMulBps,
      model_cost_multipliers_bps: aModelCostMuls,
      allowed_models: aRestrictModels ? aAllowedModels : [],
      upstream_models: aUpstreamModels,
      model_mapping: modelMapping,
      enabled: aEnabled,
      pool_mode: aPoolMode,
      pool_mode_retry_count: Math.max(1, Number(aPoolRetryCount) || 3),
      pool_mode_retry_status_codes: aPoolRetryCodes
        .split(/[\s,]+/)
        .map((s) => Number(s.trim()))
        .filter((n) => Number.isFinite(n) && n >= 100 && n < 600),
      temp_unschedulable_enabled: aTempUnschedEnabled,
      temp_unschedulable_rules: aTempUnschedRules.map((rule) => ({
        ...rule,
        keywords: rule.keywords.map((value) => value.trim()).filter(Boolean),
      })),
      auto_pause_5h_threshold: aAutoPause5h.trim() ? Number(aAutoPause5h) : null,
      auto_pause_7d_threshold: aAutoPause7d.trim() ? Number(aAutoPause7d) : null,
      compact_model_mapping: Object.fromEntries(
        aCompactMappings
          .map((r) => [r.from.trim(), r.to.trim()])
          .filter(([k, v]) => k && v),
      ),
      intercept_warmup: aInterceptWarmup,
      blocked_betas: aBlockedBetas
        .split(/[\s,]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
    if (cred) {
      payload.credential = cred;
    }

    setSavingAcc(true);
    try {
      await upsertAccount(payload);
      setModalOpen(false);
      if (!editingAccId) {
        onNotify('上游渠道已创建，后台正在自动拉取模型并测试可用协议', 'success');
        window.setTimeout(() => onRefresh(), 2500);
        window.setTimeout(() => onRefresh(), 6500);
      } else {
        onNotify('渠道配置已更新', 'success');
      }
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingAcc(false);
    }
  }

  async function handleStep1Next() {
    if (!aName.trim() || !aBaseUrl.trim()) {
      onNotify('请先填写账号名称与基准 URL', 'error');
      return;
    }
    setStep(2);
    if (!oauthAuthUrl) {
      await handleGenerateOAuthLink();
    }
  }

  function applyOAuthToken(token: OAuthTokenExchangeResult, keepAccountId = false) {
    const fields = oauthTokenFields(token);
    setAOauthAccess(fields.access);
    setAOauthRefresh(fields.refresh);
    setAOauthExpiresAt(fields.expiresAt);
    if (!keepAccountId) setAOauthAccountId(fields.accountId);
    setAOauthTokenUrl(fields.tokenUrl);
    setAOauthClientId(fields.clientId);
    setAOauthEmail(fields.email);
    setAOauthPlanType(fields.planType);
    setAOauthSubExpiresAt(fields.subscriptionExpiresAt);
    setAOauthProjectId(fields.projectId);
  }

  async function handleGenerateOAuthLink() {
    clearOAuthLink();
    await runOAuthRequest(setOauthGenerating, () => generateOAuthUrl({
        platform: aPlatform,
        mode: 'oauth',
        proxy_id: aProxyId || null,
      }), (res) => {
      applyOAuthLink(res);
      setAOauthTokenUrl(res.token_url);
      setAOauthClientId(res.client_id);
      if (res.default_base_url && !editingAccId) {
        setABaseUrl(res.default_base_url);
      }
    });
  }

  async function handleExchangeRefreshTokenDraft() {
    if (!aOauthRefresh.trim()) {
      onNotify('请先输入 Refresh Token', 'error');
      return;
    }
    await runOAuthRequest(setOauthExchanging, () => refreshOAuthToken({
        platform: aPlatform,
        refresh_token: aOauthRefresh.trim(),
        proxy_id: aProxyId || null,
      }), (tok) => {
      applyOAuthToken(tok);
      if (tok.default_base_url && !editingAccId) {
        setABaseUrl(tok.default_base_url);
      }
      onNotify('Refresh Token 兑换成功，点击保存渠道即可完成入库', 'success');
    });
  }

  async function handleExchangeAndSave() {
    if (!oauthSessionId || !oauthCallbackInput.trim()) {
      onNotify('请完成网页授权后粘贴回调 URL 或 Code', 'error');
      return;
    }
    await runOAuthRequest(setOauthExchanging, () => exchangeOAuthCode({
        session_id: oauthSessionId,
        callback_input: oauthCallbackInput.trim(),
      }), async (tok, isCurrent) => {
      if (reauthorizing && editingAccId) {
        await replaceAccountOAuth(editingAccId, selectedTypeSpec.oauthProvider ?? 'chat_gpt_codex', tok);
        if (!isCurrent()) return;
        setModalOpen(false);
        onNotify('渠道已重新授权', 'success');
        onRefresh();
        return;
      }
      applyOAuthToken(tok, true);
      if (tok.default_base_url && !editingAccId) {
        setABaseUrl(tok.default_base_url);
      }
      await persistChannel({
        kind: 'oauth',
        provider: selectedTypeSpec.oauthProvider ?? 'chat_gpt_codex',
        state: {
          access_token: tok.access_token,
          refresh_token: tok.refresh_token,
          expires_at_epoch_secs: tok.expires_at_epoch_secs,
          account_id: tok.account_id ?? (aOauthAccountId.trim() || null),
          token_url: tok.token_url,
          client_id: tok.client_id,
          email: tok.email ?? null,
          plan_type: tok.plan_type ?? null,
          subscription_expires_at: tok.subscription_expires_at ?? null,
          project_id: tok.project_id ?? null,
          device_os: tok.device_os ?? null,
          device_arch: tok.device_arch ?? null,
        },
      });
    });
  }

  async function runOAuthAction(item: AccountWithHealth, refreshToken: boolean) {
    const id = item.account.id;
    setMoreMenuState(null);
    setPendingOAuthIds((ids) => [...ids, id]);
    try {
      if (refreshToken) await refreshAccountOAuth(id);
      else await probeAccountUsage(id);
      onNotify(refreshToken ? 'OAuth 令牌已刷新' : '5h / 7d 窗口额度已刷新', 'success');
      onRefresh();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error', {
        label: '重新授权',
        onClick: () => openEditModal(item, true),
      });
    } finally {
      setPendingOAuthIds((ids) => ids.filter((pendingId) => pendingId !== id));
    }
  }

  async function handleConfirmSelectiveExport(idsToExport: string[]) {
    if (idsToExport.length === 0) {
      onNotify('请至少勾选一个要导出的渠道', 'error');
      return;
    }
    try {
      const data = await exportAccounts();
      const idSet = new Set(idsToExport);
      const selectedItems = data.items.filter((item) =>
        idSet.has(String((item as { id?: string }).id || '')),
      );
      const finalItems = selectedItems.length > 0 ? selectedItems : data.items;
      const payload = {
        exported_at: data.exported_at,
        count: finalItems.length,
        items: finalItems,
      };
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `refract-channels-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      onNotify(`已导出选中的 ${finalItems.length} 个渠道 JSON`, 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleImportJson() {
    try {
      if (parsedImportItems.length === 0) {
        onNotify('未检测到有效的渠道数组 items', 'error');
        return;
      }
      const picked = importSelectedIdxs
        .map((idx) => parsedImportItems[idx])
        .filter(Boolean);
      if (picked.length === 0) {
        onNotify('请至少勾选一个待导入的渠道', 'error');
        return;
      }
      const res = await importAccounts(picked);
      setImportOpen(false);
      setImportText('');
      setImportSelectedIdxs([]);
      onNotify(`已成功导入 ${res.imported} 个选中的渠道`, 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleBatchEnable(enabled: boolean) {
    if (selectedIds.length === 0) return;
    try {
      const res = await batchAccounts({ ids: selectedIds, enabled });
      onNotify(
        enabled ? `已批量启用 ${res.updated} 个渠道` : `已批量停用 ${res.updated} 个渠道`,
        'info',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function handleConfirmBatchDelete() {
    const targets = [...selectedIds];
    setBatchDeletingOpen(false);
    if (targets.length === 0) return;
    setSelectedIds([]);
    scheduleDeletion({
      keys: targets.map((id) => `account:${id}`), label: ` ${targets.length} 个渠道`,
      remove: () => deleteSelected(targets, deleteAccount), refresh: onRefresh, notify: onNotify,
    });
  }

  async function handleToggleEnabled(acc: AccountWithHealth['account']) {
    const nextEnabled = !(acc.enabled ?? true);
    try {
      await batchAccounts({ ids: [acc.id], enabled: nextEnabled });
      onNotify(
        nextEnabled ? `已启用渠道「${acc.name}」` : `已停用渠道「${acc.name}」`,
        'info',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function performDeleteChannel(acc: AccountWithHealth['account']) {
    if (detailAccId === acc.id) setDetailAccId(null);
    scheduleDeletion({
      keys: [`account:${acc.id}`], label: `渠道「${acc.name}」`,
      remove: () => deleteAccount(acc.id), refresh: onRefresh, notify: onNotify,
    });
  }

  // Standalone Balance Protocol modal handlers
  function cancelDesignAuthorization() {
    designAbort.current?.abort();
    designAbort.current = null;
    setDesignDevice(null);
    setDesignAuthorizing(false);
    setDesignAuthError('');
  }

  function closeBalanceModal() {
    cancelDesignAuthorization();
    setBalControlKey('');
    setBalTarget(null);
  }

  async function handleDesignAuthorization() {
    if (!balTarget) return;
    cancelDesignAuthorization();
    const controller = new AbortController();
    const { signal } = controller;
    designAbort.current = controller;
    setDesignAuthorizing(true);
    try {
      const { interval_secs, low_balance_threshold } = buildBalancePayload();
      const accountId = balTarget.id;
      const session = await startOpenDesignAuthorization(accountId, { interval_secs, low_balance_threshold }, signal);
      if (signal.aborted) return;
      setDesignDevice(session);
      const poll = async () => {
        if (signal.aborted) return;
        if (Date.now() >= Date.parse(session.expires_at)) {
          setDesignAuthError('授权已过期，请重新发起。');
          setDesignDevice(null);
          setDesignAuthorizing(false);
          return;
        }
        try {
          const result = await pollOpenDesignAuthorization(accountId, session.session_id, signal);
          if (signal.aborted) return;
          setDesignAuthError('');
          if (result.status !== 'pending') {
            setDesignDevice(null);
            setDesignAuthorizing(false);
            if (result.status === 'approved') {
              setDesignAuthorized(true);
              setBalControlKey('');
              setBalResult(result.balance ?? null);
              setDesignAuthError(result.balance_error ?? '');
              onNotify(result.balance_error ? 'Open Design 已授权，额度查询失败' : 'Open Design 已授权并刷新额度', result.balance_error ? 'info' : 'success');
              onRefresh();
            } else {
              setDesignAuthError('授权已结束，请重新发起。');
            }
            return;
          }
        } catch (e) {
          if (signal.aborted) return;
          setDesignAuthError(normalizeErrorMessage((e as Error).message));
        }
        window.setTimeout(poll, session.poll_interval_secs * 1000);
      };
      window.setTimeout(poll, session.poll_interval_secs * 1000);
    } catch (e) {
      if (signal.aborted) return;
      setDesignAuthorizing(false);
      setDesignAuthError(normalizeErrorMessage((e as Error).message));
    }
  }

  function openBalanceModal(acc: AccountWithHealth['account']) {
    cancelDesignAuthorization();
    setBalTarget(acc);
    const existing = acc.balance_probe;
    const preset = !existing && acc.platform === 'open_design' ? acc.platform : detectBalancePreset(existing);
    setBalPreset(preset);
    const cfg = existing ?? buildBalancePreset(preset);
    setDesignAuthorized(preset === 'open_design' && cfg.extra_headers.some(([name, value]) =>
      name.toLowerCase() === 'authorization' && /^Bearer vela_ctrl_\S+$/.test(value.trim()),
    ));
    setBalMethod(cfg.method || 'GET');
    setBalUrl(cfg.url_template || '');
    setBalHeaders(preset === 'open_design' || preset === 'a6api' ? '' : formatHeaderLines(cfg.extra_headers));
    setBalControlKey('');
    setBalA6UserId(cfg.extra_headers.find(([name]) => name.toLowerCase() === 'new-api-user')?.[1] ?? '');
    setBalUsedPath(cfg.used_path || '');
    setBalLimitPath(cfg.limit_path || '');
    setBalRemPath(cfg.remaining_path || '');
    setBalDivisor(String(cfg.unit_divisor ?? 1));
    setBalIntervalSecs(String(cfg.interval_secs ?? 0));
    setBalFollowMultiplier(cfg.follow_upstream_multiplier !== false);
    setBalLowThreshold(
      cfg.low_balance_threshold != null ? String(cfg.low_balance_threshold) : '',
    );
    setBalResult(acc.last_balance ?? null);
  }

  function applyBalPreset(next: BalancePreset) {
    cancelDesignAuthorization();
    setBalPreset(next);
    setBalControlKey('');
    if (next === 'custom') return;
    const cfg = buildBalancePreset(next);
    setBalMethod(cfg.method);
    setBalUrl(cfg.url_template);
    setBalHeaders(formatHeaderLines(cfg.extra_headers));
    setBalUsedPath(cfg.used_path || '');
    setBalLimitPath(cfg.limit_path || '');
    setBalRemPath(cfg.remaining_path || '');
    setBalDivisor(String(cfg.unit_divisor));
    setBalIntervalSecs(String(cfg.interval_secs ?? 0));
    setBalFollowMultiplier(cfg.follow_upstream_multiplier !== false);
    setBalLowThreshold(
      cfg.low_balance_threshold != null ? String(cfg.low_balance_threshold) : '',
    );
  }

  function buildBalancePayload(): BalanceProbeConfig {
    const isProviderPreset = balPreset === 'open_design' || balPreset === 'command_code' || balPreset === 'a6api';
    const controlKey = balControlKey.trim().replace(/^Bearer\s+/i, '');
    const interval = Number(balIntervalSecs);
    const threshold = balLowThreshold.trim() ? Number(balLowThreshold) : null;
    if (!Number.isSafeInteger(interval) || interval < 0) throw new Error('自动轮询间隔须为非负整数');
    if (threshold !== null && !Number.isFinite(threshold)) throw new Error('低余额阈值须为有效数字');
    if (balPreset === 'a6api') {
      const headers: [string, string][] = [['New-Api-User', balA6UserId.trim()]];
      if (controlKey) headers.push(['Authorization', controlKey]);
      return {
        ...buildBalancePreset('a6api'),
        extra_headers: headers,
        interval_secs: interval,
        low_balance_threshold: threshold,
      };
    }
    return {
      url_template: isProviderPreset ? buildBalancePreset(balPreset).url_template : balUrl.trim(),
      method: balMethod,
      extra_headers: balPreset === 'open_design'
        ? controlKey ? [['Authorization', `Bearer ${controlKey}`]] : []
        : parseHeaderLines(balHeaders),
      used_path: balUsedPath.trim() || null,
      limit_path: balLimitPath.trim() || null,
      remaining_path: balRemPath.trim() || null,
      unit_divisor: Number(balDivisor) || 1,
      template: balPreset,
      interval_secs: interval,
      low_balance_threshold: threshold,
      follow_upstream_multiplier: balFollowMultiplier,
    };
  }

  function validateBalancePayload(payload: BalanceProbeConfig) {
    if (!payload.url_template) throw new Error('请先填写请求 URL 模板');
    if (payload.template === 'a6api' && !/^[1-9]\d*$/.test(balA6UserId.trim())) {
      throw new Error('请填写 A6API 个人设置中的数字用户 ID');
    }
    if (payload.template === 'open_design') {
      const auth = payload.extra_headers[0]?.[1];
      if (auth ? !/^Bearer vela_ctrl_\S+$/.test(auth) : !designAuthorized) {
        throw new Error('请输入 vela_ctrl_ 开头的 Open Design 控制密钥，或完成官方授权');
      }
    }
  }

  async function handleBatchProbeBalances() {
    setBatchProbingBalances(true);
    try {
      const res = await probeAllAccountBalances();
      onNotify(
        `批量刷新完成：成功 ${res.ok_count} 个，失败 ${res.err_count} 个`,
        res.err_count > 0 && res.ok_count === 0 ? 'error' : 'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBatchProbingBalances(false);
    }
  }

  async function refreshBalance(acc: AccountWithHealth['account']) {
    try {
      await probeAccountBalance(acc.id);
      onNotify('渠道「' + acc.name + '」余额已刷新', 'success');
      onRefresh();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    }
  }

  function schedulingControl(row: AccountWithHealth) {
    const { id } = row.account;
    return <ChannelSchedulingStatus row={row} now={statusNow} clearing={clearingStatusId === id}
      refreshingOAuth={pendingOAuthIds.includes(id)} onRecover={() => void handleClearStatus(id)}
      onRefreshOAuth={() => void runOAuthAction(row, true)} onReauthorize={() => openEditModal(row, true)}
      onUsage={() => void runOAuthAction(row, false)} onBalance={() => void refreshBalance(row.account)} />;
  }

  async function handleClearStatus(accId: string) {
    setClearingStatusId(accId);
    try {
      await clearAccountStatus(accId);
      onNotify('已清除渠道的调度异常标记', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setClearingStatusId(null);
    }
  }

  function openProxyModal(acc: AccountAdminRecord) {
    setProxyTargetAcc(acc);
    setProxyDraftId(acc.proxy_id || '');
  }

  async function handleSaveProxyQuick() {
    if (!proxyTargetAcc) return;
    setSavingProxy(true);
    try {
      await updateAccountProxy(proxyTargetAcc.id, {
        proxy_id: proxyDraftId || null,
      });
      setProxyTargetAcc(null);
      onNotify('渠道代理出站节点已更新', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingProxy(false);
    }
  }

  async function handleTestBalance() {
    if (!balTarget) return;
    setBalTesting(true);
    try {
      const payload = buildBalancePayload();
      validateBalancePayload(payload);
      const res = await probeAccountBalance(balTarget.id, payload);
      setBalResult(res);
      if (balPreset === 'open_design') {
        setDesignAuthorized(true);
        setBalControlKey('');
      }
      onNotify('余额协议探测成功', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBalTesting(false);
    }
  }

  async function handleSaveBalance() {
    if (!balTarget) return;
    setBalSaving(true);
    try {
      const payload = buildBalancePayload();
      validateBalancePayload(payload);
      await setAccountBalanceProbe(balTarget.id, payload);
      closeBalanceModal();
      onNotify('上游余额协议配置已保存', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBalSaving(false);
    }
  }

  async function handleClearBalance() {
    if (!balTarget) return;
    setBalSaving(true);
    try {
      await setAccountBalanceProbe(balTarget.id, null);
      closeBalanceModal();
      onNotify('已清除该渠道的余额协议配置', 'info');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBalSaving(false);
    }
  }

  const radioMethods: { value: OAuthAddMethod; label: string }[] = [
    { value: 'browser', label: 'OAuth 浏览器授权' },
    { value: 'refresh_token', label: 'Refresh Token 快捷登录' },
    { value: 'token', label: 'Access / Refresh 手动导入' },
    { value: 'codex_json', label: 'Codex auth.json 导入' },
  ];

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            渠道管理
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            接入 OpenAI / Anthropic / Gemini / DeepSeek / Kimi / 智谱 / MiniMax 等多平台凭据，自动探测直通协议、同步上游模型与多分组路由绑定
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="btn-secondary inline-flex h-9 items-center gap-1.5 px-3 text-xs" onClick={onRefresh}>
            <RefreshCw className="h-3.5 w-3.5" />刷新状态
          </button>
          <button
            type="button"
            onClick={() => setCostLedgerOpen(true)}
            className="btn-secondary h-9 px-3.5 text-xs"
          >
            包月账单
          </button>
          <button
            type="button"
            disabled={batchProbingBalances}
            onClick={() => void handleBatchProbeBalances()}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${batchProbingBalances ? 'animate-spin' : ''}`} />
            <span>{batchProbingBalances ? '刷新余额中...' : '批量刷新余额'}</span>
          </button>
          <button
            type="button"
            onClick={() => setImportOpen(true)}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <Upload className="h-3.5 w-3.5" />
            <span>导入 JSON</span>
          </button>
          <button
            type="button"
            onClick={openAddModal}
            className="btn-primary inline-flex h-9 items-center px-4 text-xs leading-none"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>新增渠道</span>
          </button>
        </div>
      </div>

      <AntigravityUsageCard />
      {/* Compact 1-row Filter Bar */}
      <div className="surface-card flex flex-wrap items-center gap-3 rounded-2xl p-3.5">
        <div className="relative min-w-0 w-full flex-1 sm:w-auto sm:min-w-[200px]">
          <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
          <FormInput
            type="search"
            aria-label="搜索渠道名称、备注或基准 URL"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索渠道名称、备注或基准 URL..."
            className="input-field h-9 pl-9 text-xs"
          />
        </div>
        <div className="w-40">
          <Select
            size="sm"
            value={platformFilter}
            onChange={setPlatformFilter}
            options={[
              { value: 'all', label: '全部平台' },
              ...PLATFORM_CATALOG.map((p) => ({
                value: p.id,
                label: p.label,
                icon: <PlatformIcon platform={p.id} size={14} />,
              })),
            ]}
          />
        </div>
        <div className="w-44">
          <Select
            size="sm"
            value={groupFilter}
            onChange={setGroupFilter}
            options={[
              { value: 'all', label: '全部分组' },
              ...sortedGroups.map((g) => ({
                value: g.id,
                label: g.name,
                icon: <PlatformIcon platform={g.category} size={14} />,
              })),
            ]}
          />
        </div>
        <div className="w-36">
          <Select
            size="sm"
            value={statusFilter}
            onChange={(v) => setStatusFilter(v as typeof statusFilter)}
            options={[
              { value: 'all', label: '全部状态' },
              { value: 'enabled', label: '仅看启用' },
              { value: 'disabled', label: '已停用' },
              { value: 'blocked', label: '不可调度' },
              { value: 'temporary', label: '临时不可调度' },
              { value: 'limited', label: '部分模型暂停' },
              { value: 'unhealthy', label: '全部异常' },
            ]}
          />
        </div>
        <SegmentedControl
          size="sm"
          value={ownerFilter}
          onChange={(v) => setOwnerFilter(v as typeof ownerFilter)}
          options={[
            { value: 'all', label: '全部来源' },
            { value: 'platform', label: '平台渠道' },
            { value: 'self', label: '用户自建' },
          ]}
        />
      </div>

      {/* Sticky Selection Batch Bar */}
      {selectedIds.length > 0 && (
        <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-emerald-500/35 bg-emerald-500/8 px-4 py-2.5 text-xs">
          <div className="flex items-center gap-2 font-medium text-emerald-700 dark:text-emerald-300">
            <span>已选中 {selectedIds.length} 个渠道</span>
            <button
              type="button"
              onClick={() => setSelectedIds([])}
              className="text-[11px] text-neutral-500 underline-offset-2 hover:underline dark:text-neutral-300"
            >
              清空选择
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => handleBatchEnable(true)}
              className="btn-secondary h-8 px-3 text-[11px]"
            >
              批量启用
            </button>
            <button
              type="button"
              onClick={() => handleBatchEnable(false)}
              className="btn-secondary h-8 px-3 text-[11px]"
            >
              批量停用
            </button>
            <button
              type="button"
              onClick={() => handleConfirmSelectiveExport(selectedIds)}
              className="btn-secondary h-8 px-3 text-[11px]"
            >
              <Download className="h-3 w-3" />
              导出已选 ({selectedIds.length})
            </button>
            <button
              type="button"
              onClick={() => setBatchDeletingOpen(true)}
              className="inline-flex h-8 items-center gap-1 rounded-lg bg-rose-500 px-3 text-[11px] font-medium text-white hover:bg-rose-600"
            >
              <Trash2 className="h-3 w-3" />
              批量删除
            </button>
          </div>
        </div>
      )}

      {/* Channel List: High-Density Desktop Table + Mobile Cards */}
      {filteredAccounts.length === 0 ? (
        <div className="surface-card rounded-2xl p-10 text-center">
          <Server className="mx-auto h-9 w-9 text-neutral-400" />
          <p className="mt-3 text-sm font-medium text-neutral-800 dark:text-neutral-200">
            暂无符合条件的上游渠道
          </p>
          <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
            点击右上角「新增渠道」选择平台与授权方式，或调整上方筛选条件
          </p>
        </div>
      ) : (
        <div className="surface-card overflow-hidden rounded-2xl">
          {/* Desktop High-Density Table */}
          <div className="hidden overflow-x-auto md:block">
            <table className="w-full text-left text-xs">
              <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-400 dark:border-white/8 dark:bg-[#141417]">
                <tr>
                  <th className="w-10 px-4 py-3">
                    <Checkbox
                      ariaLabel="全选当前页渠道"
                      checked={
                        pagedAccounts.length > 0 &&
                        pagedAccounts.every((x) => selectedIds.includes(x.account.id))
                      }
                      indeterminate={
                        pagedAccounts.some((x) => selectedIds.includes(x.account.id)) &&
                        !pagedAccounts.every((x) => selectedIds.includes(x.account.id))
                      }
                      onChange={(checked) => {
                        const pageIds = pagedAccounts.map((x) => x.account.id);
                        if (checked) {
                          setSelectedIds((prev) => Array.from(new Set([...prev, ...pageIds])));
                        } else {
                          setSelectedIds((prev) => prev.filter((id) => !pageIds.includes(id)));
                        }
                      }}
                    />
                  </th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">渠道名称 / 平台 / 端点</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">绑定分组</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">并发 / 代理</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">倍率 / 余额</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">状态与启停</th>
                  <th className="whitespace-nowrap px-4 py-3 text-right font-medium">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                {pagedAccounts.map((row) => {
                  const {
                    account: acc,
                    active_concurrency,
                  } = row;
                  const gids = (acc.group_ids?.length ? acc.group_ids : acc.group_id ? [acc.group_id] : []).filter(Boolean);
                  const boundGroups = gids.map((id) => groupMap[id]).filter(Boolean);
                  const isEnabled = acc.enabled ?? true;
                  const boundProxy = acc.proxy_id ? proxyMap[acc.proxy_id] : null;
                  const isProbing = probingId === acc.id;
                  const checked = selectedIds.includes(acc.id);


                  return (
                    <tr
                      key={acc.id}
                      className={`transition-colors hover:bg-neutral-50/80 dark:hover:bg-white/[0.025] ${
                        !isEnabled ? 'opacity-65' : ''
                      }`}
                    >
                      <td className="px-4 py-3 align-middle">
                        <Checkbox
                          ariaLabel={`选择 ${acc.name}`}
                          checked={checked}
                          onChange={(next) => {
                            setSelectedIds((prev) =>
                              next
                                ? Array.from(new Set([...prev, acc.id]))
                                : prev.filter((x) => x !== acc.id),
                            );
                          }}
                        />
                      </td>
                      <td className="min-w-[235px] max-w-[300px] px-3 py-3 align-middle">
                        <div className="flex items-center gap-2.5">
                          <PlatformIcon platform={acc.platform || 'custom'} size={15} withBadge />
                          <ChannelIdentity row={row} onAssign={() => setAssignmentTarget(row)} />
                        </div>
                      </td>
                      <td className="max-w-[180px] px-3 py-3 align-middle">
                        <div className="flex flex-wrap gap-1">
                          {boundGroups.length === 0 ? (
                            <span className="text-[11px] text-neutral-400">未分组</span>
                          ) : (
                            boundGroups.slice(0, 2).map((group) => (
                              <ChannelGroupBadge key={group.id} group={group} />
                            ))
                          )}
                          <ChannelGroupOverflow groups={boundGroups} />
                        </div>
                      </td>
                      <td className="whitespace-nowrap px-3 py-3 align-middle">
                        <div className="font-mono-num text-[11px] font-medium text-neutral-800 dark:text-neutral-200">
                          并发 {active_concurrency ?? 0}/{acc.concurrency_limit ?? '∞'}
                        </div>
                        <button
                          type="button"
                          onClick={() => openProxyModal(acc)}
                          className="mt-0.5 inline-flex max-w-[140px] items-center gap-1 truncate text-[10px] text-neutral-400 transition hover:text-sky-500"
                        >
                          <Globe className="h-2.5 w-2.5 shrink-0" />
                          <span className="truncate">
                            {boundProxy
                              ? `${boundProxy.country}·${boundProxy.name}`
                              : acc.runtime.proxy.mode === 'direct'
                                ? '直连出站'
                                : acc.runtime.proxy.mode === 'static_proxy'
                                  ? acc.runtime.proxy.url
                                  : acc.runtime.proxy.mode}
                          </span>
                        </button>
                      </td>
                      <td className="min-w-[220px] whitespace-normal px-3 py-3 align-middle">
                        <div className="flex items-center gap-1.5 font-mono-num text-[11px] font-medium text-neutral-800 dark:text-neutral-200">
                          <span>{row.a6_actual_cost ? '上游实扣' : row.monthly_cost ? '包月' : formatMultiplier(acc.cost_multiplier_bps ?? 10000)}</span>
                          {acc.balance_probe && (
                            <button
                              type="button"
                              onClick={() => void refreshBalance(acc)}
                              className="rounded p-0.5 text-neutral-400 transition hover:bg-neutral-100 hover:text-emerald-600 dark:hover:bg-white/10"
                            >
                              <RefreshCw className="h-2.5 w-2.5" />
                            </button>
                          )}
                        </div>
                        <ChannelBalance account={acc} />
                        {acc.balance_probe && acc.last_balance && <div className="mt-1"><BalanceUsageWindows result={acc.last_balance} stats={row.balance_window_stats} /></div>}
                        <div className="mt-1">
                          <AccountUsageWindow
                            compact
                            isOAuth={acc.credential_kind.startsWith('oauth')}
                            quota={acc.oauth_quota}
                            window5hStats={row.window_5h_stats}
                            window7dStats={row.window_7d_stats}
                          />
                        </div>
                        <AntigravityAccountUsage snapshot={row.antigravity_usage} />
                      </td>
                      <td className="whitespace-nowrap px-3 py-3 align-middle">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Switch
                            size="sm"
                            checked={isEnabled}
                            onChange={() => handleToggleEnabled(acc)}
                          />
                          {schedulingControl(row)}
                        </div>
                      </td>
                      <td className="whitespace-nowrap px-4 py-3 text-right align-middle">
                        <div className="inline-flex items-center gap-1.5">
                          <Tooltip content="测试模型对话、生图或协议连通性">
                            <button
                              type="button"
                              onClick={() => setTestTargetAcc(acc)}
                              className="btn-secondary h-7 px-2.5 text-[11px]"
                            >
                              <Play className="h-3 w-3 text-emerald-500" />
                              测试
                            </button>
                          </Tooltip>
                          <button
                            type="button"
                            onClick={() => openEditModal(row)}
                            className="btn-secondary h-7 px-2.5 text-[11px]"
                          >
                            <Pencil className="h-3 w-3" />
                            编辑
                          </button>
                          <Tooltip content="更多操作">
                            <button
                              type="button"
                              data-channel-more-wrap
                              aria-label={`更多操作 · ${acc.name}`}
                              onClick={(e) => openMoreMenu(acc.id, e.currentTarget)}
                              className="btn-secondary h-7 px-2 text-[11px]"
                            >
                              {isProbing ? (
                                <Loader2 className="h-3 w-3 animate-spin text-emerald-500" />
                              ) : (
                                <MoreHorizontal className="h-3.5 w-3.5" />
                              )}
                            </button>
                          </Tooltip>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>

          {/* Mobile Compact Cards */}
          <div className="divide-y divide-neutral-200/70 md:hidden dark:divide-white/8">
            {pagedAccounts.map((row) => {
              const { account: acc, active_concurrency } = row;
              const gids = (acc.group_ids?.length ? acc.group_ids : acc.group_id ? [acc.group_id] : []).filter(Boolean);
              const boundGroups = gids.map((id) => groupMap[id]).filter(Boolean);
              const isEnabled = acc.enabled ?? true;
              const isProbing = probingId === acc.id;
              const checked = selectedIds.includes(acc.id);
              const boundProxy = acc.proxy_id ? proxyMap[acc.proxy_id] : null;
              return (
                <div key={acc.id} className={`space-y-2.5 p-3.5 text-xs ${!isEnabled ? 'opacity-65' : ''}`}>
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 items-start gap-2.5">
                      <div className="pt-1">
                        <Checkbox
                          ariaLabel={`选择 ${acc.name}`}
                          checked={checked}
                          onChange={(next) =>
                            setSelectedIds((prev) =>
                              next
                                ? Array.from(new Set([...prev, acc.id]))
                                : prev.filter((x) => x !== acc.id),
                            )
                          }
                        />
                      </div>
                      <PlatformIcon platform={acc.platform || 'custom'} size={15} withBadge />
                      <ChannelIdentity row={row} onAssign={() => setAssignmentTarget(row)} />
                    </div>
                    <div className="shrink-0">
                      <Switch size="sm" checked={isEnabled} onChange={() => handleToggleEnabled(acc)} />
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
                    <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 dark:bg-white/8">
                      并发 {active_concurrency ?? 0}/{acc.concurrency_limit ?? '∞'}
                    </span>
                    <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 dark:bg-white/8">
                      {row.a6_actual_cost ? '上游实扣' : row.monthly_cost ? '包月' : formatMultiplier(acc.cost_multiplier_bps ?? 10000)}
                    </span>
                    {boundGroups.map((group) => <ChannelGroupBadge key={group.id} group={group} />)}
                    {boundGroups.length === 0 && <span className="text-neutral-500">未分组</span>}
                  </div>
                  {schedulingControl(row)}
                  <button type="button" onClick={() => openProxyModal(acc)}
                    className="flex max-w-full items-start gap-1 text-left text-[10px] text-neutral-500 dark:text-neutral-400">
                    <Globe className="mt-0.5 h-3 w-3 shrink-0" />
                    <span className="[overflow-wrap:anywhere]">{boundProxy
                      ? `${boundProxy.country} · ${boundProxy.name}`
                      : acc.runtime.proxy.mode === 'direct' ? '直连出站' : '已配置代理'}</span>
                  </button>

                  <ChannelBalance account={acc} />
                  {acc.balance_probe && acc.last_balance && <BalanceUsageWindows result={acc.last_balance} stats={row.balance_window_stats} />}
                  {acc.credential_kind.startsWith('oauth') && acc.oauth_quota && (
                    <AccountUsageWindow compact isOAuth quota={acc.oauth_quota} window5hStats={row.window_5h_stats} window7dStats={row.window_7d_stats} />
                  )}
                  <AntigravityAccountUsage snapshot={row.antigravity_usage} />
                  <div className="flex flex-wrap items-center justify-end gap-1.5 pt-1">
                    <button
                      type="button"
                      onClick={() => setTestTargetAcc(acc)}
                      className="btn-secondary h-7 px-2.5 text-[11px]"
                    >
                      <Play className="h-3 w-3 text-emerald-500" />
                      测试
                    </button>
                    <button
                      type="button"
                      onClick={() => openEditModal(row)}
                      className="btn-secondary h-7 px-2.5 text-[11px]"
                    >
                      <Pencil className="h-3 w-3" />
                      编辑
                    </button>
                    <button
                      type="button"
                      data-channel-more-wrap
                      aria-label={`更多操作 · ${acc.name}`}
                      onClick={(e) => openMoreMenu(acc.id, e.currentTarget)}
                      className="btn-secondary h-7 px-2 text-[11px]"
                    >
                      {isProbing ? (
                        <Loader2 className="h-3 w-3 animate-spin text-emerald-500" />
                      ) : (
                        <MoreHorizontal className="h-3.5 w-3.5" />
                      )}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>

          {/* Pagination Footer */}
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={filteredAccounts.length}
            unitLabel="个渠道"
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => setPageSize(n as 20 | 50 | 100)}
          />
        </div>
      )}

      {assignmentTarget && (
        <AccountAssignmentDialog row={assignmentTarget} groups={groups} onClose={() => setAssignmentTarget(null)} onSaved={() => {
          setAssignmentTarget(null);
          onNotify('账号归属已更新', 'success');
          onRefresh();
        }} />
      )}

      {/* Portal More Menu (zero clipping inside scrollable table) */}
      {typeof document !== 'undefined' &&
        moreMenuState &&
        (() => {
          const item = accounts.find((a) => a.account.id === moreMenuState.id);
          if (!item) return null;
          const acc = item.account;
          const isPendingDel = pendingDeleteAccId === acc.id;
          const isOAuth = acc.credential_kind.startsWith('oauth');
          const isCodexOAuth = acc.credential_kind === 'oauth:ChatGptCodex';
          const oauthPending = pendingOAuthIds.includes(acc.id);
          const oauthActions = [
            { label: '查询额度', icon: Radar, action: () => void runOAuthAction(item, false) },
            { label: '刷新令牌', icon: RefreshCw, action: () => void runOAuthAction(item, true) },
            ...(isCodexOAuth ? [
              { label: '重新授权', icon: KeyRound, action: () => { setMoreMenuState(null); openEditModal(item, true); } },
              { label: '查看重置次数', icon: CalendarClock, action: () => {
                setMoreMenuState(null);
                setCreditResult(null);
                setCreditError('');
                setCreditTarget(acc);
              } },
            ] : []),
          ];
          return createPortal(
            <div
              data-channel-more-menu
              style={{
                position: 'fixed',
                top: moreMenuState.top,
                left: moreMenuState.left,
                width: 168,
                maxHeight: window.innerHeight - moreMenuState.top - 8,
                zIndex: 120,
              }}
              className="overflow-y-auto rounded-xl border border-neutral-200/90 bg-white/98 p-1.5 shadow-2xl backdrop-blur-xl dark:border-white/12 dark:bg-[#18181D]/98"
            >
              <button
                type="button"
                onClick={() => {
                  setMoreMenuState(null);
                  setDetailAccId(acc.id);
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Eye className="h-3.5 w-3.5 text-neutral-400" />
                渠道详情
              </button>
              <button type="button" onClick={() => { setMoreMenuState(null); setAssignmentTarget(item); }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8">
                <ArrowRight className="h-3.5 w-3.5 text-cyan-500" />{isUserOwnedChannel(item) ? '账号归属与使用者' : '转为自建账号'}
              </button>
              {isOAuth && (
                <>
                  {oauthActions.map(({ label, icon: Icon, action }) => (
                    <button
                      key={label}
                      type="button"
                      onClick={action}
                      disabled={oauthPending}
                      className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 disabled:opacity-50 dark:text-neutral-200 dark:hover:bg-white/8"
                    >
                      <Icon className="h-3.5 w-3.5 text-sky-500" />
                      {label}
                    </button>
                  ))}
                  <div className="my-1 border-t border-neutral-200/70 dark:border-white/8" />
                </>
              )}
              <button
                type="button"
                onClick={() => {
                  setMoreMenuState(null);
                  setTestTargetAcc(acc);
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Play className="h-3.5 w-3.5 text-emerald-500" />
                测试连接
              </button>
              {!item.managed_command_code_balance && <button
                type="button"
                onClick={() => {
                  setMoreMenuState(null);
                  openBalanceModal(acc);
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Coins className="h-3.5 w-3.5 text-neutral-400" />
                余额协议
              </button>}
              <button
                type="button"
                onClick={() => {
                  setMoreMenuState(null);
                  openProxyModal(acc);
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Globe className="h-3.5 w-3.5 text-sky-500" />
                调整代理
              </button>
              {!isUserOwnedChannel(item) && <button
                type="button"
                onClick={() => {
                  setMoreMenuState(null);
                  openCostModal(acc);
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Sparkles className="h-3.5 w-3.5 text-amber-500" />
                成本设置
              </button>}
              <button
                type="button"
                onClick={async () => {
                  setMoreMenuState(null);
                  try {
                    await duplicateAccount(acc.id);
                    onNotify(`已复制渠道「${acc.name}」`, 'success');
                    onRefresh();
                  } catch (e) {
                    onNotify(normalizeErrorMessage((e as Error).message), 'error');
                  }
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
              >
                <Copy className="h-3.5 w-3.5 text-neutral-400" />
                复制渠道
              </button>
              <div className="my-1 border-t border-neutral-200/70 dark:border-white/8" />
              <button
                type="button"
                onClick={() => {
                  if (isPendingDel) {
                    setMoreMenuState(null);
                    setPendingDeleteAccId(null);
                    void performDeleteChannel(acc);
                  } else {
                    setPendingDeleteAccId(acc.id);
                  }
                }}
                className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs font-medium transition ${
                  isPendingDel
                    ? 'bg-rose-600 text-white hover:bg-rose-700'
                    : 'text-rose-600 hover:bg-rose-500/10 dark:text-rose-400'
                }`}
              >
                <Trash2 className="h-3.5 w-3.5" />
                {isPendingDel ? '确认删除（再点确认）' : '删除渠道'}
              </button>
            </div>,
            document.body,
          );
        })()}

      <Dialog open={Boolean(creditTarget)} onClose={() => setCreditTarget(null)} title={`${creditTarget?.name ?? ''} · Codex 重置次数`} maxWidthClass="max-w-sm">
        {creditError ? (
          <p className="text-xs text-rose-500">{creditError}</p>
        ) : creditResult ? (
          <div className="space-y-3">
            <div className="surface-subtle flex items-center justify-between rounded-xl p-3">
              <span className="text-xs text-neutral-500 dark:text-neutral-400">剩余重置次数</span>
              <strong className="font-mono-num text-base">{creditResult.available_count} 次</strong>
            </div>
            {creditResult.expirations.length > 0 && (
              <div className="space-y-1 text-xs text-neutral-600 dark:text-neutral-300">
                <div className="font-medium">到期明细</div>
                <ul className="max-h-48 space-y-1 overflow-auto font-mono-num text-[11px]">
                  {creditResult.expirations.map((expiration, index) => (
                    <li key={`${expiration}-${index}`}>{new Date(expiration).toLocaleString('zh-CN', { hour12: false })}</li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ) : (
          <p className="py-2 text-xs text-neutral-500 dark:text-neutral-400">正在查询上游重置次数…</p>
        )}
      </Dialog>

      {/* Add / Edit Channel Dialog (LinkSyncx-style 14-platform + dynamic AccountType + 2-Step OAuth) */}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={reauthorizing ? `重新授权 · ${aName}` : editingAccId ? '编辑账号' : '添加账号'}
        maxWidthClass="max-w-4xl"
      >
        {/* 2-Step OAuth Indicator */}
        {isOAuthBrowserFlow && !reauthorizing && (
          <div className="mb-5 flex items-center justify-center gap-4 border-b border-neutral-200/70 pb-4 dark:border-white/8">
            <div className="flex items-center gap-2">
              <span
                className={`flex h-7 w-7 items-center justify-center rounded-full text-xs font-semibold ${
                  step >= 1
                    ? 'bg-emerald-500 text-white'
                    : 'bg-neutral-200 text-neutral-500 dark:bg-white/10'
                }`}
              >
                1
              </span>
              <span className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
                授权方式
              </span>
            </div>
            <div className="h-px w-10 bg-neutral-300 dark:bg-white/15" />
            <div className="flex items-center gap-2">
              <span
                className={`flex h-7 w-7 items-center justify-center rounded-full text-xs font-semibold ${
                  step === 2
                    ? 'bg-emerald-500 text-white'
                    : 'bg-neutral-200 text-neutral-500 dark:bg-white/10 dark:text-neutral-400'
                }`}
              >
                2
              </span>
              <span className="text-xs font-medium text-neutral-500 dark:text-neutral-400">
                {oauthProviderLabel} 账号授权
              </span>
            </div>
          </div>
        )}

        {step === 1 ? (
          <form
            autoComplete="off"
            onSubmit={(e) => {
              e.preventDefault();
              if (isOAuthBrowserFlow) {
                handleStep1Next();
              } else {
                persistChannel();
              }
            }}
            className="space-y-4 text-xs"
          >
            {/* Account Name & Note (matching LinkSyncx layout) */}
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">账号名称</label>
              <FormInput
                name="refract_channel_name"
                value={aName}
                onChange={(e) => setAName(e.target.value)}
                placeholder="请输入账号名称"
                className="input-field h-9 text-xs"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">备注</label>
              <FormTextarea
                rows={2}
                name="refract_channel_note"
                value={aNote}
                onChange={(e) => setANote(e.target.value)}
                placeholder="请输入备注（可选，例如用途说明或账号标签）"
                className="input-field text-xs leading-relaxed"
              />
            </div>

            {/* 2-Row 8-Platform Segmented Selector (4 + 4 balanced grid) */}
            <div className="space-y-2">
              <label className="block text-[11px] font-medium text-neutral-500">平台</label>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-neutral-200/80 bg-[#F1F2F4] p-1 sm:grid-cols-4 dark:border-white/10 dark:bg-[#141417]">
                {row1Platforms.map((p) => {
                  const active = aPlatform === p.id;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => handleSelectPlatform(p.id)}
                      className={`flex items-center justify-center gap-2 whitespace-nowrap rounded-lg px-3 py-2 text-xs font-medium transition ${
                        active
                          ? `bg-white shadow-xs dark:bg-[#232329] ${p.accentText}`
                          : 'text-neutral-600 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-neutral-200'
                      }`}
                    >
                      <PlatformIcon platform={p.id} size={15} />
                      <span>{p.label}</span>
                    </button>
                  );
                })}
              </div>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-neutral-200/80 bg-[#F1F2F4] p-1 sm:grid-cols-5 dark:border-white/10 dark:bg-[#141417]">
                {row2Platforms.map((p) => {
                  const active = aPlatform === p.id;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => handleSelectPlatform(p.id)}
                      className={`flex items-center justify-center gap-2 whitespace-nowrap rounded-lg px-3 py-2 text-xs font-medium transition ${
                        active
                          ? `bg-white shadow-xs dark:bg-[#232329] ${p.accentText}`
                          : 'text-neutral-600 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-neutral-200'
                      }`}
                    >
                      <PlatformIcon platform={p.id} size={15} />
                      <span>{p.label}</span>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Dynamic Account Type Cards */}
            <div>
              <label className="mb-2 block text-[11px] font-medium text-neutral-500">账号类型</label>
              <div
                className={`grid gap-2.5 ${
                  selectedPlatformSpec.accountTypes.length >= 4
                    ? 'grid-cols-2 sm:grid-cols-4'
                    : selectedPlatformSpec.accountTypes.length === 3
                      ? 'grid-cols-1 sm:grid-cols-3'
                      : selectedPlatformSpec.accountTypes.length === 2
                        ? 'grid-cols-1 sm:grid-cols-2'
                        : 'grid-cols-1'
                }`}
              >
                {selectedPlatformSpec.accountTypes.map((typeSpec) => {
                  const active = selectedTypeSpec.id === typeSpec.id;
                  return (
                    <button
                      key={typeSpec.id}
                      type="button"
                      onClick={() => handleSelectAccountType(typeSpec)}
                      className={`flex items-center gap-2.5 rounded-xl border-2 p-3 text-left transition ${
                        active
                          ? selectedPlatformSpec.activeBorder
                          : 'border-neutral-200/80 hover:border-neutral-300 dark:border-white/10 dark:hover:border-white/20'
                      }`}
                    >
                      <span
                        className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg ${
                          active
                            ? selectedPlatformSpec.activeIconBg
                            : 'bg-neutral-100 text-neutral-500 dark:bg-white/10 dark:text-neutral-400'
                        }`}
                      >
                        {typeCardIcon(typeSpec.authMode)}
                      </span>
                      <div className="min-w-0">
                        <div className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                          {typeSpec.title}
                        </div>
                        <div className="truncate text-[10px] text-neutral-500 dark:text-neutral-400">
                          {typeSpec.subtitle}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Auth Method Selection (Custom Radio Pills - ZERO native input[type=radio]) */}
            {selectedTypeSpec.authMode === 'oauth' && (
              <div className="space-y-2.5">
                <label className="block text-[11px] font-medium text-neutral-500">添加方式</label>
                <div className="flex flex-wrap gap-2">
                  {radioMethods.map((m) => {
                    const active = aOauthMethod === m.value;
                    return (
                      <button
                        key={m.value}
                        type="button"
                        onClick={() => setAOauthMethod(m.value)}
                        className={`inline-flex items-center gap-2 rounded-xl border px-3 py-1.5 text-xs font-medium transition ${
                          active
                            ? 'border-emerald-500/60 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                            : 'border-neutral-200/80 text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:text-neutral-300'
                        }`}
                      >
                        <span
                          className={`flex h-3.5 w-3.5 items-center justify-center rounded-full border ${
                            active ? 'border-emerald-500' : 'border-neutral-400'
                          }`}
                        >
                          {active && <span className="h-1.5 w-1.5 rounded-full bg-emerald-500" />}
                        </span>
                        {m.label}
                      </button>
                    );
                  })}
                </div>
              </div>
            )}

            {/* Auth Credentials */}
            {isOAuthBrowserFlow ? (
              <div className="space-y-2 rounded-xl border border-emerald-500/25 bg-emerald-500/6 p-3.5">
                <div className="font-medium text-emerald-700 dark:text-emerald-300">
                  已选择 {oauthProviderLabel} 浏览器授权
                </div>
                <p className="text-[11px] leading-relaxed text-neutral-600 dark:text-neutral-300">
                  确认下方代理与分组配置后点击右下角「下一步」，生成 PKCE 授权链接并粘贴回调 URL 即可完成授权。
                </p>
                {(editingAccId && (aOauthExpiresAt || aOauthEmail || aOauthSubExpiresAt)) && (
                  <div className="text-[11px] text-neutral-600 dark:text-neutral-300">
                    当前凭据：{aOauthEmail || '已授权'}{aOauthPlanType ? ` · ${aOauthPlanType}` : ''}
                    {aOauthSubExpiresAt ? ` · 订阅到期 ${new Date(aOauthSubExpiresAt).toLocaleDateString('zh-CN')}` : ''}
                  </div>
                )}
              </div>
            ) : selectedTypeSpec.authMode === 'oauth' && aOauthMethod === 'refresh_token' ? (
              <div className="surface-subtle space-y-2.5 rounded-xl p-3.5">
                <label className="block text-[11px] font-medium text-neutral-500">
                  输入 Refresh Token 快捷换取完整 OAuth 凭据
                </label>
                <div className="flex gap-2">
                  <FormInput
                    type="password"
                    name="refract_oauth_refresh_quick"
                    value={aOauthRefresh}
                    onChange={(e) => setAOauthRefresh(e.target.value)}
                    placeholder="粘贴 Refresh Token..."
                    className="input-field h-8.5 flex-1 font-mono text-[11px]"
                  />
                  <button
                    type="button"
                    disabled={oauthExchanging || !aOauthRefresh.trim()}
                    onClick={handleExchangeRefreshTokenDraft}
                    className="btn-primary h-8.5 px-3 text-[11px] disabled:opacity-50"
                  >
                    {oauthExchanging ? '兑换中...' : '立即兑换'}
                  </button>
                </div>
                {aOauthAccess && (
                  <div className="text-[11px] text-emerald-600 dark:text-emerald-400">
                    ✓ 已兑换 Access Token{aOauthEmail ? ` · ${aOauthEmail}` : ''}{aOauthPlanType ? ` (${aOauthPlanType})` : ''}
                  </div>
                )}
              </div>
            ) : selectedTypeSpec.authMode === 'oauth' && aOauthMethod === 'codex_json' ? (
              <div className="surface-subtle space-y-2 rounded-xl p-3.5">
                <label className="block text-[11px] font-medium text-neutral-500">
                  粘贴 Codex CLI auth.json 内容（~/.codex/auth.json）
                </label>
                <FormTextarea
                  rows={4}
                  value={aCodexJson}
                  onChange={(e) => setACodexJson(e.target.value)}
                  placeholder='{ "tokens": { "access_token": "...", "refresh_token": "...", "account_id": "..." } }'
                  className="input-field font-mono text-[11px]"
                />
              </div>
            ) : selectedTypeSpec.authMode === 'oauth' && aOauthMethod === 'token' ? (
              <div className="surface-subtle grid grid-cols-1 gap-2.5 rounded-xl p-3.5 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block text-[10px] text-neutral-500">Access Token</label>
                  <FormInput
                    type="password"
                    name="refract_oauth_access"
                    value={aOauthAccess}
                    onChange={(e) => setAOauthAccess(e.target.value)}
                    placeholder={editingAccId ? '留空保持原 Token' : '粘贴 Access Token'}
                    className="input-field h-8 font-mono text-[11px]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[10px] text-neutral-500">Refresh Token（可选）</label>
                  <FormInput
                    type="password"
                    name="refract_oauth_refresh"
                    value={aOauthRefresh}
                    onChange={(e) => setAOauthRefresh(e.target.value)}
                    className="input-field h-8 font-mono text-[11px]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[10px] text-neutral-500">Account ID / UUID（可选）</label>
                  <FormInput
                    name="refract_oauth_acc_id"
                    value={aOauthAccountId}
                    onChange={(e) => setAOauthAccountId(e.target.value)}
                    className="input-field h-8 font-mono text-[11px]"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[10px] text-neutral-500">Token 刷新端点</label>
                  <FormInput
                    name="refract_oauth_token_url"
                    value={aOauthTokenUrl}
                    onChange={(e) => setAOauthTokenUrl(e.target.value)}
                    className="input-field h-8 font-mono text-[11px]"
                  />
                </div>
              </div>
            ) : (
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                  上游 API Key / 认证密钥
                </label>
                <div className="relative">
                  <FormInput
                    type={showKey ? 'text' : 'password'}
                    name="refract_upstream_secret_token"
                    value={aKey}
                    onChange={(e) => setAKey(e.target.value)}
                    placeholder={editingAccId ? '留空表示保持原有密钥不变' : 'sk-...'}
                    className="input-field h-9 pr-9 font-mono text-xs"
                  />
                  <button
                    type="button"
                    onClick={() => setShowKey((v) => !v)}
                    className="absolute top-1/2 right-2.5 -translate-y-1/2 text-neutral-400 hover:text-neutral-600"
                  >
                    {showKey ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                  </button>
                </div>
              </div>
            )}

            {/* Schedule & Concurrency */}
            <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">调度角色</label>
                <Select
                  size="sm"
                  value={aRole}
                  onChange={(v) => setARole(v as 'primary' | 'backup')}
                  options={[
                    { value: 'primary', label: '主用 (Primary)' },
                    { value: 'backup', label: '备用 (Backup)' },
                  ]}
                />
              </div>
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">优先级（越小越优先）</label>
                <FormInput
                  name="refract_channel_priority"
                  type="number"
                  value={aPriority}
                  onChange={(e) => setAPriority(e.target.value)}
                  className="input-field font-mono-num h-9 text-xs"
                />
              </div>
              <label className="block">
                <span className="mb-1.5 block text-[11px] font-medium text-neutral-500">同级权重</span>
                <FormInput type="number" min={1} step={1} value={aWeight}
                  onChange={(e) => setAWeight(e.target.value)} className="input-field font-mono-num h-9 text-xs" />
              </label>
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">并发上限（留空不限）</label>
                <FormInput
                  name="refract_channel_conc"
                  type="number"
                  min="1"
                  value={aConcurrency}
                  onChange={(e) => setAConcurrency(e.target.value)}
                  placeholder="不限"
                  className="input-field font-mono-num h-9 text-xs"
                />
              </div>
            </div>

            {/* Base URL + Collapsible Protocol Overrides */}
            <div className="space-y-2.5">
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">上游基准 URL</label>
                <FormInput
                  name="refract_base_endpoint_url"
                  value={aBaseUrl}
                  onChange={(e) => setABaseUrl(e.target.value)}
                  placeholder="https://api.openai.com/v1"
                  className="input-field h-9 font-mono text-xs"
                />
              </div>

              <button
                type="button"
                onClick={() => setShowOverrides((v) => !v)}
                className="inline-flex items-center gap-1 text-[11px] font-medium text-neutral-500 hover:text-neutral-800 dark:hover:text-neutral-200"
              >
                {showOverrides ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
                展开各协议独立端点覆盖（Chat / Responses / Messages / Gemini）
              </button>

              {showOverrides && (
                <div className="grid grid-cols-1 gap-2.5 rounded-xl border border-neutral-200/80 p-3 sm:grid-cols-2 dark:border-white/10">
                  <div>
                    <label className="mb-1 block text-[10px] text-neutral-500">Chat Completions 覆盖</label>
                    <FormInput
                      name="refract_ov_chat_endpoint"
                      value={aOverrideChat}
                      onChange={(e) => setAOverrideChat(e.target.value)}
                      placeholder="留空则按基准 URL 自动拼接"
                      className="input-field h-8 font-mono text-[11px]"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10px] text-neutral-500">Responses API 覆盖</label>
                    <FormInput
                      name="refract_ov_resp_endpoint"
                      value={aOverrideResp}
                      onChange={(e) => setAOverrideResp(e.target.value)}
                      placeholder="留空则按基准 URL 自动拼接"
                      className="input-field h-8 font-mono text-[11px]"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10px] text-neutral-500">Anthropic 端点覆盖</label>
                    <FormInput
                      name="refract_ov_anthropic_endpoint"
                      value={aOverrideMessages}
                      onChange={(e) => setAOverrideMessages(e.target.value)}
                      placeholder="留空则按基准 URL 自动拼接"
                      className="input-field h-8 font-mono text-[11px]"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[10px] text-neutral-500">Gemini 端点覆盖</label>
                    <FormInput
                      name="refract_ov_gemini_endpoint"
                      value={aOverrideGemini}
                      onChange={(e) => setAOverrideGemini(e.target.value)}
                      placeholder="留空则按基准 URL 自动拼接"
                      className="input-field h-8 font-mono text-[11px]"
                    />
                  </div>
                </div>
              )}
            </div>

            {/* Aligned Outbound Proxy & Responses WebSocket Row (Exact h-9 + Top Labels) */}
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                  绑定出站代理（来自统一代理池）
                </label>
                <ProxySelect nodes={poolItems} value={aProxyId} onChange={(value) => {
                  if (value !== aProxyId) clearOAuthLink();
                  setAProxyId(value);
                }} />
              </div>

              <div>
                {selectedTypeSpec.oauthProvider === 'chat_gpt_codex' && (
                  <div className="mb-3"><OAuthServiceTierSelect value={codexServiceTier} onChange={setCodexServiceTier} /></div>
                )}
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                  长连接与传输特性
                </label>
                <div className="flex h-9 items-center justify-between gap-3 rounded-[10px] border border-neutral-200/90 bg-[#F1F2F4] px-3 dark:border-white/10 dark:bg-[#18181B]">
                  <span className="truncate text-xs font-medium text-neutral-800 dark:text-neutral-100">
                    标记上游支持 Responses WebSocket
                  </span>
                  <Switch size="sm" checked={aResponsesWs} onChange={setAResponsesWs} />
                </div>
                {selectedTypeSpec.oauthProvider === 'chat_gpt_codex' && (
                  <div className="mt-2 flex min-h-9 items-center justify-between gap-3 rounded-[10px] border border-neutral-200/90 bg-[#F1F2F4] px-3 dark:border-white/10 dark:bg-[#18181B]">
                    <span className="text-xs font-medium text-neutral-800 dark:text-neutral-100">
                      压缩 Codex HTTP 请求（zstd）
                    </span>
                    <Switch size="sm" checked={codexCompression} onChange={setCodexCompression} />
                  </div>
                )}
              </div>
            </div>

            {/* Card 1: Model Whitelist Restriction */}
            <div className="space-y-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA]/60 p-4 dark:border-white/10 dark:bg-white/[0.02]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <div className="flex items-center gap-2 font-semibold text-neutral-900 dark:text-neutral-50">
                    <span>模型限制（模型白名单）</span>
                    <span className="rounded-md bg-neutral-900/6 px-2 py-0.5 text-[10px] font-medium text-neutral-600 dark:bg-white/10 dark:text-neutral-300">
                      上游模型 {aUpstreamModels.length}
                    </span>
                  </div>
                  <div className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
                    控制该渠道可参与调度的模型范围，支持拉取上游模型后直接勾选
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={fetchingModels}
                    onClick={handleFetchModelsInModal}
                    className="btn-secondary h-8 px-3 text-[11px]"
                  >
                    <RefreshCw className={`h-3 w-3 ${fetchingModels ? 'animate-spin' : ''}`} />
                    获取上游模型
                  </button>
                  <SegmentedControl
                    size="sm"
                    value={aRestrictModels ? 'custom' : 'all'}
                    onChange={(v) => setARestrictModels(v === 'custom')}
                    options={[
                      { value: 'all', label: '不限制（全部模型）' },
                      { value: 'custom', label: `仅允许白名单 (${aAllowedModels.length})` },
                    ]}
                  />
                </div>
              </div>

              {aRestrictModels ? (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="relative min-w-0 w-full flex-1 sm:w-auto sm:min-w-[180px]">
                      <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                      <FormInput
                        value={modelSearch}
                        onChange={(e) => setModelSearch(e.target.value)}
                        placeholder="过滤可选模型..."
                        className="input-field h-8 pl-8 text-xs"
                      />
                    </div>
                    <button
                      type="button"
                      onClick={() => setAAllowedModels([...selectableModels])}
                      className="btn-secondary h-8 px-2.5 text-[11px]"
                    >
                      全选
                    </button>
                    <button
                      type="button"
                      onClick={() => setAAllowedModels([])}
                      className="btn-secondary h-8 px-2.5 text-[11px]"
                    >
                      清空
                    </button>
                    <div className="flex items-center gap-1.5">
                      <FormInput
                        value={customModelDraft}
                        onChange={(e) => setCustomModelDraft(e.target.value)}
                        placeholder="补充模型 ID"
                        className="input-field h-8 w-36 font-mono text-xs"
                      />
                      <button
                        type="button"
                        onClick={() => {
                          const clean = customModelDraft.trim();
                          if (!clean) return;
                          if (!aAllowedModels.includes(clean)) {
                            setAAllowedModels((prev) => [...prev, clean]);
                          }
                          if (!aUpstreamModels.includes(clean)) {
                            setAUpstreamModels((prev) => [...prev, clean]);
                          }
                          setCustomModelDraft('');
                        }}
                        className="btn-secondary h-8 px-2.5 text-[11px]"
                      >
                        追加
                      </button>
                    </div>
                  </div>
                  <div className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-neutral-200/80 bg-white/80 p-2.5 dark:border-white/10 dark:bg-black/25">
                    {filteredSelectableModels.map((m) => {
                      const checked = aAllowedModels.includes(m);
                      return (
                        <button
                          key={m}
                          type="button"
                          onClick={() =>
                            setAAllowedModels((prev) =>
                              prev.includes(m) ? prev.filter((x) => x !== m) : [...prev, m],
                            )
                          }
                          className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-mono text-[11px] transition ${
                            checked
                              ? 'border-emerald-500/60 bg-emerald-500/12 font-semibold text-emerald-700 dark:text-emerald-300'
                              : 'border-neutral-200/80 text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:text-neutral-300'
                          }`}
                        >
                          <ModelIcon model={m} size={13} />
                          {checked && <Check className="h-3 w-3" />}
                          {m}
                        </button>
                      );
                    })}
                    {filteredSelectableModels.length === 0 && (
                      <span className="text-[11px] text-neutral-400">暂无匹配模型，请点击「获取上游模型」或在右侧补充</span>
                    )}
                  </div>
                </div>
              ) : (
                <div className="space-y-2 rounded-lg border border-dashed border-neutral-300/90 bg-white/50 p-3 dark:border-white/12 dark:bg-black/15">
                  <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                    使用上游同步的模型，平台请求仍受分组模型范围限制。点击模型可为这个渠道单独设限。
                  </div>
                  <div className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto">
                    {selectableModels.map((m) => (
                      <button
                        key={m}
                        type="button"
                        onClick={() => {
                          setARestrictModels(true);
                          setAAllowedModels([m]);
                        }}
                        className="inline-flex items-center gap-1 rounded-lg border border-neutral-200/80 px-2 py-0.5 font-mono text-[11px] text-neutral-600 transition hover:border-emerald-500/50 hover:text-emerald-600 dark:border-white/10 dark:text-neutral-300"
                      >
                        <ModelIcon model={m} size={12} />
                        + {m}
                      </button>
                    ))}
                    {selectableModels.length === 0 && (
                      <span className="text-[11px] text-neutral-400">可点击右上角「获取上游模型」自动同步可用模型列表</span>
                    )}
                  </div>
                </div>
              )}
            </div>

            {/* Card 2: Model Mapping */}
            <div className="space-y-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA]/60 p-4 dark:border-white/10 dark:bg-white/[0.02]">
              <div>
                <div className="font-semibold text-neutral-900 dark:text-neutral-50">
                  渠道模型映射
                </div>
                <div className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
                  将请求模型名或分组映射的目标改为此渠道使用的上游模型 ID。
                </div>
              </div>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-[1fr_auto_1fr_auto] sm:items-center">
                <FormInput
                  value={mapFromDraft}
                  onChange={(e) => setMapFromDraft(e.target.value)}
                  placeholder="请求模型名，如 deepseek-v4.1-flash"
                  className="input-field h-9 font-mono text-xs"
                />
                <span className="hidden shrink-0 text-center text-neutral-400 sm:block">→</span>
                <Select
                  size="sm"
                  searchable
                  allowCustom
                  menuMinWidth={360}
                  searchPlaceholder="搜索或输入上游实际模型 ID..."
                  value={mapToDraft}
                  onChange={setMapToDraft}
                  placeholder="选择或输入上游实际模型"
                  options={selectableModels.map((m) => ({
                    value: m,
                    label: m,
                    icon: <ModelIcon model={m} size={14} />,
                  }))}
                />
                <button
                  type="button"
                  onClick={() => {
                    if (!mapFromDraft.trim() || !mapToDraft.trim()) return;
                    setAMappings((prev) => [
                      ...prev.filter((r) => r.from !== mapFromDraft.trim()),
                      { from: mapFromDraft.trim(), to: mapToDraft.trim() },
                    ]);
                    setMapFromDraft('');
                    setMapToDraft('');
                  }}
                  className="btn-secondary h-9 shrink-0 px-3 text-[11px]"
                >
                  添加映射
                </button>
              </div>
              {aMappings.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {aMappings.map((row) => (
                    <span
                      key={row.from}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-white/80 px-2.5 py-1 font-mono text-[11px] text-neutral-700 dark:bg-white/10 dark:text-neutral-200"
                    >
                      <ModelIcon model={row.to} size={12} />
                      {row.from} → {row.to}
                      <button
                        type="button"
                        onClick={() =>
                          setAMappings((prev) => prev.filter((r) => r.from !== row.from))
                        }
                        className="text-rose-500 hover:text-rose-600"
                      >
                        ×
                      </button>
                    </span>
                  ))}
                </div>
              )}
            </div>

            {/* Bound Routing Groups (ALWAYS AT BOTTOM!) */}
            {/* Advanced Scheduling: Pool Mode, Temp Unschedulable & Protocol Policies */}
            <div className="space-y-3 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-2">
                  <ShieldAlert className="h-4 w-4 text-sky-500" />
                  <div>
                    <div className="font-semibold text-neutral-800 dark:text-neutral-100">
                      调度策略、池模式与高级控制
                    </div>
                    <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                      池模式同号重试、自定义临时不可调度规则、5h/7d 自动暂停阈值、Warmup 拦截与 Beta 屏蔽
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => setShowAdvancedRouting((v) => !v)}
                  className="btn-secondary h-7.5 px-2.5 text-[11px]"
                >
                  {showAdvancedRouting ? '收起' : '展开配置'}
                </button>
              </div>

              {showAdvancedRouting && (
                <div className="space-y-3 border-t border-neutral-200/70 pt-3 dark:border-white/8">
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <div className="surface-subtle space-y-2 rounded-lg p-3">
                      <div className="flex items-center justify-between">
                        <span className="font-medium text-neutral-800 dark:text-neutral-100">启用池模式 (Pool Mode)</span>
                        <Switch size="sm" checked={aPoolMode} onChange={setAPoolMode} />
                      </div>
                      <p className="text-[11px] text-neutral-500 dark:text-neutral-400">
                        {aPoolMode ? '上游错误按请求处理。配置的临时停调规则仍生效。' : '内置 HTTP 529 过载冷却为 10 分钟。'}
                      </p>
                      {aPoolMode && (
                        <div className="grid grid-cols-2 gap-2 pt-1">
                          <div>
                            <label className="mb-1 block text-[10px] text-neutral-500">同号重试次数</label>
                            <FormInput
                              type="number"
                              value={aPoolRetryCount}
                              onChange={(e) => setAPoolRetryCount(e.target.value)}
                              className="input-field font-mono-num h-8 text-xs"
                            />
                          </div>
                          <div>
                            <label className="mb-1 block text-[10px] text-neutral-500">触发重试状态码</label>
                            <FormInput
                              value={aPoolRetryCodes}
                              onChange={(e) => setAPoolRetryCodes(e.target.value)}
                              placeholder="401, 403, 429"
                              className="input-field h-8 font-mono text-xs"
                            />
                          </div>
                        </div>
                      )}
                    </div>

                    <div className="surface-subtle space-y-2 rounded-lg p-3">
                      <div className="flex items-center justify-between">
                        <span className="font-medium text-neutral-800 dark:text-neutral-100">拦截 Warmup 探测</span>
                        <Switch size="sm" checked={aInterceptWarmup} onChange={setAInterceptWarmup} />
                      </div>
                      <div className="grid grid-cols-2 gap-2">
                        <div>
                          <label className="mb-1 block text-[10px] text-neutral-500">5h 额度暂停阈值 (%)</label>
                          <FormInput
                            type="number"
                            value={aAutoPause5h}
                            onChange={(e) => setAAutoPause5h(e.target.value)}
                            placeholder="100"
                            className="input-field font-mono-num h-8 text-xs"
                          />
                        </div>
                        <div>
                          <label className="mb-1 block text-[10px] text-neutral-500">7d 额度暂停阈值 (%)</label>
                          <FormInput
                            type="number"
                            value={aAutoPause7d}
                            onChange={(e) => setAAutoPause7d(e.target.value)}
                            placeholder="100"
                            className="input-field font-mono-num h-8 text-xs"
                          />
                        </div>
                      </div>
                    </div>
                  </div>

                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                      屏蔽 Anthropic / Codex Beta 特性 (逗号分隔)
                    </label>
                    <FormInput
                      value={aBlockedBetas}
                      onChange={(e) => setABlockedBetas(e.target.value)}
                      placeholder="context-1m-2025-08-07, fine-grained-tool-streaming-2025-05-14"
                      className="input-field h-8.5 font-mono text-xs"
                    />
                  </div>

                  <div className="surface-subtle space-y-2 rounded-lg p-3">
                    <div className="flex items-center justify-between">
                      <span className="font-medium text-neutral-800 dark:text-neutral-100">自定义临时不可调度规则</span>
                      <div className="flex items-center gap-2">
                        <Switch size="sm" checked={aTempUnschedEnabled} onChange={setATempUnschedEnabled} />
                        <button
                          type="button"
                          onClick={() =>
                            setATempUnschedRules((prev) => [
                              ...prev,
                              { error_code: 429, keywords: [], duration_minutes: 5, description: '' },
                            ])
                          }
                          className="btn-secondary h-7 px-2 text-[11px]"
                        >
                          <Plus className="h-3 w-3" />
                          添加规则
                        </button>
                      </div>
                    </div>
                    {aTempUnschedRules.length > 0 && (
                      <p className="text-[11px] text-neutral-500 dark:text-neutral-400">状态码填 0 时，按关键词匹配任意状态码</p>
                    )}
                    {aTempUnschedRules.map((rule, rIdx) => (
                      <div key={rIdx} className="grid grid-cols-1 gap-1.5 sm:grid-cols-12 sm:items-center">
                        <FormInput
                          type="number"
                          min={0}
                          max={599}
                          aria-label="HTTP 状态码"
                          value={rule.error_code}
                          onChange={(e) =>
                            setATempUnschedRules((prev) =>
                              prev.map((x, i) => (i === rIdx ? { ...x, error_code: Number(e.target.value) } : x)),
                            )
                          }
                          placeholder="状态码"
                          className="input-field font-mono-num h-8 text-xs sm:col-span-2"
                        />
                        <FormInput
                          value={rule.keywords.join(',')}
                          onChange={(e) =>
                            setATempUnschedRules((prev) =>
                              prev.map((x, i) =>
                                i === rIdx
                                  ? {
                                      ...x,
                                      keywords: e.target.value.split(','),
                                    }
                                  : x,
                              ),
                            )
                          }
                          placeholder="关键词(逗号分隔)"
                          className="input-field h-8 font-mono text-xs sm:col-span-4"
                        />
                        <FormInput
                          type="number"
                          value={rule.duration_minutes}
                          onChange={(e) =>
                            setATempUnschedRules((prev) =>
                              prev.map((x, i) =>
                                i === rIdx ? { ...x, duration_minutes: Math.max(1, Number(e.target.value) || 30) } : x,
                              ),
                            )
                          }
                          placeholder="冷却分钟"
                          className="input-field font-mono-num h-8 text-xs sm:col-span-2"
                        />
                        <FormInput
                          value={rule.description}
                          onChange={(e) =>
                            setATempUnschedRules((prev) =>
                              prev.map((x, i) => (i === rIdx ? { ...x, description: e.target.value } : x)),
                            )
                          }
                          placeholder="原因描述"
                          className="input-field h-8 text-xs sm:col-span-3"
                        />
                        <button
                          type="button"
                          onClick={() => setATempUnschedRules((prev) => prev.filter((_, i) => i !== rIdx))}
                          className="btn-secondary h-8 px-2 text-rose-500 sm:col-span-1"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>

            <div className="space-y-2 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
              <div className="flex items-center justify-between">
                <div>
                  <div className="font-semibold text-neutral-800 dark:text-neutral-100">绑定路由分组</div>
                  <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                    可选，不选择则暂不加入任何对外分组；支持同时多选多个分组
                  </div>
                </div>
                <Switch size="sm" checked={aEnabled} onChange={setAEnabled} label={aEnabled ? '启用渠道' : '暂停渠道'} />
              </div>
              <div className="grid grid-cols-2 gap-1.5 pt-1 sm:grid-cols-3 md:grid-cols-4">
                {groups.map((g) => {
                  const active = aBoundGroupIds.includes(g.id);
                  return (
                    <Tooltip key={g.id} content={g.description || g.name}>
                      <button
                        type="button"
                        onClick={() =>
                          setABoundGroupIds((prev) =>
                            prev.includes(g.id) ? prev.filter((x) => x !== g.id) : [...prev, g.id],
                          )
                        }
                        className={`flex w-full items-center justify-between gap-1.5 rounded-lg border px-2.5 py-1.5 text-left transition ${
                          active
                            ? 'border-emerald-500/60 bg-emerald-500/10'
                            : 'border-neutral-200/80 hover:border-neutral-300 dark:border-white/10'
                        }`}
                      >
                        <div className="flex min-w-0 items-center gap-1.5">
                          <PlatformIcon platform={g.category} size={13} />
                          <span className="truncate text-[11px] font-semibold text-neutral-800 dark:text-neutral-100">
                            {g.name}
                          </span>
                        </div>
                        {active && <Check className="h-3 w-3 shrink-0 text-emerald-500" />}
                      </button>
                    </Tooltip>
                  );
                })}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setModalOpen(false)}
                className="btn-secondary h-9 px-4 text-xs"
              >
                取消
              </button>
              <button type="submit" disabled={savingAcc} className="btn-primary h-9 px-5 text-xs">
                {isOAuthBrowserFlow ? (
                  <>
                    下一步
                    <ArrowRight className="h-3.5 w-3.5" />
                  </>
                ) : savingAcc ? (
                  '保存中...'
                ) : (
                  '保存渠道'
                )}
              </button>
            </div>
          </form>
        ) : (
          /* Step 2: OAuth Authorization URL + Code Exchange */
          <div className="space-y-4 text-xs">
            <OAuthBrowserAuthorization
              providerLabel={oauthProviderLabel}
              authorizationUrl={oauthAuthUrl}
              callback={oauthCallbackInput}
              generating={oauthGenerating || oauthExchanging || savingAcc}
              onGenerate={() => void handleGenerateOAuthLink()}
              onChange={setOauthCallbackInput}
              onNotify={onNotify}
            />

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                disabled={oauthExchanging || savingAcc}
                onClick={() => reauthorizing ? setModalOpen(false) : setStep(1)}
                className="btn-secondary h-9 px-4 text-xs"
              >
                {!reauthorizing && <ArrowLeft className="h-3.5 w-3.5" />}
                {reauthorizing ? '取消' : '上一步'}
              </button>
              <button
                type="button"
                disabled={oauthExchanging || savingAcc || !oauthSessionId || !oauthCallbackInput.trim()}
                onClick={handleExchangeAndSave}
                className="btn-primary h-9 px-5 text-xs"
              >
                {oauthExchanging ? '兑换令牌中...' : savingAcc ? '保存中...' : reauthorizing ? '保存新授权' : '兑换凭据并创建渠道'}
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {/* Standalone Balance Protocol Modal */}
      <Dialog
        open={Boolean(balTarget)}
        onClose={closeBalanceModal}
        title={`余额协议配置 · ${balTarget?.name ?? ''}`}
        description="独立配置上游余额查询接口与 JSON 提取路径，与渠道编辑表单分离"
        maxWidthClass="max-w-2xl"
      >
        <div className="space-y-4 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-neutral-500">快捷协议模板</span>
            <SegmentedControl
              size="sm"
              className="max-w-full flex-wrap"
              value={balPreset}
              onChange={(v) => applyBalPreset(v as BalancePreset)}
              options={[
                { value: 'general', label: 'OpenAI' },
                { value: 'deepseek', label: 'DeepSeek' },
                { value: 'kimi', label: 'Kimi' },
                { value: 'newapi', label: 'NewAPI' },
                { value: 'sub2api', label: 'Sub2API' },
                { value: 'a6api', label: 'A6API' },
                { value: 'open_design', label: 'Open Design' },
                { value: 'custom', label: '自定义' },
              ]}
            />
          </div>

          {balPreset === 'command_code' ? (
            <p className="text-xs text-neutral-500 dark:text-neutral-400">使用渠道 API Key 从 Command Code 查询美元积分余额和周期限额。</p>
          ) : balPreset === 'open_design' ? (
            <div className="space-y-3">
              <div className="flex flex-wrap items-center gap-2">
                <button type="button" onClick={() => void handleDesignAuthorization()} disabled={designAuthorizing || balTesting || balSaving}
                  className="btn-secondary h-8 px-3 text-xs">
                  <KeyRound className="h-3.5 w-3.5" />
                  {designDevice ? '等待批准' : designAuthorizing ? '正在发起授权…' : designAuthorized ? '重新授权' : '授权查询额度'}
                </button>
                {designDevice && (
                  <>
                    <a href={designDevice.activation_url} target="_blank" rel="noreferrer" className="btn-primary h-8 px-3 text-xs">
                      <ExternalLink className="h-3.5 w-3.5" /> 打开官方授权页
                    </a>
                    <span>设备码 <code className="font-semibold">{designDevice.user_code}</code></span>
                    <button type="button" onClick={cancelDesignAuthorization} className="btn-secondary h-8 px-3 text-xs">取消</button>
                  </>
                )}
                {designAuthorized && <span className="text-emerald-600 dark:text-emerald-400">已授权</span>}
              </div>
              {designAuthError && <p role="status" className="text-amber-600 dark:text-amber-400">{designAuthError}</p>}
              <label className="block space-y-1.5 text-xs text-neutral-500 dark:text-neutral-400">
                <span>手动输入控制密钥</span>
                <FormInput type="password" name="refract_open_design_control_key" placeholder={designAuthorized ? '留空沿用已保存密钥' : 'vela_ctrl_…'} value={balControlKey}
                  disabled={designAuthorizing} onChange={(event) => setBalControlKey(event.target.value)} className="input-field h-9 font-mono text-xs" />
              </label>
            </div>
          ) : balPreset === 'a6api' ? (
            <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
              <label className="flex min-w-0 flex-col gap-1.5 text-xs text-neutral-500 dark:text-neutral-400">
                <span>A6API 用户 ID</span>
                <FormInput name="refract_a6_user_id" inputMode="numeric" value={balA6UserId}
                  onChange={(event) => setBalA6UserId(event.target.value)} className="input-field h-9 font-mono text-xs" />
              </label>
              <label className="flex min-w-0 flex-col gap-1.5 text-xs text-neutral-500 dark:text-neutral-400">
                <span>A6API 系统访问令牌</span>
                <FormInput type="password" name="refract_a6_system_token" value={balControlKey}
                  placeholder={balTarget?.balance_probe?.template === 'a6api' ? '留空沿用已保存令牌' : '在 A6API 个人设置中获取'}
                  onChange={(event) => setBalControlKey(event.target.value)} className="input-field h-9 font-mono text-xs" />
              </label>
            </div>
          ) : <>
          <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-neutral-500">
            <span>可用模板变量：</span>
            {['{{baseUrl}}', '{{apiKey}}', '{{accessToken}}'].map((token) => (
              <button
                key={token}
                type="button"
                onClick={() => setBalUrl((prev) => prev + token)}
                className="rounded-md bg-neutral-900/6 px-2 py-0.5 font-mono text-[10px] text-neutral-700 hover:bg-neutral-900/10 dark:bg-white/10 dark:text-neutral-200"
              >
                {token}
              </button>
            ))}
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">请求方法</label>
              <Select
                size="sm"
                value={balMethod}
                onChange={setBalMethod}
                options={[
                  { value: 'GET', label: 'GET' },
                  { value: 'POST', label: 'POST' },
                ]}
              />
            </div>
            <div className="sm:col-span-3">
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">请求 URL 模板</label>
              <FormInput
                value={balUrl}
                onChange={(e) => setBalUrl(e.target.value)}
                placeholder="{{baseUrl}}/v1/dashboard/billing/subscription"
                className="input-field h-9 font-mono text-xs"
              />
            </div>
          </div>

          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
              自定义请求头（每行 Header: Value，可留空自动复用渠道认证头）
            </label>
            <FormTextarea
              rows={2}
              value={balHeaders}
              onChange={(e) => setBalHeaders(e.target.value)}
              placeholder={'Authorization: Bearer {{apiKey}}'}
              className="input-field font-mono text-xs"
            />
          </div>

          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">剩余额度 JSON 路径</label>
              <FormInput
                value={balRemPath}
                onChange={(e) => setBalRemPath(e.target.value)}
                placeholder="data.remaining"
                className="input-field h-9 font-mono text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">已用额度 JSON 路径</label>
              <FormInput
                value={balUsedPath}
                onChange={(e) => setBalUsedPath(e.target.value)}
                placeholder="data.used_quota"
                className="input-field h-9 font-mono text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">总额度 JSON 路径</label>
              <FormInput
                value={balLimitPath}
                onChange={(e) => setBalLimitPath(e.target.value)}
                placeholder="hard_limit_usd"
                className="input-field h-9 font-mono text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">单位换算除数</label>
              <FormInput
                type="number"
                step="any"
                value={balDivisor}
                onChange={(e) => setBalDivisor(e.target.value)}
                placeholder="1"
                className="input-field font-mono-num h-9 text-xs"
              />
            </div>
          </div>

          </>}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                自动轮询间隔 (秒，0=仅手动刷新)
              </label>
              <FormInput
                type="number"
                min={0}
                value={balIntervalSecs}
                onChange={(e) => setBalIntervalSecs(e.target.value)}
                placeholder="300"
                className="input-field font-mono-num h-9 text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                低余额自动临时隔离阈值 (剩余低于此值自动暂停)
              </label>
              <FormInput
                type="number"
                step="any"
                value={balLowThreshold}
                onChange={(e) => setBalLowThreshold(e.target.value)}
                placeholder="留空不自动隔离，例如 1.0"
                className="input-field font-mono-num h-9 text-xs"
              />
            </div>
          </div>
          {balPreset === 'sub2api' && (
            <div className="mt-3 flex flex-wrap items-center gap-2 text-[11px]">
              <Checkbox checked={balFollowMultiplier} onChange={setBalFollowMultiplier} label="跟随上游倍率" />
              <span className="text-neutral-500 dark:text-neutral-400">关闭后使用渠道手动成本倍率</span>
            </div>
          )}

          {balResult && (
            <div className="surface-subtle space-y-2 rounded-xl p-3">
              <div className="flex flex-wrap gap-3 text-[11px]">
                {balResult.unlimited && <span>不限额</span>}
                {balResult.remaining != null && (
                  <span className="font-semibold">
                    剩余 {formatBalanceAmount(balResult.remaining, balResult.currency)}
                  </span>
                )}
                {balResult.used != null && <span>已用：{balPreset === 'a6api' ? formatBalanceAmount(balResult.used, balResult.currency) : balResult.used}</span>}
                {balResult.limit != null && <span>总额：{balResult.limit}</span>}
                {!balResult.unlimited && balResult.remaining == null && balResult.used == null && balResult.limit == null && (
                  <span className="text-neutral-500 dark:text-neutral-400">上游未返回余额</span>
                )}
              </div>
              <BalanceUsageWindows result={balResult} stats={accounts.find((row) => row.account.id === balTarget?.id)?.balance_window_stats} />
              <pre className="max-h-32 overflow-auto rounded-lg bg-black/5 p-2 font-mono text-[10px] text-neutral-600 dark:bg-black/30 dark:text-neutral-300">
                {JSON.stringify(balResult.raw, null, 2)}
              </pre>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 pt-2">
            <button
              type="button"
              disabled={balSaving || balTesting || designAuthorizing}
              onClick={handleClearBalance}
              className="btn-secondary h-9 px-3.5 text-xs text-rose-500"
            >
              清除配置
            </button>
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={balTesting || balSaving || designAuthorizing}
                onClick={handleTestBalance}
                className="btn-secondary h-9 px-3.5 text-xs"
              >
                <Globe className={`h-3.5 w-3.5 ${balTesting ? 'animate-spin' : ''}`} />
                {balTesting ? '测试中...' : '测试查询'}
              </button>
              <button
                type="button"
                disabled={balSaving || balTesting || designAuthorizing}
                onClick={handleSaveBalance}
                className="btn-primary h-9 px-4 text-xs"
              >
                {balSaving ? '保存中...' : '保存协议'}
              </button>
            </div>
          </div>
        </div>
      </Dialog>

      <Dialog open={costLedgerOpen} onClose={() => setCostLedgerOpen(false)} title="渠道包月账单" maxWidthClass="max-w-5xl">
        {costLedgerOpen && <SubscriptionCosts />}
      </Dialog>

      <Dialog
        open={Boolean(costTarget)}
        onClose={() => { if (!savingCostMul) setCostTarget(null); }}
        title={costTarget ? `成本设置 · ${costTarget.name}` : '成本设置'}
        maxWidthClass="max-w-lg"
      >
        {costLoadError && <p role="alert" className="text-xs text-rose-500">{costLoadError}</p>}
        {a6CostTarget && <p className="text-sm text-neutral-600 dark:text-neutral-300">上游成本按 A6API 已结算的实际扣款自动回填。可在余额协议中管理 A6API 账户。</p>}
        {!costSettings && !costLoadError && <Loader2 className="mx-auto my-5 h-5 w-5 animate-spin text-neutral-400" />}
        {!a6CostTarget && costSettings && (
          <SegmentedControl
            className="mb-4"
            size="sm"
            value={costMode}
            onChange={(mode) => { if (!savingCostMul) setCostMode(mode); }}
            options={[
              { value: 'multiplier', label: '按倍率' },
              { value: 'monthly', label: '包月成本' },
              { value: 'web_tools', label: '联网工具' },
            ]}
          />
        )}
        {!a6CostTarget && costSettings && costMode === 'web_tools' && (
          <div className="space-y-3">
            <div className="grid gap-3 sm:grid-cols-2">
              {(['search', 'fetch'] as const).map((tool) => (
                <label key={tool} className="space-y-1.5 text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  <span>{tool === 'search' ? 'Search 成本' : 'Fetch 成本'}（元/次）</span>
                  <FormInput
                    type="number"
                    min="0"
                    step="any"
                    value={webToolCostDraft[tool]}
                    onChange={(event) => setWebToolCostDraft((draft) => ({ ...draft, [tool]: event.target.value }))}
                    placeholder={costSettings.effective_web_tool_costs?.[tool] == null
                      ? '沿用模型成本规则'
                      : String(costSettings.effective_web_tool_costs[tool] / 1_000_000_000)}
                    className="input-field h-9 font-mono-num text-xs"
                  />
                </label>
              ))}
            </div>
            <p className="text-[11px] text-neutral-500 dark:text-neutral-400">按有效调用记成本。填 0 表示免费，留空使用渠道默认规则。</p>
            <div className="flex justify-end gap-2">
              <button type="button" className="btn-secondary h-9 px-4 text-xs" onClick={() => setCostTarget(null)}>取消</button>
              <button type="button" className="btn-primary h-9 px-4 text-xs" disabled={savingCostMul} onClick={saveWebToolCost}>保存成本</button>
            </div>
          </div>
        )}
        {!a6CostTarget && costSettings && costMode === 'monthly' && (
          <ChannelMonthlyCost settings={costSettings} saving={savingCostMul} onSave={handleSaveCostModal} onClose={() => setCostTarget(null)} />
        )}
        {!a6CostTarget && costTarget && costSettings && costMode === 'multiplier' &&
          (() => {
            const costModels = Array.from(
              new Set([
                ...(costTarget.upstream_models ?? []),
                ...(costTarget.allowed_models ?? []),
                ...Object.keys(costTarget.model_mapping ?? {}),
                ...Object.keys(costModelMulsDraft),
              ]),
            ).filter((m) => m && m !== '*');

            return (
              <div className="space-y-4">
                <div className="flex flex-wrap items-end justify-between gap-3">
                  <div className="min-w-[200px] flex-1">
                    <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                      默认上游成本倍率 (x)
                    </label>
                    <FormInput
                      type="number"
                      step="0.001"
                      min="0"
                      value={costMulDraft}
                      onChange={(e) => setCostMulDraft(e.target.value)}
                      placeholder="1.000"
                      className="input-field font-mono-num h-10 text-sm"
                    />
                  </div>
                  {costTarget.declared_multiplier_bps != null && (
                    <button
                      type="button"
                      onClick={() => {
                        const val = Number(((costTarget.declared_multiplier_bps ?? 10000) / 10000).toFixed(4));
                        setCostMulDraft(String(val));
                      }}
                      className="flex h-10 items-center gap-2 rounded-xl border border-sky-500/30 bg-sky-500/10 px-3 text-xs text-sky-700 transition hover:bg-sky-500/20 dark:text-sky-300"
                    >
                      <span>上游声明倍率：</span>
                      <span className="font-mono-num font-semibold">
                        {formatMultiplier(costTarget.declared_multiplier_bps)}
                      </span>
                      <span className="rounded bg-sky-500/20 px-1.5 py-0.5 text-[10px] font-medium">
                        一键采用
                      </span>
                    </button>
                  )}
                </div>

                <div className="space-y-2.5 rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/[0.03]">
                  <div className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
                    按模型单独设置上游成本倍率
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="min-w-[180px] flex-1">
                      <Select
                        size="sm"
                        searchable
                        menuMinWidth={320}
                        searchPlaceholder="搜索模型..."
                        value={costModelPick}
                        onChange={setCostModelPick}
                        placeholder={costModels.length > 0 ? '选择模型' : '暂无已同步模型'}
                        disabled={costModels.length === 0}
                        options={costModels.map((m) => ({
                          value: m,
                          label: m,
                          icon: <ModelIcon model={m} size={14} />,
                        }))}
                      />
                    </div>
                    <FormInput
                      type="number"
                      step="0.001"
                      min="0"
                      value={costModelRateDraft}
                      onChange={(e) => setCostModelRateDraft(e.target.value)}
                      placeholder="0.500"
                      className="input-field font-mono-num h-9 w-24 text-xs"
                    />
                    <button
                      type="button"
                      disabled={!costModelPick}
                      onClick={() => {
                        if (!costModelPick) return;
                        const bps = Math.max(0, Math.round((Number(costModelRateDraft) || 0) * 10000));
                        setCostModelMulsDraft((prev) => ({ ...prev, [costModelPick]: bps }));
                      }}
                      className="btn-secondary h-9 px-3 text-xs disabled:opacity-50"
                    >
                      添加覆写
                    </button>
                  </div>

                  {Object.keys(costModelMulsDraft).length > 0 && (
                    <div className="flex flex-wrap gap-1.5 pt-1">
                      {Object.entries(costModelMulsDraft).map(([m, bps]) => (
                        <span
                          key={m}
                          className="font-mono-num inline-flex items-center gap-1.5 rounded-lg border border-neutral-200/80 bg-white px-2.5 py-1 text-[11px] text-neutral-700 dark:border-white/10 dark:bg-[#181920] dark:text-neutral-200"
                        >
                          <ModelIcon model={m} size={12} />
                          <span>{m}: {formatMultiplier(bps)}</span>
                          <button
                            type="button"
                            onClick={() =>
                              setCostModelMulsDraft((prev) => {
                                const next = { ...prev };
                                delete next[m];
                                return next;
                              })
                            }
                            className="text-rose-500 hover:text-rose-600"
                            aria-label={`移除 ${m}`}
                          >
                            ×
                          </button>
                        </span>
                      ))}
                    </div>
                  )}
                </div>

                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setCostTarget(null)}
                    className="btn-secondary h-9 px-4 text-xs"
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    disabled={savingCostMul}
                    onClick={() => void handleSaveCostModal({
                      mode: 'multiplier',
                      cost_multiplier_bps: Math.max(0, Math.round((Number(costMulDraft) || 0) * 10000)),
                      model_cost_multipliers_bps: costModelMulsDraft,
                    })}
                    className="btn-primary h-9 px-5 text-xs"
                  >
                    {savingCostMul ? '保存中...' : '保存倍率'}
                  </button>
                </div>
              </div>
            );
          })()}
      </Dialog>

      {/* Selective Import JSON Dialog */}
      <Dialog
        open={importOpen}
        onClose={() => setImportOpen(false)}
        title="选择性导入渠道"
        description="上传或粘贴导出的渠道 JSON，可自由勾选需要导入的具体渠道"
        maxWidthClass="max-w-2xl"
      >
        <div className="space-y-4 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[11px] text-neutral-500">支持系统导出的 JSON 文件或文本粘贴</span>
            <div>
              <FormInput
                ref={importFileRef}
                type="file"
                accept=".json,application/json"
                className="hidden"
                onChange={async (e) => {
                  const file = e.target.files?.[0];
                  if (!file) return;
                  const txt = await file.text();
                  setImportText(txt);
                  e.target.value = '';
                }}
              />
              <button
                type="button"
                onClick={() => importFileRef.current?.click()}
                className="btn-secondary h-8 px-3 text-[11px]"
              >
                <FileJson className="h-3.5 w-3.5" />
                读取 JSON 文件
              </button>
            </div>
          </div>

          <FormTextarea
            rows={5}
            value={importText}
            onChange={(e) => setImportText(e.target.value)}
            placeholder='{ "items": [ ... ] }'
            className="input-field font-mono text-xs"
          />

          {parsedImportItems.length > 0 && (
            <div className="space-y-2 rounded-xl border border-neutral-200/80 p-3 dark:border-white/10">
              <div className="flex items-center justify-between">
                <span className="font-medium text-neutral-800 dark:text-neutral-200">
                  解析到 {parsedImportItems.length} 个渠道（已选 {importSelectedIdxs.length} 个）
                </span>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setImportSelectedIdxs(parsedImportItems.map((_, i) => i))}
                    className="text-[11px] text-emerald-600 hover:underline dark:text-emerald-400"
                  >
                    全选
                  </button>
                  <button
                    type="button"
                    onClick={() => setImportSelectedIdxs([])}
                    className="text-[11px] text-neutral-400 hover:underline"
                  >
                    清空
                  </button>
                </div>
              </div>
              <div className="max-h-56 space-y-1.5 overflow-y-auto pr-1">
                {parsedImportItems.map((item, idx) => {
                  const name = String(item.name || `未命名渠道 #${idx + 1}`);
                  const platform = String(item.platform || 'custom');
                  const baseUrl = String(item.base_url || '');
                  const checked = importSelectedIdxs.includes(idx);
                  return (
                    <div
                      key={idx}
                      onClick={() =>
                        setImportSelectedIdxs((prev) =>
                          prev.includes(idx) ? prev.filter((x) => x !== idx) : [...prev, idx],
                        )
                      }
                      className={`flex cursor-pointer items-center justify-between gap-3 rounded-lg border px-3 py-2 transition ${
                        checked
                          ? 'border-emerald-500/45 bg-emerald-500/8'
                          : 'border-neutral-200/70 hover:bg-neutral-50 dark:border-white/8 dark:hover:bg-white/[0.03]'
                      }`}
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        <Checkbox
                          checked={checked}
                          onChange={(next) =>
                            setImportSelectedIdxs((prev) =>
                              next
                                ? Array.from(new Set([...prev, idx]))
                                : prev.filter((x) => x !== idx),
                            )
                          }
                        />
                        <PlatformIcon platform={platform} size={14} />
                        <div className="min-w-0">
                          <div className="truncate font-medium text-neutral-900 dark:text-neutral-100">
                            {name}
                          </div>
                          {baseUrl && (
                            <div className="truncate font-mono text-[10px] text-neutral-400">
                              {baseUrl}
                            </div>
                          )}
                        </div>
                      </div>
                      <span className="shrink-0 rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-300">
                        {platformDisplayName(resolvePlatformKey(platform))}
                      </span>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setImportOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={importSelectedIdxs.length === 0}
              onClick={handleImportJson}
              className="btn-primary h-9 px-4 text-xs disabled:opacity-45"
            >
              导入已选 ({importSelectedIdxs.length})
            </button>
          </div>
        </div>
      </Dialog>

      <ChannelTestModal
        account={testTargetAcc}
        open={Boolean(testTargetAcc)}
        onClose={() => setTestTargetAcc(null)}
        onProbed={onRefresh}
        onNotify={onNotify}
      />

      <ConfirmDialog
        open={batchDeletingOpen}
        onClose={() => setBatchDeletingOpen(false)}
        onConfirm={handleConfirmBatchDelete}
        title={`确认批量删除选中的 ${selectedIds.length} 个渠道？`}
        description="确认后可短时间撤回。删除完成后，这些渠道将停止接收请求。"
        confirmLabel="批量删除"
        danger
      />

      {/* Channel Details Modal */}
      <Dialog
        open={Boolean(detailItem)}
        onClose={() => setDetailAccId(null)}
        title={detailItem ? `渠道详情 · ${detailItem.account.name}` : '渠道详情'}
        maxWidthClass="max-w-3xl"
      >
        {detailItem &&
          (() => {
            const acc = detailItem.account;
            const conc = detailItem.active_concurrency ?? 0;
            const spec = getPlatformSpec(acc.platform || 'openai');
            const typeSpec = spec.accountTypes.find((t) => t.id === acc.account_type);
            const gids = (acc.group_ids?.length ? acc.group_ids : acc.group_id ? [acc.group_id] : []).filter(Boolean);
            const boundGroups = gids.map((id) => groupMap[id]).filter(Boolean);
            const boundProxy = acc.proxy_id ? proxyMap[acc.proxy_id] : null;
            const perModelEntries = Object.entries(acc.model_cost_multipliers_bps || {});
            const mappingEntries = Object.entries(acc.model_mapping || {});
            const hasImageCap =
              acc.platform === 'image' ||
              Boolean(acc.runtime.capabilities?.image_generation) ||
              (acc.runtime.endpoint.enabled_protocols ?? []).includes('open_ai_image') ||
              Boolean(acc.probe_results?.open_ai_image) ||
              boundGroups.some(
                (g) =>
                  g.slug === 'image' ||
                  (typeof g.category === 'object' &&
                    (g.category.custom?.toLowerCase() === 'image' || g.category.custom === '生图')),
              ) ||
              [
                ...(acc.upstream_models ?? []),
                ...(acc.allowed_models ?? []),
                ...Object.values(acc.model_mapping ?? {}),
              ].some((m) =>
                /gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(m),
              );
            const hasChatCap = [
              ...(acc.upstream_models ?? []),
              ...(acc.allowed_models ?? []),
              ...Object.values(acc.model_mapping ?? {}),
            ].some(
              (m) =>
                m &&
                m !== '*' &&
                !/gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(m),
            );
            const hasTextProto = (acc.runtime.endpoint.enabled_protocols ?? []).some((p) =>
              p === 'open_ai_chat' ||
              p === 'open_ai_responses' ||
              p === 'anthropic_messages' ||
              p === 'gemini_gen_ai',
            );
            const hasConfiguredModels = [
              ...(acc.upstream_models ?? []),
              ...(acc.allowed_models ?? []),
              ...Object.values(acc.model_mapping ?? {}),
            ].some((m) => m && m !== '*');
            const isPureImage =
              acc.platform === 'image' ||
              (hasImageCap && !hasChatCap && (hasConfiguredModels || !hasTextProto));
            const protocolList: Protocol[] =
              isPureImage
                ? [
                    'open_ai_image',
                    'open_ai_chat',
                    'open_ai_responses',
                    'anthropic_messages',
                    'gemini_gen_ai',
                  ]
                : hasImageCap
                  ? [
                      'open_ai_chat',
                      'open_ai_responses',
                      'anthropic_messages',
                      'gemini_gen_ai',
                      'open_ai_image',
                    ]
                  : [
                      'open_ai_chat',
                      'open_ai_responses',
                      'anthropic_messages',
                      'gemini_gen_ai',
                    ];

            return (
              <div className="space-y-4 text-xs">
                {/* Summary Grid */}
                <div className="grid grid-cols-2 gap-3 rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 sm:grid-cols-3 dark:border-white/10 dark:bg-white/[0.03]">
                  <div>
                    <div className="text-[10px] text-neutral-400">平台与授权</div>
                    <div className="mt-0.5 font-semibold text-neutral-900 dark:text-neutral-100">
                      {platformDisplayName(spec.id)}
                      {typeSpec ? ` · ${typeSpec.title}` : ''}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-neutral-400">当前状态</div>
                    <div className="mt-0.5 font-semibold text-neutral-900 dark:text-neutral-100">
                      {schedulingControl(detailItem)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-neutral-400">实时并发</div>
                    <div className="font-mono-num mt-0.5 font-semibold text-neutral-900 dark:text-neutral-100">
                      {conc} / {acc.concurrency_limit != null ? acc.concurrency_limit : '不限'}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-neutral-400">调度角色 / 优先级</div>
                    <div className="font-mono-num mt-0.5 font-medium text-neutral-800 dark:text-neutral-200">
                      {acc.role === 'primary' ? '主用' : '备用'} · P{acc.priority} · 权重 {Math.max(1, acc.weight ?? 100)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-neutral-400">出站代理</div>
                    <div className="mt-0.5 font-medium text-neutral-800 dark:text-neutral-200">
                      {boundProxy
                        ? `${boundProxy.country} · ${boundProxy.name}`
                        : acc.runtime.proxy.mode === 'direct'
                          ? '直连出站'
                          : acc.runtime.proxy.mode}
                    </div>
                  </div>
                  <div>
                    <div className="text-[10px] text-neutral-400">Responses WebSocket</div>
                    <div className="mt-0.5 font-medium text-neutral-800 dark:text-neutral-200">
                      {acc.responses_websocket ? '已开启透传' : '未开启'}
                    </div>
                  </div>
                </div>

                {/* Endpoint & Groups */}
                <div className="space-y-2 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] font-medium text-neutral-500">基准 URL</span>
                    <span className="font-mono text-[11px] text-neutral-800 dark:text-neutral-200">
                      {acc.runtime.endpoint.base_url}
                    </span>
                  </div>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] font-medium text-neutral-500">绑定分组</span>
                    <div className="flex flex-wrap gap-1.5">
                      {boundGroups.length > 0 ? (
                        boundGroups.map((g) => (
                          <span
                            key={g.id}
                            className="inline-flex items-center gap-1 rounded-md border border-neutral-200/80 px-2 py-0.5 text-[11px] dark:border-white/10"
                          >
                            <PlatformIcon platform={g.category} size={12} />
                            {g.name}
                          </span>
                        ))
                      ) : (
                        <span className="text-neutral-400">未绑定分组</span>
                      )}
                    </div>
                  </div>
                  {acc.note && (
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="text-[11px] font-medium text-neutral-500">备注</span>
                      <span className="text-neutral-700 dark:text-neutral-300">{acc.note}</span>
                    </div>
                  )}
                </div>

                {/* Direct Protocol Support */}
                <div className="space-y-2.5 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-semibold text-neutral-900 dark:text-neutral-100">
                      支持直连协议
                    </span>
                    <div className="flex flex-wrap items-center gap-2">
                      {(() => {
                        const probeCandidates = Array.from(
                          new Set([
                            ...(acc.upstream_models ?? []),
                            ...(acc.allowed_models ?? []),
                            ...Object.values(acc.model_mapping ?? {}),
                            ...Object.keys(acc.model_protocol_checks ?? {}),
                            ...Object.values(acc.protocol_probe_models ?? {}),
                            detailProbeModel,
                          ]),
                        )
                          .map((m) => m.trim())
                          .filter((m) => m && !m.includes('*'));
                        return probeCandidates.length > 0 ? (
                          <div className="w-52">
                            <Select
                              size="xs"
                              searchable
                              menuMinWidth={320}
                              searchPlaceholder="搜索探测模型..."
                              value={detailProbeModel}
                              onChange={setDetailProbeModel}
                              placeholder="自动选择模型"
                              options={probeCandidates.map((m) => ({
                                value: m,
                                label: m,
                                icon: <ModelIcon model={m} size={13} />,
                              }))}
                            />
                          </div>
                        ) : (
                          <FormInput
                            value={detailProbeModel}
                            onChange={(e) => setDetailProbeModel(e.target.value)}
                            placeholder="探测模型 ID（留空自动发现）"
                            className="input-field h-8 w-48 font-mono text-[11px]"
                          />
                        );
                      })()}
                      <button
                        type="button"
                        disabled={probingId === acc.id}
                        onClick={() => handleProbeProtocols(acc, detailProbeModel)}
                        className="btn-secondary h-8 px-2.5 text-[11px]"
                      >
                        {probingId === acc.id ? (
                          <Loader2 className="h-3 w-3 animate-spin text-emerald-500" />
                        ) : (
                          <Radar className="h-3 w-3" />
                        )}
                        {probingId === acc.id ? '检测中...' : '检测协议'}
                      </button>
                    </div>
                  </div>
                  {detailProbeModel && (
                    <div className="wrap-anywhere text-[11px] text-neutral-500 dark:text-neutral-400">
                      当前模型 <span className="font-mono-num">{detailProbeModel}</span>
                    </div>
                  )}
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    {protocolList.map((proto) => {
                      const st = detailProbeModel
                        ? acc.model_protocol_checks?.[detailProbeModel]?.[proto]
                          ?? (acc.protocol_probe_models?.[proto] === detailProbeModel ? acc.probe_results?.[proto] : undefined)
                        : undefined;
                      const enabled = acc.runtime.endpoint.enabled_protocols.includes(proto);
                      const ok = st?.status === 'supported';
                      const fail = st?.status === 'unsupported';
                      const modes = acc.model_protocol_modes?.[detailProbeModel]?.[proto];
                      const viaChat = proto === 'open_ai_responses'
                        && detailItem.responses_chat_fallbacks?.includes(detailProbeModel);
                      return (
                        <div
                          key={proto}
                          className="flex items-center justify-between gap-2 rounded-lg border border-neutral-200/70 bg-neutral-50/70 px-3 py-2 dark:border-white/8 dark:bg-white/[0.02]"
                        >
                          <div className="min-w-0">
                            <span className="font-medium text-neutral-800 dark:text-neutral-200">
                              {PROTOCOL_SHORT_LABELS[proto] ?? proto}
                            </span>
                            <span className="block text-[10px] text-neutral-500 dark:text-neutral-400">
                              {enabled ? '渠道已启用' : '渠道未启用'}
                              {modes && <span className="block">{protocolModesLabel(modes)}</span>}
                            </span>
                          </div>
                          {viaChat ? (
                            <ResponsesFallbackBadge reason={st && 'reason' in st ? st.reason : undefined} />
                          ) : ok ? (
                            <span className="rounded bg-emerald-500/12 px-2 py-0.5 text-[10px] font-semibold text-emerald-600 dark:text-emerald-400">
                              支持直通
                            </span>
                          ) : st?.status === 'inconclusive' ? (
                            <Tooltip content={st.reason}>
                              <span className="text-[10px] text-amber-600 dark:text-amber-400">验证异常</span>
                            </Tooltip>
                          ) : fail ? (
                            <Tooltip content={st.reason || '上游暂不支持该协议'}>
                              {st.reason?.includes('不适用') ? (
                                <span className="inline-flex cursor-help items-center gap-1 rounded bg-neutral-200/70 px-2 py-0.5 text-[10px] font-medium text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                                  <span>不适用</span>
                                  <Info className="h-3 w-3 opacity-80" />
                                </span>
                              ) : (
                                <span className="inline-flex cursor-help items-center gap-1 rounded bg-rose-500/12 px-2 py-0.5 text-[10px] font-medium text-rose-500 dark:text-rose-300">
                                  <span>不支持直连</span>
                                  <Info className="h-3 w-3 opacity-80" />
                                </span>
                              )}
                            </Tooltip>
                          ) : (
                            <span className="rounded bg-neutral-200/70 px-2 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                              未验证
                            </span>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>

                {/* Cost & Multipliers */}
                <div className="space-y-2 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
                  <div className="font-semibold text-neutral-900 dark:text-neutral-100">
                    成本与倍率配置
                  </div>
                  <div className="flex flex-wrap gap-3 text-[11px]">
                    <span className="font-mono-num rounded-md bg-neutral-100 px-2.5 py-1 dark:bg-white/8">
                      {detailItem.a6_actual_cost ? 'A6API 实扣成本' : detailItem.monthly_cost ? '包月成本' : `默认成本倍率 ${formatMultiplier(acc.cost_multiplier_bps ?? 10000)}`}
                    </span>
                    {!detailItem.a6_actual_cost && acc.declared_multiplier_bps != null && (
                      <span className="font-mono-num rounded-md bg-sky-500/10 px-2.5 py-1 text-sky-700 dark:text-sky-300">
                        上游声明倍率：{formatMultiplier(acc.declared_multiplier_bps)}
                      </span>
                    )}
                    <ChannelBalance account={acc} />
                  </div>
                  {!detailItem.a6_actual_cost && perModelEntries.length > 0 && (
                    <div className="flex flex-wrap gap-1.5 pt-1">
                      {perModelEntries.map(([m, bps]) => (
                        <span
                          key={m}
                          className="font-mono-num rounded-md border border-neutral-200/80 px-2 py-0.5 text-[10px] dark:border-white/10"
                        >
                          {m}: {formatMultiplier(bps)}
                        </span>
                      ))}
                    </div>
                  )}
                </div>

                {/* Whitelist & Mappings */}
                <div className="space-y-2 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
                  <div className="flex items-center justify-between">
                    <span className="font-semibold text-neutral-900 dark:text-neutral-100">
                      模型配置与映射
                    </span>
                    <span className="text-[11px] text-neutral-400">
                      已缓存 {acc.upstream_models?.length ?? 0} 个上游模型
                    </span>
                  </div>
                  <div className="space-y-1.5 text-[11px]">
                    <div>
                      <span className="text-neutral-500">模型白名单：</span>
                      {(acc.allowed_models?.length ?? 0) === 0 ? (
                        <span className="text-emerald-600 dark:text-emerald-400">全部模型可用</span>
                      ) : (
                        <div className="mt-1 flex flex-wrap gap-1">
                          {acc.allowed_models!.map((m) => (
                            <span
                              key={m}
                              className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] dark:bg-white/8"
                            >
                              {m}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                    <div>
                      <span className="text-neutral-500">模型映射：</span>
                      {mappingEntries.length === 0 ? (
                        <span className="text-neutral-400">未配置</span>
                      ) : (
                        <div className="mt-1 flex flex-wrap gap-1.5">
                          {mappingEntries.map(([from, to]) => (
                            <span
                              key={from}
                              className="font-mono-num rounded bg-indigo-500/10 px-2 py-0.5 text-[10px] text-indigo-600 dark:text-indigo-300"
                            >
                              {from} → {to}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>
                </div>

                {/* Channel Detailed Usage Statistics */}
                <div className="space-y-3 rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-semibold text-neutral-900 dark:text-neutral-100">
                      使用统计
                    </span>
                    <SegmentedControl
                      size="sm"
                      value={detailStatsWindow}
                      onChange={(v) => setDetailStatsWindow(v as '24h' | '7d' | 'all')}
                      options={[
                        { value: '24h', label: '近 24 小时' },
                        { value: '7d', label: '近 7 天' },
                        { value: 'all', label: '全部' },
                      ]}
                    />
                  </div>
                  {detailStatsLoading ? (
                    <div className="flex items-center gap-2 py-4 text-xs text-neutral-400">
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      正在汇总渠道用量明细...
                    </div>
                  ) : detailStats ? (
                    (() => {
                      const win = detailStats.windows[detailStatsWindow];
                      const topModels = detailStats.top_models_by_window?.[detailStatsWindow] ?? detailStats.top_models;
                      return (
                        <div className="space-y-3">
                          <div className="grid gap-2.5 sm:grid-cols-4">
                            <div className="rounded-lg border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]">
                              <div className="text-[10px] text-neutral-400">请求 / 成功率</div>
                              <div className="font-mono-num mt-0.5 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
                                {win.requests.toLocaleString()} 次
                              </div>
                              <div className="font-mono-num mt-0.5 text-[11px] text-emerald-600 dark:text-emerald-400">
                                成功率 {win.success_rate.toFixed(1)}% · 失败 {win.error_requests}
                              </div>
                            </div>
                            <div className="rounded-lg border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]">
                              <div className="text-[10px] text-neutral-400">Token / 缓存命中</div>
                              <div className="font-mono-num mt-0.5 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
                                {win.total_tokens >= 1000
                                  ? formatCompactTokens(win.total_tokens)
                                  : win.total_tokens.toLocaleString()}
                              </div>
                              <div className="font-mono-num mt-0.5 text-[11px] text-sky-600 dark:text-sky-400">
                                缓存率 {formatPercent(win.cache_hit_rate)} · 生图 {win.image_count}
                              </div>
                            </div>
                            <div className="rounded-lg border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]">
                              <div className="text-[10px] text-neutral-400">延迟与速率</div>
                              <div className="font-mono-num mt-0.5 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
                                {win.avg_ttft_ms != null ? `${(win.avg_ttft_ms / 1000).toFixed(2)}s` : '-'}
                                <span className="ml-1 text-[11px] font-normal text-neutral-400">首字</span>
                              </div>
                              <div className="font-mono-num mt-0.5 text-[11px] text-neutral-500">
                                耗时 {win.avg_duration_ms != null ? `${(win.avg_duration_ms / 1000).toFixed(2)}s` : '-'} ·{' '}
                                <span className="text-violet-500 dark:text-violet-300">
                                  {win.avg_tps != null ? `${win.avg_tps} tok/s` : '-'}
                                </span>
                              </div>
                            </div>
                            <div className="rounded-lg border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]">
                              <div className="text-[10px] text-neutral-400">收入 / 上游成本</div>
                              <div className="font-mono-num mt-0.5 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
                                {formatCnyShort(win.cost_nano_cny)}
                              </div>
                              <div className="font-mono-num mt-0.5 text-[11px] text-neutral-400 dark:text-neutral-500">
                                成本 {formatCnyShort(win.upstream_cost_nano_cny)} · 毛利 {formatCnyShort(win.profit_nano_cny)}
                              </div>
                            </div>
                          </div>

                          {topModels.length > 0 && (
                            <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                              <span className="text-neutral-400">热门模型：</span>
                              {topModels.map((tm) => (
                                <span
                                  key={tm.model}
                                  className="font-mono-num inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-2 py-0.5 dark:border-white/10 dark:bg-white/5"
                                >
                                  <ModelIcon model={tm.model} size={11} />
                                  <span>{tm.model}</span>
                                  <span className="text-neutral-400">· {tm.requests}次</span>
                                  <span className="text-emerald-600 dark:text-emerald-400">
                                    {formatCnyShort(tm.cost_nano_cny)}
                                  </span>
                                </span>
                              ))}
                            </div>
                          )}

                          {detailStats.recent_errors.length > 0 && (
                            <div className="space-y-1 rounded-lg border border-rose-500/20 bg-rose-500/5 p-2 text-[11px]">
                              <div className="font-medium text-rose-600 dark:text-rose-400">
                                最近错误（仅统计，不计费）
                              </div>
                              {detailStats.recent_errors.slice(0, 3).map((er) => (
                                <div key={er.id} className="flex items-center justify-between gap-2 text-neutral-600 dark:text-neutral-300">
                                  <span className="truncate">
                                    <span className="font-mono-num mr-1.5 rounded bg-rose-500/15 px-1 text-[10px] text-rose-600 dark:text-rose-300">
                                      HTTP {er.status_code}
                                    </span>
                                    {er.model} · {er.message}
                                  </span>
                                  <span className="font-mono-num shrink-0 text-[10px] text-neutral-400">
                                    {new Date(er.created_at).toLocaleTimeString('zh-CN', { hour12: false })}
                                  </span>
                                </div>
                              ))}
                            </div>
                          )}
                        </div>
                      );
                    })()
                  ) : (
                    <div className="py-2 text-xs text-neutral-400">暂无该渠道请求记录</div>
                  )}
                </div>

                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => {
                      const item = detailItem;
                      openEditModal(item);
                    }}
                    className="btn-secondary h-9 px-3.5 text-xs"
                  >
                    <Pencil className="h-3.5 w-3.5" />
                    编辑渠道
                  </button>
                  <button
                    type="button"
                    onClick={() => setDetailAccId(null)}
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    关闭
                  </button>
                </div>
              </div>
            );
          })()}
      </Dialog>

      {/* Quick Outbound Proxy Adjustment Modal (Platform + User Self-Added Accounts) */}
      <Dialog
        open={Boolean(proxyTargetAcc)}
        onClose={() => setProxyTargetAcc(null)}
        title={`调整出站代理 · ${proxyTargetAcc?.name ?? ''}`}
        description="支持为平台渠道及用户「我的账号」自建上游分配或切换固定托管代理节点"
        maxWidthClass="max-w-md"
      >
        <div className="space-y-4 text-xs">
          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">选择托管代理节点</label>
            <ProxySelect nodes={proxiesState.pool_items ?? []} value={proxyDraftId} onChange={setProxyDraftId} />
          </div>
          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={() => setProxyTargetAcc(null)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={savingProxy}
              onClick={() => void handleSaveProxyQuick()}
              className="btn-primary h-9 px-4 text-xs"
            >
              {savingProxy ? '保存中...' : '保存代理'}
            </button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
