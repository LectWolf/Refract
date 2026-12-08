import { useEffect, useState } from 'react';
import { Clock, KeyRound, RefreshCw } from 'lucide-react';
import { Tooltip } from './ui/Tooltip';
import type { OAuthQuotaSnapshot } from '../lib/types';

interface WindowStats {
  requests: number;
  total_tokens: number;
}

interface Props {
  isOAuth: boolean;
  quota?: OAuthQuotaSnapshot | null;
  window5hStats?: WindowStats | null;
  window7dStats?: WindowStats | null;
  oauthExpiresAt?: number | null;
  oauthEmail?: string | null;
  oauthPlanType?: string | null;
  compact?: boolean;
  onProbeUsage?: () => Promise<void>;
  onRefreshOAuth?: () => Promise<void>;
}

function formatCompactTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

function formatResetCountdown(resetsAt: string | null | undefined, utilization: number, nowMs: number): string {
  if (utilization <= 0 && !resetsAt) return '现在';
  if (!resetsAt) return '-';
  const target = new Date(resetsAt).getTime();
  if (!Number.isFinite(target)) return '-';
  const diffMs = target - nowMs;
  if (diffMs <= 0) {
    return utilization > 0 ? '待刷新' : '现在';
  }
  const diffHours = Math.floor(diffMs / 3_600_000);
  const diffMins = Math.floor((diffMs % 3_600_000) / 60_000);
  if (diffHours >= 24) {
    const days = Math.floor(diffHours / 24);
    return `${days}d ${diffHours % 24}h`;
  }
  if (diffHours > 0) {
    return `${diffHours}h ${diffMins}m`;
  }
  return `${Math.max(1, diffMins)}m`;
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

function WindowRow({
  label,
  tone,
  utilization,
  resetsAt,
  stats,
  nowMs,
}: {
  label: string;
  tone: 'indigo' | 'emerald';
  utilization: number | null | undefined;
  resetsAt?: string | null;
  stats?: WindowStats | null;
  nowMs: number;
}) {
  const pct = Math.max(0, Math.round(utilization ?? 0));
  const barWidth = `${Math.min(pct, 100)}%`;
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
      : 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300';

  const resetLabel = formatResetCountdown(resetsAt, pct, nowMs);

  return (
    <div className="space-y-0.5">
      {stats && (stats.requests > 0 || stats.total_tokens > 0) && (
        <div className="flex items-center gap-1 text-[9px] text-neutral-400 dark:text-neutral-500">
          <span className="rounded bg-neutral-100 px-1 py-0.2 dark:bg-white/6">
            {stats.requests} req
          </span>
          <span className="rounded bg-neutral-100 px-1 py-0.2 dark:bg-white/6">
            {formatCompactTokens(stats.total_tokens)} tok
          </span>
        </div>
      )}
      <div className="flex items-center gap-1.5">
        <span className={`w-7 shrink-0 rounded px-1 text-center text-[10px] font-semibold ${badgeCls}`}>
          {label}
        </span>
        <div className="h-1.5 w-10 shrink-0 overflow-hidden rounded-full bg-neutral-200 dark:bg-white/10">
          <div className={`h-full transition-all duration-300 ${barColor}`} style={{ width: barWidth }} />
        </div>
        <span className={`font-mono-num w-8 shrink-0 text-right text-[10px] font-semibold ${pctColor}`}>
          {pct > 999 ? '>999%' : `${pct}%`}
        </span>
        <span className="font-mono-num shrink-0 text-[10px] text-neutral-400">
          {resetLabel}
        </span>
      </div>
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
  compact = false,
  onProbeUsage,
  onRefreshOAuth,
}: Props) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [probing, setProbing] = useState(false);
  const [refreshingToken, setRefreshingToken] = useState(false);

  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 60_000);
    return () => window.clearInterval(id);
  }, []);

  const has5h = quota?.window_5h_used_pct != null || Boolean(quota?.window_5h_reset_at) || Boolean(window5hStats && window5hStats.requests > 0);
  const has7d = quota?.window_7d_used_pct != null || Boolean(quota?.window_7d_reset_at) || Boolean(window7dStats && window7dStats.requests > 0);

  if (!isOAuth && !has5h && !has7d) {
    return null;
  }

  const expiry = oauthExpiresAt ? formatExpirySummary(oauthExpiresAt, nowMs) : null;

  return (
    <div className={compact ? 'space-y-1' : 'space-y-1.5 rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.03]'}>
      {(has5h || has7d) && (
        <div className="space-y-1">
          {has5h && (
            <WindowRow
              label="5h"
              tone="indigo"
              utilization={quota?.window_5h_used_pct}
              resetsAt={quota?.window_5h_reset_at}
              stats={window5hStats}
              nowMs={nowMs}
            />
          )}
          {has7d && (
            <WindowRow
              label="7d"
              tone="emerald"
              utilization={quota?.window_7d_used_pct}
              resetsAt={quota?.window_7d_reset_at}
              stats={window7dStats}
              nowMs={nowMs}
            />
          )}
        </div>
      )}

      {isOAuth && (
        <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
          {oauthPlanType && (
            <span className="rounded bg-violet-500/12 px-1.5 py-0.5 font-medium uppercase text-violet-600 dark:text-violet-300">
              {oauthPlanType}
            </span>
          )}
          {oauthEmail && (
            <span className="max-w-[130px] truncate text-neutral-500 dark:text-neutral-400">
              {oauthEmail}
            </span>
          )}
          {expiry && (
            <Tooltip content={`令牌过期时间：${expiry.fullDate}`}>
              <span
                className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono-num ${
                  expiry.expired
                    ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                    : expiry.soon
                      ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                      : 'bg-neutral-100 text-neutral-500 dark:bg-white/8 dark:text-neutral-300'
                }`}
              >
                <Clock className="h-2.5 w-2.5" />
                到期 {expiry.label}
              </span>
            </Tooltip>
          )}
        </div>
      )}

      {(onProbeUsage || (isOAuth && onRefreshOAuth)) && (
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          {isOAuth && onProbeUsage && (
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
