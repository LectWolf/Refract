import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Activity,
  CheckCircle2,
  Copy,
  CreditCard,
  ExternalLink,
  Gift,
  Layers,
  Loader2,
  QrCode,
  Receipt,
  RefreshCw,
  TrendingUp,
  Wallet,
} from 'lucide-react';
import {
  Area,
  AreaChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import { Dialog } from '../components/ui/Dialog';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import {
  cancelPaymentOrder,
  createPaymentOrder,
  getPaymentOrder,
  getUserAnalytics,
  getUserProfile,
  redeemUserCode,
} from '../lib/api';
import { formatCnyShort, formatPercent } from '../lib/format';
import type {
  PaymentOrderRecord,
  UserAnalyticsData,
  UserBillingRecord,
  UserProfileData,
} from '../lib/types';

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
  onBalanceChanged?: () => void;
}

type RecordFilter = 'all' | 'redeem' | 'payment' | 'adjust';

const PRESET_TOPUP_AMOUNTS = [10, 50, 100, 500];

const PROVIDER_LABELS: Record<string, string> = {
  alipay: '支付宝扫码',
  epay: '易支付',
  wechat: '微信支付',
  stripe: 'Stripe',
  airwallex: 'Airwallex',
};

function billingKindMeta(kind: UserBillingRecord['kind']) {
  switch (kind) {
    case 'redeem':
      return {
        label: '卡密兑换',
        cls: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400',
      };
    case 'payment':
      return {
        label: '在线支付',
        cls: 'bg-sky-500/12 text-sky-600 dark:text-sky-400',
      };
    case 'aff_transfer':
      return {
        label: '返利转入',
        cls: 'bg-violet-500/12 text-violet-600 dark:text-violet-400',
      };
    case 'refund':
      return {
        label: '余额退回',
        cls: 'bg-amber-500/12 text-amber-600 dark:text-amber-400',
      };
    default:
      return {
        label: '人工调整',
        cls: 'bg-neutral-200/75 text-neutral-700 dark:bg-white/10 dark:text-neutral-300',
      };
  }
}

export function BalancePage({ onNotify, onBalanceChanged }: Props) {
  const [profile, setProfile] = useState<UserProfileData | null>(null);
  const [analytics, setAnalytics] = useState<UserAnalyticsData | null>(null);
  const [redeemCode, setRedeemCode] = useState('');
  const [redeeming, setRedeeming] = useState(false);

  const [topupAmount, setTopupAmount] = useState('50');
  const [selectedProvider, setSelectedProvider] = useState('alipay');
  const [creatingOrder, setCreatingOrder] = useState(false);
  const [activeOrder, setActiveOrder] = useState<PaymentOrderRecord | null>(null);
  const [cancellingOrder, setCancellingOrder] = useState(false);
  const [recordFilter, setRecordFilter] = useState<RecordFilter>('all');

  const loadData = useCallback(async () => {
    try {
      const [p, a] = await Promise.all([getUserProfile(), getUserAnalytics()]);
      setProfile(p);
      setAnalytics(a);
      const firstProvider =
        p.payment_info?.active_providers?.[0]?.provider_type ||
        p.payment_info?.enabled_provider_types?.[0];
      if (firstProvider) {
        setSelectedProvider(firstProvider);
      }
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '加载账户余额失败', 'error');
    }
  }, [onNotify]);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  async function handleRedeem() {
    if (!redeemCode.trim()) {
      onNotify('请输入兑换码', 'error');
      return;
    }
    setRedeeming(true);
    try {
      const res = await redeemUserCode(redeemCode.trim());
      setRedeemCode('');
      onNotify(`兑换成功，余额增加 ${formatCnyShort(res.delta_nano_cny)}`, 'success');
      await loadData();
      onBalanceChanged?.();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '兑换失败', 'error');
    } finally {
      setRedeeming(false);
    }
  }

  async function handleStartOnlinePay() {
    const info = profile?.payment_info;
    const min = info?.min_amount_cny ?? 1;
    const max = info?.max_amount_cny ?? 5000;
    const amt = Number(topupAmount);
    if (!Number.isFinite(amt) || amt < min || amt > max) {
      onNotify(`单笔充值金额需在 ¥${min} - ¥${max} 之间`, 'error');
      return;
    }
    setCreatingOrder(true);
    try {
      const res = await createPaymentOrder({
        amount_cny: amt,
        provider_type: selectedProvider,
      });
      setActiveOrder(res.order);
      await loadData();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '发起在线支付订单失败', 'error');
    } finally {
      setCreatingOrder(false);
    }
  }

  useEffect(() => {
    if (!activeOrder || activeOrder.status !== 'pending') return;
    const timer = window.setInterval(async () => {
      try {
        const res = await getPaymentOrder(activeOrder.out_trade_no);
        setActiveOrder(res.order);
        if (res.order.status === 'paid') {
          onNotify(`充值 ¥${res.order.amount_cny} 已成功到账`, 'success');
          await loadData();
          onBalanceChanged?.();
        }
      } catch {
        // silent poll retry
      }
    }, 3000);
    return () => window.clearInterval(timer);
  }, [activeOrder, loadData, onBalanceChanged, onNotify]);

  async function handleCancelActiveOrder() {
    if (!activeOrder || cancellingOrder) return;
    setCancellingOrder(true);
    try {
      const res = await cancelPaymentOrder(activeOrder.out_trade_no);
      setActiveOrder(res.order);
      onNotify('订单已取消', 'info');
      await loadData();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '取消订单失败', 'error');
    } finally {
      setCancellingOrder(false);
    }
  }

  const series = analytics?.series ?? [];
  const payInfo = profile?.payment_info;
  const activeTypes = useMemo(() => {
    if (!payInfo) return [];
    const fromProviders = (payInfo.active_providers ?? []).map((p) => p.provider_type);
    const merged = fromProviders.length > 0 ? fromProviders : payInfo.enabled_provider_types ?? [];
    return Array.from(new Set(merged));
  }, [payInfo]);

  const filteredRecords = useMemo(() => {
    const all = profile?.billing_records ?? [];
    if (recordFilter === 'all') return all;
    if (recordFilter === 'redeem') return all.filter((r) => r.kind === 'redeem');
    if (recordFilter === 'payment') return all.filter((r) => r.kind === 'payment');
    return all.filter((r) => r.kind !== 'redeem' && r.kind !== 'payment');
  }, [profile?.billing_records, recordFilter]);

  return (
    <div className="space-y-6">
      {/* Top KPI Strip */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <div className="surface-card rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>当前可用余额</span>
            <Wallet className="h-4 w-4 text-emerald-500" />
          </div>
          <div className="font-mono-num mt-2.5 text-2xl font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
            {profile ? `¥${Number(profile.balance_cny).toFixed(4)}` : '-'}
          </div>
          <div className="mt-2.5 flex items-center justify-between text-[11px] text-neutral-400">
            <span>
              默认分组：
              <strong className="font-mono-num text-neutral-700 dark:text-neutral-200">
                {profile?.group_slug ?? '-'}
              </strong>
            </span>
            <button
              type="button"
              onClick={() => void loadData()}
              className="inline-flex items-center gap-1 text-emerald-600 hover:underline dark:text-emerald-400"
            >
              <RefreshCw className="h-3 w-3" />
              刷新
            </button>
          </div>
        </div>

        <div className="surface-card rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>账号总并发上限</span>
            <Layers className="h-4 w-4 text-sky-500" />
          </div>
          <div className="font-mono-num mt-2.5 text-2xl font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
            {profile?.concurrency_limit !== undefined ? `${profile.concurrency_limit} 并发` : '-'}
          </div>
          <div className="mt-2.5 text-[11px] text-neutral-400">
            {profile?.rpm_limit && profile.rpm_limit > 0
              ? `默认单密钥限流 ${profile.rpm_limit} RPM`
              : '全账号 API 密钥共享该并发上限'}
          </div>
        </div>

        <div className="surface-card rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>历史累计消费</span>
            <TrendingUp className="h-4 w-4 text-amber-500" />
          </div>
          <div className="font-mono-num mt-2.5 text-2xl font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
            {profile ? formatCnyShort(profile.spent_nano_cny) : '-'}
          </div>
          <div className="mt-2.5 text-[11px] text-neutral-400">
            近期统计周期 {analytics ? formatCnyShort(analytics.summary.total_cost_nano_cny) : '¥0.00'}
          </div>
        </div>

        <div className="surface-card rounded-2xl p-5">
          <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>缓存命中率与调用</span>
            <Activity className="h-4 w-4 text-violet-500" />
          </div>
          <div className="font-mono-num mt-2.5 text-2xl font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
            {analytics ? formatPercent(analytics.summary.avg_cache_hit_rate) : '0.0%'}
          </div>
          <div className="mt-2.5 text-[11px] text-neutral-400">
            累计成功请求 {analytics?.summary.total_requests ?? 0} 次
          </div>
        </div>
      </div>

      {/* Recharge & Redeem Grid */}
      <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
        {/* Card 1: Redeem Code */}
        <div className="surface-card flex flex-col justify-between rounded-2xl p-6">
          <div>
            <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
              <span>卡密兑换充值</span>
              <Gift className="h-4 w-4 text-emerald-500" />
            </div>
            <p className="mt-2 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
              输入管理员发放的一次性充值卡密，验证通过后将实时充入当前账号人民币余额并记录流水。
            </p>
          </div>
          <div className="mt-5 flex items-center gap-2.5">
            <input
              value={redeemCode}
              onChange={(e) => setRedeemCode(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') void handleRedeem();
              }}
              placeholder="RFR-XXXX-XXXX"
              className="input-field font-mono-num h-10 min-w-0 flex-1 px-3.5 text-xs"
            />
            <button
              type="button"
              disabled={redeeming}
              onClick={() => void handleRedeem()}
              className="btn-primary h-10 shrink-0 whitespace-nowrap px-4 text-xs"
            >
              {redeeming ? '兑换中...' : '立即兑换'}
            </button>
          </div>
        </div>

        {/* Card 2: Online Payment Recharge */}
        <div className="surface-card flex flex-col justify-between rounded-2xl p-6">
          <div>
            <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
              <span>在线支付充值</span>
              <CreditCard className="h-4 w-4 text-sky-500" />
            </div>

            {payInfo?.enabled && activeTypes.length > 0 ? (
              <div className="mt-3 space-y-3">
                <div className="flex flex-wrap items-center gap-2">
                  {PRESET_TOPUP_AMOUNTS.map((amt) => (
                    <button
                      key={amt}
                      type="button"
                      onClick={() => setTopupAmount(String(amt))}
                      className={`font-mono-num rounded-xl border px-3 py-1 text-xs font-medium transition ${
                        Number(topupAmount) === amt
                          ? 'border-emerald-500/50 bg-emerald-500/12 text-emerald-600 dark:text-emerald-300'
                          : 'border-neutral-200/80 bg-[#F8F9FA] text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-300'
                      }`}
                    >
                      ¥{amt}
                    </button>
                  ))}
                  <input
                    type="number"
                    min={payInfo.min_amount_cny ?? 1}
                    max={payInfo.max_amount_cny ?? 5000}
                    step="1"
                    value={topupAmount}
                    onChange={(e) => setTopupAmount(e.target.value)}
                    placeholder="自定义金额"
                    className="input-field font-mono-num h-8 w-28 text-xs"
                  />
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2.5 pt-1">
                  <div className="flex flex-wrap gap-1.5">
                    {activeTypes.map((pt) => (
                      <button
                        key={pt}
                        type="button"
                        onClick={() => setSelectedProvider(pt)}
                        className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium transition ${
                          selectedProvider === pt
                            ? 'border-emerald-500/50 bg-emerald-500 text-white'
                            : 'border-neutral-200/80 bg-[#F8F9FA] text-neutral-600 dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-300'
                        }`}
                      >
                        {PROVIDER_LABELS[pt] || pt}
                      </button>
                    ))}
                  </div>
                  <button
                    type="button"
                    disabled={creatingOrder}
                    onClick={() => void handleStartOnlinePay()}
                    className="btn-primary h-9 px-4 text-xs disabled:opacity-50"
                  >
                    {creatingOrder ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}
                    {creatingOrder ? '创建订单...' : '立即充值'}
                  </button>
                </div>

                {payInfo.help_text && (
                  <p className="text-[11px] text-neutral-400">{payInfo.help_text}</p>
                )}
              </div>
            ) : (
              <p className="mt-2 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
                在线支付通道暂未开启或未配置商户实例，请先使用左侧「卡密兑换充值」，或通过右上角联系方式向管理员申请充值。
              </p>
            )}
          </div>
        </div>
      </div>

      {/* Recharge & Redeem Ledger Table */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 px-6 py-4 dark:border-white/8">
          <div className="flex items-center gap-2">
            <Receipt className="h-4 w-4 text-emerald-500" />
            <div>
              <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                充值与兑换记录
              </h3>
              <p className="mt-0.5 text-[11px] text-neutral-400">
                展示卡密核销、在线支付入账、返利转余额与人工调账明细
              </p>
            </div>
          </div>

          <SegmentedControl
            size="sm"
            value={recordFilter}
            onChange={(v) => setRecordFilter(v as RecordFilter)}
            options={[
              { value: 'all', label: '全部记录' },
              { value: 'redeem', label: '卡密充值' },
              { value: 'payment', label: '支付充值' },
              { value: 'adjust', label: '其他入账' },
            ]}
          />
        </div>

        {filteredRecords.length === 0 ? (
          <div className="py-12 text-center text-xs text-neutral-400">
            暂无符合条件的充值或兑换流水记录
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-xs">
              <thead className="border-b border-neutral-200/70 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                <tr>
                  <th className="px-6 py-3 font-medium">类型</th>
                  <th className="px-4 py-3 text-right font-medium">变动金额</th>
                  <th className="px-4 py-3 text-right font-medium">变动后余额</th>
                  <th className="px-4 py-3 font-medium">流水凭证</th>
                  <th className="px-4 py-3 font-medium">备注说明</th>
                  <th className="px-6 py-3 text-right font-medium">时间</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                {filteredRecords.map((rec) => {
                  const meta = billingKindMeta(rec.kind);
                  const positive = rec.delta_nano_cny >= 0;
                  return (
                    <tr
                      key={rec.id}
                      className="transition hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]"
                    >
                      <td className="px-6 py-3">
                        <span
                          className={`inline-flex rounded-md px-2 py-0.5 text-[11px] font-medium ${meta.cls}`}
                        >
                          {meta.label}
                        </span>
                      </td>
                      <td
                        className={`font-mono-num px-4 py-3 text-right font-semibold ${
                          positive
                            ? 'text-emerald-600 dark:text-emerald-400'
                            : 'text-rose-600 dark:text-rose-400'
                        }`}
                      >
                        {positive ? '+' : ''}
                        {formatCnyShort(rec.delta_nano_cny)}
                      </td>
                      <td className="font-mono-num px-4 py-3 text-right text-neutral-700 dark:text-neutral-200">
                        {formatCnyShort(rec.balance_after_nano_cny)}
                      </td>
                      <td className="font-mono-num px-4 py-3 text-[11px] text-neutral-500">
                        {rec.ref_id}
                      </td>
                      <td className="px-4 py-3 text-neutral-600 dark:text-neutral-300">
                        {rec.reason}
                      </td>
                      <td className="font-mono-num px-6 py-3 text-right text-[11px] text-neutral-400">
                        {new Date(rec.created_at).toLocaleString('zh-CN', { hour12: false })}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {/* Personal Usage Chart */}
      <div className="surface-card rounded-2xl p-6">
        <div className="mb-4 flex items-center justify-between">
          <div>
            <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
              个人消费走势图
            </h3>
            <p className="mt-0.5 text-xs text-neutral-400">
              累计 {analytics?.summary.total_requests ?? 0} 次调用 · 累计消费{' '}
              {analytics ? formatCnyShort(analytics.summary.total_cost_nano_cny) : '¥0.00'}
            </p>
          </div>
        </div>

        {series.length === 0 ? (
          <div className="flex h-64 items-center justify-center rounded-xl border border-dashed border-neutral-200 bg-[#F8F9FA] text-xs text-neutral-400 dark:border-white/10 dark:bg-[#141417]">
            暂无个人消费记录，使用 API Key 发起调用后将自动绘制走势图。
          </div>
        ) : (
          <div className="h-64 w-full">
            <ResponsiveContainer width="100%" height="100%">
              <AreaChart data={series} margin={{ top: 8, right: 12, left: -12, bottom: 0 }}>
                <defs>
                  <linearGradient id="balCostFill" x1="0" y1="0" x2="0" y2="1">
                    <stop offset="5%" stopColor="#10B981" stopOpacity={0.28} />
                    <stop offset="95%" stopColor="#10B981" stopOpacity={0} />
                  </linearGradient>
                </defs>
                <CartesianGrid strokeDasharray="3 3" stroke="rgba(113,113,122,0.18)" />
                <XAxis
                  dataKey="label"
                  tick={{ fontSize: 11, fill: '#71717a' }}
                  axisLine={false}
                  tickLine={false}
                />
                <YAxis
                  tick={{ fontSize: 11, fill: '#71717a' }}
                  axisLine={false}
                  tickLine={false}
                  tickFormatter={(v) => `¥${v}`}
                />
                <Tooltip
                  contentStyle={{
                    borderRadius: '12px',
                    border: '1px solid rgba(113,113,122,0.22)',
                    backgroundColor: 'rgba(17,17,20,0.92)',
                    color: '#fafafa',
                    fontSize: '12px',
                  }}
                />
                <Area
                  type="monotone"
                  dataKey="cost_cny"
                  name="支出"
                  stroke="#10B981"
                  strokeWidth={2}
                  fill="url(#balCostFill)"
                />
              </AreaChart>
            </ResponsiveContainer>
          </div>
        )}
      </div>

      {/* Live Payment Checkout Dialog */}
      <Dialog
        open={Boolean(activeOrder)}
        onClose={() => setActiveOrder(null)}
        title={activeOrder?.status === 'paid' ? '充值成功已到账' : '在线支付收银台'}
        description={
          activeOrder ? `${activeOrder.provider_name} · 订单号 ${activeOrder.out_trade_no}` : undefined
        }
        maxWidthClass="max-w-md"
      >
        {activeOrder && (
          <div className="space-y-4">
            <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/10 dark:bg-white/[0.04]">
              <span className="text-xs text-neutral-500 dark:text-neutral-400">应付金额</span>
              <span className="font-mono-num text-xl font-bold text-emerald-600 dark:text-emerald-400">
                ¥{activeOrder.amount_cny}
              </span>
            </div>

            {activeOrder.status === 'paid' ? (
              <div className="flex flex-col items-center gap-2 rounded-2xl border border-emerald-500/30 bg-emerald-500/8 py-6 text-center">
                <CheckCircle2 className="h-10 w-10 text-emerald-500" />
                <div className="text-sm font-semibold text-neutral-900 dark:text-white">
                  支付已完成，余额已实时入账
                </div>
                <p className="text-xs text-neutral-500 dark:text-neutral-400">
                  支付宝/网关交易号：{activeOrder.trade_no || activeOrder.out_trade_no}
                </p>
              </div>
            ) : activeOrder.status === 'pending' ? (
              <div className="space-y-3 rounded-2xl border border-neutral-200/80 p-4 dark:border-white/10">
                <div className="flex items-center justify-between text-xs">
                  <span className="inline-flex items-center gap-1.5 font-medium text-neutral-700 dark:text-neutral-200">
                    <QrCode className="h-4 w-4 text-sky-500" />
                    扫码或前往收银台付款
                  </span>
                  <span className="inline-flex items-center gap-1 text-[11px] text-emerald-600 dark:text-emerald-400">
                    <Loader2 className="h-3 w-3 animate-spin" />
                    自动校验入账中
                  </span>
                </div>
                {activeOrder.qr_code && (
                  <div className="space-y-2 rounded-xl border border-neutral-200/80 bg-white p-3 dark:border-white/10 dark:bg-[#111114]">
                    <div className="text-[11px] text-neutral-400">收银码链接（可复制或在移动端打开）：</div>
                    <div className="font-mono-num break-all text-[11px] text-neutral-800 dark:text-neutral-200">
                      {activeOrder.qr_code}
                    </div>
                    <div className="flex flex-wrap gap-2 pt-1">
                      <button
                        type="button"
                        onClick={() => {
                          void navigator.clipboard.writeText(activeOrder.qr_code || '');
                          onNotify('已复制收银付款码内容', 'success');
                        }}
                        className="btn-secondary h-8 px-3 text-[11px]"
                      >
                        <Copy className="h-3.5 w-3.5" />
                        复制收款链
                      </button>
                      {(activeOrder.pay_url || activeOrder.qr_code)?.startsWith('http') && (
                        <a
                          href={activeOrder.pay_url || activeOrder.qr_code || '#'}
                          target="_blank"
                          rel="noreferrer"
                          className="btn-primary h-8 px-3 text-[11px]"
                        >
                          <ExternalLink className="h-3.5 w-3.5" />
                          打开收银页面
                        </a>
                      )}
                    </div>
                  </div>
                )}
              </div>
            ) : (
              <div className="rounded-xl border border-amber-500/30 bg-amber-500/8 p-4 text-center text-xs text-amber-700 dark:text-amber-300">
                当前订单状态：{activeOrder.status}
              </div>
            )}

            <div className="flex items-center justify-end gap-2 pt-1">
              {activeOrder.status === 'pending' && (
                <button
                  type="button"
                  disabled={cancellingOrder}
                  onClick={() => void handleCancelActiveOrder()}
                  className="btn-secondary h-9 px-3.5 text-xs text-rose-500"
                >
                  {cancellingOrder ? '取消中...' : '取消订单'}
                </button>
              )}
              <button
                type="button"
                onClick={() => setActiveOrder(null)}
                className="btn-secondary h-9 px-4 text-xs"
              >
                关闭窗口
              </button>
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}
