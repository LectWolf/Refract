import { motion } from 'framer-motion';
import { useEffect, useMemo, useState } from 'react';
import {
  Activity,
  Check,
  Copy,
  Image as ImageIcon,
  Layers,
  Search,
} from 'lucide-react';
import { getPublicCatalog } from '../lib/api';
import { formatCnyShort } from '../lib/format';
import {
  formatContextThreshold,
  formatHourWindow,
  formatMultiplierBadge,
  sortResolutionTiers,
} from '../lib/pricing';
import type { ModelPriceRule, PublicCatalog, PublicCatalogModel } from '../lib/types';
import { HoverCard } from './HoverCard';
import { ModelIcon } from './ModelIcon';
import { PlatformIcon } from './PlatformIcon';
import { SegmentedControl } from './ui/SegmentedControl';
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

function PriceComparison({ original, current, unit }: { original: number; current: number; unit?: string }) {
  return (
    <span className="font-mono-num flex flex-wrap items-baseline justify-end gap-x-2 text-right">
      {original !== current && (
        <s aria-label={`原价 ${formatCnyShort(original)}`} className="text-neutral-500 dark:text-neutral-400">
          {formatCnyShort(original)}
        </s>
      )}
      <span className="font-semibold text-emerald-700 dark:text-emerald-400">
        {formatCnyShort(current)}{unit && <span className="ml-1 text-neutral-500 dark:text-neutral-400">{unit}</span>}
      </span>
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
    <PriceComparison original={nano} current={scale(nano)} unit={unit} />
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
  compact?: boolean;
  onNotify?: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

export function ModelMarketplaceView({ compact = false, onNotify }: ModelMarketplaceViewProps) {
  const [catalog, setCatalog] = useState<PublicCatalog | null>(null);
  const [loadingCatalog, setLoadingCatalog] = useState(true);
  const [search, setSearch] = useState('');
  const [categoryFilter, setCategoryFilter] = useState<'all' | 'chat' | 'image'>('all');
  const [selectedGroupSlug, setSelectedGroupSlug] = useState<string>('');

  useEffect(() => {
    getPublicCatalog()
      .then((res) => {
        setCatalog(res);
        if (res?.groups?.length) {
          const preferred =
            res.groups.find((g) => (g.available_models?.length ?? 0) > 0) ?? res.groups[0];
          setSelectedGroupSlug((cur) => cur || preferred.slug);
        }
      })
      .catch(() => setCatalog(null))
      .finally(() => setLoadingCatalog(false));
  }, []);

  const [copiedId, setCopiedId] = useState<string | null>(null);

  const activeGroup = useMemo(
    () => (catalog?.groups ?? []).find((g) => g.slug === selectedGroupSlug) ?? null,
    [catalog, selectedGroupSlug],
  );
  const activeMultiplierRatio = activeGroup ? activeGroup.rate_multiplier_bps / 10000 : 1;

  const filteredModels = useMemo(() => {
    const list = (catalog?.models ?? []).filter(({ rule }) => rule.usage_scope !== 'upstream' &&
      (!rule.group_ids?.length || (activeGroup?.id != null && rule.group_ids.includes(activeGroup.id))));
    const availSet = activeGroup ? new Set(activeGroup.available_models ?? []) : null;
    const applicable = list.filter((m: PublicCatalogModel) => {
      if (availSet) {
        const covered = [m.model_id, ...(m.rule.model_aliases ?? [])];
        if (!covered.some((id) => availSet.has(id))) return false;
      }
      const q = search.trim().toLowerCase();
      if (q) {
        const aliasHit = (m.rule.model_aliases ?? []).some((a) => a.toLowerCase().includes(q));
        const nameHit = (m.rule.name ?? '').toLowerCase().includes(q);
        if (
          !m.model_id.toLowerCase().includes(q) &&
          !m.vendor.toLowerCase().includes(q) &&
          !aliasHit &&
          !nameHit
        ) {
          return false;
        }
      }
      if (categoryFilter === 'chat' && m.category === 'image') return false;
      if (categoryFilter === 'image' && m.category !== 'image') return false;
      return true;
    });
    const groupModels = new Set(applicable.filter(({ rule }) => rule.group_ids?.length)
      .flatMap(({ model_id, rule }) => [model_id, ...(rule.model_aliases ?? [])]));
    return applicable.filter(({ model_id, rule }) => rule.group_ids?.length || !groupModels.has(model_id));
  }, [catalog, search, categoryFilter, activeGroup]);

  const copyText = (id: string, text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopiedId(id);
      onNotify?.(`已复制模型 ID：${text}`, 'success');
      window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1600);
    }).catch(() => onNotify?.('复制失败，请重试', 'error'));
  };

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
            ]}
          />
        </div>
      </div>

      {(catalog?.groups?.length ?? 0) > 0 && (
        <div role="group" aria-label="模型分组" className="mb-6 flex flex-wrap items-center gap-2">
          {catalog!.groups.map((g) => {
            const active = selectedGroupSlug === g.slug;
            const mul = g.rate_multiplier_bps / 10000;
            const availCount = g.available_models?.length ?? 0;
            return (
              <button
                key={g.slug}
                type="button"
                onClick={() => setSelectedGroupSlug(g.slug)}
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
                  {mul === 0 ? '免费' : `${Number(mul.toFixed(2))}x`}
                </span>
                <span
                  className={`rounded px-1 text-[10px] ${
                    availCount === 0
                      ? 'bg-neutral-200/70 text-neutral-400 dark:bg-white/6 dark:text-neutral-500'
                      : 'bg-black/8 dark:bg-white/10'
                  }`}
                >
                  {availCount}
                </span>
              </button>
            );
          })}
        </div>
      )}

      {filteredModels.length === 0 ? (
        <div className="surface-card rounded-2xl p-10 text-center text-xs text-neutral-500 dark:text-neutral-400">
          {activeGroup && (activeGroup.available_models?.length ?? 0) === 0
            ? `分组「${activeGroup.name}」下暂无绑定可用模型，请先在「渠道管理」中为其配置上游渠道并同步模型。`
            : '当前没有匹配的已启用定价模型。'}
        </div>
      ) : (
        <div key={selectedGroupSlug} className="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-3">
          {filteredModels.map((item, idx) => (
            <motion.div
              key={item.rule.id || item.model_id}
              initial={{ opacity: 0, y: 10 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.24, delay: Math.min(idx * 0.04, 0.25) }}
              className="surface-card flex flex-col justify-between rounded-2xl p-5 transition hover:-translate-y-0.5"
            >
              <div>
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2">
                      <VendorBadge vendor={item.vendor} />
                      <span className="inline-flex items-center gap-1 text-[11px] text-neutral-400">
                        {item.category === 'image' ? (
                          <ImageIcon className="h-3 w-3" />
                        ) : (
                          <Activity className="h-3 w-3" />
                        )}
                        {item.category === 'image' ? '生图' : '文本/多模态'}
                      </span>
                    </div>
                    <h3 className="mt-2.5 flex items-center gap-2 truncate text-base font-semibold text-neutral-900 dark:text-white">
                      <ModelIcon model={item.model_id} size={18} />
                      <span className="truncate">{item.rule.name?.trim() || item.model_id}</span>
                    </h3>
                    <div className="mt-1.5 flex flex-wrap gap-1">
                      {[item.model_id, ...(item.rule.model_aliases ?? [])].filter((id) => !activeGroup || activeGroup.available_models?.includes(id)).map((alias) => (
                        <button
                          type="button"
                          key={alias}
                          onClick={() => copyText(`alias-${item.model_id}-${alias}`, alias)}
                          aria-label={`复制模型 ID ${alias}`}
                          className="font-mono-num min-w-0 max-w-full rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-left text-[10px] wrap-anywhere text-neutral-500 transition hover:border-emerald-500/50 hover:text-emerald-700 dark:border-white/10 dark:bg-white/5 dark:text-neutral-400 dark:hover:text-emerald-300"
                        >
                          {alias}
                          {copiedId === `alias-${item.model_id}-${alias}` && <Check className="ml-1 inline h-3 w-3 text-emerald-500" />}
                        </button>
                      ))}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => copyText(`model-${item.model_id}`, item.model_id)}
                    aria-label="复制模型 ID"
                    className="rounded-lg p-1.5 text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-800 dark:hover:bg-white/8 dark:hover:text-neutral-100"
                  >
                    {copiedId === `model-${item.model_id}` ? (
                      <Check className="h-3.5 w-3.5 text-emerald-500" />
                    ) : (
                      <Copy className="h-3.5 w-3.5" />
                    )}
                  </button>
                </div>
              </div>

              <div className="mt-4">
                <ModelPriceSummary rule={item.rule} multiplierRatio={activeMultiplierRatio} />
              </div>
            </motion.div>
          ))}
        </div>
      )}
    </div>
  );
}
