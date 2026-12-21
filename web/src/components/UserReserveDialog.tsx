import { Activity, Coins, Loader2, RefreshCw, Wallet } from 'lucide-react';
import { useEffect, useState } from 'react';
import { getTenantReserveSummary, normalizeErrorMessage } from '../lib/api';
import { nanoToCnyNumber } from '../lib/format';
import type { TenantReserveSummary } from '../lib/types';
import { Dialog } from './ui/Dialog';

const currency = new Intl.NumberFormat('zh-CN', {
  style: 'currency', currency: 'CNY', minimumFractionDigits: 2, maximumFractionDigits: 2,
});
const amount = (nano: number) => currency.format(nanoToCnyNumber(nano));
const number = new Intl.NumberFormat('zh-CN');
const dateTime = new Intl.DateTimeFormat('zh-CN', {
  month: 'long', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
});

function ReserveFigures({ summary }: { summary: TenantReserveSummary }) {
  const {
    total_balance_nano_cny: total,
    non_admin_balance_nano_cny: users,
    active_user_balance_7d_nano_cny: active,
    active_users_7d: activeCount,
    upstream_cost_24h_nano_cny: day,
    upstream_cost_7d_nano_cny: week,
    pending_a6_requests_7d: pending,
    request_log_retention_days: retention,
  } = summary;
  const share = users > 0 ? Math.min(100, (active / users) * 100) : 0;
  const incomplete = retention !== null && retention < 7;
  const costs = [
    { label: '近 24 小时', cost: day },
    { label: '近 7 天', cost: week },
  ];

  return (
    <div className="space-y-4">
      <section className="space-y-4 rounded-2xl border border-emerald-200/80 bg-emerald-50/70 p-4 sm:p-5 dark:border-emerald-400/20 dark:bg-emerald-500/8">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
          <Wallet className="h-4 w-4 text-emerald-700 dark:text-emerald-300" />账号余额存量
        </h3>
        <div className="grid grid-cols-2 gap-3">
          <div>
            <p className="text-xs text-emerald-800 dark:text-emerald-300">剔除管理员</p>
            <p className="font-mono-num mt-1 wrap-anywhere text-xl font-semibold tracking-tight text-emerald-950 sm:text-3xl dark:text-emerald-100">{amount(users)}</p>
          </div>
          <div className="border-l border-emerald-200 pl-3 sm:pl-5 dark:border-emerald-400/20">
            <p className="text-xs text-neutral-600 dark:text-neutral-300">全站账号</p>
            <p className="font-mono-num mt-1 wrap-anywhere text-xl font-semibold tracking-tight text-neutral-900 sm:text-3xl dark:text-neutral-100">{amount(total)}</p>
          </div>
        </div>
        <div className="space-y-2.5 border-t border-emerald-200/80 pt-3 dark:border-emerald-400/20">
          <div className="flex flex-wrap items-center justify-between gap-1.5">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs font-medium text-neutral-800 dark:text-neutral-200">近 7 天活跃用户余额</span>
              <span className="text-[11px] text-emerald-800 dark:text-emerald-300">{number.format(activeCount)} 人</span>
            </div>
            <span className="font-mono-num text-lg font-semibold text-emerald-950 dark:text-emerald-100">{amount(active)}</span>
          </div>
          {users > 0 && (
            <div className="space-y-1">
              <div aria-hidden="true" className="h-1.5 overflow-hidden rounded-full bg-emerald-100 dark:bg-emerald-500/15">
                <div className="h-full rounded-full bg-emerald-600 dark:bg-emerald-400" style={{ width: `${share}%` }} />
              </div>
              <p className="text-[11px] text-neutral-600 dark:text-neutral-300">占非管理员余额 {number.format(Math.round(share * 10) / 10)}%</p>
            </div>
          )}
        </div>
      </section>
      <section className="space-y-3 rounded-2xl border border-neutral-200 p-4 sm:p-5 dark:border-white/10">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-100">
          <Coins className="h-4 w-4 text-indigo-600 dark:text-indigo-300" />上游成本
        </h3>
        <dl className="grid grid-cols-2 gap-3">
          {costs.map(({ label, cost }) => (
            <div key={label} className="rounded-xl bg-neutral-100/70 p-3 dark:bg-white/5">
              <dt className="text-xs text-neutral-600 dark:text-neutral-300">{label}</dt>
              <dd className="font-mono-num mt-1 wrap-anywhere text-lg font-semibold text-neutral-900 sm:text-2xl dark:text-neutral-50">{amount(cost)}</dd>
            </div>
          ))}
        </dl>
        {!incomplete && <p className="text-xs text-neutral-500 dark:text-neutral-400">
          近 7 天日均成本 <span className="font-mono-num font-medium text-neutral-700 dark:text-neutral-200">{amount(week / 7)}</span>
        </p>}
        {(pending > 0 || incomplete) && (
          <div className="space-y-1 text-xs text-amber-800 dark:text-amber-300">
            {pending > 0 && <p>近 7 天有 {number.format(pending)} 笔请求的上游实扣金额待对账。</p>}
            {incomplete && <p>请求日志只保留 {retention} 天，近 7 天的成本和活跃用户统计可能不完整。</p>}
          </div>
        )}
      </section>
      <p className="text-[11px] leading-relaxed text-neutral-500 dark:text-neutral-400">
        余额按当前钱包正余额汇总，活跃指近 7 天至少成功调用一次的非管理员用户。上游成本含订阅摊销。
      </p>
    </div>
  );
}

export function UserReserveDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [summary, setSummary] = useState<TenantReserveSummary | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    if (!open) {
      setSummary(null);
      setError('');
      return;
    }
    const controller = new AbortController();
    setLoading(true);
    setError('');
    void getTenantReserveSummary(controller.signal)
      .then((value) => { if (!controller.signal.aborted) setSummary(value); })
      .catch((reason: Error) => { if (!controller.signal.aborted) setError(normalizeErrorMessage(reason.message)); })
      .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [open, revision]);

  return (
    <Dialog open={open} onClose={onClose} title="余额与上游成本" maxWidthClass="max-w-2xl">
      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-xs text-neutral-500 dark:text-neutral-400">
            <Activity className="h-3.5 w-3.5" />
            {summary ? <time dateTime={summary.as_of}>统计于 {dateTime.format(new Date(summary.as_of))}</time> : '全站统计'}
          </span>
          <button type="button" className="btn-secondary h-7 px-2.5 text-xs" disabled={loading} onClick={() => setRevision((value) => value + 1)}>
            <RefreshCw className={`h-3.5 w-3.5${loading ? ' animate-spin' : ''}`} />刷新
          </button>
        </div>
        {error && <p role="alert" className="rounded-lg bg-rose-500/8 p-3 text-sm text-rose-700 dark:text-rose-300">{error}</p>}
        {!summary && !error && <p role="status" className="flex items-center justify-center gap-2 py-10 text-sm text-neutral-500"><Loader2 className="h-4 w-4 animate-spin" />正在统计余额与成本…</p>}
        {summary && <ReserveFigures summary={summary} />}
      </div>
    </Dialog>
  );
}
