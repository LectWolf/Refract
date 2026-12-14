import { copyTextToClipboard } from '../lib/clipboard';
import { paginate } from '../lib/pagination';
import { useState } from 'react';
import { Copy, Plus, QrCode, Ticket } from 'lucide-react';
import { Dialog } from '../components/ui/Dialog';
import { Pagination } from '../components/ui/Pagination';
import { generateRedeemCodes, normalizeErrorMessage } from '../lib/api';
import { cnyToNano, formatCnyShort } from '../lib/format';
import type { RedeemCodeRecord } from '../lib/types';
import { FormInput } from '../components/ui/FormField';

interface Props {
  redeemCodes: RedeemCodeRecord[];
  onRefresh: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

export function RedeemPage({ redeemCodes, onRefresh, onNotify }: Props) {
  const [modalOpen, setModalOpen] = useState(false);
  const [prefix, setPrefix] = useState('RFR');
  const [count, setCount] = useState('5');
  const [amount, setAmount] = useState('20');
  const [generatedCodes, setGeneratedCodes] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const { totalPages, safePage, items: pagedCodes } = paginate(redeemCodes, page, pageSize);

  async function handleGenerateCodes() {
    try {
      const res = await generateRedeemCodes({
        prefix: prefix.trim() || 'RFR',
        count: Number(count) || 1,
        amount_nano_cny: cnyToNano(Number(amount) || 0),
      });
      setGeneratedCodes(res.codes.map((c) => c.code));
      setModalOpen(false);
      onNotify(`已生成 ${res.codes.length} 张人民币兑换卡密`, 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-4 rounded-2xl p-5">
        <div className="flex items-start gap-3">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-neutral-100 text-neutral-700 dark:bg-white/8 dark:text-emerald-400">
            <Ticket className="h-4.5 w-4.5" />
          </div>
          <div>
            <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
              兑换码与入账管理
            </h2>
            <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
              已发行 {redeemCodes.length} 张 · 已核销 {redeemCodes.filter((c) => c.used_by_tenant_id).length} 张
            </p>
          </div>
        </div>

        <button type="button" onClick={() => setModalOpen(true)} className="btn-primary h-9 px-4 text-xs">
          <Plus className="h-3.5 w-3.5" />
          批量生成兑换码
        </button>
      </div>

      {/* Newly generated codes banner */}
      {generatedCodes.length > 0 && (
        <div className="surface-card rounded-2xl border-emerald-500/35 bg-emerald-500/[0.04] p-5">
          <div className="mb-2 flex items-center justify-between text-xs">
            <span className="font-semibold text-emerald-700 dark:text-emerald-300">
              新生成卡密 · 共 {generatedCodes.length} 张（请及时保存）
            </span>
            <button
              type="button"
              onClick={async () => {
                if (!await copyTextToClipboard(generatedCodes.join('\n'), () => onNotify('复制卡密失败', 'error'))) return;
                onNotify('已复制全部生成卡密', 'success');
              }}
              className="btn-secondary h-8 px-3 text-xs"
            >
              <Copy className="h-3.5 w-3.5" />
              一键复制全部
            </button>
          </div>
          <pre className="font-mono-num max-h-40 overflow-auto rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 text-xs dark:border-white/8 dark:bg-[#0B0B0D]">
            {generatedCodes.join('\n')}
          </pre>
        </div>
      )}

      {/* Redeem Ledger Table */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-neutral-200/80 px-5 py-3.5 text-xs dark:border-white/8">
          <span className="font-semibold text-neutral-900 dark:text-neutral-50">发行与核销记录</span>
          <span className="inline-flex items-center gap-1.5 text-[11px] text-neutral-400">
            <QrCode className="h-3.5 w-3.5 text-sky-500" />
            支付宝当面付回调：<code className="font-mono-num">POST /api/payments/alipay/notify</code>
          </span>
        </div>
        <div className="hidden overflow-x-auto md:block">
          <table className="w-full text-left text-xs">
          <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
            <tr>
              <th className="px-5 py-3.5 font-medium">卡密前缀</th>
              <th className="px-4 py-3.5 font-medium">面额</th>
              <th className="px-4 py-3.5 font-medium">核销状态</th>
              <th className="px-5 py-3.5 font-medium">核销用户 ID</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
            {redeemCodes.length === 0 ? (
              <tr>
                <td colSpan={4} className="px-5 py-10 text-center text-neutral-400">
                  暂无兑换码记录，点击右上角「批量生成兑换码」立即生成。
                </td>
              </tr>
            ) : (
              pagedCodes.map((c) => (
                <tr key={c.code_hash} className="hover:bg-neutral-50 dark:hover:bg-white/3">
                  <td className="px-5 py-3.5 font-mono-num font-medium text-neutral-900 dark:text-neutral-100">
                    {c.code_prefix}***
                  </td>
                  <td className="px-4 py-3.5 font-mono-num font-semibold text-emerald-600 dark:text-emerald-400">
                    {formatCnyShort(c.amount_nano_cny)}
                  </td>
                  <td className="px-4 py-3.5">
                    <span className="inline-flex items-center gap-1.5">
                      <span
                        className={c.used_by_tenant_id ? 'status-dot-zinc' : 'status-dot-green'}
                      />
                      {c.used_by_tenant_id ? '已核销' : '待兑换'}
                    </span>
                  </td>
                  <td className="px-5 py-3.5 font-mono-num text-neutral-500 dark:text-neutral-400">
                    {c.used_by_tenant_id || '-'}
                  </td>
                </tr>
              ))
            )}
          </tbody>
          </table>
        </div>

        {/* Mobile Compact Cards */}
        <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
          {redeemCodes.length === 0 ? (
            <div className="px-4 py-10 text-center text-xs text-neutral-400">
              暂无兑换码记录，点击右上角「批量生成兑换码」立即生成。
            </div>
          ) : (
            pagedCodes.map((c) => (
              <div key={c.code_hash} className="flex items-center justify-between gap-2 p-3.5 text-xs">
                <div className="min-w-0">
                  <div className="font-mono-num font-medium text-neutral-900 dark:text-neutral-100">
                    {c.code_prefix}***
                  </div>
                  <div className="mt-0.5 text-[11px] text-neutral-400">
                    {c.used_by_tenant_id ? `核销：${c.used_by_tenant_id}` : '待兑换'}
                  </div>
                </div>
                <div className="shrink-0 text-right">
                  <div className="font-mono-num font-semibold text-emerald-600 dark:text-emerald-400">
                    {formatCnyShort(c.amount_nano_cny)}
                  </div>
                  <div className="mt-0.5 inline-flex items-center gap-1 text-[11px]">
                    <span
                      className={c.used_by_tenant_id ? 'status-dot-zinc' : 'status-dot-green'}
                    />
                    {c.used_by_tenant_id ? '已核销' : '待兑换'}
                  </div>
                </div>
              </div>
            ))
          )}
        </div>
        {redeemCodes.length > 0 && (
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={redeemCodes.length}
            unitLabel="张兑换码"
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => {
              setPageSize(n);
              setPage(1);
            }}
          />
        )}
      </div>

      {/* Generate Redeem Codes Modal */}
      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title="批量生成人民币兑换卡密"
        description="明文仅在生成当次展示，系统持久化保存 SHA-256 哈希，核销一次立即作废。"
        maxWidthClass="max-w-md"
      >
        <div className="space-y-4">
          <div className="grid grid-cols-3 gap-3">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">前缀</label>
              <FormInput
                value={prefix}
                maxLength={16}
                onChange={(e) => setPrefix(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">数量 (张)</label>
              <FormInput
                value={count}
                onChange={(e) => setCount(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">面额</label>
              <FormInput
                value={amount}
                onChange={(e) => setAmount(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setModalOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button type="button" onClick={handleGenerateCodes} className="btn-primary h-9 px-4 text-xs">
              立即生成
            </button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
