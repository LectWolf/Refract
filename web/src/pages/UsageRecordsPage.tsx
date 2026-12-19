import { PriceComparison } from '../components/PriceComparison';
import { pageBounds } from '../lib/pagination';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Bar, BarChart, CartesianGrid, ResponsiveContainer, XAxis, YAxis } from 'recharts';
import { ChartTooltip, ChartTooltipPanel } from '../components/ui/ChartTooltip';
import {
  Activity,
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Calendar,
  ChevronDown,
  ChevronUp,
  Clock,
  Coins,
  Crown,
  Database,
  Eye,
  EyeOff,
  FilePenLine,
  FileText,
  Globe,
  Image as ImageIcon,
  Info,
  Layers,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
} from 'lucide-react';
import { HoverCard } from '../components/HoverCard';
import { ModelIcon } from '../components/ModelIcon';
import { DatePicker } from '../components/ui/DatePicker';
import { Dialog } from '../components/ui/Dialog';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Tooltip } from '../components/ui/Tooltip';
import { getTenantDetail, getUsagePage, getUsageReport, normalizeErrorMessage } from '../lib/api';
import {
  formatCompactTokens,
  formatCny,
  formatCnyShort,
  formatDuration,
  formatMultiplier,
  formatPercent,
} from '../lib/format';
import type {
  BalanceLedgerEntry,
  UsageDimensionItem,
  UsageHeatmapCell,
  UsageRecordItem,
  UsageReportData,
  UsageSeriesPoint,
  UsageUserRankItem,
} from '../lib/types';
import { FormInput } from '../components/ui/FormField';

interface Props {
  isAdmin?: boolean;
  personalView?: boolean;
  initialUserQuery?: string;
  onConsumeInitialUserQuery?: () => void;
  initialModelFilter?: string;
  onConsumeInitialModelFilter?: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info') => void;
}

type PresetRange =
  | 'today'
  | 'yesterday'
  | '24h'
  | '7d'
  | '14d'
  | '30d'
  | 'this_month'
  | 'last_month'
  | 'custom';

const RANGE_PRESETS: Array<{ value: Exclude<PresetRange, 'custom'>; label: string }> = [
  { value: 'today', label: '今天' },
  { value: 'yesterday', label: '昨天' },
  { value: '24h', label: '近24小时' },
  { value: '7d', label: '近 7 天' },
  { value: '14d', label: '近 14 天' },
  { value: '30d', label: '近 30 天' },
  { value: 'this_month', label: '本月' },
  { value: 'last_month', label: '上月' },
];

const USAGE_TIMEZONE = 'Asia/Shanghai';
const USAGE_OFFSET_MINUTES = 480;
const dayFormat = new Intl.DateTimeFormat('sv-SE', { timeZone: USAGE_TIMEZONE, year: 'numeric', month: '2-digit', day: '2-digit' });
const minuteFormat = new Intl.DateTimeFormat('sv-SE', { timeZone: USAGE_TIMEZONE, hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
const secondFormat = new Intl.DateTimeFormat('sv-SE', { timeZone: USAGE_TIMEZONE, hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' });

function computePresetBounds(preset: Exclude<PresetRange, 'custom'>): { start: Date; end: Date } {
  const now = new Date();
  if (preset === '24h') {
    return { start: new Date(now.getTime() - 24 * 3600_000), end: now };
  }
  if (preset === '7d') {
    return { start: new Date(now.getTime() - 7 * 24 * 3600_000), end: now };
  }
  if (preset === '14d') {
    return { start: new Date(now.getTime() - 14 * 24 * 3600_000), end: now };
  }
  if (preset === '30d') {
    return { start: new Date(now.getTime() - 30 * 24 * 3600_000), end: now };
  }
  const [year, month, day] = dayFormat.format(now).split('-').map(Number);
  const midnight = (monthNumber: number, dayNumber: number) => Date.UTC(year, monthNumber - 1, dayNumber) - USAGE_OFFSET_MINUTES * 60_000;
  if (preset === 'today') {
    return {
      start: new Date(midnight(month, day)),
      end: now,
    };
  }
  if (preset === 'yesterday') {
    return {
      start: new Date(midnight(month, day - 1)),
      end: new Date(midnight(month, day) - 1),
    };
  }
  if (preset === 'this_month') {
    return {
      start: new Date(midnight(month, 1)),
      end: now,
    };
  }
  return {
    start: new Date(midnight(month - 1, 1)),
    end: new Date(midnight(month, 1) - 1),
  };
}

function toDateInputVal(d: Date): string {
  return dayFormat.format(d);
}

function formatLatencyFigure(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return '-';
  if (ms >= 1000) return `${(ms / 1000).toFixed(2)}s`;
  return `${Math.round(ms)}ms`;
}

function formatRequestModeLabel(item: UsageRecordItem): string {
  const mode = item.request_mode;
  if (mode === 'image' || item.image_count > 0 || item.billing_type === 'image') return '生图';
  if (mode === 'compact') return '压缩';
  if (mode === 'native_search') return '原生搜索';
  if (mode === 'native_fetch') return '网页读取';
  if (mode === 'sync') return '同步';
  return '流式';
}

function formatReasoningEffortLabel(effort: string | null | undefined): string {
  if (!effort) return '-';
  const low = effort.trim().toLowerCase();
  if (low === 'persistent') return '持续';
  if (low === 'xhigh') return 'XHigh';
  if (low === 'high') return 'High';
  if (low === 'medium') return 'Medium';
  if (low === 'low') return 'Low';
  if (low === 'minimal') return 'Minimal';
  return effort;
}

function readFailoverDetail(item: UsageRecordItem | null) {
  if (item?.error_category !== 'route_failover' || !item.upstream_error_detail) return null;
  try {
    const detail = JSON.parse(item.upstream_error_detail);
    if (typeof detail?.backup !== 'string' || !Array.isArray(detail.primary_channels)) return null;
    const rawChannels: unknown[] = detail.primary_channels;
    const channels = rawChannels.filter(
      (entry: unknown): entry is { channel: string; reason: string; attempted?: boolean } =>
        typeof entry === 'object' && entry !== null &&
        'channel' in entry && typeof entry.channel === 'string' &&
        'reason' in entry && typeof entry.reason === 'string',
    );
    return { backup: detail.backup, channels };
  } catch {
    return null;
  }
}

const ERROR_CATEGORY_LABELS: Record<string, string> = {
  client_cancelled: '客户端取消',
  rate_limit: '限流拦截',
  quota: '余额与额度',
  auth: '权限鉴权',
  invalid_request: '参数异常',
  service_unavailable: '服务繁忙',
  upstream: '上游异常',
  internal: '内部错误',
  route_failover: '主备切换',
  other: '请求异常',
};

const ERROR_SOURCE_LABELS = {
  upstream: '上游',
  request: '请求或密钥',
  configuration: '模型或分组配置',
  gateway: '网关',
};

function ErrorAvailability({ item }: { item: UsageRecordItem }) {
  return (
    <span className="inline-flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[11px] text-neutral-500 dark:text-neutral-400">
      {item.error_source && <span>{ERROR_SOURCE_LABELS[item.error_source]}</span>}
      {typeof item.affects_channel_availability === 'boolean' && (
        <span className={item.affects_channel_availability ? 'text-amber-700 dark:text-amber-300' : undefined}>
          {item.affects_channel_availability ? '计入渠道可用率' : '不计入渠道可用率'}
        </span>
      )}
    </span>
  );
}

const LEDGER_KIND_LABELS: Record<string, string> = {
  recharge: '人工调整',
  payment: '在线支付',
  refund: '人工退款',
  redeem: '兑换码兑换',
};

export function UsageRecordsPage({
  isAdmin = false,
  personalView = false,
  initialUserQuery,
  onConsumeInitialUserQuery,
  initialModelFilter,
  onConsumeInitialModelFilter,
  onNotify,
}: Props) {
  const [preset, setPreset] = useState<PresetRange>('24h');
  const [rangeOpen, setRangeOpen] = useState(false);
  const rangePopoverRef = useRef<HTMLDivElement | null>(null);

  const [draftStartDate, setDraftStartDate] = useState(() =>
    toDateInputVal(new Date(Date.now() - 24 * 3600_000)),
  );
  const [draftEndDate, setDraftEndDate] = useState(() => toDateInputVal(new Date()));
  const [appliedCustom, setAppliedCustom] = useState<{ startDate: string; endDate: string } | null>(
    null,
  );
  const [granularity, setGranularity] = useState<'hour' | 'day'>('hour');
  const [hideCosts, setHideCosts] = useState(() => localStorage.getItem('refract.usage.hide-upstream-costs') === 'true');
  const [scope, setScope] = useState<'self' | 'all'>(isAdmin && !personalView ? 'all' : 'self');

  // Detailed filters (collapsed by default)
  const [showMoreFilters, setShowMoreFilters] = useState(false);
  const [userQuery, setUserQuery] = useState(() => initialUserQuery || '');
  const [apiKeyQuery, setApiKeyQuery] = useState('');
  const [modelFilter, setModelFilter] = useState('all');
  const [selectedGroup, setSelectedGroup] = useState({ value: 'all', label: '全部分组' });
  const groupFilter = selectedGroup.value;
  const [accountQuery, setAccountQuery] = useState('');
  const textFilters = useRef({ userQuery, apiKeyQuery, accountQuery });
  const [statusFilter, setStatusFilter] = useState<'all' | 'ok' | 'err'>('all');
  const [requestTypeFilter, setRequestTypeFilter] = useState<'all' | 'chat' | 'image'>('all');
  const [billingTypeFilter, setBillingTypeFilter] = useState<'all' | 'token' | 'image'>('all');
  const [protocolFilter, setProtocolFilter] = useState('all');
  const [execPathFilter, setExecPathFilter] = useState<'all' | 'fast_path' | 'ir_path'>('all');

  const [reportResult, setReportResult] = useState<{ group: string; report: UsageReportData } | null>(null);
  const report = reportResult?.group === groupFilter ? reportResult.report : null;
  const [loading, setLoading] = useState(true);
  const [loadingRows, setLoadingRows] = useState(false);
  const [pageRows, setPageRows] = useState<{ key: string; items: UsageRecordItem[] } | null>(null);
  const [activeTab, setActiveTab] = useState<'details' | 'errors' | 'ranking'>('details');
  const [selectedError, setSelectedError] = useState<UsageRecordItem | null>(null);
  const failoverDetail = readFailoverDetail(selectedError);
  const [userBillingModal, setUserBillingModal] = useState<{
    tenantId: string;
    username: string;
    email?: string;
    balanceNanoCny?: number;
    loading: boolean;
    records: BalanceLedgerEntry[];
  } | null>(null);

  const [modelMetric, setModelMetric] = useState<'tokens' | 'cost'>('tokens');
  const [groupMetric, setGroupMetric] = useState<'tokens' | 'cost'>('tokens');
  const [heatmapMetric, setHeatmapMetric] = useState<'tokens' | 'requests' | 'cost'>('tokens');
  const [userRankMetric, setUserRankMetric] = useState<'cost' | 'tokens' | 'requests'>('cost');

  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);

  useEffect(() => {
    if (!initialUserQuery) return;
    if (isAdmin) setScope('all');
    setUserQuery(initialUserQuery);
    setPage(1);
    onConsumeInitialUserQuery?.();
  }, [initialUserQuery, isAdmin, onConsumeInitialUserQuery]);

  useEffect(() => {
    if (!initialModelFilter) return;
    if (isAdmin) setScope('all');
    setModelFilter(initialModelFilter);
    setShowMoreFilters(true);
    setPage(1);
    onConsumeInitialModelFilter?.();
  }, [initialModelFilter, isAdmin, onConsumeInitialModelFilter]);

  useEffect(() => {
    if (!rangeOpen) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest('[data-datepicker-portal="true"]')) return;
      if (rangePopoverRef.current && target && !rangePopoverRef.current.contains(target)) {
        setRangeOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [rangeOpen]);

  const effectiveRangeLabel = useMemo(() => {
    if (preset === 'custom' && appliedCustom) {
      return `${appliedCustom.startDate.replace(/-/g, '/')} → ${appliedCustom.endDate.replace(/-/g, '/')}`;
    }
    return RANGE_PRESETS.find((r) => r.value === preset)?.label ?? '近24小时';
  }, [preset, appliedCustom]);

  const requestedFilters = useMemo(() => ({
    preset, appliedCustom, granularity, scope: isAdmin ? scope : 'self' as const,
    user_q: isAdmin && scope === 'all' ? userQuery.trim() || undefined : undefined,
    api_key_q: apiKeyQuery.trim() || undefined,
    model: modelFilter,
    group_id: groupFilter,
    account_q: isAdmin && scope === 'all' ? accountQuery.trim() || undefined : undefined,
    status: statusFilter,
    request_type: requestTypeFilter,
    billing_type: billingTypeFilter,
    protocol: protocolFilter,
    execution_path: isAdmin && scope === 'all' ? execPathFilter : undefined,
  }), [preset, appliedCustom, granularity, scope, isAdmin, userQuery, apiKeyQuery, modelFilter,
    groupFilter, accountQuery, statusFilter, requestTypeFilter, billingTypeFilter, protocolFilter, execPathFilter]);

  const [readyQuery, setReadyQuery] = useState<{
    filters: typeof requestedFilters;
    params: Parameters<typeof getUsageReport>[0];
  } | null>(null);
  const prepareQuery = useCallback(() => {
    const { preset, appliedCustom, ...filters } = requestedFilters;
    const bounds = preset === 'custom' && appliedCustom
      ? {
          start: new Date(`${appliedCustom.startDate}T00:00:00+08:00`),
          end: new Date(`${appliedCustom.endDate}T23:59:59.999+08:00`),
        }
      : computePresetBounds(preset === 'custom' ? '24h' : preset);
    setLoading(true);
    setReadyQuery({ filters: requestedFilters, params: {
      ...filters,
      start: bounds.start.toISOString(),
      end: bounds.end.toISOString(),
      timezone_offset_minutes: USAGE_OFFSET_MINUTES,
    } });
  }, [requestedFilters]);

  useEffect(() => {
    setPage(1);
    setReportResult(null);
    setSelectedError(null);
    setLoading(true);
    const previous = textFilters.current;
    const typing = previous.userQuery !== userQuery
      || previous.apiKeyQuery !== apiKeyQuery || previous.accountQuery !== accountQuery;
    textFilters.current = { userQuery, apiKeyQuery, accountQuery };
    if (!typing) {
      prepareQuery();
      return;
    }
    const timer = window.setTimeout(prepareQuery, 180);
    return () => window.clearTimeout(timer);
  }, [prepareQuery, userQuery, apiKeyQuery, accountQuery]);

  const currentQuery = readyQuery?.filters === requestedFilters ? readyQuery : null;
  useEffect(() => {
    if (!currentQuery) return;
    const controller = new AbortController();
    void getUsageReport(currentQuery.params, controller.signal)
      .then((result) => {
        if (!controller.signal.aborted) setReportResult({ group: currentQuery.filters.group_id, report: result });
      })
      .catch((error: Error) => { if (!controller.signal.aborted) onNotify(normalizeErrorMessage(error.message), 'error'); })
      .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [currentQuery, onNotify]);

  const rowView = activeTab === 'ranking' ? null : activeTab;
  const rowKey = currentQuery && rowView ? JSON.stringify([currentQuery.filters, rowView, page, pageSize]) : null;
  useEffect(() => {
    if (!currentQuery || !rowView || !rowKey) {
      setLoadingRows(false);
      return;
    }
    const controller = new AbortController();
    setLoadingRows(true);
    void getUsagePage(currentQuery.params, rowView, page, pageSize, controller.signal)
      .then((result) => { if (!controller.signal.aborted) setPageRows({ key: rowKey, items: result.items }); })
      .catch((error: Error) => {
        if (!controller.signal.aborted) {
          setPageRows((previous) => previous?.key === rowKey ? previous : { key: rowKey, items: [] });
          onNotify(normalizeErrorMessage(error.message), 'error');
        }
      })
      .finally(() => { if (!controller.signal.aborted) setLoadingRows(false); });
    return () => controller.abort();
  }, [currentQuery, rowView, rowKey, page, pageSize, onNotify]);

  async function openUserBillingModal(tenantId: string, username: string, email?: string) {
    if (!isAdmin || !tenantId) return;
    setUserBillingModal({
      tenantId,
      username,
      email,
      loading: true,
      records: [],
    });
    try {
      const detail = await getTenantDetail(tenantId);
      setUserBillingModal({
        tenantId,
        username: detail.user?.username || username,
        email: detail.user?.email || email,
        balanceNanoCny: detail.user?.balance_nano_cny,
        loading: false,
        records: detail.recharge_records ?? [],
      });
    } catch (e) {
      setUserBillingModal((prev) => (prev ? { ...prev, loading: false } : null));
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  const handleSelectPreset = (p: Exclude<PresetRange, 'custom'>) => {
    const b = computePresetBounds(p);
    setDraftStartDate(toDateInputVal(b.start));
    setDraftEndDate(toDateInputVal(b.end));
    setPreset(p);
    setAppliedCustom(null);
    if (p === '7d' || p === '14d' || p === '30d' || p === 'this_month' || p === 'last_month') {
      setGranularity('day');
    } else {
      setGranularity('hour');
    }
    setRangeOpen(false);
  };

  const handleApplyCustomDates = () => {
    if (!draftStartDate || !draftEndDate) return;
    const s = new Date(`${draftStartDate}T00:00:00+08:00`);
    const e = new Date(`${draftEndDate}T23:59:59.999+08:00`);
    if (s > e) {
      onNotify('开始日期不能晚于结束日期', 'error');
      return;
    }
    setAppliedCustom({ startDate: draftStartDate, endDate: draftEndDate });
    setPreset('custom');
    const diffDays = (e.getTime() - s.getTime()) / (24 * 3600_000);
    setGranularity(diffDays > 7 ? 'day' : 'hour');
    setRangeOpen(false);
  };

  const hasActiveFilters = Boolean(
    userQuery.trim() ||
      apiKeyQuery.trim() ||
      modelFilter !== 'all' ||
      groupFilter !== 'all' ||
      accountQuery.trim() ||
      statusFilter !== 'all' ||
      requestTypeFilter !== 'all' ||
      billingTypeFilter !== 'all' ||
      protocolFilter !== 'all' ||
      execPathFilter !== 'all',
  );

  const resetFilters = () => {
    setUserQuery('');
    setApiKeyQuery('');
    setModelFilter('all');
    setSelectedGroup({ value: 'all', label: '全部分组' });
    setAccountQuery('');
    setStatusFilter('all');
    setRequestTypeFilter('all');
    setBillingTypeFilter('all');
    setProtocolFilter('all');
    setExecPathFilter('all');
  };

  const summary = report?.summary;
  const showAdminScopeCols = isAdmin && scope === 'all';
  const showUpstreamCosts = showAdminScopeCols && !hideCosts;
  const totalRecords = activeTab === 'details' ? (summary?.detail_count ?? 0) : (summary?.error_count ?? 0);
  const { totalPages, safePage } = pageBounds(totalRecords, page, pageSize);
  const rowReady = rowKey !== null && pageRows?.key === rowKey;
  const activeLoading = activeTab === 'ranking' ? loading && !report : !rowReady;
  const refreshBusy = loading || loadingRows || !currentQuery;
  const pagedItems = rowReady ? pageRows.items : [];

  useEffect(() => {
    if (summary && page > totalPages) setPage(totalPages);
  }, [summary, page, totalPages]);

  useEffect(() => {
    if (!showAdminScopeCols && activeTab === 'ranking') {
      setActiveTab('details');
      setPage(1);
    }
  }, [activeTab, showAdminScopeCols]);

  const modelOptions = useMemo(() => {
    const models = report?.filter_options?.models ?? [];
    const list = new Set<string>(models);
    if (modelFilter !== 'all') list.add(modelFilter);
    return [
      { value: 'all', label: '全部模型' },
      ...Array.from(list)
        .sort()
        .map((m) => ({ value: m, label: m })),
    ];
  }, [report?.filter_options?.models, modelFilter]);

  const groupOptions = useMemo(() => {
    const groups = report?.filter_options?.groups ?? [];
    const options = [
      { value: 'all', label: '全部分组' },
      { value: 'self_account', label: '自建账号' },
      { value: 'reward', label: '签到奖励' },
      ...groups.filter((g) => g.id !== 'self_account' && g.id !== 'reward').map((g) => ({ value: g.id, label: g.name })),
    ];
    if (!options.some((option) => option.value === selectedGroup.value)) {
      options.push(selectedGroup);
    }
    return options.map(option => ({
      ...option,
      label: !option.label.trim() || (option.label === option.value && /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/i.test(option.value))
        ? '历史分组' : option.label,
    }));
  }, [report?.filter_options?.groups, selectedGroup]);

  const sortedUserRanking = useMemo(() => {
    const rows = [...(report?.by_user ?? [])];
    rows.sort((a, b) => {
      if (userRankMetric === 'tokens') return b.tokens - a.tokens;
      if (userRankMetric === 'requests') return b.requests - a.requests;
      return b.actual_cost_nano_cny - a.actual_cost_nano_cny;
    });
    return rows;
  }, [report?.by_user, userRankMetric]);

  return (
    <div className="space-y-5">
      {/* Header + Scope Toggle */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            使用记录与计费分析
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            {isAdmin
              ? '查看并按用户、密钥、模型、分组、渠道与计费维度深度排查全站调用'
              : '查看和分析你的 API 用量热力图、分布情况及每笔请求的完整计费计算公式'}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {isAdmin && (
            <SegmentedControl
              layoutId="usage-scope-seg"
              size="sm"
              value={scope}
              onChange={(v) => setScope(v as 'self' | 'all')}
              options={[
                { value: 'all', label: '全站记录' },
                { value: 'self', label: '仅自己' },
              ]}
            />
          )}
          <button
            type="button"
            onClick={prepareQuery}
            disabled={refreshBusy}
            aria-busy={refreshBusy}
            className="btn-secondary inline-flex h-9 items-center px-3.5 text-xs leading-none"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${refreshBusy ? 'motion-safe:animate-spin' : ''}`} aria-hidden="true" />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {/* Filter Console Card matching Ref Images 2 & 3 */}
      <div className="surface-card space-y-3.5 rounded-2xl p-4 sm:p-5">
        {/* Top Time Range & Granularity Row */}
        <div className="flex flex-wrap items-center gap-2.5">
          <div ref={rangePopoverRef} className="relative">
            <button
              type="button"
              onClick={() => setRangeOpen((v) => !v)}
              className={`inline-flex h-9 items-center gap-2 rounded-xl border px-3 text-xs font-medium transition ${
                rangeOpen
                  ? 'border-emerald-500/60 bg-emerald-500/8 text-neutral-900 dark:text-white'
                  : 'border-neutral-200/90 bg-[#F1F2F4] text-neutral-800 hover:border-neutral-300 dark:border-white/10 dark:bg-[#18181B] dark:text-neutral-100 dark:hover:border-white/20'
              }`}
            >
              <Calendar className="h-3.5 w-3.5 text-neutral-400" />
              <span className="font-mono-num">{effectiveRangeLabel}</span>
              <ChevronDown
                className={`h-3.5 w-3.5 text-neutral-400 transition-transform ${rangeOpen ? 'rotate-180' : ''}`}
              />
            </button>

            {rangeOpen && (
              <div className="absolute top-full left-0 z-40 mt-2 w-[310px] rounded-2xl border border-neutral-200/90 bg-white/98 p-3.5 shadow-2xl shadow-black/15 backdrop-blur-xl sm:w-[340px] dark:border-white/12 dark:bg-[#161821]/98 dark:shadow-black/70">
                <div className="grid grid-cols-2 gap-1.5">
                  {RANGE_PRESETS.map((item) => {
                    const active = preset === item.value;
                    return (
                      <button
                        key={item.value}
                        type="button"
                        onClick={() => handleSelectPreset(item.value)}
                        className={`h-9 rounded-xl px-3 text-xs font-medium transition ${
                          active
                            ? 'bg-emerald-500/15 font-semibold text-emerald-700 ring-1 ring-emerald-500/35 dark:bg-emerald-500/20 dark:text-emerald-300'
                            : 'text-neutral-600 hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-300 dark:hover:bg-white/6 dark:hover:text-white'
                        }`}
                      >
                        {item.label}
                      </button>
                    );
                  })}
                </div>

                <div className="mt-3 border-t border-neutral-200/80 pt-3 dark:border-white/10">
                  <div className="mb-1.5 grid grid-cols-[1fr_auto_1fr] items-center gap-2 text-[11px] text-neutral-400">
                    <span>开始日期</span>
                    <span />
                    <span>结束日期</span>
                  </div>
                  <div className="grid grid-cols-[1fr_auto_1fr] items-center gap-2">
                    <DatePicker value={draftStartDate} onChange={setDraftStartDate} />
                    <span className="text-xs text-neutral-400">→</span>
                    <DatePicker value={draftEndDate} onChange={setDraftEndDate} />
                  </div>
                  <div className="mt-3 flex justify-end">
                    <button
                      type="button"
                      onClick={handleApplyCustomDates}
                      className="inline-flex h-8 items-center rounded-xl bg-emerald-600 px-4 text-xs font-semibold text-white transition hover:bg-emerald-500"
                    >
                      应用
                    </button>
                  </div>
                </div>
              </div>
            )}
          </div>

          <SegmentedControl
            layoutId="usage-granularity-seg"
            size="sm"
            value={granularity}
            onChange={(v) => setGranularity(v as 'hour' | 'day')}
            options={[
              { value: 'hour', label: '按小时' },
              { value: 'day', label: '按天' },
            ]}
          />

          <span className="inline-flex items-center gap-1.5 text-[11px] text-neutral-400">
            <Info className="h-3.5 w-3.5 shrink-0" />
            筛选条件作用于下方全部统计、图表与明细
          </span>
        </div>

        {/* Main Filter Row (matching Figure 2) */}
        <div
          className={`grid grid-cols-2 gap-2.5 [&>*]:min-w-0 ${
            showAdminScopeCols ? 'lg:grid-cols-[1fr_1fr_1fr_1fr_auto]' : 'lg:grid-cols-[1fr_1fr_1fr_auto]'
          }`}
        >
          {showAdminScopeCols && (
            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                用户
              </label>
              <FormInput
                value={userQuery}
                onChange={(e) => setUserQuery(e.target.value)}
                placeholder="按邮箱或用户名搜索用户..."
                className="input-field h-9 text-xs"
              />
            </div>
          )}

          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
              API 密钥
            </label>
            <FormInput
              value={apiKeyQuery}
              onChange={(e) => setApiKeyQuery(e.target.value)}
              placeholder="按名称搜索 API 密钥..."
              className="input-field h-9 text-xs"
            />
          </div>

          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
              模型
            </label>
            <Select
              size="sm"
              searchable
              menuMinWidth={240}
              value={modelFilter}
              onChange={setModelFilter}
              options={modelOptions}
            />
          </div>

          <div>
            <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
              分组
            </label>
            <Select
              size="sm"
              searchable
              menuMinWidth={200}
              value={groupFilter}
              onChange={(value) => {
                const option = groupOptions.find((group) => group.value === value);
                if (option && value !== groupFilter) {
                  setSelectedGroup(option);
                  setModelFilter('all');
                }
              }}
              options={groupOptions}
            />
          </div>

          <div className={`flex items-end gap-1.5 ${showAdminScopeCols ? 'col-span-2 lg:col-span-1' : ''}`}>
            <button
              type="button"
              onClick={() => setShowMoreFilters((v) => !v)}
              className="btn-secondary h-9 gap-1.5 px-3 text-xs"
            >
              <SlidersHorizontal className="h-3.5 w-3.5 text-neutral-400" />
              <span>更多筛选</span>
              {showMoreFilters ? (
                <ChevronUp className="h-3.5 w-3.5 text-neutral-400" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5 text-neutral-400" />
              )}
            </button>
            {hasActiveFilters && (
              <Tooltip content="重置全部筛选">
                <button
                  type="button"
                  onClick={resetFilters}
                  className="btn-secondary h-9 px-2.5 text-xs text-neutral-500"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                </button>
              </Tooltip>
            )}
          </div>
        </div>

        {/* Expanded Detailed Filters Row */}
        {showMoreFilters && (
          <div
            className="grid grid-cols-2 gap-2.5 border-t border-dashed border-neutral-200/80 pt-3 lg:grid-cols-6 dark:border-white/10 [&>*]:min-w-0"
          >
            {showAdminScopeCols && (
              <div>
                <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                  渠道账户
                </label>
                <FormInput
                  value={accountQuery}
                  onChange={(e) => setAccountQuery(e.target.value)}
                  placeholder="按名称搜索渠道..."
                  className="input-field h-9 text-xs"
                />
              </div>
            )}

            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                状态
              </label>
              <Select
                size="sm"
                value={statusFilter}
                onChange={(v) => setStatusFilter(v as typeof statusFilter)}
                options={[
                  { value: 'all', label: '全部状态' },
                  { value: 'ok', label: '仅成功 (2xx/3xx)' },
                  { value: 'err', label: '仅异常 (4xx/5xx)' },
                ]}
              />
            </div>

            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                请求类别
              </label>
              <Select
                size="sm"
                value={requestTypeFilter}
                onChange={(v) => setRequestTypeFilter(v as typeof requestTypeFilter)}
                options={[
                  { value: 'all', label: '全部请求' },
                  { value: 'chat', label: '文本对话' },
                  { value: 'image', label: '图像生成' },
                ]}
              />
            </div>

            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                计费类型
              </label>
              <Select
                size="sm"
                value={billingTypeFilter}
                onChange={(v) => setBillingTypeFilter(v as typeof billingTypeFilter)}
                options={[
                  { value: 'all', label: '全部计费类型' },
                  { value: 'token', label: '按 Token 计费' },
                  { value: 'image', label: '按张 / 分辨率计费' },
                ]}
              />
            </div>

            <div>
              <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                接入协议
              </label>
              <Select
                size="sm"
                value={protocolFilter}
                onChange={setProtocolFilter}
                options={[
                  { value: 'all', label: '全部协议' },
                  { value: 'open_ai_chat', label: 'OpenAI Chat' },
                  { value: 'open_ai_responses', label: 'OpenAI Responses' },
                  { value: 'anthropic_messages', label: 'Claude Messages' },
                  { value: 'gemini_gen_ai', label: 'Gemini GenAI' },
                  { value: 'open_ai_image', label: 'OpenAI Image' },
                ]}
              />
            </div>

            {showAdminScopeCols && (
              <div>
                <label className="mb-1 block text-[11px] font-medium text-neutral-500 dark:text-neutral-400">
                  执行路径
                </label>
                <Select
                  size="sm"
                  value={execPathFilter}
                  onChange={(v) => setExecPathFilter(v as typeof execPathFilter)}
                  options={[
                    { value: 'all', label: '全部路径' },
                    { value: 'fast_path', label: '直通 FastPath' },
                    { value: 'ir_path', label: '跨协议 IR 转译' },
                  ]}
                />
              </div>
            )}
          </div>
        )}
      </div>

      {/* 4 Top KPI Summary Cards */}
      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 xl:grid-cols-4">
        <div className="surface-card rounded-2xl p-3.5 sm:p-5">
          <div className="flex items-center justify-between text-xs text-neutral-500 dark:text-neutral-400">
            <span>请求总数</span>
            <Activity className="h-4 w-4 text-emerald-500" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-neutral-900 dark:text-neutral-50">
            {summary?.total_requests ?? '—'}
          </div>
          <div className="mt-1 text-[11px] text-neutral-400">当前筛选范围内</div>
        </div>

        <div className="surface-card rounded-2xl p-3.5 sm:p-5">
          <div className="flex items-center justify-between text-xs text-neutral-500 dark:text-neutral-400">
            <span>总 Token</span>
            <Layers className="h-4 w-4 text-cyan-500" />
          </div>
          <div className="font-mono-num mt-2 text-lg font-bold text-neutral-900 sm:text-2xl dark:text-neutral-50">
            {summary ? formatCompactTokens(summary.total_tokens) : '—'}
          </div>
          {summary && <div className="font-mono-num mt-1 flex flex-wrap gap-x-2 gap-y-0.5 text-[11px] text-neutral-400">
            <span className="whitespace-nowrap">输入 {formatCompactTokens(summary.input_tokens)}</span>
            <span className="whitespace-nowrap">输出 {formatCompactTokens(summary.output_tokens)}</span>
            <span className="whitespace-nowrap">缓存 {formatCompactTokens(summary.cache_read_tokens)}</span>
          </div>}
        </div>

        <div className="surface-card rounded-2xl p-3.5 sm:p-5">
          <div className="flex items-center justify-between text-xs text-neutral-500 dark:text-neutral-400">
            <span>实际消费</span>
            <Coins className="h-4 w-4 text-amber-500" />
          </div>
          <div className="font-mono-num mt-2 text-lg font-bold text-emerald-600 sm:text-2xl dark:text-emerald-400">
            {summary ? formatCnyShort(summary.actual_cost_nano_cny) : '—'}
          </div>
          {summary && <div className="font-mono-num mt-1 truncate text-[11px] text-neutral-400">
            标准原价{' '}
            <span className="line-through">
              {formatCnyShort(summary.standard_cost_nano_cny)}
            </span>
          </div>}
        </div>

        <div className="surface-card rounded-2xl p-3.5 sm:p-5">
          <div className="flex items-center justify-between text-xs text-neutral-500 dark:text-neutral-400">
            <span>平均延迟 / 缓存命中</span>
            <Clock className="h-4 w-4 text-indigo-500" />
          </div>
          <div className="font-mono-num mt-2 text-2xl font-bold text-neutral-900 dark:text-neutral-50">
            {formatDuration(summary?.avg_duration_ms)}
          </div>
          {summary && <div className="font-mono-num mt-1 text-[11px] text-neutral-400">
            首字 {formatDuration(summary.avg_ttft_ms)} · 缓存命中率{' '}
            {formatPercent(summary.avg_cache_hit_rate)}
          </div>}
        </div>
      </div>

      {/* 7x52 Blue Tile Usage Heatmap Card */}
      <UsageHeatmapCard
        cells={report?.heatmap ?? []}
        ticks={report?.heatmap_ticks ?? []}
        tickTimes={report?.heatmap_tick_times ?? []}
        series={report?.series ?? []}
        metric={heatmapMetric}
        onMetricChange={setHeatmapMetric}
        loading={loading}
      />

      {/* Distribution Cards (Endpoint Distribution removed; User Leaderboard moved to tab inside detail card) */}
      <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
        <DimensionCard
          title="模型分布"
          items={report?.by_model ?? []}
          labelKey="model"
          metric={modelMetric}
          onMetricChange={setModelMetric}
        />
        <DimensionCard
          title="分组使用分布"
          items={report?.by_group ?? []}
          labelKey="group_name"
          metric={groupMetric}
          onMetricChange={setGroupMetric}
        />
      </div>

      {/* Detailed Usage Records, Error Requests & Admin User Leaderboard Tabs */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/80 px-5 dark:border-white/8">
          <div className="flex items-center gap-6">
            <button
              type="button"
              onClick={() => {
                setActiveTab('details');
                setPage(1);
                if (statusFilter === 'err') setStatusFilter('all');
              }}
              className={`relative flex items-center gap-2 py-3.5 text-xs font-semibold transition ${
                activeTab === 'details'
                  ? 'text-teal-600 dark:text-teal-400'
                  : 'text-neutral-500 hover:text-neutral-800 dark:text-neutral-400 dark:hover:text-neutral-200'
              }`}
            >
              <FileText className="h-3.5 w-3.5" />
              <span>用量明细</span>
              {activeTab === 'details' && (
                <span className="absolute right-0 bottom-0 left-0 h-0.5 rounded-full bg-teal-500" />
              )}
            </button>
            <button
              type="button"
              onClick={() => {
                setActiveTab('errors');
                setPage(1);
                if (statusFilter === 'ok') setStatusFilter('all');
              }}
              className={`relative flex items-center gap-2 py-3.5 text-xs font-semibold transition ${
                activeTab === 'errors'
                  ? 'text-rose-600 dark:text-rose-400'
                  : 'text-neutral-500 hover:text-neutral-800 dark:text-neutral-400 dark:hover:text-neutral-200'
              }`}
            >
              <AlertTriangle className="h-3.5 w-3.5" />
              <span>错误请求</span>
              {activeTab === 'errors' && (
                <span className="absolute right-0 bottom-0 left-0 h-0.5 rounded-full bg-rose-500" />
              )}
            </button>
            {showAdminScopeCols && (
              <button
                type="button"
                onClick={() => setActiveTab('ranking')}
                className={`relative flex items-center gap-2 py-3.5 text-xs font-semibold transition ${
                  activeTab === 'ranking'
                    ? 'text-emerald-600 dark:text-emerald-400'
                    : 'text-neutral-500 hover:text-neutral-800 dark:text-neutral-400 dark:hover:text-neutral-200'
                }`}
              >
                <Crown className="h-3.5 w-3.5" />
                <span>用户排行</span>
                {sortedUserRanking.length > 0 && (
                  <span className="font-mono-num rounded-full bg-emerald-500/12 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:text-emerald-300">
                    {sortedUserRanking.length}
                  </span>
                )}
                {activeTab === 'ranking' && (
                  <span className="absolute right-0 bottom-0 left-0 h-0.5 rounded-full bg-emerald-500" />
                )}
              </button>
            )}
          </div>
          <div className="ml-auto flex flex-wrap items-center gap-x-3 gap-y-1 py-2 text-[11px] text-neutral-400">
            {showAdminScopeCols && activeTab === 'details' && (
              <button type="button" aria-pressed={hideCosts} className="btn-secondary h-7 px-2 text-[11px]" onClick={() => {
                localStorage.setItem('refract.usage.hide-upstream-costs', String(!hideCosts));
                setHideCosts(!hideCosts);
              }}>
                {hideCosts ? <Eye className="h-3 w-3" /> : <EyeOff className="h-3 w-3" />}
                {hideCosts ? '显示成本' : '隐藏成本'}
              </button>
            )}
            {activeLoading
              ? (activeTab === 'ranking' ? '正在加载排行…' : '正在同步明细…')
              : activeTab === 'details'
                ? '悬停「TOKEN」或「费用」即可查看完整拆解与计算方式'
                : activeTab === 'errors'
                  ? '点击详情查看原因与实际计费情况'
                  : '按当前筛选范围内消费与用量排序 · 点击用户可直接下钻'}
          </div>
        </div>

        {activeLoading ? (
          <LoadingSkeleton layout="table" label="正在加载使用记录" />
        ) : activeTab === 'details' ? (
          <>
            <div className="hidden overflow-x-auto md:block">
              <table className="w-full text-left text-[11px]">
                <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[10px] uppercase tracking-wider text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                  <tr>
                    {showAdminScopeCols && (
                      <th className="whitespace-nowrap px-2 py-2.5 font-medium">用户</th>
                    )}
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">API 密钥</th>
                    {showAdminScopeCols && (
                      <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">账户</th>
                    )}
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">模型</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">推理强度</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">分组</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">类型</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">TOKEN</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">费用</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">延迟</th>
                    <th className="whitespace-nowrap px-2 py-2.5 font-medium">时间</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {pagedItems.length === 0 ? (
                    <tr>
                      <td
                        colSpan={showAdminScopeCols ? 11 : 9}
                        className="px-5 py-12 text-center text-neutral-400"
                      >
                        当前筛选条件与时间范围内暂无正常计费记录
                      </td>
                    </tr>
                  ) : (
                    pagedItems.map((item) => {
                      const cacheWriteTotal =
                        item.cache_write_5m_tokens + item.cache_write_1h_tokens;
                      const totalCache = item.cache_read_tokens + cacheWriteTotal;
                      const webSearchCalls = item.web_search_calls ?? 0;
                      const webSearchCostNano = item.web_search_cost_nano_cny ?? 0;
                      const nativeWebRequest = item.request_mode === 'native_search' || item.request_mode === 'native_fetch';
                      const webCallLabel = item.request_mode === 'native_fetch' ? '网页读取' : '联网搜索';
                      const hasUserOverride = item.user_multiplier_bps !== 10000;
                      const effectiveMulBps = hasUserOverride
                        ? item.user_multiplier_bps
                        : item.group_multiplier_bps;
                      const modeLabel = formatRequestModeLabel(item);
                      const effortLabel = formatReasoningEffortLabel(item.reasoning_effort);
                      return (
                        <tr
                          key={item.id}
                          className="transition-colors hover:bg-neutral-50 dark:hover:bg-white/3"
                        >
                          {showAdminScopeCols && (
                            <td className="whitespace-nowrap px-2 py-2">
                              <Tooltip content={item.email || item.username || '-'}>
                                <button
                                  type="button"
                                  onClick={() =>
                                    item.tenant_id &&
                                    void openUserBillingModal(
                                      item.tenant_id,
                                      item.username || item.email || item.tenant_id,
                                      item.email,
                                    )
                                  }
                                  className="block max-w-[132px] truncate text-left font-medium text-teal-600 transition hover:text-teal-500 hover:underline dark:text-teal-400 dark:hover:text-teal-300"
                                >
                                  {item.email || item.username || '-'}
                                </button>
                              </Tooltip>
                            </td>
                          )}
                          <td className="whitespace-nowrap px-1.5 py-2">
                            {item.api_key_name && item.api_key_name.length > 18 ? (
                              <Tooltip content={item.api_key_name}>
                                <span className="font-mono-num inline-block max-w-[140px] truncate align-middle text-[11px] font-medium text-neutral-700 dark:text-neutral-200">
                                  {item.api_key_name}
                                </span>
                              </Tooltip>
                            ) : (
                              <span className="font-mono-num whitespace-nowrap text-[11px] font-medium text-neutral-700 dark:text-neutral-200">
                                {item.api_key_name || '-'}
                              </span>
                            )}
                          </td>
                          {showAdminScopeCols && (
                            <td className="whitespace-nowrap px-1.5 py-2">
                              {item.account_name && item.account_name.length > 14 ? (
                                <Tooltip content={item.account_name}>
                                  <span className="inline-block max-w-[106px] truncate align-middle text-[11px] font-medium text-neutral-800 dark:text-neutral-100">
                                    {item.account_name}
                                  </span>
                                </Tooltip>
                              ) : (
                                <span className="whitespace-nowrap text-[11px] font-medium text-neutral-800 dark:text-neutral-100">
                                  {item.account_name || '-'}
                                </span>
                              )}
                            </td>
                          )}
                          <td className="whitespace-nowrap px-1.5 py-2">
                            {item.model.length > 26 ? (
                              <Tooltip content={item.model}>
                                <span className="inline-flex max-w-[195px] items-center gap-1 font-mono-num text-[11px] font-semibold text-neutral-900 dark:text-neutral-50">
                                  <ModelIcon model={item.model} size={12} />
                                  <span className="truncate">{item.model}</span>
                                </span>
                              </Tooltip>
                            ) : (
                              <span className="inline-flex items-center gap-1 font-mono-num whitespace-nowrap text-[11px] font-semibold text-neutral-900 dark:text-neutral-50">
                                <ModelIcon model={item.model} size={12} />
                                <span>{item.model}</span>
                              </span>
                            )}
                          </td>
                          <td className="whitespace-nowrap px-1.5 py-2">
                            {effortLabel !== '-' ? (
                              <span className="font-mono-num rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-[10px] font-medium text-neutral-700 dark:border-white/10 dark:bg-white/6 dark:text-neutral-200">
                                {effortLabel}
                              </span>
                            ) : (
                              <span className="text-neutral-400">-</span>
                            )}
                          </td>
                          <td className="whitespace-nowrap px-1.5 py-2">
                            <span className="inline-flex w-fit items-center rounded-md bg-indigo-500/12 px-2 py-0.5 text-[10px] font-medium text-indigo-700 dark:text-indigo-300">
                              {item.group_name || '-'}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-1.5 py-2">
                            <span className="rounded-md bg-sky-500/12 px-1.5 py-0.5 text-[10px] font-medium text-sky-700 dark:text-sky-300">
                              {modeLabel}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5">
                            <HoverCard
                              align="left"
                              widthClass="w-64"
                              trigger={
                                item.image_count > 0 ? (
                                  <span className="font-mono-num inline-flex items-center gap-1.5 rounded-md border border-neutral-200/80 bg-neutral-50 px-2 py-1 text-[11px] text-neutral-700 dark:border-white/10 dark:bg-white/5 dark:text-neutral-200">
                                    <ImageIcon className="h-3.5 w-3.5 text-emerald-500" />
                                    {item.image_count} 张图像
                                  </span>
                                ) : (
                                  <div className="font-mono-num inline-flex flex-col gap-0.5 text-[11px] leading-tight">
                                    <div className="flex items-center gap-2">
                                      <span className="inline-flex items-center gap-0.5 text-neutral-800 dark:text-neutral-100">
                                        <ArrowDown className="h-3 w-3 text-emerald-500" />
                                        {item.uncached_input_tokens.toLocaleString()}
                                      </span>
                                      <span className="inline-flex items-center gap-0.5 text-neutral-800 dark:text-neutral-100">
                                        <ArrowUp className="h-3 w-3 text-indigo-400" />
                                        {item.output_tokens.toLocaleString()}
                                      </span>
                                    </div>
                                    {totalCache > 0 && (
                                      <div className="flex flex-wrap items-center gap-2 text-[10px] leading-tight">
                                        {item.cache_read_tokens > 0 && (
                                          <span className="inline-flex items-center gap-0.5 text-sky-600 dark:text-sky-400">
                                            <Database className="h-3 w-3" />
                                            {formatCompactTokens(item.cache_read_tokens)}
                                          </span>
                                        )}
                                        {cacheWriteTotal > 0 && (
                                          <span className="inline-flex items-center gap-0.5 text-amber-600 dark:text-amber-400">
                                            <FilePenLine className="h-3 w-3" />
                                            {formatCompactTokens(cacheWriteTotal)}
                                            {item.cache_write_1h_tokens > 0 && (
                                              <span className="rounded bg-amber-500/15 px-1 py-px text-[9px] font-semibold text-amber-600 dark:text-amber-400">
                                                1h
                                              </span>
                                            )}
                                          </span>
                                        )}
                                      </div>
                                    )}
                                    {webSearchCalls > 0 && (
                                      <div className="inline-flex items-center gap-1 text-[10px] text-emerald-600 dark:text-emerald-400">
                                        <Globe className="h-3 w-3" />
                                        <span>{webCallLabel} {webSearchCalls} 次</span>
                                      </div>
                                    )}
                                  </div>
                                )
                              }
                            >
                              <div className="space-y-1.5 text-[11px]">
                                <div className="border-b border-neutral-200/80 pb-1 font-semibold dark:border-white/10">
                                  用量拆解{totalCache > 0 ? `（缓存命中 ${formatPercent(item.cache_hit_rate)}）` : ''}
                                </div>
                                <div className="flex justify-between">
                                  <span className="text-neutral-400">未缓存输入</span>
                                  <span className="font-mono-num">
                                    {item.uncached_input_tokens.toLocaleString()}
                                  </span>
                                </div>
                                {item.cache_read_tokens > 0 && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">缓存命中读</span>
                                    <span className="font-mono-num text-sky-500">
                                      {item.cache_read_tokens.toLocaleString()}
                                    </span>
                                  </div>
                                )}
                                {item.cache_write_5m_tokens > 0 && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">5m 缓存创建</span>
                                    <span className="font-mono-num text-amber-500">
                                      {item.cache_write_5m_tokens.toLocaleString()}
                                    </span>
                                  </div>
                                )}
                                {item.cache_write_1h_tokens > 0 && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">1h 缓存创建</span>
                                    <span className="font-mono-num text-amber-500">
                                      {item.cache_write_1h_tokens.toLocaleString()}
                                    </span>
                                  </div>
                                )}
                                <div className="flex justify-between">
                                  <span className="text-neutral-400">输出 / 思考链</span>
                                  <span className="font-mono-num">
                                    {item.output_tokens.toLocaleString()} /{' '}
                                    {item.reasoning_tokens.toLocaleString()}
                                  </span>
                                </div>
                                {item.image_count > 0 && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">生成图片</span>
                                    <span className="font-mono-num">{item.image_count} 张</span>
                                  </div>
                                )}
                                {webSearchCalls > 0 && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">{webCallLabel}</span>
                                    <span className="font-mono-num text-emerald-500">
                                      {webSearchCalls} 次
                                    </span>
                                  </div>
                                )}
                              </div>
                            </HoverCard>
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5">
                            <HoverCard
                              align="right"
                              widthClass="w-72"
                              trigger={
                                <div className="font-mono-num inline-flex flex-col text-left leading-tight">
                                  {item.is_self_account ? (
                                    <div className="inline-flex items-center gap-1">
                                      <span className="rounded bg-cyan-500/12 px-1.5 py-0.5 text-[10px] font-medium text-cyan-600 dark:text-cyan-400">
                                        自建账号
                                      </span>
                                      <span className="text-[11px] font-semibold text-neutral-500 dark:text-neutral-400">
                                        {formatCny(0, 2)}
                                      </span>
                                    </div>
                                  ) : (
                                    <>
                                      <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                        {formatCny(item.cost_nano_cny, 6)}
                                      </span>
                                      {showUpstreamCosts && item.upstream_cost_nano_cny !== undefined && (
                                        <span className="text-[10px] text-neutral-400 dark:text-neutral-500">
                                          {item.a6_cost_pending ? '成本待对账' : `成本 ${formatCny(item.upstream_cost_nano_cny, 6)}`}
                                        </span>
                                      )}
                                    </>
                                  )}
                                </div>
                              }
                            >
                              <div className="space-y-1.5 text-[11px]">
                                <div className="border-b border-neutral-200/80 pb-1 font-semibold dark:border-white/10">
                                  {item.is_self_account ? '自建账号直连免计费' : '计费计算方式'}
                                </div>
                                {!item.is_self_account && item.billing_type !== 'image' && !nativeWebRequest && (
                                  <div className="space-y-1 rounded-lg bg-neutral-100 px-2.5 py-1.5 dark:bg-white/5">
                                    {[
                                      { label: '输入单价', original: item.input_original_unit_price_per_m_nano_cny, actual: item.input_unit_price_per_m_nano_cny },
                                      { label: '输出单价', original: item.output_original_unit_price_per_m_nano_cny, actual: item.output_unit_price_per_m_nano_cny },
                                    ].map(({ label, original, actual }) => (
                                      <div key={label} className="flex justify-between gap-3">
                                        <span className="shrink-0">{label}</span>
                                        <PriceComparison original={original} current={actual} originalDisplay={item.original_price_display} unit="/M" tone="neutral" />
                                      </div>
                                    ))}
                                  </div>
                                )}
                                {!nativeWebRequest && (
                                  <>
                                    <div className="flex justify-between">
                                      <span className="text-neutral-400">标准输入费</span>
                                      <span className="font-mono-num">{formatCny(item.input_cost_nano_cny, 6)}</span>
                                    </div>
                                    <div className="flex justify-between">
                                      <span className="text-neutral-400">缓存读 / 写费</span>
                                      <span className="font-mono-num">
                                        {formatCny(item.cache_read_cost_nano_cny, 6)} / {formatCny(item.cache_write_cost_nano_cny, 6)}
                                      </span>
                                    </div>
                                    <div className="flex justify-between">
                                      <span className="text-neutral-400">输出 / 生图费</span>
                                      <span className="font-mono-num">{formatCny(item.output_cost_nano_cny + item.image_cost_nano_cny, 6)}</span>
                                    </div>
                                  </>
                                )}
                                {webSearchCalls > 0 && (
                                  <div className="flex justify-between gap-3">
                                    <span className="text-neutral-400">
                                      {webCallLabel}费
                                    </span>
                                    <span className="font-mono-num text-emerald-500">
                                      {!nativeWebRequest && webSearchCostNano === 0
                                        ? "无额外按次费用"
                                        : `${formatCny(webSearchCostNano / webSearchCalls, 6)} × ${webSearchCalls} 次`}
                                    </span>
                                  </div>
                                )}
                                {item.billing_service_tier && (
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">计费档位</span>
                                    <span className="font-mono-num uppercase">
                                      {item.billing_service_tier === 'priority' || item.billing_service_tier === 'fast' ? 'Fast' : item.billing_service_tier === 'ultrafast' ? 'Ultra Fast' : item.billing_service_tier} · {formatMultiplier(item.service_tier_multiplier_bps ?? 10000)}
                                    </span>
                                  </div>
                                )}
                                <div className="border-t border-neutral-200/70 pt-1 dark:border-white/8">
                                  <div className="flex justify-between">
                                    <span className="text-neutral-400">计费基数合计</span>
                                    <span className="font-mono-num">
                                      {formatCny(item.base_cost_nano_cny, 6)}
                                    </span>
                                  </div>
                                  <div className="flex justify-between gap-3">
                                    <span className="text-neutral-400">生效倍率</span>
                                    <span className="font-mono-num text-right">
                                      {hasUserOverride ? (
                                        <>
                                          <span className="text-neutral-400 line-through">
                                            {formatMultiplier(item.group_multiplier_bps)}
                                          </span>{' '}
                                          <span className="text-emerald-600 dark:text-emerald-400">
                                            {formatMultiplier(effectiveMulBps)}
                                          </span>
                                        </>
                                      ) : (
                                        <>{formatMultiplier(item.group_multiplier_bps)}</>
                                      )}
                                    </span>
                                  </div>
                                  {showUpstreamCosts && item.upstream_cost_nano_cny !== undefined && (
                                    <div className="flex justify-between">
                                      <span className="text-neutral-400">上游成本 / 毛利</span>
                                      <span className="font-mono-num">
                                        {item.a6_cost_pending ? '待对账' : `${formatCny(item.upstream_cost_nano_cny, 6)} / ${formatCny(item.profit_nano_cny ?? 0, 6)}`}
                                      </span>
                                    </div>
                                  )}
                                  <div className="mt-1 flex justify-between font-semibold text-emerald-600 dark:text-emerald-400">
                                    <span>最终扣款</span>
                                    <span className="font-mono-num">
                                      {formatCny(item.cost_nano_cny, 6)}
                                    </span>
                                  </div>
                                </div>
                              </div>
                            </HoverCard>
                          </td>
                          <td className="font-mono-num whitespace-nowrap px-1.5 py-2 text-[10.5px] leading-tight">
                            <div className="grid grid-cols-[2.15rem_auto] gap-x-1.5">
                              <span className="text-neutral-400">首字</span>
                              <span
                                className={
                                  item.ttft_ms != null && item.ttft_ms >= 15000
                                    ? 'font-semibold text-amber-500 dark:text-amber-400'
                                    : 'text-neutral-700 dark:text-neutral-200'
                                }
                              >
                                {formatLatencyFigure(item.ttft_ms)}
                              </span>
                              <span className="text-neutral-400">耗时</span>
                              <span className="text-emerald-600 dark:text-emerald-400">
                                {formatLatencyFigure(item.total_duration_ms)}
                              </span>
                              <span className="text-neutral-400">速率</span>
                              <span className="text-violet-500 dark:text-violet-300">
                                {item.tps > 0 ? `${item.tps.toFixed(1)} tok/s` : '-'}
                              </span>
                            </div>
                          </td>
                          <td className="font-mono-num whitespace-nowrap px-2 py-2 text-[10.5px] leading-tight text-neutral-500 dark:text-neutral-400">
                            <div>
                              {new Date(item.created_at).toLocaleDateString('zh-CN', {
                                month: '2-digit',
                                day: '2-digit',
                              })}
                            </div>
                            <div className="text-[10px] text-neutral-400">
                              {new Date(item.created_at).toLocaleTimeString('zh-CN', {
                                hour: '2-digit',
                                minute: '2-digit',
                                second: '2-digit',
                                hour12: false,
                              })}
                            </div>
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>

            {/* Mobile Compact Rows (Succeeded) */}
            <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
              {pagedItems.length === 0 ? (
                <div className="px-4 py-10 text-center text-xs text-neutral-400">
                  当前筛选条件与时间范围内暂无正常计费记录
                </div>
              ) : (
                pagedItems.map((item) => {
                  const totalCache =
                    item.cache_read_tokens +
                    item.cache_write_5m_tokens +
                    item.cache_write_1h_tokens;
                  const webCalls = item.web_search_calls ?? 0;
                  const nativeWebRequest = item.request_mode === 'native_search' || item.request_mode === 'native_fetch';
                  return (
                    <div key={item.id} className="space-y-1.5 p-3.5 text-xs">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <ModelIcon model={item.model} size={13} />
                            <span className="font-mono-num truncate font-semibold text-neutral-900 dark:text-neutral-50">
                              {item.model}
                            </span>
                            {showAdminScopeCols && (item.email || item.username) && (
                              <button
                                type="button"
                                onClick={() =>
                                  item.tenant_id &&
                                  void openUserBillingModal(
                                    item.tenant_id,
                                    item.username || item.email || item.tenant_id,
                                    item.email,
                                  )
                                }
                                className="truncate text-[10px] text-teal-500 underline"
                              >
                                {item.email || item.username}
                              </button>
                            )}
                          </div>
                          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-[10px]">
                            <span className="rounded border border-neutral-200/80 bg-neutral-50 px-1.5 py-0.5 text-neutral-700 dark:border-white/10 dark:bg-white/6 dark:text-neutral-200">
                              {item.group_name || '-'}
                            </span>
                            <span className="rounded bg-sky-500/12 px-1.5 py-0.5 text-sky-700 dark:text-sky-300">
                              {formatRequestModeLabel(item)}
                            </span>
                            {item.reasoning_effort && (
                              <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                                {formatReasoningEffortLabel(item.reasoning_effort)}
                              </span>
                            )}
                            <span className="font-mono-num text-neutral-500 dark:text-neutral-400">
                              {item.image_count > 0
                                ? `${item.image_count} 张图像`
                                : nativeWebRequest && webCalls > 0
                                  ? `${formatCny((item.web_search_cost_nano_cny ?? 0) / webCalls, 6)} × ${webCalls} 次`
                                  : `↓${item.uncached_input_tokens} ↑${item.output_tokens} · 缓存${formatCompactTokens(totalCache)}`}
                            </span>
                          </div>
                        </div>
                        <div className="shrink-0 text-right">
                          <div className="font-mono-num font-semibold text-emerald-600 dark:text-emerald-400">
                            {formatCny(item.cost_nano_cny, 6)}
                          </div>
                          {showUpstreamCosts && !item.is_self_account && item.upstream_cost_nano_cny !== undefined && (
                            <div className="font-mono-num mt-0.5 text-[10px] text-neutral-400">
                              {item.a6_cost_pending ? '成本待对账' : `成本 ${formatCny(item.upstream_cost_nano_cny, 6)}`}
                            </div>
                          )}
                          <div className="font-mono-num mt-0.5 text-[10px] text-neutral-400">
                            {formatLatencyFigure(item.ttft_ms)} / {formatLatencyFigure(item.total_duration_ms)}
                          </div>
                        </div>
                      </div>
                      <div className="font-mono-num flex items-center justify-between text-[10px] text-neutral-400">
                        <span>{item.api_key_name || '-'}</span>
                        <span>
                          {new Date(item.created_at).toLocaleString('zh-CN', {
                            month: '2-digit',
                            day: '2-digit',
                            hour: '2-digit',
                            minute: '2-digit',
                          })}
                        </span>
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </>
        ) : activeTab === 'errors' ? (
          <>
            {/* Error Requests Table (zero-cost) */}
            <div className="hidden overflow-x-auto md:block">
              <table className="w-full text-left text-[11px]">
                <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[10px] uppercase tracking-wider text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
                  <tr>
                    {showAdminScopeCols && (
                      <th className="whitespace-nowrap px-2 py-2.5 font-medium">用户</th>
                    )}
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">API 密钥</th>
                    {showAdminScopeCols && (
                      <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">账户</th>
                    )}
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">模型</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">分组</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">类型</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">状态码</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">原因说明</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">耗时</th>
                    <th className="whitespace-nowrap px-1.5 py-2.5 font-medium">时间</th>
                    <th className="whitespace-nowrap px-2 py-2.5 text-right font-medium">操作</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {pagedItems.length === 0 ? (
                    <tr>
                      <td
                        colSpan={showAdminScopeCols ? 11 : 9}
                        className="px-5 py-12 text-center text-neutral-400"
                      >
                        当前筛选条件与时间范围内暂无错误请求
                      </td>
                    </tr>
                  ) : (
                    pagedItems.map((item) => {
                      const catLabel =
                        ERROR_CATEGORY_LABELS[item.error_category || 'other'] || '请求异常';
                      return (
                        <tr
                          key={item.id}
                          onClick={() => setSelectedError(item)}
                          className="cursor-pointer transition-colors hover:bg-rose-500/[0.04]"
                        >
                          {showAdminScopeCols && (
                            <td
                              className="whitespace-nowrap px-2.5 py-2.5"
                              onClick={(e) => e.stopPropagation()}
                            >
                              <button
                                type="button"
                                onClick={() =>
                                  item.tenant_id &&
                                  void openUserBillingModal(
                                    item.tenant_id,
                                    item.username || item.email || item.tenant_id,
                                    item.email,
                                  )
                                }
                                className="block max-w-[116px] truncate text-left font-medium text-teal-600 transition hover:underline dark:text-teal-400"
                              >
                                {item.email || item.username || '-'}
                              </button>
                            </td>
                          )}
                          <td className="font-mono-num whitespace-nowrap px-1.5 py-2 text-[11px] text-neutral-600 dark:text-neutral-300">
                            {item.api_key_name && item.api_key_name.length > 18 ? (
                              <Tooltip content={item.api_key_name}>
                                <span className="inline-block max-w-[140px] truncate align-middle">
                                  {item.api_key_name}
                                </span>
                              </Tooltip>
                            ) : (
                              <span>{item.api_key_name || '-'}</span>
                            )}
                          </td>
                          {showAdminScopeCols && (
                            <td className="whitespace-nowrap px-1.5 py-2 text-[11px] text-neutral-700 dark:text-neutral-200">
                              {item.account_name && item.account_name.length > 14 ? (
                                <Tooltip content={item.account_name}>
                                  <span className="inline-block max-w-[106px] truncate align-middle">
                                    {item.account_name}
                                  </span>
                                </Tooltip>
                              ) : (
                                <span>{item.account_name || '-'}</span>
                              )}
                            </td>
                          )}
                          <td className="whitespace-nowrap px-1.5 py-2">
                            {item.model.length > 24 ? (
                              <Tooltip content={item.model}>
                                <span className="inline-flex max-w-[180px] items-center gap-1 font-mono-num text-[11px] font-semibold text-neutral-900 dark:text-neutral-50">
                                  <ModelIcon model={item.model} size={12} />
                                  <span className="truncate">{item.model}</span>
                                </span>
                              </Tooltip>
                            ) : (
                              <span className="inline-flex items-center gap-1 font-mono-num whitespace-nowrap text-[11px] font-semibold text-neutral-900 dark:text-neutral-50">
                                <ModelIcon model={item.model} size={12} />
                                <span>{item.model}</span>
                              </span>
                            )}
                          </td>
                          <td className="whitespace-nowrap px-1.5 py-2">
                            <span className="inline-flex w-fit items-center rounded-md bg-indigo-500/12 px-2 py-0.5 text-[10px] font-medium text-indigo-700 dark:text-indigo-300">
                              {item.group_name || '-'}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5">
                            <span className="rounded-md bg-sky-500/12 px-1.5 py-0.5 text-[10px] font-medium text-sky-700 dark:text-sky-300">
                              {formatRequestModeLabel(item)}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5">
                            <span className="font-mono-num inline-flex items-center gap-1 rounded-md bg-rose-500/12 px-1.5 py-0.5 text-[10px] font-semibold text-rose-600 dark:text-rose-300">
                              {item.error_category === 'route_failover' ? '主备切换' : item.status_code}
                            </span>
                          </td>
                          <td className="max-w-[180px] space-y-0.5 px-2 py-2.5">
                            <div className="flex items-center gap-1.5">
                              <span className="shrink-0 rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] font-medium text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                                {catLabel}
                              </span>
                              <span className="truncate text-[11px] text-neutral-600 dark:text-neutral-300">
                                {item.user_error_message || '请求未成功，本次未产生扣费'}
                              </span>
                            </div>
                            <ErrorAvailability item={item} />
                          </td>
                          <td className="font-mono-num whitespace-nowrap px-2 py-2.5 text-[10.5px] text-neutral-500">
                            {formatLatencyFigure(item.total_duration_ms)}
                          </td>
                          <td className="font-mono-num whitespace-nowrap px-2 py-2.5 text-[10.5px] text-neutral-500 dark:text-neutral-400">
                            {new Date(item.created_at).toLocaleString('zh-CN', {
                              month: '2-digit',
                              day: '2-digit',
                              hour: '2-digit',
                              minute: '2-digit',
                              second: '2-digit',
                              hour12: false,
                            })}
                          </td>
                          <td className="whitespace-nowrap px-2.5 py-2.5 text-right">
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                setSelectedError(item);
                              }}
                              className="btn-secondary h-6.5 px-2 text-[10.5px]"
                            >
                              详情
                            </button>
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>

            {/* Mobile Error Rows */}
            <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
              {pagedItems.length === 0 ? (
                <div className="px-4 py-10 text-center text-xs text-neutral-400">
                  当前筛选条件与时间范围内暂无错误请求
                </div>
              ) : (
                pagedItems.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => setSelectedError(item)}
                    className="block w-full min-w-0 space-y-2 p-3.5 text-left text-xs transition hover:bg-rose-500/[0.04]"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <span className="inline-flex min-w-0 items-start gap-1.5 font-mono-num font-semibold text-neutral-900 dark:text-neutral-50">
                        <ModelIcon model={item.model} size={13} />
                        <span className="[overflow-wrap:anywhere]">{item.model}</span>
                      </span>
                      <span className="font-mono-num shrink-0 rounded bg-rose-500/12 px-1.5 py-0.5 text-[10px] font-semibold text-rose-600 dark:text-rose-300">
                        {item.error_category === 'route_failover' ? '主备切换' : `HTTP ${item.status_code} · ${item.cost_nano_cny > 0 ? formatCny(item.cost_nano_cny, 6) : '不计费'}`}
                      </span>
                    </div>
                    <div className="flex flex-wrap gap-x-2 gap-y-1 text-[11px] text-neutral-500 dark:text-neutral-400">
                      <span>{ERROR_CATEGORY_LABELS[item.error_category || 'other'] || '请求异常'}</span>
                      {item.group_name && <span className="[overflow-wrap:anywhere]">{item.group_name}</span>}
                      <span>{formatRequestModeLabel(item)}</span>
                      <span>{formatLatencyFigure(item.total_duration_ms)}</span>
                    </div>
                    <ErrorAvailability item={item} />
                    <div className="leading-relaxed text-neutral-700 [overflow-wrap:anywhere] dark:text-neutral-200">
                      {item.user_error_message || '请求未成功，点击查看详情'}
                    </div>
                    <div className="flex flex-wrap justify-between gap-x-2 gap-y-1 text-[11px] text-neutral-500 dark:text-neutral-400">
                      <time dateTime={item.created_at} className="font-mono-num">
                        {new Date(item.created_at).toLocaleString('zh-CN', { hour12: false })}
                      </time>
                      <span className="font-medium text-teal-600 dark:text-teal-400">详情</span>
                    </div>
                    {(item.api_key_name || (showAdminScopeCols && (item.username || item.email || item.account_name))) && (
                      <div className="flex flex-wrap gap-x-2 gap-y-1 text-[11px] text-neutral-500 [overflow-wrap:anywhere] dark:text-neutral-400">
                        {item.api_key_name && <span>密钥 {item.api_key_name}</span>}
                        {showAdminScopeCols && (item.email || item.username) && <span>{item.email || item.username}</span>}
                        {showAdminScopeCols && item.account_name && <span>{item.account_name}</span>}
                      </div>
                    )}
                  </button>
                ))
              )}
            </div>
          </>
        ) : (
          <div className="p-5">
            <UserLeaderboardCard
              embedded
              users={sortedUserRanking}
              metric={userRankMetric}
              onMetricChange={setUserRankMetric}
              activeUserQuery={userQuery}
              onFilterUser={(uname) => {
                setUserQuery((prev) => (prev === uname ? '' : uname));
                setActiveTab('details');
              }}
            />
          </div>
        )}

        {activeTab !== 'ranking' && totalRecords > 0 && (
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={totalRecords}
            unitLabel="条记录"
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => {
              setPageSize(n);
              setPage(1);
            }}
          />
        )}
      </div>

      {/* Error Request Detail Dialog (LinkSyncx-style sanitized user view + admin upstream diagnostics) */}
      <Dialog
        open={Boolean(selectedError && activeTab === 'errors' && pagedItems.some((item) => item.id === selectedError.id))}
        onClose={() => setSelectedError(null)}
        title={
          selectedError?.error_category === 'route_failover'
            ? '主备切换详情'
            : selectedError?.status_code === 499 ? '请求取消详情 · HTTP 499' : selectedError
            ? `错误请求详情 · HTTP ${selectedError.status_code}`
            : '错误请求详情'
        }
        description={selectedError?.error_category === 'route_failover'
          ? `${selectedError.model} · 切换记录不单独计费`
          : selectedError ? `${selectedError.model} · ${selectedError.cost_nano_cny > 0 ? `已计费 ${formatCny(selectedError.cost_nano_cny, 6)}` : '本次未产生扣费'}` : undefined}
        maxWidthClass="max-w-2xl"
      >
        {selectedError && (
          <div className="space-y-4 text-xs">
            <div className="grid min-w-0 grid-cols-2 gap-3 rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 [overflow-wrap:anywhere] sm:grid-cols-3 dark:border-white/10 dark:bg-white/[0.03]">
              {selectedError.error_category !== 'route_failover' && <div>
                <div className="text-[10px] text-neutral-400">返回状态码</div>
                <div className="font-mono-num mt-0.5 font-semibold text-rose-600 dark:text-rose-400">
                  HTTP {selectedError.status_code}
                </div>
              </div>}
              <div>
                <div className="text-[10px] text-neutral-400">异常归类</div>
                <div className="mt-0.5 font-medium text-neutral-800 dark:text-neutral-200">
                  {ERROR_CATEGORY_LABELS[selectedError.error_category || 'other'] || '请求异常'}
                </div>
                <ErrorAvailability item={selectedError} />
              </div>
              <div>
                <div className="text-[10px] text-neutral-400">计费状态</div>
                <div className="font-mono-num mt-0.5 font-medium text-emerald-600 dark:text-emerald-400">
                  {selectedError.cost_nano_cny > 0 ? `已计费 ${formatCny(selectedError.cost_nano_cny, 6)}` : '未扣费 (¥0.00)'}
                </div>
              </div>
              <div>
                <div className="text-[10px] text-neutral-400">模型 / 分组</div>
                <div className="font-mono-num mt-0.5 text-neutral-800 dark:text-neutral-200">
                  {selectedError.model} · {selectedError.group_name || '-'}
                </div>
              </div>
              <div>
                <div className="text-[10px] text-neutral-400">请求类型 / 耗时</div>
                <div className="font-mono-num mt-0.5 text-neutral-800 dark:text-neutral-200">
                  {formatRequestModeLabel(selectedError)} · {formatLatencyFigure(selectedError.total_duration_ms)}
                </div>
                {selectedError.reasoning_effort && (
                  <div className="mt-1 text-[11px] text-neutral-500 dark:text-neutral-400">
                    推理强度 <span className="font-mono-num">{formatReasoningEffortLabel(selectedError.reasoning_effort)}</span>
                  </div>
                )}
              </div>
              <div>
                <div className="text-[10px] text-neutral-400">请求时间</div>
                <div className="font-mono-num mt-0.5 text-neutral-800 dark:text-neutral-200">
                  {new Date(selectedError.created_at).toLocaleString('zh-CN', { hour12: false })}
                </div>
              </div>
            </div>

            {failoverDetail ? (
              <div className="space-y-2.5 rounded-xl border border-amber-500/25 bg-amber-500/[0.05] p-3.5">
                <div className="break-words font-semibold text-neutral-800 dark:text-neutral-100">
                  已尝试备用渠道「{failoverDetail.backup}」
                </div>
                <ul className="divide-y divide-neutral-200/80 dark:divide-white/10">
                  {failoverDetail.channels.map(({ channel, reason, attempted }, index) => (
                    <li key={`${channel}-${index}`} className="space-y-1 py-2.5 last:pb-0">
                      <div className="flex flex-wrap items-baseline gap-2">
                        <span className="break-words font-medium text-amber-700 dark:text-amber-300">{channel}</span>
                        {typeof attempted === 'boolean' && (
                          <span className="text-neutral-500 dark:text-neutral-400">{attempted ? '调用失败' : '本次未发送'}</span>
                        )}
                      </div>
                      <p className="leading-relaxed [overflow-wrap:anywhere] text-neutral-700 dark:text-neutral-200">
                        {reason.replace(/\s*(?:<!doctype html|<html)[\s\S]*/i, ' 上游返回了 HTML 错误页')}
                      </p>
                    </li>
                  ))}
                </ul>
              </div>
            ) : <div className="space-y-1.5 rounded-xl border border-rose-500/25 bg-rose-500/[0.06] p-3.5">
              <div className="font-semibold text-rose-700 dark:text-rose-300">
                原因说明
              </div>
              <p className="leading-relaxed text-neutral-700 dark:text-neutral-200">
                {(selectedError.status_code === 499 && '客户端已断开连接或取消生成')
                  || (selectedError.error_category === 'route_failover' && selectedError.upstream_error_message)
                  || selectedError.user_error_message || '当前请求处理失败，未产生扣费，请稍后重试。'}
              </p>
              {!isAdmin && selectedError.user_error_original && (
                <div className="mt-3 space-y-1.5 border-t border-rose-500/15 pt-2.5">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-neutral-600 dark:text-neutral-400">
                    <span className="font-medium">错误原文</span>
                    <span className="font-mono-num rounded-md border border-rose-500/25 px-1.5 py-0.5 text-rose-700 dark:text-rose-300">HTTP {selectedError.status_code}</span>
                  </div>
                  <pre className="max-h-48 overflow-y-auto whitespace-pre-wrap rounded-lg border border-neutral-200/80 bg-white/75 px-3 py-2 font-mono text-[11px] leading-relaxed text-neutral-800 [overflow-wrap:anywhere] dark:border-white/10 dark:bg-black/25 dark:text-neutral-200">
                    {JSON.stringify(selectedError.user_error_original, null, 2)}
                  </pre>
                </div>
              )}
            </div>}

            {isAdmin && selectedError.error_category !== 'route_failover' && (
              <div className="space-y-2.5 rounded-xl border border-amber-500/25 bg-amber-500/[0.05] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-amber-700 dark:text-amber-300">
                    {selectedError.status_code === 499 ? '管理员请求诊断信息' : '管理员上游诊断信息'}
                  </span>
                  <div className="font-mono-num flex min-w-0 flex-wrap items-center gap-2 text-[11px] text-neutral-500 [overflow-wrap:anywhere]">
                    {selectedError.account_name && (
                      <span>渠道：{selectedError.account_name}</span>
                    )}
                    {selectedError.status_code === 499 ? <span>客户端取消 · HTTP 499</span> : selectedError.upstream_status_code != null && <span>上游状态 HTTP {selectedError.upstream_status_code}</span>}
                  </div>
                </div>
                {selectedError.upstream_error_message && (
                  <div className="rounded-lg border border-neutral-200/80 bg-white/80 px-3 py-2 font-mono text-[11px] text-neutral-800 [overflow-wrap:anywhere] dark:border-white/10 dark:bg-black/30 dark:text-neutral-200">
                    {selectedError.upstream_error_message}
                  </div>
                )}
                {selectedError.upstream_error_detail && (
                  <pre className="max-h-48 overflow-y-auto whitespace-pre-wrap rounded-lg border border-neutral-200/80 bg-neutral-900 p-3 font-mono text-[11px] text-neutral-100 [overflow-wrap:anywhere] dark:border-white/10">
                    {selectedError.upstream_error_detail}
                  </pre>
                )}
              </div>
            )}

            <div className="flex justify-end pt-1">
              <button
                type="button"
                onClick={() => setSelectedError(null)}
                className="btn-primary h-9 px-4 text-xs"
              >
                关闭
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {/* Admin Clickable User Recharge & Redeem History Dialog */}
      <Dialog
        open={Boolean(userBillingModal)}
        onClose={() => setUserBillingModal(null)}
        title={
          userBillingModal
            ? `用户充值与兑换记录 · ${userBillingModal.username}`
            : '用户充值记录'
        }
        description={
          userBillingModal?.email
            ? `${userBillingModal.email}${
                userBillingModal.balanceNanoCny !== undefined
                  ? ` · 当前余额 ${formatCnyShort(userBillingModal.balanceNanoCny)}`
                  : ''
              }`
            : undefined
        }
        maxWidthClass="max-w-xl"
      >
        {userBillingModal && (
          <div className="space-y-4 text-xs">
            {userBillingModal.loading ? (
              <LoadingSkeleton layout="dialog" label="正在加载用户充值与兑换明细" />
            ) : userBillingModal.records.length === 0 ? (
              <div className="rounded-xl border border-neutral-200/80 py-8 text-center text-neutral-400 dark:border-white/10">
                暂无充值或兑换记录
              </div>
            ) : (
              <div className="max-h-[52vh] space-y-2 overflow-y-auto pr-1">
                {userBillingModal.records.map((entry) => {
                  const isPos = entry.delta_nano_cny >= 0;
                  return (
                    <div
                      key={entry.id}
                      className="flex items-center justify-between gap-3 rounded-xl border border-neutral-200/80 bg-neutral-50/70 px-3.5 py-2.5 dark:border-white/8 dark:bg-white/[0.03]"
                    >
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="rounded-md bg-teal-500/12 px-2 py-0.5 text-[10px] font-medium text-teal-700 dark:text-teal-300">
                            {LEDGER_KIND_LABELS[entry.kind] || entry.kind}
                          </span>
                          <span className="truncate font-medium text-neutral-800 dark:text-neutral-200">
                            {entry.reason || '-'}
                          </span>
                        </div>
                        <div className="font-mono-num mt-1 text-[10px] text-neutral-400">
                          {new Date(entry.created_at).toLocaleString('zh-CN', { hour12: false })}
                          {` · 变动后余额 ${formatCnyShort(entry.balance_after_nano_cny)}`}
                        </div>
                      </div>
                      <div
                        className={`font-mono-num shrink-0 text-sm font-bold ${
                          isPos
                            ? 'text-emerald-600 dark:text-emerald-400'
                            : 'text-amber-600 dark:text-amber-400'
                        }`}
                      >
                        {isPos ? `+${formatCnyShort(entry.delta_nano_cny)}` : formatCnyShort(entry.delta_nano_cny)}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            <div className="flex items-center justify-between gap-2 pt-1">
              <button
                type="button"
                onClick={() => {
                  const target = userBillingModal.email || userBillingModal.username;
                  setUserQuery(target);
                  setUserBillingModal(null);
                }}
                className="btn-secondary h-9 px-3 text-xs"
              >
                仅筛选该用户记录
              </button>
              <button
                type="button"
                onClick={() => setUserBillingModal(null)}
                className="btn-primary h-9 px-4 text-xs"
              >
                关闭
              </button>
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}

const HEATMAP_LEVEL_CLASSES = [
  'bg-neutral-200/75 dark:bg-white/[0.06]',
  'bg-blue-500/25 dark:bg-[#173663]',
  'bg-blue-500/50 dark:bg-[#1d4b94]',
  'bg-blue-600/75 dark:bg-[#2362c7]',
  'bg-blue-600 dark:bg-[#2b7bff]',
] as const;

const trendTokenSegments = [
  { key: 'cache_read_tokens', name: '缓存读取', color: 'var(--color-emerald-500)' },
  { key: 'input_tokens', name: '输入', color: 'var(--color-amber-500)' },
  { key: 'output_tokens', name: '输出', color: 'var(--color-sky-500)' },
  { key: 'cache_write_tokens', name: '缓存写入', color: 'var(--color-violet-500)' },
] as const;

function UsageTrendChart({ series, metric, loading }: {
  series: UsageSeriesPoint[];
  metric: 'tokens' | 'requests' | 'cost';
  loading: boolean;
}) {
  const segments = metric === 'tokens' ? trendTokenSegments : metric === 'requests'
    ? [{ key: 'requests', name: '请求', color: '#3b82f6' }] as const
    : [{ key: 'actual_cost_cny', name: '费用', color: '#0d9488' }] as const;
  const totals = segments.map(({ key }) => series.reduce((sum, point) => sum + point[key], 0));
  const total = totals.reduce((sum, value) => sum + value, 0);
  const cacheInput = totals[0] + (totals[1] ?? 0) + (totals[3] ?? 0);
  const format = (value: number) => metric === 'cost' ? `¥${value.toLocaleString('zh-CN', { maximumFractionDigits: 6 })}` : formatCompactTokens(value);
  const labelSteps = Math.max(1, Math.ceil(series.length / 8));
  const dayBoundaries = series.filter((point, i) => i === 0 || point.label.slice(0, 5) !== series[i - 1].label.slice(0, 5));
  const showDayBoundaries = dayBoundaries.length <= 8;
  const firstLabels = new Set(dayBoundaries.map((point) => point.label));
  const axisTicks = series.filter((point, i) => i % labelSteps === 0 || (showDayBoundaries && firstLabels.has(point.label))).map((point) => point.label);
  if (loading) return <LoadingSkeleton layout="dialog" label="正在加载用量趋势" />;
  if (!series.length) return <div className="grid h-44 place-items-center text-xs text-neutral-500">所选时间范围内暂无统计样本</div>;
  return (
    <>
      <div className="mb-2 flex flex-wrap gap-3 text-xs text-neutral-500 dark:text-neutral-400">
        <span>合计 <strong className="font-mono-num text-neutral-900 dark:text-neutral-50">{format(total)}</strong></span>
        {metric === 'tokens' && <span>缓存命中率 {cacheInput > 0 ? formatPercent(totals[0] / cacheInput) : '—'}</span>}
      </div>
      <div className="mb-3 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-neutral-600 dark:text-neutral-300">
        {segments.map(({ key, name, color }, index) => (
          <span key={key} className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-[2px]" style={{ backgroundColor: color }} />
            {name} <span className="font-mono-num">{format(totals[index])}</span>
          </span>
        ))}
      </div>
      <div className="h-56 w-full text-neutral-500 dark:text-neutral-400">
        <ResponsiveContainer width="100%" height="100%">
          <BarChart data={series} margin={{ top: 4, right: 4, bottom: 0, left: 0 }} barCategoryGap="16%">
            <CartesianGrid vertical={false} stroke="currentColor" strokeOpacity={0.18} />
            <XAxis dataKey="label" ticks={axisTicks} interval="preserveStartEnd" tickFormatter={(label: string) =>
              label.length > 5 && !firstLabels.has(label) ? label.slice(6) : label
            } tickLine={false} axisLine={false} minTickGap={24} tick={{ fill: 'currentColor', fontSize: 10 }} />
            <YAxis width={55} tickLine={false} axisLine={false} tickFormatter={format} allowDecimals={metric === 'cost'} tick={{ fill: 'currentColor', fontSize: 10 }} />
            <ChartTooltip
              cursor={{ fill: 'currentColor', opacity: 0.09 }}
              content={({ active, payload, label }) => {
                const point = payload?.[0]?.payload as UsageSeriesPoint | undefined;
                if (!active || !point) return null;
                const inputs = point.cache_read_tokens + point.input_tokens + point.cache_write_tokens;
                const timestamp = point.start_at ? new Date(point.start_at).toLocaleString('sv-SE', { timeZone: USAGE_TIMEZONE }).slice(0, 16) : label;
                return (
                  <ChartTooltipPanel
                    title={timestamp}
                    rows={segments.map(({ key, name, color }) => ({ id: key, label: name, value: format(point[key]), color }))}
                    footer={metric === 'tokens' ? <>
                      <div>合计 {format(point.total_tokens)}</div>
                      <div>缓存命中率 {inputs > 0 ? formatPercent(point.cache_read_tokens / inputs) : '—'}</div>
                    </> : undefined}
                  />
                );
              }}
            />
            {segments.map(({ key, name, color }) => (
              <Bar key={key} dataKey={key} name={name} fill={color} stackId="usage" maxBarSize={50} isAnimationActive={false} />
            ))}
          </BarChart>
        </ResponsiveContainer>
      </div>
    </>
  );
}

function tileValue(cell: UsageHeatmapCell, metric: 'tokens' | 'requests' | 'cost'): number {
  if (metric === 'requests') return cell.requests;
  if (metric === 'cost') return cell.actual_cost_nano_cny;
  return cell.tokens;
}

function tileLevel(val: number, maxVal: number): number {
  if (val <= 0 || maxVal <= 0) return 0;
  const ratio = val / maxVal;
  if (ratio >= 0.72) return 4;
  if (ratio >= 0.45) return 3;
  if (ratio >= 0.2) return 2;
  return 1;
}

function heatmapDayFormatter(now: number) {
  const today = dayFormat.format(now);
  const yesterday = dayFormat.format(now - 86_400_000);
  const dayBeforeYesterday = dayFormat.format(now - 172_800_000);
  return (date: number) => {
    const day = dayFormat.format(date);
    if (day === today) return '今天';
    if (day === yesterday) return '昨天';
    if (day === dayBeforeYesterday) return '前天';
    return day.slice(0, 4) === today.slice(0, 4) ? day.slice(5) : day;
  };
}

function heatmapRangeLabel(cell: UsageHeatmapCell, relativeDay: (date: number) => string) {
  const start = Date.parse(cell.start_at ?? '');
  const end = Date.parse(cell.end_at ?? '');
  if (!Number.isFinite(start) || !Number.isFinite(end)) return cell.label;
  const clock = end - start < 60_000 || start % 60_000 >= 1000 || end % 60_000 >= 1000 ? secondFormat : minuteFormat;
  const startDay = relativeDay(start);
  const endDay = relativeDay(end);
  const prefix = startDay === '今天' ? '' : `${startDay} `;
  const endPrefix = endDay === startDay ? '' : `${endDay} `;
  return `${prefix}${clock.format(start)} – ${endPrefix}${clock.format(end)}`;
}

function UsageHeatmapCard({
  cells,
  ticks,
  tickTimes,
  series,
  metric,
  onMetricChange,
  loading,
}: {
  cells: UsageHeatmapCell[];
  ticks: string[];
  tickTimes: string[];
  series: UsageSeriesPoint[];
  metric: 'tokens' | 'requests' | 'cost';
  onMetricChange: (m: 'tokens' | 'requests' | 'cost') => void;
  loading: boolean;
}) {
  const [view, setView] = useState<'heatmap' | 'trend'>('heatmap');
  const [hovered, setHovered] = useState<{ cell: UsageHeatmapCell; rect: DOMRect } | null>(null);
  const relativeDay = heatmapDayFormatter(Date.now());
  const displayTicks = tickTimes.length ? [...new Set(tickTimes)].map((iso) => {
    const at = Date.parse(iso);
    const day = relativeDay(at);
    return day === '今天' ? minuteFormat.format(at) : `${day} ${minuteFormat.format(at)}`;
  }) : ticks;
  const maxVal = useMemo(
    () => cells.reduce((mx, c) => Math.max(mx, tileValue(c, metric)), 0),
    [cells, metric],
  );

  // Keep the seven-row layout when the chosen range needs fewer than 364 slots.
  const displayCells = useMemo(() => {
    if (cells.length === 0) return [];
    if (cells.length === 364) return cells;
    const cols = Math.max(1, Math.ceil(cells.length / 7));
    const padded = [...cells];
    while (padded.length < cols * 7) {
      padded.push({
        key: `pad-${padded.length}`,
        date: '',
        label: '-',
        requests: 0,
        tokens: 0,
        actual_cost_nano_cny: 0,
        actual_cost_cny: 0,
      });
    }
    return padded;
  }, [cells]);

  return (
    <div className="surface-card rounded-2xl p-5">
      <div className="mb-3.5 flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex items-baseline gap-2"><h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">{view === 'heatmap' ? '用量热力图' : '用量趋势'}</h3><span className="text-[11px] text-neutral-500">北京时间</span></div>

        <div className="flex flex-wrap gap-2">
          <SegmentedControl
            size="sm"
            value={view}
            onChange={(v) => { setHovered(null); setView(v as typeof view); }}
            options={[{ value: 'heatmap', label: '热力图' }, { value: 'trend', label: '堆叠柱状图' }]}
          />
          <SegmentedControl
          layoutId="usage-heatmap-metric"
          size="sm"
          value={metric}
          onChange={(v) => onMetricChange(v as typeof metric)}
          options={[
            { value: 'tokens', label: 'Token' },
            { value: 'requests', label: '请求' },
            { value: 'cost', label: '费用' },
          ]}
          />
        </div>
      </div>

      {view === 'trend' ? (
        <UsageTrendChart series={series} metric={metric} loading={loading} />
      ) : displayCells.length === 0 && loading ? (
        <LoadingSkeleton layout="dialog" label="正在生成用量热力图" />
      ) : displayCells.length === 0 ? (
        <div className="flex h-36 items-center justify-center rounded-xl border border-dashed border-neutral-200 text-xs text-neutral-400 dark:border-white/10">
          所选时间范围内暂无统计样本
        </div>
      ) : (
        <div className="pb-0.5">
          <div className="min-w-0">
            <div className="grid grid-cols-[repeat(auto-fill,minmax(7px,1fr))] gap-[3px] sm:grid-flow-col sm:grid-cols-none sm:grid-rows-7 sm:gap-[4px]">
              {displayCells.map((cell) => {
                const isPad = !cell.date && cell.key.startsWith('pad-');
                if (isPad) {
                  return <div key={cell.key} className="hidden aspect-square w-full sm:block" />;
                }
                const lvl = tileLevel(tileValue(cell, metric), maxVal);
                return (
                  <button
                    key={cell.key}
                    type="button"
                    aria-label={heatmapRangeLabel(cell, relativeDay)}
                    onMouseEnter={(e) =>
                      setHovered({ cell, rect: e.currentTarget.getBoundingClientRect() })
                    }
                    onMouseLeave={() =>
                      setHovered((cur) => (cur?.cell.key === cell.key ? null : cur))
                    }
                    onFocus={(e) =>
                      setHovered({ cell, rect: e.currentTarget.getBoundingClientRect() })
                    }
                    onClick={(e) => setHovered({ cell, rect: e.currentTarget.getBoundingClientRect() })}
                    onBlur={() =>
                      setHovered((cur) => (cur?.cell.key === cell.key ? null : cur))
                    }
                    className={`aspect-square w-full min-w-0 rounded-[3px] transition duration-150 hover:ring-2 hover:ring-blue-400/90 hover:brightness-125 focus-visible:ring-2 focus-visible:ring-blue-400/90 ${HEATMAP_LEVEL_CLASSES[lvl]}`}
                  />
                );
              })}
            </div>

            {displayTicks.length > 0 && (
              <div className="font-mono-num mt-2.5 hidden items-center justify-between gap-2 text-[11px] text-neutral-500 sm:flex">
                {displayTicks.map((tick, idx) => (
                  <span key={`${tick}-${idx}`}>{tick}</span>
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      {hovered &&
        createPortal(
          <div
            className="pointer-events-none fixed z-[9999] w-52 rounded-xl border border-neutral-200/90 bg-white/95 px-3 py-2.5 text-[11px] shadow-2xl backdrop-blur-md dark:border-white/12 dark:bg-[#141418]/95"
            style={{
              left: Math.min(
                Math.max(112, document.documentElement.clientWidth - 112),
                Math.max(112, hovered.rect.left + hovered.rect.width / 2),
              ),
              ...(hovered.rect.top > 130
                ? {
                    top: hovered.rect.top - 10,
                    transform: 'translate(-50%, -100%)',
                  }
                : {
                    top: hovered.rect.bottom + 10,
                    transform: 'translate(-50%, 0)',
                  }),
            }}
          >
            <div className="font-mono-num mb-1.5 border-b border-neutral-200/70 pb-1 font-semibold text-neutral-900 dark:border-white/8 dark:text-neutral-100">
              {heatmapRangeLabel(hovered.cell, relativeDay)}
            </div>
            <div className="space-y-1 text-neutral-600 dark:text-neutral-300">
              <div className="flex items-center justify-between gap-2">
                <span className="text-neutral-400">请求次数</span>
                <span className="font-mono-num font-medium">{hovered.cell.requests} 次</span>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-neutral-400">Token 消耗</span>
                <span className="font-mono-num font-medium">
                  {formatCompactTokens(hovered.cell.tokens)}
                </span>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-neutral-400">实际消费</span>
                <span className="font-mono-num font-semibold text-blue-600 dark:text-blue-400">
                  {formatCnyShort(hovered.cell.actual_cost_nano_cny)}
                </span>
              </div>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}

function UserLeaderboardCard({
  embedded = false,
  users,
  metric,
  onMetricChange,
  activeUserQuery,
  onFilterUser,
}: {
  embedded?: boolean;
  users: UsageUserRankItem[];
  metric: 'cost' | 'tokens' | 'requests';
  onMetricChange: (m: 'cost' | 'tokens' | 'requests') => void;
  activeUserQuery: string;
  onFilterUser: (username: string) => void;
}) {
  const [page, setPage] = useState(1);
  const pageSize = 8;
  const { totalPages, safePage, offset } = pageBounds(users.length, page, pageSize);
  const maxVal = users.reduce((mx, u) => {
    const v =
      metric === 'tokens'
        ? u.tokens
        : metric === 'requests'
          ? u.requests
          : u.actual_cost_nano_cny;
    return Math.max(mx, v);
  }, 0);

  return (
    <div className={embedded ? '' : 'surface-card rounded-2xl p-5'}>
      <div className="mb-4 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Crown className="h-4 w-4 text-amber-500" />
          <div>
            <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
              用户消费排行
            </h3>
            <p className="font-mono-num mt-0.5 text-[11px] text-neutral-400">
              共 {users.length} 位活跃用户 · 点击行可下钻筛选
            </p>
          </div>
        </div>
        <SegmentedControl
          layoutId="usage-user-rank-metric"
          size="sm"
          value={metric}
          onChange={(v) => {
            setPage(1);
            onMetricChange(v as typeof metric);
          }}
          options={[
            { value: 'cost', label: '消费' },
            { value: 'tokens', label: 'Token' },
            { value: 'requests', label: '次数' },
          ]}
        />
      </div>

      {users.length === 0 ? (
        <div className="flex h-44 items-center justify-center rounded-xl border border-dashed border-neutral-200 text-xs text-neutral-400 dark:border-white/10">
          暂无活跃用户统计
        </div>
      ) : (
        <div className="space-y-2.5">
          {users.slice(offset, offset + pageSize).map((u, index) => {
            const idx = offset + index;
            const val =
              metric === 'tokens'
                ? u.tokens
                : metric === 'requests'
                  ? u.requests
                  : u.actual_cost_nano_cny;
            const pct = maxVal > 0 ? (val / maxVal) * 100 : 0;
            const isSelected = activeUserQuery.trim().toLowerCase() === u.username.toLowerCase();
            return (
              <button
                key={u.tenant_id}
                type="button"
                onClick={() => onFilterUser(u.username)}
                className={`block w-full rounded-xl border p-2.5 text-left transition ${
                  isSelected
                    ? 'border-emerald-500/50 bg-emerald-500/10'
                    : 'border-transparent hover:border-neutral-200/80 hover:bg-neutral-50 dark:hover:border-white/10 dark:hover:bg-white/[0.03]'
                }`}
              >
                <div className="flex items-center justify-between gap-2 text-xs">
                  <div className="flex min-w-0 items-center gap-2">
                    <span
                      className={`font-mono-num flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-[10px] font-bold ${
                        idx === 0
                          ? 'bg-amber-500/20 text-amber-600 dark:text-amber-300'
                          : idx === 1
                            ? 'bg-neutral-400/20 text-neutral-700 dark:text-neutral-200'
                            : idx === 2
                              ? 'bg-orange-500/15 text-orange-600 dark:text-orange-300'
                              : 'bg-neutral-200/70 text-neutral-500 dark:bg-white/8 dark:text-neutral-400'
                      }`}
                    >
                      {idx + 1}
                    </span>
                    <div className="min-w-0">
                      <div className="truncate font-semibold text-neutral-800 dark:text-neutral-100">
                        {u.username}
                      </div>
                      <div className="font-mono-num truncate text-[10px] text-neutral-400">
                        {u.requests} 次 · 成功率 {formatPercent(u.success_rate)} ·{' '}
                        {formatCompactTokens(u.tokens)}
                      </div>
                    </div>
                  </div>
                  <div className="font-mono-num shrink-0 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                    {formatCnyShort(u.actual_cost_nano_cny)}
                  </div>
                </div>
                <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-neutral-200/70 dark:bg-white/8">
                  <div
                    className="h-full rounded-full bg-emerald-500"
                    style={{ width: `${Math.max(3, Math.min(100, pct))}%` }}
                  />
                </div>
              </button>
            );
          })}
        </div>
      )}
      <Pagination
        className="mt-4 rounded-xl"
        page={safePage}
        totalPages={totalPages}
        totalItems={users.length}
        unitLabel="位用户"
        onPageChange={setPage}
      />
    </div>
  );
}

function DimensionCard({
  title,
  items,
  labelKey,
  metric,
  onMetricChange,
}: {
  title: string;
  items: UsageDimensionItem[];
  labelKey: 'model' | 'group_name' | 'endpoint';
  metric: 'tokens' | 'cost';
  onMetricChange: (m: 'tokens' | 'cost') => void;
}) {
  const totalMetric = items.reduce(
    (sum, it) => sum + (metric === 'tokens' ? it.tokens : it.actual_cost_nano_cny),
    0,
  );
  const sumTokens = items.reduce((s, it) => s + it.tokens, 0);

  return (
    <div className="surface-card rounded-2xl p-5">
      <div className="mb-4 flex items-center justify-between gap-2">
        <div>
          <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">{title}</h3>
          <p className="font-mono-num mt-0.5 text-[11px] text-neutral-400">
            共 {items.length} 项 · {formatCompactTokens(sumTokens)} Token
          </p>
        </div>
        <SegmentedControl
          layoutId={`dim-seg-${title}`}
          size="sm"
          value={metric}
          onChange={(v) => onMetricChange(v as 'tokens' | 'cost')}
          options={[
            { value: 'tokens', label: '按 Token' },
            { value: 'cost', label: '按实际消费' },
          ]}
        />
      </div>

      {items.length === 0 ? (
        <div className="flex h-44 items-center justify-center rounded-xl border border-dashed border-neutral-200 text-xs text-neutral-400 dark:border-white/10">
          暂无统计样本
        </div>
      ) : (
        <div role="region" aria-label={title} tabIndex={0} className="max-h-80 space-y-3 overflow-y-auto overscroll-y-contain pr-1">
          <div className="sticky top-0 z-10 grid grid-cols-12 bg-white py-1 text-[10px] font-medium text-neutral-500 dark:bg-[#141417] dark:text-neutral-400">
            <span className="col-span-5">名称</span>
            <span className="col-span-2 text-right">请求</span>
            <span className="col-span-2 text-right">Token</span>
            <span className="col-span-3 text-right">实际 / 标准</span>
          </div>
          {items.map((item, idx) => {
            const name = item[labelKey] || '-';
            const val = metric === 'tokens' ? item.tokens : item.actual_cost_nano_cny;
            const pct = totalMetric > 0 ? (val / totalMetric) * 100 : 0;
            return (
              <div key={`${name}-${idx}`} className="space-y-1.5">
                <div className="grid grid-cols-12 items-center text-xs">
                  <span className="font-mono-num col-span-5 truncate font-semibold text-neutral-800 dark:text-neutral-100">
                    {name}
                  </span>
                  <span className="font-mono-num col-span-2 text-right text-neutral-500">
                    {item.requests}
                  </span>
                  <span className="font-mono-num col-span-2 text-right text-neutral-700 dark:text-neutral-200">
                    {formatCompactTokens(item.tokens)}
                  </span>
                  <span className="font-mono-num col-span-3 text-right [overflow-wrap:anywhere]">
                    <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                      {formatCnyShort(item.actual_cost_nano_cny)}
                    </span>
                    <span className="ml-1 text-[10px] text-neutral-400">
                      /{formatCnyShort(item.standard_cost_nano_cny)}
                    </span>
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-neutral-200/70 dark:bg-white/8">
                    <div
                      className="h-full rounded-full bg-emerald-500"
                      style={{ width: `${Math.max(2, Math.min(100, pct))}%` }}
                    />
                  </div>
                  <span className="font-mono-num w-10 text-right text-[10px] text-neutral-400">
                    {pct < 0.1 && pct > 0 ? '<0.1%' : `${pct.toFixed(1)}%`}
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
