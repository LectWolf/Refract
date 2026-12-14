import { copyTextToClipboard } from '../../lib/clipboard';
import { useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { AlertCircle, Check, CheckCircle2, Copy, Eye, Info, RotateCcw, X } from 'lucide-react';
import { createPortal } from 'react-dom';
import { Dialog } from './Dialog';

export interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

export interface ToastItem {
  id: string;
  message: string;
  variant: 'success' | 'error' | 'info';
  durationMs?: number;
  action?: ToastAction;
}

interface ToastViewportProps {
  items: ToastItem[];
  onDismiss: (id: string) => void;
}

function parseToastContent(raw: string): { summary: string; detail: string | null } {
  const trimmed = raw.trim();
  const braceIdx = trimmed.indexOf('{');
  if (braceIdx >= 0) {
    const prefix = trimmed.slice(0, braceIdx).replace(/[:：\s]+$/, '').trim();
    const jsonPart = trimmed.slice(braceIdx).trim();
    try {
      const parsed = JSON.parse(jsonPart) as {
        error?: { message?: string; type?: string; code?: string };
        message?: string;
      };
      const innerMsg = parsed?.error?.message || parsed?.message || '';
      const summaryBase = innerMsg
        ? prefix
          ? `${prefix}：${innerMsg}`
          : innerMsg
        : trimmed;
      const pretty = JSON.stringify(parsed, null, 2);
      return {
        summary: summaryBase.length > 110 ? `${summaryBase.slice(0, 108)}…` : summaryBase,
        detail: prefix ? `${prefix}\n\n${pretty}` : pretty,
      };
    } catch {
      // Not complete valid JSON — still offer detail modal when long.
      const summary = trimmed.length > 96 ? `${trimmed.slice(0, 94)}…` : trimmed;
      return { summary, detail: trimmed.length > 72 ? trimmed : null };
    }
  }
  if (trimmed.length > 96) {
    return {
      summary: `${trimmed.slice(0, 94)}…`,
      detail: trimmed,
    };
  }
  return { summary: trimmed, detail: null };
}

export function ToastViewport({ items, onDismiss }: ToastViewportProps) {
  const [detailState, setDetailState] = useState<{ summary: string; detail: string } | null>(null);
  const [copiedDetail, setCopiedDetail] = useState(false);
  const [runningAction, setRunningAction] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  if (typeof document === 'undefined') return null;

  return (
    <>
      {createPortal(
        <div
          aria-live="polite"
          className="pointer-events-none fixed inset-x-3 top-[74px] z-110 ml-auto flex max-w-sm flex-col gap-2.5 sm:right-5"
        >
          <AnimatePresence initial={false}>
            {items.map((item) => {
              const durationSec = (item.durationMs ?? (item.variant === 'error' ? 5200 : 3600)) / 1000;
              const { summary, detail } = parseToastContent(item.message);
              const badge =
                item.variant === 'error' ? (
                  <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-rose-500/12 text-rose-600 dark:bg-rose-500/20 dark:text-rose-400">
                    <AlertCircle className="h-4 w-4" />
                  </span>
                ) : item.variant === 'info' ? (
                  <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-sky-500/12 text-sky-600 dark:bg-sky-500/20 dark:text-sky-400">
                    <Info className="h-4 w-4" />
                  </span>
                ) : (
                  <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-emerald-500/12 text-emerald-600 dark:bg-emerald-500/20 dark:text-emerald-400">
                    <CheckCircle2 className="h-4 w-4" />
                  </span>
                );

              const progressColor =
                item.variant === 'error'
                  ? 'bg-rose-500/70'
                  : item.variant === 'info'
                    ? 'bg-sky-500/70'
                    : 'bg-emerald-500/70';

              return (
                <motion.div
                  key={item.id}
                  layout
                  initial={{ opacity: 0, y: -14, scale: 0.96 }}
                  animate={{ opacity: 1, y: 0, scale: 1 }}
                  exit={{ opacity: 0, y: -10, scale: 0.95 }}
                  transition={{ type: 'spring', stiffness: 420, damping: 32 }}
                  className="pointer-events-auto relative overflow-hidden rounded-2xl border border-neutral-200/90 bg-white/95 p-3.5 shadow-xl shadow-black/8 backdrop-blur-xl dark:border-white/12 dark:bg-[#16161A]/95 dark:shadow-black/60"
                >
                  <div className="flex items-start gap-3">
                    {badge}
                    <div className="min-w-0 flex-1 pt-0.5">
                      <div className="line-clamp-3 wrap-anywhere text-xs leading-relaxed font-medium text-neutral-800 dark:text-neutral-100">
                        {summary}
                      </div>
                      {(detail || item.action) && (
                        <div className="mt-2 flex flex-wrap items-center gap-2">
                          {detail && (
                            <button
                              type="button"
                              onClick={() => {
                                setCopiedDetail(false);
                                setDetailState({ summary, detail });
                                onDismiss(item.id);
                              }}
                              className="inline-flex items-center gap-1 rounded-lg border border-neutral-200/90 bg-neutral-100/80 px-2.5 py-1 text-[11px] font-medium text-neutral-700 transition hover:bg-neutral-200/70 dark:border-white/12 dark:bg-white/8 dark:text-neutral-200 dark:hover:bg-white/14"
                            >
                              <Eye className="h-3 w-3" />
                              查看详情
                            </button>
                          )}
                          {item.action && (
                            <button
                              type="button"
                              disabled={runningAction === item.id}
                              onClick={async () => {
                                setRunningAction(item.id);
                                setActionError(null);
                                try {
                                  await item.action?.onClick();
                                  onDismiss(item.id);
                                } catch {
                                  setActionError(item.id);
                                } finally {
                                  setRunningAction(null);
                                }
                              }}
                              className="inline-flex min-w-0 max-w-full items-center gap-1 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-2.5 py-1 text-left text-[11px] font-semibold text-emerald-700 transition hover:bg-emerald-500/20 dark:text-emerald-300"
                            >
                              <RotateCcw className="h-3 w-3 shrink-0" />
                              <span className="min-w-0 wrap-anywhere">{item.action.label}</span>
                            </button>
                          )}
                          {actionError === item.id && <span className="text-[11px] text-rose-600 dark:text-rose-400">撤回失败，请重试</span>}
                        </div>
                      )}
                    </div>
                    <button
                      type="button"
                      aria-label="关闭通知"
                      onClick={() => onDismiss(item.id)}
                      className="shrink-0 rounded-lg p-1 text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-700 dark:hover:bg-white/10 dark:hover:text-neutral-100"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                  <motion.div
                    initial={{ scaleX: 1 }}
                    animate={{ scaleX: 0 }}
                    transition={{ duration: durationSec, ease: 'linear' }}
                    style={{ transformOrigin: 'left' }}
                    className={`absolute right-0 bottom-0 left-0 h-0.5 ${progressColor}`}
                  />
                </motion.div>
              );
            })}
          </AnimatePresence>
        </div>,
        document.body,
      )}

      <Dialog
        open={Boolean(detailState)}
        onClose={() => setDetailState(null)}
        title="错误详情"
        description="完整上游返回报文与诊断信息"
        maxWidthClass="max-w-xl"
      >
        {detailState && (
          <div className="space-y-3.5 text-xs">
            <div className="rounded-xl border border-rose-500/25 bg-rose-500/8 px-3.5 py-2.5 break-words font-medium text-rose-700 dark:text-rose-300">
              {detailState.summary}
            </div>
            <pre className="max-h-80 overflow-auto whitespace-pre-wrap break-all rounded-xl border border-neutral-200/80 bg-[#F4F5F7] p-3 font-mono text-[11px] leading-relaxed text-neutral-700 dark:border-white/10 dark:bg-black/35 dark:text-neutral-200">
              {detailState.detail}
            </pre>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={async () => {
                  if (!await copyTextToClipboard(detailState.detail)) return;
                  setCopiedDetail(true);
                  setTimeout(() => setCopiedDetail(false), 1800);
                }}
                className="btn-secondary h-9 px-3.5 text-xs"
              >
                {copiedDetail ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
                {copiedDetail ? '已复制' : '复制完整信息'}
              </button>
              <button
                type="button"
                onClick={() => setDetailState(null)}
                className="btn-primary h-9 px-4 text-xs"
              >
                关闭
              </button>
            </div>
          </div>
        )}
      </Dialog>
    </>
  );
}
