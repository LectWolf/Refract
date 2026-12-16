import { useEffect, useState } from 'react';
import { ArrowUpRight, CalendarCheck, Clock, Copy, Gift, KeyRound, RefreshCw, Zap } from 'lucide-react';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { Pagination } from '../components/ui/Pagination';
import { ProgressBar } from '../components/ui/ProgressBar';
import { claimUserReward, getUserRewards, normalizeErrorMessage } from '../lib/api';
import { copyTextToClipboard } from '../lib/clipboard';
import { formatRewardTokens } from '../lib/format';
import { paginate } from '../lib/pagination';
import type { RewardView } from '../lib/types';

type Props = {
  onNavigate: (path: string) => void;
  onNotify: (message: string, variant?: 'success' | 'error' | 'info') => void;
};

const count = new Intl.NumberFormat('zh-CN');
const dateTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai', dateStyle: 'medium', timeStyle: 'short',
});

function DailyUsage({ label, remaining, total, format }: {
  label: string;
  remaining: number;
  total: number | null;
  format: (value: number) => string;
}) {
  const used = total == null ? null : Math.max(0, total - remaining);
  return (
    <div className="min-w-0 space-y-2 rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-2.5 dark:border-white/8 dark:bg-white/[0.025] sm:p-3">
      <div className="text-[11px] font-medium text-neutral-500 dark:text-neutral-400">{label}</div>
      <div className="flex flex-wrap items-baseline gap-x-1.5">
        <strong className="font-mono-num text-lg">{format(remaining)}</strong>
        <span className="text-[11px] text-neutral-500">剩余</span>
      </div>
      <ProgressBar label={`${label}使用量`} value={total && used != null ? used / total * 100 : 0}
        valueText={used == null ? `剩余 ${count.format(remaining)}` : `已用 ${count.format(used)}，共 ${count.format(total ?? 0)}`} />
      <div className="flex flex-wrap justify-between gap-x-1.5 text-[10px] text-neutral-500 dark:text-neutral-400 sm:text-[11px]">
        <span>已用 {used == null ? '—' : format(used)}</span>
        <span>总额 {total == null ? '—' : format(total)}</span>
      </div>
    </div>
  );
}

export function RewardsPage({ onNavigate, onNotify }: Props) {
  const [data, setData] = useState<RewardView | null>(null);
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const [refreshing, setRefreshing] = useState(true);
  const [busy, setBusy] = useState(false);
  const [page, setPage] = useState(1);
  const { totalPages, safePage, items } = paginate(data?.invites ?? [], page, 6);

  useEffect(() => {
    const controller = new AbortController();
    const refresh = async () => {
      try {
        const next = await getUserRewards(controller.signal);
        if (!controller.signal.aborted) { setData(next); setError(''); }
      } catch (error) {
        if (!controller.signal.aborted) setError(normalizeErrorMessage((error as Error).message));
      } finally {
        if (!controller.signal.aborted) setRefreshing(false);
      }
    };
    void refresh();
    return () => controller.abort();
  }, [attempt]);

  function refresh() {
    setRefreshing(true);
    setAttempt((value) => value + 1);
  }

  async function apply(action: () => Promise<RewardView>, message: string) {
    setBusy(true);
    try {
      setData(await action());
      setError('');
      onNotify(message, 'success');
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setBusy(false);
    }
  }

  async function copy(value: string, label: string) {
    const copied = await copyTextToClipboard(value);
    onNotify(copied ? `已复制${label}` : `${label}复制失败`, copied ? 'success' : 'error');
  }

  if (!data && !error) return <LoadingSkeleton label="正在加载签到活动" />;
  if (!data) return (
    <div className="surface-card rounded-2xl p-5">
      <p className="text-sm text-neutral-500">{error}</p>
      <button className="btn-secondary mt-3 h-8 px-3 text-xs" onClick={refresh} disabled={refreshing}>重新加载</button>
    </div>
  );

  const { settings } = data;
  const mayClaim = data.active && !data.claimed && data.qualified_requests >= settings.qualifying_requests;
  const status = data.active ? '签到开放中' : settings.enabled ? '签到未开始' : '签到已关闭';
  const requestLimit = data.claimed ? data.daily_requests_total : settings.daily_requests;
  const inviteUrl = data.aff_code ? new URL(`/register?aff=${encodeURIComponent(data.aff_code)}`, window.location.origin).href : '';

  return (
    <div className="min-w-0 space-y-4">
      <section className="surface-card overflow-hidden rounded-2xl">
        <div className="border-b border-emerald-500/15 bg-emerald-500/5 p-4 sm:p-6">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0">
              <h2 className="flex items-center gap-2 text-lg font-bold tracking-tight">
                <CalendarCheck className="h-5 w-5 text-emerald-600 dark:text-emerald-400" />签到奖励
              </h2>
              <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-neutral-600 dark:text-neutral-300">
                <span className="rounded-full border border-emerald-500/25 px-2 py-0.5 font-medium">{status}</span>
                {data.period && <span className="font-mono-num">第 {data.period.number} 期 · {data.period.starts_on} 至 {data.period.ends_on}</span>}
              </div>
            </div>
            <button type="button" aria-label="刷新签到进度" onClick={refresh}
              className="btn-secondary h-8 px-2.5 text-xs" disabled={busy || refreshing}>
              <RefreshCw className="h-3.5 w-3.5" />刷新
            </button>
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 p-4 sm:p-6">
          <div className="min-w-0">
            <p className="text-sm font-medium">
              {settings.qualifying_requests > 0
                ? `当天使用普通密钥完成 ${settings.qualifying_requests} 次成功付费请求，即可签到`
                : '活动期间每天都可以签到'}
            </p>
            <p className="mt-1 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
              每日领取 {formatRewardTokens(data.daily_tokens_total ?? settings.daily_tokens)} Token{requestLimit != null ? `，最多 ${count.format(requestLimit)} 次成功请求` : ''}，额度于次日 00:00 清零。
            </p>
            {data.active && !data.claimed && settings.qualifying_requests > 0 && (
              <p className="mt-2 text-xs text-emerald-700 dark:text-emerald-300">
                今日有效请求 {data.qualified_requests} / {settings.qualifying_requests}
              </p>
            )}
            {error && <p role="status" className="mt-2 text-xs text-amber-700 dark:text-amber-300">{error}</p>}
          </div>
          <button type="button" className="btn-primary h-9 px-4 text-xs disabled:opacity-55" disabled={!mayClaim || busy || refreshing}
            onClick={() => void apply(claimUserReward, '签到成功，今日额度已到账')}>
            <CalendarCheck className="h-4 w-4" />
            {data.claimed ? '今日已签到' : busy && mayClaim ? '领取中…' : data.active ? '领取今日额度' : '签到未开放'}
          </button>
        </div>
      </section>

      <section className="surface-card min-w-0 space-y-3 rounded-2xl p-3 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Zap className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />今日签到额度</h3>
          <span className="flex items-center gap-1 text-[11px] text-neutral-500">
            <Clock className="h-3 w-3 shrink-0" />{data.claimed ? '北京时间 00:00 重置' : '今日未领取'}
          </span>
        </div>
        <div className={`grid gap-2.5 ${requestLimit == null ? 'grid-cols-1' : 'grid-cols-2'}`}>
          <DailyUsage label="Token 额度" remaining={data.daily_remaining}
            total={data.claimed ? data.daily_tokens_total : 0} format={formatRewardTokens} />
          {requestLimit != null && (
            <DailyUsage label="请求次数" remaining={data.daily_requests_remaining ?? 0}
              total={data.daily_requests_total ?? 0} format={(value) => count.format(value)} />
          )}
        </div>
      </section>

      <section className="surface-card min-w-0 space-y-3 rounded-2xl p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <h3 className="flex items-center gap-2 text-sm font-semibold"><KeyRound className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />签到专用 Key</h3>
            {data.group_name && <p className="mt-1 wrap-anywhere text-xs text-neutral-500">{data.group_name}</p>}
          </div>
          <div className="flex flex-wrap gap-2">
            {data.raw_key && <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => void copy(data.raw_key!, '密钥')}><Copy className="h-3.5 w-3.5" />复制密钥</button>}
            <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => onNavigate('/portal/keys')}>API 密钥<ArrowUpRight className="h-3.5 w-3.5" /></button>
          </div>
        </div>
        {settings.models.length > 0 && (
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-neutral-500">
            <span>可用模型</span>
            {settings.models.map((model) => (
              <code key={model} className="wrap-anywhere rounded-md bg-emerald-500/10 px-1.5 py-0.5 text-emerald-700 dark:text-emerald-300">{model}</code>
            ))}
          </div>
        )}
        <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
          {data.key_prefix ? `${data.key_prefix} · ` : '首次签到时自动创建。'}优先消耗当天签到额度，再使用长期邀请额度。只使用邀请额度的请求不占签到次数。
        </p>
      </section>

      <section className="surface-card min-w-0 space-y-3 rounded-2xl p-4 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Gift className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />邀请好友</h3>
          {inviteUrl && <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => void copy(inviteUrl, '邀请链接')}><Copy className="h-3.5 w-3.5" />复制邀请链接</button>}
        </div>
        <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
          {data.active && inviteUrl && settings.invite_tokens > 0
            ? `好友通过邀请链接完成注册后，邀请人可获得 ${formatRewardTokens(settings.invite_tokens)} 长期 Token。`
            : '邀请 Token 奖励当前未开放。'}
        </p>
        <dl className="grid grid-cols-3 gap-2 rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-2.5 py-3 dark:border-white/8 dark:bg-white/[0.025] sm:gap-4 sm:px-4">
          <div className="min-w-0">
            <dt className="text-[11px] text-neutral-500 dark:text-neutral-400">已邀请</dt>
            <dd className="font-mono-num wrap-anywhere text-base font-semibold">{count.format(data.invite_count)} <span className="text-[11px] font-normal text-neutral-500">人</span></dd>
          </div>
          <div className="min-w-0">
            <dt className="text-[11px] text-neutral-500 dark:text-neutral-400">累计获得 Token</dt>
            <dd className="font-mono-num text-base font-semibold">{formatRewardTokens(data.invite_tokens_earned)}</dd>
          </div>
          <div className="min-w-0">
            <dt className="text-[11px] text-neutral-500 dark:text-neutral-400">长期剩余 Token</dt>
            <dd className="font-mono-num text-base font-semibold text-emerald-700 dark:text-emerald-300">{formatRewardTokens(data.invite_remaining)}</dd>
          </div>
        </dl>
        {items.length > 0 ? (
          <div className="divide-y divide-neutral-200/70 dark:divide-white/8">
            {items.map((item) => (
              <div className="flex items-start justify-between gap-2 py-2 text-xs" key={item.id}>
                <div className="min-w-0">
                  <div className="wrap-anywhere font-medium">{item.name}</div>
                  <time className="text-neutral-500" dateTime={item.granted_at}>{dateTime.format(new Date(item.granted_at))}</time>
                </div>
                <span className="shrink-0 font-mono-num text-emerald-700 dark:text-emerald-300">
                  +{formatRewardTokens(item.tokens)} Token
                </span>
              </div>
            ))}
          </div>
        ) : <p className="text-xs text-neutral-500">暂无邀请奖励记录</p>}
        {totalPages > 1 && <Pagination page={safePage} totalPages={totalPages} totalItems={data.invites.length} onPageChange={setPage} />}
      </section>
    </div>
  );
}
