export type ImageModelFamily = 'gpt-image' | 'grok-image' | 'gemini-image' | 'generic-image';

export interface ImageModelCapabilities {
  family: ImageModelFamily;
  isGpt25Plus: boolean;
  isGpt26Plus: boolean;
  qualities: readonly string[];
  supportsComplexity: boolean;
  complexities: readonly string[];
  outputFormats: readonly string[];
  supportsBackground: boolean;
  backgrounds: readonly string[];
  supportsModeration: boolean;
  moderations: readonly string[];
  supportsThinkingLevel: boolean;
  thinkingLevels: readonly string[];
  supportsCustomSize: boolean;
}

export const SIZE_TIERS = ['1K', '1.5K', '2K', '3K', '4K'] as const;
export type SizeTier = (typeof SIZE_TIERS)[number];

export const SIZE_RATIOS = [
  '1:1',
  '3:2',
  '2:3',
  '16:9',
  '9:16',
  '4:3',
  '3:4',
  '21:9',
] as const;
export type SizeRatio = (typeof SIZE_RATIOS)[number];

export const COMMON_SIZE_PRESETS: Array<{
  size: string;
  label: string;
  ratio: string;
  tier: SizeTier;
}> = [
  { size: '1024x1024', label: '1024×1024', ratio: '1:1', tier: '1K' },
  { size: '1536x1024', label: '1536×1024', ratio: '3:2', tier: '1K' },
  { size: '1024x1536', label: '1024×1536', ratio: '2:3', tier: '1K' },
  { size: '2048x2048', label: '2048×2048', ratio: '1:1', tier: '2K' },
  { size: '2560x1440', label: '2560×1440', ratio: '16:9', tier: '2K' },
  { size: '1440x2560', label: '1440×2560', ratio: '9:16', tier: '2K' },
  { size: '3840x2160', label: '3840×2160', ratio: '16:9', tier: '4K' },
  { size: '2160x3840', label: '2160×3840', ratio: '9:16', tier: '4K' },
];

const TIER_BASE_PX: Record<SizeTier, number> = {
  '1K': 1024,
  '1.5K': 1536,
  '2K': 2048,
  '3K': 3072,
  '4K': 3840,
};

const MAX_EDGE = 3840;
const MIN_EDGE = 512;
const MAX_ASPECT_RATIO = 3;
const MIN_PIXELS = 655360;
const MAX_PIXELS = 8294400;

export function parseGptImageVersion(modelId: string): { major: number; minor: number } | null {
  const match = modelId.toLowerCase().match(/gpt-image-(\d+)(?:\.(\d+))?/);
  if (!match) return null;
  const major = Number(match[1]);
  const minor = Number(match[2] ?? 0);
  if (!Number.isFinite(major) || !Number.isFinite(minor)) return null;
  return { major, minor };
}

export function isGptImage25Plus(modelId: string): boolean {
  const ver = parseGptImageVersion(modelId);
  if (!ver) return false;
  return ver.major > 2 || (ver.major === 2 && ver.minor >= 5);
}

export function isGptImage26Plus(modelId: string): boolean {
  const ver = parseGptImageVersion(modelId);
  if (!ver) return false;
  return ver.major > 2 || (ver.major === 2 && ver.minor >= 6);
}

export function getImageModelFamily(modelId: string): ImageModelFamily {
  const lower = modelId.toLowerCase();
  if (lower.includes('gpt-image') || lower.includes('dall-e')) return 'gpt-image';
  if (lower.includes('grok')) return 'grok-image';
  if (lower.includes('gemini') || lower.includes('imagen')) return 'gemini-image';
  return 'generic-image';
}

export function isImageModelId(modelId: string, category?: string): boolean {
  if (category && category.toLowerCase() === 'image') return true;
  const lower = modelId.toLowerCase();
  return (
    lower.includes('image') ||
    lower.includes('dall-e') ||
    lower.includes('flux') ||
    lower.includes('imagen') ||
    lower.includes('ideogram') ||
    lower.includes('recraft') ||
    lower.includes('midjourney') ||
    lower.includes('seedream') ||
    lower.includes('kolors') ||
    lower.includes('sdxl') ||
    lower.includes('grok-2-image') ||
    lower.includes('aurora')
  );
}

export function resolveImageCapabilities(modelId: string): ImageModelCapabilities {
  const family = getImageModelFamily(modelId);
  const gpt25Plus = isGptImage25Plus(modelId);
  const gpt26Plus = isGptImage26Plus(modelId);

  if (family === 'grok-image') {
    return {
      family,
      isGpt25Plus: false,
      isGpt26Plus: false,
      qualities: ['auto', 'low', 'medium'],
      supportsComplexity: false,
      complexities: [],
      outputFormats: ['png', 'jpeg', 'webp'],
      supportsBackground: false,
      backgrounds: [],
      supportsModeration: false,
      moderations: [],
      supportsThinkingLevel: false,
      thinkingLevels: [],
      supportsCustomSize: true,
    };
  }

  if (family === 'gemini-image') {
    return {
      family,
      isGpt25Plus: false,
      isGpt26Plus: false,
      qualities: ['auto', 'low', 'medium', 'high'],
      supportsComplexity: false,
      complexities: [],
      outputFormats: ['png', 'jpeg', 'webp'],
      supportsBackground: false,
      backgrounds: [],
      supportsModeration: false,
      moderations: [],
      supportsThinkingLevel: true,
      thinkingLevels: ['auto', 'minimal', 'low', 'medium', 'high'],
      supportsCustomSize: true,
    };
  }

  return {
    family,
    isGpt25Plus: gpt25Plus,
    isGpt26Plus: gpt26Plus,
    qualities: gpt25Plus
      ? ['auto', 'low', 'medium', 'high', 'xhigh', 'max']
      : ['auto', 'low', 'medium', 'high'],
    supportsComplexity: gpt26Plus,
    complexities: gpt26Plus ? ['auto', 'low', 'medium', 'high'] : [],
    outputFormats: gpt26Plus ? ['png', 'jpeg', 'webp', 'svg', 'gif'] : ['png', 'jpeg', 'webp'],
    supportsBackground: true,
    backgrounds: ['auto', 'transparent', 'opaque'],
    supportsModeration: !/^seedream-5\.5-(?:text|edit)$/.test(modelId),
    moderations: ['auto', 'low'],
    supportsThinkingLevel: false,
    thinkingLevels: [],
    supportsCustomSize: true,
  };
}

function roundTo16(val: number): number {
  return Math.max(MIN_EDGE, Math.min(MAX_EDGE, Math.round(val / 16) * 16));
}

export function normalizeImageSize(rawWidth: number, rawHeight: number): {
  width: number;
  height: number;
  size: string;
  adjusted: boolean;
} {
  let w = Number.isFinite(rawWidth) ? rawWidth : 1024;
  let h = Number.isFinite(rawHeight) ? rawHeight : 1024;

  w = Math.max(MIN_EDGE, Math.min(MAX_EDGE, w));
  h = Math.max(MIN_EDGE, Math.min(MAX_EDGE, h));

  // Clamp aspect ratio <= 3:1
  if (w / h > MAX_ASPECT_RATIO) {
    h = w / MAX_ASPECT_RATIO;
  } else if (h / w > MAX_ASPECT_RATIO) {
    w = h / MAX_ASPECT_RATIO;
  }

  // Enforce pixel budget [MIN_PIXELS, MAX_PIXELS]
  const pixels = w * h;
  if (pixels < MIN_PIXELS) {
    const scale = Math.sqrt(MIN_PIXELS / pixels);
    w *= scale;
    h *= scale;
  } else if (pixels > MAX_PIXELS) {
    const scale = Math.sqrt(MAX_PIXELS / pixels);
    w *= scale;
    h *= scale;
  }

  const nw = roundTo16(w);
  const nh = roundTo16(h);
  const adjusted = nw !== Math.round(rawWidth) || nh !== Math.round(rawHeight);
  return {
    width: nw,
    height: nh,
    size: `${nw}x${nh}`,
    adjusted,
  };
}

export function calculateImageSize(tier: SizeTier, ratio: SizeRatio): {
  width: number;
  height: number;
  size: string;
} {
  const [rw, rh] = ratio.split(':').map(Number);
  const base = TIER_BASE_PX[tier];
  let w = base;
  let h = base;

  if (rw > rh) {
    if (tier === '2K' && ratio === '16:9') {
      return { width: 2560, height: 1440, size: '2560x1440' };
    }
    if (tier === '4K' && ratio === '16:9') {
      return { width: 3840, height: 2160, size: '3840x2160' };
    }
    if (tier === '1K' && ratio === '3:2') {
      return { width: 1536, height: 1024, size: '1536x1024' };
    }
    w = base;
    h = (base * rh) / rw;
  } else if (rh > rw) {
    if (tier === '2K' && ratio === '9:16') {
      return { width: 1440, height: 2560, size: '1440x2560' };
    }
    if (tier === '4K' && ratio === '9:16') {
      return { width: 2160, height: 3840, size: '2160x3840' };
    }
    if (tier === '1K' && ratio === '2:3') {
      return { width: 1024, height: 1536, size: '1024x1536' };
    }
    h = base;
    w = (base * rw) / rh;
  }

  if (tier === '3K') {
    const width = roundTo16(w);
    const height = roundTo16(h);
    return { width, height, size: `${width}x${height}` };
  }
  const norm = normalizeImageSize(w, h);
  return { width: norm.width, height: norm.height, size: norm.size };
}

export function formatSizeBadge(size: string): string {
  if (!size || size === 'auto') return 'auto';
  return size.replace('x', '×');
}
