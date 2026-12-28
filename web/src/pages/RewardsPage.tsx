import { useEffect, useState } from 'react';
import { ArrowUpRight, CalendarCheck, Clock, Copy, Gift, KeyRound, RefreshCw, Zap } from 'lucide-react';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { RewardQqBinding } from '../components/RewardQqBinding';
import { ProgressBar } from '../components/ui/ProgressBar';
import { claimUserReward, getUserRewards, normalizeErrorMessage } from '../lib/api';
import { copyTextToClipboard } from '../lib/clipboard';
import { formatRewardTokens } from '../lib/format';
import type { RewardView } from '../lib/types';

type Props = {
  onNavigate: (path: string) => void;
  onNotify: (message: string, variant?: 'success' | 'error' | 'info') => void;
};

const count = new Intl.NumberFormat('zh-CN');

function DailyUsage({ label, remaining, total }: {
  label: string;
  remaining: number | null;
  total: number;
}) {
  const used = remaining == null ? 0 : Math.max(0, total - remaining);
  return (
    <div className="min-w-0 space-y-2.5 rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-3 py-2.5 dark:border-white/8 dark:bg-white/[0.025] sm:px-4">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <div className="flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5">
          <span className="text-xs font-medium text-neutral-600 dark:text-neutral-300">{label}</span>
          <span className="text-[11px] text-neutral-500 dark:text-neutral-400">已用</span>
          <span className="font-mono-num wrap-anywhere font-semibold text-neutral-900 dark:text-neutral-50">
            <strong className="text-xl">{count.format(used)}</strong>
            <span className="ml-1.5 text-[11px] font-normal text-neutral-500 dark:text-neutral-400">/ {count.format(total)}</span>
          </span>
        </div>
        {remaining != null && <span className="font-mono-num text-[11px] text-neutral-500 dark:text-neutral-400">
          剩余 {count.format(remaining)}
        </span>}
      </div>
      <ProgressBar label={`${label}使用量`} value={total > 0 ? used / total * 100 : 0}
        valueText={`已用 ${count.format(used)}，共 ${count.format(total)}`} />
    </div>
  );
}

export function RewardsPage({ onNavigate, onNotify }: Props) {
  const [data, setData] = useState<RewardView | null>(null);
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const [refreshing, setRefreshing] = useState(true);
  const [busy, setBusy] = useState(false);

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
  const groupStatus = data.group_status === 'deleted' ? '签到分组已删除'
    : data.group_status === 'disabled' ? '签到分组已停用'
    : data.group_status === 'unavailable' ? '签到分组不可用' : '';
  const available = data.active && !groupStatus;
  const qqReady = !data.qq || data.qq.status === 'joined';
  const qqAction = data.qq?.status === 'left' ? '请重新入群' : '请先完成入群验证';
  const participationRule = settings.qualifying_requests > 0
    ? `${data.qq ? '入群后，' : ''}当天完成 ${count.format(settings.qualifying_requests)} 次成功付费请求即可签到`
    : data.qq ? '加入指定 QQ 群后即可签到' : '活动期间每天都可以签到';
  const mayClaim = available && qqReady && !data.claimed && data.qualified_requests >= settings.qualifying_requests;
  const status = available ? '签到开放中' : data.active ? '签到暂停' : settings.enabled ? '签到未开始' : '签到已关闭';
  const tokenLimit = data.daily_tokens_total ?? settings.daily_tokens;
  const requestLimit = data.claimed ? data.daily_requests_total : settings.daily_requests;
  const inviteUrl = data.aff_code ? new URL(`/register?aff=${encodeURIComponent(data.aff_code)}`, window.location.origin).href : '';

  return (
    <div className="min-w-0 space-y-4">
      <section className="surface-card overflow-hidden rounded-2xl">
        <div className="border-b border-emerald-500/15 bg-emerald-500/5 px-4 py-3.5 sm:px-5">
          <div className="flex items-start justify-between gap-3">
            <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1.5">
              <h2 className="flex items-center gap-2 text-lg font-bold tracking-tight">
                <CalendarCheck className="h-5 w-5 text-emerald-600 dark:text-emerald-400" />签到奖励
              </h2>
              <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-xs text-neutral-600 dark:text-neutral-300">
                <span className="rounded-full border border-emerald-500/25 px-2 py-0.5 font-medium">{status}</span>
                {data.period && <span className="font-mono-num">第 {data.period.number} 期 · {data.period.starts_on} 至 {data.period.ends_on}</span>}
              </div>
            </div>
            <button type="button" aria-label="刷新签到进度" onClick={refresh}
              className="btn-secondary h-8 shrink-0 px-2.5 text-xs" disabled={busy || refreshing}>
              <RefreshCw className="h-3.5 w-3.5" />刷新
            </button>
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5 sm:px-5">
          <div className="min-w-0 flex-1 basis-52">
            <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
              <p className={`text-sm font-medium ${groupStatus && data.active ? 'text-amber-700 dark:text-amber-300' : ''}`}>
                {groupStatus && data.active ? groupStatus : participationRule}
              </p>
              <p className="text-xs text-neutral-500 dark:text-neutral-400">
                每日 {formatRewardTokens(tokenLimit)} Token{requestLimit != null ? ` · 最多 ${count.format(requestLimit)} 次成功请求` : ''}
              </p>
              {available && !data.claimed && settings.qualifying_requests > 0 && (
                <p className="text-xs text-emerald-700 dark:text-emerald-300">
                  今日有效请求 {count.format(data.qualified_requests)} / {count.format(settings.qualifying_requests)}
                </p>
              )}
            </div>
            {error && <p role="status" className="mt-2 text-xs text-amber-700 dark:text-amber-300">{error}</p>}
          </div>
          <button type="button" className="btn-primary h-9 px-4 text-xs disabled:opacity-55" disabled={!mayClaim || busy || refreshing}
            onClick={() => void apply(claimUserReward, '签到成功，今日额度已到账')}>
            <CalendarCheck className="h-4 w-4" />
            {data.active && groupStatus ? '暂不可领取' : data.claimed ? '今日已签到' : available && !qqReady ? qqAction : busy && mayClaim ? '领取中…' : available ? '领取今日额度' : '签到未开放'}
          </button>
        </div>
      </section>

      {data.qq && (
        <RewardQqBinding key={data.qq.group_number} membership={data.qq} onRefresh={refresh} onNotify={onNotify} />
      )}

      <section className="surface-card min-w-0 space-y-3 rounded-2xl p-3 sm:p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Zap className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />今日签到额度</h3>
          <span className="flex items-center gap-1 text-[11px] text-neutral-500">
            <Clock className="h-3 w-3 shrink-0" />{data.claimed ? '北京时间 00:00 重置' : '今日未领取'}
          </span>
        </div>
        <div className={`grid gap-2.5 ${requestLimit == null ? '' : 'lg:grid-cols-2'}`}>
          <DailyUsage label="Token 额度" remaining={data.claimed ? data.daily_remaining : null} total={tokenLimit} />
          {requestLimit != null && (
            <DailyUsage label="请求次数" remaining={data.daily_requests_remaining} total={requestLimit} />
          )}
        </div>
      </section>

      <div className="grid min-w-0 gap-4 lg:grid-cols-2">
        <section className="surface-card min-w-0 space-y-2.5 rounded-2xl p-4 sm:px-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
              <h3 className="flex items-center gap-2 text-sm font-semibold"><KeyRound className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />适用分组与模型</h3>
              {data.group_name && <span className="wrap-anywhere text-xs text-neutral-500">{data.group_name}</span>}
              {groupStatus && settings.enabled && <span className="rounded-md border border-amber-500/25 bg-amber-500/10 px-2 py-0.5 text-[11px] text-amber-700 dark:text-amber-300">{groupStatus}</span>}
            </div>
            <div className="flex flex-wrap gap-2">
              <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => onNavigate('/portal/keys')}>API 密钥<ArrowUpRight className="h-3.5 w-3.5" /></button>
            </div>
          </div>
          {settings.models.length > 0 && (
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-neutral-500">
              <span>{groupStatus ? '配置模型' : '可用模型'}</span>
              {settings.models.map((model) => (
                <code key={model} className="wrap-anywhere rounded-md bg-emerald-500/10 px-1.5 py-0.5 text-emerald-700 dark:text-emerald-300">{model}</code>
              ))}
            </div>
          )}
          <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
            使用任意 API 密钥调用该分组的指定模型，先抵扣今日签到额度，再抵扣长期邀请额度，超出部分按正常价格扣款。
            {requestLimit != null && ' 仅使用邀请额度的请求不占签到次数。'}
            {' 使用付费分组时，账户需有可用余额。'}
          </p>
        </section>

        <section className="surface-card min-w-0 space-y-2.5 rounded-2xl p-4 sm:px-5">
          <div className="flex min-h-8 flex-wrap items-center justify-between gap-2">
            <h3 className="flex items-center gap-2 text-sm font-semibold"><Gift className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />邀请好友</h3>
            {inviteUrl && <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => void copy(inviteUrl, '邀请链接')}><Copy className="h-3.5 w-3.5" />复制邀请链接</button>}
          </div>
          <dl className="flex flex-wrap items-baseline gap-x-4 gap-y-1 text-xs text-neutral-500 dark:text-neutral-400">
            <div className="flex items-baseline gap-1">
              <dt>已邀请</dt>
              <dd><strong className="font-mono-num text-sm text-neutral-900 dark:text-neutral-50">{count.format(data.invite_count)}</strong> 人</dd>
            </div>
            <div className="flex min-w-0 items-baseline gap-1">
              <dt className="shrink-0">累计获得</dt>
              <dd className="wrap-anywhere"><strong className="font-mono-num text-sm text-emerald-700 dark:text-emerald-300">{formatRewardTokens(data.invite_tokens_earned)}</strong> Token</dd>
            </div>
          </dl>
          <p className="text-xs text-neutral-500 dark:text-neutral-400">
            {data.active && inviteUrl && settings.invite_tokens > 0
              ? `每邀请一位好友注册，可获得 ${formatRewardTokens(settings.invite_tokens)} 长期 Token`
              : '邀请 Token 奖励当前未开放'}
          </p>
        </section>
      </div>
    </div>
  );
}
