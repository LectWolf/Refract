import type { ModelProtocolSupport } from '../lib/types';

const labels: Record<string, string> = {
  open_ai_chat: 'Chat',
  open_ai_responses: 'Responses',
  anthropic_messages: 'Messages',
  gemini_gen_ai: 'Gemini',
  open_ai_image: 'Images',
  gemini_image: 'Gemini 生图',
  open_ai_embeddings: 'Embeddings',
};

const verificationLabels: Record<string, string> = {
  supported: '通过',
  failed: '未通过',
  untested: '未验证',
};

export function ModelProtocolBadges({ items, showVerification = false }: {
  items: ModelProtocolSupport[];
  showVerification?: boolean;
}) {
  return (
    <div className="flex flex-wrap gap-1.5" aria-label="支持协议">
      {items.map((item) => (
        <span key={item.protocol} className={`inline-flex items-center gap-1 whitespace-nowrap rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
          item.converted
            ? 'border-violet-500/25 bg-violet-500/8 text-violet-700 dark:text-violet-300'
            : 'border-emerald-500/25 bg-emerald-500/8 text-emerald-700 dark:text-emerald-300'
        }`}>
          {labels[item.protocol] ?? item.protocol}
          <span className="opacity-80">{item.converted ? '转换' : '直连'}</span>
          {showVerification && (
            <span className={item.probe === 'failed' ? 'text-rose-600 dark:text-rose-300' : 'opacity-75'}>
              · {verificationLabels[item.probe ?? 'untested'] ?? verificationLabels.untested}
            </span>
          )}
        </span>
      ))}
    </div>
  );
}
