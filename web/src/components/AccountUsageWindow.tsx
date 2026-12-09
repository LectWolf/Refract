import { useEffect, useState } from 'react';
import { Clock, KeyRound, RefreshCw } from 'lucide-react';
import { Tooltip } from './ui/Tooltip';
import { formatCny, formatCompactTokens } from '../lib/format';
import type { AccountQuotaWindowStats, AccountWithHealth, BalanceProbeResult, OAuthQuotaSnapshot } from '../lib/types';

interface Props {
  isOAuth: boolean;
  quota?: OAuthQuotaSnapshot | null;
  window5hStats?: AccountQuotaWindowStats | null;
  window7dStats?: AccountQuotaWindowStats | null;
  oauthExpiresAt?: number | null;
  oauthEmail?: string | null;
  oauthPlanType?: string | null;
  oauthSubscriptionExpiresAt?: string | null;
  compact?: boolean;
  onProbeUsage?: () => Promise<void>;
  onRefreshOAuth?: () => Promise<void>;
}

function formatResetCountdown(resetsAt: string | null | undefined, utilization: number, nowMs: number): string {
  if (utilization <= 0) return '未开始';
  if (!resetsAt) return '-';
  const target = new Date(resetsAt).getTime();
  if (!Number.isFinite(target)) return '-';
  const diffMs = target - nowMs;
  if (diffMs <= 0) {
    return '待刷新';
  }
  const diffHours = Math.floor(diffMs / 3_600_000);
  const diffMins = Math.floor((diffMs % 3_600_000) / 60_000);
  if (diffHours >= 24) {
    const days = Math.floor(diffHours / 24);
    return `${days} 天 ${diffHours % 24} 小时`;
  }
  if (diffHours > 0) {
    return `${diffHours} 小时 ${diffMins} 分`;
  }
  return `${Math.max(1, diffMins)} 分钟`;
}

function formatExpirySummary(epochSecs: number, nowMs: number): { label: string; expired: boolean; soon: boolean; fullDate: string } {
  const targetMs = epochSecs * 1000;
  const fullDate = new Date(targetMs).toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
  const diffMs = targetMs - nowMs;
  if (diffMs <= 0) {
    return { label: '已过期', expired: true, soon: true, fullDate };
  }
  const mins = Math.floor(diffMs / 60_000);
  const hours = Math.floor(mins / 60);
  const days = Math.floor(hours / 24);
  const label =
    days >= 1
      ? `${days}d ${hours % 24}h`
      : hours >= 1
        ? `${hours}h ${mins % 60}m`
        : `${Math.max(1, mins)}m`;
  return { label, expired: false, soon: mins <= 15, fullDate };
}

function formatSubscriptionExpiry(isoStr: string, nowMs: number): { dateStr: string; countdown: string; expired: boolean; soon: boolean; fullDate: string } | null {
  const targetMs = new Date(isoStr).getTime();
  if (!Number.isFinite(targetMs)) return null;
  const d = new Date(targetMs);
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  const dateStr = `${yyyy}-${mm}-${dd}`;
  const fullDate = d.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
  const diffMs = targetMs - nowMs;
  if (diffMs <= 0) {
    return { dateStr, countdown: '已过期', expired: true, soon: true, fullDate };
  }
  const days = Math.floor(diffMs / 86_400_000);
  const hours = Math.floor((diffMs % 86_400_000) / 3_600_000);
  const countdown = days >= 1 ? `${days}d ${hours}h` : `${Math.max(1, hours)}h`;
  return { dateStr, countdown, expired: false, soon: days <= 3, fullDate };
}

function WindowRow({
  label,
  tone,
  utilization,
  resetsAt,
  stats,
  nowMs,
  amount,
  stale = false,
}: {
  label: string;
  tone: 'indigo' | 'emerald' | 'violet';
  utilization: number | null | undefined;
  resetsAt?: string | null;
  stats?: AccountQuotaWindowStats | null;
  nowMs: number;
  amount?: string;
  stale?: boolean;
}) {
  const pct = Math.max(0, Math.round(utilization ?? 0));
  const barWidth = `${Math.min(100, Math.max(0, utilization ?? 0))}%`;
  const barColor =
    pct >= 90 ? 'bg-rose-500' : pct >= 75 ? 'bg-amber-500' : 'bg-emerald-500';
  const pctColor =
    pct >= 90
      ? 'text-rose-600 dark:text-rose-400'
      : pct >= 75
        ? 'text-amber-600 dark:text-amber-400'
        : 'text-neutral-600 dark:text-neutral-300';
  const badgeCls =
    tone === 'indigo'
      ? 'bg-indigo-500/12 text-indigo-600 dark:text-indigo-300'
      : tone === 'violet'
        ? 'bg-violet-500/12 text-violet-600 dark:text-violet-300'
        : 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300';

  const resetLabel = formatResetCountdown(resetsAt, utilization ?? 0, nowMs);
  const resetDate = resetsAt ? new Date(resetsAt) : null;
  const resetHint = resetDate && Number.isFinite(resetDate.getTime())
    ? `${label}额度重置 · ${resetDate.toLocaleString('zh-CN', {
      year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false,
    })}`
    : null;
  const estimateRatio = utilization != null && utilization > 0 && utilization <= 100 ? 100 / utilization : 0;
  const hasEstimate = Boolean(!stale && stats?.total_tokens && resetsAt && estimateRatio && new Date(resetsAt).getTime() > nowMs);
  const estimatedTokens = hasEstimate && stats ? Math.round(stats.total_tokens * estimateRatio) : null;
  const estimatedValue = hasEstimate && stats?.value_nano_cny != null
    ? Math.round(stats.value_nano_cny * estimateRatio)
    : null;

  return (
    <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 font-mono-num text-[10px]">
      <Tooltip content={resetHint} className="cursor-help">
        <span className="flex items-center gap-1 whitespace-nowrap">
          <span className={`min-w-9 shrink-0 rounded px-1 text-center text-[10px] font-semibold ${badgeCls}`}>
            {label}
          </span>
          {utilization != null && (
            <>
              <span role="progressbar" aria-label={`${label} 额度使用率`} aria-valuenow={Math.min(pct, 100)} className="h-1.5 w-7 shrink-0 overflow-hidden rounded-full bg-neutral-200 dark:bg-white/10">
                <span className={`block h-full transition-all duration-300 ${barColor}`} style={{ width: barWidth }} />
              </span>
              <span className={`w-6 shrink-0 text-right font-semibold ${pctColor}`}>
                {pct > 999 ? '>999%' : utilization > 0 && utilization < 1 ? '<1%' : `${pct}%`}
              </span>
              <span className="min-w-11 text-neutral-500 dark:text-neutral-400">{resetLabel}</span>
            </>
          )}
        </span>
      </Tooltip>
      {amount && <span className="whitespace-nowrap text-neutral-500 dark:text-neutral-400">{amount}</span>}
      {stale && <span className="text-amber-600 dark:text-amber-400">上次数据</span>}
      {stats && stats.requests > 0 && (
        <Tooltip content={<>
          {stats.requests.toLocaleString('zh-CN')} 次请求 · {stats.total_tokens.toLocaleString('zh-CN')} Token
          {stats.value_nano_cny != null && ` · 参考价值 ${formatCny(stats.value_nano_cny, 2)}`}
          {estimatedTokens != null && <span className="block text-[var(--text-secondary)]">按 Refract 用量估算</span>}
        </>}>
          <span className="cursor-help whitespace-nowrap text-neutral-600 dark:text-neutral-300">
            {formatCompactTokens(stats.total_tokens)}
            {estimatedTokens == null ? ' tok' : (
              <span className="text-neutral-500 dark:text-neutral-400">
                {' / ≈'}{formatCompactTokens(estimatedTokens)}
                {estimatedValue != null && ` · ≈${formatCny(estimatedValue, 2)}`}
              </span>
            )}
          </span>
        </Tooltip>
      )}
    </div>
  );
}

export function BalanceUsageWindows({ result, stats }: {
  result: Pick<BalanceProbeResult, 'windows' | 'currency' | 'window_error'>;
  stats?: AccountWithHealth['balance_window_stats'];
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const hasReset = Boolean(result.windows?.some((period) => period.resets_at));
  useEffect(() => {
    if (!hasReset) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, [hasReset]);
  if (!result.windows?.length && !result.window_error) return null;

  const symbol = result.currency === 'USD' ? '$' : '';
  return (
    <div className="space-y-1">
      {result.windows?.map((window) => (
        <WindowRow
          key={window.period}
          label={window.period === 'monthly' ? '月度' : window.period === '5h' ? '5 小时' : '7 天'}
          tone={window.period === '5h' ? 'indigo' : window.period === '7d' ? 'emerald' : 'violet'}
          utilization={window.used / window.limit * 100}
          resetsAt={window.resets_at}
          nowMs={nowMs}
          amount={window.unit === 'credits'
            ? `${window.used.toLocaleString()} / ${window.limit.toLocaleString()} 积分`
            : `${symbol}${window.used.toFixed(2)} / ${symbol}${window.limit.toFixed(2)}`}
          stats={stats?.[window.period]}
          stale={window.period === 'monthly' && Boolean(result.window_error)}
        />
      ))}
      {result.window_error && (
        <Tooltip content={result.window_error} className="cursor-help">
          <span className="text-[10px] text-amber-600 dark:text-amber-400">月度刷新失败</span>
        </Tooltip>
      )}
    </div>
  );
}

export function AccountUsageWindow({
  isOAuth,
  quota,
  window5hStats,
  window7dStats,
  oauthExpiresAt,
  oauthEmail,
  oauthPlanType,
  oauthSubscriptionExpiresAt,
  compact = false,
  onProbeUsage,
  onRefreshOAuth,
}: Props) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [probing, setProbing] = useState(false);
  const [refreshingToken, setRefreshingToken] = useState(false);

  const has5h = Boolean(quota?.window_5h_absent) || quota?.window_5h_used_pct != null || Boolean(quota?.window_5h_reset_at);
  const has7d = quota?.window_7d_used_pct != null || Boolean(quota?.window_7d_reset_at);
  const hasActiveClock =
    Boolean((quota?.window_5h_used_pct ?? 0) > 0 && quota?.window_5h_reset_at) ||
    Boolean((quota?.window_7d_used_pct ?? 0) > 0 && quota?.window_7d_reset_at) ||
    Boolean(oauthExpiresAt) ||
    Boolean(oauthSubscriptionExpiresAt);

  useEffect(() => {
    if (!hasActiveClock) return;
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 60_000);
    return () => window.clearInterval(id);
  }, [hasActiveClock]);

  if (!isOAuth || (compact && !has5h && !has7d)) {
    return null;
  }

  const expiry = oauthExpiresAt ? formatExpirySummary(oauthExpiresAt, nowMs) : null;
  const subExpiry = oauthSubscriptionExpiresAt ? formatSubscriptionExpiry(oauthSubscriptionExpiresAt, nowMs) : null;
  const updatedTimeLabel = (() => {
    if (!quota?.updated_at) return null;
    const d = new Date(quota.updated_at);
    if (Number.isNaN(d.getTime())) return null;
    return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
  })();

  return (
    <div className={compact ? 'space-y-1' : 'space-y-1.5 rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]'}>
      {(has5h || has7d) && (
        <div className="space-y-1">
          {quota?.window_5h_absent ? (
            <Tooltip content="当前套餐没有 5 小时额度限制" className="cursor-help">
              <span className="inline-flex items-center gap-1.5">
                <span className="w-7 shrink-0 rounded bg-indigo-500/12 px-1 text-center text-[10px] font-semibold text-indigo-600 dark:text-indigo-300">
                  5h
                </span>
                <span className="text-[10px] text-neutral-400">无 5h 限制</span>
              </span>
            </Tooltip>
          ) : (
            has5h && (
              <WindowRow
                label="5 小时"
                tone="indigo"
                utilization={quota?.window_5h_used_pct}
                resetsAt={quota?.window_5h_reset_at}
                stats={window5hStats}
                nowMs={nowMs}
              />
            )
          )}
          {has7d && (
            <WindowRow
              label="7 天"
              tone="emerald"
              utilization={quota?.window_7d_used_pct}
              resetsAt={quota?.window_7d_reset_at}
              stats={window7dStats}
              nowMs={nowMs}
            />
          )}
        </div>
      )}

      {!compact && isOAuth && (
        <div className="space-y-1 text-[10px]">
          {(oauthPlanType || oauthEmail) && (
            <div className="flex flex-wrap items-center gap-1.5">
              {oauthPlanType && (
                <span className="shrink-0 rounded bg-violet-500/12 px-1.5 py-0.5 font-medium uppercase text-violet-600 dark:text-violet-300">
                  {oauthPlanType}
                </span>
              )}
              {oauthEmail && (
                <span className="break-all font-medium text-neutral-600 dark:text-neutral-300">
                  {oauthEmail}
                </span>
              )}
            </div>
          )}
          {(subExpiry || expiry) && (
            <div className="flex flex-wrap items-center gap-1.5">
              {subExpiry && (
                <Tooltip content={`ChatGPT 订阅到期时间：${subExpiry.fullDate}`}>
                  <span
                    className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono-num ${
                      subExpiry.expired
                        ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                        : subExpiry.soon
                          ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                          : 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                    }`}
                  >
                    <Clock className="h-2.5 w-2.5 shrink-0" />
                    订阅到期 {subExpiry.dateStr} ({subExpiry.countdown})
                  </span>
                </Tooltip>
              )}
              {expiry && (
                <Tooltip content={`OAuth 访问令牌过期时间：${expiry.fullDate}`}>
                  <span
                    className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono-num ${
                      expiry.expired
                        ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                        : expiry.soon
                          ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                          : 'bg-neutral-100 text-neutral-500 dark:bg-white/8 dark:text-neutral-300'
                    }`}
                  >
                    <Clock className="h-2.5 w-2.5 shrink-0" />
                    令牌 {expiry.label}
                  </span>
                </Tooltip>
              )}
            </div>
          )}
        </div>
      )}

      {!compact && isOAuth && (onProbeUsage || onRefreshOAuth) && (
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          {isOAuth && onProbeUsage && (
            <Tooltip
              content={
                updatedTimeLabel
                  ? `查询 5 小时和 7 天额度 · 上次更新 ${updatedTimeLabel}`
                  : '查询 5 小时和 7 天额度'
              }
            >
              <button
                type="button"
                disabled={probing}
                onClick={async () => {
                  setProbing(true);
                  try {
                    await onProbeUsage();
                  } finally {
                    setProbing(false);
                  }
                }}
                className="inline-flex items-center gap-1 text-[10px] font-medium text-sky-600 hover:underline disabled:opacity-50 dark:text-sky-400"
              >
                <RefreshCw className={`h-2.5 w-2.5 ${probing ? 'animate-spin' : ''}`} />
                查询额度
              </button>
            </Tooltip>
          )}
          {isOAuth && onRefreshOAuth && (
            <button
              type="button"
              disabled={refreshingToken}
              onClick={async () => {
                setRefreshingToken(true);
                try {
                  await onRefreshOAuth();
                } finally {
                  setRefreshingToken(false);
                }
              }}
              className="inline-flex items-center gap-1 text-[10px] font-medium text-emerald-600 hover:underline disabled:opacity-50 dark:text-emerald-400"
            >
              <KeyRound className={`h-2.5 w-2.5 ${refreshingToken ? 'animate-pulse' : ''}`} />
              刷新令牌
            </button>
          )}
        </div>
      )}
    </div>
  );
}
