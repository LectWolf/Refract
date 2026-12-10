import { ArrowUpCircle, RefreshCw } from 'lucide-react';
import type { VersionCheckResult } from '../lib/types';
import { MarkdownRenderer } from './MarkdownRenderer';
import { Dialog } from './ui/Dialog';

interface Props {
  open: boolean;
  onClose: () => void;
  currentVersion: string;
  result: VersionCheckResult | null;
  checking: boolean;
  error: string | null;
  onCheck: () => void;
}

export function VersionDialog({ open, onClose, currentVersion, result, checking, error, onCheck }: Props) {
  return (
    <Dialog open={open} onClose={onClose} title="版本更新" maxWidthClass="max-w-2xl">
      <div className="flex min-h-0 flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-3 text-sm">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-neutral-500 dark:text-neutral-400">当前 v{currentVersion}</span>
            {result?.has_update && (
              <span className="inline-flex items-center gap-1.5 rounded-lg bg-blue-500/10 px-2 py-1 font-medium text-blue-700 dark:text-blue-300">
                <ArrowUpCircle className="h-3.5 w-3.5" />
                v{result.latest_version}
              </span>
            )}
          </div>
          <button type="button" className="btn-secondary px-3 py-1.5 text-xs" onClick={onCheck} disabled={checking}>
            <RefreshCw className={`h-3.5 w-3.5 ${checking ? 'animate-spin' : ''}`} />
            检查更新
          </button>
        </div>
        {(error || result?.check_error) && (
          <p role="alert" className="text-sm text-rose-600 dark:text-rose-400">{error || result?.check_error}</p>
        )}
        {result && !result.check_error && !result.has_update && (
          <p className="text-sm text-neutral-500 dark:text-neutral-400">当前已是最新版本</p>
        )}
        {result?.has_update && (
          <div className="min-h-0 overflow-auto rounded-xl bg-neutral-100 p-3 dark:bg-white/5">
            <h5 className="mb-2 text-sm font-semibold">更新内容</h5>
            {result.release_notes
              ? <MarkdownRenderer content={result.release_notes} />
              : <p className="text-sm text-neutral-500">该版本暂无更新说明</p>}
          </div>
        )}
      </div>
    </Dialog>
  );
}
