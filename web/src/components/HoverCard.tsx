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

interface HoverCardProps {
  trigger: ReactNode;
  children: ReactNode;
  align?: 'left' | 'right' | 'center';
  side?: 'top' | 'bottom';
  widthClass?: string;
  className?: string;
}

export function HoverCard({
  trigger,
  children,
  align = 'left',
  side = 'bottom',
  widthClass = 'w-72',
  className = '',
}: HoverCardProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLDivElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const [coords, setCoords] = useState<{ top: number; left: number; ready: boolean }>({
    top: -9999,
    left: -9999,
    ready: false,
  });

  const openTimer = useRef<number | null>(null);

  const clearTimers = () => {
    if (openTimer.current) {
      window.clearTimeout(openTimer.current);
      openTimer.current = null;
    }
  };

  useEffect(() => () => clearTimers(), []);

  const updatePosition = useCallback(() => {
    const tr = triggerRef.current;
    const el = cardRef.current;
    if (!tr || !el) return;
    const rect = tr.getBoundingClientRect();
    const cardW = el.offsetWidth || 288;
    const cardH = el.offsetHeight || 160;
    const gap = 8;
    const vw = window.innerWidth;
    const vh = window.innerHeight;

    let top = side === 'top' ? rect.top - cardH - gap : rect.bottom + gap;
    if (side === 'bottom' && top + cardH > vh - 12 && rect.top - cardH - gap > 12) {
      top = rect.top - cardH - gap;
    } else if (side === 'top' && top < 12 && rect.bottom + gap + cardH < vh - 12) {
      top = rect.bottom + gap;
    }
    top = Math.max(12, Math.min(top, vh - cardH - 12));

    let left =
      align === 'right'
        ? rect.right - cardW
        : align === 'center'
          ? rect.left + rect.width / 2 - cardW / 2
          : rect.left;
    left = Math.max(12, Math.min(left, vw - cardW - 12));

    setCoords({ top, left, ready: true });
  }, [align, side]);

  useLayoutEffect(() => {
    if (!open) {
      setCoords((c) => ({ ...c, ready: false }));
      return;
    }
    const raf = window.requestAnimationFrame(updatePosition);
    window.addEventListener('scroll', updatePosition, true);
    window.addEventListener('resize', updatePosition);
    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener('scroll', updatePosition, true);
      window.removeEventListener('resize', updatePosition);
    };
  }, [open, updatePosition]);

  const handleEnter = () => {
    clearTimers();
    openTimer.current = window.setTimeout(() => setOpen(true), 80);
  };

  const handleLeave = () => {
    clearTimers();
    setOpen(false);
  };

  return (
    <div
      ref={triggerRef}
      className={`inline-flex ${className}`}
      onMouseEnter={handleEnter}
      onMouseLeave={handleLeave}
    >
      <div className="inline-flex w-full cursor-default">{trigger}</div>
      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && (
              <motion.div
                ref={cardRef}
                role="tooltip"
                initial={{ opacity: 0, scale: 0.96, y: side === 'top' ? 4 : -4 }}
                animate={{ opacity: coords.ready ? 1 : 0, scale: 1, y: 0 }}
                exit={{ opacity: 0, scale: 0.96, y: side === 'top' ? 4 : -4 }}
                transition={{ duration: 0.12, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  position: 'fixed',
                  top: coords.top,
                  left: coords.left,
                  zIndex: 90,
                }}
                className={`pointer-events-none ${widthClass} rounded-xl border border-neutral-200/90 bg-white/95 p-3.5 text-left text-xs text-neutral-700 shadow-xl shadow-black/10 backdrop-blur-xl dark:border-neutral-800 dark:bg-[#16161A]/95 dark:text-neutral-200 dark:shadow-black/60`}
              >
                {children}
              </motion.div>
            )}
          </AnimatePresence>,
          document.body,
        )}
    </div>
  );
}
