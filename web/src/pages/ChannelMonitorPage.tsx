import { useCallback, useEffect, useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  Activity,
  AlertCircle,
  CheckCircle2,
  Clock,
  Layers,
  Radar,
  RefreshCw,
  Zap,
} from 'lucide-react';
import { PlatformIcon, getPlatformSpec } from '../components/PlatformIcon';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import {
  checkChannelMonitorAll,
  checkChannelMonitorOne,
  getGroupStatusMonitor,
  listChannelMonitor,
  normalizeErrorMessage,
} from '../lib/api';
import { formatDuration, formatPercent } from '../lib/format';
import type { ChannelMonitorItem, GroupStatusBucket, GroupStatusItem } from '../lib/types';

interface Props {
  isAdmin?: boolean;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

type RangeKey = '90m' | '24h' | '7d' | '30d';

const RANGE_OPTIONS: { value: RangeKey; label: string }[] = [
  { value: '90m', label: '90分钟' },
  { value: '24h', label: '24小时' },
  { value: '7d', label: '7天' },
  { value: '30d', label: '30天' },
];

interface HoveredBucketState {
  groupName: string;
  bucket: GroupStatusBucket;
  rect: DOMRect;
}

function formatLocalRangeText(startIso: string, endIso: string, range: RangeKey): string {
  const s = new Date(startIso);
  const e = new Date(endIso);
  if (Number.isNaN(s.getTime()) || Number.isNaN(e.getTime())) {
    return `${startIso.slice(11, 16)} – ${endIso.slice(11, 16)}`;
  }
  const fmtHm = (d: Date) =>
    d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
  const fmtMdHm = (d: Date) =>
    `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ${fmtHm(d)}`;
  if (range === '7d' || range === '30d') {
    return `${fmtMdHm(s)} – ${fmtMdHm(e)}`;
  }
  return `${fmtHm(s)} – ${fmtHm(e)}`;
}

export function ChannelMonitorPage({ isAdmin = false, onNotify }: Props) {
  const [viewTab, setViewTab] = useState<'groups' | 'nodes'>('groups');
  const [range, setRange] = useState<RangeKey>('90m');
  const [groupItems, setGroupItems] = useState<GroupStatusItem[]>([]);
  const [nodeItems, setNodeItems] = useState<ChannelMonitorItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [checkingAll, setCheckingAll] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [hoveredBucket, setHoveredBucket] = useState<HoveredBucketState | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const [groupRes, nodeRes] = await Promise.all([
        getGroupStatusMonitor(range),
        isAdmin && viewTab === 'nodes' ? listChannelMonitor() : Promise.resolve<ChannelMonitorItem[]>([]),
      ]);
      setGroupItems(groupRes.items);
      if (isAdmin && viewTab === 'nodes') {
        setNodeItems(nodeRes);
      }
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setLoading(false);
    }
  }, [isAdmin, onNotify, range, viewTab]);

  useEffect(() => {
    void load();
  }, [load]);

  const platformSections = useMemo(() => {
    const ordered = [...groupItems].sort(
      (a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name),
    );
    const map = new Map<string, { label: string; platformId: string; items: GroupStatusItem[] }>();
    for (const grp of ordered) {
      const spec = getPlatformSpec(grp.category);
      const existing = map.get(spec.id);
      if (existing) {
        existing.items.push(grp);
      } else {
        map.set(spec.id, { label: spec.label, platformId: spec.id, items: [grp] });
      }
    }
    return Array.from(map.values());
  }, [groupItems]);

  const summary = useMemo(() => {
    const groupCount = groupItems.length;
    const totalChannels = groupItems.reduce((s, g) => s + g.account_count, 0);
    const healthyChannels = groupItems.reduce((s, g) => s + g.healthy_account_count, 0);
    const onlineGroups = groupItems.filter((g) => g.healthy_account_count > 0).length;
    const totalReq = groupItems.reduce((s, g) => s + g.total_requests, 0);
    const okReq = groupItems.reduce((s, g) => s + g.success_count, 0);
    const overallAvailability = totalReq > 0 ? (okReq / totalReq) * 100 : null;
    const serviceHealthLabel =
      totalChannels === 0
        ? '待接入'
        : healthyChannels === 0
          ? '暂无可用'
          : healthyChannels < totalChannels
            ? '部分降级'
            : '全部在线';
    const serviceHealthy = totalChannels > 0 && healthyChannels > 0;
    let ttftWeighted = 0;
    let ttftWeight = 0;
    for (const g of groupItems) {
      if (g.total_requests > 0 && g.avg_ttft_ms !== null && g.avg_ttft_ms !== undefined) {
        ttftWeighted += g.avg_ttft_ms * g.total_requests;
        ttftWeight += g.total_requests;
      }
    }
    const avgTtftMs = ttftWeight > 0 ? Math.round(ttftWeighted / ttftWeight) : null;
    return {
      groupCount,
      onlineGroups,
      overallAvailability,
      avgTtftMs,
      serviceHealthLabel,
      serviceHealthy,
    };
  }, [groupItems]);

  async function handleCheckOne(id: string, name: string) {
    setBusyId(id);
    try {
      const res = await checkChannelMonitorOne(id);
      if (res.ok) {
        onNotify(`渠道「${name}」探测正常 · 延迟 ${formatDuration(res.latency_ms)}`, 'success');
      } else {
        onNotify(`渠道「${name}」探测异常：${res.error || '连接失败'}`, 'error');
      }
      await load();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBusyId(null);
    }
  }

  async function handleCheckAll() {
    setCheckingAll(true);
    try {
      const res = await checkChannelMonitorAll();
      const okCount = res.results.filter((r) => r.ok).length;
      onNotify(
        `批量探测完成：${okCount}/${res.results.length} 个渠道响应正常`,
        okCount === res.results.length ? 'success' : 'info',
      );
      await load();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setCheckingAll(false);
    }
  }

  const formatRateBadge = (bps: number) => `${Number((bps / 10000).toFixed(2))}x`;

  return (
    <div className="space-y-6">
      {/* Header + Controls */}
      <div className="surface-card flex flex-wrap items-center justify-between gap-4 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            渠道状态
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            按平台与分组实时查看可用状态、缓存命中率、请求成功率、首 Token 延迟及近 18 个时段趋势
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          {viewTab === 'groups' && (
            <SegmentedControl
              layoutId="monitor-range-tabs"
              size="sm"
              value={range}
              onChange={(v) => setRange(v as RangeKey)}
              options={RANGE_OPTIONS}
            />
          )}

          {isAdmin && (
            <SegmentedControl
              layoutId="monitor-view-tabs"
              size="sm"
              value={viewTab}
              onChange={(v) => setViewTab(v as 'groups' | 'nodes')}
              options={[
                { value: 'groups', label: '分组状态' },
                { value: 'nodes', label: '节点探测' },
              ]}
            />
          )}

          {isAdmin && viewTab === 'nodes' && (
            <button
              type="button"
              disabled={checkingAll}
              onClick={handleCheckAll}
              className="btn-primary inline-flex h-9 items-center px-3.5 text-xs leading-none"
            >
              <Radar className={`h-3.5 w-3.5 ${checkingAll ? 'animate-spin' : ''}`} />
              <span>{checkingAll ? '批量探测中...' : '全部探测'}</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => void load()}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {/* Compact Metrics Strip (no exact request counts or 1/1 leak) */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <div className="surface-card flex items-center justify-between rounded-2xl px-4 py-3.5">
          <span className="text-xs text-neutral-500 dark:text-neutral-400">可用服务分组</span>
          <span className="font-mono-num text-sm font-bold text-neutral-900 dark:text-white">
            {summary.onlineGroups} 组
          </span>
        </div>
        <div className="surface-card flex items-center justify-between rounded-2xl px-4 py-3.5">
          <span className="text-xs text-neutral-500 dark:text-neutral-400">服务状态</span>
          <span
            className={`inline-flex items-center gap-1.5 text-sm font-bold ${
              summary.serviceHealthy
                ? 'text-emerald-600 dark:text-emerald-400'
                : 'text-amber-500'
            }`}
          >
            <span className={summary.serviceHealthy ? 'status-dot-green' : 'status-dot-amber'} />
            {summary.serviceHealthLabel}
          </span>
        </div>
        <div className="surface-card flex items-center justify-between rounded-2xl px-4 py-3.5">
          <span className="text-xs text-neutral-500 dark:text-neutral-400">
            {RANGE_OPTIONS.find((r) => r.value === range)?.label}可用率
          </span>
          <span className="font-mono-num text-sm font-bold text-neutral-900 dark:text-white">
            {summary.overallAvailability !== null ? `${summary.overallAvailability.toFixed(1)}%` : '—'}
          </span>
        </div>
        <div className="surface-card flex items-center justify-between rounded-2xl px-4 py-3.5">
          <span className="text-xs text-neutral-500 dark:text-neutral-400">
            {RANGE_OPTIONS.find((r) => r.value === range)?.label}平均首字
          </span>
          <span className="font-mono-num text-sm font-bold text-neutral-900 dark:text-white">
            {summary.avgTtftMs !== null ? formatDuration(summary.avgTtftMs) : '—'}
          </span>
        </div>
      </div>

      {viewTab === 'groups' ? (
        platformSections.length === 0 ? (
          <div className="surface-card rounded-2xl py-16 text-center text-xs text-neutral-400">
            {loading ? '正在加载渠道状态数据...' : '当前暂无可见的路由分组。'}
          </div>
        ) : (
          <div className="space-y-6">
            {platformSections.map((sec) => (
              <section key={sec.platformId} className="space-y-3">
                <div className="flex items-center gap-2 px-1">
                  <PlatformIcon platform={sec.platformId} size={16} />
                  <h3 className="text-sm font-bold text-neutral-900 dark:text-white">
                    {sec.label}
                  </h3>
                  <span className="inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-neutral-200/80 px-1.5 font-mono text-[11px] font-semibold text-neutral-600 dark:bg-white/10 dark:text-neutral-300">
                    {sec.items.length}
                  </span>
                </div>

                <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
                  {sec.items.map((grp) => {
                    const spec = getPlatformSpec(grp.category);
                    const hasRequests = grp.total_requests > 0;
                    const successColor =
                      grp.success_rate === null
                        ? 'text-neutral-400'
                        : grp.success_rate >= 95
                          ? 'text-emerald-500'
                          : grp.success_rate >= 80
                            ? 'text-amber-500'
                            : 'text-rose-500';
                    const cacheDisplay =
                      grp.cache_hit_rate !== null && grp.cache_hit_rate !== undefined
                        ? formatPercent(
                            grp.cache_hit_rate <= 1 ? grp.cache_hit_rate : grp.cache_hit_rate / 100,
                          )
                        : '—';
                    const successDisplay =
                      grp.success_rate !== null && grp.success_rate !== undefined
                        ? `${grp.success_rate.toFixed(1)}%`
                        : '—';
                    const ttftDisplay =
                      grp.avg_ttft_ms !== null && grp.avg_ttft_ms !== undefined
                        ? grp.avg_ttft_ms >= 1000
                          ? `${(grp.avg_ttft_ms / 1000).toFixed(1)}s`
                          : `${grp.avg_ttft_ms}ms`
                        : '—';

                    const onlineStatus =
                      grp.healthy_account_count > 0
                        ? { text: '在线', cls: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300', dot: 'status-dot-green' }
                        : grp.account_count > 0
                          ? { text: '离线', cls: 'bg-rose-500/12 text-rose-500', dot: 'status-dot-rose' }
                          : { text: '待接入', cls: 'bg-neutral-100 text-neutral-500 dark:bg-white/8 dark:text-neutral-300', dot: 'status-dot-zinc' };

                    return (
                      <div
                        key={grp.id}
                        className="surface-card flex flex-col justify-between rounded-2xl p-4 sm:p-5"
                      >
                        <div>
                          {/* Top row: Platform Icon + Group Name + Clean Online Status */}
                          <div className="flex items-start justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-3">
                              <PlatformIcon platform={grp.category} withBadge />
                              <div className="min-w-0">
                                <div className="truncate text-sm font-bold text-neutral-900 dark:text-neutral-50">
                                  {grp.name}
                                </div>
                                <div className="mt-1 flex flex-wrap items-center gap-1.5">
                                  <span
                                    className={`rounded-md px-1.5 py-0.5 text-[10px] font-semibold ${spec.badgeCls}`}
                                  >
                                    {spec.label}
                                  </span>
                                  <span className="font-mono-num inline-flex items-center gap-1 rounded-md bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                                    <span>倍率</span>
                                    <span className="font-semibold text-neutral-800 dark:text-neutral-100">
                                      {formatRateBadge(grp.effective_multiplier_bps)}
                                    </span>
                                  </span>
                                </div>
                              </div>
                            </div>

                            <span
                              className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-2.5 py-1 text-[10px] font-medium ${onlineStatus.cls}`}
                            >
                              <span className={onlineStatus.dot} />
                              {onlineStatus.text}
                            </span>
                          </div>

                          {/* Metric Tiles: 缓存率 / 成功率 / 首 TOKEN */}
                          <div className="mt-4 grid grid-cols-3 gap-2">
                            <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-2.5 py-2.5 text-center sm:text-left dark:border-white/[0.08] dark:bg-white/[0.03]">
                              <div className="whitespace-nowrap text-[10px] text-neutral-500 dark:text-neutral-400">
                                缓存率
                              </div>
                              <div className="font-mono-num mt-1 whitespace-nowrap text-base font-bold tabular-nums text-neutral-900 dark:text-white">
                                {cacheDisplay}
                              </div>
                            </div>
                            <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-2.5 py-2.5 text-center sm:text-left dark:border-white/[0.08] dark:bg-white/[0.03]">
                              <div className="whitespace-nowrap text-[10px] text-neutral-500 dark:text-neutral-400">
                                成功率
                              </div>
                              <div className={`font-mono-num mt-1 whitespace-nowrap text-base font-bold tabular-nums ${successColor}`}>
                                {successDisplay}
                              </div>
                            </div>
                            <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-2.5 py-2.5 text-center sm:text-left dark:border-white/[0.08] dark:bg-white/[0.03]">
                              <div className="whitespace-nowrap text-[10px] text-neutral-500 dark:text-neutral-400">
                                首 TOKEN
                              </div>
                              <div className="font-mono-num mt-1 whitespace-nowrap text-base font-bold tabular-nums text-neutral-900 dark:text-white">
                                {ttftDisplay}
                              </div>
                            </div>
                          </div>
                        </div>

                        {/* 18-Bucket History Bars with Custom Portal Hover Card */}
                        <div className="mt-4 border-t border-neutral-200/70 pt-3 dark:border-white/8">
                          <div className="mb-2 flex items-center justify-between text-[10px] text-neutral-400">
                            <span>近 18 时段（{RANGE_OPTIONS.find((r) => r.value === range)?.label}均值）</span>
                            <span className="font-mono-num">
                              {hasRequests ? '实时统计' : '待采样'}
                            </span>
                          </div>
                          <div className="flex h-8 items-end gap-1">
                            {grp.buckets.map((b, idx) => {
                              const rate = b.success_rate ?? 0;
                              const barCls =
                                b.total === 0
                                  ? 'h-1.5 bg-neutral-200 dark:bg-white/15'
                                  : rate >= 95
                                    ? 'bg-emerald-500 hover:bg-emerald-400'
                                    : rate >= 80
                                      ? 'bg-amber-500 hover:bg-amber-400'
                                      : 'bg-rose-500 hover:bg-rose-400';
                              const barHeight =
                                b.total === 0
                                  ? undefined
                                  : `${Math.max(30, Math.round(rate * 0.96))}%`;
                              return (
                                <button
                                  key={idx}
                                  type="button"
                                  aria-label={`${grp.name} ${formatLocalRangeText(b.start_at, b.end_at, range)}`}
                                  onMouseEnter={(e) =>
                                    setHoveredBucket({
                                      groupName: grp.name,
                                      bucket: b,
                                      rect: e.currentTarget.getBoundingClientRect(),
                                    })
                                  }
                                  onFocus={(e) =>
                                    setHoveredBucket({
                                      groupName: grp.name,
                                      bucket: b,
                                      rect: e.currentTarget.getBoundingClientRect(),
                                    })
                                  }
                                  onMouseLeave={() => setHoveredBucket(null)}
                                  onBlur={() => setHoveredBucket(null)}
                                  className={`flex-1 rounded-[3px] transition-all focus:outline-none ${barCls}`}
                                  style={barHeight ? { height: barHeight } : undefined}
                                />
                              );
                            })}
                          </div>
                          <div className="mt-1.5 flex items-center justify-between font-mono text-[9px] uppercase tracking-wider text-neutral-400">
                            <span>PAST</span>
                            <span>NOW</span>
                          </div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
        )
      ) : (
        /* Admin Node Probe View */
        <div className="surface-card overflow-hidden rounded-2xl">
          {nodeItems.length === 0 ? (
            <div className="py-16 text-center text-xs text-neutral-400">
              {loading ? '正在加载节点探测数据...' : '当前暂未接入上游渠道节点。'}
            </div>
          ) : (
            <div className="divide-y divide-neutral-200/70 dark:divide-white/8">
              {nodeItems.map((item) => {
                const okHealth = item.enabled && item.health === 'healthy';
                const healthBadge = !item.enabled
                  ? { label: '已禁用', cls: 'bg-neutral-100 text-neutral-500 dark:bg-white/8 dark:text-neutral-400' }
                  : item.health === 'healthy'
                    ? { label: '健康', cls: 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300' }
                    : item.health === 'cooldown'
                      ? { label: '冷却中', cls: 'bg-amber-500/12 text-amber-700 dark:text-amber-300' }
                      : item.health === 'probing_failback'
                        ? { label: '探测恢复', cls: 'bg-sky-500/12 text-sky-700 dark:text-sky-300' }
                        : item.health === 'auth_expired'
                          ? { label: '认证过期', cls: 'bg-rose-500/12 text-rose-600 dark:text-rose-300' }
                          : { label: item.health, cls: 'bg-rose-500/12 text-rose-600 dark:text-rose-300' };
                const checkedAtText = item.last_checked_at
                  ? new Date(item.last_checked_at).toLocaleTimeString('zh-CN', {
                      hour: '2-digit',
                      minute: '2-digit',
                      second: '2-digit',
                      hour12: false,
                    })
                  : null;
                const barColor =
                  item.availability_pct >= 98
                    ? 'bg-emerald-500'
                    : item.availability_pct >= 80
                      ? 'bg-amber-500'
                      : 'bg-rose-500';
                const groupsDisplay =
                  item.group_names && item.group_names.length > 0
                    ? item.group_names
                    : [item.group_name];

                return (
                  <div
                    key={item.id}
                    className="flex flex-wrap items-center justify-between gap-4 px-5 py-4 transition-colors hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]"
                  >
                    <div className="min-w-0 w-full flex-1 space-y-1.5 sm:w-auto sm:min-w-[230px]">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className={okHealth ? 'status-dot-green' : 'status-dot-rose'} />
                        <span className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                          {item.name}
                        </span>
                        <span className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${healthBadge.cls}`}>
                          {healthBadge.label}
                        </span>
                        {groupsDisplay.map((gname) => (
                          <span
                            key={gname}
                            className="inline-flex items-center gap-1 rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] font-medium text-neutral-600 dark:bg-white/8 dark:text-neutral-300"
                          >
                            <Layers className="h-2.5 w-2.5" />
                            {gname}
                          </span>
                        ))}
                        <span
                          className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${
                            item.role === 'primary'
                              ? 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                              : 'bg-neutral-100 text-neutral-500 dark:bg-white/6 dark:text-neutral-400'
                          }`}
                        >
                          {item.role === 'primary' ? '主力' : '备用'}
                        </span>
                      </div>
                      {item.base_url && (
                        <div className="font-mono-num truncate text-[11px] text-neutral-400">
                          {item.base_url}
                        </div>
                      )}
                      {item.last_error && (
                        <div
                          className="flex items-start gap-1 text-[11px] text-rose-500"
                          title={item.last_error}
                        >
                          <AlertCircle className="mt-0.5 h-3 w-3 shrink-0" />
                          <span className="line-clamp-2 break-all">{item.last_error}</span>
                        </div>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-2 text-[11px]">
                      <span className="font-mono-num inline-flex items-center gap-1 rounded-md border border-emerald-500/25 bg-emerald-500/8 px-2.5 py-1 text-emerald-700 dark:text-emerald-300">
                        <Zap className="h-3 w-3" />
                        缓存命中 {formatPercent(item.avg_cache_hit_rate ?? 0)}
                      </span>
                      <span className="font-mono-num inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-2.5 py-1 text-neutral-700 dark:border-white/10 dark:bg-white/5 dark:text-neutral-200">
                        <Clock className="h-3 w-3 text-cyan-500" />
                        首字 {formatDuration(item.avg_ttft_ms)}
                      </span>
                      <span className="font-mono-num inline-flex items-center gap-1 rounded-md border border-neutral-200/80 bg-neutral-50 px-2.5 py-1 text-neutral-700 dark:border-white/10 dark:bg-white/5 dark:text-neutral-200">
                        <Activity className="h-3 w-3 text-emerald-500" />
                        耗时 {formatDuration(item.avg_duration_ms ?? item.last_latency_ms)}
                      </span>
                    </div>

                    <div className="w-44 shrink-0 space-y-1.5">
                      <div className="flex items-center justify-between text-[11px]">
                        <span className="text-neutral-500 dark:text-neutral-400">
                          可用率{checkedAtText ? ` · ${checkedAtText}` : ''}
                        </span>
                        <span className="font-mono-num font-semibold text-neutral-900 dark:text-neutral-100">
                          {item.availability_pct.toFixed(1)}%
                        </span>
                      </div>
                      <div className="h-2 w-full overflow-hidden rounded-full bg-neutral-200/80 dark:bg-white/10">
                        <div
                          className={`h-full rounded-full transition-all ${barColor}`}
                          style={{ width: `${Math.min(100, Math.max(0, item.availability_pct))}%` }}
                        />
                      </div>
                    </div>

                    <div className="flex items-center gap-2 text-[11px]">
                      {item.last_ok === true && (
                        <CheckCircle2 className="h-4 w-4 text-emerald-500" />
                      )}
                      <button
                        type="button"
                        disabled={busyId === item.id}
                        onClick={() => handleCheckOne(item.id, item.name)}
                        className="btn-secondary h-8 px-3 text-xs"
                      >
                        <Radar
                          className={`h-3.5 w-3.5 text-emerald-500 ${
                            busyId === item.id ? 'animate-spin' : ''
                          }`}
                        />
                        {busyId === item.id ? '探测中...' : '探测'}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* Custom Portal Hover Card for 18-Bucket History Bars */}
      {typeof document !== 'undefined' &&
        hoveredBucket &&
        (() => {
          const { groupName, bucket, rect } = hoveredBucket;
          const cardW = 228;
          const cardH = 128;
          const left = Math.max(
            8,
            Math.min(rect.left + rect.width / 2 - cardW / 2, window.innerWidth - cardW - 8),
          );
          const placeAbove = rect.top >= cardH + 14;
          const top = placeAbove ? rect.top - cardH - 10 : Math.min(window.innerHeight - cardH - 8, rect.bottom + 10);
          const availText =
            bucket.total === 0
              ? '暂无请求'
              : `${bucket.success_rate?.toFixed(1) ?? '100.0'}%`;
          const cacheText =
            bucket.cache_hit_rate !== null && bucket.cache_hit_rate !== undefined
              ? formatPercent(
                  bucket.cache_hit_rate <= 1 ? bucket.cache_hit_rate : bucket.cache_hit_rate / 100,
                )
              : '—';
          const ttftText =
            bucket.avg_ttft_ms !== null && bucket.avg_ttft_ms !== undefined
              ? formatDuration(bucket.avg_ttft_ms)
              : '—';
          return createPortal(
            <div
              style={{ position: 'fixed', top, left, width: cardW, zIndex: 130 }}
              className="pointer-events-none rounded-xl border border-neutral-200/90 bg-white/95 p-3 text-xs shadow-2xl shadow-black/15 backdrop-blur-xl dark:border-white/12 dark:bg-[#14161D]/95 dark:shadow-black/70"
            >
              <div className="truncate font-semibold text-neutral-900 dark:text-neutral-50">
                {groupName}
              </div>
              <div className="font-mono-num mt-0.5 border-b border-neutral-200/70 pb-1.5 text-[10px] text-neutral-400 dark:border-white/8">
                时段：{formatLocalRangeText(bucket.start_at, bucket.end_at, range)}
              </div>
              <div className="mt-2 space-y-1 text-[11px]">
                <div className="flex justify-between">
                  <span className="text-neutral-500 dark:text-neutral-400">可用率</span>
                  <span
                    className={`font-mono-num font-semibold ${
                      bucket.total === 0
                        ? 'text-neutral-400'
                        : (bucket.success_rate ?? 0) >= 95
                          ? 'text-emerald-600 dark:text-emerald-400'
                          : 'text-amber-500'
                    }`}
                  >
                    {availText}
                  </span>
                </div>
                <div className="flex justify-between">
                  <span className="text-neutral-500 dark:text-neutral-400">缓存率</span>
                  <span className="font-mono-num text-neutral-800 dark:text-neutral-200">
                    {cacheText}
                  </span>
                </div>
                <div className="flex justify-between">
                  <span className="text-neutral-500 dark:text-neutral-400">首字延迟</span>
                  <span className="font-mono-num text-neutral-800 dark:text-neutral-200">
                    {ttftText}
                  </span>
                </div>
              </div>
            </div>,
            document.body,
          );
        })()}
    </div>
  );
}
