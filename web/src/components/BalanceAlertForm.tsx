import { useEffect, useState, type ReactNode } from 'react';
import { Bell } from 'lucide-react';
import { cnyToNano, nanoToCnyNumber } from '../lib/format';
import type { BalanceAlertConfig } from '../lib/types';
import { FormInput } from './ui/FormField';
import { Switch } from './ui/Switch';

interface Props {
  title: string;
  description: string;
  value?: BalanceAlertConfig;
  defaultThreshold: number;
  saving: boolean;
  disabled?: boolean;
  onSave: (settings: BalanceAlertConfig) => void;
  children?: ReactNode;
}

export function BalanceAlertForm({ title, description, value, defaultThreshold, saving, disabled, onSave, children }: Props) {
  const savedEnabled = value?.enabled ?? true;
  const savedThreshold = value?.threshold_nano_cny ?? cnyToNano(defaultThreshold);
  const [enabled, setEnabled] = useState(savedEnabled);
  const [threshold, setThreshold] = useState(String(nanoToCnyNumber(savedThreshold)));
  const locked = disabled || saving;

  useEffect(() => {
    setEnabled(savedEnabled);
    setThreshold(String(nanoToCnyNumber(savedThreshold)));
  }, [savedEnabled, savedThreshold]);

  return (
    <form
      className="surface-card space-y-3 rounded-2xl p-4 sm:p-6"
      onSubmit={(event) => {
        event.preventDefault();
        if (!locked) onSave({ enabled, threshold_nano_cny: enabled ? cnyToNano(Number(threshold)) : savedThreshold });
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-50">
          <Bell className="h-4 w-4 text-emerald-500" />
          {title}
        </h3>
        <Switch size="sm" label="邮件提醒" checked={enabled} onChange={setEnabled} disabled={locked} />
      </div>
      <div className="flex flex-wrap items-end gap-2.5 sm:gap-3">
        <label className="min-w-32 flex-1 text-xs text-neutral-600 sm:max-w-48 dark:text-neutral-300">
          低于此金额时提醒（元）
          <FormInput
            className="input-field mt-1.5 h-9 w-full text-xs"
            type="number"
            min={0.01}
            max={100_000}
            step={0.01}
            required
            value={threshold}
            onChange={(event) => setThreshold(event.target.value)}
            disabled={!enabled || locked}
          />
        </label>
        {children}
        <button type="submit" disabled={locked} className="btn-secondary h-9 shrink-0 px-3 text-xs">
          {saving ? '保存中…' : '保存提醒'}
        </button>
      </div>
      <p className="text-xs text-neutral-500 dark:text-neutral-400">{description}</p>
    </form>
  );
}
