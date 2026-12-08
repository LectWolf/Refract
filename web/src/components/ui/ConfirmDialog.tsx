import { AlertTriangle } from 'lucide-react';
import { Dialog } from './Dialog';

interface ConfirmDialogProps {
  open: boolean;
  onClose: () => void;
  onConfirm: () => void;
  title: string;
  description: string;
  confirmLabel?: string;
  danger?: boolean;
  loading?: boolean;
}

export function ConfirmDialog({
  open,
  onClose,
  onConfirm,
  title,
  description,
  confirmLabel = '确认执行',
  danger = true,
  loading = false,
}: ConfirmDialogProps) {
  return (
    <Dialog open={open} onClose={onClose} title={title} maxWidthClass="max-w-md">
      <div className="space-y-4">
        <div
          className={`flex items-start gap-3 rounded-xl border p-3.5 text-xs leading-relaxed ${
            danger
              ? 'border-rose-500/25 bg-rose-500/6 text-rose-700 dark:text-rose-300'
              : 'border-amber-500/25 bg-amber-500/6 text-amber-700 dark:text-amber-300'
          }`}
        >
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span>{description}</span>
        </div>

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            onClick={onClose}
            disabled={loading}
            className="btn-secondary h-9 px-4 text-xs"
          >
            取消
          </button>
          <button
            type="button"
            disabled={loading}
            onClick={() => {
              onConfirm();
              onClose();
            }}
            className={
              danger
                ? 'inline-flex h-9 items-center justify-center rounded-[10px] bg-rose-600 px-4 text-xs font-medium text-white transition hover:bg-rose-700 disabled:opacity-50'
                : 'btn-primary h-9 px-4 text-xs disabled:opacity-50'
            }
          >
            {loading ? '处理中...' : confirmLabel}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
