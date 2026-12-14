import { copyTextToClipboard } from '../lib/clipboard';
import { useId } from 'react';
import { Copy, ExternalLink, RefreshCw } from 'lucide-react';
import { FormTextarea } from './ui/FormField';

interface Props {
  providerLabel: string;
  authorizationUrl: string;
  callback: string;
  generating: boolean;
  onGenerate: () => void;
  onChange: (value: string) => void;
  onNotify: (message: string, variant?: 'success' | 'error') => void;
}

export function OAuthBrowserAuthorization({
  providerLabel,
  authorizationUrl,
  callback,
  generating,
  onGenerate,
  onChange,
  onNotify,
}: Props) {
  const callbackId = useId();

  async function copyAuthorizationUrl() {
    if (await copyTextToClipboard(authorizationUrl, () => onNotify('复制失败，可右键点击授权页链接并复制地址', 'error'))) {
      onNotify('授权链接已复制', 'success');
    }
  }

  return (
    <div className="space-y-3">
      <div className="surface-subtle space-y-2.5 rounded-xl p-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
            在浏览器中完成 {providerLabel} 授权
          </span>
          <button type="button" disabled={generating} onClick={onGenerate} className="btn-secondary h-8 px-3 text-[11px]">
            <RefreshCw className={`h-3 w-3 ${generating ? 'animate-spin' : ''}`} />
            {authorizationUrl ? '重新生成链接' : '生成授权链接'}
          </button>
        </div>
        {authorizationUrl && (
          <div className="flex flex-wrap gap-2">
            <a href={authorizationUrl} target="_blank" rel="noreferrer" className="btn-primary h-8 px-3 text-[11px]">
              <ExternalLink className="h-3.5 w-3.5" />
              打开官方授权页
            </a>
            <button type="button" onClick={() => void copyAuthorizationUrl()} className="btn-secondary h-8 px-3 text-[11px]">
              <Copy className="h-3.5 w-3.5" />
              复制链接
            </button>
          </div>
        )}
      </div>
      <div className="space-y-1.5">
        <label htmlFor={callbackId} className="block text-[11px] font-medium text-neutral-600 dark:text-neutral-300">
          授权回调
        </label>
        <FormTextarea
          id={callbackId}
          rows={2}
          value={callback}
          onChange={(event) => onChange(event.target.value)}
          placeholder="粘贴授权后的完整回调链接或授权码"
          className="input-field font-mono text-xs"
          spellCheck={false}
        />
      </div>
    </div>
  );
}
