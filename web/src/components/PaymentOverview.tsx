import { useMemo, useState } from 'react';
import { CreditCard, RefreshCw, ShoppingBag, TrendingUp, Wallet } from 'lucide-react';
import { Area, CartesianGrid, ComposedChart, Line, ResponsiveContainer, XAxis, YAxis } from 'recharts';
import { formatCnyShort, nanoToCnyNumber } from '../lib/format';
import type { AdminPaymentOrderItem } from '../lib/types';
import { ChartTooltip, ChartTooltipPanel } from './ui/ChartTooltip';
import { LoadingSkeleton } from './ui/LoadingSkeleton';
import { SegmentedControl } from './ui/SegmentedControl';

const timeZone = 'Asia/Shanghai';
const dayLabel = new Intl.DateTimeFormat('sv-SE', { timeZone, year: 'numeric', month: '2-digit', day: '2-digit' });
const statuses: Record<string, string> = {
  pending: '待支付', paid: '已支付', cancelled: '已取消', expired: '已过期',
  refunding: '退款中', refunded: '已退款', refund_failed: '退款失败',
};

export function paymentStatusLabel(status: string) {
  return statuses[status] ?? '未知状态';
}

export function paymentMethodLabel(type: string) {
  if (type === 'alipay' || type === 'epay') return '支付宝';
  if (type === 'wxpay' || type === 'wechat' || type === 'wechat_listener') return '微信支付';
  return type || '其他';
}

interface Tally { name: string; revenue: number; count: number }

function summarize(orders: AdminPaymentOrderItem[], days: number) {
  const now = Date.now();
  const series = Array.from({ length: days }, (_, index) => ({
    day: dayLabel.format(now - (days - 1 - index) * 86_400_000), revenue: 0, count: 0,
  }));
  const byDay = new Map(series.map((day) => [day.day, day]));
  const methods = new Map<string, Tally>();
  const users = new Map<string, Tally>();
  const add = (map: Map<string, Tally>, id: string, name: string, revenue: number) => {
    const item = map.get(id) ?? { name, revenue: 0, count: 0 };
    item.revenue += revenue;
    item.count += 1;
    map.set(id, item);
  };
  for (const { order } of orders) {
    if (!order.paid_at) continue;
    const day = byDay.get(dayLabel.format(new Date(order.paid_at)));
    if (!day) continue;
    const refunded = order.status === 'refunded' ? (order.refund_amount_nano_cny || order.amount_nano_cny) : 0;
    const revenue = Math.max(0, order.amount_nano_cny - refunded);
    day.revenue += revenue;
    day.count += 1;
    const method = paymentMethodLabel(order.provider_type);
    add(methods, method, method, revenue);
    add(users, order.tenant_id, order.email || order.username, revenue);
  }
  const sorted = (map: Map<string, Tally>) => [...map.values()].sort((a, b) => b.revenue - a.revenue || a.name.localeCompare(b.name));
  return {
    series, methods: sorted(methods), users: sorted(users).filter((row) => row.revenue > 0).slice(0, 10),
    revenue: series.reduce((total, day) => total + day.revenue, 0),
    count: series.reduce((total, day) => total + day.count, 0),
    today: series[series.length - 1],
  };
}

export function PaymentOverview({ orders, loading, onRefresh }: { orders: AdminPaymentOrderItem[]; loading: boolean; onRefresh: () => void }) {
  const [days, setDays] = useState('30');
  const { series, methods, users, revenue, count, today } = useMemo(() => summarize(orders, Number(days)), [orders, days]);
  const stats = [
    { label: '今日实收', value: formatCnyShort(today.revenue), icon: Wallet },
    { label: '期间实收', value: formatCnyShort(revenue), icon: CreditCard },
    { label: '今日支付订单', value: today.count, icon: ShoppingBag },
    { label: '平均实收', value: formatCnyShort(count ? revenue / count : 0), icon: TrendingUp },
  ];

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs text-neutral-500">按支付日统计，实收已扣除退款 · 北京时间</span>
        <div className="flex items-center gap-2">
          <SegmentedControl layoutId="payment-range" size="sm" value={days} onChange={setDays}
            options={[{ value: '7', label: '7 天' }, { value: '30', label: '30 天' }, { value: '90', label: '90 天' }]} />
          <button type="button" aria-label="刷新支付概览" className="btn-secondary h-8 px-2" disabled={loading} onClick={onRefresh}>
            <RefreshCw className={`h-4 w-4 ${loading ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </div>
      {loading && orders.length === 0 ? <LoadingSkeleton layout="cards" label="正在加载支付概览" /> : <>
        <div className="grid grid-cols-2 gap-3 xl:grid-cols-4">
          {stats.map(({ label, value, icon: Icon }) => <div key={label} className="surface-card flex items-center gap-3 rounded-2xl p-4">
            <span className="hidden rounded-xl bg-emerald-500/10 p-2 text-emerald-600 dark:text-emerald-400 sm:block"><Icon className="h-4 w-4" /></span>
            <div className="min-w-0"><div className="text-xs text-neutral-500">{label}</div><div className="font-mono-num mt-1 break-all text-lg font-semibold">{value}</div></div>
          </div>)}
        </div>
        <div className="surface-card rounded-2xl p-4 sm:p-5">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold">每日实收</h3>
            <div className="flex gap-3 text-xs text-neutral-500"><span><span className="text-emerald-500">●</span> 实收（CNY）</span><span><span className="text-sky-500">●</span> 支付订单</span></div>
          </div>
          <div className="h-64 sm:h-72">
            <ResponsiveContainer width="100%" height="100%">
              <ComposedChart data={series.map(({ day, revenue, count }) => ({ day, revenue: nanoToCnyNumber(revenue), count }))} margin={{ top: 8, right: 4, left: 1, bottom: 0 }}>
                <CartesianGrid vertical={false} className="stroke-neutral-200 dark:stroke-white/10" strokeDasharray="4 4" />
                <XAxis dataKey="day" axisLine={false} tickLine={false} tickFormatter={(day: string) => day.slice(5)} minTickGap={24} fontSize={10} />
                <YAxis yAxisId="money" width={44} axisLine={false} tickLine={false} fontSize={10} tickFormatter={(value: number) => `¥${value}`} />
                <YAxis yAxisId="orders" orientation="right" width={28} axisLine={false} tickLine={false} fontSize={10} allowDecimals={false} />
                <ChartTooltip content={({ active, label, payload }) => active && payload.length > 0 ? <ChartTooltipPanel title={label} rows={payload.map((entry) => ({ id: entry.graphicalItemId, label: entry.name, color: entry.color, value: entry.dataKey === 'revenue' ? `¥${Number(entry.value).toFixed(2)}` : `${entry.value} 单` }))} /> : null} />
                <Area yAxisId="money" type="monotone" dataKey="revenue" name="实收" stroke="#10b981" fill="#10b981" fillOpacity={0.13} strokeWidth={2} />
                <Line yAxisId="orders" type="monotone" dataKey="count" name="支付订单" stroke="#38bdf8" dot={false} strokeWidth={2} />
              </ComposedChart>
            </ResponsiveContainer>
          </div>
        </div>
        <div className="grid gap-3 lg:grid-cols-2">
          {[{ title: '支付方式分布', rows: methods }, { title: '消费排行', rows: users }].map(({ title, rows }) =>
            <div key={title} className="surface-card rounded-2xl p-4 sm:p-5">
              <h3 className="mb-3 text-sm font-semibold">{title}</h3>
              {rows.length === 0 ? <p className="py-4 text-xs text-neutral-500">该期间暂无记录</p> : <ol className="divide-y divide-neutral-200/70 dark:divide-white/8">
                {rows.map((row, index) => <li key={`${row.name}-${index}`} className="flex items-center gap-3 py-2 text-xs">
                  <span className="grid h-6 w-6 shrink-0 place-items-center rounded-lg bg-emerald-500/10 text-emerald-600 dark:text-emerald-400">{index + 1}</span>
                  <span className="min-w-0 flex-1 break-all">{row.name}</span>
                  <span className="shrink-0 text-neutral-500">{row.count} 单</span><span className="font-mono-num shrink-0">{formatCnyShort(row.revenue)}</span>
                </li>)}
              </ol>}
            </div>,
          )}
        </div>
      </>}
    </section>
  );
}
