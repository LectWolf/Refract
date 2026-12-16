import { useEffect, useState } from 'react';
import { Activity, RefreshCw } from 'lucide-react';
import { getAdminRewardStats, normalizeErrorMessage } from '../lib/api';
import { formatCnyShort, formatRewardTokens } from '../lib/format';
import type { AdminRewardStats as Stats } from '../lib/types';

export function AdminRewardStats() {
  const [stats, setStats] = useState<Stats | null>(null);
  const [error, setError] = useState('');
  const [refreshing, setRefreshing] = useState(true);
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    void getAdminRewardStats(controller.signal).then((result) => {
      if (!controller.signal.aborted) {
        setStats(result);
        setError('');
      }
    }).catch((error: Error) => {
      if (!controller.signal.aborted) setError(normalizeErrorMessage(error.message));
    }).finally(() => {
      if (!controller.signal.aborted) setRefreshing(false);
    });
    return () => controller.abort();
  }, [revision]);

  const metrics = [
    { label: '签到人数', value: stats && `${stats.claimed_users.toLocaleString('zh-CN')} 人` },
    { label: '奖励成功请求', value: stats && `${stats.successful_requests.toLocaleString('zh-CN')} 次` },
    { label: '已用 Token', value: stats && formatRewardTokens(stats.used_tokens) },
    { label: '已记账上游成本', value: stats && formatCnyShort(stats.upstream_cost_nano_cny), accent: true },
  ];

  return (
    <section aria-labelledby="reward-stats-title" className="surface-card min-w-0 space-y-3 rounded-2xl p-4 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 id="reward-stats-title" className="flex items-center gap-2 text-sm font-semibold">
            <Activity aria-hidden="true" className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />今日签到统计
          </h3>
          <p className="mt-1 text-xs text-neutral-500">{stats?.day ? `${stats.day} · 北京时间` : '北京时间'}</p>
        </div>
        <button type="button" className="btn-secondary h-8 px-3 text-xs" disabled={refreshing} onClick={() => {
          setRefreshing(true);
          setRevision((value) => value + 1);
        }}>
          <RefreshCw className={`h-3.5 w-3.5 ${refreshing ? 'animate-spin' : ''}`} />刷新统计
        </button>
      </div>
      <dl className="grid grid-cols-2 gap-2.5 xl:grid-cols-4">
        {metrics.map(({ label, value, accent }) => (
          <div key={label} className="surface-subtle min-w-0 space-y-1 rounded-xl p-3">
            <dt className="text-[11px] text-neutral-500 dark:text-neutral-400">{label}</dt>
            <dd className={`font-mono-num wrap-anywhere text-base font-semibold ${accent ? 'text-emerald-700 dark:text-emerald-300' : ''}`}>{value ?? '—'}</dd>
          </div>
        ))}
      </dl>
      {error && <p role="alert" className="text-xs text-rose-600 dark:text-rose-400">{error}</p>}
      <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
        用量和成本统计签到专用 Key 的请求，含使用长期邀请额度的请求。包月成本按账期计入数据总览。
        {stats?.pending_a6_requests ? ` A6 另有 ${stats.pending_a6_requests.toLocaleString('zh-CN')} 次请求待对账。` : ''}
      </p>
    </section>
  );
}
