import { formatMultiplierValue } from './format';

const TIER_ORDER: Record<string, number> = {
  '1k': 1,
  '1.5k': 2,
  '2k': 3,
  '3k': 4,
  '4k': 5,
};

const TIER_RANGE_DESC: Record<string, string> = {
  '1k': '≤1200px',
  '1.5k': '≤1792px',
  '2k': '≤2560px',
  '3k': '≤3072px',
};

export interface SortedResolutionTier {
  key: string;
  label: string;
  rangeHint: string | null;
  nano: number;
}

export function sortResolutionTiers(overrides?: Record<string, number>): SortedResolutionTier[] {
  if (!overrides) return [];
  return Object.entries(overrides)
    .map(([key, nano]) => {
      const lower = key.trim().toLowerCase();
      return {
        key,
        lower,
        label: lower.endsWith('k') ? key.toUpperCase() : key,
        rangeHint: lower === '4k' ? (overrides['3k'] != null || overrides['3K'] != null ? '>3072px' : '>2560px') : TIER_RANGE_DESC[lower] ?? null,
        nano,
      };
    })
    .sort((a, b) => {
      const oa = TIER_ORDER[a.lower] ?? Number.POSITIVE_INFINITY;
      const ob = TIER_ORDER[b.lower] ?? Number.POSITIVE_INFINITY;
      if (oa !== ob) return oa - ob;
      const na = parseFloat(a.lower.replace(/k$/i, ''));
      const nb = parseFloat(b.lower.replace(/k$/i, ''));
      if (Number.isFinite(na) && Number.isFinite(nb) && na !== nb) {
        return na - nb;
      }
      return a.key.localeCompare(b.key);
    })
    .map(({ key, label, rangeHint, nano }) => ({ key, label, rangeHint, nano }));
}

export function formatHourWindow(startHour: number, endHour: number): string {
  const pad = (h: number) => `${String(h).padStart(2, '0')}:00`;
  return `${pad(startHour)}–${pad(endHour)}`;
}

export function formatMultiplierBadge(bps = 10_000): string {
  return bps === 0 ? '免费' : `${formatMultiplierValue(bps)}x`;
}

export function formatContextThreshold(tokens: number): string {
  if (tokens >= 1000 && tokens % 1000 === 0) {
    return `${tokens / 1000}K`;
  }
  return tokens.toLocaleString();
}
