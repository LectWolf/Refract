import { useEffect, useState } from 'react';
import { Copy, MessageCircle, Save } from 'lucide-react';
import { getQqRewardSettings, normalizeErrorMessage, saveQqRewardSettings } from '../lib/api';
import { copyTextToClipboard } from '../lib/clipboard';
import type { QqRewardSettings } from '../lib/types';
import { FormInput, FormTextarea } from './ui/FormField';
import { LoadingSkeleton } from './ui/LoadingSkeleton';
import { Switch } from './ui/Switch';

type Props = {
  publicUrl?: string;
  onNotify: (message: string, variant?: 'success' | 'error' | 'info') => void;
};

export function QqRewardSettingsForm({ publicUrl, onNotify }: Props) {
  const [draft, setDraft] = useState<QqRewardSettings | null>(null);
  const [secret, setSecret] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    void getQqRewardSettings(controller.signal).then((settings) => {
      if (!controller.signal.aborted) setDraft(settings);
    }).catch((error: Error) => {
      if (!controller.signal.aborted) onNotify(normalizeErrorMessage(error.message), 'error');
    }).finally(() => {
      if (!controller.signal.aborted) setLoading(false);
    });
    return () => controller.abort();
  }, [onNotify, reload]);

  if (loading) return <LoadingSkeleton label="正在加载 QQ 入群设置" />;
  if (!draft) {
    return <section className="surface-card rounded-2xl p-4">
      <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => { setLoading(true); setReload((value) => value + 1); }}>
        重新加载 QQ 入群设置
      </button>
    </section>;
  }
  const current = draft;
  const callbackBase = publicUrl?.startsWith('https://') ? publicUrl : window.location.origin;
  const callback = new URL(current.callback_path, callbackBase).href;

  async function save() {
    const { enabled, app_id, group_number, group_openid, join_url, welcome_message, use_gateway } = current;
    setSaving(true);
    try {
      setDraft(await saveQqRewardSettings({ enabled, app_id, group_number, group_openid, join_url, welcome_message, use_gateway, app_secret: secret }));
      setSecret('');
      onNotify('QQ 入群设置已保存', 'success');
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setSaving(false);
    }
  }

  return (
    <form className="surface-card space-y-4 rounded-2xl p-4 sm:p-5" onSubmit={(event) => { event.preventDefault(); void save(); }}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h3 className="flex items-center gap-2 text-sm font-semibold"><MessageCircle className="h-4 w-4 text-emerald-600" />QQ 入群验证</h3>
        <Switch checked={current.enabled} onChange={(enabled) => setDraft({ ...current, enabled })} label="启用入群验证" />
      </div>
      <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
        将官方机器人设为目标群管理员。启用后，用户加入指定 QQ 群即可参与签到。
      </p>
      <div className="grid gap-3 sm:grid-cols-2">
        {([
          ['app_id', '机器人 AppID', 'QQ 开放平台的应用 ID'],
          ['group_number', 'QQ群号', '展示给签到用户'],
          ['group_openid', '群 OpenID', '机器人收到的目标群 group_openid'],
          ['join_url', '加群链接（选填）', 'https://qm.qq.com/…'],
        ] as const).map(([name, label, placeholder]) => (
          <label key={name} className="grid min-w-0 gap-1.5 text-xs font-medium">
            <span>{label}</span>
            <FormInput className="input-field h-9.5 text-xs" value={current[name]} placeholder={placeholder}
              required={current.enabled && name !== 'join_url'}
              inputMode={name === 'app_id' || name === 'group_number' ? 'numeric' : undefined}
              onChange={(event) => setDraft({ ...current, [name]: event.currentTarget.value })} />
          </label>
        ))}
        <label className="grid min-w-0 gap-1.5 text-xs font-medium">
          <span>机器人密钥</span>
          <FormInput className="input-field h-9.5 text-xs" type="password" autoComplete="new-password"
            required={current.enabled && !current.secret_configured}
            placeholder={current.secret_configured ? '已保存，留空保留' : '填写 Bot Secret'}
            value={secret} onChange={(event) => setSecret(event.currentTarget.value)} />
        </label>
        {!current.use_gateway && <label className="grid min-w-0 gap-1.5 text-xs font-medium">
          <span>官方事件回调地址</span>
          <span className="flex min-w-0 gap-2">
            <FormInput className="input-field h-9.5 min-w-0 flex-1 text-xs" readOnly value={callback} />
            <button className="btn-secondary h-9.5 px-2.5 text-xs" type="button" aria-label="复制回调地址" onClick={() => {
              void copyTextToClipboard(callback).then((ok) => onNotify(ok ? '已复制回调地址' : '复制失败', ok ? 'success' : 'error'));
            }}><Copy className="h-3.5 w-3.5" /></button>
          </span>
        </label>}
      </div>
      <div className="flex flex-wrap items-center gap-3 text-xs">
        <Switch checked={current.use_gateway} onChange={(use_gateway) => setDraft({ ...current, use_gateway })} label="通过 WebSocket 接收事件" />
        {current.use_gateway && <span className="text-neutral-500 dark:text-neutral-400">
          {current.gateway_connected ? '机器人已连接' : '机器人未连接'}
        </span>}
      </div>
      <label className="grid gap-1.5 text-xs font-medium">
        <span>入群欢迎语</span>
        <FormTextarea className="input-field min-h-20 text-xs" rows={3} maxLength={500}
          value={current.welcome_message} placeholder="留空不发送欢迎消息"
          onChange={(event) => setDraft({ ...current, welcome_message: event.currentTarget.value })} />
      </label>
      {current.observed_group_openid && (
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="text-neutral-500">最近收到事件的群</span>
          <code className="wrap-anywhere">{current.observed_group_openid}</code>
          {current.observed_group_openid !== current.group_openid && (
            <button type="button" className="btn-secondary h-7 px-2 text-xs"
              onClick={() => setDraft({ ...current, group_openid: current.observed_group_openid! })}>填入群 OpenID</button>
          )}
        </div>
      )}
      <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-3 text-xs leading-relaxed text-neutral-600 dark:border-white/8 dark:bg-white/5 dark:text-neutral-300">
        {current.use_gateway ? '保存机器人设置后将自动连接 QQ。' : '保存 AppID 和密钥后，在 QQ 开放平台配置回调并订阅申请入群、成员加入和退出、群聊 @ 机器人消息。'}
        在目标群 @ 机器人后，刷新设置页可查看群 OpenID。更换群 OpenID 后，用户须在新群重新绑定。
      </div>
      <div className="flex justify-end border-t border-neutral-200/70 pt-3 dark:border-white/8">
        <button type="submit" className="btn-primary h-9 px-4 text-xs" disabled={saving}>
          <Save className="h-4 w-4" />{saving ? '保存中…' : '保存 QQ 设置'}
        </button>
      </div>
    </form>
  );
}
