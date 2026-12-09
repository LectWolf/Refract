import { useEffect, useState } from 'react';
import { getSelfAccountStats, normalizeErrorMessage } from '../lib/api';
import { formatCompactTokens, formatDuration } from '../lib/format';
import type { SelfAccountStatsRange, SelfAccountUsageStats } from '../lib/types';
import { Dialog } from './ui/Dialog';
import { LoadingSkeleton } from './ui/LoadingSkeleton';
import { SegmentedControl } from './ui/SegmentedControl';
import { Tooltip } from './ui/Tooltip';

const ranges: { value: SelfAccountStatsRange; label: string }[] = [
  { value: '90m', label: '90 分钟' },
  { value: '24h', label: '24 小时' },
  { value: '7d', label: '7 天' },
];

export function SelfAccountStatsDialog({
  id,
  name,
  onClose,
}: {
  id: string;
  name: string;
  onClose: () => void;
}) {
  const [range, setRange] = useState<SelfAccountStatsRange>('90m');
  const [data, setData] = useState<SelfAccountUsageStats | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    const controller = new AbortController();
    setData(null);
    setError('');
    getSelfAccountStats(id, range, controller.signal).then(
      (result) => { if (!controller.signal.aborted) setData(result); },
      (err: Error) => { if (!controller.signal.aborted) setError(normalizeErrorMessage(err.message)); },
    );
    return () => controller.abort();
  }, [id, range]);

  const stats = data?.windows[range];
  const figures = stats ? [
    ['请求', stats.requests.toLocaleString()],
    ['成功率', stats.requests ? `${stats.success_rate.toFixed(1)}%` : '—'],
    ['缓存命中率', stats.ok_requests ? `${(stats.cache_hit_rate * 100).toFixed(1)}%` : '—'],
    ['平均首字', formatDuration(stats.avg_ttft_ms)],
    ['Token', formatCompactTokens(stats.total_tokens)],
    ['缓存读取', formatCompactTokens(stats.cache_read_tokens)],
    ['缓存写入', formatCompactTokens(stats.cache_write_tokens)],
  ] : [];

  return (
    <Dialog open onClose={onClose} title={`${name} · 使用数据`} maxWidthClass="max-w-2xl">
      <div className="space-y-4 overflow-y-auto">
        <SegmentedControl
          layoutId="self-account-stats-range"
          size="sm"
          value={range}
          onChange={(value) => setRange(value as SelfAccountStatsRange)}
          options={ranges}
        />
        {error ? (
          <p className="py-6 text-center text-xs text-rose-500">{error}</p>
        ) : !data ? (
          <LoadingSkeleton layout="dialog" label="正在加载使用数据" />
        ) : (
          <>
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              {figures.map(([label, value]) => (
                <div key={label} className="surface-subtle rounded-xl px-3 py-2.5">
                  <div className="text-[11px] text-neutral-500 dark:text-neutral-400">{label}</div>
                  <div className="font-mono-num mt-1 text-base font-semibold">{value}</div>
                </div>
              ))}
            </div>
            <div className="surface-subtle rounded-xl px-3 py-3">
              <h5 className="mb-2 text-xs font-semibold">分时成功率</h5>
              <div className="flex h-9 items-end gap-1">
                {data.buckets.map((bucket) => {
                  const rate = bucket.total ? bucket.success / bucket.total : null;
                  const time = new Date(bucket.start_at).toLocaleString('zh-CN', {
                    month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
                  });
                  const detail = rate == null ? '无请求' : `${bucket.success}/${bucket.total} 成功 · 首字 ${formatDuration(bucket.avg_ttft_ms)}`;
                  const tone = rate == null ? 'bg-neutral-200 dark:bg-white/15' : rate >= 0.95 ? 'bg-emerald-500' : rate >= 0.8 ? 'bg-amber-500' : 'bg-rose-500';
                  return (
                    <Tooltip key={bucket.start_at} content={`${time} · ${detail}`} className="min-w-0 flex-1">
                      <span className={`block w-full rounded-xs ${tone}`} style={{ height: rate == null ? 5 : Math.max(9, 36 * rate) }} />
                    </Tooltip>
                  );
                })}
              </div>
              <div className="mt-1.5 flex justify-between text-[10px] text-neutral-400">
                <span>较早</span><span>现在</span>
              </div>
            </div>
            {data.top_models.length > 0 && (
              <div>
                <h5 className="mb-1.5 text-xs font-semibold">模型用量</h5>
                <ul className="divide-y divide-neutral-200/70 text-[11px] dark:divide-white/8">
                  {data.top_models.map((model) => (
                    <li key={model.model} className="flex flex-wrap items-center justify-between gap-x-3 py-2">
                      <span className="break-all">{model.model}</span>
                      <span className="font-mono-num text-neutral-500 dark:text-neutral-400">
                        {model.ok_requests}/{model.requests} 成功 · {formatCompactTokens(model.tokens)} tok
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {data.recent_errors.length > 0 && (
              <div>
                <h5 className="mb-1.5 text-xs font-semibold">最近失败</h5>
                <ul className="divide-y divide-neutral-200/70 text-[11px] dark:divide-white/8">
                  {data.recent_errors.map((item) => (
                    <li key={item.id} className="flex flex-wrap items-center gap-x-2 py-2">
                      <span className="font-mono-num text-rose-500">{item.status_code}</span>
                      <span className="font-medium">{item.model}</span>
                      <span className="text-neutral-500 dark:text-neutral-400">{item.message}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </>
        )}
      </div>
    </Dialog>
  );
}
