import { Select } from './ui/Select';

interface Props {
  models: string[];
  model: string;
  onChange?: (model: string) => void;
  loading: boolean;
  error?: string;
  retry: () => void;
  hasKey: boolean;
  onCopy?: () => void;
  copied?: boolean;
}

export function CodexModelField({ models, model, onChange, loading, error, retry, hasKey, onCopy, copied }: Props) {
  if (error) return (
    <div className="flex flex-wrap items-center gap-2 text-xs text-amber-700 dark:text-amber-300">
      <span role="status">{error}</span>
      <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={retry}>重试</button>
    </div>
  );
  if (!model) return <p role="status" className="text-xs text-neutral-500 dark:text-neutral-400">
    {!hasKey ? '填入完整密钥后会自动匹配 Codex 模型。' : loading ? '正在读取此密钥可用的 Codex 模型…' : '此密钥暂无可用的 Responses 模型。'}
  </p>;
  if (!onChange) return <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-neutral-500 dark:text-neutral-400">
    <span>Codex 默认模型</span>
    <code className="min-w-0 wrap-anywhere text-neutral-700 dark:text-neutral-200">{model}</code>
  </p>;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs text-neutral-600 dark:text-neutral-300">Codex 默认模型</span>
      <div className="min-w-0 flex-1 sm:max-w-72">
        <Select ariaLabel="Codex 默认模型" options={models.map((id) => ({ value: id, label: id }))}
          value={model} onChange={onChange} searchable searchPlaceholder="搜索此密钥可用的模型" size="sm" />
      </div>
      {onCopy && <button type="button" className="btn-secondary h-9 px-2 text-xs" onClick={onCopy}>
        {copied ? '已复制' : '复制模型列表'}
      </button>}
      <span className="text-xs text-neutral-500 dark:text-neutral-400">{models.length} 个模型</span>
    </div>
  );
}
