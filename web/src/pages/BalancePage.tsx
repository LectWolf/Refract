import { copyTextToClipboard } from '../lib/clipboard';
import { cnyToNano, nanoToCnyNumber } from '../lib/format';
import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Activity,
  Bell,
  Check,
  CheckCircle2,
  Clock,
  Copy,
  CreditCard,
  ExternalLink,
  Gift,
  Layers,
  Loader2,
  Receipt,
  RefreshCw,
  ShieldCheck,
  TrendingUp,
  Wallet,
  XCircle,
} from 'lucide-react';
import QRCode from 'qrcode';
import {
  Area,
  AreaChart,
  CartesianGrid,
  ResponsiveContainer,
  XAxis,
  YAxis,
} from 'recharts';
import { ChartTooltip } from '../components/ui/ChartTooltip';
import { Dialog } from '../components/ui/Dialog';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import {
  cancelPaymentOrder,
  createPaymentOrder,
  getPaymentOrder,
  getUserAnalytics,
  getUserProfile,
  redeemUserCode,
  updateUserBalanceAlert,
} from '../lib/api';
import { formatCny, formatCnyShort, formatPercent } from '../lib/format';
import type {
  PaymentOrderRecord,
  UserAnalyticsData,
  UserBillingRecord,
  UserProfileData,
} from '../lib/types';
import { FormInput } from '../components/ui/FormField';
import { Switch } from '../components/ui/Switch';

interface Props {
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
  onBalanceChanged?: () => void;
}

type RecordFilter = 'all' | 'redeem' | 'payment' | 'adjust';

const PRESET_TOPUP_AMOUNTS = [10, 20, 50, 100, 200, 500];

const PROVIDER_META: Record<
  string,
  { label: string; sub: string; accentClass: string; badgeBg: string }
> = {
  alipay: {
    label: '支付宝扫码',
    sub: '即时到账',
    accentClass: 'border-[#1677FF]/55 bg-[#1677FF]/[0.07] text-[#1677FF] dark:text-[#60A5FA]',
    badgeBg: 'bg-[#1677FF]',
  },
  wechat: {
    label: '微信支付',
    sub: '扫码付款',
    accentClass: 'border-[#07C160]/55 bg-[#07C160]/[0.07] text-[#07C160] dark:text-[#34D399]',
    badgeBg: 'bg-[#07C160]',
  },
  epay: {
    label: '易支付',
    sub: '聚合收银台',
    accentClass: 'border-indigo-500/55 bg-indigo-500/[0.07] text-indigo-600 dark:text-indigo-400',
    badgeBg: 'bg-indigo-600',
  },
  stripe: {
    label: 'Stripe',
    sub: '国际卡收单',
    accentClass: 'border-[#635BFF]/55 bg-[#635BFF]/[0.07] text-[#635BFF] dark:text-[#A5B4FC]',
    badgeBg: 'bg-[#635BFF]',
  },
  airwallex: {
    label: 'Airwallex',
    sub: '全球收单',
    accentClass: 'border-violet-500/55 bg-violet-500/[0.07] text-violet-600 dark:text-violet-400',
    badgeBg: 'bg-violet-600',
  },
};

function ProviderBrandIcon({ type, size = 20 }: { type: string; size?: number }) {
  if (type === 'alipay') {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 32 32"
        fill="none"
        className="shrink-0"
        aria-hidden="true"
      >
        <rect width="32" height="32" rx="8" fill="#1677FF" />
        <path
          d="M23.7 19.6c-1.75-.64-3.77-1.45-5.38-2.16.86-1.56 1.52-3.36 1.88-5.14h-4.38v-1.7h5.2V9.3h-5.2V6.6h-2.18v2.7H8.6v1.3h5.04v1.7H9.4v1.26h8.26c-.28 1.24-.75 2.46-1.36 3.56-2.06-.7-4.53-1.2-6.18-.5-2.08.88-2.72 3.2-1.75 4.86 1.06 1.82 3.74 2.25 5.95 1.13 1.4-.72 2.6-1.92 3.55-3.34 2.13 1.04 4.92 2.25 7.43 3.1V19.6h-1.6Zm-10.16 1.38c-1.58.78-3.32.43-3.93-.72-.57-1.08.05-2.36 1.4-2.82 1.3-.45 3.13-.04 4.86.62-.65 1.19-1.45 2.22-2.33 2.92Z"
          fill="#FFFFFF"
        />
      </svg>
    );
  }
  if (type === 'wechat') {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 32 32"
        fill="none"
        className="shrink-0"
        aria-hidden="true"
      >
        <rect width="32" height="32" rx="8" fill="#07C160" />
        <path
          d="M16 7.5c-5.25 0-9.5 3.4-9.5 7.6 0 2.38 1.38 4.5 3.54 5.9l-.88 2.63 3.07-1.54c1.18.35 2.45.55 3.77.55 5.25 0 9.5-3.4 9.5-7.6 0-4.2-4.25-7.54-9.5-7.54Zm-4.2 10.67c-.45 0-.84-.22-1.05-.6l-1.5-2.75a.44.44 0 0 1 .63-.57l1.82 1.3c.24.16.54.19.8.06l8.36-3.72a.36.36 0 0 1 .38.57l-8.46 5.45c-.3.18-.63.26-.98.26Z"
          fill="#FFFFFF"
        />
      </svg>
    );
  }
  return (
    <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-md bg-indigo-500/15 text-indigo-600 dark:text-indigo-400">
      <CreditCard className="h-3.5 w-3.5" />
    </span>
  );
}

function billingKindMeta(kind: UserBillingRecord['kind']) {
  switch (kind) {
    case 'compensation':
      return {
        label: '余额补偿',
        cls: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400',
      };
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

function formatCountdown(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${String(m).padStart(2, '0')}:${String(rem).padStart(2, '0')}`;
}

export function BalancePage({ onNotify, onBalanceChanged }: Props) {
  const [profile, setProfile] = useState<UserProfileData | null>(null);
  const [analytics, setAnalytics] = useState<UserAnalyticsData | null>(null);
  const [loadingBalance, setLoadingBalance] = useState(true);
  const [redeemCode, setRedeemCode] = useState('');
  const [redeeming, setRedeeming] = useState(false);
  const [alertEnabled, setAlertEnabled] = useState(true);
  const [alertThreshold, setAlertThreshold] = useState('5');
  const [savingAlert, setSavingAlert] = useState(false);

  const [topupAmount, setTopupAmount] = useState('50');
  const [selectedProvider, setSelectedProvider] = useState('alipay');
  const [creatingOrder, setCreatingOrder] = useState(false);
  const [activeOrder, setActiveOrder] = useState<PaymentOrderRecord | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string>('');
  const [remainingSecs, setRemainingSecs] = useState<number>(0);
  const [cancellingOrder, setCancellingOrder] = useState(false);
  const [recordFilter, setRecordFilter] = useState<RecordFilter>('all');

  const loadData = useCallback(async () => {
    try {
      const [p, a] = await Promise.all([getUserProfile(), getUserAnalytics()]);
      setProfile(p);
      setAnalytics(a);
      const activeList = (p.payment_info?.active_providers ?? []).map((pr) => pr.provider_type);
      const fallbackTypes = p.payment_info?.enabled_provider_types ?? [];
      const merged = activeList.length > 0 ? activeList : fallbackTypes;
      if (merged.length > 0) {
        setSelectedProvider((current) => merged.includes(current) ? current : merged[0]);
      }
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '加载账户余额失败', 'error');
    } finally {
      setLoadingBalance(false);
    }
  }, [onNotify]);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  const balanceAlert = profile?.balance_alert;
  useEffect(() => {
    setAlertEnabled(balanceAlert?.enabled ?? true);
    setAlertThreshold(String(nanoToCnyNumber(balanceAlert?.threshold_nano_cny ?? cnyToNano(5))));
  }, [balanceAlert?.enabled, balanceAlert?.threshold_nano_cny]);

  async function saveBalanceAlert() {
    const amount = alertEnabled ? alertThreshold.trim() : String(nanoToCnyNumber(balanceAlert?.threshold_nano_cny ?? cnyToNano(5)));
    const threshold = Number(amount);
    if (!/^\d+(\.\d{1,2})?$/.test(amount) || threshold < 0.01 || threshold > 100_000) {
      onNotify('请输入 ¥0.01 至 ¥100,000 的提醒金额，最多两位小数', 'error');
      return;
    }
    setSavingAlert(true);
    try {
      const thresholdNanoCny = cnyToNano(threshold);
      await updateUserBalanceAlert(alertEnabled, thresholdNanoCny);
      setProfile((current) => current ? {
        ...current,
        balance_alert: {
          enabled: alertEnabled,
          threshold_nano_cny: thresholdNanoCny,
          available: current.balance_alert?.available ?? false,
        },
      } : current);
      onNotify('余额提醒设置已保存', 'success');
    } catch (error) {
      onNotify(error instanceof Error ? error.message : '保存余额提醒失败', 'error');
    } finally {
      setSavingAlert(false);
    }
  }

  // Render crisp local QR code data URL whenever activeOrder.qr_code updates
  useEffect(() => {
    const code = activeOrder?.qr_code?.trim();
    if (!code || activeOrder?.status !== 'pending') {
      setQrDataUrl('');
      return;
    }
    let cancelled = false;
    QRCode.toDataURL(code, {
      width: 440,
      margin: 1,
      errorCorrectionLevel: 'M',
      color: {
        dark: '#09090B',
        light: '#FFFFFF',
      },
    })
      .then((url) => {
        if (!cancelled) setQrDataUrl(url);
      })
      .catch(() => {
        if (!cancelled) setQrDataUrl('');
      });
    return () => {
      cancelled = true;
    };
  }, [activeOrder?.qr_code, activeOrder?.status]);

  // Countdown timer for active pending order
  useEffect(() => {
    if (!activeOrder || activeOrder.status !== 'pending' || !activeOrder.expires_at) {
      setRemainingSecs(0);
      return;
    }
    const update = () => {
      const diff = Math.floor((new Date(activeOrder.expires_at).getTime() - Date.now()) / 1000);
      setRemainingSecs(Math.max(0, diff));
    };
    update();
    const timer = window.setInterval(update, 1000);
    return () => window.clearInterval(timer);
  }, [activeOrder]);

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
    if (!payInfo || !payInfo.enabled) return [];
    const fromProviders = (payInfo.active_providers ?? []).map((p) => p.provider_type);
    const merged = fromProviders.length > 0 ? fromProviders : payInfo.enabled_provider_types ?? [];
    return Array.from(new Set(merged));
  }, [payInfo]);

  const parsedTopup = Number(topupAmount);
  const topupDisplay =
    Number.isFinite(parsedTopup) && parsedTopup > 0 ? `¥${parsedTopup.toFixed(2)}` : '¥0.00';

  const filteredRecords = useMemo(() => {
    const all = profile?.billing_records ?? [];
    if (recordFilter === 'all') return all;
    if (recordFilter === 'redeem') return all.filter((r) => r.kind === 'redeem');
    if (recordFilter === 'payment') return all.filter((r) => r.kind === 'payment');
    return all.filter((r) => r.kind !== 'redeem' && r.kind !== 'payment');
  }, [profile?.billing_records, recordFilter]);

  if (loadingBalance) return <LoadingSkeleton layout="cards" label="正在加载余额与用量" />;

  return (
    <div className="space-y-6">
      {/* Top KPI Strip */}
      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 lg:grid-cols-4">
        <div className="surface-card min-w-0 rounded-2xl p-3 sm:p-5">
          <div className="flex items-center justify-between gap-1 text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>当前可用余额</span>
            <Wallet className="h-4 w-4 shrink-0 text-emerald-500" />
          </div>
          <div className="font-mono-num mt-2 wrap-anywhere text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50 sm:text-2xl">
            {profile ? `¥${Number(profile.balance_cny).toFixed(4)}` : '-'}
          </div>
          <div className="mt-1.5 flex items-center justify-end text-[11px] text-neutral-400">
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

        <div className="surface-card min-w-0 rounded-2xl p-3 sm:p-5">
          <div className="flex items-center justify-between gap-1 text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>账号总并发上限</span>
            <Layers className="h-4 w-4 shrink-0 text-sky-500" />
          </div>
          <div className="font-mono-num mt-2 wrap-anywhere text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50 sm:text-2xl">
            {profile?.concurrency_limit !== undefined ? `${profile.concurrency_limit} 并发` : '-'}
          </div>
          <div className="mt-1.5 text-[11px] text-neutral-400">
            {profile?.rpm_limit && profile.rpm_limit > 0
              ? `默认单密钥限流 ${profile.rpm_limit} RPM`
              : '全账号 API 密钥共享该并发上限'}
          </div>
        </div>

        <div className="surface-card min-w-0 rounded-2xl p-3 sm:p-5">
          <div className="flex items-center justify-between gap-1 text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>历史累计消费</span>
            <TrendingUp className="h-4 w-4 shrink-0 text-amber-500" />
          </div>
          <div className="font-mono-num mt-2 wrap-anywhere text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50 sm:text-2xl">
            {profile ? formatCnyShort(profile.spent_nano_cny) : '-'}
          </div>
          <div className="mt-1.5 wrap-anywhere text-[11px] text-neutral-400">
            近 7 天 {analytics ? formatCnyShort(analytics.summary.total_cost_nano_cny) : '¥0.00'}
          </div>
        </div>

        <div className="surface-card min-w-0 rounded-2xl p-3 sm:p-5">
          <div className="flex items-center justify-between gap-1 text-xs font-medium text-neutral-500 dark:text-neutral-400">
            <span>缓存命中率与调用</span>
            <Activity className="h-4 w-4 shrink-0 text-violet-500" />
          </div>
          <div className="font-mono-num mt-2 text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50 sm:text-2xl">
            {analytics ? formatPercent(analytics.summary.avg_cache_hit_rate) : '0.0%'}
          </div>
          <div className="mt-1.5 text-[11px] text-neutral-400">
            近 7 天 · {analytics?.summary.total_requests ?? 0} 次成功请求
          </div>
        </div>
      </div>

      {/* Recharge & Redeem Grid */}
      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
        {/* Card 1: Redeem Code */}
        <div className="surface-card flex min-w-0 flex-col justify-between rounded-2xl p-4 sm:p-6 lg:col-span-5">
          <div>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-emerald-500/12 text-emerald-600 dark:text-emerald-400">
                  <Gift className="h-4 w-4" />
                </span>
                卡密兑换充值
              </div>
              {payInfo?.redeem_purchase_url && (
                <a
                  href={payInfo.redeem_purchase_url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="btn-secondary inline-flex h-8 items-center gap-1.5 whitespace-nowrap px-3 text-xs"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  购买卡密
                </a>
              )}
            </div>
            <p className="mt-3 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
              粘贴卡密，兑换金额会充入账户余额。
            </p>
          </div>

          <div className="mt-5 space-y-3">
            <div className="flex items-center gap-2.5">
              <FormInput
                value={redeemCode}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setRedeemCode(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void handleRedeem();
                }}
                placeholder="粘贴完整卡密"
                className="input-field font-mono-num h-10.5 min-w-0 flex-1 px-3.5 text-xs tracking-wide"
              />
              <button
                type="button"
                disabled={redeeming}
                onClick={() => void handleRedeem()}
                className="btn-primary h-10.5 shrink-0 whitespace-nowrap px-4 text-xs"
              >
                {redeeming ? '兑换中...' : '立即兑换'}
              </button>
            </div>
            <div className="flex items-center gap-1.5 text-[11px] text-neutral-400">
              <ShieldCheck className="h-3.5 w-3.5 text-emerald-500" />
              支持回车快捷兑换，卡密一次性核销不可重复使用
            </div>
          </div>
        </div>

        {/* Card 2: Online Payment Recharge */}
        <div className="surface-card flex min-w-0 flex-col justify-between rounded-2xl p-4 sm:p-6 lg:col-span-7">
          <div>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-[#1677FF]/12 text-[#1677FF] dark:text-[#60A5FA]">
                  <CreditCard className="h-4 w-4" />
                </span>
                在线支付充值
              </div>
              {payInfo?.enabled && activeTypes.length > 0 ? (
                <span className="font-mono-num rounded-full bg-neutral-100 px-2.5 py-0.5 text-[11px] text-neutral-500 dark:bg-white/[0.06] dark:text-neutral-400">
                  单笔 ¥{payInfo.min_amount_cny ?? 1} ~ ¥{payInfo.max_amount_cny ?? 5000}
                </span>
              ) : (
                <span className="rounded-full bg-neutral-100 px-2.5 py-0.5 text-[10.5px] font-medium text-neutral-500 dark:bg-white/[0.06] dark:text-neutral-400">
                  通道未启用
                </span>
              )}
            </div>

            {payInfo?.enabled && activeTypes.length > 0 ? (
              <div className="mt-4 space-y-4">
                {/* 6 Preset Amounts */}
                <div>
                  <div className="mb-2 flex items-center justify-between text-[11px] text-neutral-500 dark:text-neutral-400">
                    <span>选择充值金额</span>
                    <span>支持快捷档位或自定义</span>
                  </div>
                  <div className="grid grid-cols-3 gap-2 sm:grid-cols-6">
                    {PRESET_TOPUP_AMOUNTS.map((amt) => {
                      const active = Number(topupAmount) === amt;
                      return (
                        <button
                          key={amt}
                          type="button"
                          onClick={() => setTopupAmount(String(amt))}
                          className={`font-mono-num relative flex h-10 items-center justify-center rounded-xl border text-xs font-semibold transition ${
                            active
                              ? 'border-emerald-500 bg-emerald-500/12 text-emerald-700 shadow-2xs ring-1 ring-emerald-500/30 dark:border-emerald-400/70 dark:bg-emerald-500/18 dark:text-emerald-300 dark:ring-emerald-400/25'
                              : 'border-neutral-200/80 bg-[#F8F9FA] text-neutral-700 hover:border-neutral-300 hover:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-200 dark:hover:border-white/25 dark:hover:bg-white/[0.1] dark:hover:text-white'
                          }`}
                        >
                          ¥{amt}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Payment Provider */}
                <div>
                  <label className="mb-1.5 block text-[11px] text-neutral-500 dark:text-neutral-400">
                    支付方式
                  </label>
                  <div className="flex flex-wrap gap-2">
                    {activeTypes.map((pt) => {
                      const meta = PROVIDER_META[pt] ?? {
                        label: pt,
                        sub: '在线支付',
                        accentClass:
                          'border-emerald-500/55 bg-emerald-500/[0.07] text-emerald-700 dark:text-emerald-300',
                        badgeBg: 'bg-emerald-500',
                      };
                      const active = selectedProvider === pt;
                      return (
                        <button
                          key={pt}
                          type="button"
                          onClick={() => setSelectedProvider(pt)}
                          className={`flex h-10.5 min-w-[132px] flex-1 items-center justify-between gap-2 rounded-xl border px-3 text-left transition sm:flex-none ${
                            active
                              ? meta.accentClass
                              : 'border-neutral-200/80 bg-[#F8F9FA] text-neutral-700 hover:border-neutral-300 hover:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-300 dark:hover:border-white/25 dark:hover:bg-white/[0.08] dark:hover:text-white'
                          }`}
                        >
                          <span className="flex min-w-0 items-center gap-2">
                            <ProviderBrandIcon type={pt} size={20} />
                            <span className="truncate text-xs font-semibold">{meta.label}</span>
                          </span>
                          {active && <Check className="h-3.5 w-3.5 shrink-0" />}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Custom Amount + Submit */}
                <div className="flex items-end gap-2.5">
                  <div className="min-w-0 flex-1">
                    <label className="mb-1.5 block text-[11px] text-neutral-500 dark:text-neutral-400">
                      充值金额 (CNY)
                    </label>
                    <div className="relative">
                      <span className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 font-mono text-xs font-semibold text-neutral-400">
                        ¥
                      </span>
                      <FormInput
                        type="number"
                        min={payInfo.min_amount_cny ?? 1}
                        max={payInfo.max_amount_cny ?? 5000}
                        step="1"
                        value={topupAmount}
                        onChange={(e) => setTopupAmount(e.target.value)}
                        placeholder="输入金额"
                        className="input-field font-mono-num h-10.5 w-full pl-7 text-sm font-semibold"
                      />
                    </div>
                  </div>

                  <button
                    type="button"
                    disabled={creatingOrder}
                    onClick={() => void handleStartOnlinePay()}
                    className="btn-primary font-mono-num h-10.5 shrink-0 justify-center whitespace-nowrap px-2.5 text-xs font-semibold disabled:opacity-50 sm:px-5"
                  >
                    {creatingOrder ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <ProviderBrandIcon type={selectedProvider} size={16} />
                    )}
                    <span>{creatingOrder ? '创建订单…' : '确认支付'}{!creatingOrder && <span className="hidden sm:inline"> {topupDisplay}</span>}</span>
                  </button>
                </div>

                {payInfo.help_text && (
                  <p className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-3 py-2 text-[11px] text-neutral-500 dark:border-white/8 dark:bg-white/[0.03] dark:text-neutral-400">
                    {payInfo.help_text}
                  </p>
                )}
              </div>
            ) : (
              <div className="mt-4 rounded-xl border border-dashed border-neutral-200 bg-[#F8F9FA] p-4 text-xs leading-relaxed text-neutral-500 dark:border-white/10 dark:bg-[#141417] dark:text-neutral-400">
                管理员当前已关闭在线支付或暂未启用支付通道，请使用左侧「卡密兑换充值」，或通过右上角联系方式获取充值支持。
              </div>
            )}
          </div>
        </div>
      </div>

      <section className="surface-card space-y-3 rounded-2xl p-4 sm:p-6">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="flex items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-50">
            <Bell className="h-4 w-4 text-emerald-500" />
            余额邮件提醒
          </h3>
          <Switch size="sm" label="余额邮件提醒" checked={alertEnabled} onChange={setAlertEnabled} disabled={!profile || savingAlert} />
        </div>
        <form className="flex items-end gap-2.5 sm:gap-3" onSubmit={(event) => { event.preventDefault(); void saveBalanceAlert(); }}>
          <label className="min-w-0 flex-1 text-xs text-neutral-600 sm:max-w-48 dark:text-neutral-300">
            低于此金额时提醒（元）
            <FormInput
              className="input-field mt-1.5 h-9 w-full max-w-48 text-xs"
              value={alertThreshold}
              inputMode="decimal"
              onChange={(event) => setAlertThreshold(event.target.value)}
              disabled={!alertEnabled || !profile || savingAlert}
            />
          </label>
          <button type="submit" disabled={!profile || savingAlert} className="btn-secondary h-9 shrink-0 px-3 text-xs">
            {savingAlert ? '保存中…' : '保存提醒'}
          </button>
        </form>
        <p className="text-xs text-neutral-500 dark:text-neutral-400">
          {balanceAlert && !balanceAlert.available
            ? '添加账户邮箱且站点配置邮件服务后，即可接收提醒'
            : '邮件发送到账户邮箱。余额恢复到提醒金额后，下次低于该金额会再次提醒'}
        </p>
      </section>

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
          <div className="md:overflow-x-auto">
            <table className="block w-full text-left text-xs md:table">
              <thead className="hidden border-b border-neutral-200/70 bg-[#F8F9FA] text-[11px] text-neutral-500 md:table-header-group dark:border-white/8 dark:bg-[#141417]">
                <tr>
                  <th className="px-6 py-3 font-medium">类型</th>
                  <th className="px-4 py-3 text-right font-medium">变动金额</th>
                  <th className="px-4 py-3 text-right font-medium">变动后余额</th>
                  <th className="px-4 py-3 font-medium">流水凭证</th>
                  <th className="px-4 py-3 font-medium">备注说明</th>
                  <th className="px-6 py-3 text-right font-medium">时间</th>
                </tr>
              </thead>
              <tbody className="block divide-y divide-neutral-200/60 md:table-row-group dark:divide-white/6">
                {filteredRecords.map((rec) => {
                  const meta = billingKindMeta(rec.kind);
                  const positive = rec.delta_nano_cny >= 0;
                  return (
                    <tr
                      key={rec.id}
                      className="grid grid-cols-2 items-start gap-x-4 gap-y-2 px-4 py-3 transition hover:bg-neutral-50/70 md:table-row dark:hover:bg-white/[0.02]"
                    >
                      <td className="md:px-6 md:py-3">
                        <span
                          className={`inline-flex rounded-md px-2 py-0.5 text-[11px] font-medium ${meta.cls}`}
                        >
                          {meta.label}
                        </span>
                      </td>
                      <td
                        className={`font-mono-num text-right font-semibold md:px-4 md:py-3 ${
                          positive
                            ? 'text-emerald-600 dark:text-emerald-400'
                            : 'text-rose-600 dark:text-rose-400'
                        }`}
                      >
                        {positive ? '+' : ''}
                        {rec.kind === 'compensation' ? formatCny(rec.delta_nano_cny, 6) : formatCnyShort(rec.delta_nano_cny)}
                      </td>
                      <td className="font-mono-num text-neutral-700 md:px-4 md:py-3 md:text-right dark:text-neutral-200">
                        <span className="mr-1 text-[11px] text-neutral-500 md:hidden">变动后余额</span>
                        {formatCnyShort(rec.balance_after_nano_cny)}
                      </td>
                      <td className="font-mono-num col-span-2 row-start-3 min-w-0 wrap-anywhere text-[11px] text-neutral-500 md:px-4 md:py-3">
                        <span className="mr-1 md:hidden">流水凭证</span>
                        {rec.ref_id}
                      </td>
                      <td className="col-span-2 min-w-0 wrap-anywhere text-neutral-600 md:px-4 md:py-3 dark:text-neutral-300">
                        {rec.reason}
                      </td>
                      <td className="font-mono-num col-start-2 row-start-2 text-right text-[11px] text-neutral-500 md:px-6 md:py-3">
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
                <ChartTooltip formatValue={(value) => `¥${value}`} />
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
        description={activeOrder ? `${activeOrder.provider_name}` : undefined}
        maxWidthClass="max-w-md"
      >
        {activeOrder && (
          <div className="space-y-4">
            {/* Summary Strip */}
            <div className="flex items-center justify-between rounded-2xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3.5 dark:border-white/10 dark:bg-white/[0.04]">
              <div className="flex items-center gap-2.5">
                <ProviderBrandIcon type={activeOrder.provider_type} size={28} />
                <div>
                  <div className="text-[11px] text-neutral-500 dark:text-neutral-400">应付金额</div>
                  <div className="font-mono-num text-xl font-bold text-neutral-900 dark:text-white">
                    ¥{activeOrder.amount_cny}
                  </div>
                </div>
              </div>
              {activeOrder.status === 'pending' && (
                <div className="text-right">
                  <div className="inline-flex items-center gap-1 rounded-full bg-sky-500/12 px-2.5 py-0.5 text-[11px] font-medium text-sky-600 dark:text-sky-400">
                    <Clock className="h-3 w-3" />
                    <span className="font-mono-num">{formatCountdown(remainingSecs)}</span>
                  </div>
                  <div className="mt-1 flex items-center justify-end gap-1 text-[10.5px] text-neutral-400">
                    <Loader2 className="h-3 w-3 animate-spin text-emerald-500" />
                    自动校验到账中
                  </div>
                </div>
              )}
            </div>

            {activeOrder.status === 'paid' ? (
              <div className="flex flex-col items-center gap-2 rounded-2xl border border-emerald-500/30 bg-emerald-500/8 py-7 text-center">
                <CheckCircle2 className="h-11 w-11 text-emerald-500" />
                <div className="text-sm font-semibold text-neutral-900 dark:text-white">
                  支付已完成，余额已实时入账
                </div>
                <p className="font-mono-num text-xs text-neutral-500 dark:text-neutral-400">
                  交易流水号：{activeOrder.trade_no || activeOrder.out_trade_no}
                </p>
              </div>
            ) : activeOrder.status === 'pending' ? (
              <div className="space-y-3.5 rounded-2xl border border-neutral-200/80 bg-white p-4 dark:border-white/10 dark:bg-[#131317]">
                {/* Crisp High-Contrast QR Frame */}
                {qrDataUrl ? (
                  <div className="flex flex-col items-center">
                    <div className="rounded-2xl border border-neutral-200/90 bg-white p-3.5 shadow-sm">
                      <img
                        src={qrDataUrl}
                        alt="在线支付二维码"
                        className="h-52 w-52 select-none"
                      />
                    </div>
                    <p className="mt-2.5 text-center text-xs font-medium text-neutral-600 dark:text-neutral-300">
                      请使用{' '}
                      <span className="font-semibold text-[#1677FF] dark:text-[#60A5FA]">
                        {PROVIDER_META[activeOrder.provider_type]?.label || activeOrder.provider_name}
                      </span>{' '}
                      扫一扫完成付款
                    </p>
                  </div>
                ) : (
                  <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-neutral-200 py-8 text-xs text-neutral-500 dark:border-white/10">
                    正在准备收银通道或请点击下方前往收银台付款
                  </div>
                )}

                {/* Order Metadata & Actions */}
                <div className="flex items-center justify-between rounded-xl bg-neutral-50 px-3 py-2 text-[11px] dark:bg-white/[0.04]">
                  <span className="text-neutral-500">商户订单号</span>
                  <button
                    type="button"
                    onClick={async () => {
                      if (!await copyTextToClipboard(activeOrder.out_trade_no, () => onNotify('复制订单号失败', 'error'))) return;
                      onNotify('已复制订单号', 'success');
                    }}
                    className="font-mono-num inline-flex items-center gap-1 font-medium text-neutral-700 hover:text-emerald-600 dark:text-neutral-200 dark:hover:text-emerald-400"
                  >
                    <span>{activeOrder.out_trade_no}</span>
                    <Copy className="h-3 w-3" />
                  </button>
                </div>

                {activeOrder.qr_code && (
                  <div className="flex flex-wrap items-center justify-center gap-2">
                    <button
                      type="button"
                      onClick={async () => {
                        if (!await copyTextToClipboard(activeOrder.qr_code || '', () => onNotify('复制付款链接失败', 'error'))) return;
                        onNotify('已复制收银付款链接', 'success');
                      }}
                      className="btn-secondary h-8.5 px-3 text-[11px]"
                    >
                      <Copy className="h-3.5 w-3.5" />
                      复制付款链接
                    </button>
                    {(activeOrder.pay_url || activeOrder.qr_code)?.startsWith('http') && (
                      <a
                        href={activeOrder.pay_url || activeOrder.qr_code || '#'}
                        target="_blank"
                        rel="noreferrer"
                        className="btn-primary h-8.5 px-3.5 text-[11px]"
                      >
                        <ExternalLink className="h-3.5 w-3.5" />
                        打开收银页面
                      </a>
                    )}
                  </div>
                )}
              </div>
            ) : (
              <div className="flex flex-col items-center gap-2 rounded-2xl border border-amber-500/30 bg-amber-500/8 py-6 text-center text-xs text-amber-700 dark:text-amber-300">
                <XCircle className="h-9 w-9 text-amber-500" />
                <div>
                  当前订单状态：
                  {activeOrder.status === 'cancelled'
                    ? '已取消'
                    : activeOrder.status === 'expired'
                      ? '已超时关闭'
                      : activeOrder.status}
                </div>
              </div>
            )}

            {payInfo?.help_image_data_url && activeOrder.status === 'pending' && (
              <div className="overflow-hidden rounded-xl border border-neutral-200/80 bg-white p-2 dark:border-white/10 dark:bg-black/20">
                <img
                  src={payInfo.help_image_data_url}
                  alt="支付指引"
                  className="max-h-36 w-full rounded-lg object-contain"
                />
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
