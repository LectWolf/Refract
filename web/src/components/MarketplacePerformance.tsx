import { Activity, Clock3 } from 'lucide-react';
import type { MarketplacePerformance, ModelPerformance, PerformanceMetric } from '../lib/api';
import { formatDuration } from '../lib/format';
import { Tooltip } from './ui/Tooltip';

const percentage = new Intl.NumberFormat('zh-CN', {
  style: 'percent',
  maximumFractionDigits: 1,
});

function metricEntries(performance: ModelPerformance) {
  const latencyTitle = performance.latency?.kind === 'image'
    ? '生图耗时中位数'
    : performance.latency?.kind === 'embedding' ? '响应耗时中位数' : '首字中位数';
  return [
    { key: 'success', label: '成功率', metric: performance.success, format: percentage.format },
    { key: 'cache', label: '缓存命中', metric: performance.cache, format: percentage.format },
    { key: 'latency', label: latencyTitle, metric: performance.latency, format: formatDuration },
  ];
}

function formatValue(metric: PerformanceMetric, format: (value: number) => string) {
  return `${metric.window === '7d' ? '≈' : ''}${format(metric.value)}`;
}

function formatSample(metric: PerformanceMetric | null) {
  if (!metric) return '样本不足';
  return `${metric.window === '24h' ? '近 24 小时' : '近 7 天参考'} · ${metric.samples.toLocaleString('zh-CN')} 次`;
}

export function ModelPerformanceDetails({ performance, cacheThreshold }: {
  performance: ModelPerformance;
  cacheThreshold: number;
}) {
  return (
    <div className="space-y-2">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 gap-y-1.5">
        {metricEntries(performance).map(({ key, label, metric, format }) => (
          <div key={key} className="contents">
            <div>
              <div className="font-medium text-neutral-800 dark:text-neutral-100">{label}</div>
              <div className="text-[10px] text-neutral-500 dark:text-neutral-400">{formatSample(metric)}</div>
            </div>
            <div className="font-mono-num self-start font-semibold text-neutral-900 dark:text-neutral-100">
              {metric ? formatValue(metric, format) : '—'}
            </div>
          </div>
        ))}
      </div>
      {cacheThreshold > 0 && <div className="text-[10px] text-neutral-500 dark:text-neutral-400">缓存仅统计命中率 ≥ {cacheThreshold}% 的请求</div>}
    </div>
  );
}

export function MarketplacePerformanceStrip({ name, data }: { name: string; data: MarketplacePerformance }) {
  const sampledAt = new Date(data.sampled_at);
  const timeLabel = sampledAt.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
  const trendSize = data.trend.length;

  return (
    <section
      aria-label={`${name}运行摘要`}
      className="mb-5 grid min-w-0 gap-3.5 rounded-2xl border border-neutral-200/85 bg-neutral-50/75 px-4 py-3.5 dark:border-white/10 dark:bg-white/[0.025] lg:grid-cols-[minmax(125px,0.6fr)_minmax(430px,2fr)_minmax(174px,0.7fr)] lg:items-center lg:gap-5"
    >
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <div>
          <div className="flex items-center gap-1.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
            <Activity className="h-3.5 w-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
            分组运行摘要
          </div>
          <div className="mt-1 break-words text-[11px] text-neutral-500 [overflow-wrap:anywhere] dark:text-neutral-400">{name}</div>
        </div>
        <span className="inline-flex items-center gap-1 text-[10px] text-neutral-500 dark:text-neutral-400">
          <Clock3 className="h-3 w-3" />
          <time dateTime={data.sampled_at} title={sampledAt.toLocaleString('zh-CN')}>{timeLabel} 更新</time>
        </span>
      </div>

      <dl className="grid min-w-0 grid-cols-3 divide-x divide-neutral-200/75 rounded-xl border border-neutral-200/75 bg-white/65 py-2.5 dark:divide-white/8 dark:border-white/8 dark:bg-black/15">
        {metricEntries(data.group).map(({ key, label, metric, format }) => (
          <div key={key} className="min-w-0 px-2.5 sm:px-4">
            <dt className="text-[10px] font-medium text-neutral-500 dark:text-neutral-400">{label}</dt>
            <dd className="font-mono-num mt-1 text-sm font-semibold leading-none text-neutral-900 [overflow-wrap:anywhere] dark:text-neutral-50 sm:text-base">
              {metric ? formatValue(metric, format) : '—'}
            </dd>
            <div className="mt-1 text-[9px] leading-relaxed text-neutral-500 dark:text-neutral-400 sm:text-[10px]">{formatSample(metric)}</div>
          </div>
        ))}
      </dl>

      <div className="min-w-0">
        <div className="mb-1.5 flex items-center justify-between gap-2 text-[10px] text-neutral-500 dark:text-neutral-400">
          <span>近 24 小时请求表现</span>
          <span>每格 1 小时</span>
        </div>
        <div className="grid gap-0.5" style={{ gridTemplateColumns: `repeat(${Math.max(trendSize, 1)}, minmax(0, 1fr))` }}>
          {data.trend.map(({ requests, successes }, index) => {
            const rate = requests ? successes / requests : null;
            const tone = rate == null ? 'bg-neutral-200 dark:bg-white/9'
              : rate <= 0.1 ? 'bg-rose-500/75'
                : rate < 0.5 ? 'bg-amber-500/75'
                  : rate < 0.9 ? 'bg-emerald-500/40' : 'bg-emerald-500/80';
            const start = new Date(sampledAt.getTime() - (trendSize - index) * 3_600_000);
            return (
              <Tooltip
                key={index}
                className="flex min-w-0"
                content={`${start.toLocaleString('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false })} 起 · ${rate == null ? '暂无样本' : `${successes}/${requests} 成功`}`}
              >
                <span className={`h-4 w-full rounded-[3px] ${tone}`} />
              </Tooltip>
            );
          })}
        </div>
      </div>
    </section>
  );
}
