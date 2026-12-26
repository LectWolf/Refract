import { paginate } from '../lib/pagination';
import { useEffect, useMemo, useRef, useState } from 'react';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import {
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  GripVertical,
  Pencil,
  Plus,
  Search,
  Server,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { ModelIcon } from '../components/ModelIcon';
import { DeepSeekChatCompatibilityFields } from '../components/DeepSeekChatCompatibilityFields';
import { ModelProtocolBadges } from '../components/ModelProtocolBadges';
import {
  PLATFORM_CATALOG,
  PlatformIcon,
  platformDisplayName,
  resolvePlatformKey,
  type PlatformKey,
} from '../components/PlatformIcon';
import { HoverCard } from '../components/HoverCard';
import { Dialog } from '../components/ui/Dialog';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import { Tooltip } from '../components/ui/Tooltip';
import {
  deleteGroup,
  normalizeErrorMessage,
  reorderGroups,
  upsertGroup,
  adminGroupModelProtocols,
  adminVerifyGroupModel,
  type GroupModelCheck,
  type ProbeTarget,
  type GroupModelProtocolItem,
} from '../lib/api';
import { formatCnyShort, formatMultiplier } from '../lib/format';
import { sortResolutionTiers } from '../lib/pricing';
import type {
  AccountWithHealth,
  EndpointKind,
  GroupCategory,
  GroupConfig,
  ModelPriceRule,
} from '../lib/types';
import { ENDPOINT_KINDS } from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';

type VerificationPlan = {
  action: string;
  groupId: string;
  whitelistOnly: boolean;
  items: GroupModelProtocolItem[];
  channels: number;
  targets: number;
};

function probeKey(target: ProbeTarget) {
  return JSON.stringify([target.account_id, target.model, target.protocol]);
}

function ChannelProtocolChecks({ checks }: { checks: GroupModelCheck[] }) {
  const channels = new Map<string, GroupModelCheck[]>();
  for (const check of checks) {
    const rows = channels.get(check.account_id) ?? [];
    rows.push(check);
    channels.set(check.account_id, rows);
  }
  return (
    <div className="max-h-[55dvh] space-y-3 overflow-y-auto overscroll-contain">
      {Array.from(channels, ([id, rows]) => (
        <div key={id} className="space-y-1.5">
          <div className="wrap-anywhere font-medium">{rows[0].account_name}</div>
          <ModelProtocolBadges items={rows.map((row) => row.protocol)} showVerification />
          {Array.from(new Set(rows.map((row) => row.error).filter(Boolean))).map((error) => (
            <div key={error} className="wrap-anywhere text-[11px] text-amber-600 dark:text-amber-400">{error}</div>
          ))}
        </div>
      ))}
    </div>
  );
}

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  groups: GroupConfig[];
  accounts: AccountWithHealth[];
  prices: ModelPriceRule[];
  onRefresh: () => void;
  onNavigate: (to: string) => void;
  onOpenGroupChannels?: (groupId: string) => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}


interface MappingRow {
  from: string;
  to: string;
}

interface EndpointRow {
  model: string;
  endpoints: EndpointKind[];
}

interface ModelRoutingRow {
  id: string;
  model: string;
  accountIds: string[];
}

export function GroupsPage({
  groups,
  accounts,
  prices,
  onRefresh,
  onNavigate,
  onOpenGroupChannels,
  onNotify,
}: Props) {
  const pending = usePendingDeletions();
  const [modalOpen, setModalOpen] = useState(false);
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [pendingDeleteGroupId, setPendingDeleteGroupId] = useState<string | null>(null);
  useEffect(() => {
    if (!pendingDeleteGroupId) return;
    const t = setTimeout(() => setPendingDeleteGroupId(null), 3500);
    return () => clearTimeout(t);
  }, [pendingDeleteGroupId]);

  const [gName, setGName] = useState('');
  const [gDesc, setGDesc] = useState('');
  const [gCat, setGCat] = useState<PlatformKey>('openai');
  const [gCustomCat, setGCustomCat] = useState('');
  const [gMul, setGMul] = useState('1.000');
  const [gVisibility, setGVisibility] = useState<'public' | 'exclusive'>('public');
  const [gMinMarginPct, setGMinMarginPct] = useState('0');
  const [gSearchPriceCny, setGSearchPriceCny] = useState('');
  const [gFetchPriceCny, setGFetchPriceCny] = useState('');
  const [gEnabled, setGEnabled] = useState(true);
  const [gSysPromptEnabled, setGSysPromptEnabled] = useState(false);
  const [gSysPrompt, setGSysPrompt] = useState('');

  // Whitelist model selector (click-to-select from pricing catalog)
  const [gAllModels, setGAllModels] = useState(true);
  const [gSelectedModels, setGSelectedModels] = useState<string[]>([]);
  const [modelSearch, setModelSearch] = useState('');
  const [customModelDraft, setCustomModelDraft] = useState('');

  const [showMapping, setShowMapping] = useState(false);
  const [gMappingRows, setGMappingRows] = useState<MappingRow[]>([]);
  const [gEndpointRows, setGEndpointRows] = useState<EndpointRow[]>([]);
  const [groupModelMatrix, setGroupModelMatrix] = useState<{
    groupId: string;
    items: GroupModelProtocolItem[];
    error?: string;
  } | null>(null);
  const [verification, setVerification] = useState<{ groupId: string; model: string; done: number; total: number } | null>(null);
  const [verifiedModels, setVerifiedModels] = useState<Record<string, {
    checks?: GroupModelCheck[];
    error?: string;
  }>>({});
  const [manualTestModel, setManualTestModel] = useState('');
  const [confirmation, setConfirmation] = useState<VerificationPlan | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const previewRun = useRef(0);
  useEffect(() => {
    if (!confirmation) return;
    const timer = window.setTimeout(() => setConfirmation(null), 6000);
    return () => window.clearTimeout(timer);
  }, [confirmation]);

  function resetConfirmation() {
    previewRun.current += 1;
    setPreviewing(false);
    setConfirmation(null);
  }
  const [gFallbackGroupId, setGFallbackGroupId] = useState('');
  const [gWebToolChannels, setGWebToolChannels] = useState<NonNullable<GroupConfig['web_tool_channels']>>({});
  const [gDeepSeekChat, setGDeepSeekChat] = useState<NonNullable<GroupConfig['deepseek_chat_compatibility']>>({
    enabled: false, reference_fingerprints: {},
  });
  const [gModelRoutingRows, setGModelRoutingRows] = useState<ModelRoutingRow[]>([]);
  const [reordering, setReordering] = useState(false);
  const [dragGroupId, setDragGroupId] = useState<string | null>(null);
  const [dragOverGroupId, setDragOverGroupId] = useState<string | null>(null);
  const [priceModalGroup, setPriceModalGroup] = useState<GroupConfig | null>(null);
  const [groupModelSearch, setGroupModelSearch] = useState('');
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);

  const routingAccountOptions = useMemo(() => {
    if (!editingGroupId) return [];
    return accounts
      .map(({ account }) => account)
      .filter((account) => !account.owner_tenant_id && (
        account.group_id === editingGroupId || account.group_ids?.includes(editingGroupId)
      ))
      .sort((a, b) => a.name.localeCompare(b.name))
      .map((account) => ({
        value: account.id,
        label: account.name,
        desc: [account.role === 'backup' ? '备用' : '主用', account.enabled === false ? '已停用' : '', account.note]
          .filter(Boolean).join(' · '),
        icon: <PlatformIcon platform={account.platform ?? 'custom'} size={16} />,
      }));
  }, [accounts, editingGroupId]);
  const routingAccountIds = useMemo(
    () => new Set(routingAccountOptions.map((option) => option.value)),
    [routingAccountOptions],
  );

  const webToolChannelOptions = useMemo(() => [
    { value: '', label: '沿用分组选路' },
    ...accounts.map(({ account }) => account)
      .filter((account) => !account.owner_tenant_id && account.credential_kind === 'api_key'
        && account.runtime.endpoint.base_url.startsWith('https://'))
      .sort((a, b) => a.name.localeCompare(b.name))
      .map((account) => ({
        value: account.id,
        label: account.name,
        desc: account.enabled === false ? '已停用' : undefined,
        icon: <PlatformIcon platform={account.platform ?? 'custom'} size={16} />,
      })),
  ], [accounts]);

  const sortedGroups = useMemo(
    () =>
      groups.filter((group) => !pending.has(`group:${group.id}`)).sort(
        (a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.name.localeCompare(b.name),
      ),
    [groups, pending],
  );
  const { totalPages, safePage, items: pagedGroups } = paginate(sortedGroups, page, pageSize);

  function collectAccountAvailableModels(acc: AccountWithHealth): {
    models: string[];
    isWildcard: boolean;
  } {
    const set = new Set<string>();
    for (const k of Object.keys(acc.account.model_mapping ?? {})) {
      const t = k.trim();
      if (t && t !== '*') set.add(t);
    }
    const allowed = (acc.account.allowed_models ?? []).map((s) => s.trim()).filter(Boolean);
    if (allowed.length > 0 && !allowed.includes('*')) {
      for (const m of allowed) set.add(m);
      return { models: Array.from(set), isWildcard: false };
    }
    const upstream = (acc.account.upstream_models ?? []).map((s) => s.trim()).filter(Boolean);
    for (const m of upstream) {
      if (m !== '*') set.add(m);
    }
    return { models: Array.from(set), isWildcard: upstream.length === 0 };
  }

  const upstreamModelPool = useMemo(() => {
    const set = new Set<string>();
    for (const acc of accounts) {
      for (const m of collectAccountAvailableModels(acc).models) {
        set.add(m);
      }
    }
    for (const r of gMappingRows) {
      if (r.to.trim()) set.add(r.to.trim());
    }
    return Array.from(set).sort();
  }, [accounts, gMappingRows]);

  function computeGroupAvailableModels(grp: GroupConfig): string[] {
    const pricedAll = new Set<string>();
    for (const r of prices) {
      if (!r.enabled) continue;
      if (r.model_id) pricedAll.add(r.model_id);
      for (const a of r.model_aliases ?? []) {
        if (a) pricedAll.add(a);
      }
    }
    const candidates = new Set<string>();
    let hasWildcard = false;
    for (const a of accounts) {
      if (!(a.account.enabled ?? true)) continue;
      const gids = (a.account.group_ids?.length ? a.account.group_ids : a.account.group_id ? [a.account.group_id] : []).filter(Boolean);
      if (!gids.includes(grp.id)) continue;
      const info = collectAccountAvailableModels(a);
      for (const m of info.models) candidates.add(m);
      if (info.isWildcard) hasWildcard = true;
    }
    const mappings = Object.keys(grp.model_mapping ?? {});
    for (const alias of mappings) {
      if (alias.trim() && !alias.trim().endsWith('*')) candidates.add(alias.trim());
    }
    const whitelist = (grp.supported_models ?? []).map((s) => s.trim()).filter(Boolean);
    const allowAll = (!grp.restrict_models && whitelist.length === 0) || whitelist.includes('*');
    if (hasWildcard) {
      for (const m of pricedAll) candidates.add(m);
    }
    if (candidates.size === 0 && !allowAll) {
      for (const model of whitelist) candidates.add(model);
    }
    const matches = (pattern: string, model: string) => pattern.endsWith('*')
      ? model.startsWith(pattern.slice(0, -1))
      : pattern === model;
    return Array.from(candidates).filter((model) =>
      !model.endsWith('*') && (allowAll || [...whitelist, ...mappings].some((pattern) => matches(pattern, model))),
    ).sort();
  }

  function findRuleForModel(modelId: string, group: GroupConfig): ModelPriceRule | undefined {
    const findPrice = (id: string) => {
      const matches = prices.filter((rule) => rule.enabled && rule.usage_scope !== 'upstream'
        && [rule.model_id, ...(rule.model_aliases ?? [])].some((pattern) =>
          pattern.endsWith('*') ? id.startsWith(pattern.slice(0, -1)) : id === pattern,
        ));
      return matches.find((rule) => rule.group_ids?.includes(group.id))
        ?? matches.find((rule) => !rule.group_ids?.length);
    };
    const mapping = group.model_mapping ?? {};
    const target = mapping[modelId] ?? Object.keys(mapping)
      .filter((pattern) => pattern.endsWith('*') && modelId.startsWith(pattern.slice(0, -1)))
      .sort((a, b) => b.length - a.length)
      .map((pattern) => mapping[pattern])[0];
    return findPrice(modelId) ?? (target ? findPrice(target) : undefined);
  }

  const catalogModelIds = useMemo(() => {
    const set = new Set<string>();
    if (editingGroupId) {
      const boundAccs = accounts.filter((a) => {
        if (!(a.account.enabled ?? true)) return false;
        const gids = (a.account.group_ids?.length ? a.account.group_ids : a.account.group_id ? [a.account.group_id] : []).filter(Boolean);
        return gids.includes(editingGroupId);
      });
      let hasWildcard = false;
      for (const acc of boundAccs) {
        const info = collectAccountAvailableModels(acc);
        for (const m of info.models) set.add(m);
        if (info.isWildcard) hasWildcard = true;
      }
      if (set.size === 0 && (hasWildcard || boundAccs.length === 0)) {
        for (const m of upstreamModelPool) set.add(m);
        if (set.size === 0) {
          for (const p of prices) {
            if (p.model_id) set.add(p.model_id);
            for (const a of p.model_aliases ?? []) {
              if (a) set.add(a);
            }
          }
        }
      }
    } else {
      for (const m of upstreamModelPool) set.add(m);
      for (const p of prices) {
        if (p.model_id) set.add(p.model_id);
        for (const a of p.model_aliases ?? []) {
          if (a) set.add(a);
        }
      }
    }
    for (const m of gSelectedModels) {
      if (m !== '*') set.add(m);
    }
    return Array.from(set).sort();
  }, [editingGroupId, accounts, prices, upstreamModelPool, gMappingRows, gSelectedModels]);

  const filteredCatalogModels = useMemo(() => {
    const q = modelSearch.trim().toLowerCase();
    if (!q) return catalogModelIds;
    return catalogModelIds.filter((id) => id.toLowerCase().includes(q));
  }, [catalogModelIds, modelSearch]);

  useEffect(() => {
    const groupId = priceModalGroup?.id;
    if (!groupId) return;
    setVerifiedModels({});
    let cancelled = false;
    adminGroupModelProtocols(groupId)
      .then((items) => {
        if (!cancelled) setGroupModelMatrix({ groupId, items });
      })
      .catch((error: Error) => {
        if (!cancelled) setGroupModelMatrix({ groupId, items: [], error: normalizeErrorMessage(error.message) });
      });
    return () => { cancelled = true; };
  }, [priceModalGroup?.id]);

  async function confirmVerification(action: string, models: string[], whitelistOnly: boolean) {
    if (!priceModalGroup || verification || previewing || !models.length) return;
    const groupId = priceModalGroup.id;
    if (confirmation?.action === action && confirmation.groupId === groupId) {
      resetConfirmation();
      await verifyGroupModels(confirmation);
      return;
    }
    resetConfirmation();
    const run = previewRun.current;
    setPreviewing(true);
    try {
      const existing = groupModelMatrix?.groupId === groupId ? groupModelMatrix.items : [];
      const wanted = new Set(models);
      let items = existing.filter((item) => wanted.has(item.model));
      if (!whitelistOnly && !items.length) {
        items = await adminGroupModelProtocols(groupId, models[0]);
      }
      if (previewRun.current !== run) return;
      const targets = items.flatMap((item) => item.targets ?? []);
      if (!targets.length) {
        onNotify('没有匹配该模型的可验证渠道', 'info');
        return;
      }
      setConfirmation({
        action, groupId, whitelistOnly, items,
        channels: new Set(targets.map((target) => target.account_id)).size,
        targets: new Set(targets.map(probeKey)).size,
      });
    } catch (error) {
      if (previewRun.current === run) onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      if (previewRun.current === run) setPreviewing(false);
    }
  }

  async function verifyGroupModels({ groupId, items, whitelistOnly }: VerificationPlan) {
    const seen = new Map<string, GroupModelCheck[] | string>();
    let passed = 0;
    try {
      for (const [index, planned] of items.entries()) {
        const { model } = planned;
        const targets = planned.targets.filter((target) => !seen.has(probeKey(target)));
        setVerification({ groupId, model, done: index, total: items.length });
        const key = groupId + ':' + model;
        try {
          // Aliases of the same upstream model reuse the results already saved by the server.
          const result = targets.length
            ? await adminVerifyGroupModel(groupId, model, whitelistOnly, targets)
            : null;
          const item = result?.item ?? (await adminGroupModelProtocols(groupId, model))[0];
          if (!item) throw new Error('该模型已移出分组');
          const checks = (result?.checks ?? item.checks).map((check) => {
            const target = planned.targets.find((candidate) => candidate.account_id === check.account_id
              && candidate.protocol === check.protocol.upstream_protocol);
            const previous = target && seen.get(probeKey(target));
            if (typeof previous === 'string') {
              return { ...check, protocol: { ...check.protocol, probe: 'inconclusive' as const }, error: previous };
            }
            return previous?.find((row) => row.protocol.protocol === check.protocol.protocol) ?? check;
          });
          for (const target of targets) {
            seen.set(probeKey(target), checks.filter((row) => row.account_id === target.account_id
              && row.protocol.upstream_protocol === target.protocol));
          }
          if (checks.length && checks.every((check) => check.protocol.probe === 'supported')) passed += 1;
          setVerifiedModels((current) => ({ ...current, [key]: { checks } }));
          setGroupModelMatrix((current) => current?.groupId !== groupId ? current : {
            groupId,
            items: [...current.items.filter((candidate) => candidate.model !== model), item]
              .sort((a, b) => a.model.localeCompare(b.model)),
          });
        } catch (error) {
          const detail = normalizeErrorMessage((error as Error).message);
          for (const target of targets) seen.set(probeKey(target), detail);
          setVerifiedModels((current) => ({ ...current, [key]: { error: detail } }));
          if (items.length === 1) {
            onNotify(detail, 'error');
            return;
          }
        }
      }
      onNotify('协议验证完成，' + passed + '/' + items.length + ' 个模型全部通过', passed === items.length ? 'success' : 'info');
    } finally {
      setVerification(null);
    }
  }

  function openCreateModal() {
    setEditingGroupId(null);
    setGName('');
    setGDesc('');
    setGCat('openai');
    setGCustomCat('');
    setGMul('1.000');
    setGVisibility('public');
    setGMinMarginPct('0');
    setGSearchPriceCny('');
    setGFetchPriceCny('');
    setGEnabled(true);
    setGSysPromptEnabled(false);
    setGSysPrompt('');
    setGAllModels(true);
    setGSelectedModels([]);
    setModelSearch('');
    setCustomModelDraft('');
    setShowMapping(false);
    setGMappingRows([]);
    setGEndpointRows([]);
    setGFallbackGroupId('');
    setGWebToolChannels({});
    setGDeepSeekChat({ enabled: false, reference_fingerprints: {} });
    setGModelRoutingRows([]);
    setModalOpen(true);
  }

  function openEditModal(grp: GroupConfig) {
    setEditingGroupId(grp.id);
    setGName(grp.name);
    setGDesc(grp.description ?? '');
    if (typeof grp.category === 'string') {
      setGCat(resolvePlatformKey(grp.category));
      setGCustomCat('');
    } else {
      const resolved = resolvePlatformKey(grp.category.custom);
      setGCat(resolved);
      setGCustomCat(resolved === 'custom' ? grp.category.custom || '' : '');
    }
    setGMul((grp.rate_multiplier_bps / 10000).toFixed(3));
    setGVisibility(grp.visibility === 'exclusive' ? 'exclusive' : 'public');
    setGMinMarginPct(((grp.min_profit_margin_bps ?? 0) / 100).toString());
    setGSearchPriceCny(
      grp.web_search_price_per_call_nano !== undefined && grp.web_search_price_per_call_nano !== null
        ? String(Number((grp.web_search_price_per_call_nano / 1_000_000_000).toFixed(4)))
        : '',
    );
    setGFetchPriceCny(grp.web_fetch_price_per_call_nano == null ? '' : String(grp.web_fetch_price_per_call_nano / 1_000_000_000));
    setGEnabled(grp.enabled ?? true);
    setGSysPromptEnabled(grp.system_prompt_enabled ?? false);
    setGSysPrompt(grp.system_prompt ?? '');
    const mods = grp.supported_models || ['*'];
    const isWildcard = (!grp.restrict_models && mods.length === 0) || mods.includes('*');
    setGAllModels(isWildcard);
    setGSelectedModels(isWildcard ? [] : mods);
    setModelSearch('');
    setCustomModelDraft('');
    const rows = Object.entries(grp.model_mapping ?? {}).map(([from, to]) => ({ from, to }));
    setGMappingRows(rows);
    setShowMapping(rows.length > 0);
    setGEndpointRows(
      Object.entries(grp.model_endpoints ?? {}).map(([model, endpoints]) => ({
        model,
        endpoints: endpoints ?? [],
      })),
    );
    setGFallbackGroupId(grp.fallback_group_id ?? '');
    setGWebToolChannels(grp.web_tool_channels ?? {});
    setGDeepSeekChat(grp.deepseek_chat_compatibility ?? { enabled: false, reference_fingerprints: {} });
    setGModelRoutingRows(
      Object.entries(grp.model_routing ?? {}).map(([model, ids]) => ({
        id: model,
        model,
        accountIds: [...new Set(ids ?? [])],
      })),
    );
    setModalOpen(true);
  }

  function toggleWhitelistModel(modelId: string) {
    setGSelectedModels((prev) =>
      prev.includes(modelId) ? prev.filter((x) => x !== modelId) : [...prev, modelId],
    );
  }

  function addCustomWhitelistModel() {
    const clean = customModelDraft.trim();
    if (!clean) return;
    if (!gSelectedModels.includes(clean)) {
      setGSelectedModels((prev) => [...prev, clean]);
    }
    setCustomModelDraft('');
  }

  function generateGroupSlug(name: string, plat: PlatformKey): string {
    const existingSlugs = new Set(groups.map((g) => g.slug.toLowerCase()));
    const asciiBase = name
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, '-')
      .replace(/^-+|-+$/g, '');
    let candidate = asciiBase || (plat === 'custom' ? 'group' : plat);
    if (!existingSlugs.has(candidate)) return candidate;
    let idx = 2;
    while (existingSlugs.has(`${candidate}-${idx}`) && idx < 99) {
      idx += 1;
    }
    if (!existingSlugs.has(`${candidate}-${idx}`)) return `${candidate}-${idx}`;
    return `${candidate}-${Date.now().toString(36).slice(-5)}`;
  }

  async function handleSaveGroup() {
    if (!gName.trim()) {
      onNotify('请填写分组名称', 'error');
      return;
    }
    const existingGrp = editingGroupId ? groups.find((g) => g.id === editingGroupId) : undefined;
    const resolvedSlug = existingGrp?.slug || generateGroupSlug(gName.trim(), gCat);
    const mulNum = Number(gMul);
    if (!Number.isFinite(mulNum) || mulNum < 0) {
      onNotify('费率倍数必须为大于或等于 0 的数值（0 表示免费）', 'error');
      return;
    }
    const toGroupCategory = (p: PlatformKey): GroupCategory => {
      switch (p) {
        case 'openai':
          return 'open_ai';
        case 'anthropic':
          return 'claude';
        case 'gemini':
          return 'gemini';
        case 'deepseek':
          return 'deep_seek';
        case 'custom':
          return { custom: gCustomCat.trim() || 'custom' };
        default:
          return { custom: p };
      }
    };
    const category = toGroupCategory(gCat);

    const supportedModels = gAllModels ? ['*'] : gSelectedModels;

    const modelMapping: Record<string, string> = {};
    for (const row of gMappingRows) {
      const from = row.from.trim();
      const to = row.to.trim();
      if (from && to) modelMapping[from] = to;
    }
    if (!gAllModels && supportedModels.length === 0 && Object.keys(modelMapping).length === 0) {
      onNotify('请选择白名单模型，或至少添加一条分组模型映射', 'error');
      return;
    }

    const searchPriceNano = gSearchPriceCny.trim() ? Math.round(Number(gSearchPriceCny) * 1_000_000_000) : null;
    if (searchPriceNano !== null && (!Number.isSafeInteger(searchPriceNano) || searchPriceNano < 0)) {
      onNotify('请输入有效的联网搜索费，免费请填 0', 'error');
      return;
    }
    const fetchPriceNano = gFetchPriceCny.trim() ? Math.round(Number(gFetchPriceCny) * 1_000_000_000) : null;
    if (fetchPriceNano !== null && (!Number.isSafeInteger(fetchPriceNano) || fetchPriceNano < 0)) {
      onNotify('请输入有效的网页读取费，免费请填 0', 'error');
      return;
    }
    try {
      await upsertGroup({
        id: editingGroupId ?? undefined,
        slug: resolvedSlug,
        name: gName.trim(),
        description: gDesc.trim(),
        category,
        rate_multiplier_bps: Math.round(mulNum * 10000),
        supported_models: supportedModels,
        restrict_models: !gAllModels,
        fallback_protocols: existingGrp?.fallback_protocols ?? [
          'open_ai_chat',
          'open_ai_responses',
          'anthropic_messages',
          'gemini_gen_ai',
          'open_ai_image',
          'gemini_image',
        ],
        failback_intervals_secs: existingGrp?.failback_policy.intervals_secs,
        visibility: gVisibility,
        min_profit_margin_bps: Math.max(0, Math.round((Number(gMinMarginPct) || 0) * 100)),
        web_search_price_per_call_nano: searchPriceNano,
        web_fetch_price_per_call_nano: fetchPriceNano,
        web_tool_channels: gWebToolChannels,
        deepseek_chat_compatibility: gDeepSeekChat,
        model_mapping: modelMapping,
        model_endpoints: Object.fromEntries(
          gEndpointRows
            .map((row) => [row.model.trim(), row.endpoints] as const)
            .filter(([model, kinds]) => Boolean(model) && kinds.length > 0),
        ),
        system_prompt_enabled: gSysPromptEnabled,
        system_prompt: gSysPrompt,
        enabled: gEnabled,
        fallback_group_id: gFallbackGroupId || null,
        model_routing: Object.fromEntries(
          gModelRoutingRows
            .map(({ model, accountIds }) => [model.trim(), accountIds] as const)
            .filter(([model, accountIds]) => model && accountIds.length > 0),
        ),
      });
      setModalOpen(false);
      onNotify(editingGroupId ? '分组配置已更新' : '新分组已创建', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleToggleEnabled(grp: GroupConfig) {
    try {
      await upsertGroup({
        ...grp,
        enabled: !(grp.enabled ?? true),
      });
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleDropReorder(targetId: string) {
    const sourceId = dragGroupId;
    setDragGroupId(null);
    setDragOverGroupId(null);
    if (!sourceId || sourceId === targetId || reordering) return;
    const ids = sortedGroups.map((g) => g.id);
    const fromIdx = ids.indexOf(sourceId);
    const toIdx = ids.indexOf(targetId);
    if (fromIdx < 0 || toIdx < 0) return;
    const [moved] = ids.splice(fromIdx, 1);
    ids.splice(toIdx, 0, moved);
    setReordering(true);
    try {
      await reorderGroups(ids);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setReordering(false);
    }
  }

  function performDeleteGroup(target: GroupConfig) {
    scheduleDeletion({
      keys: [`group:${target.id}`], label: `分组「${target.name}」`,
      remove: () => deleteGroup(target.id), refresh: onRefresh, notify: onNotify,
    });
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            分组管理
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            管理对外路由分组；可拖拽左侧手柄调整展示顺序
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => onNavigate('/console/channels')}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <Server className="h-3.5 w-3.5" />
            <span>前往渠道管理</span>
          </button>
          <button
            type="button"
            onClick={openCreateModal}
            className="btn-primary inline-flex h-9 items-center px-4 text-xs leading-none"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>新建分组</span>
          </button>
        </div>
      </div>

      <div className="surface-card overflow-hidden rounded-2xl">
        {/* Desktop Draggable Table */}
        <div className="hidden overflow-x-auto md:block">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-400 dark:border-white/8 dark:bg-[#141417]">
              <tr>
                <th className="w-10 px-3 py-3 text-center font-medium">排序</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">分组名称 / 平台 / 描述</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">费率 / 毛利红线</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">可见性 / 渠道</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">可用模型与最终价格</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">启停</th>
                <th className="whitespace-nowrap px-4 py-3 text-right font-medium">操作</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
              {pagedGroups.map((grp) => {
                const boundCount = accounts.filter(
                  (a) => a.account.group_id === grp.id || (a.account.group_ids ?? []).includes(grp.id),
                ).length;
                const isEnabled = grp.enabled ?? true;
                const isFree = grp.rate_multiplier_bps === 0;
                const platKey = resolvePlatformKey(grp.category);
                const availModels = computeGroupAvailableModels(grp);
                const pricedAvailCount = availModels.filter((m) => Boolean(findRuleForModel(m, grp))).length;
                const isDragging = dragGroupId === grp.id;
                const isDropTarget = dragOverGroupId === grp.id && dragGroupId !== grp.id;

                return (
                  <tr
                    key={grp.id}
                    draggable
                    onDragStart={() => setDragGroupId(grp.id)}
                    onDragOver={(e) => {
                      e.preventDefault();
                      if (dragOverGroupId !== grp.id) setDragOverGroupId(grp.id);
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      void handleDropReorder(grp.id);
                    }}
                    onDragEnd={() => {
                      setDragGroupId(null);
                      setDragOverGroupId(null);
                    }}
                    className={`transition-colors hover:bg-neutral-50/80 dark:hover:bg-white/[0.025] ${
                      !isEnabled ? 'opacity-65' : ''
                    } ${isDragging ? 'opacity-45' : ''} ${
                      isDropTarget ? 'bg-emerald-500/8 ring-1 ring-inset ring-emerald-500/45' : ''
                    }`}
                  >
                    <td className="px-3 py-3 text-center align-middle">
                      <Tooltip content="按住拖动调整分组排序">
                        <span className="inline-flex h-7 w-7 cursor-grab items-center justify-center rounded-lg text-neutral-400 hover:bg-neutral-100 hover:text-neutral-700 active:cursor-grabbing dark:hover:bg-white/8 dark:hover:text-neutral-200">
                          <GripVertical className="h-4 w-4" />
                        </span>
                      </Tooltip>
                    </td>
                    <td className="max-w-[340px] px-3 py-3 align-middle">
                      <div className="flex items-center gap-2.5">
                        <PlatformIcon platform={grp.category} size={15} withBadge />
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <Tooltip content="点击前往渠道管理查看该分组下所有渠道">
                              <button
                                type="button"
                                onClick={() =>
                                  onOpenGroupChannels
                                    ? onOpenGroupChannels(grp.id)
                                    : onNavigate('/console/channels')
                                }
                                className="truncate text-left text-sm font-semibold text-neutral-900 transition hover:text-emerald-600 hover:underline dark:text-neutral-50 dark:hover:text-emerald-400"
                              >
                                {grp.name}
                              </button>
                            </Tooltip>
                            <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-300">
                              {platformDisplayName(platKey)}
                            </span>
                            {grp.system_prompt_enabled && (
                              <span className="inline-flex items-center gap-0.5 rounded bg-indigo-500/12 px-1.5 py-0.5 text-[10px] font-medium text-indigo-600 dark:text-indigo-400">
                                <Sparkles className="h-2.5 w-2.5" />
                                提示词
                              </span>
                            )}
                          </div>
                          {grp.description && (
                            <p className="mt-0.5 truncate text-[11px] text-neutral-400">
                              {grp.description}
                            </p>
                          )}
                        </div>
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-3 py-3 align-middle">
                      <span
                        className={`font-mono-num rounded-md px-2 py-0.5 font-semibold ${
                          isFree
                            ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                            : 'bg-neutral-900/6 text-neutral-700 dark:bg-white/10 dark:text-neutral-200'
                        }`}
                      >
                        {formatMultiplier(grp.rate_multiplier_bps)}
                      </span>
                      {(grp.min_profit_margin_bps ?? 0) > 0 && (
                        <div className="mt-1 text-[10px] text-sky-600 dark:text-sky-400">
                          利润红线 {((grp.min_profit_margin_bps ?? 0) / 100).toFixed(0)}%
                        </div>
                      )}
                    </td>
                    <td className="whitespace-nowrap px-3 py-3 align-middle">
                      <div className="flex items-center gap-1.5">
                        <span
                          className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                            grp.visibility === 'exclusive'
                              ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                              : 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                          }`}
                        >
                          {grp.visibility === 'exclusive' ? '专属' : '公开'}
                        </span>
                        <button
                          type="button"
                          onClick={() =>
                            onOpenGroupChannels
                              ? onOpenGroupChannels(grp.id)
                              : onNavigate('/console/channels')
                          }
                          className="font-mono-num text-[11px] text-neutral-500 underline-offset-2 transition hover:text-emerald-600 hover:underline dark:text-neutral-400 dark:hover:text-emerald-400"
                        >
                          {boundCount} 渠道
                        </button>
                      </div>
                    </td>
                    <td className="max-w-[240px] px-3 py-3 align-middle">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-mono-num rounded-md border border-neutral-200/80 px-2 py-0.5 text-[10px] text-neutral-600 dark:border-white/10 dark:text-neutral-300">
                          {`可用 ${availModels.length}`}
                          {availModels.length > 0 ? ` · 已定价 ${pricedAvailCount}` : ''}
                        </span>
                        <button
                          type="button"
                          onClick={() => {
                            setGroupModelSearch('');
                            setManualTestModel('');
                            setGroupModelMatrix(null);
                            setPriceModalGroup(grp);
                          }}
                          className="rounded-md bg-emerald-500/12 px-2 py-0.5 text-[10px] font-medium text-emerald-600 transition hover:bg-emerald-500/20 dark:text-emerald-400"
                        >
                          查看模型终价
                        </button>
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-3 py-3 align-middle">
                      <Switch
                        size="sm"
                        checked={isEnabled}
                        onChange={() => handleToggleEnabled(grp)}
                      />
                    </td>
                    <td className="whitespace-nowrap px-4 py-3 text-right align-middle">
                      <div className="inline-flex items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => openEditModal(grp)}
                          className="btn-secondary h-7 px-2.5 text-[11px]"
                        >
                          <Pencil className="h-3 w-3" />
                          编辑
                        </button>
                        <Tooltip content={pendingDeleteGroupId === grp.id ? '再次点击确认删除' : '删除分组'}>
                          <button
                            type="button"
                            onClick={() => {
                              if (pendingDeleteGroupId === grp.id) {
                                setPendingDeleteGroupId(null);
                                void performDeleteGroup(grp);
                              } else {
                                setPendingDeleteGroupId(grp.id);
                              }
                            }}
                            className={`inline-flex h-7 items-center justify-center rounded-lg transition ${
                              pendingDeleteGroupId === grp.id
                                ? 'gap-1 bg-rose-600 px-2 text-[11px] font-medium text-white hover:bg-rose-700'
                                : 'w-7 text-rose-500 hover:bg-rose-500/10'
                            }`}
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                            {pendingDeleteGroupId === grp.id && <span>确认删除</span>}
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

        {/* Mobile Draggable Compact List */}
        <div className="divide-y divide-neutral-200/70 md:hidden dark:divide-white/8">
          {pagedGroups.map((grp) => {
            const boundCount = accounts.filter(
              (a) => a.account.group_id === grp.id || (a.account.group_ids ?? []).includes(grp.id),
            ).length;
            const isEnabled = grp.enabled ?? true;
            const platKey = resolvePlatformKey(grp.category);
            return (
              <div
                key={grp.id}
                draggable
                onDragStart={() => setDragGroupId(grp.id)}
                onDragOver={(e) => {
                  e.preventDefault();
                  if (dragOverGroupId !== grp.id) setDragOverGroupId(grp.id);
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  void handleDropReorder(grp.id);
                }}
                onDragEnd={() => {
                  setDragGroupId(null);
                  setDragOverGroupId(null);
                }}
                className={`space-y-2.5 p-3.5 text-xs ${!isEnabled ? 'opacity-65' : ''}`}
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2">
                    <GripVertical className="h-4 w-4 shrink-0 text-neutral-400" />
                    <PlatformIcon platform={grp.category} withBadge />
                    <div className="min-w-0">
                      <button
                        type="button"
                        onClick={() =>
                          onOpenGroupChannels
                            ? onOpenGroupChannels(grp.id)
                            : onNavigate('/console/channels')
                        }
                        className="truncate text-left font-semibold text-neutral-900 transition hover:text-emerald-600 hover:underline dark:text-neutral-50 dark:hover:text-emerald-400"
                      >
                        {grp.name}
                      </button>
                      <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[10px] text-neutral-400">
                        <span>{platformDisplayName(platKey)}</span>
                        <span>·</span>
                        <span>费率 {formatMultiplier(grp.rate_multiplier_bps)}</span>
                        <span>·</span>
                        <button
                          type="button"
                          onClick={() =>
                            onOpenGroupChannels
                              ? onOpenGroupChannels(grp.id)
                              : onNavigate('/console/channels')
                          }
                          className="hover:text-emerald-600 hover:underline dark:hover:text-emerald-400"
                        >
                          {boundCount} 渠道
                        </button>
                      </div>
                    </div>
                  </div>
                  <Switch size="sm" checked={isEnabled} onChange={() => handleToggleEnabled(grp)} />
                </div>
                <div className="flex items-center justify-between gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setGroupModelSearch('');
                      setManualTestModel('');
                      setGroupModelMatrix(null);
                      setPriceModalGroup(grp);
                    }}
                    className="rounded-md bg-emerald-500/12 px-2.5 py-1 text-[11px] font-medium text-emerald-600 transition hover:bg-emerald-500/20 dark:text-emerald-400"
                  >
                    可用 {computeGroupAvailableModels(grp).length} 模型 · 查看终价
                  </button>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => openEditModal(grp)}
                      className="btn-secondary h-7 px-2.5 text-[11px]"
                    >
                      <Pencil className="h-3 w-3" />
                      编辑
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        if (pendingDeleteGroupId === grp.id) {
                          setPendingDeleteGroupId(null);
                          void performDeleteGroup(grp);
                        } else {
                          setPendingDeleteGroupId(grp.id);
                        }
                      }}
                      className={`inline-flex h-7 items-center justify-center rounded-lg transition ${
                        pendingDeleteGroupId === grp.id
                          ? 'gap-1 bg-rose-600 px-2 text-[11px] font-medium text-white'
                          : 'w-7 text-rose-500 hover:bg-rose-500/10'
                      }`}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      {pendingDeleteGroupId === grp.id && <span>确认删除</span>}
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
        {sortedGroups.length > 0 && (
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={sortedGroups.length}
            unitLabel="个分组"
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => {
              setPageSize(n);
              setPage(1);
            }}
          />
        )}
      </div>

      {/* Create / Edit Group Dialog */}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingGroupId ? '编辑路由分组' : '新建路由分组'}
        description="设置平台图标、分组描述、精确到千分位的费率倍数（0 表示免费）与模型白名单"
        maxWidthClass="max-w-2xl"
      >
        <form
          autoComplete="off"
          onSubmit={(e) => {
            e.preventDefault();
            handleSaveGroup();
          }}
          className="space-y-4 text-xs"
        >
          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">分组名称</label>
            <FormInput
              value={gName}
              onChange={(e) => setGName(e.target.value)}
              placeholder="例如：Claude 专线分组 / 生图高速组"
              className="input-field h-9 text-xs"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
              分组描述
            </label>
            <FormInput
              value={gDesc}
              onChange={(e) => setGDesc(e.target.value)}
              placeholder="例如：官方高并发专线，支持 Prompt Cache 与思考链完整透传"
              className="input-field h-9 text-xs"
            />
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">平台与图标</label>
              <div className="flex items-center gap-2">
                <PlatformIcon platform={gCat === 'custom' ? gCustomCat || 'custom' : gCat} withBadge />
                <div className="flex-1">
                  <Select
                    value={gCat}
                    onChange={(v) => setGCat(v as PlatformKey)}
                    options={PLATFORM_CATALOG.map((p) => ({
                      value: p.id,
                      label: p.label,
                      icon: <PlatformIcon platform={p.id} size={15} />,
                    }))}
                  />
                </div>
              </div>
              {gCat === 'custom' && (
                <FormInput
                  value={gCustomCat}
                  onChange={(e) => setGCustomCat(e.target.value)}
                  placeholder="输入自定义平台名称"
                  className="input-field mt-2 h-8 text-xs"
                />
              )}
            </div>

            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                费率倍数（支持三位小数，0 = 免费）
              </label>
              <FormInput
                type="number"
                step="0.001"
                min="0"
                value={gMul}
                onChange={(e) => setGMul(e.target.value)}
                placeholder="1.000"
                className="input-field font-mono-num h-9 text-xs"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">最低毛利率护栏 (%)</label>
              <FormInput
                type="number"
                step="1"
                min="0"
                max="99"
                value={gMinMarginPct}
                onChange={(e) => setGMinMarginPct(e.target.value)}
                placeholder="0"
                className="input-field font-mono-num h-9 text-xs"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                联网搜索费（元/次）
              </label>
              <FormInput
                type="number"
                step="0.000000001"
                min="0"
                value={gSearchPriceCny}
                onChange={(e) => setGSearchPriceCny(e.target.value)}
                placeholder="留空默认 0.01"
                className="input-field font-mono-num h-9 text-xs"
              />
              <p className="mt-1 text-[11px] text-neutral-500">独立 Search 按有效调用收取最终单价，不乘分组或用户倍率。</p>
            </div>
            <div>
              <label htmlFor="group-fetch-price" className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                网页读取费（元/次）
              </label>
              <FormInput
                id="group-fetch-price"
                type="number"
                step="0.000000001"
                min="0"
                value={gFetchPriceCny}
                onChange={(e) => setGFetchPriceCny(e.target.value)}
                placeholder="留空沿用联网搜索费"
                className="input-field font-mono-num h-9 text-xs"
              />
              <p className="mt-1 text-[11px] text-neutral-500">独立 Fetch 按有效调用收取最终单价，填 0 免费。</p>
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-neutral-200/80 p-3 dark:border-white/10">
            <div className="flex items-center gap-3">
              <span className="text-[11px] font-medium text-neutral-500">分组可见性</span>
              <SegmentedControl
                layoutId="group-vis-toggle"
                size="sm"
                value={gVisibility}
                onChange={(v) => setGVisibility(v as 'public' | 'exclusive')}
                options={[
                  { value: 'public', label: '公开分组' },
                  { value: 'exclusive', label: '专属授权分组' },
                ]}
              />
            </div>
            <div className="flex items-center gap-2.5">
              <span className="text-[11px] font-medium text-neutral-500">分组状态</span>
              <Switch
                size="sm"
                checked={gEnabled}
                onChange={setGEnabled}
                label={gEnabled ? '已启用' : '已关闭'}
              />
            </div>
          </div>

          {/* System Prompt */}
          <div className="surface-subtle space-y-2.5 rounded-xl p-3.5">
            <div className="flex items-center justify-between">
              <div>
                <div className="font-semibold text-neutral-800 dark:text-neutral-100">分组系统提示词 (System Prompt)</div>
                <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                  自动追加到调用方的系统提示之后。Responses 续接已保存的对话时会跳过本次追加。
                </div>
              </div>
              <Switch size="sm" checked={gSysPromptEnabled} onChange={setGSysPromptEnabled} />
            </div>
            {gSysPromptEnabled && (
              <FormTextarea
                rows={3}
                value={gSysPrompt}
                onChange={(e) => setGSysPrompt(e.target.value)}
                placeholder="填写需要在上游请求中自动注入的 System Prompt..."
                className="input-field text-xs leading-relaxed"
              />
            )}
          </div>

          <div className="surface-subtle space-y-2.5 rounded-xl p-3.5">
            <div>
              <div className="font-semibold text-neutral-800 dark:text-neutral-100">联网工具渠道</div>
              <p className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
                选择支持兼容接口的平台渠道，可以跨分组复用。独立工具调用按本分组的搜索费和网页读取费结算。
              </p>
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              {([['search', 'Search 渠道'], ['fetch', 'Fetch 渠道']] as const).map(([tool, label]) => {
                const chosen = gWebToolChannels[tool] ?? '';
                const options = webToolChannelOptions.some(({ value }) => value === chosen)
                  ? webToolChannelOptions
                  : [...webToolChannelOptions, { value: chosen, label: '所选渠道已不可用' }];
                return (
                  <div key={tool}>
                    <div className="mb-1 text-[11px] font-medium text-neutral-500">{label}</div>
                    <Select
                      ariaLabel={label}
                      value={chosen}
                      options={options}
                      searchable
                      onChange={(value) => setGWebToolChannels((current) => ({
                        ...current, [tool]: value || undefined,
                        responses: tool === 'search' && !value ? false : current.responses,
                      }))}
                    />
                  </div>
                );
              })}
            </div>
            <div className="flex items-center justify-between gap-3 border-t border-neutral-200/80 pt-2.5 dark:border-white/10">
              <div>
                <div className="text-xs font-medium">Responses 网关联网搜索</div>
                <p className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
                  接管 Responses 的 web_search，按本分组单价结算，和模型费合并到一条使用记录。
                </p>
              </div>
              <Switch size="sm" checked={Boolean(gWebToolChannels.responses)} disabled={!gWebToolChannels.search}
                label={gWebToolChannels.responses ? '已开启' : '已关闭'}
                onChange={(responses) => setGWebToolChannels((current) => ({ ...current, responses }))} />
            </div>
          </div>

          {modalOpen && (
            <DeepSeekChatCompatibilityFields
              key={editingGroupId ?? 'new-group'}
              value={gDeepSeekChat}
              onChange={setGDeepSeekChat}
              accounts={accounts}
              preferredAccount={gWebToolChannels.search}
              onNotify={onNotify}
            />
          )}

          {/* Group fallback and model routing */}
          <div className="surface-subtle space-y-3 rounded-xl p-3.5">
            <div>
              <div className="font-semibold text-neutral-800 dark:text-neutral-100">
                分组回退与模型路由
              </div>
              <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                按模型 ID 或通配符（如 gpt-5*）指定优先渠道
              </div>
            </div>
            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500">备用回退分组</label>
              <Select
                value={gFallbackGroupId}
                onChange={setGFallbackGroupId}
                options={[
                  { value: '', label: '不配置回退分组' },
                  ...groups
                    .filter((g) => g.id !== editingGroupId)
                    .map((g) => ({ value: g.id, label: `${g.name} (${g.slug})` })),
                ]}
              />
            </div>
            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium text-neutral-500">
                  模型路由规则
                </span>
                <button
                  type="button"
                  disabled={routingAccountOptions.length === 0}
                  onClick={() => {
                    const rule = { id: crypto.randomUUID(), model: '', accountIds: [] };
                    setGModelRoutingRows((prev) => [...prev, rule]);
                  }}
                  className="btn-secondary h-7 px-2 text-[11px] disabled:opacity-50"
                >
                  <Plus className="h-3 w-3" />
                  添加规则
                </button>
              </div>
              {gModelRoutingRows.length === 0 && routingAccountOptions.length === 0 && (
                <p className="text-[11px] text-neutral-500 dark:text-neutral-400">
                  {editingGroupId ? '请先为该分组绑定渠道' : '创建分组并绑定渠道后即可添加规则'}
                </p>
              )}
              {gModelRoutingRows.map((row) => {
                const unavailableCount = row.accountIds.filter((id) => !routingAccountIds.has(id)).length;
                return (
                  <div key={row.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-1.5 sm:grid-cols-[minmax(0,5fr)_minmax(0,6fr)_auto]">
                    <FormInput
                      value={row.model}
                      onChange={(e) =>
                        setGModelRoutingRows((prev) =>
                          prev.map((item) => (item.id === row.id ? { ...item, model: e.target.value } : item)),
                        )
                      }
                      aria-label="模型 ID 或通配符"
                      placeholder="claude-sonnet*"
                      className="input-field col-span-2 h-8 min-w-0 font-mono text-xs sm:col-span-1"
                    />
                    <div className="min-w-0 space-y-1">
                      <Select
                        multiple
                        searchable
                        size="xs"
                        ariaLabel="优先渠道"
                        value={row.accountIds}
                        options={routingAccountOptions}
                        onChange={(accountIds) =>
                          setGModelRoutingRows((prev) =>
                            prev.map((item) => item.id === row.id ? { ...item, accountIds } : item),
                          )
                        }
                        placeholder="选择渠道"
                        searchPlaceholder="搜索渠道名称或备注"
                        emptyText={routingAccountOptions.length === 0 ? '该分组暂无绑定渠道' : '没有匹配的渠道'}
                      />
                      {unavailableCount > 0 && (
                        <button
                          type="button"
                          className="text-left text-[11px] text-neutral-500 hover:underline dark:text-neutral-400"
                          onClick={() => setGModelRoutingRows((prev) => prev.map((item) => item.id === row.id
                            ? { ...item, accountIds: item.accountIds.filter((id) => routingAccountIds.has(id)) }
                            : item))}
                        >
                          移除 {unavailableCount} 个未绑定渠道
                        </button>
                      )}
                    </div>
                    <button
                      type="button"
                      aria-label="删除模型路由规则"
                      onClick={() => setGModelRoutingRows((prev) => prev.filter((item) => item.id !== row.id))}
                      className="btn-secondary h-8 px-2 text-rose-500"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          </div>

          {/* Model Whitelist Selector */}
          <div className="surface-subtle space-y-3 rounded-xl p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="font-semibold text-neutral-800 dark:text-neutral-100">模型白名单</div>
                <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                  选择额外开放的模型。分组映射中的请求别名自动开放。
                </div>
              </div>
              <SegmentedControl
                layoutId="group-model-scope"
                size="sm"
                value={gAllModels ? 'all' : 'custom'}
                onChange={(v) => setGAllModels(v === 'all')}
                options={[
                  { value: 'all', label: '全部模型 (*)' },
                  { value: 'custom', label: `指定白名单 (${gSelectedModels.length})` },
                ]}
              />
            </div>

            {!gAllModels && (
              <div className="space-y-2.5">
                <div className="flex flex-wrap gap-2">
                  <div className="relative flex-1">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                    <FormInput
                      value={modelSearch}
                      onChange={(e) => setModelSearch(e.target.value)}
                      placeholder="筛选模型目录..."
                      className="input-field h-8 pl-8 text-xs"
                    />
                  </div>
                  <div className="flex items-center gap-1.5">
                    <FormInput
                      value={customModelDraft}
                      onChange={(e) => setCustomModelDraft(e.target.value)}
                      placeholder="补充其他模型 ID"
                      className="input-field h-8 w-40 font-mono text-xs"
                    />
                    <button
                      type="button"
                      onClick={addCustomWhitelistModel}
                      className="btn-secondary h-8 px-2.5 text-[11px]"
                    >
                      追加
                    </button>
                  </div>
                </div>

                <div className="flex max-h-40 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-neutral-200/70 bg-white/60 p-2.5 dark:border-white/8 dark:bg-black/20">
                  {filteredCatalogModels.map((modelId) => {
                    const active = gSelectedModels.includes(modelId);
                    return (
                      <button
                        key={modelId}
                        type="button"
                        onClick={() => toggleWhitelistModel(modelId)}
                        className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-mono text-[11px] transition ${
                          active
                            ? 'border-emerald-500/60 bg-emerald-500/12 font-semibold text-emerald-700 dark:text-emerald-300'
                            : 'border-neutral-200/80 text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:text-neutral-300'
                        }`}
                      >
                        <ModelIcon model={modelId} size={13} />
                        {active && <Check className="h-3 w-3" />}
                        {modelId}
                      </button>
                    );
                  })}
                  {filteredCatalogModels.length === 0 && (
                    <span className="text-[11px] text-neutral-400">暂无匹配模型，请在右侧补充或前往模型定价新增</span>
                  )}
                </div>
              </div>
            )}
          </div>

          {/* Optional Collapsible Group Model Mapping */}
          <div className="surface-subtle space-y-2.5 rounded-xl p-3.5">
            <div className="flex items-center justify-between gap-2">
              <button
                type="button"
                onClick={() => setShowMapping((v) => !v)}
                className="inline-flex items-center gap-1 text-[11px] font-medium text-neutral-600 hover:text-neutral-900 dark:text-neutral-300 dark:hover:text-white"
              >
                {showMapping ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
                分组模型映射
              </button>
              {showMapping && (
                <button
                  type="button"
                  onClick={() => setGMappingRows((prev) => [...prev, { from: '', to: upstreamModelPool[0] || '' }])}
                  className="btn-secondary h-7 px-2.5 text-[11px]"
                >
                  <Plus className="h-3 w-3" />
                  添加映射
                </button>
              )}
            </div>
            {showMapping && (
              <div className="space-y-2">
                {gMappingRows.length === 0 ? (
                  <div className="text-[11px] text-neutral-400">
                    在这里设置渠道共用的模型别名。上游模型 ID 有差异时，可在对应渠道继续映射。
                  </div>
                ) : (
                  gMappingRows.map((row, rIdx) => {
                    const options = Array.from(
                      new Set([...upstreamModelPool, row.to].filter(Boolean)),
                    ).map((m) => ({
                      value: m,
                      label: m,
                      icon: <ModelIcon model={m} size={14} />,
                    }));
                    return (
                      <div key={rIdx} className="grid grid-cols-1 gap-2 sm:grid-cols-[1fr_auto_1.2fr_auto] sm:items-center">
                        <FormInput
                          value={row.from}
                          onChange={(e) =>
                            setGMappingRows((prev) =>
                              prev.map((item, i) => (i === rIdx ? { ...item, from: e.target.value } : item)),
                            )
                          }
                          placeholder="请求模型名（如 deepseek-v4.1-flash）"
                          className="input-field h-8 font-mono text-xs"
                        />
                        <ArrowRight className="hidden h-3.5 w-3.5 text-neutral-400 sm:block" />
                        <div className="flex items-center gap-1.5">
                          {options.length > 0 ? (
                            <Select
                              size="xs"
                              searchable
                              menuMinWidth={340}
                              searchPlaceholder="搜索上游实际模型..."
                              value={row.to}
                              onChange={(v) =>
                                setGMappingRows((prev) =>
                                  prev.map((item, i) => (i === rIdx ? { ...item, to: v } : item)),
                                )
                              }
                              placeholder="选择上游模型"
                              options={options}
                            />
                          ) : (
                            <FormInput
                              value={row.to}
                              onChange={(e) =>
                                setGMappingRows((prev) =>
                                  prev.map((item, i) => (i === rIdx ? { ...item, to: e.target.value } : item)),
                                )
                              }
                              placeholder="上游实际模型 ID"
                              className="input-field h-8 font-mono text-xs"
                            />
                          )}
                        </div>
                        <Tooltip content="移除映射">
                          <button
                            type="button"
                            onClick={() => setGMappingRows((prev) => prev.filter((_, i) => i !== rIdx))}
                            className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-rose-500 hover:bg-rose-500/10"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </Tooltip>
                      </div>
                    );
                  })
                )}
              </div>
            )}
          </div>

          <div className="space-y-2 rounded-xl border border-neutral-200/70 p-3 dark:border-neutral-800">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-medium">模型端点</div>
                <div className="text-[11px] text-neutral-400">
                  声明模型只开放哪些调用端点（如 embeddings 专用）。未列出的模型按默认放行。
                </div>
              </div>
              <button
                type="button"
                onClick={() => setGEndpointRows((prev) => [...prev, { model: '', endpoints: ['chat'] }])}
                className="btn-secondary h-8 px-2.5 text-[11px]"
              >
                <Plus className="h-3 w-3" />
                添加端点规则
              </button>
            </div>
            {gEndpointRows.length === 0 ? (
              <div className="text-[11px] text-neutral-400">
                例如 <code className="font-mono">text-embedding-*</code> → Embeddings，表示该模型只能走 /v1/embeddings。
              </div>
            ) : (
              gEndpointRows.map((row, rIdx) => (
                <div
                  key={rIdx}
                  className="space-y-1.5 rounded-lg border border-neutral-200/60 p-2 dark:border-neutral-800"
                >
                  <div className="flex items-center gap-2">
                    <FormInput
                      value={row.model}
                      onChange={(e) =>
                        setGEndpointRows((prev) =>
                          prev.map((item, i) => (i === rIdx ? { ...item, model: e.target.value } : item)),
                        )
                      }
                      placeholder="模型或通配（如 text-embedding-*）"
                      className="input-field h-8 font-mono text-xs"
                    />
                    <Tooltip content="移除规则">
                      <button
                        type="button"
                        onClick={() => setGEndpointRows((prev) => prev.filter((_, i) => i !== rIdx))}
                        className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-rose-500 hover:bg-rose-500/10"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </Tooltip>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {ENDPOINT_KINDS.map((kind) => {
                      const active = row.endpoints.includes(kind.id);
                      return (
                        <button
                          key={kind.id}
                          type="button"
                          onClick={() =>
                            setGEndpointRows((prev) =>
                              prev.map((item, i) =>
                                i === rIdx
                                  ? {
                                      ...item,
                                      endpoints: active
                                        ? item.endpoints.filter((k) => k !== kind.id)
                                        : [...item.endpoints, kind.id],
                                    }
                                  : item,
                              ),
                            )
                          }
                          className={`h-7 rounded-md border px-2 text-[11px] transition ${
                            active
                              ? 'border-sky-500 bg-sky-500/10 text-sky-600 dark:text-sky-400'
                              : 'border-neutral-200 text-neutral-500 hover:border-neutral-300 dark:border-neutral-800 dark:text-neutral-400'
                          }`}
                        >
                          {kind.label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ))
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
            <button type="submit" className="btn-primary h-9 px-4 text-xs">
              保存分组
            </button>
          </div>
        </form>
      </Dialog>

      {/* Group Available Models & Final Price Dialog */}
      <Dialog
        open={Boolean(priceModalGroup)}
        onClose={() => { resetConfirmation(); setPriceModalGroup(null); }}
        title={
          priceModalGroup
            ? `分组可用模型与最终价格 · ${priceModalGroup.name}`
            : '分组模型终价'
        }
        description={
          priceModalGroup
            ? `当前分组倍率 ${formatMultiplier(priceModalGroup.rate_multiplier_bps)}；以下价格已按分组倍率实时折算最终计费单价。`
            : undefined
        }
        maxWidthClass="max-w-3xl"
      >
        {priceModalGroup && (() => {
          const mulRatio = priceModalGroup.rate_multiplier_bps / 10000;
          const groupId = priceModalGroup.id;
          const pending = confirmation?.groupId === groupId ? confirmation : null;
          const verifying = !!verification || previewing || priceModalGroup.enabled === false;
          const matrix = groupModelMatrix?.groupId === groupId ? groupModelMatrix : null;
          const items = matrix?.items ?? null;
          const allModels = items?.map((item) => item.model) ?? [];
          const itemsByModel = new Map(items?.map((item) => [item.model, item]));
          const batchModels = items?.filter((item) => item.batch_eligible)
            .map((item) => item.model) ?? [];
          const q = groupModelSearch.trim().toLowerCase();
          const filtered = q ? allModels.filter((m) => m.toLowerCase().includes(q)) : allModels;

          return (
            <div className="space-y-3.5 text-xs">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="relative min-w-[200px] flex-1">
                  <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                  <FormInput
                    value={groupModelSearch}
                    onChange={(e) => { resetConfirmation(); setGroupModelSearch(e.target.value); }}
                    placeholder={`搜索该分组下的 ${allModels.length} 个模型...`}
                    className="input-field h-9 pr-3 pl-8 text-xs"
                  />
                </div>
                <span className="font-mono-num rounded-lg border border-neutral-200/80 bg-neutral-50 px-2.5 py-1.5 text-[11px] text-neutral-600 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300">
                  分组倍率：{mulRatio}x
                </span>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2 border-y border-neutral-200/80 py-2.5 dark:border-white/10">
                <form className="flex min-w-0 flex-1 flex-wrap items-center gap-2" onSubmit={(event) => {
                  event.preventDefault();
                  if (manualTestModel.trim()) void confirmVerification('manual', [manualTestModel.trim()], false);
                }}>
                  <FormInput
                    value={manualTestModel}
                    onChange={(event) => { resetConfirmation(); setManualTestModel(event.target.value); }}
                    aria-label="手动验证的模型 ID"
                    placeholder="输入模型 ID"
                    className="input-field h-8 w-44 min-w-0 text-xs"
                  />
                  <button type="submit" disabled={verifying || !manualTestModel.trim()}
                    className="btn-secondary h-8 px-2.5 text-[11px] disabled:opacity-50">
                    {pending?.action === 'manual' ? '确认验证' : '验证指定模型'}
                  </button>
                </form>
                <button
                  type="button"
                  disabled={verifying || batchModels.length === 0}
                  onClick={() => void confirmVerification('batch', batchModels, true)}
                  className="btn-secondary h-8 px-2.5 text-[11px] disabled:opacity-50"
                >
                  {pending?.action === 'batch' ? '确认验证' : '验证白名单'}{batchModels.length > 0 && `（${batchModels.length}）`}
                </button>
              </div>
              {pending && (
                <p role="status" className="wrap-anywhere rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">
                  {pending.items.length === 1 ? pending.items[0].model : pending.items.length + ' 个模型'}
                  {' · '}{pending.channels} 个渠道 · 预计 {pending.targets} 项探测，可能产生费用。6 秒内再点一次确认。
                </p>
              )}
              {verification?.groupId === groupId && (
                <p role="status" className="wrap-anywhere text-neutral-500 dark:text-neutral-400">
                  正在验证 {verification.done + 1}/{verification.total} · {verification.model}
                </p>
              )}

              {filtered.length === 0 ? (
                <div className="rounded-xl border border-dashed border-neutral-200 p-8 text-center text-neutral-400 dark:border-white/10">
                  {matrix?.error ?? (items === null ? '正在加载分组模型…'
                    : allModels.length === 0 ? '此分组暂无白名单模型，可输入模型 ID 单独验证。'
                      : '暂无匹配的模型。')}
                </div>
              ) : (
                <div className="max-h-[420px] overflow-y-auto rounded-xl border border-neutral-200/80 dark:border-white/10">
                  <table className="w-full text-left text-xs">
                    <thead className="sticky top-0 border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                      <tr>
                        <th className="px-3.5 py-2.5 font-medium">模型 ID</th>
                        <th className="px-3 py-2.5 font-medium">对应定价方案</th>
                        <th className="px-3.5 py-2.5 font-medium">最终折后单价</th>
                        <th className="px-3.5 py-2.5 font-medium">上游验证</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                      {filtered.map((m) => {
                        const rule = findRuleForModel(m, priceModalGroup);
                        const item = itemsByModel.get(m);
                        const protocols = item?.protocols ?? [];
                        const last = verifiedModels[`${groupId}:${m}`];
                        const checks = last?.checks ?? item?.checks ?? [];
                        const verified = checks.filter((check) => check.protocol.probe === 'supported').length;
                        const tested = checks.some((check) => check.protocol.probe !== 'untested');
                        const action = 'row:' + m;
                        const confirming = pending?.action === action;
                        return (
                          <tr key={m} className="hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]">
                            <td className="px-3.5 py-2.5">
                              <div className="flex items-center gap-2">
                                <ModelIcon model={m} size={14} />
                                <Tooltip disabled={protocols.length === 0}
                                  content={<ModelProtocolBadges items={protocols} />}>
                                  <span className="font-mono-num min-w-0 wrap-anywhere font-medium text-neutral-900 dark:text-neutral-100">
                                    {m}
                                  </span>
                                </Tooltip>
                              </div>
                            </td>
                            <td className="px-3 py-2.5 text-neutral-500 dark:text-neutral-400">
                              {rule ? (
                                <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-700 dark:bg-white/8 dark:text-neutral-300">
                                  {rule.name?.trim() || rule.model_id}
                                </span>
                              ) : (
                                <span className="text-[10px] text-neutral-500 dark:text-neutral-400">
                                  {protocols.length > 0 && protocols.every((protocol) => protocol.endpoint === 'embeddings') ? '免费' : '未配置定价'}
                                </span>
                              )}
                            </td>
                            <td className="px-3.5 py-2.5">
                              {!rule ? (
                                <span className="text-neutral-400">-</span>
                              ) : rule.mode.mode === 'per_token' ? (
                                <div className="font-mono-num flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px]">
                                  <span>
                                    入{' '}
                                    <strong className="text-neutral-900 dark:text-white">
                                      {formatCnyShort(Math.round(rule.mode.input_per_m_nano * mulRatio))}
                                    </strong>
                                  </span>
                                  <span>
                                    缓{' '}
                                    <strong className="text-emerald-600 dark:text-emerald-400">
                                      {formatCnyShort(Math.round(rule.mode.cache_read_per_m_nano * mulRatio))}
                                    </strong>
                                  </span>
                                  <span>
                                    出{' '}
                                    <strong className="text-neutral-900 dark:text-white">
                                      {formatCnyShort(Math.round(rule.mode.output_per_m_nano * mulRatio))}
                                    </strong>
                                    <span className="text-neutral-400">/M</span>
                                  </span>
                                </div>
                              ) : rule.mode.mode === 'per_image' ? (
                                (() => {
                                  const imgMode = rule.mode;
                                  const imgTiers = sortResolutionTiers(imgMode.tier_overrides);
                                  const refEntries = Object.entries(imgMode.ref_image_overrides ?? {})
                                    .map(([k, v]) => ({ count: Number(k), nano: v }))
                                    .filter((x) => Number.isFinite(x.count) && x.count > 0)
                                    .sort((a, b) => a.count - b.count);
                                  const extraRefNano = imgMode.extra_per_ref_image_nano ?? 0;
                                  return (
                                    <div className="font-mono-num flex flex-wrap gap-1">
                                      {imgTiers.length === 0 ? (
                                        <span className="inline-flex items-center gap-1 rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] dark:border-white/10 dark:bg-white/5">
                                          <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                            默认
                                          </span>
                                          <span>
                                            {formatCnyShort(
                                              Math.round(imgMode.default_per_image_nano * mulRatio),
                                            )}{' '}
                                            / 张
                                          </span>
                                        </span>
                                      ) : (
                                        imgTiers.map((t) => (
                                          <span
                                            key={t.key}
                                            className="inline-flex items-center gap-1 rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] dark:border-white/10 dark:bg-white/5"
                                          >
                                            <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                              {t.label}
                                            </span>
                                            <span>{formatCnyShort(Math.round(t.nano * mulRatio))}</span>
                                          </span>
                                        ))
                                      )}
                                      {refEntries.map((r) => (
                                        <span
                                          key={`ref-${r.count}`}
                                          className="inline-flex items-center gap-1 rounded border border-violet-500/25 bg-violet-500/8 px-1.5 py-0.5 text-[10px] text-violet-700 dark:text-violet-300"
                                        >
                                          <span>{r.count}参考图</span>
                                          <span className="font-semibold">
                                            {formatCnyShort(Math.round(r.nano * mulRatio))}
                                          </span>
                                        </span>
                                      ))}
                                      {extraRefNano > 0 && (
                                        <span className="inline-flex items-center rounded border border-violet-500/25 bg-violet-500/8 px-1.5 py-0.5 text-[10px] text-violet-700 dark:text-violet-300">
                                          +{formatCnyShort(Math.round(extraRefNano * mulRatio))}/参考图
                                        </span>
                                      )}
                                    </div>
                                  );
                                })()
                              ) : (
                                <span className="text-neutral-500">混合计费</span>
                              )}
                            </td>
                            <td className="px-3.5 py-2.5">
                              <div className="flex flex-wrap items-center gap-1.5">
                                {(last || tested || protocols.length > 0) && (
                                  <HoverCard interactive align="right" widthClass="w-[26rem] max-w-[calc(100vw-24px)]"
                                    trigger={
                                      <button type="button" aria-label={'查看渠道协议 ' + m}
                                        className="whitespace-nowrap text-[10px] text-emerald-600 dark:text-emerald-400">
                                        {last?.error ? '未完成' : tested ? verified + '/' + checks.length + ' 通过' : '未验证'}
                                      </button>
                                    }>
                                    {last?.error && <div className="mb-2 wrap-anywhere">{last.error}</div>}
                                    <ChannelProtocolChecks checks={checks} />
                                  </HoverCard>
                                )}
                                {item?.batch_eligible && protocols.length === 0 && !last && (
                                  <span className="text-[10px] text-neutral-500 dark:text-neutral-400">无可用协议</span>
                                )}
                                {item?.batch_eligible && (
                                  <button type="button" aria-label={(confirming ? '确认验证 ' : '验证 ') + m} disabled={verifying}
                                    className="btn-secondary h-6 whitespace-nowrap px-1.5 text-[10px] disabled:opacity-50"
                                    onClick={() => void confirmVerification(action, [m], true)}>
                                    {verification?.groupId === groupId && verification.model === m ? '验证中' : confirming ? '确认验证' : '验证'}
                                  </button>
                                )}
                              </div>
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
