import type { BalanceLedgerEntry } from '../lib/types';

const credit = 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400';
const neutral = 'bg-neutral-200/75 text-neutral-700 dark:bg-white/10 dark:text-neutral-300';
const kinds = new Map<string, [string, string]>([
  ['compensation', ['余额补偿', credit]],
  ['redeem', ['卡密兑换', credit]],
  ['payment', ['在线支付', 'bg-sky-500/12 text-sky-600 dark:text-sky-400']],
  ['aff_transfer', ['返利转入', 'bg-violet-500/12 text-violet-600 dark:text-violet-400']],
  ['refund', ['余额退款', 'bg-amber-500/12 text-amber-600 dark:text-amber-400']],
  ['refund_rollback', ['退款撤销', credit]],
  ['recharge', ['人工调整', neutral]],
]);

export function commissionSource(kind: string) {
  if (kind === 'online_recharge') return '在线支付';
  return kinds.get(kind)?.[0] ?? '余额充值';
}

export function LedgerBadge({ kind }: { kind: string }) {
  const [label, color] = kinds.get(kind) ?? ['余额变动', neutral];
  return <span className={`inline-flex shrink-0 rounded-md px-2 py-0.5 text-[11px] font-medium ${color}`}>{label}</span>;
}

// Older servers returned internal compensation references and unabridged notes.
export function ledgerView(entry: Pick<BalanceLedgerEntry, 'id' | 'kind' | 'ref_id' | 'reason'>) {
  if (entry.kind === 'compensation' || entry.ref_id?.startsWith('compensation:')) {
    const cache = entry.reason?.includes('缓存') || entry.ref_id?.includes('low-cache');
    return { kind: 'compensation', reference: entry.id, reason: cache ? '低缓存补偿' : '余额补偿' };
  }
  const reason = entry.reason === 'admin_adjust' ? '人工调整' : entry.reason;
  return { kind: entry.kind, reference: entry.ref_id || entry.id, reason: reason || '—' };
}
