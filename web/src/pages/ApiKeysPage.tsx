import { copyTextToClipboard } from '../lib/clipboard';
import { paginate } from '../lib/pagination';
import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Check,
  ChevronDown,
  Coins,
  Copy,
  DatabaseZap,
  Image as ImageIcon,
  Info,
  KeyRound,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from 'lucide-react';
import { GroupPicker } from '../components/GroupPicker';
import { ModelIcon } from '../components/ModelIcon';
import { PlatformIcon, getPlatformPillClass } from '../components/PlatformIcon';
import { UseKeyModal } from '../components/UseKeyModal';
import { Dialog } from '../components/ui/Dialog';
import { DatePicker } from '../components/ui/DatePicker';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import { Tooltip } from '../components/ui/Tooltip';
import {
  createUserKey,
  deleteUserKey,
  listUserKeys,
  listUserKeyActivity,
  listUserSelfAccounts,
  normalizeErrorMessage,
  restoreUserKey,
  toggleUserKey,
  updateUserKey,
} from '../lib/api';
import { cnyToNano, formatCnyShort, formatMultiplier, nanoToCnyNumber } from '../lib/format';
import { sortResolutionTiers } from '../lib/pricing';
import { endpointProbeUrl, useEndpointLatency } from '../lib/useEndpointLatency';
import type {
  UserSelfAccount,
  ApiEndpointConfig,
  ModelPriceRule,
  UserApiKeyItem,
  UserKeyActivity,
  UserGroupOption,
} from '../lib/types';
import { FormInput } from '../components/ui/FormField';

const keyExpiryFormat = new Intl.DateTimeFormat('sv-SE', {
  dateStyle: 'short', timeStyle: 'short', timeZone: 'Asia/Shanghai',
});
const keyExpiryInput = (date: Date) => keyExpiryFormat.format(date).replace(' ', 'T');
const expiryTimeOptions = (length: number, unit: string) => Array.from({ length }, (_, index) => {
  const value = String(index).padStart(2, '0');
  return { value, label: `${value} ${unit}` };
});
const expiryHours = expiryTimeOptions(24, '时');
const expiryMinutes = expiryTimeOptions(60, '分');

interface KeyModelPriceRow {
  modelId: string;
  groupName: string;
  groupSlug: string;
  origBps: number;
  effBps: number;
  rule?: ModelPriceRule;
  isSelfFree: boolean;
}

function formatEndpointUrl(rawUrl: string, withV1: boolean): string {
  const trimmed = rawUrl.trim().replace(/\/+$/, '');
  const bare = trimmed.endsWith('/v1') ? trimmed.slice(0, -3) : trimmed;
  return withV1 ? `${bare}/v1` : bare;
}

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

export function ApiKeysPage({ onNotify }: Props) {
  const [keys, setKeys] = useState<UserApiKeyItem[]>([]);
  const [loadingKeys, setLoadingKeys] = useState(true);
  const [groups, setGroups] = useState<UserGroupOption[]>([]);
  const [pricingRules, setPricingRules] = useState<ModelPriceRule[]>([]);
  const [siteEndpoints, setSiteEndpoints] = useState<{
    primary_api_url?: string;
    extra_endpoints?: ApiEndpointConfig[];
  } | null>(null);
  const [endpointWithV1, setEndpointWithV1] = useState(false);

  const [modalOpen, setModalOpen] = useState(false);
  const [editingKey, setEditingKey] = useState<UserApiKeyItem | null>(null);
  const [useKeyTarget, setUseKeyTarget] = useState<UserApiKeyItem | null>(null);
  const [modelsModalKey, setModelsModalKey] = useState<UserApiKeyItem | null>(null);
  const [modelsSearch, setModelsSearch] = useState('');

  const [keyName, setKeyName] = useState('');
  const [routingMode, setRoutingMode] = useState<
    'auto_best_value' | 'fixed_group' | 'self_only' | 'self_first'
  >('fixed_group');
  const [allowSelfAccounts, setAllowSelfAccounts] = useState(false);
  const [selfAccounts, setSelfAccounts] = useState<UserSelfAccount[]>([]);
  const [selectedSelfAccountIds, setSelectedSelfAccountIds] = useState<string[]>([]);
  const [keyGroup, setKeyGroup] = useState('openai');
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [quotaCny, setQuotaCny] = useState('');
  const [rpmLimit, setRpmLimit] = useState('');
  const [allowedModels, setAllowedModels] = useState<string[]>([]);
  const [whitelistSearch, setWhitelistSearch] = useState('');
  const [expiry, setExpiry] = useState('');
  const [resetQuota, setResetQuota] = useState(false);
  const [activity, setActivity] = useState<Record<string, UserKeyActivity>>({});

  const [createdRawKey, setCreatedRawKey] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const { totalPages, safePage, items: pagedKeys } = paginate(keys, page, pageSize);

  const groupBySlug = useMemo(() => new Map(groups.map((g) => [g.slug, g])), [groups]);

  const loadKeys = useCallback(async () => {
    try {
      const res = await listUserKeys();
      setKeys(res.items);
      setGroups(res.groups);
      setPricingRules(res.pricing_rules ?? []);
      setSiteEndpoints(res.site ?? null);
      const allowSelf = Boolean(res.allow_self_accounts);
      setAllowSelfAccounts(allowSelf);
      if (allowSelf) {
        listUserSelfAccounts()
          .then(setSelfAccounts)
          .catch(() => setSelfAccounts([]));
      }
      if (res.groups.length > 0) {
        setKeyGroup((current) => res.groups.some((group) => group.slug === current) ? current : res.groups[0].slug);
      }
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setLoadingKeys(false);
    }
  }, [onNotify]);

  useEffect(() => {
    void loadKeys();
  }, [loadKeys]);

  useEffect(() => {
    let disposed = false;
    const read = async (concurrencyOnly: boolean) => {
      if (document.hidden) return;
      try {
        const items = await listUserKeyActivity(concurrencyOnly);
        if (disposed) return;
        setActivity((previous) => Object.fromEntries(items.map((item) => [item.id,
          concurrencyOnly && previous[item.id] ? { ...previous[item.id], current_concurrency: item.current_concurrency } : item,
        ])));
      } catch { /* Keep the last successful sample during a temporary failure. */ }
    };
    void read(false);
    const fast = window.setInterval(() => void read(true), 4000);
    const slow = window.setInterval(() => void read(false), 30000);
    const onVisible = () => { if (!document.hidden) void read(false); };
    document.addEventListener('visibilitychange', onVisible);
    return () => { disposed = true; window.clearInterval(fast); window.clearInterval(slow); document.removeEventListener('visibilitychange', onVisible); };
  }, [keys.length]);

  useEffect(() => {
    if (!pendingDeleteId) return;
    const t = window.setTimeout(() => setPendingDeleteId(null), 3000);
    return () => window.clearTimeout(t);
  }, [pendingDeleteId]);

  async function copyText(id: string, val: string, label = '完整 API 密钥') {
    if (!await copyTextToClipboard(val, () => onNotify(`复制${label}失败`, 'error'))) return;
    setCopiedId(id);
    onNotify(`已复制${label}到剪贴板`, 'success');
    window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1500);
  }

  const resolvedEndpoints = useMemo(() => {
    const fallbackOrigin =
      typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:5173';
    const primaryRaw = siteEndpoints?.primary_api_url?.trim() || fallbackOrigin;
    const list: { id: string; name: string; description: string; url: string; isDefault?: boolean }[] = [
      {
        id: 'primary',
        name: '主接入端点',
        description: '默认全协议反代入口',
        url: primaryRaw,
        isDefault: true,
      },
    ];
    for (const ep of siteEndpoints?.extra_endpoints ?? []) {
      if (!ep.url?.trim()) continue;
      list.push({
        id: ep.id || ep.name,
        name: ep.name?.trim() || '扩展端点',
        description: ep.description?.trim() || '',
        url: ep.url.trim(),
      });
    }
    return list;
  }, [siteEndpoints]);
  const probeUrls = useMemo(() => [...new Set(resolvedEndpoints.flatMap((endpoint) => {
    const url = endpointProbeUrl(endpoint.url);
    return url ? [url] : [];
  }))], [resolvedEndpoints]);
  const endpointLatency = useEndpointLatency(probeUrls, !loadingKeys);

  function findPriceRule(modelId: string, groupId: string): ModelPriceRule | undefined {
    const matches = (pattern: string) => {
      const name = pattern.trim();
      return name.endsWith('*') ? modelId.startsWith(name.slice(0, -1)) : name === modelId;
    };
    const candidates = pricingRules.filter((rule) => rule.enabled && rule.usage_scope !== 'upstream' &&
      (matches(rule.model_id) || (rule.model_aliases ?? []).some(matches)));
    const pick = (rules: ModelPriceRule[]) => rules.find((rule) => rule.model_id.trim() === modelId) ?? rules[0];
    return pick(candidates.filter((rule) => rule.group_ids?.includes(groupId))) ??
      pick(candidates.filter((rule) => !rule.group_ids?.length));
  }

  function currentGroupForKey(key: UserApiKeyItem) {
    if (key.group_status && key.group_status !== 'enabled') return undefined;
    return groups.find((group) => group.id === key.group_id)
      ?? (key.group_status == null ? groupBySlug.get(key.group_slug) : undefined);
  }

  function getModelsForKey(keyItem: UserApiKeyItem) {
    const mode = keyItem.routing_mode || 'fixed_group';
    const isAuto = mode === 'auto_best_value';
    const isSelfOnly = mode === 'self_only';
    const isSelfFirst = mode === 'self_first';

    const bestMap = new Map<string, KeyModelPriceRow>();
    const fallbackMap = new Map<string, KeyModelPriceRow>();
    let selfWildcard = false;

    if (isSelfOnly || isSelfFirst) {
      const saFilter = keyItem.self_account_ids ?? [];
      const matchedSelf = selfAccounts.filter(
        (sa) =>
          (sa.account.enabled ?? true) &&
          (saFilter.length === 0 || saFilter.includes(sa.account.id)),
      );
      for (const sa of matchedSelf) {
        const acc = sa.account;
        const label = isSelfOnly ? `自建 · ${acc.name}` : `自建优先 · ${acc.name}`;
        const accAllowed = (acc.allowed_models ?? []).map((m) => m.trim()).filter(Boolean);
        const hasAllowedList = accAllowed.length > 0 && !accAllowed.includes('*');
        if (!hasAllowedList && (acc.upstream_models ?? []).length === 0) {
          selfWildcard = true;
        }
        const modelSet = new Set<string>();
        for (const k of Object.keys(acc.model_mapping ?? {})) {
          if (k.trim() && k.trim() !== '*') modelSet.add(k.trim());
        }
        if (hasAllowedList) {
          for (const m of accAllowed) modelSet.add(m);
        } else {
          for (const m of acc.upstream_models ?? []) {
            if (m.trim() && m.trim() !== '*') modelSet.add(m.trim());
          }
        }
        for (const modelId of modelSet) {
          if (!bestMap.has(modelId)) {
            bestMap.set(modelId, {
              modelId,
              groupName: label,
              groupSlug: 'self',
              origBps: 0,
              effBps: 0,
              isSelfFree: true,
            });
          }
        }
      }
      if (isSelfOnly && bestMap.size === 0 && selfWildcard) {
        for (const r of pricingRules) {
          if (!r.enabled) continue;
          for (const id of [r.model_id, ...(r.model_aliases ?? [])]) {
            const clean = id.trim();
            if (clean && !bestMap.has(clean)) {
              bestMap.set(clean, {
                modelId: clean,
                groupName: '自建 · 通配符模式',
                groupSlug: 'self',
                origBps: 0,
                effBps: 0,
                rule: r,
                isSelfFree: true,
              });
            }
          }
        }
      }
    }

    if (!isSelfOnly) {
      const fixedGroup = currentGroupForKey(keyItem);
      const targetGroups = isAuto ? groups : fixedGroup ? [fixedGroup] : [];

      for (const g of targetGroups) {
        const origBps = g.rate_multiplier_bps ?? 10000;
        const effBps = g.effective_multiplier_bps ?? origBps;
        const models = g.available_models ?? [];
        for (const modelId of models) {
          if (!modelId || modelId === '*') continue;
          const targetMap = isSelfFirst ? fallbackMap : bestMap;
          const prev = targetMap.get(modelId);
          if (!prev || (!prev.isSelfFree && effBps < prev.effBps)) {
            targetMap.set(modelId, {
              modelId,
              groupName: g.name,
              groupSlug: g.slug,
              origBps,
              effBps,
              rule: findPriceRule(modelId, g.id),
              isSelfFree: false,
            });
          }
        }
      }
    }

    if (isSelfFirst && selfWildcard) {
      for (const row of fallbackMap.values()) {
        if (bestMap.has(row.modelId)) continue;
        bestMap.set(row.modelId, {
          modelId: row.modelId,
          groupName: '自建 · 通配符模式',
          groupSlug: 'self',
          origBps: 0,
          effBps: 0,
          isSelfFree: true,
        });
      }
    }

    const keyAllow = (keyItem.allowed_models ?? []).map((s) => s.trim()).filter(Boolean);
    const hasKeyRestriction = keyAllow.length > 0 && !keyAllow.includes('*');

    return [...bestMap.values(), ...fallbackMap.values()]
      .filter((row) => !hasKeyRestriction || keyAllow.includes(row.modelId))
      .sort((a, b) => Number(Boolean(b.isSelfFree)) - Number(Boolean(a.isSelfFree)) || a.modelId.localeCompare(b.modelId));
  }

  function renderKeyRoutingBadges(k: UserApiKeyItem, compact = false) {
    const mode = k.routing_mode || 'fixed_group';
    const textCls = compact ? 'text-[10px]' : 'text-[11px]';
    if (mode === 'auto_best_value') {
      return (
        <span className={`rounded-md border border-emerald-500/35 bg-emerald-500/10 px-2 py-0.5 ${textCls} font-medium text-emerald-700 dark:text-emerald-300`}>
          智能路由 · 全模型
        </span>
      );
    }
    if (mode === 'self_only') {
      const boundNames = (k.self_account_ids ?? [])
        .map((id) => selfAccounts.find((sa) => sa.account.id === id)?.account.name)
        .filter((n): n is string => Boolean(n));
      return (
        <>
          <span className={`rounded-md border border-cyan-500/35 bg-cyan-500/10 px-2 py-0.5 ${textCls} font-medium text-cyan-700 dark:text-cyan-300`}>
            仅用自建 · 免扣费
          </span>
          <span className="rounded-md border border-neutral-200/80 bg-neutral-50 px-2 py-0.5 text-[10px] text-neutral-600 dark:border-white/10 dark:bg-white/5 dark:text-neutral-300">
            {boundNames.length > 0
              ? `账号: ${boundNames.join('、')}`
              : k.self_account_ids?.length
                ? `限 ${k.self_account_ids.length} 个自建账号`
                : '全部自建账号'}
          </span>
        </>
      );
    }
    const grp = currentGroupForKey(k);
    const displayName = grp?.name || k.group_name || k.group_slug || "未设置";
    const unavailable = k.group_status === 'disabled' || k.group_status === 'deleted' || k.group_status === 'unavailable';
    const platformHint = grp?.category ?? k.group_slug;
    const pillCls = getPlatformPillClass(platformHint);
    const origBps = grp?.rate_multiplier_bps ?? 10000;
    const effBps = grp?.effective_multiplier_bps ?? origBps;
    const origMul = Number((origBps / 10000).toFixed(2));
    const effMul = Number((effBps / 10000).toFixed(2));
    const discounted = effBps !== origBps;
    return (
      <>
        {mode === 'self_first' && (
          <span className={`rounded-md border border-cyan-500/35 bg-cyan-500/10 px-2 py-0.5 ${textCls} font-medium text-cyan-700 dark:text-cyan-300`}>
            优先自建
          </span>
        )}
        <span className={`inline-flex w-max max-w-full items-center gap-1.5 rounded-md border px-2 py-0.5 ${textCls} font-medium ${pillCls}`}>
          <PlatformIcon platform={platformHint} size={12} />
          <span className="max-w-[140px] truncate" title={displayName}>
            {mode === 'self_first' ? `回退 · ${displayName}` : displayName}
          </span>
          {!unavailable && (k.reward_key ? (
            <span className="shrink-0 border-l border-current/20 pl-1.5 text-[10px]">奖励额度</span>
          ) : grp && (
            <span className="font-mono-num inline-flex items-center gap-1 border-l border-current/20 pl-1.5 text-[10px]">
              {discounted ? (
                <>
                  <span className="opacity-60 line-through">{origMul}x</span>
                  <span className="font-semibold">
                    {effMul}x
                  </span>
                </>
              ) : (
                <span className="opacity-85">{effMul}x</span>
              )}
            </span>
          ))}
        </span>
        {unavailable && <span className="rounded-md border border-amber-500/25 bg-amber-500/10 px-2 py-0.5 text-[10px] font-medium text-amber-700 dark:text-amber-300">
          {k.group_status === 'disabled' ? '分组已停用' : k.group_status === 'deleted' ? '分组已删除' : '分组不可用'}
        </span>}
      </>
    );
  }

  function openCreateModal() {
    setEditingKey(null);
    setKeyName('');
    setRoutingMode('fixed_group');
    setSelectedSelfAccountIds([]);
    setKeyGroup(groups[0]?.slug || 'openai');
    setShowAdvanced(false);
    setQuotaCny('');
    setRpmLimit('');
    setAllowedModels([]);
    setWhitelistSearch('');
    setExpiry('');
    setResetQuota(false);
    setModalOpen(true);
  }

  function renderConcurrency(key: UserApiKeyItem) {
    const count = activity[key.id]?.current_concurrency;
    return <span className={`font-mono-num inline-flex min-w-7 justify-center rounded-md px-2 py-1 text-xs ${count ? 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300' : 'bg-neutral-100 text-neutral-500 dark:bg-white/8 dark:text-neutral-400'}`}>{count ?? '—'}</span>;
  }

  function renderUsage(key: UserApiKeyItem) {
    const stats = activity[key.id];
    const quota = key.quota_nano_cny;
    const rows = [
      { label: '今日', cost: stats?.today_nano_cny, requests: stats?.today_requests },
      { label: '近 30 天', cost: stats?.month_nano_cny, requests: stats?.month_requests },
    ];
    return (
      <dl className="grid grid-cols-[max-content_1fr] items-baseline gap-x-2.5 gap-y-0.5 whitespace-nowrap text-[11px] leading-5">
        {rows.map(({ label, cost, requests }) => (
          <div key={label} className="contents">
            <dt className="text-neutral-500 dark:text-neutral-400">{label}</dt>
            <dd className="font-mono-num text-neutral-700 dark:text-neutral-200">
              {cost == null ? '—' : formatCnyShort(cost)}
              {requests != null && <span className="ml-1.5 text-[10px] text-neutral-500 dark:text-neutral-400">{requests} 次</span>}
            </dd>
          </div>
        ))}
        {quota != null && (
          <div className="contents">
            <dt className="text-neutral-500 dark:text-neutral-400">已用 / 总额度</dt>
            <dd className="font-mono-num text-neutral-700 dark:text-neutral-200">
              {formatCnyShort(key.spent_nano_cny)} / {formatCnyShort(quota)}
            </dd>
          </div>
        )}
      </dl>
    );
  }

  const modelOptions = modalOpen && showAdvanced ? [...new Set([
    ...allowedModels,
    ...getModelsForKey({ id: '', name: '', key_prefix: '',
      group_id: groupBySlug.get(keyGroup)?.id ?? '', group_slug: keyGroup, routing_mode: routingMode,
      self_account_ids: selectedSelfAccountIds, quota_nano_cny: null, spent_nano_cny: 0, active: true,
    }).map((row) => row.modelId),
  ])].filter((model) => model.toLowerCase().includes(whitelistSearch.trim().toLowerCase())).sort() : [];

  function openEditModal(k: UserApiKeyItem) {
    setEditingKey(k);
    setKeyName(k.name);
    setRoutingMode(
      k.routing_mode === 'auto_best_value' ||
        k.routing_mode === 'self_only' ||
        k.routing_mode === 'self_first'
        ? k.routing_mode
        : 'fixed_group',
    );
    setSelectedSelfAccountIds(k.self_account_ids ?? []);
    setKeyGroup(k.group_slug || groups[0]?.slug || 'openai');
    setQuotaCny(k.quota_nano_cny != null ? String(nanoToCnyNumber(k.quota_nano_cny)) : '');
    setRpmLimit(k.rpm_limit != null ? String(k.rpm_limit) : '');
    setAllowedModels(k.allowed_models ?? []);
    setWhitelistSearch('');
    setExpiry(k.expires_at ? keyExpiryInput(new Date(k.expires_at)) : '');
    setResetQuota(false);
    setShowAdvanced(true);
    setModalOpen(true);
  }

  async function handleSaveKey() {
    const trimmedName = keyName.trim();
    if (!trimmedName) {
      onNotify('请填写密钥名称', 'error');
      return;
    }
    if (Array.from(trimmedName).length > 20) {
      onNotify('密钥名称最多支持 20 个字符', 'error');
      return;
    }
    try {
      const expiresAt = expiry ? new Date(`${expiry}:00+08:00`).toISOString() : undefined;
      const changedExpiry = !editingKey || expiry !== (editingKey.expires_at ? keyExpiryInput(new Date(editingKey.expires_at)) : '');
      if (changedExpiry && expiresAt && Date.parse(expiresAt) <= Date.now()) throw new Error('到期时间必须晚于当前时间');
      if (editingKey) {
        await updateUserKey(editingKey.id, {
          name: keyName.trim(),
          routing_mode: routingMode,
          group_slug: keyGroup,
          quota_nano_cny: quotaCny.trim() ? cnyToNano(Number(quotaCny) || 0) : null,
          clear_quota: !quotaCny.trim(),
          rpm_limit: rpmLimit.trim() ? Number(rpmLimit) || null : null,
          clear_rpm: !rpmLimit.trim(),
          allowed_models: allowedModels,
          expires_at: changedExpiry ? expiresAt : undefined,
          clear_expiry: changedExpiry && !expiry,
          reset_quota_usage: resetQuota,
          self_account_ids:
            routingMode === 'self_only' || routingMode === 'self_first'
              ? selectedSelfAccountIds
              : [],
        });
        setModalOpen(false);
        onNotify(`密钥「${keyName.trim()}」配置已更新`, 'success');
      } else {
        const res = await createUserKey({
          name: keyName.trim(),
          routing_mode: routingMode,
          group_slug: keyGroup,
          quota_nano_cny: quotaCny.trim() ? cnyToNano(Number(quotaCny) || 0) : null,
          rpm_limit: rpmLimit.trim() ? Number(rpmLimit) || null : null,
          allowed_models: allowedModels,
          expires_at: expiresAt,
          self_account_ids:
            routingMode === 'self_only' || routingMode === 'self_first'
              ? selectedSelfAccountIds
              : undefined,
        });
        setCreatedRawKey(res.raw_key);
        setModalOpen(false);
        onNotify('API 密钥已签发创建', 'success');
      }
      void loadKeys();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleToggle(id: string) {
    try {
      await toggleUserKey(id);
      void loadKeys();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleTwoClickDelete(target: UserApiKeyItem) {
    if (pendingDeleteId !== target.id) {
      setPendingDeleteId(target.id);
      return;
    }
    setPendingDeleteId(null);
    try {
      await deleteUserKey(target.id);
      await loadKeys();
      onNotify(`已删除密钥「${target.name}」`, 'info', {
        label: '撤回',
        onClick: async () => {
          await restoreUserKey(target.id);
          await loadKeys();
          onNotify(`已恢复密钥「${target.name}」`, 'success');
        },
      });
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  return (
    <div className="space-y-5">
      <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div>
            <h2 className="text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
              API 密钥
            </h2>
            <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
              管理您的 API 密钥和访问令牌
            </p>
          </div>

          <button
            type="button"
            onClick={openCreateModal}
            className="btn-primary inline-flex h-9 items-center px-4 text-xs leading-none"
          >
            <Plus className="h-3.5 w-3.5" />
            创建密钥
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-t border-neutral-200/70 pt-3.5 dark:border-white/8">
            <SegmentedControl
              layoutId="api-endpoint-v1-toggle"
              size="sm"
              className="h-8"
              value={endpointWithV1 ? 'v1' : 'bare'}
              onChange={(v) => setEndpointWithV1(v === 'v1')}
              options={[
                { value: 'bare', label: '裸地址' },
                { value: 'v1', label: '含 /v1' },
              ]}
            />

          {resolvedEndpoints.map((ep) => {
            const url = formatEndpointUrl(ep.url, endpointWithV1);
            const probeUrl = endpointProbeUrl(ep.url);
            const latency = probeUrl ? endpointLatency.values[probeUrl] : null;
            return (
              <button
                key={ep.id}
                type="button"
                onClick={() => copyText(`ep-${ep.id}`, url, `接口地址 (${ep.name})`)}
                className="group inline-flex h-8 w-fit max-w-full items-center gap-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 text-xs transition hover:border-emerald-500/45 hover:bg-emerald-500/[0.04] dark:border-white/10 dark:bg-[#141417] dark:hover:border-emerald-500/45"
              >
                <span className="min-w-0 max-w-[40%] truncate font-medium whitespace-nowrap text-neutral-600 dark:text-neutral-300" title={ep.isDefault ? 'API 端点' : ep.name}>
                  {ep.isDefault ? 'API 端点' : ep.name}
                </span>
                {ep.isDefault && (
                  <span className="shrink-0 rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] font-medium whitespace-nowrap text-emerald-700 dark:text-emerald-300">
                    默认
                  </span>
                )}
                <span className="text-neutral-300 dark:text-neutral-600">|</span>
                <span className="font-mono-num min-w-0 truncate font-semibold text-neutral-900 dark:text-neutral-100" title={url}>
                  {url}
                </span>
                {probeUrl && !loadingKeys && (
                  <span className={`font-mono-num shrink-0 whitespace-nowrap ${typeof latency === 'number' ? 'text-emerald-700 dark:text-emerald-300' : 'text-neutral-500 dark:text-neutral-400'}`}>
                    {latency === undefined ? '测速中' : latency === null ? '未测得' : `${latency} ms`}
                  </span>
                )}
                {ep.description && (
                  <Tooltip content={ep.description}>
                    <Info className="h-3 w-3 shrink-0 text-neutral-400" />
                  </Tooltip>
                )}
                <span className="shrink-0 text-neutral-400 transition group-hover:text-emerald-500">
                  {copiedId === `ep-${ep.id}` ? (
                    <Check className="h-3.5 w-3.5 text-emerald-500" />
                  ) : (
                    <Copy className="h-3.5 w-3.5" />
                  )}
                </span>
              </button>
            );
          })}
          {probeUrls.length > 0 && !loadingKeys && (
            <Tooltip content="你的浏览器到该入口的 HTTPS 响应时间。测速不调用模型。">
              <button
                type="button"
                onClick={endpointLatency.refresh}
                disabled={endpointLatency.measuring}
                className="btn-secondary inline-flex h-8 items-center gap-1.5 px-2.5 text-xs"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${endpointLatency.measuring ? 'motion-safe:animate-spin' : ''}`} />
                测延迟
              </button>
            </Tooltip>
          )}
        </div>
      </div>

      {/* Newly created key highlight */}
      {createdRawKey && (
        <div className="flex items-center justify-between gap-3 rounded-2xl border border-emerald-500/40 bg-emerald-500/8 px-5 py-3.5 text-xs text-emerald-800 dark:text-emerald-200">
          <span className="font-mono-num break-all">
            新创建密钥明文：{createdRawKey}
          </span>
          <button
            type="button"
            onClick={() => copyText('new-raw-key', createdRawKey)}
            className="btn-secondary h-8 shrink-0 px-3 text-xs"
          >
            <Copy className="h-3.5 w-3.5" />
            复制密钥
          </button>
        </div>
      )}

      {/* Keys Table (Desktop) + Card Rows (Mobile) */}
      {loadingKeys ? <LoadingSkeleton label="正在加载 API 密钥" /> : <div className="surface-card overflow-hidden rounded-2xl">
        <div className="hidden overflow-x-auto md:block">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-400 dark:border-white/8 dark:bg-[#141417]">
              <tr>
                <th className="whitespace-nowrap px-5 py-3.5 font-medium">名称 / 密钥</th>
                <th className="whitespace-nowrap px-4 py-3.5 font-medium">状态</th>
                <th className="whitespace-nowrap px-4 py-3.5 font-medium">路由策略与限制</th>
                <th className="whitespace-nowrap px-4 py-3.5 font-medium">用量</th>
                <th className="whitespace-nowrap px-4 py-3.5 font-medium">当前并发</th>
                <th className="whitespace-nowrap px-5 py-3.5 text-right font-medium">启停与操作</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
              {keys.length === 0 ? (
                <tr>
                  <td colSpan={6} className="py-12 text-center text-neutral-400">
                    暂无已创建的密钥，点击右上角「创建密钥」立即签发。
                  </td>
                </tr>
              ) : (
                pagedKeys.map((k) => {
                  const isPendingDel = pendingDeleteId === k.id;
                  const copyVal = k.raw_key || k.key_prefix;
                  return (
                    <tr
                      key={k.id}
                      className="transition-colors hover:bg-neutral-50/70 dark:hover:bg-white/2"
                    >
                      <td className="px-5 py-4">
                        <div className="font-semibold text-neutral-900 dark:text-neutral-100">
                          {k.name}
                        </div>
                        <div className="mt-1 flex flex-wrap items-center gap-1.5">
                          <span className="font-mono-num whitespace-nowrap text-[11px] text-neutral-400">
                            {k.key_prefix}
                          </span>
                          {k.raw_key && (
                            <Tooltip content="复制完整密钥">
                              <button
                                type="button"
                                onClick={() => copyText(k.id, copyVal)}
                                className="inline-flex shrink-0 items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] font-medium whitespace-nowrap text-neutral-600 transition hover:border-emerald-500/40 hover:text-emerald-600 dark:border-white/10 dark:bg-white/5 dark:text-neutral-300 dark:hover:text-emerald-400"
                              >
                                {copiedId === k.id ? (
                                  <>
                                    <Check className="h-3 w-3 text-emerald-500" />
                                    已复制
                                  </>
                                ) : (
                                  <>
                                    <Copy className="h-3 w-3" />
                                    复制
                                  </>
                                )}
                              </button>
                            </Tooltip>
                          )}
                        </div>
                      </td>
                      <td className="whitespace-nowrap px-4 py-4">
                        <span className="inline-flex items-center gap-1.5 text-neutral-700 dark:text-neutral-200">
                          <span className={k.active ? 'status-dot-green' : 'status-dot-zinc'} />
                          {k.active ? '启用中' : '已停用'}
                        </span>
                      </td>
                      <td className="px-4 py-4">
                        <div className="flex flex-wrap items-center gap-1.5">
                          {renderKeyRoutingBadges(k)}
                          {k.rpm_limit && (
                            <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                              {k.rpm_limit} RPM
                            </span>
                          )}
                          {k.allowed_models && k.allowed_models.length > 0 && (
                            <span className="font-mono-num rounded bg-indigo-500/10 px-1.5 py-0.5 text-[10px] text-indigo-600 dark:text-indigo-300">
                              {k.reward_key && k.allowed_models.length === 1 ? k.allowed_models[0] : `限 ${k.allowed_models.length} 模型`}
                            </span>
                          )}
                        </div>
                        <div className="mt-1 whitespace-nowrap text-[11px] text-neutral-500">{k.expires_at ? `到期 ${keyExpiryFormat.format(new Date(k.expires_at))}` : '长期有效'}</div>
                      </td>
                      <td className="px-4 py-4">{renderUsage(k)}</td>
                      <td className="px-4 py-4">{renderConcurrency(k)}</td>
                      <td className="whitespace-nowrap px-5 py-4 text-right">
                        <div className="inline-flex items-center gap-2">
                          {!k.reward_key && <Switch size="sm" checked={k.active} onChange={() => handleToggle(k.id)} />}
                          {!k.reward_key && <Tooltip content="查看该密钥路由下全部可用模型及实际价格">
                            <button
                              type="button"
                              onClick={() => {
                                setModelsSearch('');
                                setModelsModalKey(k);
                              }}
                              className="btn-secondary h-7 px-2.5 text-[11px]"
                            >
                              <Coins className="h-3 w-3 text-amber-500" />
                              <span>模型与价格</span>
                            </button>
                          </Tooltip>}
                          <Tooltip content="生成终端命令 / CC-Switch / Magpie 一键导入">
                            <button
                              type="button"
                              onClick={() => setUseKeyTarget(k)}
                              className="btn-secondary h-7 px-2.5 text-[11px]"
                            >
                              <KeyRound className="h-3 w-3 text-emerald-500" />
                              <span>使用密钥</span>
                            </button>
                          </Tooltip>
                          {!k.reward_key && <>
                          <Tooltip content="编辑密钥">
                            <button
                              type="button"
                              onClick={() => openEditModal(k)}
                              className="rounded-lg p-1.5 text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-800 dark:hover:bg-white/10 dark:hover:text-white"
                            >
                              <Pencil className="h-3.5 w-3.5" />
                            </button>
                          </Tooltip>
                          <Tooltip content={isPendingDel ? '再次点击确认删除' : '删除密钥'}>
                            <button
                              type="button"
                              onClick={() => void handleTwoClickDelete(k)}
                              className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] font-medium transition ${
                                isPendingDel
                                  ? 'bg-rose-500 text-white shadow-xs'
                                  : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500'
                              }`}
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                              {isPendingDel && <span>确认删除</span>}
                            </button>
                          </Tooltip>
                          </>}
                        </div>
                      </td>
                    </tr>
                  );
                })
              )}
            </tbody>
          </table>
        </div>

        {/* Mobile Compact Cards */}
        <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
          {keys.length === 0 ? (
            <div className="px-4 py-10 text-center text-xs text-neutral-400">
              暂无已创建的密钥，点击右上角「创建密钥」立即签发。
            </div>
          ) : (
            pagedKeys.map((k) => {
              const isPendingDel = pendingDeleteId === k.id;
              const copyVal = k.raw_key || k.key_prefix;
              return (
                <div key={k.id} className="space-y-2.5 p-3.5 text-xs">
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5">
                        <span className={k.active ? 'status-dot-green' : 'status-dot-zinc'} />
                        <span className="truncate font-semibold text-neutral-900 dark:text-neutral-100">
                          {k.name}
                        </span>
                      </div>
                      <div className="mt-1 flex flex-wrap items-center gap-1.5">
                        <span className="font-mono-num text-[11px] text-neutral-400">
                          {k.key_prefix}
                        </span>
                        {k.raw_key && (
                          <button
                            type="button"
                            onClick={() => copyText(k.id, copyVal)}
                            className="inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] font-medium text-neutral-600 dark:border-white/10 dark:bg-white/5 dark:text-neutral-300"
                          >
                            {copiedId === k.id ? (
                              <>
                                <Check className="h-3 w-3 text-emerald-500" />
                                已复制
                              </>
                            ) : (
                              <>
                                <Copy className="h-3 w-3" />
                                复制
                              </>
                            )}
                          </button>
                        )}
                      </div>
                    </div>
                    {!k.reward_key && <Switch size="sm" checked={k.active} onChange={() => handleToggle(k.id)} />}
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    {renderKeyRoutingBadges(k, true)}
                    {k.rpm_limit && (
                      <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                        {k.rpm_limit} RPM
                      </span>
                    )}
                    {k.allowed_models && k.allowed_models.length > 0 && (
                      <span className="font-mono-num rounded bg-indigo-500/10 px-1.5 py-0.5 text-[10px] text-indigo-600 dark:text-indigo-300">
                        {k.reward_key && k.allowed_models.length === 1 ? k.allowed_models[0] : `限 ${k.allowed_models.length} 模型`}
                      </span>
                    )}
                  </div>

                  <div className="flex flex-wrap items-start justify-between gap-2 text-[11px]">
                    {renderUsage(k)}
                    <div className="space-y-1">
                      <div>当前并发 {renderConcurrency(k)}</div>
                      <div className="text-neutral-500">{k.expires_at ? `到期 ${keyExpiryFormat.format(new Date(k.expires_at))}` : '长期有效'}</div>
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
                    <div className="flex items-center gap-1.5">
                      {!k.reward_key && <button
                        type="button"
                        onClick={() => {
                          setModelsSearch('');
                          setModelsModalKey(k);
                        }}
                        className="btn-secondary h-7 px-2 text-[11px]"
                      >
                        <Coins className="h-3 w-3 text-amber-500" />
                        <span>价格</span>
                      </button>}
                      <button
                        type="button"
                        onClick={() => setUseKeyTarget(k)}
                        className="btn-secondary h-7 px-2 text-[11px]"
                      >
                        <KeyRound className="h-3 w-3 text-emerald-500" />
                        <span>使用</span>
                      </button>
                      {!k.reward_key && <>
                      <button
                        type="button"
                        onClick={() => openEditModal(k)}
                        className="btn-secondary h-7 px-2 text-[11px]"
                      >
                        <Pencil className="h-3 w-3" />
                        编辑
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleTwoClickDelete(k)}
                        className={`inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium transition ${
                          isPendingDel
                            ? 'bg-rose-500 text-white shadow-xs'
                            : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500'
                        }`}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        {isPendingDel && <span>确认</span>}
                      </button>
                      </>}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
        {keys.length > 0 && (
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={keys.length}
            unitLabel="枚密钥"
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => {
              setPageSize(n);
              setPage(1);
            }}
          />
        )}
      </div>}

      {/* Create / Edit Key Dialog */}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingKey ? `编辑密钥 · ${editingKey.name}` : '创建 API 密钥'}
        description="支持固定路由分组或全模型智能路由选路；并发限制统一在用户账号层面配置。"
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4">
          <div>
            <div className="mb-1.5 flex items-center justify-between text-xs font-medium text-neutral-600 dark:text-neutral-300">
              <span>密钥名称</span>
              <span className="font-mono-num text-[11px] text-neutral-400">
                {Array.from(keyName).length}/20
              </span>
            </div>
            <FormInput
              value={keyName}
              maxLength={20}
              onChange={(e) => setKeyName(e.target.value.slice(0, 20))}
              placeholder="例如：Claude Code / 生产环境"
              className="input-field h-10 px-3.5 text-sm"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
              路由调度策略
            </label>
            <SegmentedControl
              layoutId="create-key-routing-mode"
              value={routingMode}
              onChange={(v) => setRoutingMode(v as typeof routingMode)}
              fullWidth
              className={allowSelfAccounts ? 'flex-wrap sm:flex-nowrap [&>button]:basis-[calc(50%-0.125rem)] sm:[&>button]:basis-0' : ''}
              options={[
                { value: 'fixed_group', label: '固定分组' },
                { value: 'auto_best_value', label: '智能路由' },
                ...(allowSelfAccounts
                  ? [
                      { value: 'self_first', label: '优先自建' },
                      { value: 'self_only', label: '仅用自建' },
                    ]
                  : []),
              ]}
            />
            <p className="mt-1.5 text-[11px] text-neutral-400">
              {routingMode === 'auto_best_value'
                ? '智能路由模式：按请求模型自动在您有权访问且健康的分组间动态优选综合倍率最低的节点。'
                : routingMode === 'self_only'
                  ? '仅用自建账号模式：只通过您在「我的账号」中绑定的私有渠道发起调用，平台余额 0 扣费。'
                  : routingMode === 'self_first'
                    ? '优先自建模式：优先使用您的自建账号（免扣费）；当无匹配模型或首字前失败时，自动回退下方所选平台分组（按常规计费）。'
                    : '将密钥所有请求固定路由到下方所选分组。'}
            </p>
          </div>

          {routingMode !== 'self_only' && routingMode !== 'auto_best_value' && (
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                {routingMode === 'self_first' ? '回退分组（自建不可用时回退）' : '分组'}
              </label>
              <GroupPicker
                value={keyGroup}
                onChange={setKeyGroup}
                groups={groups}
              />
              {editingKey && keyGroup === editingKey.group_slug && (editingKey.group_status === 'disabled' || editingKey.group_status === 'deleted') && (
                <p className="mt-1.5 text-[11px] text-amber-700 dark:text-amber-300">
                  「{editingKey.group_name || keyGroup}」{editingKey.group_status === 'deleted' ? '已删除' : '已停用'}，请选择启用的分组
                </p>
              )}
            </div>
          )}

          {allowSelfAccounts && (routingMode === 'self_only' || routingMode === 'self_first') && (
            <div className="rounded-xl border border-cyan-500/25 bg-cyan-500/[0.04] p-3">
              <div className="mb-2 flex items-center justify-between text-[11px] font-medium text-neutral-700 dark:text-neutral-200">
                <span>指定自建账号</span>
                <span className="text-cyan-600 dark:text-cyan-400">
                  已绑定 {selfAccounts.length} 个
                </span>
              </div>
              {selfAccounts.length === 0 ? (
                <div className="text-[11px] text-neutral-400">
                  您尚未添加自建账号，请前往左侧「我的账号」添加。
                </div>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {selfAccounts.map((sa) => {
                    const active = selectedSelfAccountIds.includes(sa.account.id);
                    return (
                      <button
                        key={sa.account.id}
                        type="button"
                        onClick={() =>
                          setSelectedSelfAccountIds((prev) =>
                            active
                              ? prev.filter((id) => id !== sa.account.id)
                              : [...prev, sa.account.id],
                          )
                        }
                        className={`max-w-full wrap-anywhere rounded-lg border px-2.5 py-1 text-[11px] transition ${
                          active
                            ? 'border-cyan-500 bg-cyan-500/15 font-medium text-cyan-700 dark:text-cyan-300'
                            : 'border-neutral-200/80 bg-white text-neutral-600 dark:border-white/10 dark:bg-white/5 dark:text-neutral-300'
                        }`}
                      >
                        {sa.account.name}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {/* Collapsible Policy Section (No Concurrency Limit on Keys) */}
          <div className="rounded-xl border border-neutral-200/80 dark:border-white/10">
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="flex w-full items-center justify-between px-3.5 py-2.5 text-xs font-medium text-neutral-700 dark:text-neutral-200"
            >
              <span>限额与风控策略</span>
              <ChevronDown
                className={`h-4 w-4 text-neutral-400 transition-transform ${showAdvanced ? 'rotate-180' : ''}`}
              />
            </button>
            {showAdvanced && (
              <div className="space-y-3 border-t border-neutral-200/80 p-3.5 dark:border-white/8">
                <div className="grid grid-cols-2 gap-3">
                  <div>
                    <label className="mb-1 block text-[11px] text-neutral-500">总额度</label>
                    <FormInput
                      type="number"
                      min="0"
                      step="0.1"
                      value={quotaCny}
                      onChange={(e) => setQuotaCny(e.target.value)}
                      placeholder="留空不限"
                      className="input-field h-8 text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] text-neutral-500">RPM 速率上限</label>
                    <FormInput
                      type="number"
                      min="1"
                      value={rpmLimit}
                      onChange={(e) => setRpmLimit(e.target.value)}
                      placeholder="留空不限"
                      className="input-field h-8 text-xs"
                    />
                  </div>
                </div>
                {editingKey && <label className="flex items-center gap-2 text-xs text-neutral-600 dark:text-neutral-300">
                  <input type="checkbox" checked={resetQuota} onChange={(event) => setResetQuota(event.target.checked)} />保存时重置已用额度，保留用量记录
                </label>}
                <div>
                  <span className="mb-1 block text-[11px] text-neutral-500" id="key-expiry">到期时间（北京时间）</span>
                  <div className="mb-2 flex flex-wrap items-center gap-2" role="group" aria-labelledby="key-expiry">
                    <DatePicker value={expiry.slice(0, 10)} onChange={(date) => setExpiry(`${date}T${expiry.slice(11) || '23:59'}`)} />
                    {expiry && <>
                      <Select size="xs" value={expiry.slice(11, 13)} options={expiryHours} onChange={(hour) => setExpiry(`${expiry.slice(0, 11)}${hour}${expiry.slice(13)}`)} />
                      <Select size="xs" value={expiry.slice(14)} options={expiryMinutes} onChange={(minute) => setExpiry(`${expiry.slice(0, 14)}${minute}`)} />
                    </>}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {[30, 90].map((days) => <button key={days} type="button" className="btn-secondary h-8 px-2 text-xs" onClick={() => {
                      const base = expiry ? Date.parse(`${expiry}:00+08:00`) : Date.now();
                      setExpiry(keyExpiryInput(new Date(base + days * 86_400_000)));
                    }}>+{days} 天</button>)}
                    <button type="button" onClick={() => setExpiry('')} className="btn-secondary h-8 px-2 text-xs">长期</button>
                  </div>
                </div>
                <div className="space-y-2">
                  <div className="flex justify-between text-[11px] text-neutral-500"><label htmlFor="key-whitelist">模型白名单 · {allowedModels.length ? `已选 ${allowedModels.length} 个` : '未限制'}</label><button type="button" onClick={() => setAllowedModels([])} disabled={!allowedModels.length}>清空</button></div>
                  <FormInput id="key-whitelist" value={whitelistSearch} onChange={(event) => setWhitelistSearch(event.target.value)} placeholder="搜索可用模型" className="input-field h-8 text-xs" />
                  <div className="grid max-h-36 gap-1 overflow-y-auto rounded-lg border border-neutral-200 p-2 dark:border-white/10 sm:grid-cols-2">
                    {modelOptions.length ? modelOptions.map((model) => <label key={model} className="flex min-w-0 items-start gap-2 p-1 text-xs">
                      <input type="checkbox" checked={allowedModels.includes(model)} onChange={(event) => setAllowedModels((previous) => event.target.checked ? [...previous, model] : previous.filter((item) => item !== model))} />
                      <span className="break-all">{model}</span>
                    </label>) : <span className="p-1 text-xs text-neutral-500">暂无匹配模型</span>}
                  </div>
                </div>
              </div>
            )}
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
              onClick={handleSaveKey}
              className="btn-primary h-9 px-4 text-xs"
            >
              {editingKey ? '保存修改' : '确认创建'}
            </button>
          </div>
        </div>
      </Dialog>

      <UseKeyModal
        keyItem={useKeyTarget}
        codexBaseUrl={formatEndpointUrl(resolvedEndpoints[0].url, true)}
        open={Boolean(useKeyTarget)}
        onClose={() => setUseKeyTarget(null)}
      />

      {/* Per-Key Routing Models & Effective Prices Dialog */}
      <Dialog
        open={Boolean(modelsModalKey)}
        onClose={() => setModelsModalKey(null)}
        title={modelsModalKey ? `可用模型与价格 · ${modelsModalKey.name}` : '可用模型与价格'}
        description={
          modelsModalKey
            ? modelsModalKey.routing_mode === 'auto_best_value'
              ? '智能路由模式 · 按全部可用分组中综合倍率最优节点展示折后单价'
              : modelsModalKey.routing_mode === 'self_only'
                ? '仅用自建模式 · 由您绑定的私有自建账号提供服务，平台余额 ¥0.00 免扣费'
                : modelsModalKey.routing_mode === 'self_first'
                  ? `优先自建模式 · 自建账号模型免扣费；回退分组：${currentGroupForKey(modelsModalKey)?.name || modelsModalKey.group_name || modelsModalKey.group_slug}`
                  : `固定分组路由 · ${currentGroupForKey(modelsModalKey)?.name || modelsModalKey.group_name || modelsModalKey.group_slug}`
            : undefined
        }
        maxWidthClass="max-w-3xl"
      >
        {modelsModalKey &&
          (() => {
            const allRows = getModelsForKey(modelsModalKey);
            const q = modelsSearch.trim().toLowerCase();
            const filtered = q
              ? allRows.filter(
                  (r) =>
                    r.modelId.toLowerCase().includes(q) ||
                    r.groupName.toLowerCase().includes(q),
                )
              : allRows;

            return (
              <div className="space-y-3 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="relative min-w-0 flex-[1_1_12rem]">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                    <FormInput
                      value={modelsSearch}
                      onChange={(e) => setModelsSearch(e.target.value)}
                      placeholder="按模型 ID 或分组名称搜索..."
                      className="input-field h-8.5 pl-8 text-xs"
                    />
                  </div>
                  <span className="font-mono-num text-[11px] text-neutral-400">
                    共 {new Set(filtered.map((row) => row.modelId)).size} / {new Set(allRows.map((row) => row.modelId)).size} 个可用模型
                  </span>
                </div>

                {filtered.length === 0 ? (
                  <div className="rounded-xl border border-dashed border-neutral-200 py-10 text-center text-neutral-400 dark:border-white/10">
                    当前路由配置下暂无匹配的可用模型
                  </div>
                ) : (
                  <div className="md:max-h-[55dvh] md:overflow-auto rounded-xl border border-neutral-200/80 dark:border-white/8">
                    <table className="responsive-records w-full text-left text-xs">
                      <thead className="sticky top-0 border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                        <tr>
                          <th className="px-3.5 py-2.5 font-medium">模型 ID</th>
                          <th className="px-3 py-2.5 font-medium">命中渠道 / 倍率</th>
                          <th className="px-3.5 py-2.5 font-medium">实际计费单价</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                        {filtered.map((row) => {
                          const effRatio = row.effBps / 10000;
                          const rule = row.rule;
                          return (
                            <tr
                              key={`${row.groupSlug}:${row.modelId}`}
                              className="hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]"
                            >
                              <td data-mobile-wide className="px-3.5 py-2.5">
                                <div className="flex items-center gap-2">
                                  <ModelIcon model={row.modelId} size={14} />
                                  <span className="font-mono-num min-w-0 wrap-anywhere font-medium text-neutral-900 dark:text-neutral-100">
                                    {row.modelId}
                                  </span>
                                </div>
                              </td>
                              <td data-mobile-label="命中渠道 / 倍率" data-mobile-wide className="px-3 py-2.5">
                                {row.isSelfFree ? (
                                  <span className="inline-flex w-fit items-center gap-1 rounded-md bg-emerald-500/12 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                                    {modelsModalKey.routing_mode === 'self_first' ? '优先自建' : '自建账号'}
                                  </span>
                                ) : (
                                  <div className="inline-flex w-fit items-center gap-1.5 rounded-md bg-neutral-100 px-2 py-0.5 text-[11px] dark:bg-white/8">
                                    <span className="font-medium text-neutral-700 dark:text-neutral-200">
                                      {modelsModalKey.routing_mode === 'self_first' && '回退 · '}{row.groupName}
                                    </span>
                                    <span className="font-mono-num text-[10px] font-semibold text-neutral-600 dark:text-neutral-300">
                                      {formatMultiplier(row.effBps)}
                                    </span>
                                  </div>
                                )}
                              </td>
                              <td data-mobile-label="实际计费单价" data-mobile-wide className="px-3.5 py-2.5">
                                {row.isSelfFree ? (
                                  <span className="inline-flex items-center rounded-md bg-emerald-500/10 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                                    不计费 (自建)
                                  </span>
                                ) : !rule ? (
                                  <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                                    未配置定价
                                  </span>
                                ) : rule.mode.mode === 'per_token' ? (
                                  <div className="font-mono-num flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]">
                                    <Tooltip content="输入单价 (元 / 1M Tokens)">
                                      <span className="inline-flex items-center gap-1">
                                        <ArrowDownToLine className="h-3.5 w-3.5 text-emerald-500" />
                                        <strong className="text-emerald-600 dark:text-emerald-400">
                                          {formatCnyShort(Math.round(rule.mode.input_per_m_nano * effRatio))}
                                        </strong>
                                      </span>
                                    </Tooltip>
                                    <Tooltip content="输出单价 (元 / 1M Tokens)">
                                      <span className="inline-flex items-center gap-1">
                                        <ArrowUpFromLine className="h-3.5 w-3.5 text-neutral-500 dark:text-neutral-300" />
                                        <strong className="text-neutral-900 dark:text-white">
                                          {formatCnyShort(Math.round(rule.mode.output_per_m_nano * effRatio))}
                                        </strong>
                                      </span>
                                    </Tooltip>
                                    <Tooltip content="缓存读取单价 (元 / 1M Tokens)">
                                      <span className="inline-flex items-center gap-1">
                                        <DatabaseZap className="h-3.5 w-3.5 text-sky-500" />
                                        <strong className="text-sky-600 dark:text-sky-400">
                                          {formatCnyShort(
                                            Math.round(rule.mode.cache_read_per_m_nano * effRatio),
                                          )}
                                        </strong>
                                      </span>
                                    </Tooltip>
                                    <span className="text-[10px] text-neutral-400">/M</span>
                                  </div>
                                ) : rule.mode.mode === 'per_image' ? (
                                  (() => {
                                    const imgTiers = sortResolutionTiers(rule.mode.tier_overrides);
                                    const refEntries = Object.entries(
                                      rule.mode.ref_image_overrides ?? {},
                                    )
                                      .map(([k, v]) => ({ count: Number(k), nano: v }))
                                      .filter((x) => Number.isFinite(x.count) && x.count > 0)
                                      .sort((a, b) => a.count - b.count);
                                    const extraRefNano = rule.mode.extra_per_ref_image_nano ?? 0;
                                    return (
                                      <div className="font-mono-num flex flex-wrap items-center gap-1.5">
                                        {imgTiers.length > 0 ? (
                                          imgTiers.map((t) => (
                                            <span
                                              key={t.key}
                                              className="inline-flex items-center gap-1 rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] dark:border-white/10 dark:bg-white/5"
                                            >
                                              <span className="font-semibold text-neutral-700 dark:text-neutral-200">
                                                {t.label}
                                              </span>
                                              <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                                {formatCnyShort(Math.round(t.nano * effRatio))}
                                              </span>
                                            </span>
                                          ))
                                        ) : (
                                          <span className="inline-flex items-center gap-1 rounded border border-neutral-200/80 bg-neutral-50 px-2 py-0.5 text-[11px] dark:border-white/10 dark:bg-white/5">
                                            <ImageIcon className="h-3 w-3 text-emerald-500" />
                                            <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                              {formatCnyShort(
                                                Math.round(rule.mode.default_per_image_nano * effRatio),
                                              )}
                                            </span>
                                            <span className="text-[10px] text-neutral-400">/ 张</span>
                                          </span>
                                        )}
                                        {refEntries.map((r) => (
                                          <span
                                            key={`ref-${r.count}`}
                                            className="inline-flex items-center gap-1 rounded border border-violet-500/25 bg-violet-500/8 px-1.5 py-0.5 text-[10px] text-violet-700 dark:text-violet-300"
                                            title={`传入 ${r.count} 张参考图时的单张生图定价`}
                                          >
                                            <span>{r.count}参考图</span>
                                            <span className="font-semibold">
                                              {formatCnyShort(Math.round(r.nano * effRatio))}
                                            </span>
                                          </span>
                                        ))}
                                        {extraRefNano > 0 && (
                                          <span
                                            className="inline-flex items-center gap-0.5 rounded border border-violet-500/25 bg-violet-500/8 px-1.5 py-0.5 text-[10px] text-violet-700 dark:text-violet-300"
                                            title="图生图每张参考图加价"
                                          >
                                            参考图 +{formatCnyShort(Math.round(extraRefNano * effRatio))}/张
                                          </span>
                                        )}
                                      </div>
                                    );
                                  })()
                                ) : (
                                  <span className="text-neutral-500">混合计费</span>
                                )}
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                )}
              </div>
            );
          })()}
      </Dialog>
    </div>
  );
}
