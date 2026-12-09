type Layout = 'page' | 'table' | 'cards' | 'dialog';

export function LoadingSkeleton({ layout = 'page', label = '正在加载' }: { layout?: Layout; label?: string }) {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(true), 300);
    return () => window.clearTimeout(timer);
  }, []);
  if (!visible) return null;
  const bar = 'rounded-md bg-neutral-200/80 dark:bg-white/10';
  return (
    <div role="status" aria-label={label}>
      <div aria-hidden="true" className="space-y-4 motion-safe:animate-pulse">
        {layout === 'page' && (
          <div className="surface-card flex items-center justify-between gap-4 rounded-2xl p-5">
            <div className="space-y-2">
              <div className={`${bar} h-4 w-28`} />
              <div className={`${bar} h-2.5 w-40 sm:w-56`} />
            </div>
            <div className={`${bar} h-8 w-20 shrink-0`} />
          </div>
        )}
        {layout === 'cards' ? (
          <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
            {[0, 1, 2].map((card) => (
              <div key={card} className="surface-card space-y-3 rounded-2xl p-5">
                <div className={`${bar} h-4 w-32`} />
                <div className={`${bar} h-2.5 w-3/4`} />
                <div className={`${bar} h-7 w-full`} />
              </div>
            ))}
          </div>
        ) : (
          <div className={layout === 'page' ? 'surface-card rounded-2xl' : ''}>
            {Array.from({ length: layout === 'dialog' ? 3 : 5 }, (_, row) => (
              <div key={row} className="grid grid-cols-3 items-center gap-4 border-b border-neutral-200/60 px-5 py-4 last:border-0 dark:border-white/8">
                <div className={`${bar} h-3 w-4/5`} />
                <div className={`${bar} h-3 w-3/5`} />
                <div className={`${bar} h-3 w-1/2 justify-self-end`} />
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
import { useEffect, useState } from 'react';
