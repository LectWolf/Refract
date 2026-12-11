import { useEffect, useMemo, useState } from 'react';
import { deleteSelected, scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import type { ToastAction } from '../components/ui/Toast';
import {
  Activity,
  BarChart3,
  Check,
  Eye,
  EyeOff,
  Filter,
  Globe,
  HardDrive,
  Layers,
  LayoutGrid,
  List,
  Network,
  Plus,
  RefreshCw,
  Rss,
  Search,
  Server,
  Trash2,
} from 'lucide-react';
import {
  Bar,
  BarChart,
  Line,
  LineChart,
  CartesianGrid,
  Cell,
  ResponsiveContainer,
  XAxis,
  YAxis,
} from 'recharts';
import { CountryFlag, countryDisplayName } from '../components/CountryFlag';
import { ChartTooltip } from '../components/ui/ChartTooltip';
import { Checkbox } from '../components/ui/Checkbox';
import { Dialog } from '../components/ui/Dialog';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import { Tooltip } from '../components/ui/Tooltip';
import {
  addClashSubscription,
  addStaticProxy,
  deleteClashSubscription,
  deleteProxyItem,
  normalizeErrorMessage,
  refreshClashSubscription,
  selectProxy,
  testProxyItem,
  toggleProxyItem,
  updateClashSubscriptionFilters,
} from '../lib/api';
import { formatBytes } from '../lib/format';
import type {
  AccountWithHealth,
  ClashSubscriptionRecord,
  ManagedProxyRecord,
  ProxyPoolState,
} from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';

function NodeTrafficTrend({ traffic }: {
  traffic: NonNullable<ProxyPoolState['traffic']>[string];
}) {
  const [readout, setReadout] = useState<HTMLDivElement | null>(null);

  return (
    <div>
      <div className="flex min-h-4 items-center gap-1.5 whitespace-nowrap text-[10px] text-neutral-500 dark:text-neutral-400">
        <span>近 7 天</span>
        <div ref={setReadout} className="font-mono-num min-w-0 flex-1 text-right text-neutral-700 dark:text-neutral-200" />
        <span>累计 {formatBytes(traffic.total_bytes)}</span>
      </div>
      <div className="mt-1 h-10" aria-label="近 7 天节点流量趋势">
        <ResponsiveContainer>
          <LineChart data={traffic.daily} margin={{ top: 3, right: 3, bottom: 3, left: 3 }}>
            {readout && (
              <ChartTooltip
                portal={readout}
                content={({ active, activeIndex }) => {
                  const point = active ? traffic.daily[Number(activeIndex)] : undefined;
                  return point ? <span className="block truncate">{point.date.slice(5)} · {formatBytes(point.bytes)}</span> : null;
                }}
              />
            )}
            <Line dataKey="bytes" type="linear" stroke="var(--color-emerald-500)" strokeWidth={1.5} dot={false} isAnimationActive={false} />
          </LineChart>
        </ResponsiveContainer>
      </div>
    </div>
  );
}

function NodeTelemetry({ node, traffic }: {
  node: ManagedProxyRecord;
  traffic?: NonNullable<ProxyPoolState['traffic']>[string];
}) {
  const country = node.exit_country || node.country;
  return (
    <div className="mt-3 space-y-2.5">
      <div className="grid grid-cols-3 divide-x divide-neutral-200 rounded-lg bg-neutral-100/80 py-2 text-center dark:divide-white/10 dark:bg-white/5">
        {[
          ['延迟', node.latency_ms != null ? `${node.latency_ms} ms` : '—'],
          ['今日', traffic ? formatBytes(traffic.today_bytes) : '—'],
          ['连接数', traffic?.active_connections ?? '—'],
        ].map(([label, value]) => <div key={label}>
          <div className="text-[10px] text-neutral-500 dark:text-neutral-400">{label}</div>
          <div className="font-mono-num mt-0.5 text-xs font-semibold">{value}</div>
        </div>)}
      </div>
      {traffic ? <NodeTrafficTrend traffic={traffic} /> : <div className="text-[10px] text-neutral-400">近 7 天 · 暂无流量采集</div>}
      <div className="flex min-w-0 items-center gap-1.5 text-[10px] text-neutral-500 dark:text-neutral-400">
        <CountryFlag code={country} /><span className="truncate">{node.exit_ip || '出口 IP 待查询'} · {countryDisplayName(country)}</span>
      </div>
      <div className="flex flex-wrap gap-1">
        {['OpenAI', 'Anthropic', 'Gemini', 'Grok'].map((platform) => {
          const ok = node.platform_checks?.[platform];
          const warning = platform === 'Gemini' ? node.gemini_warning : undefined;
          const label = warning === 'rate_limited' ? 'Google 接口返回 429，暂时限流'
            : warning === 'challenge' ? '探测请求遇到 Cloudflare 验证'
              : ok == null ? '待探测' : ok ? '接口可达' : '接口不可达';
          const tone = warning ? 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
            : ok == null ? 'bg-neutral-100 text-neutral-500 dark:bg-white/8'
              : ok ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300' : 'bg-rose-500/12 text-rose-600 dark:text-rose-300';
          return <Tooltip key={platform} content={label}>
            <span className={`rounded px-1.5 py-0.5 text-[10px] ${tone}`}>{platform}</span>
          </Tooltip>;
        })}
      </div>
    </div>
  );
}

interface Props {
  proxiesState: ProxyPoolState;
  accounts: AccountWithHealth[];
  onRefresh: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

const COUNTRY_OPTIONS = [
  { value: 'all', label: '全部地区', icon: <CountryFlag code="OTHER" /> },
  { value: 'HK', label: '香港 (HK)', icon: <CountryFlag code="HK" /> },
  { value: 'JP', label: '日本 (JP)', icon: <CountryFlag code="JP" /> },
  { value: 'SG', label: '新加坡 (SG)', icon: <CountryFlag code="SG" /> },
  { value: 'US', label: '美国 (US)', icon: <CountryFlag code="US" /> },
  { value: 'TW', label: '台湾 (TW)', icon: <CountryFlag code="TW" /> },
  { value: 'KR', label: '韩国 (KR)', icon: <CountryFlag code="KR" /> },
  { value: 'GB', label: '英国 (GB)', icon: <CountryFlag code="GB" /> },
  { value: 'DE', label: '德国 (DE)', icon: <CountryFlag code="DE" /> },
  { value: 'FR', label: '法国 (FR)', icon: <CountryFlag code="FR" /> },
  { value: 'NL', label: '荷兰 (NL)', icon: <CountryFlag code="NL" /> },
  { value: 'AU', label: '澳大利亚 (AU)', icon: <CountryFlag code="AU" /> },
  { value: 'CA', label: '加拿大 (CA)', icon: <CountryFlag code="CA" /> },
  { value: 'OTHER', label: '其他地区', icon: <CountryFlag code="OTHER" /> },
];

const COUNTRY_ADD_OPTIONS = [
  { value: 'AUTO', label: '自动识别地区', icon: <CountryFlag code="OTHER" /> },
  ...COUNTRY_OPTIONS.slice(1),
];

const INFO_NODE_PATTERN =
  /(剩余流量|套餐到期|距离下次重置|下次重置|到期时间|过期时间|官网|最新网址|备用网址|群组|通知|公告|更新订阅|流量重置|使用说明|remaining traffic|expire|reset|official)/i;

function splitKeywordsInput(raw: string): string[] {
  return raw
    .split(/[,，\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
}


export function ProxiesPage({ proxiesState, accounts, onRefresh, onNotify }: Props) {
  const pending = usePendingDeletions();
  const [query, setQuery] = useState('');
  const [subFilter, setSubFilter] = useState('all');
  const [countryFilter, setCountryFilter] = useState('all');
  const [protocolFilter, setProtocolFilter] = useState('all');
  const [statusFilter, setStatusFilter] = useState<'all' | 'enabled' | 'healthy'>('all');
  const [hideInfoNodes, setHideInfoNodes] = useState(true);
  const [quickExcludeKw, setQuickExcludeKw] = useState('');
  const [viewMode, setViewMode] = useState<'card' | 'list'>('card');

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState<20 | 50 | 100>(20);
  const [batchBusy, setBatchBusy] = useState(false);

  const [busyId, setBusyId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [showMihomoPanel, setShowMihomoPanel] = useState(false);

  // Add Static Proxy modal
  const [staticOpen, setStaticOpen] = useState(false);
  const [staticMode, setStaticMode] = useState<'url' | 'fields'>('url');
  const [pName, setPName] = useState('');
  const [pUrl, setPUrl] = useState('');
  const [pProtocol, setPProtocol] = useState('socks5h');
  const [pServer, setPServer] = useState('');
  const [pPort, setPPort] = useState('1080');
  const [pUser, setPUser] = useState('');
  const [pPass, setPPass] = useState('');
  const [pCountry, setPCountry] = useState('AUTO');
  const [savingStatic, setSavingStatic] = useState(false);

  // Add Clash Subscription modal
  const [clashOpen, setClashOpen] = useState(false);
  const [cName, setCName] = useState('');
  const [cMode, setCMode] = useState<'url' | 'raw'>('url');
  const [cUrl, setCUrl] = useState('');
  const [cRaw, setCRaw] = useState('');
  const [cFilterInfo, setCFilterInfo] = useState(true);
  const [cIncludeKw, setCIncludeKw] = useState('');
  const [cExcludeKw, setCExcludeKw] = useState('');
  const [savingClash, setSavingClash] = useState(false);

  // Subscription Filter Config Modal
  const [filterSubTarget, setFilterSubTarget] = useState<ClashSubscriptionRecord | null>(null);
  const [fInfoNodes, setFInfoNodes] = useState(true);
  const [fIncludeKw, setFIncludeKw] = useState('');
  const [fExcludeKw, setFExcludeKw] = useState('');
  const [savingFilters, setSavingFilters] = useState(false);

  const poolItems = useMemo(() => (proxiesState.pool_items ?? []).filter((item) =>
    !pending.has(`proxy:${item.id}`) && !pending.has(`subscription:${item.source_subscription_id}`),
  ), [proxiesState.pool_items, pending]);
  const subscriptions = useMemo(() => (proxiesState.clash_subscriptions ?? []).filter(
    (subscription) => !pending.has(`subscription:${subscription.id}`),
  ), [proxiesState.clash_subscriptions, pending]);
  const boundCounts = proxiesState.bound_counts ?? {};

  const protocolOptions = useMemo(() => {
    const protos = Array.from(new Set(poolItems.map((p) => p.protocol.toUpperCase()))).sort();
    return [
      { value: 'all', label: '全部协议' },
      ...protos.map((p) => ({ value: p.toLowerCase(), label: p })),
    ];
  }, [poolItems]);

  const filteredItems = useMemo(() => {
    const q = query.trim().toLowerCase();
    const excList = splitKeywordsInput(quickExcludeKw).map((s) => s.toLowerCase());
    return poolItems.filter((item) => {
      if (hideInfoNodes && INFO_NODE_PATTERN.test(item.name)) return false;
      if (subFilter === 'static' && item.source_subscription_id) return false;
      if (subFilter !== 'all' && subFilter !== 'static' && item.source_subscription_id !== subFilter) {
        return false;
      }
      if (countryFilter !== 'all' && item.country.toUpperCase() !== countryFilter) {
        return false;
      }
      if (protocolFilter !== 'all' && item.protocol.toLowerCase() !== protocolFilter) {
        return false;
      }
      if (statusFilter === 'enabled' && !item.enabled) return false;
      if (statusFilter === 'healthy' && item.last_ok !== true) return false;
      if (excList.some((kw) => item.name.toLowerCase().includes(kw))) return false;
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q) ||
        item.server.toLowerCase().includes(q) ||
        item.protocol.toLowerCase().includes(q) ||
        countryDisplayName(item.country).toLowerCase().includes(q)
      );
    });
  }, [
    poolItems,
    query,
    subFilter,
    countryFilter,
    protocolFilter,
    statusFilter,
    hideInfoNodes,
    quickExcludeKw,
  ]);

  const totalPages = Math.max(1, Math.ceil(filteredItems.length / pageSize));
  const safePage = Math.min(page, totalPages);
  const pagedItems = useMemo(
    () => filteredItems.slice((safePage - 1) * pageSize, safePage * pageSize),
    [filteredItems, safePage, pageSize],
  );

  useEffect(() => {
    setPage(1);
  }, [query, subFilter, countryFilter, protocolFilter, statusFilter, hideInfoNodes, quickExcludeKw, pageSize]);

  useEffect(() => {
    const valid = new Set(poolItems.map((i) => i.id));
    setSelectedIds((prev) => prev.filter((id) => valid.has(id)));
  }, [poolItems]);

  // Aggregated KPIs & Chart datasets
  const stats = useMemo(() => {
    const activeNodes = poolItems.filter((i) => !INFO_NODE_PATTERN.test(i.name));
    const healthy = activeNodes.filter((i) => i.last_ok === true).length;
    const clashNodes = activeNodes.filter((i) => Boolean(i.source_subscription_id)).length;
    const staticNodes = activeNodes.length - clashNodes;
    const boundChannels = accounts.filter((a) => Boolean(a.account.proxy_id)).length;
    const enabledSubs = subscriptions.filter((s) => s.enabled).length;
    const filteredOutTotal = subscriptions.reduce((s, x) => s + (x.filtered_out_count ?? 0), 0);

    let subTotalBytes = 0;
    let subUsedBytes = 0;
    let subRemainingHintBytes = 0;
    for (const s of subscriptions) {
      const used = (s.upload_bytes ?? 0) + (s.download_bytes ?? 0);
      const total = s.total_bytes ?? 0;
      subUsedBytes += used;
      subTotalBytes += total;
      if (total > 0) {
        subRemainingHintBytes += Math.max(0, total - used);
      } else if (s.remaining_bytes_hint) {
        subRemainingHintBytes += s.remaining_bytes_hint;
      }
    }

    return {
      totalNodes: activeNodes.length,
      healthy,
      clashNodes,
      staticNodes,
      boundChannels,
      enabledSubs,
      filteredOutTotal,
      subTotalBytes,
      subUsedBytes,
      subRemainingHintBytes,
    };
  }, [poolItems, accounts, subscriptions]);

  const regionChart = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of poolItems) {
      if (hideInfoNodes && INFO_NODE_PATTERN.test(item.name)) continue;
      const code = (item.country || 'OTHER').toUpperCase();
      counts.set(code, (counts.get(code) ?? 0) + 1);
    }
    const entries = Array.from(counts.entries())
      .map(([code, count]) => ({ code, label: countryDisplayName(code), count }))
      .sort((a, b) => b.count - a.count);
    const maxCount = Math.max(1, ...entries.map((e) => e.count));
    return { entries: entries.slice(0, 8), maxCount };
  }, [poolItems, hideInfoNodes]);

  const protocolChart = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of poolItems) {
      if (hideInfoNodes && INFO_NODE_PATTERN.test(item.name)) continue;
      const proto = item.protocol.toUpperCase();
      counts.set(proto, (counts.get(proto) ?? 0) + 1);
    }
    return Array.from(counts.entries())
      .map(([proto, count]) => ({ proto, count }))
      .sort((a, b) => b.count - a.count);
  }, [poolItems, hideInfoNodes]);

  const latencyHealthChart = useMemo(() => {
    let fast = 0;
    let normal = 0;
    let slow = 0;
    let down = 0;
    let untested = 0;
    for (const item of poolItems) {
      if (hideInfoNodes && INFO_NODE_PATTERN.test(item.name)) continue;
      if (item.last_ok === false) {
        down += 1;
      } else if (item.last_ok === true) {
        const ms = item.latency_ms ?? 9999;
        if (ms < 150) fast += 1;
        else if (ms < 400) normal += 1;
        else slow += 1;
      } else {
        untested += 1;
      }
    }
    return [
      { label: '<150ms', count: fast, fill: '#10B981' },
      { label: '150-400ms', count: normal, fill: '#0EA5E9' },
      { label: '>400ms', count: slow, fill: '#F59E0B' },
      { label: '不可用', count: down, fill: '#F43F5E' },
      { label: '未测速', count: untested, fill: '#71717A' },
    ];
  }, [poolItems, hideInfoNodes]);

  const mihomoGroups = useMemo(() => {
    const raw = proxiesState.proxies;
    const map = ((raw as { proxies?: Record<string, unknown> })?.proxies ?? raw) as Record<
      string,
      { type?: string; now?: string; all?: string[] }
    >;
    if (!map || typeof map !== 'object') return [];
    return Object.entries(map)
      .filter(([, v]) => v && Array.isArray(v.all) && v.all.length > 0)
      .map(([name, v]) => ({
        name,
        type: v.type || 'Selector',
        now: v.now || '',
        all: v.all || [],
      }));
  }, [proxiesState]);

  function openAddStatic() {
    setPName('');
    setPUrl('');
    setPProtocol('socks5h');
    setPServer('');
    setPPort('1080');
    setPUser('');
    setPPass('');
    setPCountry('AUTO');
    setStaticOpen(true);
  }

  function openAddClash() {
    setCName('');
    setCMode('url');
    setCUrl('');
    setCRaw('');
    setCFilterInfo(true);
    setCIncludeKw('');
    setCExcludeKw('');
    setClashOpen(true);
  }

  function openFilterModal(sub: ClashSubscriptionRecord) {
    setFilterSubTarget(sub);
    setFInfoNodes(sub.filter_info_nodes ?? true);
    setFIncludeKw((sub.include_keywords ?? []).join(', '));
    setFExcludeKw((sub.exclude_keywords ?? []).join(', '));
  }

  async function handleSaveStatic() {
    setSavingStatic(true);
    try {
      await addStaticProxy(
        staticMode === 'url'
          ? {
              name: pName.trim() || undefined,
              url: pUrl.trim(),
              country: pCountry,
            }
          : {
              name: pName.trim() || undefined,
              protocol: pProtocol,
              server: pServer.trim(),
              port: Number(pPort) || 1080,
              username: pUser.trim() || undefined,
              password: pPass.trim() || undefined,
              country: pCountry,
            },
      );
      setStaticOpen(false);
      onNotify('静态代理节点已添加到统一代理池', 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingStatic(false);
    }
  }

  async function handleSaveClash() {
    if (!cName.trim()) {
      onNotify('请填写 Clash 订阅名称', 'error');
      return;
    }
    setSavingClash(true);
    try {
      const sub = await addClashSubscription({
        name: cName.trim(),
        url: cMode === 'url' ? cUrl.trim() : undefined,
        raw_content: cMode === 'raw' ? cRaw.trim() : undefined,
        filter_info_nodes: cFilterInfo,
        include_keywords: splitKeywordsInput(cIncludeKw),
        exclude_keywords: splitKeywordsInput(cExcludeKw),
      });
      setClashOpen(false);
      onNotify(
        `已导入订阅「${sub.name}」，纳管 ${sub.node_count} 个可用节点${
          (sub.filtered_out_count ?? 0) > 0 ? `（已自动过滤 ${sub.filtered_out_count} 个非节点/规则条目）` : ''
        }`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingClash(false);
    }
  }

  async function handleSaveSubFilters() {
    if (!filterSubTarget) return;
    setSavingFilters(true);
    try {
      const updated = await updateClashSubscriptionFilters(filterSubTarget.id, {
        filter_info_nodes: fInfoNodes,
        include_keywords: splitKeywordsInput(fIncludeKw),
        exclude_keywords: splitKeywordsInput(fExcludeKw),
      });
      setFilterSubTarget(null);
      onNotify(
        `订阅「${updated.name}」过滤规则已应用，当前保留 ${updated.node_count} 个节点`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingFilters(false);
    }
  }

  async function handleTestNode(item: ManagedProxyRecord) {
    setBusyId(item.id);
    try {
      const res = await testProxyItem(item.id);
      if (res.last_ok) {
        onNotify(
          `节点「${item.name}」测速成功：${res.latency_ms ?? '-'} ms${res.exit_ip ? ` · 出口 IP ${res.exit_ip}` : ''}`,
          'success',
        );
      } else {
        onNotify(res.last_error || `节点「${item.name}」连通性检测失败`, 'error');
      }
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBusyId(null);
    }
  }

  async function handleToggleNode(item: ManagedProxyRecord) {
    try {
      await toggleProxyItem(item.id);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function handleDeleteNode(id: string) {
    if (confirmDeleteId !== id) {
      setConfirmDeleteId(id);
      setTimeout(() => setConfirmDeleteId((cur) => (cur === id ? null : cur)), 3000);
      return;
    }
    setConfirmDeleteId(null);
    scheduleDeletion({
      keys: [`proxy:${id}`], label: '该代理节点',
      remove: () => deleteProxyItem(id), refresh: onRefresh, notify: onNotify,
    });
  }

  async function handleBatchTest() {
    if (selectedIds.length === 0) return;
    setBatchBusy(true);
    try {
      let reachable = 0;
      for (let start = 0; start < selectedIds.length; start += 6) {
        const results = await Promise.allSettled(selectedIds.slice(start, start + 6).map((id) => testProxyItem(id)));
        reachable += results.filter((result) => result.status === 'fulfilled' && result.value.last_ok).length;
      }
      onNotify(`已探测 ${selectedIds.length} 个节点，可用 ${reachable} 个`, 'success');
      onRefresh();
    } finally {
      setBatchBusy(false);
    }
  }

  async function handleBatchToggle(targetEnabled: boolean) {
    if (selectedIds.length === 0) return;
    setBatchBusy(true);
    try {
      const targets = poolItems.filter(
        (i) => selectedIds.includes(i.id) && i.enabled !== targetEnabled,
      );
      await Promise.allSettled(targets.map((i) => toggleProxyItem(i.id)));
      onNotify(
        targetEnabled
          ? `已启用 ${targets.length} 个选中节点`
          : `已停用 ${targets.length} 个选中节点`,
        'info',
      );
      onRefresh();
    } finally {
      setBatchBusy(false);
    }
  }

  function handleBatchDelete() {
    if (selectedIds.length === 0) return;
    const targets = [...selectedIds];
    setSelectedIds([]);
    scheduleDeletion({
      keys: targets.map((id) => `proxy:${id}`), label: ` ${targets.length} 个代理节点`,
      remove: () => deleteSelected(targets, deleteProxyItem), refresh: onRefresh, notify: onNotify,
    });
  }

  async function handleRefreshSub(sub: ClashSubscriptionRecord) {
    setBusyId(sub.id);
    try {
      const updated = await refreshClashSubscription(sub.id);
      onNotify(`已同步「${updated.name}」，保留 ${updated.node_count} 个有效节点`, 'success');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setBusyId(null);
    }
  }

  function handleDeleteSub(id: string) {
    if (confirmDeleteId !== id) {
      setConfirmDeleteId(id);
      setTimeout(() => setConfirmDeleteId((cur) => (cur === id ? null : cur)), 3000);
      return;
    }
    setConfirmDeleteId(null);
    if (subFilter === id) setSubFilter('all');
    scheduleDeletion({
      keys: [`subscription:${id}`], label: '该订阅及其关联节点',
      remove: () => deleteClashSubscription(id), refresh: onRefresh, notify: onNotify,
    });
  }

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            Clash 订阅与代理池管理
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            集中纳管机场订阅流量配额、自动剔除信息伪节点、自定义关键词过滤与静态出站代理池
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={openAddClash}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <Rss className="h-3.5 w-3.5 text-sky-500" />
            <span>导入 Clash 订阅</span>
          </button>
          <button
            type="button"
            onClick={openAddStatic}
            className="btn-primary inline-flex h-9 items-center px-4 text-xs leading-none"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>添加静态代理</span>
          </button>
        </div>
      </div>

      {/* 5-Column Stat Strip (LinkSyncx ClashView style) */}
      <div className="grid grid-cols-2 gap-3.5 md:grid-cols-3 xl:grid-cols-5">
        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            <span>Clash 订阅</span>
            <Rss className="h-3.5 w-3.5 text-sky-500" />
          </div>
          <div className="font-mono-num mt-1.5 text-xl font-bold text-neutral-900 dark:text-white">
            {subscriptions.length}
          </div>
          <div className="mt-1 text-[10px] text-neutral-400">
            启用 {stats.enabledSubs} 个 · 已过滤 {stats.filteredOutTotal} 信息条
          </div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            <span>代理池节点</span>
            <Server className="h-3.5 w-3.5 text-indigo-500" />
          </div>
          <div className="font-mono-num mt-1.5 text-xl font-bold text-neutral-900 dark:text-white">
            {stats.totalNodes}
          </div>
          <div className="mt-1 text-[10px] text-neutral-400">
            Clash {stats.clashNodes} · 静态 {stats.staticNodes}
          </div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            <span>测速可用节点</span>
            <Activity className="h-3.5 w-3.5 text-emerald-500" />
          </div>
          <div className="font-mono-num mt-1.5 text-xl font-bold text-emerald-600 dark:text-emerald-400">
            {stats.healthy}
          </div>
          <div className="mt-1 text-[10px] text-neutral-400">
            支持一键测速与出口 IP 识别
          </div>
        </div>

        <div className="surface-card rounded-2xl p-4">
          <div className="flex items-center justify-between text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            <span>已绑定渠道</span>
            <Network className="h-3.5 w-3.5 text-cyan-500" />
          </div>
          <div className="font-mono-num mt-1.5 text-xl font-bold text-cyan-600 dark:text-cyan-400">
            {stats.boundChannels}
          </div>
          <div className="mt-1 text-[10px] text-neutral-400">
            上游出站关联账号数
          </div>
        </div>

        <div className="surface-card col-span-2 rounded-2xl p-4 md:col-span-1">
          <div className="flex items-center justify-between text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
            <span>订阅剩余 / 总配额</span>
            <HardDrive className="h-3.5 w-3.5 text-amber-500" />
          </div>
          <div className="font-mono-num mt-1.5 text-xl font-bold text-amber-600 dark:text-amber-400">
            {stats.subRemainingHintBytes > 0 ? formatBytes(stats.subRemainingHintBytes) : '—'}
          </div>
          <div className="mt-1 text-[10px] text-neutral-400">
            {stats.subTotalBytes > 0
              ? `总配额 ${formatBytes(stats.subTotalBytes)} · 已用 ${formatBytes(stats.subUsedBytes)}`
              : '支持订阅头与节点文案自动提取'}
          </div>
        </div>
      </div>

      {/* Charts Row: Latency Health Recharts + Region Recharts + Subscription Quota */}
      {(subscriptions.length > 0 || poolItems.length > 0) && (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
          {/* Chart 1: Latency Health Distribution (Recharts BarChart) */}
          <div className="surface-card rounded-2xl p-5">
            <div className="mb-3 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Activity className="h-4 w-4 text-emerald-500" />
                <h3 className="text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                  节点延迟健康分布
                </h3>
              </div>
              <span className="font-mono-num text-[11px] text-neutral-400">
                可用 {stats.healthy}/{stats.totalNodes}
              </span>
            </div>
            <div className="h-44 w-full">
              <ResponsiveContainer width="100%" height="100%">
                <BarChart data={latencyHealthChart} margin={{ top: 6, right: 8, left: -24, bottom: 0 }}>
                  <CartesianGrid strokeDasharray="3 3" stroke="rgba(113,113,122,0.16)" vertical={false} />
                  <XAxis dataKey="label" tick={{ fontSize: 10, fill: '#71717a' }} axisLine={false} tickLine={false} />
                  <YAxis tick={{ fontSize: 10, fill: '#71717a' }} axisLine={false} tickLine={false} allowDecimals={false} />
                  <ChartTooltip cursor={{ fill: 'var(--border-hairline)' }} />
                  <Bar dataKey="count" name="节点数" radius={[6, 6, 0, 0]} maxBarSize={32}>
                    {latencyHealthChart.map((entry) => (
                      <Cell key={entry.label} fill={entry.fill} />
                    ))}
                  </Bar>
                </BarChart>
              </ResponsiveContainer>
            </div>
          </div>

          {/* Chart 2: Region Distribution (Recharts BarChart + quick filter) */}
          <div className="surface-card rounded-2xl p-5">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Globe className="h-4 w-4 text-sky-500" />
                <h3 className="text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                  地区分布（点击筛选）
                </h3>
              </div>
              {countryFilter !== 'all' && (
                <button
                  type="button"
                  onClick={() => setCountryFilter('all')}
                  className="text-[11px] text-emerald-600 hover:underline dark:text-emerald-400"
                >
                  清除 ({countryDisplayName(countryFilter)})
                </button>
              )}
            </div>
            {regionChart.entries.length === 0 ? (
              <div className="flex h-44 items-center justify-center text-xs text-neutral-400">暂无地区分布数据</div>
            ) : (
              <div className="h-44 w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <BarChart data={regionChart.entries} margin={{ top: 6, right: 8, left: -24, bottom: 0 }}>
                    <CartesianGrid strokeDasharray="3 3" stroke="rgba(113,113,122,0.16)" vertical={false} />
                    <XAxis dataKey="label" tick={{ fontSize: 10, fill: '#71717a' }} axisLine={false} tickLine={false} />
                    <YAxis tick={{ fontSize: 10, fill: '#71717a' }} axisLine={false} tickLine={false} allowDecimals={false} />
                    <ChartTooltip cursor={{ fill: 'var(--border-hairline)' }} />
                    <Bar
                      dataKey="count"
                      name="节点数"
                      radius={[6, 6, 0, 0]}
                      maxBarSize={28}
                      onClick={(data) => {
                        const code = (data as unknown as { code?: string })?.code;
                        if (code) setCountryFilter((prev) => (prev === code ? 'all' : code));
                      }}
                    >
                      {regionChart.entries.map((row) => (
                        <Cell
                          key={row.code}
                          cursor="pointer"
                          fill={countryFilter === row.code ? '#10B981' : '#0EA5E9'}
                        />
                      ))}
                    </Bar>
                  </BarChart>
                </ResponsiveContainer>
              </div>
            )}
          </div>

          {/* Chart 3: Subscription Traffic & Protocol Pills */}
          <div className="surface-card flex flex-col justify-between rounded-2xl p-5">
            <div>
              <div className="mb-3 flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <BarChart3 className="h-4 w-4 text-emerald-500" />
                  <h3 className="text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                    订阅流量配额与协议构成
                  </h3>
                </div>
                {stats.subTotalBytes > 0 && (
                  <span className="font-mono-num text-[11px] text-neutral-500 dark:text-neutral-400">
                    {formatBytes(stats.subTotalBytes)}
                  </span>
                )}
              </div>

              {subscriptions.length === 0 ? (
                <div className="py-6 text-center text-xs text-neutral-400">
                  导入 Clash 订阅后自动生成流量配额统计
                </div>
              ) : (
                <div className="max-h-32 space-y-2.5 overflow-y-auto pr-1">
                  {subscriptions.map((sub) => {
                    const used = (sub.upload_bytes ?? 0) + (sub.download_bytes ?? 0);
                    const total = sub.total_bytes ?? 0;
                    const remain =
                      total > 0 ? Math.max(0, total - used) : sub.remaining_bytes_hint ?? null;
                    const pct =
                      total > 0 ? Math.min(100, Math.round((used / total) * 100)) : null;
                    const barCls =
                      pct === null
                        ? 'bg-sky-500'
                        : pct >= 85
                          ? 'bg-rose-500'
                          : pct >= 65
                            ? 'bg-amber-500'
                            : 'bg-emerald-500';
                    return (
                      <div key={sub.id} className="space-y-1 text-[11px]">
                        <div className="flex items-center justify-between gap-2">
                          <span className="truncate font-medium text-neutral-800 dark:text-neutral-200">
                            {sub.name}
                          </span>
                          <span className="font-mono-num shrink-0 text-neutral-500 dark:text-neutral-400">
                            {total > 0
                              ? `${formatBytes(used)} / ${formatBytes(total)} (${pct}%)`
                              : remain !== null
                                ? `剩余 ${formatBytes(remain)}`
                                : `${sub.node_count} 节点`}
                          </span>
                        </div>
                        <div className="h-1.5 w-full overflow-hidden rounded-full bg-neutral-200/80 dark:bg-white/10">
                          <div
                            className={`h-full rounded-full transition-all ${barCls}`}
                            style={{ width: `${pct !== null ? Math.max(pct, 3) : 100}%` }}
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

            {protocolChart.length > 0 && (
              <div className="mt-3 flex flex-wrap gap-1.5 border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                {protocolChart.map((p) => (
                  <button
                    key={p.proto}
                    type="button"
                    onClick={() =>
                      setProtocolFilter(
                        protocolFilter === p.proto.toLowerCase() ? 'all' : p.proto.toLowerCase(),
                      )
                    }
                    className={`font-mono-num rounded-md border px-2 py-0.5 text-[10px] font-medium transition ${
                      protocolFilter === p.proto.toLowerCase()
                        ? 'border-emerald-500/55 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                        : 'border-neutral-200/80 text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:text-neutral-300'
                    }`}
                  >
                    {p.proto}: {p.count}
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Clash Subscriptions Full-Width Table (LinkSyncx ClashProfileTable style) */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-neutral-200/80 px-5 py-3.5 dark:border-white/8">
          <div>
            <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
              Clash 订阅列表 ({subscriptions.length})
            </h3>
            <p className="text-[11px] text-neutral-400">
              支持按订阅设置包含/排除关键词及信息节点自动屏蔽，点击操作可同步更新或过滤查看该订阅节点
            </p>
          </div>
        </div>

        {subscriptions.length === 0 ? (
          <div className="p-8 text-center text-xs text-neutral-400">
            尚未导入 Clash 订阅，点击右上角「导入 Clash 订阅」开始添加。
          </div>
        ) : (
          <div className="md:overflow-x-auto">
            <table className="responsive-records w-full text-left text-xs">
              <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-400 dark:border-white/8 dark:bg-[#141417]">
                <tr>
                  <th className="whitespace-nowrap px-5 py-3 font-medium">订阅名称 / 来源</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">节点统计</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">流量配额</th>
                  <th className="whitespace-nowrap px-3 py-3 font-medium">到期与同步</th>
                  <th className="whitespace-nowrap px-5 py-3 text-right font-medium">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                {subscriptions.map((sub) => {
                  const used = (sub.upload_bytes ?? 0) + (sub.download_bytes ?? 0);
                  const total = sub.total_bytes ?? 0;
                  const pct =
                    total > 0 ? Math.min(100, Math.round((used / total) * 100)) : null;
                  const isConfirming = confirmDeleteId === sub.id;
                  const filteredCount = sub.filtered_out_count ?? 0;
                  return (
                    <tr
                      key={sub.id}
                      className="transition-colors hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]"
                    >
                      <td data-mobile-label="订阅名称 / 来源" data-mobile-wide className="md:max-w-[260px] px-5 py-3.5 align-middle">
                        <div className="flex items-center gap-2">
                          <Rss className="h-3.5 w-3.5 shrink-0 text-sky-500" />
                          <span className="truncate font-semibold text-neutral-900 dark:text-neutral-50">
                            {sub.name}
                          </span>
                        </div>
                        <div className="mt-0.5 truncate font-mono text-[10px] text-neutral-400">
                          {sub.url || 'YAML / 节点文本导入'}
                        </div>
                      </td>
                      <td data-mobile-label="节点统计" className="whitespace-nowrap px-3 py-3.5 align-middle">
                        <div className="flex items-center gap-1.5">
                          <span className="font-mono-num font-semibold text-neutral-900 dark:text-neutral-100">
                            {sub.node_count} 可用
                          </span>
                          {filteredCount > 0 && (
                            <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                              已过滤 {filteredCount}
                            </span>
                          )}
                        </div>
                        {(sub.include_keywords?.length || sub.exclude_keywords?.length) ? (
                          <div className="mt-1 text-[10px] text-sky-600 dark:text-sky-400">
                            自定义关键词规则已生效
                          </div>
                        ) : null}
                      </td>
                      <td data-mobile-label="流量配额" className="md:w-52 px-3 py-3.5 align-middle">
                        {pct !== null ? (
                          <div className="space-y-1">
                            <div className="flex flex-wrap justify-between gap-x-1 font-mono text-[10px] text-neutral-500 dark:text-neutral-300">
                              <span>
                                {formatBytes(used)} / {formatBytes(total)}
                              </span>
                              <span>{pct}%</span>
                            </div>
                            <div className="h-1.5 overflow-hidden rounded-full bg-neutral-200 dark:bg-white/10">
                              <div
                                className="h-full rounded-full bg-emerald-500"
                                style={{ width: `${pct}%` }}
                              />
                            </div>
                          </div>
                        ) : sub.remaining_bytes_hint ? (
                          <span className="font-mono-num text-[11px] font-medium text-emerald-600 dark:text-emerald-400">
                            剩余 {formatBytes(sub.remaining_bytes_hint)}
                          </span>
                        ) : (
                          <span className="text-neutral-400">-</span>
                        )}
                      </td>
                      <td data-mobile-label="到期与同步" data-mobile-wide className="whitespace-nowrap px-3 py-3.5 align-middle text-[11px] text-neutral-500 dark:text-neutral-400">
                        <div>{sub.expire_at ? `到期 ${sub.expire_at.slice(0, 10)}` : '无到期信息'}</div>
                        <div className="mt-0.5 text-[10px] text-neutral-400">
                          同步于 {new Date(sub.updated_at).toLocaleString()}
                        </div>
                      </td>
                      <td data-mobile-wide className="whitespace-nowrap px-5 py-3.5 text-right align-middle">
                        <div className="inline-flex flex-wrap items-center gap-1.5 md:flex-nowrap">
                          <Tooltip content="配置订阅过滤关键词">
                            <button
                              type="button"
                              onClick={() => openFilterModal(sub)}
                              className="btn-secondary h-7 px-2.5 text-[11px]"
                            >
                              <Filter className="h-3 w-3 text-sky-500" />
                              过滤规则
                            </button>
                          </Tooltip>
                          <button
                            type="button"
                            onClick={() => setSubFilter(subFilter === sub.id ? 'all' : sub.id)}
                            className="btn-secondary h-7 px-2.5 text-[11px]"
                          >
                            查看节点
                          </button>
                          <button
                            type="button"
                            disabled={busyId === sub.id}
                            onClick={() => handleRefreshSub(sub)}
                            className="btn-secondary h-7 px-2.5 text-[11px]"
                          >
                            <RefreshCw className={`h-3 w-3 ${busyId === sub.id ? 'animate-spin' : ''}`} />
                            同步
                          </button>
                          <button
                            type="button"
                            onClick={() => handleDeleteSub(sub.id)}
                            className={`inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium transition ${
                              isConfirming
                                ? 'bg-rose-600 text-white'
                                : 'text-rose-500 hover:bg-rose-500/10'
                            }`}
                          >
                            {isConfirming ? <Check className="h-3 w-3" /> : <Trash2 className="h-3 w-3" />}
                            {isConfirming && '确认'}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {/* Clash Nodes Full-Width Table Panel (LinkSyncx ClashNodesPanel style) */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="border-b border-neutral-200/80 p-4 dark:border-white/8">
          <div className="flex flex-wrap items-center gap-2.5">
            <div className="relative min-w-[200px] flex-1">
              <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
              <FormInput
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="搜索节点名称、服务器、协议或地区..."
                className="input-field h-9 pl-9 text-xs"
              />
            </div>

            <div className="w-40">
              <Select
                size="sm"
                value={subFilter}
                onChange={setSubFilter}
                options={[
                  { value: 'all', label: '全部来源' },
                  { value: 'static', label: '静态代理' },
                  ...subscriptions.map((s) => ({ value: s.id, label: s.name })),
                ]}
              />
            </div>

            <div className="w-40">
              <Select
                size="sm"
                searchable
                value={countryFilter}
                onChange={setCountryFilter}
                options={COUNTRY_OPTIONS}
              />
            </div>

            <div className="w-32">
              <Select
                size="sm"
                value={protocolFilter}
                onChange={setProtocolFilter}
                options={protocolOptions}
              />
            </div>

            <div className="w-32">
              <Select
                size="sm"
                value={statusFilter}
                onChange={(v) => setStatusFilter(v as typeof statusFilter)}
                options={[
                  { value: 'all', label: '全部状态' },
                  { value: 'enabled', label: '仅看启用' },
                  { value: 'healthy', label: '测速可用' },
                ]}
              />
            </div>

            <FormInput
              value={quickExcludeKw}
              onChange={(e) => setQuickExcludeKw(e.target.value)}
              placeholder="排除关键词（如：实验, 倍率）"
              className="input-field h-9 w-44 text-xs"
            />

            <Tooltip content="自动屏蔽订阅里的剩余流量、套餐到期、官网提示等伪节点" maxWidth={260}>
              <button
                type="button"
                onClick={() => setHideInfoNodes((v) => !v)}
                className={`inline-flex h-9 items-center gap-1.5 rounded-xl border px-3 text-xs font-medium transition ${
                  hideInfoNodes
                    ? 'border-emerald-500/45 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                    : 'border-neutral-200/80 text-neutral-600 dark:border-white/10 dark:text-neutral-300'
                }`}
              >
                {hideInfoNodes ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                <span>{hideInfoNodes ? '已隐藏信息节点' : '显示全部节点'}</span>
              </button>
            </Tooltip>

            <SegmentedControl
              layoutId="proxies-view-mode"
              size="sm"
              value={viewMode}
              onChange={(v) => setViewMode(v as 'card' | 'list')}
              options={[
                { value: 'card', label: '卡片', icon: <LayoutGrid className="h-3.5 w-3.5" /> },
                { value: 'list', label: '列表', icon: <List className="h-3.5 w-3.5" /> },
              ]}
            />
          </div>
        </div>

        {filteredItems.length > 0 && <div className="flex flex-wrap gap-2 border-b border-neutral-200/70 px-4 py-2 dark:border-white/8">
          <button type="button" className="btn-secondary h-7 px-2.5 text-[11px]"
            onClick={() => setSelectedIds((previous) => [...new Set([...previous, ...filteredItems.map((node) => node.id)])])}>全选筛选结果</button>
          <button type="button" className="btn-secondary h-7 px-2.5 text-[11px]" onClick={() => setSelectedIds((previous) => {
            const selected = new Set(previous);
            for (const node of filteredItems) { if (!selected.delete(node.id)) selected.add(node.id); }
            return [...selected];
          })}>反选</button>
        </div>}
        {selectedIds.length > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-emerald-500/25 bg-emerald-500/8 px-4 py-2.5 text-xs">
            <div className="flex items-center gap-2 font-medium text-emerald-700 dark:text-emerald-300">
              <span>已选中 {selectedIds.length} 个节点</span>
              <button
                type="button"
                onClick={() => setSelectedIds([])}
                className="text-[11px] text-neutral-500 hover:underline dark:text-neutral-300"
              >
                清空
              </button>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={batchBusy}
                onClick={handleBatchTest}
                className="btn-secondary h-7 px-2.5 text-[11px]"
              >
                <RefreshCw className={`h-3 w-3 ${batchBusy ? 'animate-spin' : ''}`} />
                批量测速
              </button>
              <button
                type="button"
                disabled={batchBusy}
                onClick={() => handleBatchToggle(true)}
                className="btn-secondary h-7 px-2.5 text-[11px]"
              >
                批量启用
              </button>
              <button
                type="button"
                disabled={batchBusy}
                onClick={() => handleBatchToggle(false)}
                className="btn-secondary h-7 px-2.5 text-[11px]"
              >
                批量停用
              </button>
              <button
                type="button"
                disabled={batchBusy}
                onClick={handleBatchDelete}
                className="inline-flex h-7 items-center gap-1 rounded-lg bg-rose-500 px-2.5 text-[11px] font-medium text-white hover:bg-rose-600"
              >
                <Trash2 className="h-3 w-3" />
                批量删除
              </button>
            </div>
          </div>
        )}

        {filteredItems.length === 0 ? (
          <div className="p-10 text-center text-xs text-neutral-400">
            当前代理池暂无匹配节点，可调整筛选条件或导入新的 Clash 订阅。
          </div>
        ) : (
          <>
            {/* LinkSyncx ClashNodeCard Grid View */}
            {viewMode === 'card' && (
              <div className="grid grid-cols-1 gap-3.5 p-4 md:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                {pagedItems.map((item) => {
                  const sub = item.source_subscription_id
                    ? subscriptions.find((s) => s.id === item.source_subscription_id)
                    : null;
                  const boundCount = boundCounts[item.id] ?? 0;
                  const checked = selectedIds.includes(item.id);
                  const isConfirming = confirmDeleteId === item.id;
                  const latTone =
                    item.last_ok === true
                      ? (item.latency_ms ?? 999) < 150
                        ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                        : (item.latency_ms ?? 999) < 400
                          ? 'bg-sky-500/12 text-sky-600 dark:text-sky-400'
                          : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                      : item.last_ok === false
                        ? 'bg-rose-500/12 text-rose-500'
                        : 'bg-neutral-100 text-neutral-400 dark:bg-white/8';
                  return (
                    <div
                      key={item.id}
                      className={`group flex flex-col justify-between rounded-2xl border p-4 transition-all ${
                        checked
                          ? 'border-emerald-500/50 bg-emerald-500/[0.04]'
                          : 'border-neutral-200/80 bg-[#FAFAFB] hover:border-neutral-300 dark:border-white/8 dark:bg-[#141418] dark:hover:border-white/16'
                      } ${!item.enabled ? 'opacity-65' : ''}`}
                    >
                      <div>
                        <div className="flex items-start justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-2">
                            <Checkbox
                              ariaLabel={`选择 ${item.name}`}
                              checked={checked}
                              onChange={(next) =>
                                setSelectedIds((prev) =>
                                  next
                                    ? Array.from(new Set([...prev, item.id]))
                                    : prev.filter((x) => x !== item.id),
                                )
                              }
                            />
                            <CountryFlag code={item.country} />
                            <span className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                              {item.name}
                            </span>
                          </div>
                          <Switch
                            size="sm"
                            checked={item.enabled}
                            onChange={() => handleToggleNode(item)}
                          />
                        </div>

                        <div className="mt-3 flex flex-wrap items-center gap-1.5">
                          <span className="rounded bg-neutral-900/6 px-2 py-0.5 font-mono text-[10px] font-semibold uppercase text-neutral-700 dark:bg-white/10 dark:text-neutral-200">
                            {item.protocol}
                          </span>
                          <span className={`font-mono-num rounded-full px-2 py-0.5 text-[10px] font-semibold ${latTone}`}>
                            {item.last_ok === true
                              ? `${item.latency_ms ?? '-'} ms`
                              : item.last_ok === false
                                ? '不可用'
                                : '未测速'}
                          </span>
                          {sub ? (
                            <span className="max-w-[110px] truncate rounded bg-indigo-500/10 px-1.5 py-0.5 text-[10px] text-indigo-600 dark:text-indigo-300">
                              {sub.name}
                            </span>
                          ) : (
                            <span className="rounded bg-neutral-200/70 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                              静态
                            </span>
                          )}
                        </div>

                        <div className="mt-2.5 space-y-1 font-mono text-[11px] text-neutral-500 dark:text-neutral-400">
                          <div className="truncate">
                            {item.server}:{item.port}
                          </div>
                          <div className="flex items-center justify-between text-[10px]">
                            <span className="truncate" title={item.last_error ?? undefined}>{item.last_error || ''}</span>
                            <span className="shrink-0 text-neutral-400">绑定 {boundCount} 渠道</span>
                          </div>
                        </div>
                        <NodeTelemetry node={item} traffic={proxiesState.traffic?.[item.id]} />
                      </div>

                      <div className="mt-3.5 flex items-center justify-end gap-1.5 border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                        <button
                          type="button"
                          disabled={busyId === item.id}
                          onClick={() => handleTestNode(item)}
                          className="btn-secondary h-7 px-2.5 text-[11px]"
                        >
                          <RefreshCw className={`h-3 w-3 ${busyId === item.id ? 'animate-spin' : ''}`} />
                          测速
                        </button>
                        <button
                          type="button"
                          onClick={() => handleDeleteNode(item.id)}
                          className={`inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium transition ${
                            isConfirming
                              ? 'bg-rose-600 text-white'
                              : 'text-rose-500 hover:bg-rose-500/10'
                          }`}
                        >
                          {isConfirming ? <Check className="h-3 w-3" /> : <Trash2 className="h-3 w-3" />}
                          {isConfirming && '确认'}
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Desktop Full-Width Nodes Table */}
            <div className={viewMode === 'list' ? 'hidden overflow-x-auto md:block' : 'hidden'}>
              <table className="w-full text-left text-xs">
                <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-400 dark:border-white/8 dark:bg-[#141417]">
                  <tr>
                    <th className="w-10 px-4 py-3">
                      <Checkbox
                        ariaLabel="全选当前页节点"
                        checked={
                          pagedItems.length > 0 &&
                          pagedItems.every((i) => selectedIds.includes(i.id))
                        }
                        indeterminate={
                          pagedItems.some((i) => selectedIds.includes(i.id)) &&
                          !pagedItems.every((i) => selectedIds.includes(i.id))
                        }
                        onChange={(checked) => {
                          const pageIds = pagedItems.map((i) => i.id);
                          setSelectedIds((prev) =>
                            checked
                              ? Array.from(new Set([...prev, ...pageIds]))
                              : prev.filter((id) => !pageIds.includes(id)),
                          );
                        }}
                      />
                    </th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">地区 / 节点名称</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">协议</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">服务器地址</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">来源订阅</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">延迟 / 状态</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">绑定渠道</th>
                    <th className="whitespace-nowrap px-3 py-3 font-medium">启停</th>
                    <th className="whitespace-nowrap px-4 py-3 text-right font-medium">操作</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {pagedItems.map((item) => {
                    const sub = item.source_subscription_id
                      ? subscriptions.find((s) => s.id === item.source_subscription_id)
                      : null;
                    const boundCount = boundCounts[item.id] ?? 0;
                    const checked = selectedIds.includes(item.id);
                    const isConfirming = confirmDeleteId === item.id;
                    return (
                      <tr
                        key={item.id}
                        className={`transition-colors hover:bg-neutral-50/80 dark:hover:bg-white/[0.025] ${
                          !item.enabled ? 'opacity-65' : ''
                        }`}
                      >
                        <td className="px-4 py-2.5 align-middle">
                          <Checkbox
                            ariaLabel={`选择 ${item.name}`}
                            checked={checked}
                            onChange={(next) =>
                              setSelectedIds((prev) =>
                                next
                                  ? Array.from(new Set([...prev, item.id]))
                                  : prev.filter((x) => x !== item.id),
                              )
                            }
                          />
                        </td>
                        <td className="max-w-[300px] px-3 py-2.5 align-middle">
                          <div className="flex items-center gap-2.5">
                            <CountryFlag code={item.country} />
                            <span className="truncate font-semibold text-neutral-900 dark:text-neutral-50">
                              {item.name}
                            </span>
                          </div>
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 align-middle">
                          <span className="rounded bg-neutral-900/6 px-2 py-0.5 font-mono text-[10px] font-semibold uppercase text-neutral-700 dark:bg-white/10 dark:text-neutral-200">
                            {item.protocol}
                          </span>
                        </td>
                        <td className="max-w-[220px] truncate px-3 py-2.5 align-middle font-mono text-[11px] text-neutral-500 dark:text-neutral-400">
                          {item.server}:{item.port}
                          {item.exit_ip ? ` · ${item.exit_ip}` : ''}
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 align-middle">
                          {sub ? (
                            <span className="rounded bg-indigo-500/10 px-2 py-0.5 text-[10px] font-medium text-indigo-600 dark:text-indigo-300">
                              {sub.name}
                            </span>
                          ) : (
                            <span className="rounded bg-neutral-100 px-2 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-300">
                              静态代理
                            </span>
                          )}
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 align-middle">
                          {item.last_ok === true ? (
                            <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/10 px-2 py-0.5 font-mono text-[10px] font-semibold text-emerald-600 dark:text-emerald-400">
                              {item.latency_ms ?? '-'} ms
                            </span>
                          ) : item.last_ok === false ? (
                            <span className="rounded-full bg-rose-500/10 px-2 py-0.5 text-[10px] text-rose-500">
                              不可用
                            </span>
                          ) : (
                            <span className="rounded-full bg-neutral-100 px-2 py-0.5 text-[10px] text-neutral-400 dark:bg-white/8">
                              未测速
                            </span>
                          )}
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 align-middle font-mono text-[11px] text-neutral-500">
                          {boundCount}
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 align-middle">
                          <Switch
                            size="sm"
                            checked={item.enabled}
                            onChange={() => handleToggleNode(item)}
                          />
                        </td>
                        <td className="whitespace-nowrap px-4 py-2.5 text-right align-middle">
                          <div className="inline-flex items-center gap-1.5">
                            <button
                              type="button"
                              disabled={busyId === item.id}
                              onClick={() => handleTestNode(item)}
                              className="btn-secondary h-7 px-2.5 text-[11px]"
                            >
                              <RefreshCw className={`h-3 w-3 ${busyId === item.id ? 'animate-spin' : ''}`} />
                              测速
                            </button>
                            <button
                              type="button"
                              onClick={() => handleDeleteNode(item.id)}
                              className={`inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium transition ${
                                isConfirming
                                  ? 'bg-rose-600 text-white'
                                  : 'text-rose-500 hover:bg-rose-500/10'
                              }`}
                            >
                              {isConfirming ? <Check className="h-3 w-3" /> : <Trash2 className="h-3 w-3" />}
                              {isConfirming && '确认'}
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* Mobile Compact Cards */}
            <div className={viewMode === 'list' ? 'divide-y divide-neutral-200/70 md:hidden dark:divide-white/8' : 'hidden'}>
              {pagedItems.map((item) => {
                const sub = item.source_subscription_id
                  ? subscriptions.find((s) => s.id === item.source_subscription_id)
                  : null;
                const isConfirming = confirmDeleteId === item.id;
                const checked = selectedIds.includes(item.id);
                return (
                  <div key={item.id} className={`space-y-2 p-3.5 text-xs ${!item.enabled ? 'opacity-65' : ''}`}>
                    <div className="flex items-start justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <Checkbox
                          checked={checked}
                          onChange={(next) =>
                            setSelectedIds((prev) =>
                              next
                                ? Array.from(new Set([...prev, item.id]))
                                : prev.filter((x) => x !== item.id),
                            )
                          }
                        />
                        <CountryFlag code={item.country} />
                        <span className="truncate font-semibold text-neutral-900 dark:text-neutral-50">
                          {item.name}
                        </span>
                      </div>
                      <Switch size="sm" checked={item.enabled} onChange={() => handleToggleNode(item)} />
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-neutral-400">
                      <span className="rounded bg-neutral-100 px-1.5 py-0.5 font-mono uppercase dark:bg-white/8">
                        {item.protocol}
                      </span>
                      <span className="font-mono">{item.server}:{item.port}</span>
                      {sub && <span>· {sub.name}</span>}
                    </div>
                    <div className="flex items-center justify-end gap-1.5">
                      <button
                        type="button"
                        disabled={busyId === item.id}
                        onClick={() => handleTestNode(item)}
                        className="btn-secondary h-7 px-2.5 text-[11px]"
                      >
                        测速
                      </button>
                      <button
                        type="button"
                        onClick={() => handleDeleteNode(item.id)}
                        className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] text-rose-500 hover:bg-rose-500/10"
                      >
                        {isConfirming ? '确认' : '删除'}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>

            {/* Pagination Footer */}
            <Pagination
              page={safePage}
              totalPages={totalPages}
              totalItems={filteredItems.length}
              unitLabel="个节点"
              pageSize={pageSize}
              onPageChange={setPage}
              onPageSizeChange={(n) => setPageSize(n as 20 | 50 | 100)}
            />
          </>
        )}
      </div>

      {/* Optional Mihomo Selector */}
      {proxiesState.configured && mihomoGroups.length > 0 && (
        <div className="surface-card rounded-2xl p-4">
          <button
            type="button"
            onClick={() => setShowMihomoPanel((v) => !v)}
            className="flex w-full items-center justify-between text-xs font-semibold text-neutral-800 dark:text-neutral-100"
          >
            <span className="flex items-center gap-2">
              <Layers className="h-3.5 w-3.5 text-emerald-500" />
              内置 mihomo 策略组实时切换（已连接外部控制器）
            </span>
            <span className="text-[11px] text-neutral-400">{showMihomoPanel ? '收起' : '展开'}</span>
          </button>
          {showMihomoPanel && (
            <div className="mt-3 grid grid-cols-1 gap-3 md:grid-cols-2">
              {mihomoGroups.map((g) => (
                <div key={g.name} className="surface-subtle rounded-xl p-3">
                  <div className="mb-2 flex items-center justify-between text-xs">
                    <span className="font-semibold text-neutral-800 dark:text-neutral-100">{g.name}</span>
                    <span className="text-[11px] text-emerald-500">{g.now}</span>
                  </div>
                  <Select
                    size="sm"
                    searchable
                    value={g.now}
                    onChange={async (node) => {
                      try {
                        await selectProxy(g.name, node);
                        onNotify(`已切换策略组 ${g.name} -> ${node}`, 'success');
                        onRefresh();
                      } catch (e) {
                        onNotify(normalizeErrorMessage((e as Error).message), 'error');
                      }
                    }}
                    options={g.all.map((n) => ({ value: n, label: n }))}
                  />
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Clash Subscription Filter Modal */}
      <Dialog
        open={Boolean(filterSubTarget)}
        onClose={() => setFilterSubTarget(null)}
        title={filterSubTarget ? `订阅节点过滤规则 · ${filterSubTarget.name}` : '订阅过滤规则'}
        description="按关键词过滤无关信息条目或低质量节点，保存后立即同步刷新节点池"
      >
        <div className="space-y-4 text-xs">
          <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 p-3.5 dark:border-white/10">
            <div>
              <div className="font-semibold text-neutral-900 dark:text-neutral-100">
                自动过滤信息与提示类条目
              </div>
              <div className="mt-0.5 text-[11px] text-neutral-500">
                屏蔽「剩余流量」「套餐到期」「距离下次重置」「官网」等非代理节点（仍保留提取流量与到期时间展示）
              </div>
            </div>
            <Switch size="sm" checked={fInfoNodes} onChange={setFInfoNodes} />
          </div>

          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
              仅保留包含关键词（逗号或换行分隔，留空不限）
            </label>
            <FormInput
              value={fIncludeKw}
              onChange={(e) => setFIncludeKw(e.target.value)}
              placeholder="例如：JP, HK, US, 新加坡"
              className="input-field h-9 text-xs"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
              排除包含关键词（逗号或换行分隔，留空不限）
            </label>
            <FormInput
              value={fExcludeKw}
              onChange={(e) => setFExcludeKw(e.target.value)}
              placeholder="例如：0.1x, 倍率, 试用, 家宽"
              className="input-field h-9 text-xs"
            />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => setFilterSubTarget(null)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={savingFilters}
              onClick={handleSaveSubFilters}
              className="btn-primary h-9 px-4 text-xs"
            >
              {savingFilters ? '应用同步中...' : '保存并同步节点'}
            </button>
          </div>
        </div>
      </Dialog>

      {/* Add Static Proxy Modal */}
      <Dialog
        open={staticOpen}
        onClose={() => setStaticOpen(false)}
        title="添加静态出站代理"
        description="支持粘贴完整代理 URL 或分项配置 HTTP / HTTPS / SOCKS5 节点"
      >
        <form
          autoComplete="off"
          onSubmit={(e) => {
            e.preventDefault();
            handleSaveStatic();
          }}
          className="space-y-4 text-xs"
        >
          <SegmentedControl
            layoutId="static-proxy-mode"
            value={staticMode}
            onChange={(v) => setStaticMode(v as 'url' | 'fields')}
            options={[
              { value: 'url', label: '快速粘贴 URL' },
              { value: 'fields', label: '分项参数配置' },
            ]}
          />

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">节点名称</label>
              <FormInput
                name="refract_proxy_name"
                value={pName}
                onChange={(e) => setPName(e.target.value)}
                placeholder="例如：东京静态节点"
                className="input-field h-9 text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">国家/地区标签</label>
              <Select value={pCountry} onChange={setPCountry} searchable options={COUNTRY_ADD_OPTIONS} />
            </div>
          </div>

          {staticMode === 'url' ? (
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">代理地址 URL</label>
              <FormInput
                name="refract_proxy_url"
                value={pUrl}
                onChange={(e) => setPUrl(e.target.value)}
                placeholder="例如：socks5h://user:pass@1.2.3.4:1080 或 http://127.0.0.1:7890"
                className="input-field h-9 font-mono text-xs"
              />
            </div>
          ) : (
            <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">协议类型</label>
                <Select
                  value={pProtocol}
                  onChange={setPProtocol}
                  options={[
                    { value: 'socks5h', label: 'SOCKS5H' },
                    { value: 'http', label: 'HTTP' },
                    { value: 'https', label: 'HTTPS' },
                  ]}
                />
              </div>
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">主机 / IP</label>
                <FormInput
                  name="refract_proxy_host"
                  value={pServer}
                  onChange={(e) => setPServer(e.target.value)}
                  placeholder="127.0.0.1"
                  className="input-field h-9 text-xs"
                />
              </div>
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">端口</label>
                <FormInput
                  name="refract_proxy_port"
                  value={pPort}
                  onChange={(e) => setPPort(e.target.value)}
                  placeholder="1080"
                  className="input-field h-9 text-xs"
                />
              </div>
              <div>
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">认证用户名（可选）</label>
                <FormInput
                  name="refract_proxy_user"
                  value={pUser}
                  onChange={(e) => setPUser(e.target.value)}
                  className="input-field h-9 text-xs"
                />
              </div>
              <div className="sm:col-span-2">
                <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">认证密码（可选）</label>
                <FormInput
                  type="password"
                  name="refract_proxy_secret"
                  value={pPass}
                  onChange={(e) => setPPass(e.target.value)}
                  className="input-field h-9 text-xs"
                />
              </div>
            </div>
          )}

          <div className="flex justify-end gap-2 pt-2">
            <button type="button" onClick={() => setStaticOpen(false)} className="btn-secondary h-9 px-4 text-xs">
              取消
            </button>
            <button type="submit" disabled={savingStatic} className="btn-primary h-9 px-4 text-xs">
              {savingStatic ? '保存中...' : '保存节点'}
            </button>
          </div>
        </form>
      </Dialog>

      {/* Import Clash Subscription Modal */}
      <Dialog
        open={clashOpen}
        onClose={() => setClashOpen(false)}
        title="导入 Clash / 节点订阅"
        description="支持在线拉取订阅链接或粘贴 Clash YAML / URI 列表，并自动识别地区与过滤无关信息条目"
      >
        <form
          autoComplete="off"
          onSubmit={(e) => {
            e.preventDefault();
            handleSaveClash();
          }}
          className="space-y-4 text-xs"
        >
          <div>
            <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">订阅名称</label>
            <FormInput
              name="refract_clash_name"
              value={cName}
              onChange={(e) => setCName(e.target.value)}
              placeholder="例如：主力专线节点组"
              className="input-field h-9 text-xs"
            />
          </div>

          <SegmentedControl
            layoutId="clash-import-mode"
            value={cMode}
            onChange={(v) => setCMode(v as 'url' | 'raw')}
            options={[
              { value: 'url', label: '订阅链接 (URL)' },
              { value: 'raw', label: '粘贴 YAML / 节点 URI' },
            ]}
          />

          {cMode === 'url' ? (
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">订阅地址</label>
              <FormInput
                name="refract_clash_url"
                value={cUrl}
                onChange={(e) => setCUrl(e.target.value)}
                placeholder="https://example.com/api/v1/client/subscribe?token=..."
                className="input-field h-9 font-mono text-xs"
              />
            </div>
          ) : (
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                Clash proxies YAML、Base64 文本或逐行节点 URI（ss/vmess/vless/trojan/socks5/http）
              </label>
              <FormTextarea
                rows={5}
                value={cRaw}
                onChange={(e) => setCRaw(e.target.value)}
                placeholder={'proxies:\n  - { name: "HK-01", type: ss, server: 1.2.3.4, port: 443 }'}
                className="input-field font-mono text-xs leading-relaxed"
              />
            </div>
          )}

          <div className="space-y-2.5 rounded-xl border border-neutral-200/80 p-3 dark:border-white/10">
            <div className="flex items-center justify-between">
              <span className="font-medium text-neutral-800 dark:text-neutral-200">
                自动屏蔽剩余流量 / 套餐到期等提示条目
              </span>
              <Switch size="sm" checked={cFilterInfo} onChange={setCFilterInfo} />
            </div>
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              <FormInput
                value={cIncludeKw}
                onChange={(e) => setCIncludeKw(e.target.value)}
                placeholder="仅保留关键词（可选，如 JP, HK）"
                className="input-field h-8 text-[11px]"
              />
              <FormInput
                value={cExcludeKw}
                onChange={(e) => setCExcludeKw(e.target.value)}
                placeholder="排除关键词（可选，如 倍率, 试用）"
                className="input-field h-8 text-[11px]"
              />
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button type="button" onClick={() => setClashOpen(false)} className="btn-secondary h-9 px-4 text-xs">
              取消
            </button>
            <button type="submit" disabled={savingClash} className="btn-primary h-9 px-4 text-xs">
              {savingClash ? '解析同步中...' : '确认导入'}
            </button>
          </div>
        </form>
      </Dialog>
    </div>
  );
}
