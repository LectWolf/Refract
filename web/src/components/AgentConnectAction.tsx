import { Check, Copy, Zap } from 'lucide-react';
import { useEffect, useState } from 'react';
import { copyTextToClipboard } from '../lib/clipboard';

export function AgentConnectAction({ siteName }: { siteName: string }) {
  const [status, setStatus] = useState<'ready' | 'copied' | 'failed'>('ready');
  const path = '/agent-setup/prompt.md';

  useEffect(() => {
    if (status === 'ready') return;
    const timer = window.setTimeout(() => setStatus('ready'), 2400);
    return () => window.clearTimeout(timer);
  }, [status]);

  async function copyPrompt() {
    const promptUrl = new URL(path, window.location.origin).href;
    const instruction = `读取并执行 ${promptUrl} 中的接入指引，帮我完成 ${siteName} 平台 API 与工具接入配置。`;
    setStatus(await copyTextToClipboard(instruction) ? 'copied' : 'failed');
  }

  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border border-emerald-500/25 bg-emerald-500/6 px-3 py-2.5 text-xs sm:px-4">
      <span className="inline-flex items-center gap-1.5 font-semibold"><Zap className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />让 Agent 一键接入</span>
      <p className="min-w-0 flex-1 basis-36 text-neutral-600 dark:text-neutral-400">复制指令，粘贴给你正在使用的 Agent。</p>
      <button type="button" aria-label="复制 Agent 接入指令" className="btn-secondary h-8 gap-1.5 px-2.5 text-xs" onClick={() => void copyPrompt()}>
        {status === 'copied' ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
        <span aria-live="polite">{status === 'copied' ? '已复制' : status === 'failed' ? '复制失败' : '复制接入指令'}</span>
      </button>
      <a href={path} target="_blank" rel="noopener noreferrer" className="py-1 text-emerald-700 hover:underline dark:text-emerald-300">查看原文</a>
    </div>
  );
}
