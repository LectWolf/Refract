import type { ReactNode } from 'react';
import type { GroupCategory, OAuthProvider } from '../lib/types';

export type PlatformKey =
  | 'anthropic'
  | 'openai'
  | 'gemini'
  | 'antigravity'
  | 'custom'
  | 'image'
  | 'deepseek'
  | 'kimi'
  | 'zhipu'
  | 'minimax'
  | 'command_code'
  | 'open_design';

export interface AccountTypeSpec {
  id: string;
  title: string;
  subtitle: string;
  authMode: 'oauth' | 'api_key';
  oauthProvider?: OAuthProvider;
  defaultBaseUrl?: string;
}

export interface PlatformSpec {
  id: PlatformKey;
  label: string;
  row: 1 | 2;
  accentText: string;
  badgeCls: string;
  activeBorder: string;
  activeIconBg: string;
  defaultBaseUrl: string;
  accountTypes: AccountTypeSpec[];
}

// 仅保留当前后端数据面真正完全打通的平台与授权方式
export const PLATFORM_CATALOG: PlatformSpec[] = [
  {
    id: 'custom',
    label: '通用中转',
    row: 1,
    accentText: 'text-cyan-600 dark:text-cyan-400',
    badgeCls: 'bg-cyan-500/12 text-cyan-600 dark:bg-cyan-500/15 dark:text-cyan-300',
    activeBorder: 'border-cyan-500 bg-cyan-500/8',
    activeIconBg: 'bg-cyan-600 text-white',
    defaultBaseUrl: 'https://api.openai.com/v1',
    accountTypes: [
      { id: 'api_key', title: 'API Key', subtitle: 'OpenAI / Claude / Gemini 全协议兼容中转', authMode: 'api_key', defaultBaseUrl: 'https://api.openai.com/v1' },
    ],
  },
  {
    id: 'anthropic',
    label: 'Anthropic',
    row: 1,
    accentText: 'text-orange-600 dark:text-orange-400',
    badgeCls: 'bg-orange-500/12 text-orange-600 dark:bg-orange-500/15 dark:text-orange-400',
    activeBorder: 'border-orange-500 bg-orange-500/8',
    activeIconBg: 'bg-orange-500 text-white',
    defaultBaseUrl: 'https://api.anthropic.com',
    accountTypes: [
      { id: 'claude_console', title: 'Claude Console', subtitle: 'API Key', authMode: 'api_key', defaultBaseUrl: 'https://api.anthropic.com' },
      { id: 'oauth', title: 'Claude 订阅 OAuth', subtitle: 'Pro / Max 订阅（5h/7d）', authMode: 'oauth', oauthProvider: 'claude', defaultBaseUrl: 'https://api.anthropic.com' },
    ],
  },
  {
    id: 'openai',
    label: 'OpenAI',
    row: 1,
    accentText: 'text-emerald-600 dark:text-emerald-400',
    badgeCls: 'bg-emerald-500/12 text-emerald-600 dark:bg-emerald-500/15 dark:text-emerald-400',
    activeBorder: 'border-emerald-500 bg-emerald-500/8',
    activeIconBg: 'bg-emerald-500 text-white',
    defaultBaseUrl: 'https://api.openai.com/v1',
    accountTypes: [
      { id: 'oauth', title: 'OAuth', subtitle: 'ChatGPT / Codex 订阅（5h/7d）', authMode: 'oauth', oauthProvider: 'chat_gpt_codex', defaultBaseUrl: 'https://chatgpt.com/backend-api/codex' },
      { id: 'api_key', title: 'API Key', subtitle: 'Responses / Chat / 中转', authMode: 'api_key', defaultBaseUrl: 'https://api.openai.com/v1' },
    ],
  },
  {
    id: 'gemini',
    label: 'Gemini',
    row: 1,
    accentText: 'text-sky-600 dark:text-sky-400',
    badgeCls: 'bg-sky-500/12 text-sky-600 dark:bg-sky-500/15 dark:text-sky-400',
    activeBorder: 'border-sky-500 bg-sky-500/8',
    activeIconBg: 'bg-sky-500 text-white',
    defaultBaseUrl: 'https://generativelanguage.googleapis.com',
    accountTypes: [
      { id: 'ai_studio', title: 'AI Studio', subtitle: 'Google API Key', authMode: 'api_key', defaultBaseUrl: 'https://generativelanguage.googleapis.com' },
    ],
  },
  {
    id: 'antigravity',
    label: 'Antigravity',
    row: 1,
    accentText: 'text-fuchsia-600 dark:text-fuchsia-400',
    badgeCls: 'bg-fuchsia-500/12 text-fuchsia-600 dark:bg-fuchsia-500/15 dark:text-fuchsia-400',
    activeBorder: 'border-fuchsia-500 bg-fuchsia-500/8',
    activeIconBg: 'bg-fuchsia-600 text-white',
    defaultBaseUrl: 'https://cloudcode-pa.googleapis.com',
    accountTypes: [
      { id: 'oauth', title: 'Google 订阅 OAuth', subtitle: 'Antigravity / Cloud Code 订阅（5h/每周）', authMode: 'oauth', oauthProvider: 'antigravity', defaultBaseUrl: 'https://cloudcode-pa.googleapis.com' },
      { id: 'api_key', title: 'API Key', subtitle: 'Gemini v1beta 兼容端点', authMode: 'api_key', defaultBaseUrl: 'https://cloudcode-pa.googleapis.com' },
    ],
  },
  {
    id: 'image',
    label: '生图',
    row: 2,
    accentText: 'text-violet-600 dark:text-violet-400',
    badgeCls: 'bg-violet-500/12 text-violet-600 dark:bg-violet-500/15 dark:text-violet-300',
    activeBorder: 'border-violet-500 bg-violet-500/8',
    activeIconBg: 'bg-violet-600 text-white',
    defaultBaseUrl: 'https://api.openai.com/v1',
    accountTypes: [
      { id: 'api_key', title: '生图引擎 API', subtitle: 'GPT Image / Gemini Image / 中转', authMode: 'api_key', defaultBaseUrl: 'https://api.openai.com/v1' },
    ],
  },
  {
    id: 'deepseek',
    label: 'DeepSeek',
    row: 2,
    accentText: 'text-teal-600 dark:text-teal-400',
    badgeCls: 'bg-teal-500/12 text-teal-600 dark:bg-teal-500/15 dark:text-teal-400',
    activeBorder: 'border-teal-500 bg-teal-500/8',
    activeIconBg: 'bg-teal-500 text-white',
    defaultBaseUrl: 'https://api.deepseek.com/v1',
    accountTypes: [
      { id: 'payg', title: '按量计费', subtitle: 'DeepSeek V3 / R1 API', authMode: 'api_key', defaultBaseUrl: 'https://api.deepseek.com/v1' },
      { id: 'anthropic_compat', title: 'Anthropic 兼容', subtitle: 'Claude Code 协议端点', authMode: 'api_key', defaultBaseUrl: 'https://api.deepseek.com/anthropic' },
    ],
  },
  {
    id: 'kimi',
    label: 'Kimi',
    row: 2,
    accentText: 'text-pink-600 dark:text-pink-400',
    badgeCls: 'bg-pink-500/12 text-pink-600 dark:bg-pink-500/15 dark:text-pink-400',
    activeBorder: 'border-pink-500 bg-pink-500/8',
    activeIconBg: 'bg-pink-500 text-white',
    defaultBaseUrl: 'https://api.moonshot.cn/v1',
    accountTypes: [
      { id: 'payg', title: '按量计费', subtitle: 'Moonshot API Key', authMode: 'api_key', defaultBaseUrl: 'https://api.moonshot.cn/v1' },
      { id: 'coding', title: 'Coding 订阅', subtitle: 'Kimi Code Plan', authMode: 'api_key', defaultBaseUrl: 'https://api.kimi.com/coding/v1' },
    ],
  },
  {
    id: 'zhipu',
    label: 'Zhipu GLM',
    row: 2,
    accentText: 'text-indigo-600 dark:text-indigo-400',
    badgeCls: 'bg-indigo-500/12 text-indigo-600 dark:bg-indigo-500/15 dark:text-indigo-400',
    activeBorder: 'border-indigo-500 bg-indigo-500/8',
    activeIconBg: 'bg-indigo-500 text-white',
    defaultBaseUrl: 'https://open.bigmodel.cn/api/paas/v4',
    accountTypes: [
      { id: 'payg', title: '按量计费', subtitle: '智谱开放平台 API Key', authMode: 'api_key', defaultBaseUrl: 'https://open.bigmodel.cn/api/paas/v4' },
      { id: 'coding', title: 'Coding 订阅', subtitle: 'GLM Coding Plan', authMode: 'api_key', defaultBaseUrl: 'https://open.bigmodel.cn/api/coding/paas/v4' },
    ],
  },
  {
    id: 'minimax',
    label: 'MiniMax',
    row: 2,
    accentText: 'text-rose-600 dark:text-rose-400',
    badgeCls: 'bg-rose-500/12 text-rose-600 dark:bg-rose-500/15 dark:text-rose-400',
    activeBorder: 'border-rose-500 bg-rose-500/8',
    activeIconBg: 'bg-rose-500 text-white',
    defaultBaseUrl: 'https://api.minimax.chat/v1',
    accountTypes: [
      { id: 'payg', title: '按量计费', subtitle: 'MiniMax API Key', authMode: 'api_key', defaultBaseUrl: 'https://api.minimax.chat/v1' },
      { id: 'coding', title: 'Coding 订阅', subtitle: 'MiniMax Coding Plan', authMode: 'api_key', defaultBaseUrl: 'https://api.minimaxi.com/anthropic' },
    ],
  },
  {
    id: 'command_code',
    label: 'Command Code',
    row: 2,
    accentText: 'text-blue-600 dark:text-blue-400',
    badgeCls: 'bg-blue-500/12 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400',
    activeBorder: 'border-blue-500 bg-blue-500/8',
    activeIconBg: 'bg-blue-600 text-white',
    defaultBaseUrl: 'https://api.commandcode.ai/provider/v1',
    accountTypes: [
      { id: 'api_key', title: 'API Key', subtitle: 'Chat Completions / Responses / Messages', authMode: 'api_key' },
    ],
  },
  {
    id: 'open_design',
    label: 'Open Design',
    row: 2,
    accentText: 'text-violet-600 dark:text-violet-400',
    badgeCls: 'bg-violet-500/12 text-violet-600 dark:bg-violet-500/15 dark:text-violet-400',
    activeBorder: 'border-violet-500 bg-violet-500/8',
    activeIconBg: 'bg-violet-600 text-white',
    defaultBaseUrl: 'https://amr-link.open-design.ai/v1',
    accountTypes: [
      { id: 'api_key', title: 'API Key', subtitle: 'Open Design 模型接口', authMode: 'api_key' },
    ],
  },
];

export function resolvePlatformKey(
  platformOrCategory: string | GroupCategory | undefined | null,
): PlatformKey {
  if (!platformOrCategory) return 'custom';
  const raw =
    typeof platformOrCategory === 'object' && 'custom' in platformOrCategory
      ? platformOrCategory.custom
      : String(platformOrCategory);
  const s = raw.toLowerCase().trim();
  if (s === 'image' || s === '生图' || s === 'img' || s.includes('gpt-image') || s.includes('dalle') || s.includes('生图')) {
    return 'image';
  }
  if (
    s === 'open_ai' ||
    s === 'openai' ||
    s.includes('openai') ||
    s === 'gpt' ||
    s.startsWith('gpt-') ||
    s.startsWith('gpt_') ||
    s.includes('chatgpt') ||
    s.includes('codex')
  ) {
    return 'openai';
  }
  if (s === 'claude' || s === 'anthropic' || s.includes('anthropic') || s.includes('claude')) return 'anthropic';
  if (s === 'antigravity' || s === 'cloud_code' || s === 'cloudcode') return 'antigravity';
  if (s === 'antigravity' || s.includes('gemini')) return 'gemini';
  if (s === 'kimi' || s === 'moonshot') return 'kimi';
  if (s === 'zhipu' || s === 'glm') return 'zhipu';
  if (s === 'deep_seek' || s === 'deepseek') return 'deepseek';
  if (s === 'minimax') return 'minimax';
  if (s === 'command_code' || s === 'command-code' || s === 'commandcode') return 'command_code';
  if (s === 'open_design' || s === 'open-design' || s === 'opendesign') return 'open_design';
  return 'custom';
}

const PLATFORM_PILL_CLASSES: Record<PlatformKey, string> = {
  openai:
    'border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:border-emerald-400/25 dark:bg-emerald-500/15 dark:text-emerald-300',
  anthropic:
    'border-orange-500/30 bg-orange-500/10 text-orange-700 dark:border-orange-400/25 dark:bg-orange-500/15 dark:text-orange-300',
  gemini:
    'border-sky-500/30 bg-sky-500/10 text-sky-700 dark:border-sky-400/25 dark:bg-sky-500/15 dark:text-sky-300',
  antigravity:
    'border-fuchsia-500/30 bg-fuchsia-500/10 text-fuchsia-700 dark:border-fuchsia-400/25 dark:bg-fuchsia-500/15 dark:text-fuchsia-300',
  deepseek:
    'border-teal-500/30 bg-teal-500/10 text-teal-700 dark:border-teal-400/25 dark:bg-teal-500/15 dark:text-teal-300',
  kimi:
    'border-pink-500/30 bg-pink-500/10 text-pink-700 dark:border-pink-400/25 dark:bg-pink-500/15 dark:text-pink-300',
  zhipu:
    'border-indigo-500/30 bg-indigo-500/10 text-indigo-700 dark:border-indigo-400/25 dark:bg-indigo-500/15 dark:text-indigo-300',
  minimax:
    'border-rose-500/30 bg-rose-500/10 text-rose-700 dark:border-rose-400/25 dark:bg-rose-500/15 dark:text-rose-300',
  command_code:
    'border-blue-500/30 bg-blue-500/10 text-blue-700 dark:border-blue-400/25 dark:bg-blue-500/15 dark:text-blue-300',
  open_design:
    'border-violet-500/30 bg-violet-500/10 text-violet-700 dark:border-violet-400/25 dark:bg-violet-500/15 dark:text-violet-300',
  image:
    'border-violet-500/30 bg-violet-500/10 text-violet-700 dark:border-violet-400/25 dark:bg-violet-500/15 dark:text-violet-300',
  custom:
    'border-cyan-500/30 bg-cyan-500/10 text-cyan-700 dark:border-cyan-400/25 dark:bg-cyan-500/15 dark:text-cyan-300',
};

export function getPlatformPillClass(
  platform: string | GroupCategory | undefined | null,
): string {
  return PLATFORM_PILL_CLASSES[resolvePlatformKey(platform)];
}

export function getPlatformSpec(platform: string | GroupCategory | undefined | null): PlatformSpec {
  const key = resolvePlatformKey(platform);
  return PLATFORM_CATALOG.find((p) => p.id === key) ?? PLATFORM_CATALOG[0];
}

export function platformDisplayName(key: PlatformKey): string {
  return getPlatformSpec(key).label;
}

export function PlatformIcon({
  platform,
  size = 16,
  withBadge = false,
}: {
  platform: string | GroupCategory | undefined | null;
  size?: number;
  withBadge?: boolean;
}) {
  const spec = getPlatformSpec(platform);
  const key = spec.id;

  const svgs: Record<PlatformKey, ReactNode> = {
    command_code: (
      <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinejoin="round">
        <path d="M8.5 8.5V5.75a2.75 2.75 0 1 0-2.75 2.75h12.5a2.75 2.75 0 1 0-2.75-2.75v12.5a2.75 2.75 0 1 0 2.75-2.75H5.75a2.75 2.75 0 1 0 2.75 2.75Z" />
      </svg>
    ),
    open_design: (
      <svg aria-hidden="true" width={size} height={size} viewBox="13 14 56 56" fill="currentColor">
        <path fillRule="evenodd" d="M40.8906 16.4258C26.9164 16.4258 15.5879 27.7543 15.5879 41.7285V63.665C15.588 65.5281 17.091 67.0312 18.9541 67.0312H40.8906C54.8647 67.0311 66.1932 55.7026 66.1934 41.7285C66.1934 27.7544 54.8647 16.4259 40.8906 16.4258ZM40.8906 21.4863C52.0699 21.4864 61.1328 30.5492 61.1328 41.7285C61.1327 52.9078 52.0699 61.9706 40.8906 61.9707C29.7113 61.9707 20.6485 52.9078 20.6484 41.7285C20.6484 30.5491 29.7113 21.4863 40.8906 21.4863Z" />
        <path d="M32.6445 32.2549C31.9921 32.0027 31.3503 32.6469 31.5996 33.3037L39.3145 53.6045C39.6345 54.4468 40.877 54.2162 40.877 53.3145V41.6836H52.665C53.5605 41.6836 53.7908 40.4368 52.9551 40.1133Z" />
      </svg>
    ),
    anthropic: (
      <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor">
        <path d="m3.127 10.604 3.135-1.76.053-.153-.053-.085H6.11l-.525-.032-1.791-.048-1.554-.065-1.505-.08-.38-.081L0 7.832l.036-.234.32-.214.455.04 1.009.069 1.513.105 1.097.064 1.626.17h.259l.036-.105-.089-.065-.068-.064-1.566-1.062-1.695-1.121-.887-.646-.48-.327-.243-.306-.104-.67.435-.48.585.04.15.04.593.456 1.267.981 1.654 1.218.242.202.097-.068.012-.049-.109-.181-.9-1.626-.96-1.655-.428-.686-.113-.411a2 2 0 0 1-.068-.484l.496-.674L4.446 0l.662.089.279.242.411.94.666 1.48 1.033 2.014.302.597.162.553.06.17h.105v-.097l.085-1.134.157-1.392.154-1.792.052-.504.25-.605.497-.327.387.186.319.456-.045.294-.19 1.23-.37 1.93-.243 1.29h.142l.161-.16.654-.868 1.097-1.372.484-.545.565-.601.363-.287h.686l.505.751-.226.775-.707.895-.585.759-.839 1.13-.524.904.048.072.125-.012 1.897-.403 1.024-.186 1.223-.21.553.258.06.263-.218.536-1.307.323-1.533.307-2.284.54-.028.02.032.04 1.029.098.44.024h1.077l2.005.15.525.346.315.424-.053.323-.807.411-3.631-.863-.872-.218h-.12v.073l.726.71 1.331 1.202 1.667 1.55.084.383-.214.302-.226-.032-1.464-1.101-.565-.497-1.28-1.077h-.084v.113l.295.432 1.557 2.34.08.718-.112.234-.404.141-.444-.08-.911-1.28-.94-1.44-.759-1.291-.093.053-.448 4.821-.21.246-.484.186-.403-.307-.214-.496.214-.98.258-1.28.21-1.016.19-1.263.112-.42-.008-.028-.092.012-.953 1.307-1.448 1.957-1.146 1.227-.274.109-.477-.247.045-.44.266-.39 1.586-2.018.956-1.25.617-.723-.004-.105h-.036l-4.212 2.736-.75.096-.324-.302.04-.496.154-.162 1.267-.871z" />
      </svg>
    ),
    openai: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path d="M22.282 9.821a5.985 5.985 0 0 0-.516-4.91 6.046 6.046 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a5.985 5.985 0 0 0-3.998 2.9 6.046 6.046 0 0 0 .743 7.097 5.98 5.98 0 0 0 .51 4.911 6.051 6.051 0 0 0 6.515 2.9A5.985 5.985 0 0 0 13.26 24a6.056 6.056 0 0 0 5.772-4.206 5.99 5.99 0 0 0 3.997-2.9 6.056 6.056 0 0 0-.747-7.073zM13.26 22.43a4.476 4.476 0 0 1-2.876-1.04l.141-.081 4.779-2.758a.795.795 0 0 0 .392-.681v-6.737l2.02 1.168a.071.071 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494zM3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085 4.783 2.759a.771.771 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646zM2.34 7.896a4.485 4.485 0 0 1 2.366-1.973V11.6a.766.766 0 0 0 .388.676l5.815 3.355-2.02 1.168a.076.076 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.076.076 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667zm2.01-3.023l-.141-.085-4.774-2.782a.776.776 0 0 0-.785 0L9.409 9.23V6.897a.066.066 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.795.795 0 0 0-.393.681zm1.097-2.365l2.602-1.5 2.607 1.5v2.999l-2.597 1.5-2.607-1.5z" />
      </svg>
    ),
    gemini: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path d="M12 2l1.89 7.2L21 12l-7.11 2.8L12 22l-1.89-7.2L3 12l7.11-2.8L12 2z" />
      </svg>
    ),
    antigravity: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round">
        <path d="M12 3.2l1.62 5.06a3.2 3.2 0 0 0 2.12 2.12L20.8 12l-5.06 1.62a3.2 3.2 0 0 0-2.12 2.12L12 20.8l-1.62-5.06a3.2 3.2 0 0 0-2.12-2.12L3.2 12l5.06-1.62a3.2 3.2 0 0 0 2.12-2.12L12 3.2z" />
        <circle cx="19" cy="5.2" r="1.5" fill="currentColor" stroke="none" />
      </svg>
    ),
    kimi: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path d="M21.765.351C22.998.351 24 1.353 24 2.586S22.998 4.82 21.765 4.82h-1.974c-.15 0-.26-.12-.26-.26V2.586A2.237 2.237 0 0 1 21.765.35M9.41 13.388l8.447-8.377c.16-.16.07-.471-.14-.471h-4.55s-.1.02-.14.06l-9.099 9.029c-.14.14-.35.02-.35-.21V4.81c0-.15-.1-.27-.221-.27H.22c-.12 0-.22.12-.22.27v18.57c0 .15.1.27.22.27h3.137c.12 0 .22-.12.22-.27v-3.79c0-.08.03-.16.08-.21l2.826-2.796c.07-.07.16-.08.241-.03l7.546 5.551a8.9 8.9 0 0 0 4.018 1.493c.12.01.23-.11.23-.27V19.76c0-.14-.08-.25-.19-.26a5.8 5.8 0 0 1-2.355-.942l-6.533-4.73c-.14-.09-.15-.32-.03-.441" />
      </svg>
    ),
    zhipu: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path fillRule="evenodd" d="M11.991 23.503a.24.24 0 0 0-.244.248a.24.24 0 0 0 .244.249a.24.24 0 0 0 .245-.249a.24.24 0 0 0-.22-.247zM9.671 5.365a1.697 1.697 0 0 1 1.099 2.132l-.071.172l-.016.04l-.018.054c-.07.16-.104.32-.104.498c-.035.71.47 1.279 1.186 1.314h.366c1.309.053 2.338 1.173 2.286 2.523c-.052 1.332-1.152 2.38-2.478 2.327h-.174c-.715.018-1.274.64-1.239 1.368c0 .124.018.23.053.337c.209.373.54.658.96.8c.75.23 1.517-.125 1.9-.782l.018-.035c.402-.64 1.17-.96 1.92-.711c.854.284 1.378 1.226 1.099 2.167a1.66 1.66 0 0 1-2.077 1.102a1.7 1.7 0 0 1-.907-.711l-.017-.035c-.2-.323-.463-.58-.851-.711l-.056-.018a1.646 1.646 0 0 0-1.954.746a1.66 1.66 0 0 1-1.065.764a1.677 1.677 0 0 1-1.989-1.279c-.209-.906.332-1.83 1.257-2.043a1.5 1.5 0 0 1 .296-.035h.018c.68-.071 1.151-.622 1.116-1.333a1.3 1.3 0 0 0-.227-.693a2.5 2.5 0 0 1-.366-1.403a2.4 2.4 0 0 1 .366-1.208c.14-.195.21-.444.227-.693c.018-.71-.506-1.261-1.186-1.332l-.07-.018a1.4 1.4 0 0 1-.299-.07l-.05-.019a1.7 1.7 0 0 1-1.047-2.114a1.68 1.68 0 0 1 2.094-1.101m-5.575 10.11c.26-.264.639-.367.994-.27s.633.379.728.74c.095.362-.007.748-.267 1.013c-.402.41-1.053.41-1.455 0a1.06 1.06 0 0 1 0-1.482zm14.845-.294c.359-.09.738.024.992.297c.254.274.344.665.237 1.025s-.396.634-.756.718c-.551.128-1.1-.22-1.23-.781a1.05 1.05 0 0 1 .757-1.26zm-.064-4.39c.314.32.49.753.49 1.206s-.176.886-.49 1.206c-.315.32-.74.5-1.185.5c-.444 0-.87-.18-1.184-.5a1.727 1.727 0 0 1 0-2.412a1.654 1.654 0 0 1 2.369 0m-11.243.163c.364.484.447 1.128.218 1.691a1.665 1.665 0 0 1-2.188.923c-.855-.36-1.26-1.358-.907-2.228a1.68 1.68 0 0 1 1.33-1.038a1.66 1.66 0 0 1 1.547.652m11.545-4.221c.368 0 .708.2.892.524s.184.724 0 1.048a1.03 1.03 0 0 1-.892.524a1.04 1.04 0 0 1-1.03-1.048a1.04 1.04 0 0 1 1.03-1.048m-14.358 0c.368 0 .707.2.891.524s.184.724 0 1.048a1.03 1.03 0 0 1-.891.524a1.04 1.04 0 0 1-1.03-1.048c0-.579.461-1.048 1.03-1.048m10.031-1.475c.925 0 1.675.764 1.675 1.706s-.75 1.705-1.675 1.705s-1.674-.763-1.674-1.705s.75-1.706 1.674-1.706m-2.626-.684c.362-.082.653-.356.761-.718a1.06 1.06 0 0 0-.238-1.028a1.02 1.02 0 0 0-.996-.294c-.547.14-.881.7-.752 1.257c.13.558.675.907 1.225.783m0 16.876c.359-.087.644-.36.75-.72a1.06 1.06 0 0 0-.237-1.019a1.02 1.02 0 0 0-.985-.301a1.04 1.04 0 0 0-.762.717c-.108.361-.017.754.239 1.028c.245.263.606.377.953.305zM17.19 3.5a.63.63 0 0 0 .628-.64a.63.63 0 0 0-.628-.64a.63.63 0 0 0-.628.64c0 .355.28.64.628.64m-10.38 0a.63.63 0 0 0 .628-.64c0-.355-.28-.64-.628-.64a.63.63 0 0 0-.628.64c0 .355.279.64.628.64m-5.182 7.852a.63.63 0 0 0-.628.64c0 .354.28.639.628.639a.63.63 0 0 0 .627-.606l.001-.034a.62.62 0 0 0-.628-.64zm5.182 9.13a.63.63 0 0 0-.628.64c0 .355.279.64.628.64a.63.63 0 0 0 .628-.64c0-.355-.28-.64-.628-.64m10.38.018a.63.63 0 0 0-.628.64c0 .355.28.64.628.64a.63.63 0 0 0 .628-.64a.63.63 0 0 0-.628-.64m5.182-9.148a.63.63 0 0 0-.628.64c0 .354.279.639.628.639a.63.63 0 0 0 .628-.64c0-.355-.28-.64-.628-.64zm-.384-4.992a.24.24 0 0 0 .244-.249a.24.24 0 0 0-.244-.249a.24.24 0 0 0-.244.249c0 .142.122.249.244.249M11.991.497a.24.24 0 0 0 .245-.248A.24.24 0 0 0 11.99 0a.24.24 0 0 0-.244.249c0 .133.108.236.223.247zM2.011 6.36a.24.24 0 0 0 .245-.249a.24.24 0 0 0-.244-.249a.24.24 0 0 0-.244.249a.24.24 0 0 0 .244.249zm0 11.263a.24.24 0 0 0-.243.248a.24.24 0 0 0 .244.249a.24.24 0 0 0 .244-.249a.25.25 0 0 0-.244-.248zm19.995-.018a.24.24 0 0 0-.245.248a.24.24 0 0 0 .245.25a.24.24 0 0 0 .244-.25a.25.25 0 0 0-.244-.248z" />
      </svg>
    ),
    deepseek: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path d="M23.748 4.651c-.254-.124-.364.113-.512.233-.051.04-.094.09-.137.137-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.155-.708-.311-.955-.65-.172-.24-.219-.509-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.094.172.187.129.323-.082.28-.18.553-.266.833-.055.179-.137.218-.328.14a5.5 5.5 0 0 1-1.737-1.179c-.857-.828-1.631-1.743-2.597-2.46a12 12 0 0 0-.689-.47c-.985-.957.13-1.743.387-1.836.27-.098.094-.433-.778-.428-.872.003-1.67.295-2.687.685a3 3 0 0 1-.465.136a9.6 9.6 0 0 0-2.883-.101c-1.885.21-3.39 1.1-4.497 2.622C.082 8.776-.231 10.854.152 13.02c.403 2.284 1.568 4.175 3.36 5.653 1.857 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.132-.284 4.994-1.86.47.234.962.328 1.78.398.629.058 1.235-.031 1.705-.129.735-.155.684-.836.418-.961-2.155-1.004-1.682-.595-2.112-.926 1.095-1.295 2.768-3.598 3.284-6.733.05-.346.115-.834.108-1.114-.004-.171.035-.238.23-.257a4.2 4.2 0 0 0 1.545-.475c1.397-.763 1.96-2.016 2.093-3.517.02-.23-.004-.467-.247-.588M11.58 18.168c-2.088-1.642-3.101-2.183-3.52-2.16-.39.024-.32.472-.234.763.09.288.207.487.371.74.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.168-1.361-.801-2.5-1.86-3.301-3.306-.775-1.393-1.225-2.888-1.299-4.482-.02-.385.094-.522.477-.592a4.7 4.7 0 0 1 1.53-.038c2.131.311 3.946 1.264 5.467 2.774.868.86 1.525 1.887 2.202 2.89.72 1.066 1.494 2.082 2.48 2.915.348.291.626.513.892.677-.802.09-2.14.109-3.055-.615zm1.001-6.44a.306.306 0 0 1 .415-.287a.3.3 0 0 1 .113.074a.3.3 0 0 1 .086.214c0 .17-.136.307-.308.307a.303.303 0 0 1-.306-.307m3.11 1.596c-.2.081-.4.151-.591.16a1.25 1.25 0 0 1-.798-.254c-.274-.23-.47-.358-.551-.758a1.7 1.7 0 0 1 .015-.588c.07-.327-.007-.537-.238-.727-.188-.156-.426-.199-.689-.199a.6.6 0 0 1-.254-.078a.253.253 0 0 1-.114-.358a1 1 0 0 1 .192-.21c.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.392.451.462.576.685.915.176.264.336.536.446.848.066.194-.02.353-.25.45" />
      </svg>
    ),
    minimax: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor">
        <path d="M16.278 2c1.156 0 2.093.927 2.093 2.07v12.501a.74.74 0 00.744.709.74.74 0 00.743-.709V9.099a2.06 2.06 0 012.071-2.049A2.06 2.06 0 0124 9.1v6.561a.649.649 0 01-.652.645.649.649 0 01-.653-.645V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v7.472a2.037 2.037 0 01-2.048 2.026 2.037 2.037 0 01-2.048-2.026v-12.5a.785.785 0 00-.788-.753.785.785 0 00-.789.752l-.001 15.904A2.037 2.037 0 0113.441 22a2.037 2.037 0 01-2.048-2.026V18.04c0-.356.292-.645.652-.645.36 0 .652.289.652.645v1.934c0 .263.142.506.372.638.23.131.514.131.744 0a.734.734 0 00.372-.638V4.07c0-1.143.937-2.07 2.093-2.07zm-5.674 0c1.156 0 2.093.927 2.093 2.07v11.523a.648.648 0 01-.652.645.648.648 0 01-.652-.645V4.07a.785.785 0 00-.789-.78.785.785 0 00-.789.78v14.013a2.06 2.06 0 01-2.07 2.048 2.06 2.06 0 01-2.071-2.048V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v3.8a2.06 2.06 0 01-2.071 2.049A2.06 2.06 0 010 12.9v-1.378c0-.357.292-.646.652-.646.36 0 .653.29.653.646V12.9c0 .418.343.757.766.757s.766-.339.766-.757V9.099a2.06 2.06 0 012.07-2.048 2.06 2.06 0 012.071 2.048v8.984c0 .419.343.758.767.758.423 0 .766-.339.766-.758V4.07c0-1.143.937-2.07 2.093-2.07z" />
      </svg>
    ),
    custom: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <polygon points="12 2.5 20.5 7.25 20.5 16.75 12 21.5 3.5 16.75 3.5 7.25" />
        <path d="M12 2.5v19M3.5 7.25L12 12l8.5-4.75M3.5 16.75L12 12l8.5 4.75" opacity="0.72" />
        <circle cx="12" cy="12" r="2.1" fill="currentColor" stroke="none" />
      </svg>
    ),
    image: (
      <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <rect x="3" y="4" width="18" height="16" rx="3.2" />
        <circle cx="8.5" cy="9.5" r="1.4" fill="currentColor" stroke="none" />
        <path d="M4.2 17l4.6-4.4a1.2 1.2 0 0 1 1.7 0L14 16l2.4-2.3a1.2 1.2 0 0 1 1.7 0L20 15.6" />
        <path d="M17.5 6.8l.6 1.5 1.5.6-1.5.6-.6 1.5-.6-1.5-1.5-.6 1.5-.6.6-1.5z" fill="currentColor" stroke="none" />
      </svg>
    ),
  };

  if (!withBadge) {
    return (
      <span className={`inline-flex shrink-0 items-center justify-center ${spec.accentText}`}>
        {svgs[key]}
      </span>
    );
  }
  return (
    <span className={`inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-xl ${spec.badgeCls}`}>
      {svgs[key]}
    </span>
  );
}
