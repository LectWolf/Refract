import { AnimatePresence, motion } from 'framer-motion';
import { X } from 'lucide-react';
import { useEffect, useId, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

interface DialogProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  description?: string;
  maxWidthClass?: string;
  hideHeader?: boolean;
  noPadding?: boolean;
  children: ReactNode;
}

export function Dialog({
  open,
  onClose,
  title = '',
  description,
  maxWidthClass = 'max-w-xl',
  hideHeader = false,
  noPadding = false,
  children,
}: DialogProps) {
  const titleId = useId();
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented) onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (typeof document === 'undefined') return null;

  return createPortal(
    <AnimatePresence>
      {open && (
        <div className="fixed inset-0 z-80 flex items-center justify-center p-3 sm:p-4">
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.16 }}
            onClick={onClose}
            className="fixed inset-0 bg-black/50 backdrop-blur-xs dark:bg-black/70"
          />
          <motion.div
            role="dialog"
            aria-modal="true"
            aria-labelledby={hideHeader ? undefined : titleId}
            aria-label={hideHeader ? title || undefined : undefined}
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 8 }}
            transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
            className={`surface-card relative z-10 flex max-h-[90dvh] w-full flex-col ${maxWidthClass} rounded-2xl shadow-2xl ${
              noPadding ? 'overflow-hidden p-0' : 'p-4 sm:p-6'
            }`}
          >
            {!hideHeader && (
              <div className="mb-4 flex shrink-0 items-start justify-between gap-4">
                <div className="min-w-0 wrap-anywhere">
                  <h4 id={titleId} className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
                    {title}
                  </h4>
                  {description && (
                    <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                      {description}
                    </p>
                  )}
                </div>
                <button
                  type="button"
                  onClick={onClose}
                  className="shrink-0 rounded-lg p-1.5 text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-700 dark:hover:bg-white/10 dark:hover:text-neutral-100"
                >
                  <X className="h-4 w-4" />
                </button>
              </div>
            )}
            <div className={`min-h-0 flex-1 overflow-y-auto ${noPadding ? '' : 'pr-1'}`}>
              {children}
            </div>
          </motion.div>
        </div>
      )}
    </AnimatePresence>,
    document.body,
  );
}
