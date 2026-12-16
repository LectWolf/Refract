import { useEffect, useState } from 'react';
import { CalendarCheck, Clock, Gift, X } from 'lucide-react';
import { claimUserReward, getRewardReminder, normalizeErrorMessage } from '../lib/api';
import { formatRewardTokens } from '../lib/format';
import type { RewardReminderData } from '../lib/types';
import { Checkbox } from './ui/Checkbox';
import { Dialog } from './ui/Dialog';

export function RewardReminder({ userId, blocked, onClaimed, onNotify }: {
  userId: string;
  blocked: boolean;
  onClaimed: () => void;
  onNotify: (message: string, variant?: 'success' | 'error') => void;
}) {
  const [reminder, setReminder] = useState<RewardReminderData | null>(null);
  const [muted, setMuted] = useState(false);
  const [busy, setBusy] = useState(false);
  const preference = `refract_reward_reminder:${userId}`;

  useEffect(() => {
    const controller = new AbortController();
    let lastChecked = 0;
    const check = async () => {
      if (document.hidden || localStorage.getItem(preference) === 'off' || Date.now() - lastChecked < 60_000) return;
      lastChecked = Date.now();
      try {
        const next = await getRewardReminder(controller.signal);
        if (!controller.signal.aborted) {
          setReminder(next && sessionStorage.getItem(preference) !== next.day ? next : null);
        }
      } catch { /* Keep the console usable during transient failures. */ }
    };
    void check();
    const timer = window.setInterval(() => void check(), 60_000);
    document.addEventListener('visibilitychange', check);
    return () => {
      controller.abort();
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', check);
    };
  }, [preference]);

  function dismiss() {
    if (reminder) sessionStorage.setItem(preference, reminder.day);
    if (muted) localStorage.setItem(preference, 'off');
    setReminder(null);
    setMuted(false);
  }

  async function claim() {
    setBusy(true);
    try {
      await claimUserReward();
      dismiss();
      onClaimed();
      onNotify('签到成功，今日额度已到账', 'success');
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open={Boolean(reminder) && !blocked} onClose={() => { if (!busy) dismiss(); }} title="今日可以签到" maxWidthClass="max-w-sm" hideHeader noPadding>
      {reminder && <>
        <div className="relative border-b border-emerald-600/15 bg-[radial-gradient(ellipse_at_top,rgba(16,185,129,0.20),transparent_80%)] px-5 pt-7 pb-5 text-center dark:bg-[radial-gradient(ellipse_at_top,rgba(16,185,129,0.22),transparent_80%)]">
          <button type="button" aria-label="关闭签到提醒" onClick={dismiss} disabled={busy}
            className="absolute top-3 right-3 rounded-lg p-1.5 text-neutral-500 hover:bg-neutral-500/10 dark:text-neutral-400">
            <X className="h-4 w-4" />
          </button>
          <div className="mx-auto mb-3 flex h-12 w-12 items-center justify-center rounded-2xl border border-emerald-600/20 bg-emerald-500/12 text-emerald-700 shadow-sm dark:text-emerald-300">
            <Gift aria-hidden="true" className="h-6 w-6" />
          </div>
          <h2 className="text-base font-semibold">今日可以签到</h2>
          <div className="mt-1.5 flex flex-wrap items-baseline justify-center gap-x-2">
            <strong className="font-mono-num wrap-anywhere text-4xl font-bold tracking-tight text-emerald-700 dark:text-emerald-300">{formatRewardTokens(reminder.tokens)}</strong>
            <span className="text-sm font-medium text-neutral-600 dark:text-neutral-300">Token</span>
          </div>
          <div className="mt-3 flex flex-wrap items-center justify-center gap-x-2 gap-y-1 text-xs text-neutral-600 dark:text-neutral-400">
            <span className="inline-flex items-center gap-1"><Clock aria-hidden="true" className="h-3.5 w-3.5" />今晚 24:00 前有效</span>
            {reminder.requests != null && <span>· 最多 {reminder.requests.toLocaleString('zh-CN')} 次成功请求</span>}
          </div>
        </div>
        <div className="space-y-3 px-4 py-4 sm:px-5">
          <button type="button" className="btn-primary h-10 w-full justify-center text-sm" onClick={() => void claim()} disabled={busy}>
            <CalendarCheck className="h-4 w-4" />{busy ? '签到中…' : '立即签到'}
          </button>
          <div className="flex items-center justify-between gap-3">
            <Checkbox checked={muted} onChange={setMuted} label="不再提示" disabled={busy} />
            <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={dismiss} disabled={busy}>取消</button>
          </div>
        </div>
      </>}
    </Dialog>
  );
}
