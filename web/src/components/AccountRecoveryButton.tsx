import { RotateCcw } from 'lucide-react';

export function AccountRecoveryButton({ busy, onRecover }: { busy: boolean; onRecover: () => void }) {
  return (
    <button
      type="button"
      disabled={busy}
      onClick={onRecover}
      title="清除本站的异常标记并允许再次调度"
      className="inline-flex items-center gap-1 rounded-full border border-emerald-500/40 bg-emerald-500/10 px-2 py-0.5 text-[10px] font-semibold text-emerald-700 transition hover:bg-emerald-500/20 dark:text-emerald-300"
    >
      <RotateCcw className={`h-2.5 w-2.5 ${busy ? 'animate-spin' : ''}`} />
      恢复调度
    </button>
  );
}
