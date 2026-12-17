import { paginate } from '../lib/pagination';
import { useEffect, useMemo, useState } from 'react';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import {
  Check,
  Clock,
  Info,
  Layers,
  Lock,
  Pencil,
  Plus,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { HoverCard } from '../components/HoverCard';
import { ModelIcon } from '../components/ModelIcon';
import { Dialog } from '../components/ui/Dialog';
import { Checkbox } from '../components/ui/Checkbox';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { deletePrice, normalizeErrorMessage, updateOriginalPriceDisplay, upsertPrice } from '../lib/api';
import { cnyToNano, formatCnyShort, formatCnySmartNumber, nanoToCnyNumber } from '../lib/format';
import {
  formatContextThreshold,
  formatHourWindow,
  formatMultiplierBadge,
  sortResolutionTiers,
} from '../lib/pricing';
import type {
  AccountWithHealth,
  ContextLengthTier,
  GroupConfig,
  ModelPriceRule,
  OriginalPriceDisplay,
  TimeWindowMultiplier,
} from '../lib/types';
import { FormInput } from '../components/ui/FormField';

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  prices: ModelPriceRule[];
  accounts?: AccountWithHealth[];
  groups?: GroupConfig[];
  onRefresh: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

interface EditableTimeWindow {
  weekdaysOnly?: boolean;
  label: string;
  startHour: string;
  endHour: string;
  multiplier: string;
}

interface EditableContextTier {
  thresholdK: string;
  inputCny: string;
  cacheReadCny: string;
  write5mCny: string;
  write1hCny: string;
  outputCny: string;
}

function isImageModelName(name: string): boolean {
  return /gpt-image|dall-e|flux|midjourney|imagen|sdxl|recraft|seedream|ideogram/i.test(name);
}


export function PricingPage({ prices: allPrices, accounts = [], groups = [], onRefresh, onNotify }: Props) {
  const pending = usePendingDeletions();
  const prices = useMemo(
    () => allPrices.filter((price) => !pending.has(`price:${price.id || price.model_id}`)),
    [allPrices, pending],
  );
  const [modalOpen, setModalOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingPrimaryModelId, setEditingPrimaryModelId] = useState<string | null>(null);
  const [displayRule, setDisplayRule] = useState<ModelPriceRule | null>(null);
  const [displayCurrency, setDisplayCurrency] = useState<OriginalPriceDisplay['currency']>('cny');
  const [savingDisplay, setSavingDisplay] = useState(false);

  function openOriginalPriceDisplay(rule: ModelPriceRule) {
    setDisplayRule(rule);
    setDisplayCurrency(rule.original_price_display?.currency ?? 'cny');
  }

  async function saveOriginalPriceDisplay() {
    if (!displayRule || savingDisplay) return;
    setSavingDisplay(true);
    try {
      await updateOriginalPriceDisplay(displayRule.id || displayRule.model_id, {
        currency: displayCurrency,
      });
      setDisplayRule(null);
      onNotify('原价币种已保存', 'success');
      onRefresh();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setSavingDisplay(false);
    }
  }

  const [ruleName, setRuleName] = useState('');
  const [usageScope, setUsageScope] = useState<'both' | 'user' | 'upstream'>('both');
  const [selectedGroupIds, setSelectedGroupIds] = useState<string[]>([]);
  const [selectedAccountIds, setSelectedAccountIds] = useState<string[]>([]);
  const [selectedModels, setSelectedModels] = useState<string[]>([]);
  const [customModelInput, setCustomModelInput] = useState('');
  const [modelPickerSearch, setModelPickerSearch] = useState('');
  const [modelPickerTab, setModelPickerTab] = useState<'all' | 'chat' | 'image'>('all');

  const [modeKind, setModeKind] = useState<'per_token' | 'per_image'>('per_token');
  const [inputCny, setInputCny] = useState('1.00');
  const [cacheReadCny, setCacheReadCny] = useState('0.02');
  const [write5mCny, setWrite5mCny] = useState('1.00');
  const [write1hCny, setWrite1hCny] = useState('1.00');
  const [outputCny, setOutputCny] = useState('4.00');
  const [webSearchCny, setWebSearchCny] = useState('');
  const [priorityMul, setPriorityMul] = useState('');
  const [ultrafastMul, setUltrafastMul] = useState('');
  const [flexMul, setFlexMul] = useState('');

  const [defaultImgCny, setDefaultImgCny] = useState('0.25');
  const [tier1k, setTier1k] = useState('0.25');
  const [tier15k, setTier15k] = useState('0.42');
  const [tier2k, setTier2k] = useState('0.68');
  const [tier3k, setTier3k] = useState('');
  const [tier4k, setTier4k] = useState('1.20');
  const [imageOperation, setImageOperation] = useState<'both' | 'generate' | 'edit'>('both');
  const [strictResolution, setStrictResolution] = useState(false);
  const [extraTiers, setExtraTiers] = useState<Record<string, number>>({});
  const [extraPerRefCny, setExtraPerRefCny] = useState('');
  const [refTiers, setRefTiers] = useState<Array<{ count: string; priceCny: string }>>([]);

  const [timeWindows, setTimeWindows] = useState<EditableTimeWindow[]>([]);
  const [contextTiers, setContextTiers] = useState<EditableContextTier[]>([]);

  const [pendingDeleteRuleId, setPendingDeleteRuleId] = useState<string | null>(null);
  useEffect(() => {
    if (!pendingDeleteRuleId) return;
    const t = setTimeout(() => setPendingDeleteRuleId(null), 3500);
    return () => clearTimeout(t);
  }, [pendingDeleteRuleId]);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const { totalPages, safePage, items: pagedPrices } = paginate(prices, page, pageSize);

  const discoveredModels = useMemo(() => {
    const set = new Set<string>();
    for (const acc of accounts) {
      const whitelist = (acc.account.allowed_models || [])
        .map((m) => m.trim())
        .filter(Boolean);
      const hasExplicitWhitelist = whitelist.length > 0 && !whitelist.includes('*');

      if (hasExplicitWhitelist) {
        for (const m of whitelist) {
          if (m !== '*') set.add(m);
        }
      } else {
        for (const m of acc.account.upstream_models || []) {
          if (m.trim() && m.trim() !== '*') set.add(m.trim());
        }
      }
      for (const reqKey of Object.keys(acc.account.model_mapping || {})) {
        if (reqKey.trim() && reqKey.trim() !== '*') set.add(reqKey.trim());
      }
    }
    return Array.from(set).sort();
  }, [accounts]);

  const filteredDiscoveredModels = useMemo(() => {
    const q = modelPickerSearch.trim().toLowerCase();
    return discoveredModels.filter((m) => {
      if (q && !m.toLowerCase().includes(q)) return false;
      if (modelPickerTab === 'image') return isImageModelName(m);
      if (modelPickerTab === 'chat') return !isImageModelName(m);
      return true;
    });
  }, [discoveredModels, modelPickerSearch, modelPickerTab]);

  function addModelsFromRaw(raw: string) {
    const tokens = raw
      .split(/[\s,，;；]+/)
      .map((t) => t.trim())
      .filter(Boolean);
    if (tokens.length === 0) return;
    setSelectedModels((prev) => {
      const next = [...prev];
      for (const t of tokens) {
        if (!next.includes(t)) {
          next.push(t);
        }
      }
      return next;
    });
    setCustomModelInput('');
  }

  function toggleModelSelection(model: string) {
    setSelectedModels((prev) =>
      prev.includes(model) ? prev.filter((item) => item !== model) : [...prev, model],
    );
  }

  function openCreateModal() {
    setEditingId(null);
    setEditingPrimaryModelId(null);
    setRuleName('');
    setUsageScope('both');
    setSelectedGroupIds([]);
    setSelectedAccountIds([]);
    setSelectedModels([]);
    setCustomModelInput('');
    setModelPickerSearch('');
    setModelPickerTab('all');
    setModeKind('per_token');
    setInputCny('1.00');
    setCacheReadCny('0.02');
    setWrite5mCny('1.00');
    setWrite1hCny('1.00');
    setOutputCny('4.00');
    setWebSearchCny('');
    setPriorityMul('');
    setUltrafastMul('');
    setFlexMul('');
    setDefaultImgCny('0.25');
    setTier1k('0.25');
    setTier15k('0.42');
    setTier2k('0.68');
    setTier3k('');
    setTier4k('1.20');
    setImageOperation('both');
    setStrictResolution(false);
    setExtraTiers({});
    setExtraPerRefCny('');
    setRefTiers([]);
    setTimeWindows([]);
    setContextTiers([]);
    setModalOpen(true);
  }

  function openEditModal(rule: ModelPriceRule) {
    setEditingId(rule.id || rule.model_id);
    setEditingPrimaryModelId(rule.model_id);
    setRuleName(rule.name?.trim() || rule.model_id);
    setUsageScope(
      rule.usage_scope === 'user' || rule.usage_scope === 'upstream' ? rule.usage_scope : 'both',
    );
    setSelectedGroupIds(rule.group_ids ?? []);
    setSelectedAccountIds(rule.account_ids ?? []);
    const merged = Array.from(
      new Set([rule.model_id, ...(rule.model_aliases ?? [])].map((s) => s.trim()).filter(Boolean)),
    );
    setSelectedModels(merged);
    setCustomModelInput('');
    setModelPickerSearch('');
    setModelPickerTab(rule.mode.mode === 'per_image' ? 'image' : 'all');

    setTimeWindows(
      (rule.time_windows ?? []).map((w) => ({
        label: w.label || '',
        startHour: String(w.start_hour),
        endHour: String(w.end_hour),
        multiplier: String(Number((w.multiplier_bps / 10000).toFixed(4))),
        weekdaysOnly: w.weekdays_only,
      })),
    );
    setContextTiers(
      (rule.context_tiers ?? []).map((t) => ({
        thresholdK: String(Math.round((t.min_prompt_tokens / 1000) * 100) / 100),
        inputCny: formatCnySmartNumber(nanoToCnyNumber(t.token_price.input_per_m_nano)),
        cacheReadCny: formatCnySmartNumber(nanoToCnyNumber(t.token_price.cache_read_per_m_nano)),
        write5mCny: formatCnySmartNumber(nanoToCnyNumber(t.token_price.cache_write_5m_per_m_nano)),
        write1hCny: formatCnySmartNumber(nanoToCnyNumber(t.token_price.cache_write_1h_per_m_nano)),
        outputCny: formatCnySmartNumber(nanoToCnyNumber(t.token_price.output_per_m_nano)),
      })),
    );
    setWebSearchCny(
      rule.web_search_price_per_call_nano !== undefined && rule.web_search_price_per_call_nano !== null
        ? formatCnySmartNumber(nanoToCnyNumber(rule.web_search_price_per_call_nano))
        : '',
    );
    setUltrafastMul(rule.ultrafast_tier_multiplier_bps != null ? String(rule.ultrafast_tier_multiplier_bps / 10000) : '');
    setPriorityMul(
      rule.priority_tier_multiplier_bps != null
        ? String(Number((rule.priority_tier_multiplier_bps / 10000).toFixed(4)))
        : '',
    );
    setFlexMul(
      rule.flex_tier_multiplier_bps != null
        ? String(Number((rule.flex_tier_multiplier_bps / 10000).toFixed(4)))
        : '',
    );

    if (rule.mode.mode === 'per_image') {
      setModeKind('per_image');
      setDefaultImgCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.default_per_image_nano)));
      const ov = rule.mode.tier_overrides || {};
      const pickTier = (key: string) => {
        const val = ov[key] ?? ov[key.toUpperCase()];
        return val !== undefined ? formatCnySmartNumber(nanoToCnyNumber(val)) : '';
      };
      setTier1k(pickTier('1k'));
      setTier15k(pickTier('1.5k'));
      setTier2k(pickTier('2k'));
      setTier3k(pickTier('3k'));
      setTier4k(pickTier('4k'));
      setImageOperation(rule.mode.image_operation ?? 'both');
      setStrictResolution(rule.mode.strict_resolution ?? false);
      const keptExtra: Record<string, number> = {};
      for (const [k, v] of Object.entries(ov)) {
        const low = k.toLowerCase();
        if (!['1k', '1.5k', '2k', '3k', '4k'].includes(low)) {
          keptExtra[k] = v;
        }
      }
      setExtraTiers(keptExtra);
      setExtraPerRefCny(
        rule.mode.extra_per_ref_image_nano && rule.mode.extra_per_ref_image_nano > 0
          ? formatCnySmartNumber(nanoToCnyNumber(rule.mode.extra_per_ref_image_nano))
          : '',
      );
      setRefTiers(
        Object.entries(rule.mode.ref_image_overrides || {})
          .map(([k, v]) => ({ count: Number(k), priceCny: formatCnySmartNumber(nanoToCnyNumber(v)) }))
          .filter((x) => Number.isFinite(x.count) && x.count > 0)
          .sort((a, b) => a.count - b.count)
          .map((x) => ({ count: String(x.count), priceCny: x.priceCny })),
      );
    } else if (rule.mode.mode === 'per_token') {
      setModeKind('per_token');
      setInputCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.input_per_m_nano)));
      setCacheReadCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.cache_read_per_m_nano)));
      setWrite5mCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.cache_write_5m_per_m_nano)));
      setWrite1hCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.cache_write_1h_per_m_nano)));
      setOutputCny(formatCnySmartNumber(nanoToCnyNumber(rule.mode.output_per_m_nano)));
    }
    setWebSearchCny(
      rule.web_search_price_per_call_nano !== undefined && rule.web_search_price_per_call_nano !== null
        ? formatCnySmartNumber(nanoToCnyNumber(rule.web_search_price_per_call_nano))
        : '',
    );
    setUltrafastMul(rule.ultrafast_tier_multiplier_bps != null ? String(rule.ultrafast_tier_multiplier_bps / 10000) : '');
    setPriorityMul(
      rule.priority_tier_multiplier_bps != null
        ? String(Number((rule.priority_tier_multiplier_bps / 10000).toFixed(4)))
        : '',
    );
    setFlexMul(
      rule.flex_tier_multiplier_bps != null
        ? String(Number((rule.flex_tier_multiplier_bps / 10000).toFixed(4)))
        : '',
    );
    setModalOpen(true);
  }

  function applyTypicalTimeWindows() {
    setTimeWindows([
      { label: '上午高峰', startHour: '9', endHour: '12', multiplier: '2' },
      { label: '下午高峰', startHour: '14', endHour: '18', multiplier: '2' },
    ]);
  }

  function addContextTierPreset() {
    const baseIn = Number(inputCny) || 2;
    const baseCache = Number(cacheReadCny) || 0.1;
    const baseW5 = Number(write5mCny) || 2.5;
    const baseW1 = Number(write1hCny) || 2.5;
    const baseOut = Number(outputCny) || 10;
    setContextTiers((prev) => [
      ...prev,
      {
        thresholdK: prev.length === 0 ? '272' : '512',
        inputCny: formatCnySmartNumber(baseIn * 2),
        cacheReadCny: formatCnySmartNumber(baseCache * 2),
        write5mCny: formatCnySmartNumber(baseW5 * 2),
        write1hCny: formatCnySmartNumber(baseW1 * 2),
        outputCny: formatCnySmartNumber(baseOut * 1.5),
      },
    ]);
  }

  async function handleSave() {
    const pendingTokens = customModelInput
      .split(/[\s,，;；]+/)
      .map((t) => t.trim())
      .filter(Boolean);
    const allModels = Array.from(new Set([...selectedModels, ...pendingTokens]));
    if (allModels.length === 0) {
      onNotify('请至少选择或输入 1 个适用模型', 'error');
      return;
    }

    const primaryModelId =
      editingPrimaryModelId && allModels.includes(editingPrimaryModelId)
        ? editingPrimaryModelId
        : allModels[0];
    const aliases = allModels.filter((m) => m !== primaryModelId);
    const cleanName = ruleName.trim() || primaryModelId;
    const isGlobalDefault =
      usageScope === 'both' && selectedGroupIds.length === 0 && selectedAccountIds.length === 0;
    const ruleId =
      editingId ??
      (isGlobalDefault ? primaryModelId : `${primaryModelId}#${Date.now().toString(36)}`);

    const parsedWindows: TimeWindowMultiplier[] = [];
    for (const w of timeWindows) {
      const s = Math.max(0, Math.min(23, Math.trunc(Number(w.startHour) || 0)));
      const e = Math.max(0, Math.min(24, Math.trunc(Number(w.endHour) || 0)));
      const mul = Number(w.multiplier);
      if (!Number.isFinite(mul) || mul < 0) {
        onNotify('峰谷倍率需为非负数字', 'error');
        return;
      }
      parsedWindows.push({
        label: w.label.trim() || `${s}:00-${e}:00`,
        start_hour: s,
        end_hour: e,
        multiplier_bps: Math.round(mul * 10000),
          weekdays_only: w.weekdaysOnly,
      });
    }

    const parsedContextTiers: ContextLengthTier[] = [];
    if (modeKind === 'per_token') {
      for (const ct of contextTiers) {
        const kVal = Number(ct.thresholdK);
        if (!Number.isFinite(kVal) || kVal <= 0) {
          onNotify('上下文长度阈值需大于 0（单位 K）', 'error');
          return;
        }
        parsedContextTiers.push({
          min_prompt_tokens: Math.round(kVal * 1000),
          token_price: {
            input_per_m_nano: cnyToNano(Number(ct.inputCny) || 0),
            cache_read_per_m_nano: cnyToNano(Number(ct.cacheReadCny) || 0),
            cache_write_5m_per_m_nano: cnyToNano(Number(ct.write5mCny) || 0),
            cache_write_1h_per_m_nano: cnyToNano(Number(ct.write1hCny) || 0),
            output_per_m_nano: cnyToNano(Number(ct.outputCny) || 0),
          },
        });
      }
      parsedContextTiers.sort((a, b) => a.min_prompt_tokens - b.min_prompt_tokens);
    }

    const parsedWebSearchNano = webSearchCny.trim()
      ? cnyToNano(Math.max(0, Number(webSearchCny) || 0))
      : null;
    for (const [label, value] of [['Fast', priorityMul], ['Ultra Fast', ultrafastMul], ['Flex', flexMul]]) {
      if (!value.trim()) continue;
      const multiplier = Number(value);
      if (!Number.isFinite(multiplier) || multiplier < 0 || Math.round(multiplier * 10000) > 0xffffffff) {
        onNotify(`${label} 倍率需为 0 至 429496.7295 之间的数字`, 'error');
        return;
      }
    }
    const parsedPriorityBps = priorityMul.trim() ? Math.round(Number(priorityMul) * 10000) : null;
    const parsedUltrafastBps = ultrafastMul.trim() ? Math.round(Number(ultrafastMul) * 10000) : null;
    const parsedFlexBps = flexMul.trim() ? Math.round(Number(flexMul) * 10000) : null;

    let rule: ModelPriceRule;
    if (modeKind === 'per_token') {
      rule = {
        id: ruleId,
        model_id: primaryModelId,
        name: cleanName,
        enabled: true,
        model_aliases: aliases,
        group_ids: selectedGroupIds,
        usage_scope: usageScope,
        account_ids: usageScope === 'user' ? [] : selectedAccountIds,
        time_windows: parsedWindows,
        context_tiers: parsedContextTiers,
        web_search_price_per_call_nano: parsedWebSearchNano,
        priority_tier_multiplier_bps: parsedPriorityBps,
        ultrafast_tier_multiplier_bps: parsedUltrafastBps,
        flex_tier_multiplier_bps: parsedFlexBps,
        mode: {
          mode: 'per_token',
          input_per_m_nano: cnyToNano(Number(inputCny) || 0),
          cache_read_per_m_nano: cnyToNano(Number(cacheReadCny) || 0),
          cache_write_5m_per_m_nano: cnyToNano(Number(write5mCny) || 0),
          cache_write_1h_per_m_nano: cnyToNano(Number(write1hCny) || 0),
          output_per_m_nano: cnyToNano(Number(outputCny) || 0),
        },
      };
    } else {
      const overrides: Record<string, number> = { ...extraTiers };
      const assignTier = (key: string, valStr: string) => {
        const clean = valStr.trim();
        if (!clean) return;
        const num = Number(clean);
        if (Number.isFinite(num) && num >= 0) {
          overrides[key] = cnyToNano(num);
        }
      };
      assignTier('1k', tier1k);
      assignTier('1.5k', tier15k);
      assignTier('2k', tier2k);
      assignTier('3k', tier3k);
      assignTier('4k', tier4k);
      if (strictResolution && !['1k', '1.5k', '2k', '3k', '4k'].some((tier) => tier in overrides)) {
        onNotify('请至少为一个支持的分辨率设置价格', 'error');
        return;
      }
      const refOverrides: Record<string, number> = {};
      for (const rt of refTiers) {
        const cnt = Math.floor(Number(rt.count));
        const price = Number(rt.priceCny);
        if (Number.isFinite(cnt) && cnt > 0 && rt.priceCny.trim() && Number.isFinite(price) && price >= 0) {
          refOverrides[String(cnt)] = cnyToNano(price);
        }
      }
      const extraPerRefNano =
        extraPerRefCny.trim() && Number.isFinite(Number(extraPerRefCny)) && Number(extraPerRefCny) > 0
          ? cnyToNano(Number(extraPerRefCny))
          : 0;
      rule = {
        id: ruleId,
        model_id: primaryModelId,
        name: cleanName,
        enabled: true,
        model_aliases: aliases,
        group_ids: selectedGroupIds,
        usage_scope: usageScope,
        account_ids: usageScope === 'user' ? [] : selectedAccountIds,
        time_windows: parsedWindows,
        context_tiers: [],
        web_search_price_per_call_nano: parsedWebSearchNano,
        priority_tier_multiplier_bps: parsedPriorityBps,
        ultrafast_tier_multiplier_bps: parsedUltrafastBps,
        flex_tier_multiplier_bps: parsedFlexBps,
        mode: {
          mode: 'per_image',
          default_per_image_nano: cnyToNano(Number(defaultImgCny) || 0),
          tier_overrides: overrides,
          ref_image_overrides: refOverrides,
          extra_per_ref_image_nano: extraPerRefNano,
          image_operation: imageOperation === 'both' ? undefined : imageOperation,
          strict_resolution: strictResolution,
        },
      };
    }

    try {
      await upsertPrice(rule);
      setModalOpen(false);
      onNotify(editingId ? '定价规则已更新' : '人民币定价已新增并同步至热缓存', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function performDeletePrice(id: string) {
    const label = prices.find((price) => (price.id || price.model_id) === id);
    scheduleDeletion({
      keys: [`price:${id}`], label: `定价规则「${label?.name || label?.model_id || id}」`,
      remove: () => deletePrice(id), refresh: onRefresh, notify: onNotify,
    });
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-4 rounded-2xl p-5">
        <div className="flex items-start gap-3">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-emerald-500/12 text-emerald-600 dark:text-emerald-400">
            <Lock className="h-4.5 w-4.5" />
          </div>
          <div>
            <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
              模型定价管理 ({prices.length})
            </h2>
            <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
              商业计费硬拦截红线：未配置定价的模型无法直接调用；每套规则可命名并覆盖多个模型，支持峰谷时段倍率及长上下文阶梯计价。
            </p>
          </div>
        </div>

        <button type="button" onClick={openCreateModal} className="btn-primary h-9 px-4 text-xs">
          <Plus className="h-3.5 w-3.5" />
          新增定价规则
        </button>
      </div>

      {/* Catalog Table (Desktop) + Compact Cards (Mobile) */}
      <div className="surface-card overflow-hidden rounded-2xl">
        {prices.length === 0 ? (
          <div className="flex flex-col items-center justify-center px-6 py-14 text-center">
            <div className="mb-3 flex h-11 w-11 items-center justify-center rounded-2xl bg-neutral-100 text-neutral-400 dark:bg-white/6 dark:text-neutral-500">
              <Sparkles className="h-5 w-5" />
            </div>
            <div className="text-sm font-medium text-neutral-900 dark:text-neutral-100">
              暂未配置模型定价规则
            </div>
            <p className="mt-1 max-w-md text-xs text-neutral-500 dark:text-neutral-400">
              点击右上角「新增定价规则」为模型配置人民币费率；未配置定价的模型暂不支持直接调用。
            </p>
          </div>
        ) : (
          <>
            <div className="hidden overflow-x-auto md:block">
              <table className="w-full text-left text-xs">
                <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                  <tr>
                    <th className="px-5 py-3.5 font-medium">定价名称 / 适用模型</th>
                    <th className="px-4 py-3.5 font-medium">计费模式与策略</th>
                    <th className="px-4 py-3.5 font-medium">费率详情</th>
                    <th className="px-5 py-3.5 text-right font-medium">操作</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {pagedPrices.map((p) => {
                    const ruleKey = p.id || p.model_id;
                    const displayTitle = p.name?.trim() || p.model_id;
                    const coveredModels = Array.from(
                      new Set([p.model_id, ...(p.model_aliases ?? [])].filter(Boolean)),
                    );
                    const windows = p.time_windows ?? [];
                    const ctxTiers = p.context_tiers ?? [];
                    const scopeGroupNames = (p.group_ids ?? [])
                      .map((gid) => groups.find((g) => g.id === gid || g.slug === gid)?.name || gid);
                    const scopeAccountNames = (p.account_ids ?? [])
                      .map((aid) => accounts.find((a) => a.account.id === aid)?.account.name || aid);
                    const sortedImgTiers =
                      p.mode.mode === 'per_image' ? sortResolutionTiers(p.mode.tier_overrides) : [];

                    return (
                      <tr key={ruleKey} className="hover:bg-neutral-50 dark:hover:bg-white/3">
                        <td className="px-5 py-3.5 align-top">
                          <div className="flex items-center gap-2">
                            <ModelIcon model={p.model_id} size={18} />
                            <span className="font-semibold text-neutral-900 dark:text-neutral-50">
                              {displayTitle}
                            </span>
                            <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                              {coveredModels.length} 个模型
                            </span>
                          </div>
                          <div className="mt-2 flex flex-wrap items-center gap-1.5 pl-6.5">
                            {coveredModels.map((m) => (
                              <span
                                key={m}
                                className="font-mono-num inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-100/70 px-1.5 py-0.5 text-[10px] text-neutral-700 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300"
                              >
                                {m}
                              </span>
                            ))}
                          </div>
                        </td>

                        <td className="px-4 py-3.5 align-top">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="rounded-md bg-neutral-100 px-2 py-0.5 text-[11px] font-medium text-neutral-700 dark:bg-white/8 dark:text-neutral-300">
                              {p.mode.mode === 'per_token'
                                ? '按 Token'
                                : p.mode.mode === 'per_image'
                                  ? '按次生图'
                                  : '混合计费'}
                            </span>
                            <span
                              className={`rounded-md px-2 py-0.5 text-[10px] font-medium ${
                                p.usage_scope === 'upstream'
                                  ? 'bg-sky-500/12 text-sky-600 dark:text-sky-300'
                                  : p.usage_scope === 'user'
                                    ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300'
                                    : 'bg-neutral-100 text-neutral-600 dark:bg-white/8 dark:text-neutral-300'
                              }`}
                            >
                              {p.usage_scope === 'upstream'
                                ? '仅上游成本'
                                : p.usage_scope === 'user'
                                  ? '仅用户计费'
                                  : '用户+上游'}
                            </span>
                            {scopeGroupNames.map((gname) => (
                              <span
                                key={gname}
                                className="rounded-md border border-emerald-500/25 bg-emerald-500/8 px-1.5 py-0.5 text-[10px] text-emerald-700 dark:text-emerald-300"
                              >
                                分组: {gname}
                              </span>
                            ))}
                            {scopeAccountNames.map((aname) => (
                              <span
                                key={aname}
                                className="rounded-md border border-sky-500/25 bg-sky-500/8 px-1.5 py-0.5 text-[10px] text-sky-700 dark:text-sky-300"
                              >
                                上游: {aname}
                              </span>
                            ))}
                            {windows.length > 0 && (
                              <span className="inline-flex items-center gap-1 rounded-md border border-amber-500/25 bg-amber-500/10 px-2 py-0.5 text-[10px] font-medium text-amber-700 dark:text-amber-300">
                                <Clock className="h-2.5 w-2.5" />
                                峰谷时段 ({windows.length})
                              </span>
                            )}
                            {ctxTiers.length > 0 && (
                              <span className="inline-flex items-center gap-1 rounded-md border border-indigo-500/25 bg-indigo-500/10 px-2 py-0.5 text-[10px] font-medium text-indigo-700 dark:text-indigo-300">
                                <Layers className="h-2.5 w-2.5" />
                                上下文阶梯 ({ctxTiers.length})
                              </span>
                            )}
                          </div>
                        </td>

                        <td className="px-4 py-3.5 align-top">
                          {p.mode.mode === 'per_token' ? (
                            <HoverCard
                              align="left"
                              widthClass="w-80"
                              trigger={
                                <span className="font-mono-num inline-flex items-center gap-1.5 rounded-lg border border-neutral-200/80 bg-neutral-50 px-2.5 py-1 text-[11px] dark:border-white/10 dark:bg-white/5">
                                  入 {formatCnyShort(p.mode.input_per_m_nano)} / 缓 {formatCnyShort(p.mode.cache_read_per_m_nano)} / 出 {formatCnyShort(p.mode.output_per_m_nano)} /M
                                  <Info className="h-3 w-3 text-neutral-400" />
                                </span>
                              }
                            >
                              <div className="space-y-2.5 text-[11px]">
                                <div className="space-y-1.5">
                                  <div className="border-b border-neutral-200/80 pb-1 font-semibold dark:border-white/10">
                                    基础 5 维 Token 单价（元/1M）
                                  </div>
                                  <div className="flex justify-between">
                                    <span className="text-neutral-500">标准输入</span>
                                    <span className="font-mono-num">{formatCnyShort(p.mode.input_per_m_nano)}</span>
                                  </div>
                                  <div className="flex justify-between">
                                    <span className="text-neutral-500">缓存命中读</span>
                                    <span className="font-mono-num text-emerald-600 dark:text-emerald-400">
                                      {formatCnyShort(p.mode.cache_read_per_m_nano)}
                                    </span>
                                  </div>
                                  <div className="flex justify-between">
                                    <span className="text-neutral-500">5m / 1h 缓存写</span>
                                    <span className="font-mono-num">
                                      {formatCnyShort(p.mode.cache_write_5m_per_m_nano)} /{' '}
                                      {formatCnyShort(p.mode.cache_write_1h_per_m_nano)}
                                    </span>
                                  </div>
                                  <div className="flex justify-between">
                                    <span className="text-neutral-500">标准输出</span>
                                    <span className="font-mono-num">{formatCnyShort(p.mode.output_per_m_nano)}</span>
                                  </div>
                                </div>

                                {ctxTiers.length > 0 && (
                                  <div className="space-y-1 border-t border-neutral-200/80 pt-2 dark:border-white/10">
                                    <div className="font-semibold text-indigo-600 dark:text-indigo-300">
                                      长上下文阶梯（按输入总 Token）
                                    </div>
                                    {ctxTiers.map((ct, idx) => (
                                      <div key={idx} className="flex justify-between">
                                        <span className="text-neutral-500">
                                          ≥ {formatContextThreshold(ct.min_prompt_tokens)}
                                        </span>
                                        <span className="font-mono-num">
                                          入 {formatCnyShort(ct.token_price.input_per_m_nano)} · 出{' '}
                                          {formatCnyShort(ct.token_price.output_per_m_nano)} /M
                                        </span>
                                      </div>
                                    ))}
                                  </div>
                                )}

                                {windows.length > 0 && (
                                  <div className="space-y-1 border-t border-neutral-200/80 pt-2 dark:border-white/10">
                                    <div className="font-semibold text-amber-600 dark:text-amber-300">
                                      峰谷时段倍率（北京时间 UTC+8）
                                    </div>
                                    {windows.map((w, idx) => (
                                      <div key={idx} className="flex justify-between">
                                        <span className="text-neutral-500">
                                          {w.label || '时段'} ({w.weekdays_only ? '周一至周五 ' : ''}{formatHourWindow(w.start_hour, w.end_hour)})
                                        </span>
                                        <span className="font-mono-num font-semibold">
                                          {formatMultiplierBadge(w.multiplier_bps)}
                                        </span>
                                      </div>
                                    ))}
                                  </div>
                                )}
                              </div>
                            </HoverCard>
                          ) : p.mode.mode === 'per_image' ? (
                            (() => {
                              const imgMode = p.mode;
                              const refEntries = Object.entries(imgMode.ref_image_overrides ?? {})
                                .map(([k, v]) => ({ count: Number(k), nano: v }))
                                .filter((x) => Number.isFinite(x.count) && x.count > 0)
                                .sort((a, b) => a.count - b.count);
                              const extraRefNano = imgMode.extra_per_ref_image_nano ?? 0;
                              return (
                                <HoverCard
                                  align="left"
                                  widthClass="w-72"
                                  trigger={
                                    <div className="inline-flex flex-wrap items-center gap-1.5">
                                      {sortedImgTiers.length > 0 ? (
                                        sortedImgTiers.map((t) => (
                                          <span
                                            key={t.key}
                                            className="font-mono-num inline-flex items-center gap-1 rounded-lg border border-neutral-200/80 bg-neutral-50 px-2 py-0.5 text-[11px] dark:border-white/10 dark:bg-white/5"
                                          >
                                            <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                              {t.label}
                                            </span>
                                            <span className="text-neutral-700 dark:text-neutral-200">
                                              {formatCnyShort(t.nano)}
                                            </span>
                                          </span>
                                        ))
                                      ) : (
                                        <span className="font-mono-num inline-flex items-center gap-1.5 rounded-lg border border-neutral-200/80 bg-neutral-50 px-2.5 py-1 text-[11px] dark:border-white/10 dark:bg-white/5">
                                          默认 {formatCnyShort(imgMode.default_per_image_nano)} / 张
                                        </span>
                                      )}
                                      {refEntries.map((r) => (
                                        <span
                                          key={`ref-${r.count}`}
                                          className="font-mono-num inline-flex items-center gap-1 rounded-lg border border-violet-500/25 bg-violet-500/8 px-2 py-0.5 text-[11px] text-violet-700 dark:text-violet-300"
                                        >
                                          <span>{r.count}参考图</span>
                                          <span className="font-semibold">{formatCnyShort(r.nano)}</span>
                                        </span>
                                      ))}
                                      {extraRefNano > 0 && (
                                        <span className="font-mono-num inline-flex items-center rounded-lg border border-violet-500/25 bg-violet-500/8 px-2 py-0.5 text-[11px] text-violet-700 dark:text-violet-300">
                                          +{formatCnyShort(extraRefNano)}/参考图
                                        </span>
                                      )}
                                      <Info className="h-3.5 w-3.5 text-neutral-400" />
                                    </div>
                                  }
                                >
                                  <div className="space-y-2 text-[11px]">
                                    <div className="flex items-center justify-between border-b border-neutral-200/80 pb-1.5 dark:border-white/10">
                                      <span className="font-semibold">分辨率分档单价（元/张）</span>
                                      <span className="font-mono-num text-neutral-400">
                                        保底 {formatCnyShort(imgMode.default_per_image_nano)}
                                      </span>
                                    </div>
                                    {sortedImgTiers.length === 0 ? (
                                      <div className="text-neutral-400">全分辨率统一按保底单价计费</div>
                                    ) : (
                                      <div className="space-y-1">
                                        {sortedImgTiers.map((t) => (
                                          <div key={t.key} className="flex items-center justify-between">
                                            <span className="flex items-center gap-1.5">
                                              <span className="font-mono-num font-semibold text-neutral-700 dark:text-neutral-200">
                                                {t.label}
                                              </span>
                                              {t.rangeHint && (
                                                <span className="text-[10px] text-neutral-400">
                                                  {t.rangeHint}
                                                </span>
                                              )}
                                            </span>
                                            <span className="font-mono-num font-medium">
                                              {formatCnyShort(t.nano)}
                                            </span>
                                          </div>
                                        ))}
                                      </div>
                                    )}
                                    {(refEntries.length > 0 || extraRefNano > 0) && (
                                      <div className="space-y-1 border-t border-neutral-200/80 pt-2 dark:border-white/10">
                                        <div className="font-semibold text-violet-600 dark:text-violet-300">
                                          图生图参考图计费
                                        </div>
                                        {refEntries.map((r) => (
                                          <div key={`tip-ref-${r.count}`} className="flex justify-between">
                                            <span className="text-neutral-500">传入 {r.count} 张参考图</span>
                                            <span className="font-mono-num font-semibold">
                                              {formatCnyShort(r.nano)} / 张
                                            </span>
                                          </div>
                                        ))}
                                        {extraRefNano > 0 && (
                                          <div className="flex justify-between">
                                            <span className="text-neutral-500">每张参考图加价</span>
                                            <span className="font-mono-num font-semibold">
                                              +{formatCnyShort(extraRefNano)} / 参考图
                                            </span>
                                          </div>
                                        )}
                                      </div>
                                    )}
                                    {windows.length > 0 && (
                                      <div className="space-y-1 border-t border-neutral-200/80 pt-2 dark:border-white/10">
                                        <div className="font-semibold text-amber-600 dark:text-amber-300">
                                          峰谷时段倍率（UTC+8）
                                        </div>
                                        {windows.map((w, idx) => (
                                          <div key={idx} className="flex justify-between">
                                            <span className="text-neutral-500">
                                              {w.label || '时段'} ({w.weekdays_only ? '周一至周五 ' : ''}{formatHourWindow(w.start_hour, w.end_hour)})
                                            </span>
                                            <span className="font-mono-num font-semibold">
                                              {formatMultiplierBadge(w.multiplier_bps)}
                                            </span>
                                          </div>
                                        ))}
                                      </div>
                                    )}
                                  </div>
                                </HoverCard>
                              );
                            })()
                          ) : (
                            <span className="font-mono-num text-neutral-500">混合计费规则</span>
                          )}
                        </td>

                        <td className="px-5 py-3.5 text-right align-top">
                          <div className="inline-flex items-center gap-1.5">
                            <button
                              type="button"
                              onClick={() => openEditModal(p)}
                              className="btn-secondary h-8 px-2.5 text-xs"
                            >
                              <Pencil className="h-3.5 w-3.5" />
                              编辑
                            </button>
                            {p.usage_scope !== 'upstream' && (
                              <button type="button" onClick={() => openOriginalPriceDisplay(p)} className="btn-secondary h-8 px-2.5 text-xs">
                                原价币种
                              </button>
                            )}
                            <button
                              type="button"
                              onClick={() => {
                                const ruleId = p.id || p.model_id;
                                if (pendingDeleteRuleId === ruleId) {
                                  setPendingDeleteRuleId(null);
                                  void performDeletePrice(ruleId);
                                } else {
                                  setPendingDeleteRuleId(ruleId);
                                }
                              }}
                              className={`inline-flex items-center gap-1 rounded-lg p-1.5 transition ${
                                pendingDeleteRuleId === (p.id || p.model_id)
                                  ? 'bg-rose-600 px-2 text-[11px] font-medium text-white hover:bg-rose-700'
                                  : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-600'
                              }`}
                              aria-label="删除定价"
                            >
                              <Trash2 className="h-4 w-4" />
                              {pendingDeleteRuleId === (p.id || p.model_id) && <span>确认删除</span>}
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* Mobile Compact Cards */}
            <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
              {pagedPrices.map((p) => {
                const displayTitle = p.name?.trim() || p.model_id;
                const coveredModels = Array.from(
                  new Set([p.model_id, ...(p.model_aliases ?? [])].filter(Boolean)),
                );
                const windows = p.time_windows ?? [];
                const ctxTiers = p.context_tiers ?? [];
                const sortedImgTiers =
                  p.mode.mode === 'per_image' ? sortResolutionTiers(p.mode.tier_overrides) : [];

                return (
                  <div key={p.model_id} className="space-y-2.5 p-3.5 text-xs">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <ModelIcon model={p.model_id} size={16} />
                          <span className="truncate font-semibold text-neutral-900 dark:text-neutral-50">
                            {displayTitle}
                          </span>
                        </div>
                        <div className="mt-1.5 flex flex-wrap gap-1">
                          {coveredModels.map((m) => (
                            <span
                              key={m}
                              className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300"
                            >
                              {m}
                            </span>
                          ))}
                        </div>
                        <div className="mt-2 flex flex-wrap items-center gap-1.5">
                          <span className="rounded-md bg-neutral-100 px-2 py-0.5 text-[10px] font-medium text-neutral-700 dark:bg-white/8 dark:text-neutral-300">
                            {p.mode.mode === 'per_token'
                              ? '按 Token'
                              : p.mode.mode === 'per_image'
                                ? '按次生图'
                                : '混合计费'}
                          </span>
                          {windows.length > 0 && (
                            <span className="rounded-md bg-amber-500/12 px-1.5 py-0.5 text-[10px] text-amber-600 dark:text-amber-300">
                              峰谷 ({windows.length})
                            </span>
                          )}
                          {ctxTiers.length > 0 && (
                            <span className="rounded-md bg-indigo-500/12 px-1.5 py-0.5 text-[10px] text-indigo-600 dark:text-indigo-300">
                              阶梯 ({ctxTiers.length})
                            </span>
                          )}
                        </div>
                        <div className="mt-2 flex flex-wrap gap-1">
                          {p.mode.mode === 'per_token' ? (
                            <span className="font-mono-num text-[11px] text-neutral-600 dark:text-neutral-300">
                              入 {formatCnyShort(p.mode.input_per_m_nano)} / 出{' '}
                              {formatCnyShort(p.mode.output_per_m_nano)} /M
                            </span>
                          ) : p.mode.mode === 'per_image' && sortedImgTiers.length > 0 ? (
                            sortedImgTiers.map((t) => (
                              <span
                                key={t.key}
                                className="font-mono-num inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] dark:border-white/10 dark:bg-white/5"
                              >
                                <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                  {t.label}
                                </span>
                                <span>{formatCnyShort(t.nano)}</span>
                              </span>
                            ))
                          ) : (
                            <span className="font-mono-num text-[11px] text-neutral-500">
                              {p.mode.mode === 'per_image'
                                ? `默认 ${formatCnyShort(p.mode.default_per_image_nano)} / 张`
                                : '混合计费规则'}
                            </span>
                          )}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          onClick={() => openEditModal(p)}
                          className="btn-secondary h-7 px-2 text-[11px]"
                        >
                          <Pencil className="h-3 w-3" />
                          编辑
                        </button>
                        {p.usage_scope !== 'upstream' && (
                          <button type="button" onClick={() => openOriginalPriceDisplay(p)} className="btn-secondary h-7 px-2 text-[11px]">
                            原价币种
                          </button>
                        )}
                        <button
                          type="button"
                          onClick={() => {
                            const ruleId = p.id || p.model_id;
                            if (pendingDeleteRuleId === ruleId) {
                              setPendingDeleteRuleId(null);
                              void performDeletePrice(ruleId);
                            } else {
                              setPendingDeleteRuleId(ruleId);
                            }
                          }}
                          className={`inline-flex items-center gap-1 rounded-lg p-1.5 transition ${
                            pendingDeleteRuleId === (p.id || p.model_id)
                              ? 'bg-rose-600 px-2 text-[10px] font-medium text-white'
                              : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-600'
                          }`}
                          aria-label="删除定价"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                          {pendingDeleteRuleId === (p.id || p.model_id) && <span>确认删除</span>}
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
            <Pagination
              page={safePage}
              totalPages={totalPages}
              totalItems={prices.length}
              unitLabel="条规则"
              pageSize={pageSize}
              onPageChange={setPage}
              onPageSizeChange={(n) => {
                setPageSize(n);
                setPage(1);
              }}
            />
          </>
        )}
      </div>

      {/* Add / Edit Pricing Dialog */}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingId ? `编辑定价规则 · ${ruleName || editingId}` : '新增人民币定价规则'}
        description="先命名定价方案，再从渠道已同步模型中多选或手动录入模型；支持 1K/1.5K/2K/4K 生图分档、峰谷时段倍率（UTC+8）与长上下文阶梯。"
        maxWidthClass="max-w-2xl"
      >
        <div className="space-y-5">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">定价名称</label>
              <FormInput
                value={ruleName}
                onChange={(e) => setRuleName(e.target.value)}
                placeholder="如 DeepSeek V4.1 Flash / GPT-6 Sol 系列"
                className="input-field h-10 px-3.5 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">计费模式</label>
              <SegmentedControl
                layoutId="pricing-mode-seg"
                fullWidth
                value={modeKind}
                onChange={(v) => setModeKind(v as 'per_token' | 'per_image')}
                options={[
                  { value: 'per_token', label: '按 Token' },
                  { value: 'per_image', label: '按次生图' },
                ]}
              />
            </div>
          </div>

          {/* Scope: User / Upstream / Both + Applicable Groups + Upstream Accounts */}
          <div className="space-y-3 rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/3">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-500">定价用途</label>
                <SegmentedControl
                  layoutId="pricing-usage-scope"
                  size="sm"
                  fullWidth
                  value={usageScope}
                  onChange={(v) => setUsageScope(v as 'both' | 'user' | 'upstream')}
                  options={[
                    { value: 'both', label: '通用' },
                    { value: 'user', label: '用户计费' },
                    { value: 'upstream', label: '上游成本' },
                  ]}
                />
              </div>
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                  适用分组（不选则对全部分组生效）
                </label>
                <div className="flex flex-wrap gap-1.5">
                  {groups.map((g) => {
                    const active = selectedGroupIds.includes(g.id);
                    return (
                      <button
                        key={g.id}
                        type="button"
                        onClick={() =>
                          setSelectedGroupIds((prev) =>
                            prev.includes(g.id) ? prev.filter((x) => x !== g.id) : [...prev, g.id],
                          )
                        }
                        className={`rounded-lg border px-2 py-1 text-[11px] font-medium transition ${
                          active
                            ? 'border-emerald-500/60 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                            : 'border-neutral-200/80 bg-white text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:bg-[#141417] dark:text-neutral-300'
                        }`}
                      >
                        {g.name}
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>

            {usageScope !== 'user' && accounts.length > 0 && (
              <div className="border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                  适用上游渠道
                </label>
                <div className="flex flex-wrap gap-1.5">
                  {accounts.map(({ account }) => {
                    const active = selectedAccountIds.includes(account.id);
                    return (
                      <button
                        key={account.id}
                        type="button"
                        onClick={() =>
                          setSelectedAccountIds((prev) =>
                            prev.includes(account.id)
                              ? prev.filter((x) => x !== account.id)
                              : [...prev, account.id],
                          )
                        }
                        className={`rounded-lg border px-2 py-1 text-[11px] font-medium transition ${
                          active
                            ? 'border-sky-500/60 bg-sky-500/12 text-sky-700 dark:text-sky-300'
                            : 'border-neutral-200/80 bg-white text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:bg-[#141417] dark:text-neutral-300'
                        }`}
                      >
                        {account.name}
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </div>

          {/* Unified Model Multi-Selection & Channel Synced Pool */}
          <div className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/3">
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
                适用模型列表（已选 {selectedModels.length} 个）
              </span>
              <span className="text-[11px] text-neutral-400">
                可在下方点选任意渠道已同步模型，或手动批量添加
              </span>
            </div>

            {selectedModels.length > 0 && (
              <div className="mb-2.5 flex flex-wrap gap-1.5">
                {selectedModels.map((model) => (
                  <span
                    key={model}
                    className="font-mono-num inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-2 py-0.5 text-[11px] text-emerald-700 dark:text-emerald-300"
                  >
                    <ModelIcon model={model} size={12} />
                    <span>{model}</span>
                    <button
                      type="button"
                      onClick={() => toggleModelSelection(model)}
                      className="rounded p-0.5 hover:bg-emerald-500/20"
                      aria-label={`移除 ${model}`}
                    >
                      <X className="h-3 w-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}

            <div className="flex gap-2">
              <FormInput
                value={customModelInput}
                onChange={(e) => setCustomModelInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ',') {
                    e.preventDefault();
                    addModelsFromRaw(customModelInput);
                  }
                }}
                placeholder="手动录入模型 ID（空格/逗号分隔，如 gpt-6.1-sol gpt-6.2-sol）"
                className="input-field font-mono-num h-9 flex-1 px-3 text-xs"
              />
              <button
                type="button"
                onClick={() => addModelsFromRaw(customModelInput)}
                className="btn-secondary h-9 shrink-0 px-3 text-xs"
              >
                追加模型
              </button>
            </div>

            {discoveredModels.length > 0 && (
              <div className="mt-3 space-y-2 border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="relative min-w-[180px] flex-1">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                    <FormInput
                      value={modelPickerSearch}
                      onChange={(e) => setModelPickerSearch(e.target.value)}
                      placeholder={`从渠道已同步的 ${discoveredModels.length} 个模型中检索选择...`}
                      className="input-field h-8 pr-3 pl-8 text-[11px]"
                    />
                  </div>
                  <div className="flex items-center gap-1 rounded-lg border border-neutral-200/80 bg-white p-0.5 dark:border-white/10 dark:bg-[#141417]">
                    {(
                      [
                        { id: 'all', label: '全部' },
                        { id: 'chat', label: '对话' },
                        { id: 'image', label: '生图' },
                      ] as const
                    ).map((t) => (
                      <button
                        key={t.id}
                        type="button"
                        onClick={() => setModelPickerTab(t.id)}
                        className={`rounded-md px-2.5 py-1 text-[10px] font-medium transition ${
                          modelPickerTab === t.id
                            ? 'bg-emerald-500 text-black'
                            : 'text-neutral-500 hover:text-neutral-800 dark:text-neutral-400 dark:hover:text-neutral-200'
                        }`}
                      >
                        {t.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto pr-1">
                  {filteredDiscoveredModels.map((m) => {
                    const picked = selectedModels.includes(m);
                    return (
                      <button
                        key={m}
                        type="button"
                        onClick={() => toggleModelSelection(m)}
                        className={`font-mono-num inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] transition ${
                          picked
                            ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
                            : 'border-neutral-200/80 bg-white text-neutral-600 hover:border-emerald-500/40 dark:border-white/10 dark:bg-[#141417] dark:text-neutral-300'
                        }`}
                      >
                        <ModelIcon model={m} size={12} />
                        <span>{m}</span>
                        {picked && <Check className="h-3 w-3 text-emerald-500" />}
                      </button>
                    );
                  })}
                  {filteredDiscoveredModels.length === 0 && (
                    <span className="py-1 text-[11px] text-neutral-400">
                      未找到匹配的渠道已同步模型，可直接在上方输入框手动添加。
                    </span>
                  )}
                </div>
              </div>
            )}
          </div>

          {modeKind === 'per_token' ? (
            <div className="space-y-4">
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
                <PriceInput label="标准输入 (元/1M)" value={inputCny} onChange={setInputCny} />
                <PriceInput label="缓存读取 (元/1M)" value={cacheReadCny} onChange={setCacheReadCny} />
                <PriceInput label="标准输出 (元/1M)" value={outputCny} onChange={setOutputCny} />
                <PriceInput label="5m 缓存写 (元/1M)" value={write5mCny} onChange={setWrite5mCny} />
                <PriceInput label="1h 缓存写 (元/1M)" value={write1hCny} onChange={setWrite1hCny} />
                <PriceInput label="联网搜索 (元/次, 留空默认¥0.07)" value={webSearchCny} onChange={setWebSearchCny} />
                <PriceInput label="Fast 倍率（留空按普通价）" value={priorityMul} onChange={setPriorityMul} />
                <PriceInput label="Ultra Fast 倍率（留空按普通价）" value={ultrafastMul} onChange={setUltrafastMul} />
                <PriceInput label="Flex 倍率（留空按普通价）" value={flexMul} onChange={setFlexMul} />
              </div>

              {/* Context Length Tiers */}
              <div className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/3">
                <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-700 dark:text-neutral-200">
                    <Layers className="h-3.5 w-3.5 text-indigo-500" />
                    <span>长上下文阶梯定价</span>
                  </div>
                  <button
                    type="button"
                    onClick={addContextTierPreset}
                    className="btn-secondary h-7 px-2.5 text-[11px]"
                  >
                    + 添加阶梯 (如 272K)
                  </button>
                </div>
                {contextTiers.length === 0 ? (
                  <p className="text-[11px] text-neutral-400">
                    未配置长上下文阶梯时，全长度上下文均按上方基础单价计费。
                  </p>
                ) : (
                  <div className="space-y-2.5">
                    {contextTiers.map((ct, idx) => (
                      <div
                        key={idx}
                        className="rounded-xl border border-neutral-200/80 bg-white p-3 dark:border-white/8 dark:bg-[#141417]"
                      >
                        <div className="mb-2 flex items-center justify-between">
                          <span className="text-[11px] font-medium text-indigo-600 dark:text-indigo-300">
                            阶梯 #{idx + 1} · 当输入总 Token ≥ 阈值时生效
                          </span>
                          <button
                            type="button"
                            onClick={() =>
                              setContextTiers((prev) => prev.filter((_, i) => i !== idx))
                            }
                            className="rounded p-1 text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500"
                            aria-label="删除阶梯"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                        <div className="grid grid-cols-2 gap-2 sm:grid-cols-6">
                          <PriceInput
                            label="阈值 (K)"
                            value={ct.thresholdK}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, thresholdK: v } : row)),
                              )
                            }
                            placeholder="272"
                          />
                          <PriceInput
                            label="输入/M"
                            value={ct.inputCny}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, inputCny: v } : row)),
                              )
                            }
                          />
                          <PriceInput
                            label="缓存读/M"
                            value={ct.cacheReadCny}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, cacheReadCny: v } : row)),
                              )
                            }
                          />
                          <PriceInput
                            label="输出/M"
                            value={ct.outputCny}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, outputCny: v } : row)),
                              )
                            }
                          />
                          <PriceInput
                            label="5m写/M"
                            value={ct.write5mCny}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, write5mCny: v } : row)),
                              )
                            }
                          />
                          <PriceInput
                            label="1h写/M"
                            value={ct.write1hCny}
                            onChange={(v) =>
                              setContextTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, write1hCny: v } : row)),
                              )
                            }
                          />
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <div className="space-y-3">
              <div className="flex flex-wrap items-center gap-3">
                <SegmentedControl
                  value={imageOperation}
                  onChange={(value) => setImageOperation(value as typeof imageOperation)}
                  options={[
                    { value: 'both', label: '文生图和图生图' },
                    { value: 'generate', label: '仅文生图' },
                    { value: 'edit', label: '仅图生图' },
                  ]}
                />
                <Checkbox checked={strictResolution} onChange={setStrictResolution} label="仅允许已定价的分辨率" />
              </div>
              {!strictResolution && <PriceInput label="默认单张保底价 (元/张)" value={defaultImgCny} onChange={setDefaultImgCny} />}
              <div>
                <div className="mb-2 text-xs font-medium text-neutral-500">
                  分辨率分档计费 (元/张)
                </div>
                <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-5">
                  {[
                    { key: '1K', sub: '≤1200px', val: tier1k, set: setTier1k, ph: '0.25' },
                    { key: '1.5K', sub: '≤1792px', val: tier15k, set: setTier15k, ph: '0.42' },
                    { key: '2K', sub: '≤2560px', val: tier2k, set: setTier2k, ph: '0.68' },
                    { key: '3K', sub: '≤3072px', val: tier3k, set: setTier3k, ph: '1.00' },
                    { key: '4K', sub: tier3k.trim() ? '>3072px' : '>2560px', val: tier4k, set: setTier4k, ph: '1.20' },
                  ].map((item) => (
                    <div
                      key={item.key}
                      className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/3"
                    >
                      <div className="mb-1.5 flex items-baseline justify-between">
                        <span className="font-mono-num text-xs font-semibold text-emerald-600 dark:text-emerald-400">
                          {item.key}
                        </span>
                        <span className="text-[10px] text-neutral-400">{item.sub}</span>
                      </div>
                      <div className="relative">
                        <span className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-xs text-neutral-400">
                          ¥
                        </span>
                        <FormInput
                          value={item.val}
                          onChange={(e) => item.set(e.target.value)}
                          placeholder={item.ph}
                          className="input-field font-mono-num h-8 pr-2 pl-6 text-xs"
                        />
                      </div>
                    </div>
                  ))}
                </div>
              </div>

              {/* Img2Img Reference Image Count Pricing */}
              <div className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/3">
                <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-700 dark:text-neutral-200">
                    <Sparkles className="h-3.5 w-3.5 text-violet-500" />
                    <span>图生图参考图计费（可选）</span>
                  </div>
                  <button
                    type="button"
                    onClick={() =>
                      setRefTiers((prev) => {
                        const nextCount = prev.length + 1;
                        return [...prev, { count: String(nextCount), priceCny: '' }];
                      })
                    }
                    className="btn-secondary h-7 px-2.5 text-[11px]"
                  >
                    + 添加参考图档位
                  </button>
                </div>

                <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                  <PriceInput
                    label="每张参考图加价 (元/张)"
                    value={extraPerRefCny}
                    onChange={setExtraPerRefCny}
                    placeholder="0.10"
                  />
                </div>

                {refTiers.length > 0 && (
                  <div className="mt-2.5 space-y-2">
                    {refTiers.map((rt, idx) => (
                      <div
                        key={idx}
                        className="flex items-center gap-2 rounded-xl border border-neutral-200/80 bg-white p-2.5 dark:border-white/8 dark:bg-[#141417]"
                      >
                        <div className="w-28 shrink-0">
                          <PriceInput
                            label="参考图张数"
                            value={rt.count}
                            onChange={(v) =>
                              setRefTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, count: v } : row)),
                              )
                            }
                            placeholder="1"
                          />
                        </div>
                        <div className="min-w-0 flex-1">
                          <PriceInput
                            label="生图单价 (元/张)"
                            value={rt.priceCny}
                            onChange={(v) =>
                              setRefTiers((prev) =>
                                prev.map((row, i) => (i === idx ? { ...row, priceCny: v } : row)),
                              )
                            }
                            placeholder="0.50"
                          />
                        </div>
                        <button
                          type="button"
                          onClick={() =>
                            setRefTiers((prev) => prev.filter((_, i) => i !== idx))
                          }
                          className="mt-4 rounded p-1.5 text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500"
                          aria-label="删除参考图档位"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                <p className="mt-2 text-[11px] leading-relaxed text-neutral-400">
                  0 张参考图（文生图）按上方基础/分辨率单价计费；命中参考图张数档位时按档位单价计费，超出最高档或未设档位时按基础价 + 每张参考图加价计费。
                </p>
              </div>
            </div>
          )}

          {/* Peak / Off-Peak Time Windows */}
          <div className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/3">
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-xs font-medium text-neutral-700 dark:text-neutral-200">
                <Clock className="h-3.5 w-3.5 text-amber-500" />
                <span>峰谷时段倍率</span>
              </div>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={applyTypicalTimeWindows}
                  className="btn-secondary h-7 px-2.5 text-[11px]"
                >
                  套用峰谷模板
                </button>
                <button
                  type="button"
                  onClick={() =>
                    setTimeWindows((prev) => [
                      ...prev,
                      { label: '自定义时段', startHour: '9', endHour: '12', multiplier: '2' },
                    ])
                  }
                  className="btn-secondary h-7 px-2.5 text-[11px]"
                >
                  + 添加时段
                </button>
              </div>
            </div>
            {timeWindows.length === 0 ? (
              <p className="text-[11px] text-neutral-400">
                未配置峰谷时段时，全天 24 小时按 1.0x 原价计费。
              </p>
            ) : (
              <div className="space-y-2">
                {timeWindows.map((w, idx) => (
                  <div
                    key={idx}
                    className="grid grid-cols-12 items-end gap-2 rounded-xl border border-neutral-200/80 bg-white p-2.5 dark:border-white/8 dark:bg-[#141417]"
                  >
                    <div className="col-span-4">
                      <PriceInput
                        label="时段名称"
                        value={w.label}
                        onChange={(v) =>
                          setTimeWindows((prev) =>
                            prev.map((row, i) => (i === idx ? { ...row, label: v } : row)),
                          )
                        }
                        placeholder="上午高峰"
                      />
                    </div>
                    <div className="col-span-2">
                      <PriceInput
                        label="起 (0-23)"
                        value={w.startHour}
                        onChange={(v) =>
                          setTimeWindows((prev) =>
                            prev.map((row, i) => (i === idx ? { ...row, startHour: v } : row)),
                          )
                        }
                        placeholder="9"
                      />
                    </div>
                    <div className="col-span-2">
                      <PriceInput
                        label="止 (1-24)"
                        value={w.endHour}
                        onChange={(v) =>
                          setTimeWindows((prev) =>
                            prev.map((row, i) => (i === idx ? { ...row, endHour: v } : row)),
                          )
                        }
                        placeholder="12"
                      />
                    </div>
                    <div className="col-span-3">
                      <PriceInput
                        label="倍率 (x)"
                        value={w.multiplier}
                        onChange={(v) =>
                          setTimeWindows((prev) =>
                            prev.map((row, i) => (i === idx ? { ...row, multiplier: v } : row)),
                          )
                        }
                        placeholder="2"
                      />
                    </div>
                    <div className="col-span-1 flex justify-end pb-1">
                      <button
                        type="button"
                        onClick={() => setTimeWindows((prev) => prev.filter((_, i) => i !== idx))}
                        className="rounded-lg p-1.5 text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500"
                        aria-label="删除时段"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                    <div className="col-span-full">
                      <Checkbox
                        checked={w.weekdaysOnly ?? false}
                        onChange={(weekdaysOnly) => setTimeWindows((prev) =>
                          prev.map((row, i) => (i === idx ? { ...row, weekdaysOnly } : row)),
                        )}
                        label="仅周一至周五"
                      />
                    </div>
                  </div>
                ))}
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
            <button type="button" onClick={handleSave} className="btn-primary h-9 px-4 text-xs">
              保存定价规则
            </button>
          </div>
        </div>
      </Dialog>
      <Dialog
        open={displayRule !== null}
        onClose={() => { if (!savingDisplay) setDisplayRule(null); }}
        title="原价币种"
        description={displayRule?.name?.trim() || displayRule?.model_id}
        maxWidthClass="max-w-sm"
      >
        <div className="space-y-4 text-xs">
          <SegmentedControl
            layoutId="original-price-display-currency"
            value={displayCurrency}
            onChange={(currency) => setDisplayCurrency(currency as OriginalPriceDisplay['currency'])}
            options={[{ value: 'cny', label: '人民币 ¥' }, { value: 'usd', label: '美元 $' }]}
          />
          <p className="text-neutral-500 dark:text-neutral-400">划线原价沿用定价数字，只切换货币符号。实际扣费按人民币及所设倍率计算。</p>
          <div className="flex justify-end gap-2">
            <button type="button" className="btn-secondary h-9 px-3" disabled={savingDisplay} onClick={() => setDisplayRule(null)}>取消</button>
            <button type="button" className="btn-primary h-9 px-3" disabled={savingDisplay} onClick={() => void saveOriginalPriceDisplay()}>{savingDisplay ? '保存中…' : '保存'}</button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}

function PriceInput({
  label,
  value,
  onChange,
  placeholder,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
}) {
  return (
    <div>
      <label className="mb-1 block text-[11px] font-medium text-neutral-500">{label}</label>
      <FormInput
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="input-field font-mono-num h-9 px-2.5 text-xs"
      />
    </div>
  );
}
