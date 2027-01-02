import { useEffect, useRef, useState } from 'react';
import { ArrowUpRight, Copy, MessageCircle } from 'lucide-react';
import { issueQqRewardCode, normalizeErrorMessage, verifyQqRewardMembership } from '../lib/api';
import { copyTextToClipboard } from '../lib/clipboard';
import type { QqRewardMembership } from '../lib/types';

type Props = {
  membership: QqRewardMembership;
  onRefresh: () => void;
  onNotify: (message: string, variant?: 'success' | 'error' | 'info') => void;
};

export function RewardQqBinding({ membership, onRefresh, onNotify }: Props) {
  const [code, setCode] = useState<Awaited<ReturnType<typeof issueQqRewardCode>> | null>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const refreshRef = useRef(onRefresh);
  refreshRef.current = onRefresh;
  const seconds = code ? Math.max(0, Math.ceil((code.expires_at * 1000 - now) / 1000)) : 0;
  const joined = membership.status === 'joined';
  const needsRejoin = membership.status === 'left';
  const codeActive = !joined && seconds > 0;

  useEffect(() => {
    if (!codeActive) return;
    const interval = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, [codeActive]);

  useEffect(() => {
    if (!codeActive) return;
    const controller = new AbortController();
    let timer = 0;
    const poll = async () => {
      try {
        const next = await verifyQqRewardMembership(controller.signal);
        if (controller.signal.aborted) return;
        if (next?.status === 'joined') {
          refreshRef.current();
          return;
        }
      } catch {
        if (controller.signal.aborted) return;
      }
      timer = window.setTimeout(() => void poll(), 3000);
    };
    timer = window.setTimeout(() => void poll(), 1500);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [codeActive]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    try { await action(); }
    catch (error) { onNotify(normalizeErrorMessage((error as Error).message), 'error'); }
    finally { setBusy(false); }
  }

  async function copy(value: string) {
    const ok = await copyTextToClipboard(value);
    onNotify(ok ? '已复制' : '复制失败', ok ? 'success' : 'error');
  }

  const badge = joined ? '已完成' : needsRejoin ? '请重新入群' : '待入群验证';
  return (
    <section className="surface-card space-y-3 rounded-2xl p-4 sm:px-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><MessageCircle className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />QQ 入群验证</h3>
          <span className={`rounded-md px-2 py-0.5 text-[11px] ${joined ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300' : 'bg-amber-500/10 text-amber-800 dark:text-amber-300'}`}>{badge}</span>
        </div>
        {membership.join_url && !joined && <a href={membership.join_url} target="_blank" rel="noopener noreferrer" className="btn-secondary h-8 px-2.5 text-xs">{needsRejoin ? '重新加群' : '去加群'}<ArrowUpRight className="h-3.5 w-3.5" /></a>}
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-neutral-600 dark:text-neutral-300">
        <span>QQ群 <strong className="font-mono-num text-neutral-900 dark:text-neutral-50">{membership.group_number}</strong></span>
        {!joined && !needsRejoin && <span>加入指定 QQ 群即可参与签到。</span>}
      </div>
      {!joined && (
        <div className="space-y-2 rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-3 text-xs dark:border-white/8 dark:bg-white/5">
          {code && seconds > 0 ? <>
            <div className="flex flex-wrap items-center gap-2">
              <strong className="font-mono-num text-xl tracking-[.2em]">{code.code}</strong>
              <span className="text-neutral-500">剩余 {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, '0')}</span>
              <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={() => void copy(code.code)}><Copy className="h-3.5 w-3.5" />复制验证码</button>
              <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={() => void copy('/绑定 ' + code.code)}>复制群内命令</button>
            </div>
            <p className="leading-relaxed text-neutral-600 dark:text-neutral-300">新成员把验证码填进入群申请。已在群里请 @机器人，再发送 <code>/绑定 {code.code}</code>。绑定成功后，签到状态会自动更新。</p>
          </> : <>
            <p className="leading-relaxed text-neutral-600 dark:text-neutral-300">领取验证码后，在入群申请中填写。已在群里可用 <code>@机器人 /绑定 六位验证码</code> 完成验证。</p>
            <button type="button" className="btn-primary h-8 px-3 text-xs" disabled={busy} onClick={() => void run(async () => {
              setCode(await issueQqRewardCode());
              setNow(Date.now());
            })}>{busy ? '处理中…' : code ? '重新获取验证码' : '获取验证码'}</button>
          </>}
        </div>
      )}
    </section>
  );
}
