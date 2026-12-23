import { useState, type Dispatch, type SetStateAction } from 'react';
import { Trash2 } from 'lucide-react';
import { normalizeErrorMessage, sampleDeepSeekFingerprint } from '../lib/api';
import type { AccountWithHealth, GroupConfig } from '../lib/types';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';
import { Switch } from './ui/Switch';

type Settings = NonNullable<GroupConfig['deepseek_chat_compatibility']>;

interface Props {
  value: Settings;
  onChange: Dispatch<SetStateAction<Settings>>;
  accounts: AccountWithHealth[];
  preferredAccount?: string;
  onNotify: (message: string, variant: 'success' | 'error') => void;
}

export function DeepSeekChatCompatibilityFields({ value, onChange, accounts, preferredAccount, onNotify }: Props) {
  const [source, setSource] = useState('');
  const [model, setModel] = useState('');
  const [fingerprint, setFingerprint] = useState('');
  const [sampling, setSampling] = useState(false);

  const options = accounts.map(({ account }) => account)
    .filter((account) => account.enabled && !account.owner_tenant_id && account.credential_kind === 'api_key'
      && /^https:\/\/api\.deepseek\.com(?:\/v1)?\/*$/i.test(account.runtime.endpoint.base_url))
    .map((account) => ({ value: account.id, label: account.name }));
  const accountId = [source, preferredAccount, options[0]?.value].find(
    (id) => options.some((option) => option.value === id),
  ) ?? '';

  function addReference() {
    const id = model.trim();
    const reference = fingerprint.trim();
    if (!id || id.includes('*') || !/^[\w-]{1,128}$/.test(reference)) {
      onNotify('请输入具体的上游模型 ID 和系统指纹', 'error');
      return;
    }
    onChange((settings) => ({
      ...settings,
      reference_fingerprints: { ...settings.reference_fingerprints, [id]: reference },
    }));
    setModel('');
    setFingerprint('');
  }

  async function sample() {
    setSampling(true);
    try {
      const result = await sampleDeepSeekFingerprint(accountId, model.trim());
      setFingerprint(result.fingerprint);
    } catch (error) {
      onNotify(normalizeErrorMessage(error instanceof Error ? error.message : String(error)), 'error');
    } finally {
      setSampling(false);
    }
  }

  return (
    <section aria-label="DeepSeek 官Key 兼容" className="surface-subtle space-y-3 rounded-xl p-3.5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <div className="font-semibold text-neutral-800 dark:text-neutral-100">DeepSeek 官Key 兼容</div>
          <p className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
            Chat 直通时补齐缓存字段和工具调用 ID，并校验请求参数。流式 Logprobs 保留上游原值。
          </p>
        </div>
        <Switch size="sm" checked={value.enabled} onChange={(enabled) => onChange((settings) => ({ ...settings, enabled }))}
          label={value.enabled ? '已开启' : '已关闭'} />
      </div>
      {value.enabled && (
        <div className="space-y-2 border-t border-neutral-200/80 pt-3 dark:border-white/10">
          <div>
            <div className="text-xs font-medium text-neutral-700 dark:text-neutral-200">参考系统指纹</div>
            <p className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
              按实际出站模型 ID 匹配，仅在上游缺少系统指纹时填入。可手动填写，或用官方渠道取样一次。
            </p>
          </div>
          {Object.entries(value.reference_fingerprints).map(([id, reference]) => (
            <div key={id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-2 rounded-lg border border-neutral-200/80 px-2.5 py-1.5 dark:border-white/10">
              <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px]">
                <span className="wrap-anywhere font-medium">{id}</span>
                <code className="wrap-anywhere text-neutral-500 dark:text-neutral-400">{reference}</code>
              </div>
              <button type="button" aria-label={`移除 ${id} 的参考指纹`} className="btn-secondary h-7 px-2 text-rose-500"
                onClick={() => onChange((settings) => {
                  const next = { ...settings.reference_fingerprints };
                  delete next[id];
                  return { ...settings, reference_fingerprints: next };
                })}>
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            </div>
          ))}
          <div className="grid gap-2 sm:grid-cols-2">
            <FormInput aria-label="上游模型 ID" placeholder="上游模型 ID，如 deepseek-v4.1-flash"
              value={model} disabled={sampling} onChange={(event) => { setModel(event.target.value); setFingerprint(''); }}
              className="input-field h-8 font-mono text-xs" />
            <FormInput aria-label="系统参考指纹" placeholder="system_fingerprint"
              value={fingerprint} onChange={(event) => setFingerprint(event.target.value)}
              className="input-field h-8 font-mono text-xs" />
          </div>
          <div className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_auto_auto] sm:items-center">
            {options.length > 0 && (
              <>
                <div className="min-w-0">
                  <Select ariaLabel="官方指纹取样渠道" value={accountId} options={options} onChange={setSource} />
                </div>
                <button type="button" className="btn-secondary h-8 px-2.5 text-xs" onClick={() => void sample()}
                  disabled={!model.trim() || !accountId || sampling}>
                  {sampling ? '取样中…' : '取样参考指纹'}
                </button>
              </>
            )}
            <button type="button" className="btn-secondary h-8 px-2.5 text-xs sm:col-start-3" onClick={addReference}
              disabled={!model.trim() || !fingerprint.trim() || sampling}>
              添加参考指纹
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
