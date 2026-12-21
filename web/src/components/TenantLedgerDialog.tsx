import { useEffect, useState } from 'react';
import { getTenantDetail, normalizeErrorMessage } from '../lib/api';
import { formatCnyShort } from '../lib/format';
import { LedgerBadge, ledgerView } from './LedgerBadge';
import { Dialog } from './ui/Dialog';
import { LoadingSkeleton } from './ui/LoadingSkeleton';

interface Props {
  tenantId: string;
  username: string;
  email?: string | null;
  onClose: () => void;
  onFilter?: (query: string) => void;
}

export function TenantLedgerDialog({ tenantId, username, email, onClose, onFilter }: Props) {
  const [detail, setDetail] = useState<Awaited<ReturnType<typeof getTenantDetail>>>();
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    setDetail(undefined);
    void getTenantDetail(tenantId, controller.signal)
      .then((data) => { if (!controller.signal.aborted) setDetail(data); })
      .catch((e: Error) => { if (!controller.signal.aborted) setError(normalizeErrorMessage(e.message)); });
    return () => controller.abort();
  }, [tenantId, attempt]);

  const name = detail?.user.username || username;
  const contact = detail?.user.email || email;
  const records = detail?.recharge_records ?? [];
  const balance = detail && '当前余额 ' + formatCnyShort(detail.user.balance_nano_cny);
  return (
    <Dialog open onClose={onClose} title={'用户充值与兑换记录 · ' + name}
      description={[contact, balance].filter(Boolean).join(' · ')} maxWidthClass="max-w-xl">
      {error ? (
        <div role="alert" className="space-y-3 text-center text-xs">
          <p className="wrap-anywhere">{error}</p>
          <button type="button" className="btn-secondary" onClick={() => setAttempt(attempt + 1)}>重试</button>
        </div>
      ) : !detail ? (
        <LoadingSkeleton layout="dialog" label="正在加载用户充值与兑换明细" />
      ) : !records.length ? (
        <div className="py-8 text-center text-xs text-neutral-400">暂无余额变动记录</div>
      ) : (
        <div className="max-h-[52vh] space-y-2 overflow-y-auto pr-1 text-xs">
          {records.map((entry) => {
            const positive = entry.delta_nano_cny >= 0;
            const view = ledgerView(entry);
            return (
              <div key={entry.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 rounded-xl border border-neutral-200/80 bg-neutral-50/70 px-3 py-2.5 dark:border-white/8 dark:bg-white/[0.03]">
                <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                  <LedgerBadge kind={view.kind} />
                  <span className="min-w-0 wrap-anywhere font-medium">{view.reason}</span>
                </div>
                <div className={`font-mono-num text-sm font-bold ${positive
                  ? 'text-emerald-600 dark:text-emerald-400' : 'text-amber-600 dark:text-amber-400'}`}>
                  {positive && '+'}{formatCnyShort(entry.delta_nano_cny)}
                </div>
                <div className="font-mono-num col-span-2 flex flex-wrap gap-x-2 text-[10px] text-neutral-500 dark:text-neutral-400">
                  <span>{new Date(entry.created_at).toLocaleString('zh-CN', { hour12: false })}</span>
                  <span>变动后余额 {formatCnyShort(entry.balance_after_nano_cny)}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}
      <div className="mt-4 flex justify-between gap-2 text-xs">
        {onFilter && <button type="button" className="btn-secondary h-9 px-3" onClick={() => {
          onFilter(contact || name);
          onClose();
        }}>仅筛选该用户记录</button>}
        <button type="button" className="btn-primary ml-auto h-9 px-4" onClick={onClose}>关闭</button>
      </div>
    </Dialog>
  );
}
