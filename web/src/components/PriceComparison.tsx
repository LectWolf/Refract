import { formatCnyShort } from '../lib/format';
import type { OriginalPriceDisplay } from '../lib/types';

export function PriceComparison({ original, current, originalDisplay, unit, tone = 'accent' }: {
  original: number | null | undefined;
  current: number | null | undefined;
  originalDisplay?: OriginalPriceDisplay | null;
  unit?: string;
  tone?: 'accent' | 'neutral';
}) {
  if (current == null) return <span>—</span>;
  const currentText = formatCnyShort(current);
  const originalCny = original == null ? null : formatCnyShort(original);
  const originalText = originalDisplay?.currency === 'usd' && originalCny
    ? `$${originalCny.slice(1)}`
    : originalCny;
  return (
    <span className="font-mono-num flex flex-wrap items-baseline justify-end gap-x-2 text-right">
      {originalText !== null && originalText !== currentText && (original !== 0 || current !== 0) && (
        <s aria-label={`原价 ${originalText}`} className="text-neutral-500 dark:text-neutral-400">
          {originalText}{unit && ` ${unit}`}
        </s>
      )}
      <span className={tone === 'accent' ? 'font-semibold text-emerald-700 dark:text-emerald-400' : 'font-semibold'}>
        {currentText}{unit && <span className="ml-1 text-neutral-500 dark:text-neutral-400">{unit}</span>}
      </span>
    </span>
  );
}
