import { KeyRound, LoaderCircle } from 'lucide-react';
import { useState } from 'react';
import { listUserKeys, normalizeErrorMessage } from '../lib/api';
import type { UserApiKeyItem } from '../lib/types';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';

interface Props {
  signedIn: boolean;
  value: string;
  invalid?: boolean;
  onChange: (value: string) => void;
  onOpenKeys: () => void;
}

export function DocsKeySetup({ signedIn, value, invalid, onChange, onOpenKeys }: Props) {
  const [keys, setKeys] = useState<UserApiKeyItem[] | null>(null);
  const [selected, setSelected] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const selectedKey = keys?.find(({ id }) => id === selected);

  async function loadKeys() {
    setLoading(true);
    setError('');
    try {
      const { items } = await listUserKeys();
      setKeys(items.filter((key) => key.active && (!key.expires_at || Date.parse(key.expires_at) > Date.now())
        && (!key.group_status || key.group_status === 'enabled')));
    } catch (error) {
      setError(normalizeErrorMessage((error as Error).message));
    } finally {
      setLoading(false);
    }
  }

  return (
    <section id="api-key" className="surface-card scroll-mt-36 rounded-2xl border-l-2 border-l-emerald-500/70 p-4 sm:p-5">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h2 className="flex items-center gap-2 text-base font-semibold text-neutral-900 dark:text-neutral-100"><KeyRound className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />填入 API 密钥</h2>
          <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">填入后，复制配置和导入时会自动带上密钥。密钥只在当前页面使用。</p>
        </div>
        <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={onOpenKeys}>{signedIn ? '管理 API 密钥' : '登录创建密钥'}</button>
      </div>
      <div className="mt-4 flex min-w-0 flex-wrap gap-2">
        {signedIn && keys && keys.length > 0 && (
          <div className="w-full sm:w-52">
            <Select ariaLabel="选择已有 API 密钥" placeholder="选择已有 API 密钥" searchable size="sm"
              value={selected} options={keys.map((key) => ({ value: key.id, label: key.name, desc: key.key_prefix }))}
              onChange={(next) => {
                setSelected(next);
                onChange(keys.find(({ id }) => id === next)?.raw_key ?? '');
              }} />
          </div>
        )}
        {signedIn && keys === null && <button type="button" className="btn-secondary h-9 px-3 text-xs" onClick={() => void loadKeys()} disabled={loading}>
          {loading && <LoaderCircle className="h-3.5 w-3.5 animate-spin" />}{loading ? '加载中' : '选用已有密钥'}
        </button>}
        <FormInput type="password" aria-label="完整 API 密钥" aria-invalid={invalid} placeholder="粘贴完整 API 密钥"
          className="input-field h-9 min-w-0 basis-44 flex-1 font-mono text-xs" value={value} onChange={(event) => {
            setSelected('');
            onChange(event.target.value);
          }} />
        {value && <button type="button" className="btn-secondary h-9 px-3 text-xs" onClick={() => { setSelected(''); onChange(''); }}>清除</button>}
      </div>
      {error && <p role="alert" className="mt-2 text-xs text-red-600 dark:text-red-400">{error}</p>}
      {invalid && <p className="mt-2 text-xs text-amber-700 dark:text-amber-300">请粘贴完整密钥，避免包含空格或换行。</p>}
      {keys?.length === 0 && <p className="mt-2 text-xs text-neutral-500">当前没有可用密钥，可前往 API 密钥页面创建。</p>}
      {selectedKey && !selectedKey.raw_key && <p className="mt-2 text-xs text-amber-700 dark:text-amber-300">这把历史密钥只有前缀记录，请粘贴完整密钥。</p>}
    </section>
  );
}
