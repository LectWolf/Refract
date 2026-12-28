import { useEffect, useState } from 'react';
import { Save } from 'lucide-react';
import { listGroups, listRewardModels, normalizeErrorMessage, updateGeneralSettings } from '../lib/api';
import type { GroupConfig, RewardSettings } from '../lib/types';
import { AdminRewardStats } from './AdminRewardStats';
import { QqRewardSettingsForm } from './QqRewardSettingsForm';
import { DatePicker } from './ui/DatePicker';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';
import { Switch } from './ui/Switch';

const tokensPerMillion = 1_000_000;
const defaults: RewardSettings = {
  enabled: false, group_id: null, models: [], starts_on: null, qualifying_requests: 1,
  daily_tokens: 10_000_000, daily_requests: null, invite_tokens: 20_000_000,
};

type Props = {
  settings?: RewardSettings;
  inviteEnabled?: boolean;
  publicUrl?: string;
  onSaved: () => void;
  onNotify: (message: string, variant?: 'success' | 'error' | 'info') => void;
};

export function RewardSettingsForm({ settings, inviteEnabled, publicUrl, onSaved, onNotify }: Props) {
  const [draft, setDraft] = useState(settings ?? defaults);
  const [dailyMillions, setDailyMillions] = useState(String(draft.daily_tokens / tokensPerMillion));
  const [inviteMillions, setInviteMillions] = useState(String(draft.invite_tokens / tokensPerMillion));
  const [models, setModels] = useState<string[]>([]);
  const [loadingModels, setLoadingModels] = useState(Boolean(draft.group_id));
  const [groups, setGroups] = useState<GroupConfig[]>([]);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let disposed = false;
    void listGroups().then((items) => {
      if (!disposed) setGroups(items);
    }).catch((error: Error) => {
      if (!disposed) onNotify(normalizeErrorMessage(error.message), 'error');
    });
    return () => { disposed = true; };
  }, [onNotify]);

  useEffect(() => {
    if (!draft.group_id) return;
    const controller = new AbortController();
    void listRewardModels(draft.group_id, controller.signal).then((items) => {
      if (!controller.signal.aborted) setModels(items);
    }).catch((error: Error) => {
      if (!controller.signal.aborted) onNotify(normalizeErrorMessage(error.message), 'error');
    }).finally(() => {
      if (!controller.signal.aborted) setLoadingModels(false);
    });
    return () => controller.abort();
  }, [draft.group_id, onNotify]);

  const update = <K extends keyof RewardSettings,>(name: K, value: RewardSettings[K]) => {
    setDraft((previous) => ({ ...previous, [name]: value }));
  };

  async function save() {
    if (draft.enabled && (!draft.group_id || !draft.starts_on || !draft.models.length)) {
      onNotify('请设置开始日期、固定分组和可用模型', 'error');
      return;
    }
    setSaving(true);
    try {
      const response = await updateGeneralSettings({
        rewards: {
          ...draft,
          daily_tokens: Math.round(Number(dailyMillions) * tokensPerMillion),
          invite_tokens: Math.round(Number(inviteMillions) * tokensPerMillion),
        },
      });
      if (response.site.rewards) setDraft(response.site.rewards);
      onNotify('签到活动设置已保存', 'success');
      onSaved();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="min-w-0 space-y-4">
      <form className="surface-card space-y-4 rounded-2xl p-4 sm:p-5" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="text-sm font-semibold">设置签到奖励</h3>
          <Switch checked={draft.enabled} onChange={(value) => update('enabled', value)} label="开放活动" />
        </div>
        <p className="text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
          从开始日期起，每 7 天自动进入下一期，按北京时间计算。好友通过邀请链接完成注册后发放邀请额度。
        </p>
        <div className="grid grid-cols-2 gap-3 xl:grid-cols-3">
          <div className="min-w-0 space-y-1.5">
            <div className="text-xs font-medium">固定分组</div>
            <Select ariaLabel="固定分组" value={draft.group_id ?? ''} onChange={(id) => {
              if (id === draft.group_id) return;
              setDraft((previous) => ({ ...previous, group_id: id || null, models: [] }));
              setModels([]);
              setLoadingModels(Boolean(id));
            }}
              options={groups.filter((item) => item.enabled !== false).map((item) => ({ value: item.id, label: item.name }))}
              searchable searchPlaceholder="搜索分组" placeholder="选择分组" />
          </div>
          <div className="min-w-0 space-y-1.5">
            <div className="text-xs font-medium">固定模型</div>
            <Select multiple ariaLabel="固定模型" value={draft.models} onChange={(value) => update('models', value)}
              options={[...new Set([...models, ...draft.models])].map((model) => ({ value: model, label: model }))}
              searchable searchPlaceholder="搜索分组模型" disabled={!draft.group_id || loadingModels}
              placeholder={loadingModels ? '正在加载模型' : '选择模型（可多选）'} />
          </div>
          <div className="min-w-0 space-y-1.5">
            <div className="text-xs font-medium">开始日期</div>
            <DatePicker value={draft.starts_on ?? ''} onChange={(date) => update('starts_on', date || null)} />
          </div>
          {([
            ['每日 Token 奖励', dailyMillions, setDailyMillions, 0.000001],
            ['每位好友的 Token 奖励', inviteMillions, setInviteMillions, 0],
          ] as const).map(([label, value, setValue, min]) => (
            <label key={label} className="flex min-w-0 flex-col justify-between gap-1.5 text-xs font-medium">
              <span>{label}</span>
              <span className="relative">
                <FormInput className="input-field h-9.5 pr-8 font-mono-num text-xs" type="number" required
                  min={min} max={1_000_000} step={0.000001} value={value} onChange={(event) => setValue(event.currentTarget.value)} />
                <span className="pointer-events-none absolute inset-y-0 right-2.5 flex items-center text-neutral-500">M</span>
              </span>
            </label>
          ))}
          <label className="flex min-w-0 flex-col justify-between gap-1.5 text-xs font-medium">
            <span>每日签到所需付费请求</span>
            <FormInput className="input-field h-9.5 font-mono-num text-xs" type="number" required min={0} max={1000}
              value={Number.isNaN(draft.qualifying_requests) ? '' : draft.qualifying_requests}
              onChange={(event) => update('qualifying_requests', event.currentTarget.valueAsNumber)} />
          </label>
          <label className="flex min-w-0 flex-col justify-between gap-1.5 text-xs font-medium">
            <span>每日成功请求上限</span>
            <FormInput className="input-field h-9.5 font-mono-num text-xs" type="number" min={1} max={10_000}
              placeholder="留空不限" value={draft.daily_requests ?? ''}
              onChange={(event) => update('daily_requests', event.currentTarget.value === '' ? null : event.currentTarget.valueAsNumber)} />
          </label>
        </div>
        {inviteEnabled === false && draft.invite_tokens > 0 && (
          <p className="text-xs text-amber-700 dark:text-amber-400">邀请注册当前关闭。请在「邀请返利」设置中开启邀请功能。</p>
        )}
        <div className="flex justify-end border-t border-neutral-200/70 pt-3 dark:border-white/8">
          <button type="submit" className="btn-primary h-9 px-4 text-xs" disabled={saving}>
            <Save className="h-4 w-4" />{saving ? '保存中…' : '保存设置'}
          </button>
        </div>
      </form>
      <QqRewardSettingsForm publicUrl={publicUrl} onNotify={onNotify} />
      <AdminRewardStats />
    </div>
  );
}
