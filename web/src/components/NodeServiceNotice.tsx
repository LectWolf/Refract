import { useState } from 'react';
import { CirclePause } from 'lucide-react';
import { requestNodeResume } from '../lib/api';
import type { NodeServiceStatus } from '../lib/types';
import { HoverCard } from './HoverCard';
import { ConfirmDialog } from './ui/ConfirmDialog';

export function NodeServiceNotice({ status, onUpdate, onNotify }: {
  status: NodeServiceStatus;
  onUpdate: (status: NodeServiceStatus) => void;
  onNotify: (message: string, kind: 'success' | 'error' | 'info') => void;
}) {
  const [confirming, setConfirming] = useState(false);
  const [requesting, setRequesting] = useState(false);
  const reason = status.reason || '本站正在等待主备切换';

  async function resume() {
    if (requesting || status.resume_pending) return;
    setRequesting(true);
    try {
      const updated = await requestNodeResume();
      onUpdate(updated);
      if (updated.resume_pending) onNotify('已提交恢复请求，正在等待写入权交接', 'info');
      else if (!updated.paused) onNotify('本站已恢复服务', 'success');
    } catch (error) {
      onNotify(error instanceof Error ? error.message : '恢复服务失败', 'error');
    } finally {
      setRequesting(false);
    }
  }

  return (
    <div className="shrink-0 px-3 pb-2">
      <HoverCard side="top" className="w-full" widthClass="w-64 max-w-[calc(100vw-24px)]" trigger={
        <button type="button" onClick={() => setConfirming(true)} disabled={requesting || status.resume_pending}
          aria-label="暂停服务，查看原因并申请恢复"
          className="flex min-h-9 w-full items-center gap-2 rounded-lg border border-rose-500/30 bg-rose-500/10 px-2.5 text-left text-xs font-semibold text-rose-700 hover:bg-rose-500/15 dark:text-rose-300">
          <CirclePause className="size-4 shrink-0" aria-hidden />
          <span className="flex-1">暂停服务</span>
          <span className="text-[11px] font-medium">{status.resume_pending ? '等待交接' : requesting ? '提交中…' : '恢复'}</span>
        </button>
      }>
        <p className="font-medium">暂停服务</p>
        <p className="mt-1 leading-relaxed text-neutral-500 dark:text-neutral-400">{reason}</p>
      </HoverCard>
      <ConfirmDialog open={confirming} onClose={() => setConfirming(false)} onConfirm={() => void resume()}
        title="恢复本站服务" description={`${reason}。确认后请求交接，本站取得写入权后继续接收业务请求。`}
        confirmLabel="确认恢复" danger={false} loading={requesting || status.resume_pending} />
    </div>
  );
}
