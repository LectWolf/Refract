import { useEffect, useMemo, useState } from 'react';
import { Copy, Plus, Ticket, Trash2 } from 'lucide-react';
import { Checkbox } from '../components/ui/Checkbox';
import { Dialog } from '../components/ui/Dialog';
import { FormInput } from '../components/ui/FormField';
import { Pagination } from '../components/ui/Pagination';
import { Select } from '../components/ui/Select';
import { Tooltip } from '../components/ui/Tooltip';
import { copyRedeemCodes, destroyRedeemCodes, generateRedeemCodes, normalizeErrorMessage } from '../lib/api';
import { copyTextToClipboard } from '../lib/clipboard';
import { cnyToNano, formatCnyShort } from '../lib/format';
import { paginate } from '../lib/pagination';
import type { RedeemCodeRecord } from '../lib/types';

interface Props {
  redeemCodes: RedeemCodeRecord[];
  onRefresh: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

const statusLabels = { pending: '待兑换', used: '已核销', destroyed: '已销毁' };
const statusOptions = [
  { value: 'all', label: '全部状态' },
  ...Object.entries(statusLabels).map(([value, label]) => ({ value, label })),
];

function codeStatus(record: RedeemCodeRecord) {
  if (record.destroyed_at) return 'destroyed';
  if (record.used_by_tenant_id) return 'used';
  return 'pending';
}

function CodeStatus({ record }: { record: RedeemCodeRecord }) {
  const status = codeStatus(record);
  return (
    <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
      <span className={status === 'pending' ? 'status-dot-green' : 'status-dot-zinc'} />
      {statusLabels[status]}
    </span>
  );
}

function RedeemedBy({ record }: { record: RedeemCodeRecord }) {
  if (!record.used_by_tenant_id) return <span className="text-neutral-400">—</span>;
  const user = record.used_by_user;
  return (
    <div className="wrap-anywhere">
      <div className="font-medium text-neutral-800 dark:text-neutral-200">{user?.name || '用户已移除'}</div>
      {user?.email && <div className="mt-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">{user.email}</div>}
    </div>
  );
}

export function RedeemPage({ redeemCodes, onRefresh, onNotify }: Props) {
  const [modalOpen, setModalOpen] = useState(false);
  const [prefix, setPrefix] = useState('RFR');
  const [count, setCount] = useState('5');
  const [amount, setAmount] = useState('20');
  const [generating, setGenerating] = useState(false);
  const [generated, setGenerated] = useState<{ code_hash: string; code: string }[]>([]);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [query, setQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState('all');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [destroyed, setDestroyed] = useState<Record<string, string>>({});
  const [pendingDestroy, setPendingDestroy] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copying, setCopying] = useState(false);

  const records = useMemo(() => redeemCodes.map((record) => (
    destroyed[record.code_hash] && !record.destroyed_at
      ? { ...record, destroyed_at: destroyed[record.code_hash], can_copy: false }
      : record
  )), [redeemCodes, destroyed]);
  const filtered = useMemo(() => records.filter((record) => {
    const text = query.trim().toLowerCase();
    return (statusFilter === 'all' || codeStatus(record) === statusFilter)
      && (!text || record.code_prefix.toLowerCase().includes(text) || record.note?.toLowerCase().includes(text));
  }), [records, query, statusFilter]);
  const { totalPages, safePage, items: pagedCodes } = paginate(filtered, page, pageSize);
  const pagePending = pagedCodes.filter((row) => codeStatus(row) === 'pending');
  const filteredPending = filtered.filter((row) => codeStatus(row) === 'pending');
  const selectedPending = records.filter((row) => codeStatus(row) === 'pending' && selected.has(row.code_hash));
  const copyable = selectedPending.filter((row) => row.can_copy);
  const pageChecked = pagePending.length > 0 && pagePending.every((row) => selected.has(row.code_hash));
  const unavailableHashes = new Set(records.filter((row) => codeStatus(row) !== 'pending').map((row) => row.code_hash));
  const activeGenerated = generated.filter((row) => !unavailableHashes.has(row.code_hash));
  const pendingCount = records.filter((row) => codeStatus(row) === 'pending').length;
  const usedCount = records.filter((row) => codeStatus(row) === 'used').length;
  const batchDestroyHashes = selectedPending.map((row) => row.code_hash);
  const batchDestroyKey = `batch:${batchDestroyHashes.join(',')}`;

  useEffect(() => {
    if (!pendingDestroy) return;
    const timer = window.setTimeout(() => setPendingDestroy(null), 3500);
    return () => window.clearTimeout(timer);
  }, [pendingDestroy]);

  function updateSelection(rows: RedeemCodeRecord[], checked: boolean) {
    setPendingDestroy(null);
    setSelected((previous) => {
      const next = new Set(previous);
      for (const row of rows) {
        if (checked) next.add(row.code_hash);
        else next.delete(row.code_hash);
      }
      return next;
    });
  }

  async function clipboard(codes: string[]) {
    if (!await copyTextToClipboard(codes.join('\n'), () => onNotify('复制卡密失败', 'error'))) return;
    onNotify(`已复制 ${codes.length} 张卡密`, 'success');
  }

  async function handleCopy(rows: Pick<RedeemCodeRecord, 'code_hash'>[]) {
    setCopying(true);
    try {
      const { codes } = await copyRedeemCodes(rows.map((record) => record.code_hash));
      if (codes.length) await clipboard(codes);
      if (codes.length !== rows.length) {
        onNotify(`${rows.length - codes.length} 张卡密无法复制，请刷新后查看状态`, 'info');
        onRefresh();
      }
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setCopying(false);
    }
  }

  async function handleDestroy(hashes: string[]) {
    setBusy(true);
    try {
      const { destroyed: hashesDestroyed } = await destroyRedeemCodes(hashes);
      const now = new Date().toISOString();
      const destroyedSet = new Set(hashesDestroyed);
      setDestroyed((previous) => ({ ...previous, ...Object.fromEntries(hashesDestroyed.map((hash) => [hash, now])) }));
      setGenerated((previous) => previous.filter((row) => !destroyedSet.has(row.code_hash)));
      setSelected((previous) => new Set([...previous].filter((hash) => !hashes.includes(hash))));
      if (destroyedSet.size) onNotify(`已销毁 ${destroyedSet.size} 张卡密`, 'success');
      if (destroyedSet.size !== hashes.length) onNotify(`${hashes.length - destroyedSet.size} 张卡密已无法销毁`, 'info');
      onRefresh();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setBusy(false);
    }
  }

  function destroyButton(actionKey: string, hashes: string[], label: string) {
    const confirming = pendingDestroy === actionKey;
    return (
      <button type="button" disabled={busy || copying}
        aria-label={confirming ? '再次点击确认销毁' : label}
        onClick={() => {
          if (!confirming) {
            setPendingDestroy(actionKey);
            return;
          }
          setPendingDestroy(null);
          void handleDestroy(hashes);
        }}
        className={confirming
          ? 'inline-flex h-7 items-center gap-1 rounded-lg bg-rose-600 px-2 text-[11px] font-medium text-white hover:bg-rose-700'
          : 'btn-secondary h-7 px-2 text-[11px] text-rose-600 dark:text-rose-400'}>
        <Trash2 className="h-3 w-3" />{confirming ? '确认销毁' : label}
      </button>
    );
  }

  async function handleGenerateCodes() {
    if (generating) return;
    const quantity = Number(count);
    const amountNano = cnyToNano(Number(amount));
    if (!Number.isInteger(quantity) || quantity < 1 || quantity > 100 || !Number.isSafeInteger(amountNano) || amountNano <= 0) {
      onNotify('请输入 1 至 100 张卡密及大于零的面额', 'error');
      return;
    }
    setGenerating(true);
    try {
      const { codes } = await generateRedeemCodes({
        prefix: prefix.trim() || 'RFR', count: quantity, amount_nano_cny: amountNano,
      });
      setGenerated(codes);
      setModalOpen(false);
      setPage(1);
      setQuery('');
      setStatusFilter('all');
      onNotify(`已生成 ${codes.length} 张兑换码`, 'success');
      onRefresh();
    } catch (error) {
      onNotify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setGenerating(false);
    }
  }

  function rowActions(record: RedeemCodeRecord) {
    if (codeStatus(record) !== 'pending') return null;
    return (
      <div className="flex justify-end gap-1.5">
        <Tooltip content={record.can_copy ? undefined : '旧卡密只保存了校验信息，无法复制完整卡密'}>
          <button type="button" disabled={!record.can_copy || copying || busy} onClick={() => void handleCopy([record])}
            className="btn-secondary h-7 px-2 text-[11px] disabled:opacity-50">
            <Copy className="h-3 w-3" />复制
          </button>
        </Tooltip>
        {destroyButton(record.code_hash, [record.code_hash], '销毁')}
      </div>
    );
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-4 rounded-2xl p-5">
        <div className="flex items-start gap-3">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-neutral-100 text-neutral-700 dark:bg-white/8 dark:text-emerald-400">
            <Ticket className="h-4.5 w-4.5" />
          </div>
          <div>
            <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">兑换码与入账管理</h2>
            <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
              待兑换 {pendingCount} 张 · 已核销 {usedCount} 张 · 已销毁 {records.length - pendingCount - usedCount} 张
            </p>
          </div>
        </div>
        <button type="button" onClick={() => setModalOpen(true)} className="btn-primary h-9 px-4 text-xs">
          <Plus className="h-3.5 w-3.5" />批量生成兑换码
        </button>
      </div>

      {activeGenerated.length > 0 && (
        <div className="surface-card rounded-2xl border-emerald-500/35 bg-emerald-500/[0.04] p-4">
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <span className="font-semibold text-emerald-700 dark:text-emerald-300">新生成 {activeGenerated.length} 张卡密</span>
            <div className="flex gap-2">
              <button type="button" onClick={() => setGenerated([])} className="btn-secondary h-8 px-3 text-xs">收起</button>
              <button type="button" onClick={() => void handleCopy(activeGenerated)}
                disabled={busy || copying} className="btn-secondary h-8 px-3 text-xs">
                <Copy className="h-3.5 w-3.5" />复制本批
              </button>
            </div>
          </div>
          <ul className="font-mono-num mt-2 max-h-40 space-y-1 overflow-y-auto rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3 text-xs dark:border-white/8 dark:bg-[#0B0B0D]">
            {activeGenerated.map(({ code_hash, code }) => <li className="wrap-anywhere" key={code_hash}>{code}</li>)}
          </ul>
        </div>
      )}

      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-neutral-200/80 p-3 md:px-5 dark:border-white/8">
          <FormInput aria-label="搜索卡密" placeholder="搜索卡密前缀或备注" value={query}
            onChange={(event) => { setQuery(event.target.value); setPage(1); }} className="input-field h-8 min-w-0 flex-1 px-3 text-xs sm:max-w-64" />
          <Select value={statusFilter} options={statusOptions} onChange={(value) => { setStatusFilter(value); setPage(1); }} size="sm" fitWidth />
        </div>
        <div className="flex flex-wrap items-center gap-2 border-b border-neutral-200/80 px-3 py-2.5 text-xs md:px-5 dark:border-white/8">
          <Checkbox checked={pageChecked} indeterminate={!pageChecked && pagePending.some((row) => selected.has(row.code_hash))}
            disabled={!pagePending.length || busy} onChange={(checked) => updateSelection(pagePending, checked)} label="全选本页" />
          {filteredPending.length > pagePending.length && filteredPending.some((row) => !selected.has(row.code_hash)) && (
            <button type="button" className="btn-secondary h-7 px-2" disabled={busy}
              onClick={() => updateSelection(filteredPending, true)}>选择全部 {filteredPending.length} 张</button>
          )}
          {selectedPending.length > 0 && (
            <>
              <span className="text-neutral-500 dark:text-neutral-400">已选 {selectedPending.length} 张</span>
              <button type="button" className="btn-secondary h-7 px-2" onClick={() => { setSelected(new Set()); setPendingDestroy(null); }}>清空</button>
              <button type="button" className="btn-secondary h-7 px-2" disabled={!copyable.length || copying || busy}
                onClick={() => void handleCopy(copyable)}><Copy className="h-3 w-3" />复制 {copyable.length} 张</button>
              {destroyButton(batchDestroyKey, batchDestroyHashes, '批量销毁')}
            </>
          )}
        </div>

        {pagedCodes.length === 0 ? (
          <div className="px-4 py-10 text-center text-xs text-neutral-500 dark:text-neutral-400">
            {redeemCodes.length ? '没有符合条件的兑换码' : '暂无兑换码记录'}
          </div>
        ) : (
          <>
            <div className="hidden overflow-x-auto md:block">
              <table className="w-full text-left text-xs">
                <thead className="border-b border-neutral-200/80 bg-neutral-50 text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                  <tr>
                    <th className="w-10 px-5 py-3"><span className="sr-only">选择</span></th>
                    {['卡密前缀', '面额', '状态', '核销用户', '操作'].map((label) => (
                      <th key={label} className={`px-3 py-3 font-medium ${label === '操作' ? 'text-right' : ''}`}>{label}</th>
                    ))}
                  </tr>
                </thead>
                <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {pagedCodes.map((record) => (
                    <tr key={record.code_hash} className="hover:bg-neutral-50 dark:hover:bg-white/3">
                      <td className="px-5 py-3">
                        <Checkbox checked={selected.has(record.code_hash) && codeStatus(record) === 'pending'}
                          disabled={codeStatus(record) !== 'pending' || busy} onChange={(checked) => updateSelection([record], checked)} ariaLabel={`选择 ${record.code_prefix}`} />
                      </td>
                      <td className="px-3 py-3 font-mono-num">
                        <div className="wrap-anywhere font-medium">{record.code_prefix}***</div>
                        {record.note && <div className="wrap-anywhere text-[11px] text-neutral-500">{record.note}</div>}
                      </td>
                      <td className="whitespace-nowrap px-3 py-3 font-mono-num font-semibold">{formatCnyShort(record.amount_nano_cny)}</td>
                      <td className="px-3 py-3"><CodeStatus record={record} /></td>
                      <td className="px-3 py-3"><RedeemedBy record={record} /></td>
                      <td className="whitespace-nowrap px-3 py-3">{rowActions(record)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
              {pagedCodes.map((record) => (
                <div key={record.code_hash} className="space-y-2 p-3.5 text-xs">
                  <div className="flex items-start gap-2">
                    <Checkbox checked={selected.has(record.code_hash) && codeStatus(record) === 'pending'}
                      disabled={codeStatus(record) !== 'pending' || busy} onChange={(checked) => updateSelection([record], checked)} ariaLabel={`选择 ${record.code_prefix}`} />
                    <div className="min-w-0 flex-1">
                      <div className="wrap-anywhere font-mono-num font-semibold">{record.code_prefix}***</div>
                      {record.note && <div className="wrap-anywhere text-[11px] text-neutral-500">{record.note}</div>}
                      {record.used_by_tenant_id && <div className="mt-1"><RedeemedBy record={record} /></div>}
                    </div>
                    <div className="shrink-0 text-right">
                      <div className="font-mono-num font-semibold">{formatCnyShort(record.amount_nano_cny)}</div>
                      <div className="mt-0.5 text-[11px]"><CodeStatus record={record} /></div>
                    </div>
                  </div>
                  {rowActions(record)}
                </div>
              ))}
            </div>
            <Pagination page={safePage} totalPages={totalPages} totalItems={filtered.length} unitLabel="张兑换码"
              pageSize={pageSize} onPageChange={setPage} onPageSizeChange={(size) => { setPageSize(size); setPage(1); }} />
          </>
        )}
      </div>

      <Dialog open={modalOpen} onClose={() => { if (!generating) setModalOpen(false); }} title="批量生成兑换码"
        description="兑换码核销一次即失效，待兑换期间可在列表重新复制。" maxWidthClass="max-w-md">
        <form className="space-y-4" onSubmit={(event) => { event.preventDefault(); void handleGenerateCodes(); }}>
          <div className="grid grid-cols-3 gap-3">
            <label className="min-w-0 space-y-1.5 text-xs text-neutral-500">前缀
              <FormInput value={prefix} maxLength={16} onChange={(event) => setPrefix(event.target.value)} className="input-field h-10 w-full px-2" />
            </label>
            <label className="min-w-0 space-y-1.5 text-xs text-neutral-500">数量
              <FormInput inputMode="numeric" value={count} onChange={(event) => setCount(event.target.value)} className="input-field h-10 w-full px-2" />
            </label>
            <label className="min-w-0 space-y-1.5 text-xs text-neutral-500">面额（元）
              <FormInput inputMode="decimal" value={amount} onChange={(event) => setAmount(event.target.value)} className="input-field h-10 w-full px-2" />
            </label>
          </div>
          <div className="flex justify-end gap-2">
            <button type="button" disabled={generating} onClick={() => setModalOpen(false)} className="btn-secondary h-9 px-4 text-xs">取消</button>
            <button type="submit" disabled={generating} className="btn-primary h-9 px-4 text-xs">{generating ? '生成中…' : '立即生成'}</button>
          </div>
        </form>
      </Dialog>
    </div>
  );
}
