import type { ModelProtocolSupport, Protocol, ProtocolModes } from '../lib/types';
import { PROTOCOL_SHORT_LABELS } from '../lib/format';

export function protocolLabel(protocol: string) {
  if (protocol === 'open_ai_embeddings') return 'Embeddings';
  return PROTOCOL_SHORT_LABELS[protocol as Protocol] ?? protocol;
}

export function protocolModesLabel(modes?: ProtocolModes) {
  if (!modes) return '';
  const label = (ok: boolean | null) => ok == null ? '待验证' : ok ? '通过' : '不支持';
  const sync = modes.sync === false && modes.stream ? '流式聚合' : label(modes.sync);
  return '流式 ' + label(modes.stream) + ' · 同步 ' + sync;
}

const verificationLabels: Record<string, string> = {
  supported: '通过',
  failed: '不支持',
  inconclusive: '验证异常',
  untested: '未验证',
};

export function ModelProtocolBadges({ items, showVerification = false }: {
  items: ModelProtocolSupport[];
  showVerification?: boolean;
}) {
  return (
    <div className="flex flex-wrap gap-1.5" aria-label="支持协议">
      {items.map((item) => (
        <span key={item.protocol} className="inline-flex flex-col items-start gap-0.5">
          <span className={`inline-flex items-center gap-1 whitespace-nowrap rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
            item.converted
              ? 'border-violet-500/25 bg-violet-500/8 text-violet-700 dark:text-violet-300'
              : 'border-emerald-500/25 bg-emerald-500/8 text-emerald-700 dark:text-emerald-300'
          }`}>
            {protocolLabel(item.protocol)}
            <span className="opacity-80">{item.converted ? (showVerification && item.upstream_protocol ? '→ ' + protocolLabel(item.upstream_protocol) : '转换') : '直连'}</span>
            {showVerification && (
              <span className={item.probe === 'failed' ? 'text-rose-600 dark:text-rose-300' : item.probe === 'inconclusive' ? 'text-amber-600 dark:text-amber-300' : 'opacity-75'}>
                · {verificationLabels[item.probe ?? 'untested'] ?? verificationLabels.untested}
              </span>
            )}
          </span>
          {showVerification && item.modes && (
            <span className="px-1 text-[10px] opacity-80">{protocolModesLabel(item.modes)}</span>
          )}
        </span>
      ))}
    </div>
  );
}
