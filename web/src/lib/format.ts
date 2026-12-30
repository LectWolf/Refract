import type { GroupCategory, Protocol } from './types';

export const NANO_PER_CNY = 1_000_000_000;

const accountNameOrder = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' });

export function compareAccountNames(a: { name: string; id: string }, b: { name: string; id: string }) {
  return accountNameOrder.compare(a.name, b.name) || a.id.localeCompare(b.id);
}

export function cnyToNano(cny: number): number {
  if (!Number.isFinite(cny)) return 0;
  return Math.round(cny * NANO_PER_CNY);
}

export function nanoToCnyNumber(nano: number): number {
  return nano / NANO_PER_CNY;
}

export function formatCny(nano: number, decimals = 6): string {
  const value = nano / NANO_PER_CNY;
  return `¥${value.toFixed(decimals)}`;
}

export function formatCnySmartNumber(value: number): string {
  if (!Number.isFinite(value) || value === 0) return '0.00';
  const sign = value < 0 ? '-' : '';
  const abs = Math.abs(value);
  const fixed6 = abs.toFixed(6);
  const [intPart, decPart = '000000'] = fixed6.split('.');
  const trimmed = decPart.replace(/0+$/, '');
  const finalDec = trimmed.length <= 2 ? trimmed.padEnd(2, '0') : trimmed;
  return `${sign}${intPart}.${finalDec}`;
}

export function formatCnyShort(nano: number): string {
  const value = nano / NANO_PER_CNY;
  return `¥${formatCnySmartNumber(value)}`;
}

export function formatPercent(rate: number): string {
  return `${(rate * 100).toFixed(1)}%`;
}

export function formatMultiplierValue(bps: number | null | undefined): string {
  return bps == null ? '' : String(bps / 10_000);
}

export function formatMultiplier(bps: number): string {
  if (bps === 0) return '0.000x (免费)';
  // Preserve the fourth decimal when the upstream reports individual basis points.
  const decimals = bps % 10 === 0 ? 3 : 4;
  return `${(bps / 10_000).toFixed(decimals)}x`;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return '-';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val.toFixed(idx === 0 ? 0 : 1)} ${units[idx]}`;
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return '-';
  if (ms >= 1000) return `${(ms / 1000).toFixed(2)}s`;
  return `${Math.round(ms)}ms`;
}

export function formatCompactTokens(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n)) return '0';
  if (n >= 1_000_000_000_000) return `${(n / 1_000_000_000_000).toFixed(2)}T`;
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

const rewardTokenNumber = new Intl.NumberFormat('zh-CN', { maximumFractionDigits: 0 });

export function formatRewardTokens(tokens: number): string {
  return rewardTokenNumber.format(tokens);
}

export const ALL_PROTOCOLS: Protocol[] = [
  'open_ai_chat',
  'open_ai_responses',
  'anthropic_messages',
  'gemini_gen_ai',
  'open_ai_image',
  'gemini_image',
];

export const PROTOCOL_LABELS: Record<Protocol, string> = {
  open_ai_chat: 'OpenAI Chat',
  open_ai_responses: 'OpenAI Responses',
  anthropic_messages: 'Anthropic Messages',
  gemini_gen_ai: 'Gemini GenAI',
  open_ai_image: 'GPT Image',
  gemini_image: 'Gemini Image',
};

export const PROTOCOL_SHORT_LABELS: Record<Protocol, string> = {
  open_ai_chat: 'Chat',
  open_ai_responses: 'Responses',
  anthropic_messages: 'Messages',
  gemini_gen_ai: 'Gemini',
  open_ai_image: 'GPT Image',
  gemini_image: 'Gem Image',
};

export function formatCategoryLabel(cat: GroupCategory): string {
  if (typeof cat === 'string') {
    switch (cat) {
      case 'open_ai':
        return 'OpenAI';
      case 'claude':
        return 'Claude';
      case 'gemini':
        return 'Gemini';
      case 'deep_seek':
        return 'DeepSeek';
    }
  }
  return cat.custom;
}
