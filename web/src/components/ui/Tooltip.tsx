import { AnimatePresence, motion } from 'framer-motion';
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';

interface TooltipProps {
  content: ReactNode;
  children: ReactNode;
  maxWidth?: number;
  disabled?: boolean;
  className?: string;
}

export function Tooltip({
  content,
  children,
  maxWidth = 360,
  disabled = false,
  className = '',
}: TooltipProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLSpanElement>(null);
  const tipRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ top: number; left: number; placeTop: boolean }>({
    top: -9999,
    left: -9999,
    placeTop: true,
  });

  const updatePos = useCallback(() => {
    const tr = triggerRef.current;
    if (!tr) return;
    const rect = tr.getBoundingClientRect();
    const tipRect = tipRef.current?.getBoundingClientRect();
    const width = tipRect?.width || Math.min(maxWidth, window.innerWidth - 16);
    const height = tipRect?.height || 64;
    const spaceAbove = rect.top;
    const spaceBelow = window.innerHeight - rect.bottom;
    const placeTop = spaceAbove >= height + 10 || spaceAbove >= spaceBelow;
    const top = placeTop
      ? Math.max(8, rect.top - height - 8)
      : Math.min(window.innerHeight - height - 8, rect.bottom + 8);
    const centerLeft = rect.left + rect.width / 2 - width / 2;
    const left = Math.max(8, Math.min(centerLeft, window.innerWidth - width - 8));
    setPos({ top, left, placeTop });
  }, [maxWidth]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePos();
    const raf = window.requestAnimationFrame(updatePos);
    window.addEventListener('scroll', updatePos, true);
    window.addEventListener('resize', updatePos);
    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener('scroll', updatePos, true);
      window.removeEventListener('resize', updatePos);
    };
  }, [open, updatePos]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [open]);

  if (disabled || !content) {
    return <>{children}</>;
  }

  return (
    <>
      <span
        ref={triggerRef}
        tabIndex={0}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => setOpen(false)}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        className={`inline-flex items-center ${className}`}
      >
        {children}
      </span>

      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && (
              <motion.div
                ref={tipRef}
                role="tooltip"
                initial={{ opacity: 0, y: pos.placeTop ? 4 : -4, scale: 0.98 }}
                animate={{ opacity: 1, y: 0, scale: 1 }}
                exit={{ opacity: 0, y: pos.placeTop ? 4 : -4, scale: 0.98 }}
                transition={{ duration: 0.12, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  position: 'fixed',
                  top: pos.top,
                  left: pos.left,
                  maxWidth: `min(${maxWidth}px, calc(100vw - 16px))`,
                  zIndex: 180,
                }}
                className="pointer-events-none rounded-xl border border-neutral-200/90 bg-white/98 px-3 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-all text-neutral-700 shadow-2xl shadow-black/15 backdrop-blur-xl dark:border-white/15 dark:bg-[#14151B]/98 dark:text-neutral-200 dark:shadow-black/75"
              >
                {content}
              </motion.div>
            )}
          </AnimatePresence>,
          document.body,
        )}
    </>
  );
}
