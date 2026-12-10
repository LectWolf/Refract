import { Activity, AlertTriangle, Coins, Cpu, ShieldCheck, TrendingUp, Wallet } from 'lucide-react';
import { useEffect, useState } from 'react';
import {
  Area,
  AreaChart,
  CartesianGrid,
  ResponsiveContainer,
  XAxis,
  YAxis,
} from 'recharts';
import { ChartTooltip } from '../components/ui/ChartTooltip';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { getOverview } from '../lib/api';
import { formatCompactTokens, formatPercent } from '../lib/format';
import type { OverviewData } from '../lib/types';

interface Props {
  overview: OverviewData | null;
  onNavigate: (to: string) => void;
  onOpenModelLogs?: (model: string) => void;
}

type OverviewRange = '24h' | '7d' | '30d';

export function OverviewPage({ overview: initialOverview, onNavigate, onOpenModelLogs }: Props) {
  const [range, setRange] = useState<OverviewRange>('24h');
  const [result, setResult] = useState<{ range: OverviewRange; data?: OverviewData; error?: string }>();
  useEffect(() => {
    if (range === '24h') return;
    const controller = new AbortController();
    void getOverview(range, controller.signal).then((data) => {
      if (!controller.signal.aborted) setResult({ range, data });
    }, (error) => {
      if (!controller.signal.aborted) setResult({ range, error: error.message || '加载统计失败' });
    });
    return () => controller.abort();
  }, [range, initialOverview]);
  const overview = range === '24h' ? initialOverview : result?.range === range ? result.data : undefined;
  const loading = range !== '24h' && result?.range !== range;
  const error = range === result?.range ? result.error : undefined;
  const rawSeries = overview?.series ?? [];
  const series = rawSeries.map((pt) => {
    const rev = pt.revenue_cny ?? pt.cost_cny ?? 0;
    const cost = pt.upstream_cost_cny ?? 0;
    const profit = pt.profit_cny ?? rev - cost;
    return {
      ...pt,
      revenue_cny: Number(rev),
      upstream_cost_cny: Number(cost),
      profit_cny: Number(profit),
    };
  });

  const revenueNano = overview?.total_revenue_nano_cny ?? overview?.total_cost_nano_cny ?? 0;
  const revenueStr = overview?.total_revenue_cny ?? overview?.total_cost_cny ?? '0';
  const upstreamNano = overview?.total_upstream_cost_nano_cny ?? 0;
  const upstreamStr = overview?.total_upstream_cost_cny ?? '0';
  const profitNano = overview?.total_profit_nano_cny ?? revenueNano - upstreamNano;
  const profitStr = overview?.total_profit_cny ?? (profitNano / 1_000_000_000).toFixed(4);
  const marginPct =
    overview?.profit_margin_pct ??
    (revenueNano > 0 ? Math.round((profitNano / revenueNano) * 1000) / 10 : 0);

  const topModels = overview?.by_model ?? [];

  return (
    <div className="space-y-6">
      <div className="flex justify-end">
        <SegmentedControl size="sm" value={range} onChange={(value) => setRange(value as OverviewRange)} options={[
          { value: '24h', label: '近 24 小时' }, { value: '7d', label: '近 7 天' }, { value: '30d', label: '近 30 天' },
        ]} />
      </div>
      {/* KPI Cards: Revenue / Upstream Cost / Net Profit / Pool & Latency */}
      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 xl:grid-cols-4">
        <KpiCard
          title="总营收"
          value={overview ? `¥${Number(revenueStr || 0).toFixed(4)}` : '—'}
          sub={`请求 ${overview?.total_requests ?? 0} 次 · Tokens ${formatCompactTokens(overview?.total_tokens)}`}
          icon={<Wallet className="h-4 w-4 text-indigo-500" />}
        />
        <KpiCard
          title="上游成本"
          value={overview ? `¥${Number(upstreamStr || 0).toFixed(4)}` : '—'}
          sub={`含按量费用与包月成本 · 缓存命中 ${overview ? formatPercent(overview.avg_cache_hit_rate) : '—'}`}
          icon={<Coins className="h-4 w-4 text-amber-500" />}
        />
        <KpiCard
          title="毛利"
          value={overview ? `¥${Number(profitStr || 0).toFixed(4)}` : '—'}
          sub={`异常请求 ${overview?.error_count ?? 0} 次`}
          badge={
            <span
              className={`font-mono-num rounded-full px-2 py-0.5 text-[11px] font-semibold ${
                marginPct >= 0
                  ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                  : 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
              }`}
            >
              毛利率 {marginPct.toFixed(1)}%
            </span>
          }
          icon={<TrendingUp className="h-4 w-4 text-emerald-500" />}
        />
        <KpiCard
          title="主力号池 / 平均首字"
          value={`${overview?.healthy_primary_count ?? 0} 主 / ${overview?.backup_count ?? 0} 备`}
          sub={`首字 ${overview?.avg_ttft_ms != null ? `${overview.avg_ttft_ms} ms` : '-'} · ${overview?.group_count ?? 0} 分组 · ${overview?.account_count ?? 0} 上游`}
          icon={<ShieldCheck className="h-4 w-4 text-cyan-500" />}
        />
      </div>

      {/* Failback Notice */}
      {overview && overview.probing_failback_accounts.length > 0 && (
        <div className="surface-card rounded-2xl border-amber-500/30 bg-amber-500/6 p-4">
          <div className="flex items-center gap-2 text-xs font-semibold text-amber-700 dark:text-amber-300">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            主账户异常已切备用，正在执行 5m → 10m 探测回切
          </div>
          <div className="mt-2.5 flex flex-wrap gap-2">
            {overview.probing_failback_accounts.map((item) => (
              <div
                key={item.id}
                className="rounded-lg border border-amber-500/20 bg-white/80 px-3 py-1.5 text-xs text-neutral-800 dark:bg-[#18181B] dark:text-amber-200"
              >
                <span className="font-semibold">{item.name}</span> · 第 {item.attempt} 次探活 ·{' '}
                {item.reason}
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Charts Row: Revenue/Cost/Profit Trend + Model Profit Ranking */}
      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
        <div className="surface-card rounded-2xl p-6 lg:col-span-8">
          <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
            <div>
              <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                营收、上游成本与毛利趋势
              </h3>
              <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
                {range === '24h' ? '按小时' : '按天'}统计 · 北京时间
              </p>
            </div>
            <div className="flex items-center gap-4 text-[11px]">
              <span className="flex items-center gap-1.5 text-neutral-600 dark:text-neutral-300">
                <span className="h-2 w-2 rounded-full bg-indigo-500" />
                总营收
              </span>
              <span className="flex items-center gap-1.5 text-neutral-600 dark:text-neutral-300">
                <span className="h-2 w-2 rounded-full bg-amber-500" />
                上游成本
              </span>
              <span className="flex items-center gap-1.5 text-neutral-600 dark:text-neutral-300">
                <span className="h-2 w-2 rounded-full bg-emerald-500" />
                净毛利
              </span>
              <button
                type="button"
                onClick={() => onNavigate('/console/monitor')}
                className="pill-btn px-3 py-1 text-xs font-medium"
              >
                渠道监控 →
              </button>
            </div>
          </div>

          {loading || error ? (
            <div role={error ? 'alert' : 'status'} className="flex h-72 items-center justify-center text-xs text-neutral-500">
              {error || '正在加载统计'}
            </div>
          ) : series.length === 0 ? (
            <div className="flex h-72 flex-col items-center justify-center rounded-xl border border-dashed border-neutral-200 bg-[#F8F9FA] text-center dark:border-white/10 dark:bg-[#141417]">
              <Cpu className="h-7 w-7 text-neutral-300 dark:text-neutral-600" />
              <div className="mt-2.5 text-xs font-medium text-neutral-600 dark:text-neutral-300">
                暂无成本与毛利走势样本
              </div>
              <p className="mt-1 text-[11px] text-neutral-400">
                在「生图工作台」或外部客户端通过 `/v1` 发起调用后，此处将实时绘制营收、成本与毛利曲线。
              </p>
              <button
                type="button"
                onClick={() => onNavigate('/studio')}
                className="btn-secondary mt-4 px-3.5 py-1.5 text-xs"
              >
                前往生图工作台
              </button>
            </div>
          ) : (
            <div className="h-72 w-full">
              <ResponsiveContainer width="100%" height="100%">
                <AreaChart data={series} margin={{ top: 8, right: 12, left: -8, bottom: 0 }}>
                  <defs>
                    <linearGradient id="revFill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="5%" stopColor="#6366F1" stopOpacity={0.25} />
                      <stop offset="95%" stopColor="#6366F1" stopOpacity={0.0} />
                    </linearGradient>
                    <linearGradient id="upstreamFill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="5%" stopColor="#F59E0B" stopOpacity={0.2} />
                      <stop offset="95%" stopColor="#F59E0B" stopOpacity={0.0} />
                    </linearGradient>
                    <linearGradient id="profitFill" x1="0" y1="0" x2="0" y2="1">
                      <stop offset="5%" stopColor="#10B981" stopOpacity={0.28} />
                      <stop offset="95%" stopColor="#10B981" stopOpacity={0.0} />
                    </linearGradient>
                  </defs>
                  <CartesianGrid strokeDasharray="3 3" stroke="rgba(113,113,122,0.18)" />
                  <XAxis
                    dataKey="label"
                    tickFormatter={(value: string) => range === '24h' ? value.slice(-5) : value}
                    tick={{ fontSize: 11, fill: '#71717a' }}
                    axisLine={false}
                    tickLine={false}
                  />
                  <YAxis
                    tick={{ fontSize: 11, fill: '#71717a' }}
                    axisLine={false}
                    tickLine={false}
                    tickFormatter={(v) => `¥${Number(v).toFixed(2)}`}
                  />
                  <ChartTooltip
                    formatValue={(value) => `¥${Number(value).toFixed(4)}`}
                    detail={(payload) => `${payload[0]?.payload?.requests ?? 0} 次请求`}
                  />
                  <Area
                    type="monotone"
                    dataKey="revenue_cny"
                    name="总营收"
                    stroke="#6366F1"
                    strokeWidth={2}
                    fill="url(#revFill)"
                  />
                  <Area
                    type="monotone"
                    dataKey="upstream_cost_cny"
                    name="上游成本"
                    stroke="#F59E0B"
                    strokeWidth={1.8}
                    fill="url(#upstreamFill)"
                  />
                  <Area
                    type="monotone"
                    dataKey="profit_cny"
                    name="净毛利"
                    stroke="#10B981"
                    strokeWidth={2}
                    fill="url(#profitFill)"
                  />
                </AreaChart>
              </ResponsiveContainer>
            </div>
          )}
        </div>

        {/* Right: Per-Model Profit Breakdown */}
        <div className="surface-card flex min-w-0 flex-col justify-between rounded-2xl p-6 lg:col-span-4">
          <div>
            <div className="flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                  模型请求营收排行
                </h3>
                <p className="mt-0.5 text-[11px] text-neutral-400">各模型的营收与按量成本</p>
              </div>
              <button
                type="button"
                onClick={() => onNavigate('/console/logs')}
                className="text-xs font-medium text-emerald-600 hover:underline dark:text-emerald-400"
              >
                明细 →
              </button>
            </div>

            {topModels.length === 0 ? (
              <div className="mt-6 flex flex-col items-center justify-center rounded-xl border border-dashed border-neutral-200 py-10 text-center dark:border-white/10">
                <Activity className="h-6 w-6 text-neutral-300 dark:text-neutral-600" />
                <div className="mt-2 text-xs text-neutral-500 dark:text-neutral-400">
                  暂无模型营收与利润记录
                </div>
              </div>
            ) : (
              <div
                key={range}
                role="region"
                aria-label="模型请求营收排行"
                tabIndex={0}
                className="mt-4 max-h-96 space-y-2.5 overflow-y-auto overscroll-y-contain pr-1"
              >
                {topModels.map((m) => {
                  const rev = m.revenue_cny ?? m.cost_cny ?? 0;
                  const cost = m.upstream_cost_cny ?? 0;
                  const profit = m.profit_cny ?? rev - cost;
                  const margin =
                    m.margin_pct ?? (rev > 0 ? Math.round((profit / rev) * 1000) / 10 : 0);
                  return (
                    <button
                      key={m.model}
                      type="button"
                      onClick={() => (onOpenModelLogs ? onOpenModelLogs(m.model) : onNavigate('/console/logs'))}
                      className="w-full rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-3 text-left transition hover:border-emerald-500/40 hover:bg-white dark:border-white/8 dark:bg-white/[0.03] dark:hover:bg-white/[0.06]"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-mono-num truncate text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                          {m.model}
                        </span>
                        <span
                          className={`font-mono-num shrink-0 rounded-full px-2 py-0.5 text-[10px] font-semibold ${
                            margin >= 0
                              ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                              : 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                          }`}
                        >
                          {margin.toFixed(1)}%
                        </span>
                      </div>
                      <div className="font-mono-num mt-1.5 flex flex-wrap items-center justify-between gap-x-2 text-[11px] text-neutral-500 dark:text-neutral-400">
                        <span>{m.requests} 次</span>
                        <span>
                          收 ¥{rev.toFixed(4)} · 本 ¥{cost.toFixed(4)} · 利{' '}
                          <span
                            className={
                              profit >= 0
                                ? 'font-semibold text-emerald-600 dark:text-emerald-400'
                                : 'font-semibold text-rose-500'
                            }
                          >
                            ¥{profit.toFixed(4)}
                          </span>
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="mt-5 flex items-center justify-between border-t border-neutral-200/70 pt-3.5 text-[11px] text-neutral-500 dark:border-white/8 dark:text-neutral-400">
            <span>注册用户 {overview?.tenant_count ?? 0} 位</span>
            <button
              type="button"
              onClick={() => onNavigate('/console/groups')}
              className="font-medium text-neutral-700 hover:text-emerald-600 dark:text-neutral-300 dark:hover:text-emerald-400"
            >
              调整分组利润防线 →
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

function KpiCard({
  title,
  value,
  sub,
  badge,
  icon,
}: {
  title: string;
  value: string;
  sub: string;
  badge?: React.ReactNode;
  icon: React.ReactNode;
}) {
  return (
    <div className="surface-card rounded-2xl p-3.5 transition hover:-translate-y-0.5 sm:p-5">
      <div className="flex items-center justify-between text-xs font-medium text-neutral-500 dark:text-neutral-400">
        <span>{title}</span>
        <div className="rounded-lg bg-neutral-100 p-1.5 dark:bg-white/6">{icon}</div>
      </div>
      <div className="mt-2 flex flex-wrap items-baseline justify-between gap-1.5 sm:mt-2.5 sm:gap-2">
        <div className="font-mono-num text-lg font-bold tracking-tight text-neutral-900 sm:text-2xl dark:text-neutral-50">
          {value}
        </div>
        {badge}
      </div>
      <div className="font-mono-num mt-1 truncate text-[11px] text-neutral-500 dark:text-neutral-400">
        {sub}
      </div>
    </div>
  );
}
