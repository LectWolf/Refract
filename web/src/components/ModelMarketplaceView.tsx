import { copyTextToClipboard } from '../lib/clipboard';
import { PriceComparison } from './PriceComparison';
import { motion } from 'framer-motion';
import { useEffect, useMemo, useState } from 'react';
import {
  Activity,
  Check,
  Database,
  Image as ImageIcon,
  Layers,
  Search,
} from 'lucide-react';
import {
  getMarketplacePerformance, getModelTokenEstimates, getPublicCatalog, getUserModelCatalog,
  type GroupModelTokenEstimates, type MarketplacePerformance,
} from '../lib/api';
import { formatCnyShort } from '../lib/format';
import {
  formatContextThreshold,
  formatHourWindow,
  formatMultiplierBadge,
  sortResolutionTiers,
} from '../lib/pricing';
import type { ModelPriceRule, PublicCatalog } from '../lib/types';
import { availableCatalogGroups } from '../lib/publicSite';
import { HoverCard } from './HoverCard';
import { MarketplacePerformanceStrip, ModelPerformanceDetails } from './MarketplacePerformance';
import { ModelIcon } from './ModelIcon';
import { ModelProtocolBadges } from './ModelProtocolBadges';
import { Tooltip } from './ui/Tooltip';
import { Dialog } from './ui/Dialog';
import { PlatformIcon } from './PlatformIcon';
import { SegmentedControl } from './ui/SegmentedControl';
import { Select } from './ui/Select';
import { LoadingSkeleton } from './ui/LoadingSkeleton';
import { FormInput } from './ui/FormField';

function VendorBadge({ vendor }: { vendor: string }) {
  const styles: Record<string, string> = {
    openai: 'border-emerald-500/25 bg-emerald-500/8 text-emerald-700 dark:text-emerald-300',
    anthropic: 'border-amber-500/25 bg-amber-500/8 text-amber-700 dark:text-amber-300',
    google: 'border-sky-500/25 bg-sky-500/8 text-sky-700 dark:text-sky-300',
    deepseek: 'border-indigo-500/25 bg-indigo-500/8 text-indigo-700 dark:text-indigo-300',
  };
  const labelMap: Record<string, string> = {
    openai: 'OpenAI',
    anthropic: 'Anthropic',
    google: 'Google',
    deepseek: 'DeepSeek',
    refract: 'Refract',
  };
  const cls =
    styles[vendor] ||
    'border-neutral-200 bg-neutral-100 text-neutral-700 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300';
  return (
    <span className={`inline-flex items-center rounded-md border px-2 py-0.5 text-[11px] font-medium ${cls}`}>
      {labelMap[vendor] || vendor}
    </span>
  );
}

export function ModelPriceSummary({
  rule,
  multiplierRatio = 1,
}: {
  rule: ModelPriceRule;
  multiplierRatio?: number;
}) {
  const scale = (nano: number) => Math.round(nano * multiplierRatio);
  const compare = (nano: number, unit?: string) => (
    <PriceComparison original={nano} current={scale(nano)} unit={unit} originalDisplay={rule.original_price_display} />
  );
  if (rule.mode.mode === 'per_token') {
    const t = rule.mode;
    return (
      <HoverCard
        align="left"
        widthClass="w-72"
        className="w-full"
        trigger={
          <div className="flex w-full items-center justify-between gap-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 py-2 text-xs transition hover:border-emerald-500/50 dark:border-white/8 dark:bg-[#16161A] dark:hover:border-emerald-500/50">
            <div className="whitespace-nowrap">
              <span className="text-neutral-500 dark:text-neutral-400">输入 </span>
              <span className="font-mono-num font-semibold text-neutral-900 dark:text-white">
                {formatCnyShort(scale(t.input_per_m_nano))}
              </span>
              <span className="text-neutral-400">/M</span>
            </div>
            <div className="h-3 w-px shrink-0 bg-neutral-200 dark:bg-white/10" />
            <div className="whitespace-nowrap">
              <span className="text-neutral-500 dark:text-neutral-400">输出 </span>
              <span className="font-mono-num font-semibold text-neutral-900 dark:text-white">
                {formatCnyShort(scale(t.output_per_m_nano))}
              </span>
              <span className="text-neutral-400">/M</span>
            </div>
          </div>
        }
      >
        <div className="space-y-2">
          <div className="flex items-center justify-between border-b border-neutral-200/80 pb-1.5 dark:border-white/10">
            <span className="font-semibold text-neutral-900 dark:text-white">
              Token 单价
            </span>
            <span className="text-[11px] text-neutral-400">每百万 Tokens</span>
          </div>
          <div className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-1.5 text-[11px]">
            <span className="text-neutral-500 dark:text-neutral-400">标准输入</span>
            {compare(t.input_per_m_nano)}
            <span className="text-neutral-500 dark:text-neutral-400">缓存命中读取</span>
            {compare(t.cache_read_per_m_nano)}
            <span className="text-neutral-500 dark:text-neutral-400">5 分钟缓存写入</span>
            {compare(t.cache_write_5m_per_m_nano)}
            <span className="text-neutral-500 dark:text-neutral-400">1 小时缓存写入</span>
            {compare(t.cache_write_1h_per_m_nano)}
            <span className="text-neutral-500 dark:text-neutral-400">输出生成</span>
            {compare(t.output_per_m_nano)}
            {t.reasoning_per_m_nano != null && (
              <>
                <span className="text-neutral-500 dark:text-neutral-400">思考链输出</span>
                {compare(t.reasoning_per_m_nano)}
              </>
            )}
          </div>
          {(rule.context_tiers?.length ?? 0) > 0 && (
            <div className="space-y-1 border-t border-neutral-200/80 pt-1.5 text-[11px] dark:border-white/10">
              <div className="font-semibold text-indigo-600 dark:text-indigo-300">长上下文阶梯</div>
              {rule.context_tiers!.map((ct, idx) => (
                <div key={idx} className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5">
                  <span className="text-neutral-500">≥ {formatContextThreshold(ct.min_prompt_tokens)}</span>
                  <span />
                  <span className="text-neutral-500">输入</span>
                  {compare(ct.token_price.input_per_m_nano)}
                  <span className="text-neutral-500">输出</span>
                  {compare(ct.token_price.output_per_m_nano)}
                </div>
              ))}
            </div>
          )}
          {(rule.time_windows?.length ?? 0) > 0 && (
            <div className="space-y-1 border-t border-neutral-200/80 pt-1.5 text-[11px] dark:border-white/10">
              <div className="font-semibold text-amber-600 dark:text-amber-300">峰谷时段倍率 (UTC+8)</div>
              {rule.time_windows!.map((w, idx) => (
                <div key={idx} className="flex justify-between">
                  <span className="text-neutral-500">
                    {w.label} ({w.weekdays_only ? '周一至周五 ' : ''}{formatHourWindow(w.start_hour, w.end_hour)})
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
  }

  if (rule.mode.mode === 'per_image') {
    const img = rule.mode;
    const sortedTiers = sortResolutionTiers(img.tier_overrides);
    const refEntries = Object.entries(img.ref_image_overrides ?? {})
      .map(([k, v]) => ({ count: Number(k), nano: v }))
      .filter((x) => Number.isFinite(x.count) && x.count > 0)
      .sort((a, b) => a.count - b.count);
    const extraRefNano = img.extra_per_ref_image_nano ?? 0;
    return (
      <HoverCard
        align="left"
        widthClass="w-64"
        className="w-full"
        trigger={
          <div className="flex w-full items-center justify-between gap-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 py-2 text-xs transition hover:border-emerald-500/50 dark:border-white/8 dark:bg-[#16161A] dark:hover:border-emerald-500/50">
            {sortedTiers.length > 0 || refEntries.length > 0 || extraRefNano > 0 ? (
              <div className="flex flex-wrap items-center gap-1.5">
                {sortedTiers.length > 0 ? (
                  sortedTiers.map((t) => (
                    <span
                      key={t.key}
                      className="font-mono-num inline-flex items-center gap-1 rounded-md bg-white px-1.5 py-0.5 text-[11px] dark:bg-white/6"
                    >
                      <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                        {t.label}
                      </span>
                      <span className="text-neutral-800 dark:text-neutral-100">
                        {formatCnyShort(scale(t.nano))}
                      </span>
                    </span>
                  ))
                ) : (
                  <span className="font-mono-num inline-flex items-center gap-1 rounded-md bg-white px-1.5 py-0.5 text-[11px] dark:bg-white/6">
                    <span className="font-semibold text-emerald-600 dark:text-emerald-400">默认</span>
                    <span className="text-neutral-800 dark:text-neutral-100">
                      {formatCnyShort(scale(img.default_per_image_nano))}
                    </span>
                  </span>
                )}
                {refEntries.map((r) => (
                  <span
                    key={`ref-${r.count}`}
                    className="font-mono-num inline-flex items-center gap-1 rounded-md bg-violet-500/10 px-1.5 py-0.5 text-[11px] text-violet-700 dark:text-violet-300"
                  >
                    <span>{r.count}参考图</span>
                    <span className="font-semibold">{formatCnyShort(scale(r.nano))}</span>
                  </span>
                ))}
                {extraRefNano > 0 && (
                  <span className="font-mono-num inline-flex items-center rounded-md bg-violet-500/10 px-1.5 py-0.5 text-[11px] text-violet-700 dark:text-violet-300">
                    +{formatCnyShort(scale(extraRefNano))}/参考图
                  </span>
                )}
              </div>
            ) : (
              <>
                <span className="whitespace-nowrap text-neutral-500 dark:text-neutral-400">按次生图</span>
                <span className="font-mono-num whitespace-nowrap font-semibold text-neutral-900 dark:text-white">
                  {formatCnyShort(scale(img.default_per_image_nano))} / 张
                </span>
              </>
            )}
          </div>
        }
      >
        <div className="space-y-2">
          <div className="border-b border-neutral-200/80 pb-1.5 font-semibold text-neutral-900 dark:border-white/10 dark:text-white">
            生图单价
          </div>
          <div className="space-y-1 text-[11px]">
            <div className="flex justify-between">
              <span className="text-neutral-500 dark:text-neutral-400">保底默认单价</span>
              {compare(img.default_per_image_nano, '/ 张')}
            </div>
            {sortedTiers.map((tier) => (
              <div key={tier.key} className="flex justify-between">
                <span className="font-mono-num text-neutral-500 dark:text-neutral-400">
                  {tier.label} {tier.rangeHint ? `(${tier.rangeHint})` : ''}
                </span>
                {compare(tier.nano, '/ 张')}
              </div>
            ))}
          </div>
          {(refEntries.length > 0 || extraRefNano > 0) && (
            <div className="space-y-1 border-t border-neutral-200/80 pt-1.5 text-[11px] dark:border-white/10">
              <div className="font-semibold text-violet-600 dark:text-violet-300">图生图参考图计费</div>
              {refEntries.map((r) => (
                <div key={`tip-ref-${r.count}`} className="flex justify-between">
                  <span className="text-neutral-500 dark:text-neutral-400">传入 {r.count} 张参考图</span>
                  {compare(r.nano, '/ 张')}
                </div>
              ))}
              {extraRefNano > 0 && (
                <div className="flex justify-between">
                  <span className="text-neutral-500 dark:text-neutral-400">每张参考图加价</span>
                  {compare(extraRefNano, '/ 张')}
                </div>
              )}
            </div>
          )}
          {(rule.time_windows?.length ?? 0) > 0 && (
            <div className="space-y-1 border-t border-neutral-200/80 pt-1.5 text-[11px] dark:border-white/10">
              <div className="font-semibold text-amber-600 dark:text-amber-300">峰谷时段倍率 (UTC+8)</div>
              {rule.time_windows!.map((w, idx) => (
                <div key={idx} className="flex justify-between">
                  <span className="text-neutral-500">
                    {w.label} ({w.weekdays_only ? '周一至周五 ' : ''}{formatHourWindow(w.start_hour, w.end_hour)})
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
  }

  const hy = rule.mode;
  return (
    <HoverCard
      className="w-full"
      trigger={
        <div className="font-mono-num w-full rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 py-2 text-xs dark:border-white/8 dark:bg-[#16161A]">
          {formatCnyShort(scale(hy.token.input_per_m_nano))}/M +{' '}
          {formatCnyShort(scale(hy.image.default_per_image_nano))}/图
        </div>
      }
    >
      <div className="space-y-1.5 text-[11px]">
        <div className="flex justify-between gap-2"><span>标准输入</span>{compare(hy.token.input_per_m_nano, '/M')}</div>
        <div className="flex justify-between gap-2"><span>输出生成</span>{compare(hy.token.output_per_m_nano, '/M')}</div>
        <div className="flex justify-between gap-2"><span>默认生图</span>{compare(hy.image.default_per_image_nano, '/ 张')}</div>
      </div>
    </HoverCard>
  );
}

interface ModelMarketplaceViewProps {
  accountId?: string;
  compact?: boolean;
  onNotify?: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

const tokenEstimateFormat = new Intl.NumberFormat('zh-CN', { maximumSignificantDigits: 3 });

export function ModelMarketplaceView({ accountId, compact = false, onNotify }: ModelMarketplaceViewProps) {
  const [catalog, setCatalog] = useState<PublicCatalog | null>(null);
  const [loadingCatalog, setLoadingCatalog] = useState(true);
  const [search, setSearch] = useState('');
  const [categoryFilter, setCategoryFilter] = useState<'all' | 'chat' | 'image' | 'embedding'>('all');
  const [selectedGroupSlug, setSelectedGroupSlug] = useState<string>('');
  const [tokenEstimates, setTokenEstimates] = useState<GroupModelTokenEstimates>({});
  const [performance, setPerformance] = useState<{ groupId: string; data: MarketplacePerformance }>();
  const [performanceModel, setPerformanceModel] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    const request = accountId
      ? getUserModelCatalog(controller.signal).catch(() => getPublicCatalog())
      : getPublicCatalog();
    request
      .then((res) => {
        if (controller.signal.aborted) return;
        setCatalog(res);
        const groups = availableCatalogGroups(res);
        const requested = new URLSearchParams(window.location.search).get('group');
        const preferred = groups.find((group) => group.slug === requested) ?? groups[0];
        setSelectedGroupSlug(preferred?.slug ?? '');
      })
      .catch(() => { if (!controller.signal.aborted) setCatalog(null); })
      .finally(() => { if (!controller.signal.aborted) setLoadingCatalog(false); });
    return () => controller.abort();
  }, [accountId]);

  useEffect(() => {
    if (!catalog) return;
    const controller = new AbortController();
    void getModelTokenEstimates(controller.signal)
      .then(({ items }) => {
        if (!controller.signal.aborted) setTokenEstimates(items);
      })
      .catch(() => {});
    return () => controller.abort();
  }, [catalog]);

  const [copiedId, setCopiedId] = useState<string | null>(null);

  const groups = useMemo(() => availableCatalogGroups(catalog), [catalog]);
  const activeGroup = useMemo(
    () => groups.find((g) => g.slug === selectedGroupSlug) ?? null,
    [groups, selectedGroupSlug],
  );
  const activeMultiplierRatio = activeGroup ? activeGroup.rate_multiplier_bps / 10000 : 1;
  const activeTokenEstimates = activeGroup?.id ? tokenEstimates[activeGroup.id] : undefined;
  const activePerformance = performance?.groupId === activeGroup?.id ? performance?.data : undefined;
  const selectedPerformance = performanceModel ? activePerformance?.models[performanceModel] : undefined;

  useEffect(() => {
    const groupId = activeGroup?.visibility === 'exclusive' ? undefined : activeGroup?.id;
    if (!groupId) return;
    const controller = new AbortController();
    void getMarketplacePerformance(groupId, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) setPerformance({ groupId, data });
      })
      .catch(() => {});
    return () => controller.abort();
  }, [activeGroup?.id, activeGroup?.visibility]);

  const filteredModels = useMemo(() => {
    if (!activeGroup) return [];
    const priced = (catalog?.models ?? []).filter(({ rule }) => rule.usage_scope !== 'upstream' &&
      (!rule.group_ids?.length || (activeGroup?.id != null && rule.group_ids.includes(activeGroup.id))));
    const groupModels = new Set(priced.filter(({ rule }) => rule.group_ids?.length)
      .flatMap(({ model_id, rule }) => [model_id, ...(rule.model_aliases ?? [])]));
    const list = [
      ...priced.filter(({ model_id, rule }) => rule.group_ids?.length || !groupModels.has(model_id)),
      ...(activeGroup?.unpriced_models ?? []).map((model) => ({ ...model, rule: null })),
    ];
    const available = activeGroup ? new Set(activeGroup.available_models ?? []) : null;
    const query = search.trim().toLowerCase();
    return list.flatMap((item) => {
      const ids = [...new Set([item.model_id, ...(item.rule?.model_aliases ?? [])])]
        .filter((id) => !available || available.has(id));
      if (ids.length === 0) return [];
      const entries = ids.map((id) => ({ id, protocols: activeGroup?.model_protocols?.[id] ?? [] }));
      const vectorOnly = entries.every(({ protocols }) => protocols.length > 0
        && protocols.every((protocol) => protocol.endpoint === 'embeddings'));
      const category = vectorOnly ? 'embedding' : item.category;
      const matches = [item.model_id, item.rule?.name ?? '', item.vendor, ...ids]
        .some((value) => value.toLowerCase().includes(query));
      if (!matches || (categoryFilter === 'chat' && ['image', 'embedding'].includes(category))
        || (categoryFilter !== 'all' && categoryFilter !== 'chat' && categoryFilter !== category)) return [];
      return [{ ...item, category, entries }];
    });
  }, [catalog, search, categoryFilter, activeGroup]);

  const copyText = async (id: string, text: string) => {
    if (!await copyTextToClipboard(text, () => onNotify?.('复制失败，请重试', 'error'))) return;
    setCopiedId(id);
    onNotify?.(`已复制模型 ID：${text}`, 'success');
    window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1600);
  };

  function selectGroup(slug: string) {
    setSelectedGroupSlug(slug);
    setPerformanceModel(null);
  }

  if (loadingCatalog) return <LoadingSkeleton layout="cards" label="正在加载模型广场" />;

  return (
    <div className={compact ? 'space-y-5' : ''}>
      <div
        className={
          compact
            ? 'surface-card flex flex-col justify-between gap-4 rounded-2xl p-5 sm:flex-row sm:items-center'
            : 'mb-6 flex flex-col justify-between gap-4 sm:flex-row sm:items-end'
        }
      >
        <div>
          <div className="flex items-center gap-2 text-xs font-medium text-emerald-600 dark:text-emerald-400">
            <Layers className="h-3.5 w-3.5" />
            <span>实时模型广场</span>
          </div>
          <h2
            className={
              compact
                ? 'mt-1 text-base font-semibold text-neutral-900 dark:text-white'
                : 'mt-1 text-2xl font-bold tracking-tight text-neutral-900 dark:text-white'
            }
          >
            模型目录与分组最终定价
          </h2>
          <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
            悬停价格胶囊可查看 5 维缓存、峰谷倍率及长上下文详情；切换分组可查看该分组可用模型及折后最终价。
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
            <FormInput
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索模型名 / 厂商..."
              className="input-field h-9 w-52 pr-3 pl-8 text-xs"
            />
          </div>
          <SegmentedControl
            layoutId={compact ? 'console-cat-filter' : 'landing-cat-filter'}
            size="sm"
            value={categoryFilter}
            onChange={(v) => setCategoryFilter(v as typeof categoryFilter)}
            options={[
              { value: 'all', label: '全部' },
              { value: 'chat', label: '对话推理' },
              { value: 'image', label: '图像生成' },
              { value: 'embedding', label: '向量' },
            ]}
          />
        </div>
      </div>

      {groups.length > 0 && (
        <>
        <div className="mb-4 md:hidden">
          <Select
            value={selectedGroupSlug}
            onChange={selectGroup}
            ariaLabel="模型分组"
            prefix="分组"
            searchable
            searchPlaceholder="搜索分组"
            options={groups.map((group) => ({
              value: group.slug,
              label: group.name,
              desc: `${formatMultiplierBadge(group.rate_multiplier_bps)} · ${group.available_models?.length ?? 0} 个模型`,
              icon: <PlatformIcon platform={group.category} size={14} />,
            }))}
          />
        </div>
        <div role="group" aria-label="模型分组" className="mb-5 hidden flex-wrap items-center gap-2 md:flex">
          {groups.map((g) => {
            const active = selectedGroupSlug === g.slug;
            const availCount = g.available_models?.length ?? 0;
            return (
              <button
                key={g.slug}
                type="button"
                onClick={() => selectGroup(g.slug)}
                aria-pressed={active}
                className={`inline-flex max-w-full items-center gap-1.5 rounded-full border px-3 py-1 text-xs font-medium transition ${
                  active
                    ? 'border-emerald-500/50 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                    : 'border-neutral-200/80 bg-white text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300'
                }`}
              >
                <PlatformIcon platform={g.category} size={12} />
                <span className="min-w-0 wrap-anywhere">{g.name}</span>
                <span className="font-mono-num shrink-0 text-[10px] opacity-80">
                  {formatMultiplierBadge(g.rate_multiplier_bps)}
                </span>
                <span className="rounded bg-black/8 px-1 text-[10px] dark:bg-white/10">
                  {availCount}
                </span>
              </button>
            );
          })}
        </div>
        </>
      )}

      {activeGroup && activePerformance && (
        <MarketplacePerformanceStrip name={activeGroup.name} data={activePerformance} />
      )}

      {filteredModels.length === 0 ? (
        <div className="surface-card rounded-2xl p-10 text-center text-xs text-neutral-500 dark:text-neutral-400">
          {!catalog ? '暂时无法加载模型广场，请稍后重试。' : groups.length === 0 ? '暂无可用模型。' : '当前没有匹配的模型。'}
        </div>
      ) : (
        <div key={selectedGroupSlug} className="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-3">
          {filteredModels.map((item, idx) => (
            <motion.div
              key={item.rule?.id || item.model_id}
              initial={{ opacity: 0, y: 10 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.24, delay: Math.min(idx * 0.04, 0.25) }}
              className="surface-card flex flex-col justify-between rounded-2xl p-5 transition hover:-translate-y-0.5"
            >
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <VendorBadge vendor={item.vendor} />
                  <span className="inline-flex items-center gap-1 text-[11px] text-neutral-500 dark:text-neutral-400">
                    {item.category === 'image' ? <ImageIcon className="h-3 w-3" />
                      : item.category === 'embedding' ? <Database className="h-3 w-3" />
                        : <Activity className="h-3 w-3" />}
                    {item.category === 'image' ? '生图' : item.category === 'embedding' ? '向量' : '文本/多模态'}
                  </span>
                </div>
                <h3 className="mt-2.5 flex items-center gap-2 text-base font-semibold text-neutral-900 dark:text-white">
                  <ModelIcon model={item.model_id} size={18} />
                  <span className="min-w-0 wrap-anywhere">{item.rule?.name?.trim() || item.model_id}</span>
                </h3>
                <div className="mt-2 flex flex-wrap gap-1.5">
                  {item.entries.map(({ id, protocols }) => {
                    const copyId = `${item.rule?.id ?? item.model_id}-${id}`;
                    const estimate = activeTokenEstimates && Object.hasOwn(activeTokenEstimates, id) ? activeTokenEstimates[id] : undefined;
                    const metrics = activePerformance && Object.hasOwn(activePerformance.models, id) ? activePerformance.models[id] : undefined;
                    return (
                      <div key={id} className="inline-flex max-w-full items-stretch overflow-hidden rounded-md border border-neutral-200/80 bg-neutral-50 dark:border-white/10 dark:bg-white/5">
                        <Tooltip
                          className="min-w-0"
                          disabled={protocols.length === 0 && !estimate && !metrics}
                          content={
                            <div className="space-y-1.5">
                              {protocols.length > 0 && <ModelProtocolBadges items={protocols} />}
                              {estimate && (
                                <div>
                                  <div className="font-semibold">¥1 ≈ {tokenEstimateFormat.format(estimate.million_tokens_per_yuan)} M Token</div>
                                  <div className="text-neutral-500 dark:text-neutral-400">近 7 天 · {estimate.requests.toLocaleString('zh-CN')} 次付费请求</div>
                                </div>
                              )}
                              {metrics && (
                                <div className="min-w-[148px] border-t border-neutral-200/80 pt-1.5 first:border-0 first:pt-0 dark:border-white/10">
                                  <ModelPerformanceDetails performance={metrics} cacheThreshold={activePerformance?.cache_threshold ?? 0} />
                                </div>
                              )}
                            </div>
                          }
                        >
                          <button
                            type="button"
                            onClick={() => copyText(copyId, id)}
                            aria-label={`复制模型 ID ${id}`}
                            className="font-mono-num min-w-0 px-1.5 py-1 text-left text-[10px] wrap-anywhere text-neutral-500 transition hover:text-emerald-700 dark:text-neutral-400 dark:hover:text-emerald-300"
                          >
                            {id}
                            {copiedId === copyId && <Check className="ml-1 inline h-3 w-3 text-emerald-500" />}
                          </button>
                        </Tooltip>
                        {metrics && (
                          <button
                            type="button"
                            aria-label={`查看 ${id} 运行数据`}
                            onClick={() => setPerformanceModel(id)}
                            className="flex shrink-0 items-center border-l border-neutral-200/80 px-2 text-emerald-700 dark:border-white/10 dark:text-emerald-400 md:hidden"
                          >
                            <Activity className="h-3 w-3" />
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>

              <div className="mt-4">
                {item.rule ? <ModelPriceSummary rule={item.rule} multiplierRatio={activeMultiplierRatio} />
                  : <span className="text-xs text-neutral-500 dark:text-neutral-400">免费</span>}
              </div>
            </motion.div>
          ))}
        </div>
      )}
      <Dialog open={Boolean(selectedPerformance)} onClose={() => setPerformanceModel(null)} title="模型运行数据"
        description={performanceModel ?? undefined}>
        {selectedPerformance && <ModelPerformanceDetails performance={selectedPerformance} cacheThreshold={activePerformance?.cache_threshold ?? 0} />}
      </Dialog>
    </div>
  );
}
