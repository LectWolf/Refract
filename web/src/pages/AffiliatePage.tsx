import { useAffiliatePagination } from '../lib/useAffiliatePagination';
import { Pagination } from '../components/ui/Pagination';
import { commissionSource } from '../components/LedgerBadge';
import { copyTextToClipboard } from '../lib/clipboard';
import { useCallback, useEffect, useState } from 'react';
import { ArrowRightLeft, Check, Coins, Copy, Gift, Users } from 'lucide-react';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import {
  getUserAff,
  normalizeErrorMessage,
  transferAffToBalance,
} from '../lib/api';
import { formatCnyShort } from '../lib/format';
import type { UserAffData } from '../lib/types';

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
  onBalanceChanged?: () => void;
}

export function AffiliatePage({ onNotify, onBalanceChanged }: Props) {
  const [data, setData] = useState<UserAffData | null>(null);
  const [loading, setLoading] = useState(true);
  const [transferring, setTransferring] = useState(false);
  const [copied, setCopied] = useState(false);
  const [tab, setTab] = useState<'invites' | 'commissions' | 'transfers'>('invites');

  const records = useAffiliatePagination(data, tab);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setData(await getUserAff());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setLoading(false);
    }
  }, [onNotify]);

  useEffect(() => {
    void load();
  }, [load]);

  const origin = typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:5173';
  const inviteUrl = data?.aff_code ? `${origin}/register?aff=${data.aff_code}` : '';

  async function copyInviteLink() {
    if (!inviteUrl) return;
    if (!await copyTextToClipboard(inviteUrl, () => onNotify('复制邀请链接失败', 'error'))) return;
    setCopied(true);
    onNotify('已复制专属邀请链接', 'success');
    window.setTimeout(() => setCopied(false), 1600);
  }

  async function handleTransfer() {
    if (!data || data.aff_balance_nano_cny <= 0 || transferring) return;
    setTransferring(true);
    try {
      const res = await transferAffToBalance();
      onNotify(`已成功提取 ${formatCnyShort(res.transferred_nano_cny)} 到钱包余额`, 'success');
      await load();
      onBalanceChanged?.();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setTransferring(false);
    }
  }

  const ratePct = data ? ((data.aff_rate_bps ?? 0) / 100).toFixed(1).replace(/\.0$/, '') : '0';

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-4 rounded-2xl p-6">
        <div className="space-y-1">
          <div className="flex items-center gap-2">
            <Gift className="h-4.5 w-4.5 text-emerald-500" />
            <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
              邀请返利 (AFF)
            </h2>
            {data && (
              <span
                className={`rounded-md px-2 py-0.5 text-[10px] font-medium ${
                  data.aff_enabled
                    ? 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                    : 'bg-neutral-500/12 text-neutral-500'
                }`}
              >
                {data.aff_enabled ? `开启中 · 返利 ${ratePct}%` : '暂未开启'}
              </span>
            )}
          </div>
          <p className="text-xs text-neutral-500 dark:text-neutral-400">
            好友通过专属链接注册后，每次在线支付充值成功，返利会自动入账，可转入钱包余额。
          </p>
        </div>

        <button
          type="button"
          disabled={!data || data.aff_balance_nano_cny <= 0 || transferring}
          onClick={() => void handleTransfer()}
          className="btn-primary h-9 px-4 text-xs disabled:opacity-50"
        >
          <ArrowRightLeft className="h-3.5 w-3.5" />
          {transferring
            ? '提取中...'
            : data && data.aff_balance_nano_cny > 0
              ? `返利转余额 (${formatCnyShort(data.aff_balance_nano_cny)})`
              : '暂无可提取返利'}
        </button>
      </div>

      {/* Invite Link Copy Card */}
      <div className="surface-card rounded-2xl p-5">
        <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1.5 sm:gap-x-3">
            <div className="col-span-2 text-xs font-medium text-neutral-500 dark:text-neutral-400">
              你的专属邀请链接（邀请码：<span className="font-mono-num font-semibold text-neutral-800 dark:text-neutral-100">{data?.aff_code || '-'}</span>）
            </div>
            <div title={inviteUrl} className="font-mono-num h-10 truncate rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 text-xs leading-[38px] text-neutral-800 dark:border-white/10 dark:bg-[#141417] dark:text-neutral-200">
              {inviteUrl || '正在生成...'}
            </div>
          <button
            type="button"
            disabled={!inviteUrl}
            onClick={copyInviteLink}
            className="btn-secondary h-10 justify-center px-2.5 text-xs whitespace-nowrap sm:px-4"
          >
            {copied ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
            {copied ? '已复制链接' : '复制邀请链接'}
          </button>
        </div>
      </div>

      {/* KPI Cards */}
      <div className="grid grid-cols-2 gap-4 lg:grid-cols-4">
        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-xs text-neutral-500">
            <span>累计邀请人数</span>
            <Users className="h-4 w-4 text-sky-500" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-neutral-900 dark:text-white">
            {data?.invite_count ?? 0}
          </div>
          <div className="mt-1 text-[11px] text-neutral-400">已绑定有效受邀用户</div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-xs text-neutral-500">
            <span>可转出返利</span>
            <Coins className="h-4 w-4 text-emerald-500" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-emerald-600 dark:text-emerald-400">
            {formatCnyShort(data?.aff_balance_nano_cny ?? 0)}
          </div>
          <div className="mt-1 text-[11px] text-neutral-400">点击右上角可转入消费余额</div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-xs text-neutral-500">
            <span>累计获得返利</span>
            <Gift className="h-4 w-4 text-violet-500" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-neutral-900 dark:text-white">
            {formatCnyShort(data?.aff_total_earned_nano_cny ?? 0)}
          </div>
          <div className="mt-1 text-[11px] text-neutral-400">历史累计返利总额</div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-xs text-neutral-500">
            <span>返利规则</span>
            <ArrowRightLeft className="h-4 w-4 text-neutral-400" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-neutral-900 dark:text-white">
            {ratePct}%
          </div>
          {data && data.aff_max_per_user_nano_cny > 0 && (
            <div className="font-mono-num mt-1 text-[11px] text-neutral-400">
              单人上限 {formatCnyShort(data.aff_max_per_user_nano_cny)}
            </div>
          )}
        </div>
      </div>

      {/* Sub-records */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="border-b border-neutral-200/80 px-2.5 py-3.5 sm:px-5 dark:border-white/8">
          <SegmentedControl
            size="sm"
            fullWidth
            className="sm:w-auto [&_button]:px-1.5 sm:[&_button]:px-2.5"
            value={tab}
            onChange={(v) => setTab(v as typeof tab)}
            options={[
              { value: 'invites', label: `我的邀请 (${data?.invites.length ?? 0})` },
              { value: 'commissions', label: `返利明细 (${data?.commissions.length ?? 0})` },
              { value: 'transfers', label: `提取记录 (${data?.transfers.length ?? 0})` },
            ]}
          />
        </div>

        {loading ? (
          <LoadingSkeleton layout="table" label="正在加载邀请返利明细" />
        ) : tab === 'invites' ? (
          (data?.invites.length ?? 0) === 0 ? (
            <div className="p-10 text-center text-xs text-neutral-400">暂无邀请用户记录</div>
          ) : (
            <div className="divide-y divide-neutral-200/60 dark:divide-white/6">
              {records.invites.map((inv) => (
                <div key={inv.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 px-3.5 py-3 text-xs sm:px-5">
                  <div className="min-w-0 wrap-anywhere">
                    <div className="font-medium text-neutral-900 dark:text-neutral-100">
                      {inv.invitee_username}
                    </div>
                    <div className="font-mono-num text-[11px] text-neutral-400">
                      {inv.invitee_email || '未绑定邮箱'}
                    </div>
                  </div>
                  <div className="font-mono-num whitespace-nowrap text-right text-[10px] text-neutral-400 sm:text-[11px]">
                    {new Date(inv.created_at).toLocaleString('zh-CN', { hour12: false })}
                  </div>
                </div>
              ))}
            </div>
          )
        ) : tab === 'commissions' ? (
          (data?.commissions.length ?? 0) === 0 ? (
            <div className="p-10 text-center text-xs text-neutral-400">暂无返利入账记录</div>
          ) : (
            <div className="divide-y divide-neutral-200/60 dark:divide-white/6">
              {records.commissions.map((c) => (
                <div key={c.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 px-3.5 py-3 text-xs sm:px-5">
                  <div className="min-w-0 wrap-anywhere">
                    <div className="font-medium text-neutral-900 dark:text-neutral-100">
                      来自 {c.invitee_username} 的充值返利
                    </div>
                    <div className="font-mono-num text-[11px] text-neutral-400">
                      来源 {commissionSource(c.source_kind)} · 充值金额{' '}
                      {formatCnyShort(c.recharge_nano_cny)}
                    </div>
                  </div>
                  <div className="text-right whitespace-nowrap">
                    <div className="font-mono-num font-semibold text-emerald-600 dark:text-emerald-400">
                      +{formatCnyShort(c.commission_nano_cny)}
                    </div>
                    <div className="font-mono-num text-[10px] text-neutral-400">
                      {new Date(c.created_at).toLocaleString('zh-CN', { hour12: false })}
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )
        ) : (data?.transfers.length ?? 0) === 0 ? (
          <div className="p-10 text-center text-xs text-neutral-400">暂无提取转入余额记录</div>
        ) : (
          <div className="divide-y divide-neutral-200/60 dark:divide-white/6">
            {records.transfers.map((tr) => (
              <div key={tr.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 px-3.5 py-3 text-xs sm:px-5">
                <div className="min-w-0 wrap-anywhere">
                  <div className="font-medium text-neutral-900 dark:text-neutral-100">
                    返利提取至消费余额
                  </div>
                  <div className="font-mono-num text-[11px] text-neutral-400">
                    转入后余额 {formatCnyShort(tr.balance_after_nano_cny)}
                  </div>
                </div>
                <div className="text-right whitespace-nowrap">
                  <div className="font-mono-num font-semibold text-emerald-600 dark:text-emerald-400">
                    +{formatCnyShort(tr.amount_nano_cny)}
                  </div>
                  <div className="font-mono-num text-[10px] text-neutral-400">
                    {new Date(tr.created_at).toLocaleString('zh-CN', { hour12: false })}
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
        {!loading && <Pagination {...records.pagination} />}
      </div>
    </div>
  );
}
