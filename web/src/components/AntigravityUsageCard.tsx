import { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { getAntigravityUsage } from '../lib/api';
import type { AntigravityUsageSnapshot } from '../lib/types';
import { Tooltip } from './ui/Tooltip';

const dateTime = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false,
});
const percent = new Intl.NumberFormat('zh-CN', { style: 'percent', maximumFractionDigits: 1 });

export function AntigravityAccountUsage({ snapshot }: { snapshot?: AntigravityUsageSnapshot | null }) {
  if (!snapshot) return null;
  return (
    <div className="mt-1.5">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[10px]">
        <span className="font-medium text-neutral-700 dark:text-neutral-200">反重力 · Gemini</span>
        <span className="text-neutral-500 dark:text-neutral-400">{dateTime.format(new Date(snapshot.checked_at))} 更新</span>
      </div>
      {snapshot.groups.length ? <QuotaWindows snapshot={snapshot} /> : (
        <p className="mt-1 text-[10px] text-neutral-500 dark:text-neutral-400">暂无 Gemini 窗口额度</p>
      )}
    </div>
  );
}

export function AntigravityUsageCard() {
  const [snapshot, setSnapshot] = useState<AntigravityUsageSnapshot | null>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError('');
    getAntigravityUsage(controller.signal)
      .then(({ snapshot }) => {
        if (!controller.signal.aborted) setSnapshot(snapshot);
      })
      .catch((error: Error) => {
        if (!controller.signal.aborted) setError(error.message);
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [refresh]);

  if (!snapshot && !error && refresh === 0) return null;

  return (
    <section className="surface-card mb-3 rounded-xl px-3.5 py-3" aria-busy={loading}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h3 className="text-xs font-semibold text-neutral-900 dark:text-neutral-50">反重力 · Gemini</h3>
          <span className="text-[10px] text-neutral-500 dark:text-neutral-400">
            服务端 CLI{snapshot && ` · ${dateTime.format(new Date(snapshot.checked_at))} 更新`}
          </span>
        </div>
        <button type="button" disabled={loading} onClick={() => setRefresh((value) => value + 1)}
          className="btn-secondary h-7 gap-1 px-2 text-[11px] disabled:opacity-50">
          <RefreshCw className={`h-3 w-3 ${loading ? 'animate-spin' : ''}`} />
          刷新额度
        </button>
      </div>
      {error && <p role="alert" className="mt-2 text-xs text-rose-600 dark:text-rose-400">{error}</p>}
      {!loading && !error && snapshot?.groups.length === 0 && (
        <p className="mt-2 text-xs text-neutral-500 dark:text-neutral-400">当前登录账号暂无 Gemini 窗口额度</p>
      )}
      {snapshot && <QuotaWindows snapshot={snapshot} />}
    </section>
  );
}

function QuotaWindows({ snapshot }: { snapshot: AntigravityUsageSnapshot }) {
  return (
    <>
      {snapshot.groups.map((group) => (
        <div key={group.name} className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-2">
          {snapshot.groups.length > 1 && <span className="text-[11px] font-medium">{group.name}</span>}
          {group.buckets.map((bucket) => {
            const remaining = bucket.remaining_fraction;
            const label = bucket.window === '5h' ? '5h' : '7d';
            const reset = bucket.reset_time ? `${dateTime.format(new Date(bucket.reset_time))} 重置` : null;
            return (
              <Tooltip key={bucket.id} content={reset}>
                <span className="flex min-w-0 flex-wrap items-center gap-1.5 text-[11px] text-neutral-600 dark:text-neutral-300">
                  <span className="rounded bg-emerald-500/10 px-1.5 py-0.5 font-medium text-emerald-700 dark:text-emerald-300">{label}</span>
                  {remaining != null && (
                    <span role="progressbar" aria-label={`${group.name} ${label} 剩余额度`} aria-valuenow={remaining * 100}
                      className="h-1.5 w-12 overflow-hidden rounded-full bg-black/8 dark:bg-white/10">
                      <span className="block h-full rounded-full bg-emerald-500" style={{ width: `${remaining * 100}%` }} />
                    </span>
                  )}
                  <span className="font-mono-num">{remaining == null ? '—' : percent.format(remaining)}</span>
                </span>
              </Tooltip>
            );
          })}
        </div>
      ))}
    </>
  );
}
