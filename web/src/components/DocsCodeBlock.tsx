import { Check, Copy, WrapText } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { copyTextToClipboard } from '../lib/clipboard';

export function DocsCodeBlock({ label, code, secret, controls }: { label: string; code: string; secret?: string; controls?: ReactNode }) {
  const [status, setStatus] = useState<'ready' | 'copied' | 'failed'>('ready');
  const [wrap, setWrap] = useState(true);
  const lines = (secret ? code.replaceAll(secret, '••••••••') : code).split('\n');
  useEffect(() => {
    if (status === 'ready') return;
    const timer = window.setTimeout(() => setStatus('ready'), 1800);
    return () => window.clearTimeout(timer);
  }, [status]);

  return (
    <div className="min-w-0 overflow-hidden rounded-xl border border-neutral-200 bg-neutral-50 dark:border-white/10 dark:bg-white/[0.03]">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-neutral-200 px-3 py-2 dark:border-white/10">
        {controls ?? <span className="wrap-anywhere text-xs font-medium text-neutral-600 dark:text-neutral-300">{label}</span>}
        <div className="flex items-center gap-1.5">
          <button type="button" aria-label="代码自动换行" aria-pressed={wrap} onClick={() => setWrap((value) => !value)} className="btn-secondary h-7 w-7 p-0 aria-pressed:text-emerald-700 dark:aria-pressed:text-emerald-300"><WrapText className="h-3.5 w-3.5" /></button>
          <button type="button" aria-label={`复制 ${label}`} className="btn-secondary h-7 px-2 text-xs"
            onClick={async () => setStatus(await copyTextToClipboard(code) ? 'copied' : 'failed')}>
            {status === 'copied' ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
            <span aria-live="polite">{status === 'copied' ? '已复制' : status === 'failed' ? '复制失败' : '复制代码'}</span>
          </button>
        </div>
      </div>
      <pre className={`overflow-x-auto p-3 font-mono text-xs leading-relaxed text-neutral-800 dark:text-neutral-200 ${wrap ? 'wrap-anywhere whitespace-pre-wrap' : 'whitespace-pre'}`}>
        <code>{lines.map((line, index) => (
          <span key={index} className="flex gap-2">
            {lines.length > 4 && <span aria-hidden="true" className="w-5 shrink-0 text-right text-neutral-500 select-none">{index + 1}</span>}
            <span className="min-w-0">{line || '\u00a0'}</span>
          </span>
        ))}</code>
      </pre>
    </div>
  );
}
