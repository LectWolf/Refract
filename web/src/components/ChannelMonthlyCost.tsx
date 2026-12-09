import { useState } from 'react';
import { cnyToNano, formatCnyShort, nanoToCnyNumber } from '../lib/format';
import type { AccountCostSettings, SaveAccountCostSettings } from '../lib/types';
import { FormInput } from './ui/FormField';
import { Switch } from './ui/Switch';

const beijingOffsetMs = 8 * 60 * 60 * 1000;
const beijingDateTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai', dateStyle: 'short', timeStyle: 'short', hourCycle: 'h23',
});

function inputTime(date: string) {
  return new Date(Date.parse(date) + beijingOffsetMs).toISOString().slice(0, 19);
}

function timestamp(value: string) {
  return new Date(`${value}+08:00`).toISOString();
}

export function ChannelMonthlyCost({ settings, saving, onSave, onClose }: {
  settings: AccountCostSettings;
  saving: boolean;
  onSave: (payload: SaveAccountCostSettings) => void;
  onClose: () => void;
}) {
  const { plan, latest, detected_period: detected } = settings;
  const suggested = detected && (!latest || Date.parse(detected.ends_at) > Date.parse(latest.ends_at) + 60_000)
    ? detected : null;
  const [amount, setAmount] = useState(() => {
    const nano = plan?.amount_nano_cny ?? latest?.amount_nano_cny;
    return nano ? String(nanoToCnyNumber(nano)) : '';
  });
  const [autoRenew, setAutoRenew] = useState(plan?.auto_renew ?? Boolean(detected));
  const [addPeriod, setAddPeriod] = useState(!latest);
  const [start, setStart] = useState(() => inputTime(suggested?.starts_at ?? latest?.ends_at ?? new Date().toISOString()));
  const [end, setEnd] = useState(() => suggested ? inputTime(suggested.ends_at) : '');

  return (
    <form className="space-y-4 text-xs" onSubmit={(event) => {
      event.preventDefault();
      if (!saving) onSave({
        mode: 'monthly', amount_nano_cny: cnyToNano(Number(amount)), auto_renew: autoRenew,
        new_period: addPeriod ? { starts_at: timestamp(start), ends_at: timestamp(end) } : undefined,
      });
    }}>
      {latest && (
        <div className="space-y-1 rounded-xl border border-neutral-200/80 p-3 dark:border-white/10">
          <div className="flex justify-between gap-2 font-medium">
            <span>最近账期 · {latest.settled ? '已结算' : '未结算'}</span>
            <span>{formatCnyShort(latest.amount_nano_cny)}</span>
          </div>
          <div className="text-neutral-500">{beijingDateTime.format(new Date(latest.starts_at))} 至 {beijingDateTime.format(new Date(latest.ends_at))}</div>
          <div className="text-neutral-500">
            {latest.time_prorated ? '按账期摊销' : '按月度积分摊销'} · 已用 {formatCnyShort(latest.used_nano_cny)}
            {latest.settled ? ` · 闲置 ${formatCnyShort(latest.idle_nano_cny)}` : ` · 待摊 ${formatCnyShort(latest.remaining_nano_cny)}`}
          </div>
        </div>
      )}
      <label className="block space-y-1 text-neutral-500">
        <span>月实付金额（元）</span>
        <FormInput type="number" required min="0.01" max="9000000" step="0.01" value={amount} onChange={(event) => setAmount(event.target.value)} className="input-field h-9 text-sm" />
      </label>
      <div className="space-y-1">
        <Switch size="sm" label="检测到续期时自动记账" checked={autoRenew} onChange={setAutoRenew} />
        <p className="text-neutral-500">检测到上游进入新账期后自动记账，也可以手动录入已付款的账期。</p>
      </div>
      {latest && (
        <Switch size="sm" label="录入新账期" checked={addPeriod} onChange={setAddPeriod} />
      )}
      {addPeriod && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <label className="space-y-1 text-neutral-500">
            <span>账期开始（北京时间）</span>
            <FormInput type="datetime-local" step="1" required value={start} onChange={(event) => setStart(event.target.value)} className="input-field h-9 text-xs" />
          </label>
          <label className="space-y-1 text-neutral-500">
            <span>账期结束（北京时间）</span>
            <FormInput type="datetime-local" step="1" required value={end} onChange={(event) => setEnd(event.target.value)} className="input-field h-9 text-xs" />
          </label>
        </div>
      )}
      <p className="text-neutral-500">有同账期月度积分时按用量摊销，其余账期按时间摊销。提前到期或删除时，剩余金额计入闲置成本。</p>
      <div className="flex justify-end gap-2">
        <button type="button" disabled={saving} onClick={onClose} className="btn-secondary h-9 px-4 text-xs">取消</button>
        <button type="submit" disabled={saving} className="btn-primary h-9 px-5 text-xs">{saving ? '保存中…' : '保存成本设置'}</button>
      </div>
    </form>
  );
}
