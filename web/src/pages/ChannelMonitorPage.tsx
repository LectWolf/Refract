import { useEffect, useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  AlertCircle,
  Radar,
  RefreshCw,
} from 'lucide-react';
import { PlatformIcon, getPlatformSpec } from '../components/PlatformIcon';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import {
  checkChannelMonitorOne,
  getGroupStatusMonitor,
  listChannelMonitor,
  normalizeErrorMessage,
} from '../lib/api';
import { formatDuration, formatPercent } from '../lib/format';
import type { ChannelMonitorItem, ChannelMonitorScope, GroupStatusBucket, GroupStatusItem } from '../lib/types';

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

function availabilityStyle(rate: number | null | undefined) {
  if (rate == null) return { text: 'text-neutral-400', bar: 'h-1.5 bg-neutral-200 dark:bg-white/15' };
  if (rate <= 10) return { text: 'text-rose-600 dark:text-rose-400', bar: 'bg-rose-500 hover:bg-rose-400' };
  if (rate < 50) return { text: 'text-amber-600 dark:text-amber-400', bar: 'bg-amber-500 hover:bg-amber-400' };
  if (rate < 75) return { text: 'text-emerald-600/80 dark:text-emerald-400/80', bar: 'bg-emerald-500/55 hover:bg-emerald-400/65' };
  if (rate < 95) return { text: 'text-emerald-600 dark:text-emerald-400', bar: 'bg-emerald-500/75 hover:bg-emerald-400/85' };
  return { text: 'text-emerald-700 dark:text-emerald-300', bar: 'bg-emerald-500 hover:bg-emerald-400' };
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

function nodeHealth(node: ChannelMonitorItem) {
  if (!node.enabled) return { text: '已禁用', cls: 'bg-neutral-100 text-neutral-500 dark:bg-white/8', dot: 'status-dot-zinc' };
  if (node.health === 'healthy') return { text: '在线', cls: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300', dot: 'status-dot-green' };
  if (node.health === 'untested') return { text: '待探测', cls: 'bg-neutral-100 text-neutral-500 dark:bg-white/8', dot: 'status-dot-zinc' };
  const statusLabels: Record<string, string> = { cooldown: '冷却中', probing_failback: '恢复中', auth_expired: '认证过期' };
  return { text: statusLabels[node.health] ?? '离线', cls: 'bg-rose-500/12 text-rose-500', dot: 'status-dot-rose' };
}

export function ChannelMonitorPage({ isAdmin = false, onNotify }: Props) {
  const [viewTab, setViewTab] = useState<'groups' | 'nodes'>('groups');
  const showNodes = isAdmin && viewTab === 'nodes';
  const [range, setRange] = useState<RangeKey>('90m');
  const [nodeScope, setNodeScope] = useState<ChannelMonitorScope>('platform');
  const [groupItems, setGroupItems] = useState<GroupStatusItem[]>([]);
  const [loadedRange, setLoadedRange] = useState<RangeKey | null>(null);
  const [nodeItems, setNodeItems] = useState<ChannelMonitorItem[]>([]);
  const [loadedNodes, setLoadedNodes] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshVersion, setRefreshVersion] = useState(0);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [hoveredBucket, setHoveredBucket] = useState<HoveredBucketState | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    async function load() {
      try {
        if (showNodes) {
          const items = await listChannelMonitor(nodeScope, range, controller.signal);
          if (!controller.signal.aborted) {
            setNodeItems(items);
            setLoadedNodes(`${nodeScope}:${range}`);
          }
        } else {
          const result = await getGroupStatusMonitor(range, controller.signal);
          if (!controller.signal.aborted) {
            setGroupItems(result.items);
            setLoadedRange(range);
          }
        }
      } catch (e) {
        if (!controller.signal.aborted) onNotify(normalizeErrorMessage((e as Error).message), 'error');
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    }
    void load();
    return () => controller.abort();
  }, [showNodes, nodeScope, range, refreshVersion, onNotify]);

  function refresh() {
    setRefreshVersion((version) => version + 1);
  }

  const platformSections = useMemo(() => {
    const groups = loadedRange === range ? [...groupItems].sort(
      (a, b) => a.sort_order - b.sort_order || a.name.localeCompare(b.name),
    ) : [];
    const nodes = loadedNodes === `${nodeScope}:${range}` ? nodeItems : [];
    const cards = showNodes
      ? nodes.map((node) => ({
          id: node.id, name: node.name, category: node.platform, node,
          total_requests: node.total_requests ?? 0, cache_hit_rate: node.cache_hit_rate,
          success_rate: node.success_rate, avg_ttft_ms: node.avg_ttft_ms, buckets: node.buckets ?? [],
          historical_reference: node.historical_reference,
          healthy_account_count: 0, account_count: 0, effective_multiplier_bps: 0,
        }))
      : groups.map((group) => ({ ...group, node: undefined }));
    const map = new Map<string, { label: string; platformId: string; items: (typeof cards)[number][] }>();
    for (const card of cards) {
      const spec = getPlatformSpec(card.category);
      const existing = map.get(spec.id);
      if (existing) existing.items.push(card);
      else map.set(spec.id, { label: spec.label, platformId: spec.id, items: [card] });
    }
    return Array.from(map.values());
  }, [groupItems, loadedRange, loadedNodes, nodeItems, nodeScope, range, showNodes]);

  const summary = useMemo(() => {
    const totalChannels = groupItems.reduce((s, g) => s + g.account_count, 0);
    const healthyChannels = groupItems.reduce((s, g) => s + g.healthy_account_count, 0);
    const onlineGroups = groupItems.filter((g) => g.healthy_account_count > 0).length;
    const serviceHealthLabel =
      totalChannels === 0
        ? '待接入'
        : healthyChannels === 0
          ? '暂无可用'
          : healthyChannels < totalChannels
            ? '部分降级'
            : '全部在线';
    const serviceHealthy = totalChannels > 0 && healthyChannels > 0;
    return {
      onlineGroups,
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
      refresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBusyId(null);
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
            {showNodes ? '查看平台和自建节点的探测结果' : '查看平台分组的在线状态、缓存命中率和近 18 个时段的请求趋势'}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <SegmentedControl
              layoutId="monitor-range-tabs"
              size="sm"
              value={range}
              onChange={(v) => { setHoveredBucket(null); setRange(v as RangeKey); }}
              options={RANGE_OPTIONS}
          />

          {isAdmin && (
            <SegmentedControl
              layoutId="monitor-view-tabs"
              size="sm"
              value={viewTab}
              onChange={(v) => {
                setHoveredBucket(null);
                setViewTab(v as 'groups' | 'nodes');
              }}
              options={[
                { value: 'groups', label: '分组状态' },
                { value: 'nodes', label: '节点探测' },
              ]}
            />
          )}

          {showNodes && (
            <SegmentedControl
              layoutId="monitor-node-scope"
              size="sm"
              value={nodeScope}
              onChange={(value) => { setHoveredBucket(null); setNodeScope(value as ChannelMonitorScope); }}
              options={[{ value: 'platform', label: '平台渠道' }, { value: 'self_accounts', label: '用户自建' }]}
            />
          )}

          <button
            type="button"
            onClick={refresh}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {!showNodes && <div className="grid grid-cols-2 gap-3">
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
      </div>}

      {platformSections.length === 0 && loading ? (
          <LoadingSkeleton layout="cards" label={showNodes ? "正在加载节点探测数据" : "正在加载渠道状态"} />
        ) : platformSections.length === 0 ? (
          <div className="surface-card rounded-2xl py-16 text-center text-xs text-neutral-400">
            {showNodes ? nodeScope === "platform" ? "暂无平台渠道节点" : "暂无用户自建节点" : "当前暂无可见的路由分组。"}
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

                <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4">
                  {sec.items.map((grp) => {
                    const spec = getPlatformSpec(grp.category);
                    const hasRequests = grp.total_requests > 0;
                    const reference = grp.historical_reference;
                    const metrics = [
                      { label: '缓存率', current: grp.cache_hit_rate, historical: reference?.cache_hit_rate, format: formatPercent },
                      { label: '成功率', current: grp.success_rate, historical: reference?.success_rate, format: (value: number) => `${value.toFixed(1)}%` },
                      { label: '平均首字', current: grp.avg_ttft_ms, historical: reference?.avg_ttft_ms, format: formatDuration },
                    ];

                    const node = grp.node;
                    const onlineStatus = node ? nodeHealth(node) :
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
                                <div className="text-sm font-bold text-neutral-900 [overflow-wrap:anywhere] md:truncate dark:text-neutral-50">
                                  {grp.name}
                                </div>
                                <div className="mt-1 flex flex-wrap items-center gap-1.5">
                                  <span
                                    className={`rounded-md px-1.5 py-0.5 text-[10px] font-semibold ${spec.badgeCls}`}
                                  >
                                    {spec.label}
                                  </span>
                                  {node ? (
                                    <span className="min-w-0 text-[10px] text-neutral-500 [overflow-wrap:anywhere] dark:text-neutral-400">
                                      {node.owner_username || node.group_name || (node.role === "backup" ? "备用" : "主用")}
                                    </span>
                                  ) : <span className="font-mono-num inline-flex items-center gap-1 rounded-md bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                                    <span>倍率</span>
                                    <span className="font-semibold text-neutral-800 dark:text-neutral-100">
                                      {formatRateBadge(grp.effective_multiplier_bps)}
                                    </span>
                                  </span>}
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

                          <div className="mt-3 grid grid-cols-3 gap-1.5">
                            {metrics.map(({ label, current, historical, format }) => {
                              const value = current ?? historical;
                              const estimated = current == null && historical != null;
                              return (
                                <div key={label} className="min-w-0 rounded-xl border border-neutral-200/70 bg-neutral-50/70 px-2 py-2 dark:border-white/8 dark:bg-white/[0.025]">
                                  <div className="whitespace-nowrap text-[10px] text-neutral-500 dark:text-neutral-400">{label}</div>
                                  <div className={`font-mono-num mt-1 whitespace-nowrap text-xs font-semibold ${label === '成功率' ? availabilityStyle(value).text : 'text-neutral-800 dark:text-neutral-100'}`}>
                                    {estimated && <span aria-label="历史参考值" className="mr-0.5 text-neutral-500 dark:text-neutral-400">≈</span>}
                                    {value == null ? '—' : format(value)}
                                  </div>
                                </div>
                              );
                            })}
                          </div>
                        </div>

                        {/* 18-Bucket History Bars with Custom Portal Hover Card */}
                        <div className="mt-4 border-t border-neutral-200/70 pt-3 dark:border-white/8">
                          <div className="mb-2 flex items-center justify-between text-[10px] text-neutral-400">
                            <span>{RANGE_OPTIONS.find((r) => r.value === range)?.label} · 18 个时段</span>
                            <span className="font-mono-num">
                              {hasRequests ? `${grp.total_requests} 次请求` : '待采样'}
                            </span>
                          </div>
                          <div className="flex h-8 items-end gap-1">
                            {grp.buckets.map((b, idx) => {
                              const rate = b.total > 0 ? b.success_rate : null;
                              const barCls = availabilityStyle(rate).bar;
                              const barHeight = rate == null ? undefined : `${Math.max(30, Math.round(rate * 0.96))}%`;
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
                            <span>较早</span>
                            <span>现在</span>
                          </div>
                          {node && (
                            <div className="mt-3 flex items-start justify-between gap-2 text-[10px]">
                              <span className="min-w-0 text-neutral-500 dark:text-neutral-400">
                                {node.last_error ? <span className="inline-flex max-w-full items-start gap-1 text-rose-500"><AlertCircle className="mt-0.5 h-3 w-3 shrink-0" /><span className="min-w-0 [overflow-wrap:anywhere]">{node.last_error}</span></span>
                                  : node.last_checked_at ? `最近探测 ${formatDuration(node.last_latency_ms)}` : '尚无手动探测'}
                              </span>
                              <button type="button" disabled={busyId !== null || !node.enabled}
                                onClick={() => void handleCheckOne(node.id, node.name)} className="btn-secondary h-7 shrink-0 px-2 text-[10px]">
                                <Radar className={`h-3 w-3 ${busyId === node.id ? 'animate-spin' : ''}`} />
                                {busyId === node.id ? '探测中' : '探测'}
                              </button>
                            </div>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            ))}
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
          const availability = bucket.total > 0 ? bucket.success_rate : null;
          const availText = availability == null ? '暂无请求' : `${availability.toFixed(1)}%`;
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
                    className={`font-mono-num font-semibold ${availabilityStyle(availability).text}`}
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
