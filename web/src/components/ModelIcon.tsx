import type { ReactNode } from 'react';
import { PlatformIcon } from './PlatformIcon';

export type ModelVendorKey =
  | 'deepseek'
  | 'anthropic'
  | 'openai'
  | 'gemini'
  | 'kimi'
  | 'zhipu'
  | 'minimax'
  | 'qwen'
  | 'grok'
  | 'llama'
  | 'mistral'
  | 'image'
  | 'fallback';

export function resolveModelVendor(modelId: string): ModelVendorKey {
  const s = (modelId || '').toLowerCase().trim();
  const tail = s.includes('/') ? s.split('/').pop() || s : s;

  if (s.includes('deepseek') || tail.startsWith('deepseek')) return 'deepseek';
  if (s.includes('claude') || s.includes('anthropic')) return 'anthropic';
  if (
    s.includes('gpt-image') ||
    s.includes('dall-e') ||
    s.includes('flux') ||
    s.includes('midjourney') ||
    s.includes('sdxl') ||
    s.includes('stable-diffusion') ||
    s.includes('seedream') ||
    s.includes('ideogram') ||
    s.includes('imagen') ||
    s.includes('recraft')
  ) {
    return 'image';
  }
  if (
    s.includes('gpt') ||
    s.includes('openai') ||
    s.includes('chatgpt') ||
    s.includes('codex') ||
    /^o[1-9](?:[-.]|$)/.test(tail)
  ) {
    return 'openai';
  }
  if (s.includes('gemini') || s.includes('gemma') || s.includes('veo') || s.includes('google/')) {
    return 'gemini';
  }
  if (s.includes('kimi') || s.includes('moonshot')) return 'kimi';
  if (s.includes('glm') || s.includes('chatglm') || s.includes('zhipu')) return 'zhipu';
  if (s.includes('minimax') || s.includes('abab')) return 'minimax';
  if (s.includes('qwen') || s.includes('qwq') || s.includes('qvq')) return 'qwen';
  if (s.includes('grok') || s.includes('xai/')) return 'grok';
  if (s.includes('llama') || s.includes('meta-llama') || s.includes('meta/')) return 'llama';
  if (s.includes('mistral') || s.includes('mixtral') || s.includes('codestral')) return 'mistral';
  return 'fallback';
}

export function ModelIcon({
  model,
  size = 15,
  withBadge = false,
}: {
  model: string;
  size?: number;
  withBadge?: boolean;
}) {
  const vendor = resolveModelVendor(model);

  const platformMapped: Record<string, string> = {
    deepseek: 'deepseek',
    anthropic: 'anthropic',
    openai: 'openai',
    gemini: 'gemini',
    kimi: 'kimi',
    zhipu: 'zhipu',
    minimax: 'minimax',
    image: 'image',
  };

  if (vendor in platformMapped) {
    return <PlatformIcon platform={platformMapped[vendor]} size={size} withBadge={withBadge} />;
  }

  const extraSvgs: Record<'qwen' | 'grok' | 'llama' | 'mistral' | 'fallback', { cls: string; badge: string; svg: ReactNode }> = {
    qwen: {
      cls: 'text-violet-600 dark:text-violet-400',
      badge: 'bg-violet-500/12 text-violet-600 dark:bg-violet-500/15 dark:text-violet-300',
      svg: (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
          <path d="M12 3l7.5 4.3v9.4L12 21l-7.5-4.3V7.3L12 3z" />
          <path d="M12 12l4.5 2.6M12 12l-4.5-2.6M12 12V7" />
        </svg>
      ),
    },
    grok: {
      cls: 'text-neutral-700 dark:text-neutral-200',
      badge: 'bg-neutral-500/12 text-neutral-700 dark:bg-white/10 dark:text-neutral-200',
      svg: (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round">
          <path d="M5 19L19 5" />
          <circle cx="12" cy="12" r="7.5" strokeWidth="1.6" />
        </svg>
      ),
    },
    llama: {
      cls: 'text-blue-600 dark:text-blue-400',
      badge: 'bg-blue-500/12 text-blue-600 dark:bg-blue-500/15 dark:text-blue-300',
      svg: (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
          <path d="M7.5 16.5c-2.5 0-4.5-2-4.5-4.5s2-4.5 4.5-4.5c2 0 3.4 1.6 4.5 4.5 1.1 2.9 2.5 4.5 4.5 4.5 2.5 0 4.5-2 4.5-4.5s-2-4.5-4.5-4.5c-2 0-3.4 1.6-4.5 4.5-1.1 2.9-2.5 4.5-4.5 4.5z" />
        </svg>
      ),
    },
    mistral: {
      cls: 'text-amber-600 dark:text-amber-400',
      badge: 'bg-amber-500/12 text-amber-600 dark:bg-amber-500/15 dark:text-amber-300',
      svg: (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
          <rect x="3" y="4" width="4" height="4" rx="0.6" />
          <rect x="17" y="4" width="4" height="4" rx="0.6" />
          <rect x="3" y="10" width="8" height="4" rx="0.6" />
          <rect x="13" y="10" width="8" height="4" rx="0.6" />
          <rect x="3" y="16" width="4" height="4" rx="0.6" />
          <rect x="10" y="16" width="4" height="4" rx="0.6" />
          <rect x="17" y="16" width="4" height="4" rx="0.6" />
        </svg>
      ),
    },
    fallback: {
      cls: 'text-emerald-600 dark:text-emerald-400',
      badge: 'bg-emerald-500/12 text-emerald-600 dark:bg-emerald-500/15 dark:text-emerald-300',
      svg: (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
          <polygon points="12 3 20 7.5 20 16.5 12 21 4 16.5 4 7.5" />
          <circle cx="12" cy="12" r="2.2" fill="currentColor" stroke="none" />
        </svg>
      ),
    },
  };

  const entry =
    (extraSvgs as Record<string, { cls: string; badge: string; svg: ReactNode }>)[vendor] ??
    extraSvgs.fallback;
  if (!withBadge) {
    return (
      <span className={`inline-flex shrink-0 items-center justify-center ${entry.cls}`}>
        {entry.svg}
      </span>
    );
  }
  return (
    <span className={`inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-xl ${entry.badge}`}>
      {entry.svg}
    </span>
  );
}
