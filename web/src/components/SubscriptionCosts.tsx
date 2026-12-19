import { useCallback, useEffect, useState } from 'react';
import { Plus } from 'lucide-react';
import { listSubscriptionCosts, normalizeErrorMessage, saveSubscriptionCost, voidSubscriptionCost } from '../lib/api';
import { cnyToNano, formatCnyShort, nanoToCnyNumber } from '../lib/format';
import { Dialog } from './ui/Dialog';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';

interface BillInput {
  id?: string;
  account_id: string;
  starts_at: string;
  ends_at: string;
  amount_nano_cny: number;
  total_credits: number;
  used_credits: number;
  sync_monthly: boolean;
  time_prorated?: boolean;
  note: string;
}

interface Bill extends BillInput {
  id: string;
  account_name: string;
  account_deleted: boolean;
  settled: boolean;
  settled_at?: string | null;
  voided_at?: string | null;
  paid_nano_cny?: number;
  used_nano_cny: number;
  idle_nano_cny: number;
  remaining_nano_cny: number;
}

interface Ledger {
  items: Bill[];
  accounts: { id: string; name: string; deleted: boolean }[];
}

const formatTime = new Intl.DateTimeFormat('sv-SE', { timeZone: 'Asia/Shanghai', dateStyle: 'short', timeStyle: 'short' });
const toInputTime = (date: string) => formatTime.format(new Date(date)).replace(' ', 'T');
const toTimestamp = (date: string) => new Date(`${date}:00+08:00`).toISOString();

export function SubscriptionCosts() {
  const [ledger, setLedger] = useState<Ledger | null>(null);
  const [draft, setDraft] = useState<(BillInput & { close: boolean }) | null>(null);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const [pendingVoid, setPendingVoid] = useState<string | null>(null);
  const read = useCallback(async () => {
    try {
      setLedger(await listSubscriptionCosts<Ledger>());
    } catch (error) {
      setError(normalizeErrorMessage((error as Error).message));
    }
  }, []);
  useEffect(() => { void read(); }, [read]);

  const edit = (bill?: Bill) => {
    setError('');
    setDraft(bill ? { ...bill, starts_at: toInputTime(bill.starts_at), ends_at: toInputTime(bill.ends_at), close: false } : {
      account_id: '', starts_at: toInputTime(new Date().toISOString()), ends_at: '', amount_nano_cny: 0,
      total_credits: 0, used_credits: 0, sync_monthly: false, note: '', close: false,
    });
  };

  const save = async () => {
    if (!draft || saving) return;
    setSaving(true);
    setError('');
    try {
      const { id, account_id, amount_nano_cny, total_credits, used_credits, sync_monthly, time_prorated, close, note } = draft;
      if (!account_id || !draft.starts_at || !draft.ends_at) throw new Error('请选择渠道并填写完整账期');
      await saveSubscriptionCost({
          id, account_id, starts_at: toTimestamp(draft.starts_at), ends_at: toTimestamp(draft.ends_at),
          amount_nano_cny, total_credits, used_credits, sync_monthly, time_prorated, close, note,
      });
      setDraft(null);
      await read();
    } catch (error) {
      setError(normalizeErrorMessage((error as Error).message));
    } finally {
      setSaving(false);
    }
  };

  const voidBill = async (id: string) => {
    if (pendingVoid !== id) {
      setPendingVoid(id);
      return;
    }
    setSaving(true);
    setError('');
    try {
      await voidSubscriptionCost(id);
      setPendingVoid(null);
      await read();
    } catch (error) {
      setError(normalizeErrorMessage((error as Error).message));
    } finally {
      setSaving(false);
    }
  };

  const totals = (ledger?.items ?? []).reduce((sum, bill) => ({
    paid: sum.paid + (bill.paid_nano_cny ?? bill.amount_nano_cny), used: sum.used + bill.used_nano_cny, idle: sum.idle + bill.idle_nano_cny,
  }), { paid: 0, used: 0, idle: 0 });

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <p className="text-xs text-neutral-500">录入已付款的账期。误记或未付款的账单可以作废。</p>
        </div>
        <button type="button" onClick={() => edit()} disabled={!ledger} className="btn-secondary h-8 px-3 text-xs"><Plus className="h-4 w-4" />录入账单</button>
      </div>
      {error && !draft && <p role="alert" className="text-xs text-rose-500">{error}</p>}
      <div className="grid grid-cols-3 gap-2 text-xs sm:gap-4">
        {([['累计实付', totals.paid], ['已用成本', totals.used], ['闲置成本', totals.idle]] as const).map(([label, value]) =>
          <div className="rounded-xl bg-neutral-100 px-3 py-2.5 dark:bg-white/5" key={label}><span className="text-neutral-500">{label}</span><div className="font-mono-num mt-1 font-semibold">{formatCnyShort(value)}</div></div>,
        )}
      </div>
      {ledger?.items.length ? <div className="md:overflow-x-auto">
        <table className="responsive-records w-full whitespace-nowrap text-left text-xs">
          <thead className="text-neutral-500"><tr>{['渠道 / 账期（北京时间）', '实付', '摊销依据', '已用成本', '闲置成本', '剩余待摊', '状态', '操作'].map((title) => <th className="px-2 py-2 font-medium" key={title}>{title}</th>)}</tr></thead>
          <tbody className="divide-y divide-neutral-200 dark:divide-white/8">{ledger.items.map((bill) => <tr key={bill.id}>
            <td data-mobile-label="渠道 / 账期（北京时间）" data-mobile-wide className="px-2 py-2"><div className="font-medium">{bill.account_name}{bill.account_deleted && ' · 已删除'}</div><div className="text-[11px] text-neutral-500">{formatTime.format(new Date(bill.starts_at))} 至 {formatTime.format(new Date(bill.ends_at))}</div></td>
            <td data-mobile-label="实付" className="px-2">{formatCnyShort(bill.paid_nano_cny ?? bill.amount_nano_cny)}</td>
            <td data-mobile-label="摊销依据" className="px-2">{bill.time_prorated ? '按时间' : `${Number(bill.used_credits.toFixed(4))} / ${Number(bill.total_credits.toFixed(4))} 积分`}</td>
            <td data-mobile-label="已用成本" className="px-2">{formatCnyShort(bill.used_nano_cny)}</td>
            <td data-mobile-label="闲置成本" className="px-2">{formatCnyShort(bill.idle_nano_cny)}</td>
            <td data-mobile-label="剩余待摊" className="px-2">{formatCnyShort(bill.remaining_nano_cny)}</td>
            <td data-mobile-label="状态" className="px-2">{bill.voided_at ? '已作废' : bill.settled ? '已结算' : new Date(bill.starts_at).getTime() > Date.now() ? '待开始' : '账期中'}
              {(bill.voided_at || bill.settled_at) && <div className="text-[11px] text-neutral-500">{formatTime.format(new Date((bill.voided_at || bill.settled_at)!))}</div>}
            </td>
            <td className="px-2">{!bill.voided_at && <div className="flex flex-wrap gap-2">
              <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={() => { setPendingVoid(null); edit(bill); }}>核对</button>
              <button type="button" disabled={saving} className="btn-secondary h-7 px-2 text-xs text-rose-600" onClick={() => void voidBill(bill.id)}>{pendingVoid === bill.id ? '确认作废' : '作废'}</button>
            </div>}</td>
          </tr>)}</tbody>
        </table>
      </div> : ledger && <p className="text-xs text-neutral-500">暂无订阅账单</p>}

      <Dialog open={Boolean(draft)} onClose={() => { if (!saving) setDraft(null); }} title={draft?.id ? '核对订阅账单' : '录入订阅账单'} maxWidthClass="max-w-xl">
        {draft && <form className="space-y-4 text-xs" onSubmit={(event) => { event.preventDefault(); void save(); }}>
          <div className="space-y-1"><label className="text-neutral-500">平台渠道</label>
            {draft.id ? <div>{ledger?.items.find((item) => item.id === draft.id)?.account_name}</div> : <Select value={draft.account_id} onChange={(account_id) => setDraft({ ...draft, account_id })} placeholder="选择渠道" options={(ledger?.accounts ?? []).map((account) => ({ value: account.id, label: account.name + (account.deleted ? '（已删除）' : '') }))} />}
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="space-y-1 text-neutral-500">账期开始（北京时间）<FormInput type="datetime-local" required value={draft.starts_at} onChange={(e) => setDraft({ ...draft, starts_at: e.target.value })} /></label>
            <label className="space-y-1 text-neutral-500">账期结束（北京时间）<FormInput type="datetime-local" required value={draft.ends_at} onChange={(e) => setDraft({ ...draft, ends_at: e.target.value })} /></label>
            <label className="space-y-1 text-neutral-500">实付金额（元）<FormInput type="number" min="0.01" step="0.01" required value={draft.amount_nano_cny ? nanoToCnyNumber(draft.amount_nano_cny) : ''} onChange={(e) => setDraft({ ...draft, amount_nano_cny: cnyToNano(Number(e.target.value)) })} /></label>
            {!draft.time_prorated && <>
              <label className="space-y-1 text-neutral-500">账期总积分<FormInput type="number" min="0.0001" step="any" required value={draft.total_credits || ''} onChange={(e) => setDraft({ ...draft, total_credits: Number(e.target.value) })} /></label>
              <label className="space-y-1 text-neutral-500">已用积分<FormInput type="number" min="0" max={draft.total_credits} step="any" required value={draft.used_credits} onChange={(e) => setDraft({ ...draft, used_credits: Number(e.target.value) })} /></label>
            </>}
            <label className="space-y-1 text-neutral-500">备注<FormInput maxLength={500} value={draft.note} onChange={(e) => setDraft({ ...draft, note: e.target.value })} /></label>
          </div>
          {!draft.time_prorated && <label className="flex items-center gap-2"><input type="checkbox" checked={draft.sync_monthly} onChange={(e) => setDraft({ ...draft, sync_monthly: e.target.checked })} />与上游同账期的月额度自动同步</label>}
          {!ledger?.items.find((item) => item.id === draft.id)?.settled && <label className="flex items-center gap-2"><input type="checkbox" checked={draft.close} onChange={(e) => setDraft({ ...draft, close: e.target.checked })} />立即结算，将剩余待摊金额计入闲置成本</label>}
          {error && <p role="alert" className="text-rose-500">{error}</p>}
          <div className="flex justify-end"><button type="submit" disabled={saving} className="btn-primary h-8 px-3 text-xs">{saving ? '保存中…' : '保存账单'}</button></div>
        </form>}
      </Dialog>
    </section>
  );
}
