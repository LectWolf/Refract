import { paginate } from '../lib/pagination';
import { useEffect, useMemo, useState } from 'react';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import { createPortal } from 'react-dom';
import {
  Ban,
  BarChart3,
  CheckCircle2,
  Coins,
  KeyRound,
  Layers,
  Minus,
  MoreHorizontal,
  Pencil,
  Plus,
  Search,
  Shield,
  Trash2,
} from 'lucide-react';
import { PlatformIcon } from '../components/PlatformIcon';
import { Checkbox } from '../components/ui/Checkbox';
import { Dialog } from '../components/ui/Dialog';
import { Pagination } from '../components/ui/Pagination';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import { Tooltip } from '../components/ui/Tooltip';
import {
  adjustTenantBalance,
  createTenant,
  deleteTenant,
  getTenantDetail,
  normalizeErrorMessage,
  updateTenant,
} from '../lib/api';
import { cnyToNano, formatCnyShort } from '../lib/format';
import type { BalanceLedgerEntry, GroupConfig, TenantRecord } from '../lib/types';
import { FormInput } from '../components/ui/FormField';

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  users: TenantRecord[];
  groups: GroupConfig[];
  onRefresh: () => void;
  onViewUsage: (userQuery: string) => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

const AVATAR_TONES = [
  'bg-emerald-500/18 text-emerald-600 dark:text-emerald-300',
  'bg-sky-500/18 text-sky-600 dark:text-sky-300',
  'bg-indigo-500/18 text-indigo-600 dark:text-indigo-300',
  'bg-amber-500/18 text-amber-600 dark:text-amber-300',
  'bg-cyan-500/18 text-cyan-600 dark:text-cyan-300',
];

function userAvatarMeta(u: TenantRecord) {
  const seed = u.email || u.username || u.id;
  const label = (u.username || u.email || 'U').trim().slice(0, 2).toUpperCase();
  let hash = 0;
  for (let i = 0; i < seed.length; i += 1) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return {
    label,
    tone: AVATAR_TONES[Math.abs(hash) % AVATAR_TONES.length],
  };
}

function formatRelativeTime(iso?: string | null): string {
  if (!iso) return '-';
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return '-';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return '刚刚';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}分钟前`;
  const diffHour = Math.floor(diffMin / 60);
  if (diffHour < 24) return `${diffHour}小时前`;
  const diffDay = Math.floor(diffHour / 24);
  return `${diffDay}天前`;
}

function formatDateSlash(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 10);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}/${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
}

function formatRateNum(bps: number): string {
  return String(Number((bps / 10000).toFixed(4)));
}

function userGroupMultiplier(user: TenantRecord, group: GroupConfig) {
  return user.group_multipliers_bps?.[group.id] ?? user.group_multipliers_bps?.[group.slug];
}

export function UsersPage({ users, groups, onRefresh, onViewUsage, onNotify }: Props) {
  const pending = usePendingDeletions();
  const [query, setQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<'all' | 'active' | 'disabled'>('all');
  const [roleFilter, setRoleFilter] = useState<'all' | 'admin' | 'user'>('all');
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);

  // Create User Dialog
  const [createOpen, setCreateOpen] = useState(false);
  const [username, setUsername] = useState('');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [role, setRole] = useState<'user' | 'admin'>('user');
  const [balance, setBalance] = useState('50');
  const [concurrency, setConcurrency] = useState('10');
  const [note, setNote] = useState('');

  // Row Overflow Menu (Portal)
  const [moreMenu, setMoreMenu] = useState<{ user: TenantRecord; top?: number; bottom?: number; left: number; maxHeight: number } | null>(
    null,
  );

  // Edit User Dialog (basic fields only)
  const [editTarget, setEditTarget] = useState<TenantRecord | null>(null);
  const [editUsername, setEditUsername] = useState('');
  const [editEmail, setEditEmail] = useState('');
  const [editPassword, setEditPassword] = useState('');
  const [editRole, setEditRole] = useState<'user' | 'admin'>('user');
  const [editActive, setEditActive] = useState(true);
  const [editConcurrency, setEditConcurrency] = useState('10');
  const [editNote, setEditNote] = useState('');
  const [editAllowSelfAccounts, setEditAllowSelfAccounts] = useState(false);

  // User Group Config Dialog (Figure 2)
  const [groupTarget, setGroupTarget] = useState<TenantRecord | null>(null);
  const [cfgExclusive, setCfgExclusive] = useState<string[]>([]);
  const [cfgRestrictPublic, setCfgRestrictPublic] = useState(false);
  const [cfgAllowedPublic, setCfgAllowedPublic] = useState<string[]>([]);
  const [cfgMultipliers, setCfgMultipliers] = useState<Record<string, string>>({});
  const [savingGroups, setSavingGroups] = useState(false);

  // Recharge / Refund Dialog
  const [balanceModal, setBalanceModal] = useState<{
    user: TenantRecord;
    mode: 'recharge' | 'refund';
  } | null>(null);
  const [balanceAmount, setBalanceAmount] = useState('10');
  const [balanceReason, setBalanceReason] = useState('');

  // API Keys Modal / Recharge History Modal
  const [keysTarget, setKeysTarget] = useState<TenantRecord | null>(null);
  const [ledgerTarget, setLedgerTarget] = useState<TenantRecord | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailKeys, setDetailKeys] = useState<
    {
      id: string;
      name: string;
      key_prefix: string;
      group_slug: string;
      routing_mode?: string;
      spent_nano_cny: number;
      active: boolean;
    }[]
  >([]);
  const [detailLedger, setDetailLedger] = useState<BalanceLedgerEntry[]>([]);

  // Inline two-click Delete Confirm
  const [pendingDeleteUserId, setPendingDeleteUserId] = useState<string | null>(null);
  useEffect(() => {
    if (!moreMenu) setPendingDeleteUserId(null);
  }, [moreMenu]);

  const exclusiveGroups = useMemo(
    () => groups.filter((g) => g.visibility === 'exclusive'),
    [groups],
  );
  const publicGroups = useMemo(
    () => groups.filter((g) => g.visibility !== 'exclusive'),
    [groups],
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return users.filter((u) => {
      if (pending.has(`user:${u.id}`)) return false;
      if (statusFilter === 'active' && !u.active) return false;
      if (statusFilter === 'disabled' && u.active) return false;
      if (roleFilter === 'admin' && u.role !== 'admin') return false;
      if (roleFilter === 'user' && u.role === 'admin') return false;
      if (!q) return true;
      return (
        u.username.toLowerCase().includes(q) ||
        (u.email?.toLowerCase().includes(q) ?? false) ||
        (u.note?.toLowerCase().includes(q) ?? false) ||
        u.id.toLowerCase().includes(q)
      );
    }).sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || a.id.localeCompare(b.id));
  }, [users, query, statusFilter, roleFilter, pending]);

  const { totalPages, safePage, items: pagedUsers } = paginate(filtered, page, pageSize);

  useEffect(() => {
    setPage(1);
  }, [query, statusFilter, roleFilter, pageSize]);

  useEffect(() => {
    if (!moreMenu) return;
    const onDown = (e: MouseEvent) => {
      if ((e.target as HTMLElement).closest('[data-user-more-menu]')) return;
      setMoreMenu(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMoreMenu(null);
    };
    const onScrollOrResize = (event: Event) => {
      if (event.target instanceof Element && event.target.closest('[data-user-more-popup]')) return;
      setMoreMenu(null);
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', onScrollOrResize);
    window.addEventListener('scroll', onScrollOrResize, true);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', onScrollOrResize);
      window.removeEventListener('scroll', onScrollOrResize, true);
    };
  }, [moreMenu]);

  function openMoreMenu(user: TenantRecord, btnEl: HTMLButtonElement) {
    if (moreMenu?.user.id === user.id) {
      setMoreMenu(null);
      return;
    }
    const rect = btnEl.getBoundingClientRect();
    const menuW = 164;
    const vw = document.documentElement.clientWidth;
    const vh = window.innerHeight;
    const left = Math.max(8, Math.min(rect.right - menuW, vw - menuW - 8));
    const below = vh - rect.bottom - 14;
    const above = rect.top - 14;
    const position = below >= 320 || below >= above
      ? { top: rect.bottom + 6, maxHeight: below }
      : { bottom: vh - rect.top + 6, maxHeight: above };
    setMoreMenu({ user, left, ...position });
  }

  async function handleCreateUser() {
    if (!username.trim()) {
      onNotify('请填写用户名', 'error');
      return;
    }
    try {
      await createTenant({
        username: username.trim(),
        email: email.trim() || undefined,
        password: password || undefined,
        role,
        balance_nano_cny: cnyToNano(Number(balance) || 0),
        rate_multiplier_bps: 10000,
        concurrency_limit: Math.max(1, Number(concurrency) || 10),
        note: note.trim() || undefined,
      });
      onNotify(`用户「${username.trim()}」创建成功`, 'success');
      setCreateOpen(false);
      setUsername('');
      setEmail('');
      setPassword('');
      setNote('');
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function openEditUser(u: TenantRecord) {
    setEditTarget(u);
    setEditUsername(u.username);
    setEditEmail(u.email ?? '');
    setEditPassword('');
    setEditRole(u.role === 'admin' ? 'admin' : 'user');
    setEditActive(u.active);
    setEditConcurrency(String(u.concurrency_limit ?? 10));
    setEditNote(u.note ?? '');
    setEditAllowSelfAccounts(Boolean(u.allow_self_accounts));
  }

  async function handleSaveEditUser() {
    if (!editTarget) return;
    if (!editUsername.trim()) {
      onNotify('用户名不能为空', 'error');
      return;
    }
    try {
      await updateTenant(editTarget.id, {
        username: editUsername.trim(),
        email: editEmail.trim(),
        password: editPassword.trim().length >= 6 ? editPassword.trim() : undefined,
        role: editRole,
        active: editActive,
        concurrency_limit: Math.max(1, Number(editConcurrency) || 10),
        note: editNote,
        allow_self_accounts: editAllowSelfAccounts,
      });
      onNotify(`已保存用户「${editUsername.trim()}」基础资料`, 'success');
      setEditTarget(null);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  function openGroupConfig(u: TenantRecord) {
    setGroupTarget(u);
    setCfgExclusive(u.allowed_exclusive_groups ?? []);
    setCfgRestrictPublic(Boolean(u.restrict_public_groups));
    setCfgAllowedPublic(
      u.restrict_public_groups
        ? (u.allowed_public_groups ?? [])
        : publicGroups.map((g) => g.id),
    );
    const mapStr: Record<string, string> = {};
    for (const g of groups) {
      const customBps = userGroupMultiplier(u, g);
      if (customBps !== undefined) {
        mapStr[g.id] = formatRateNum(customBps);
      }
    }
    setCfgMultipliers(mapStr);
  }

  async function handleSaveGroupConfig() {
    if (!groupTarget) return;
    setSavingGroups(true);
    try {
      const nextMultipliers: Record<string, number> = {};
      for (const g of groups) {
        const raw = (cfgMultipliers[g.id] ?? '').trim();
        if (!raw) continue;
        const parsed = Number(raw);
        if (Number.isFinite(parsed) && parsed >= 0) {
          const bps = Math.round(parsed * 10000);
          if (bps !== g.rate_multiplier_bps) {
            nextMultipliers[g.id] = bps;
          }
        }
      }
      await updateTenant(groupTarget.id, {
        allowed_exclusive_groups: cfgExclusive,
        restrict_public_groups: cfgRestrictPublic,
        allowed_public_groups: cfgRestrictPublic ? cfgAllowedPublic : [],
        group_multipliers_bps: nextMultipliers,
      });
      onNotify(`已更新用户「${groupTarget.username}」分组与倍率配置`, 'success');
      setGroupTarget(null);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingGroups(false);
    }
  }

  async function handleToggleSelfAccounts(u: TenantRecord) {
    try {
      await updateTenant(u.id, { allow_self_accounts: !u.allow_self_accounts });
      onNotify(
        u.allow_self_accounts
          ? `已关闭用户「${u.username}」自建账号权限`
          : `已开启用户「${u.username}」自建账号权限`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function handleToggleActive(u: TenantRecord) {
    try {
      await updateTenant(u.id, { active: !u.active });
      onNotify(
        u.active ? `已禁用用户「${u.username}」` : `已启用用户「${u.username}」`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function openBalanceModal(u: TenantRecord, mode: 'recharge' | 'refund') {
    setBalanceModal({ user: u, mode });
    setBalanceAmount('10');
    setBalanceReason(mode === 'recharge' ? '管理员手动充值' : '管理员手动退款');
  }

  async function handleSubmitBalance() {
    if (!balanceModal) return;
    const amt = Math.abs(Number(balanceAmount) || 0);
    if (amt <= 0) {
      onNotify('请输入大于 0 的金额', 'error');
      return;
    }
    const delta = balanceModal.mode === 'recharge' ? cnyToNano(amt) : -cnyToNano(amt);
    try {
      await adjustTenantBalance(
        balanceModal.user.id,
        delta,
        balanceReason.trim() || (balanceModal.mode === 'recharge' ? '管理员充值' : '管理员退款'),
      );
      onNotify(
        `${balanceModal.mode === 'recharge' ? '充值' : '退款'} ¥${amt.toFixed(2)} 已生效`,
        'success',
      );
      setBalanceModal(null);
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    }
  }

  async function openUserKeysModal(u: TenantRecord) {
    setKeysTarget(u);
    setDetailLoading(true);
    setDetailKeys([]);
    try {
      const res = await getTenantDetail(u.id);
      setDetailKeys(res.keys);
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setDetailLoading(false);
    }
  }

  async function openUserLedgerModal(u: TenantRecord) {
    setLedgerTarget(u);
    setDetailLoading(true);
    setDetailLedger([]);
    try {
      const res = await getTenantDetail(u.id);
      setDetailLedger(res.recharge_records ?? []);
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setDetailLoading(false);
    }
  }

  function performDeleteUser(victim: TenantRecord) {
    scheduleDeletion({
      keys: [`user:${victim.id}`], label: `用户「${victim.username}」`,
      remove: () => deleteTenant(victim.id), refresh: onRefresh, notify: onNotify,
    });
  }

  function groupAccessMatch(list: string[], g: GroupConfig): boolean {
    return list.includes(g.id) || list.includes(g.slug);
  }

  function toggleGroupInList(list: string[], setList: (v: string[]) => void, g: GroupConfig) {
    if (groupAccessMatch(list, g)) {
      setList(list.filter((x) => x !== g.id && x !== g.slug));
    } else {
      setList([...list, g.id]);
    }
  }

  return (
    <div className="space-y-5">
      {/* Top Toolbar matching Figure 1 */}
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-4 sm:p-5">
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="relative w-64 sm:w-72">
            <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
            <FormInput
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="邮箱/用户名/备注 模糊搜索..."
              className="input-field h-9 pr-3 pl-9 text-xs"
            />
          </div>

          <SegmentedControl
            layoutId="users-status-filter"
            size="sm"
            value={statusFilter}
            onChange={(v) => setStatusFilter(v as typeof statusFilter)}
            options={[
              { value: 'all', label: '全部' },
              { value: 'active', label: '正常' },
              { value: 'disabled', label: '已禁用' },
            ]}
          />

          <div className="w-28">
            <Select
              size="sm"
              value={roleFilter}
              onChange={(v) => setRoleFilter(v as typeof roleFilter)}
              options={[
                { value: 'all', label: '全部角色' },
                { value: 'admin', label: '管理员' },
                { value: 'user', label: '普通用户' },
              ]}
            />
          </div>
        </div>

        <button
          type="button"
          onClick={() => setCreateOpen(true)}
          className="btn-primary h-9 px-3.5 text-xs"
        >
          <Plus className="h-3.5 w-3.5" />
          创建用户
        </button>
      </div>

      {/* Main Users Table (Figure 1 layout) */}
      <div className="surface-card overflow-hidden rounded-2xl">
        <div className="hidden overflow-x-auto md:block">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] uppercase tracking-wider text-neutral-500 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-400">
              <tr>
                <th className="whitespace-nowrap px-4 py-3 font-medium">用户</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">角色</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">余额</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">状态</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">最后使用时间</th>
                <th className="whitespace-nowrap px-3 py-3 font-medium">创建时间</th>
                <th className="whitespace-nowrap px-4 py-3 text-right font-medium">操作</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
              {pagedUsers.map((u) => {
                const av = userAvatarMeta(u);
                const mulCount = groups.filter(group => userGroupMultiplier(u, group) !== undefined).length;
                return (
                  <tr
                    key={u.id}
                    className="transition-colors hover:bg-neutral-50/80 dark:hover:bg-white/[0.025]"
                  >
                    <td className="px-4 py-3">
                      <div className="flex items-center gap-3">
                        <div
                          className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-[11px] font-bold ${av.tone}`}
                        >
                          {av.label}
                        </div>
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <span className="truncate font-semibold text-neutral-900 dark:text-neutral-100">
                              {u.email || u.username}
                            </span>
                            {mulCount > 0 && (
                              <span className="rounded bg-emerald-500/12 px-1.5 py-px text-[10px] font-medium text-emerald-600 dark:text-emerald-300">
                                {mulCount} 项专属倍率
                              </span>
                            )}
                            {u.allow_self_accounts && (
                              <span className="rounded bg-cyan-500/12 px-1.5 py-px text-[10px] font-medium text-cyan-600 dark:text-cyan-300">
                                自建账号
                              </span>
                            )}
                          </div>
                          <div className="mt-0.5 truncate text-[11px] text-neutral-400">
                            {u.email ? u.username : `#${u.id.slice(-6)}`}
                            {u.note ? ` · ${u.note}` : ''}
                          </div>
                        </div>
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-3 py-3">
                      <span
                        className={`rounded-md border px-2 py-0.5 text-[11px] font-medium ${
                          u.role === 'admin'
                            ? 'border-indigo-500/30 bg-indigo-500/10 text-indigo-600 dark:text-indigo-300'
                            : 'border-neutral-200/80 bg-neutral-100 text-neutral-600 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300'
                        }`}
                      >
                        {u.role === 'admin' ? '管理员' : '用户'}
                      </span>
                    </td>
                    <td className="whitespace-nowrap px-3 py-3">
                      <div className="flex items-center gap-2">
                        <span className="font-mono-num font-semibold text-neutral-900 dark:text-neutral-100">
                          {formatCnyShort(u.balance_nano_cny)}
                        </span>
                        <button
                          type="button"
                          onClick={() => openBalanceModal(u, 'recharge')}
                          className="text-[11px] font-medium text-emerald-600 transition hover:text-emerald-500 dark:text-emerald-400"
                        >
                          + 充值
                        </button>
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-3 py-3">
                      <span
                        className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                          u.active
                            ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-300'
                            : 'bg-rose-500/10 text-rose-500'
                        }`}
                      >
                        <span className={u.active ? 'status-dot-green' : 'status-dot-rose'} />
                        {u.active ? '启用' : '禁用'}
                      </span>
                    </td>
                    <td className="font-mono-num whitespace-nowrap px-3 py-3 text-neutral-500 dark:text-neutral-400">
                      {formatRelativeTime(u.last_used_at)}
                    </td>
                    <td className="font-mono-num whitespace-nowrap px-3 py-3 text-neutral-500 dark:text-neutral-400">
                      {formatDateSlash(u.created_at)}
                    </td>
                    <td className="whitespace-nowrap px-4 py-3 text-right">
                      <div className="inline-flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => openEditUser(u)}
                          className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium text-neutral-600 transition hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-300 dark:hover:bg-white/8 dark:hover:text-white"
                        >
                          <Pencil className="h-3 w-3 text-sky-500" />
                          编辑
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleToggleActive(u)}
                          className={`inline-flex h-7 items-center gap-1 rounded-lg px-2 text-[11px] font-medium transition ${
                            u.active
                              ? 'text-neutral-600 hover:bg-amber-500/10 hover:text-amber-600 dark:text-neutral-300 dark:hover:text-amber-400'
                              : 'text-emerald-600 hover:bg-emerald-500/10 dark:text-emerald-400'
                          }`}
                        >
                          {u.active ? (
                            <>
                              <Ban className="h-3 w-3 text-amber-500" />
                              禁用
                            </>
                          ) : (
                            <>
                              <CheckCircle2 className="h-3 w-3 text-emerald-500" />
                              启用
                            </>
                          )}
                        </button>
                        <Tooltip content="更多操作">
                          <button
                            type="button"
                            data-user-more-menu
                            onClick={(e) => openMoreMenu(u, e.currentTarget)}
                            className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-neutral-500 transition hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-400 dark:hover:bg-white/8 dark:hover:text-white"
                          >
                            <MoreHorizontal className="h-3.5 w-3.5" />
                          </button>
                        </Tooltip>
                      </div>
                    </td>
                  </tr>
                );
              })}
              {pagedUsers.length === 0 && (
                <tr>
                  <td colSpan={7} className="py-12 text-center text-neutral-400">
                    暂无匹配的用户
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>

        {/* Mobile Cards */}
        <div className="divide-y divide-neutral-200/60 md:hidden dark:divide-white/6">
          {pagedUsers.map((u) => {
            const av = userAvatarMeta(u);
            return (
              <div key={u.id} className="space-y-2.5 p-3.5 text-xs">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <div
                      className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-[11px] font-bold ${av.tone}`}
                    >
                      {av.label}
                    </div>
                    <div className="min-w-0">
                      <div className="truncate font-semibold text-neutral-900 dark:text-neutral-100">
                        {u.email || u.username}
                      </div>
                      <div className="text-[11px] text-neutral-400">{u.username}</div>
                    </div>
                  </div>
                  <span
                    className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                      u.active
                        ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300'
                        : 'bg-rose-500/12 text-rose-500'
                    }`}
                  >
                    {u.active ? '启用' : '禁用'}
                  </span>
                </div>
                <div className="flex items-center justify-between text-[11px]">
                  <div className="flex items-center gap-2">
                    <span className="font-mono-num font-semibold text-neutral-900 dark:text-neutral-100">
                      {formatCnyShort(u.balance_nano_cny)}
                    </span>
                    <button
                      type="button"
                      onClick={() => openBalanceModal(u, 'recharge')}
                      className="font-medium text-emerald-600 dark:text-emerald-400"
                    >
                      + 充值
                    </button>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => openEditUser(u)}
                      className="btn-secondary h-7 px-2 text-[11px]"
                    >
                      编辑
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleToggleActive(u)}
                      className="btn-secondary h-7 px-2 text-[11px]"
                    >
                      {u.active ? '禁用' : '启用'}
                    </button>
                    <button
                      type="button"
                      data-user-more-menu
                      onClick={(e) => openMoreMenu(u, e.currentTarget)}
                      className="btn-secondary h-7 px-2 text-[11px]"
                    >
                      更多
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>

        {filtered.length > 0 && (
          <Pagination
            page={safePage}
            totalPages={totalPages}
            totalItems={filtered.length}
            pageSize={pageSize}
            onPageChange={setPage}
            onPageSizeChange={(n) => {
              setPageSize(n);
              setPage(1);
            }}
          />
        )}
      </div>

      {/* Row More Dropdown Portal Menu (Figure 1) */}
      {moreMenu &&
        createPortal(
          <div
            data-user-more-menu
            data-user-more-popup
            style={{ top: moreMenu.top, bottom: moreMenu.bottom, left: moreMenu.left, maxHeight: moreMenu.maxHeight }}
            className="fixed z-[120] w-[164px] overflow-y-auto overscroll-contain rounded-xl border border-neutral-200/90 bg-white p-1.5 text-xs shadow-2xl backdrop-blur-xl dark:border-white/12 dark:bg-[#191C24]"
          >
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                void openUserKeysModal(u);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
            >
              <KeyRound className="h-3.5 w-3.5 text-neutral-400" />
              <span>API 密钥</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                openGroupConfig(u);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
            >
              <Layers className="h-3.5 w-3.5 text-neutral-400" />
              <span>分组</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                onViewUsage(u.email || u.username);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
            >
              <BarChart3 className="h-3.5 w-3.5 text-neutral-400" />
              <span>查看使用记录</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                void handleToggleSelfAccounts(u);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
            >
              <Shield className="h-3.5 w-3.5 text-cyan-500" />
              <span>{moreMenu.user.allow_self_accounts ? '关闭自建账号' : '允许自建账号'}</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                void openBalanceModal(u, 'recharge');
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-emerald-600 transition hover:bg-emerald-500/10 dark:text-emerald-400"
            >
              <Plus className="h-3.5 w-3.5" />
              <span>充值</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                void openBalanceModal(u, 'refund');
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-amber-600 transition hover:bg-amber-500/10 dark:text-amber-400"
            >
              <Minus className="h-3.5 w-3.5" />
              <span>退款</span>
            </button>
            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                setMoreMenu(null);
                void openUserLedgerModal(u);
              }}
              className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
            >
              <Coins className="h-3.5 w-3.5 text-neutral-400" />
              <span>充值记录</span>
            </button>

            <div className="my-1 border-t border-neutral-200/70 dark:border-white/10" />

            <button
              type="button"
              onClick={() => {
                const u = moreMenu.user;
                if (pendingDeleteUserId === u.id) {
                  setMoreMenu(null);
                  setPendingDeleteUserId(null);
                  void performDeleteUser(u);
                } else {
                  setPendingDeleteUserId(u.id);
                }
              }}
              className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium transition ${
                pendingDeleteUserId === moreMenu.user.id
                  ? 'bg-rose-600 text-white hover:bg-rose-700'
                  : 'text-rose-600 hover:bg-rose-500/10 dark:text-rose-400'
              }`}
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>{pendingDeleteUserId === moreMenu.user.id ? '确认删除（再点确认）' : '删除'}</span>
            </button>
          </div>,
          document.body,
        )}

      {/* User Group Config Modal (Figure 2) */}
      <Dialog
        open={Boolean(groupTarget)}
        onClose={() => setGroupTarget(null)}
        title="用户分组配置"
        maxWidthClass="max-w-2xl"
      >
        {groupTarget && (
          <div className="space-y-4">
            {/* Top Target User Header */}
            <div className="flex items-center gap-3 rounded-xl border border-emerald-500/20 bg-emerald-500/[0.06] px-4 py-3">
              <div
                className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-xs font-bold ${userAvatarMeta(groupTarget).tone}`}
              >
                {userAvatarMeta(groupTarget).label}
              </div>
              <div className="min-w-0">
                <div className="truncate text-sm font-bold text-neutral-900 dark:text-white">
                  {groupTarget.email || groupTarget.username}
                </div>
                <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                  为用户 {groupTarget.email || groupTarget.username} 配置可访问分组与专属倍率
                </div>
              </div>
            </div>

            {/* Section 1: Exclusive Groups */}
            <div className="space-y-2">
              <div className="flex items-center gap-2 text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                <span className="h-2 w-2 rounded-full bg-violet-500" />
                <span>
                  专属分组 ({cfgExclusive.length}/{exclusiveGroups.length})
                </span>
              </div>

              {exclusiveGroups.length === 0 ? (
                <div className="rounded-xl border border-dashed border-neutral-200 px-3 py-3 text-[11px] text-neutral-400 dark:border-white/10">
                  暂无专属分组，可在「分组管理」中将分组可见性设为专属。
                </div>
              ) : (
                <div className="max-h-48 space-y-2 overflow-y-auto pr-1">
                  {exclusiveGroups.map((g) => {
                    const checked = groupAccessMatch(cfgExclusive, g);
                    const defRate = formatRateNum(g.rate_multiplier_bps);
                    return (
                      <div
                        key={g.id}
                        className={`flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 transition ${
                          checked
                            ? 'border-violet-500/50 bg-violet-500/[0.07]'
                            : 'border-neutral-200/80 bg-neutral-50/60 dark:border-white/8 dark:bg-white/[0.02]'
                        }`}
                      >
                        <div className="flex min-w-0 items-center gap-3">
                          <Checkbox
                            checked={checked}
                            onChange={() => toggleGroupInList(cfgExclusive, setCfgExclusive, g)}
                          />
                          <div className="min-w-0">
                            <div className="flex items-center gap-2">
                              <span className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                                {g.name}
                              </span>
                              <span className="rounded bg-violet-500/15 px-1.5 py-px text-[10px] font-medium text-violet-600 dark:text-violet-300">
                                专属
                              </span>
                            </div>
                            <div className="mt-0.5 flex items-center gap-1.5 text-[11px] text-neutral-400">
                              <PlatformIcon platform={g.category} size={12} />
                              <span>
                                {g.slug} · 默认倍率: {defRate}x
                              </span>
                            </div>
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-2">
                          <span className="text-[11px] text-neutral-400">专属倍率</span>
                          <FormInput
                            type="number"
                            step="0.01"
                            min="0"
                            value={cfgMultipliers[g.id] ?? ''}
                            onChange={(e) =>
                              setCfgMultipliers((prev) => ({ ...prev, [g.id]: e.target.value }))
                            }
                            placeholder={defRate}
                            className="input-field font-mono-num h-8 w-20 px-2.5 text-xs"
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

            {/* Section 2: Public Groups */}
            <div className="space-y-2 border-t border-neutral-200/70 pt-3 dark:border-white/8">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                  <span className="h-2 w-2 rounded-full bg-emerald-500" />
                  <span>公开分组（默认可用） ({publicGroups.length})</span>
                </div>
                <label className="flex cursor-pointer items-center gap-2 text-xs text-neutral-700 dark:text-neutral-200">
                  <Checkbox
                    checked={cfgRestrictPublic}
                    onChange={(next) => {
                      setCfgRestrictPublic(next);
                      if (next && cfgAllowedPublic.length === 0) {
                        setCfgAllowedPublic(publicGroups.map((g) => g.id));
                      }
                    }}
                  />
                  <span>限制可访问的公开分组</span>
                </label>
              </div>
              <p className="text-[11px] text-neutral-400">
                开启后，该用户仅能使用下方勾选的公开分组；关闭则可使用全部公开分组。
              </p>

              <div className="max-h-60 space-y-2 overflow-y-auto pr-1">
                {publicGroups.map((g) => {
                  const checked = !cfgRestrictPublic || groupAccessMatch(cfgAllowedPublic, g);
                  const defRate = formatRateNum(g.rate_multiplier_bps);
                  return (
                    <div
                      key={g.id}
                      className={`flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 transition ${
                        checked
                          ? 'border-emerald-500/45 bg-emerald-500/[0.06]'
                          : 'border-neutral-200/80 bg-neutral-50/60 opacity-75 dark:border-white/8 dark:bg-white/[0.02]'
                      }`}
                    >
                      <div className="flex min-w-0 items-center gap-3">
                        <Checkbox
                          checked={checked}
                          disabled={!cfgRestrictPublic}
                          onChange={() => {
                            if (!cfgRestrictPublic) return;
                            toggleGroupInList(cfgAllowedPublic, setCfgAllowedPublic, g);
                          }}
                        />
                        <div className="min-w-0">
                          <div className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                            {g.name}
                          </div>
                          <div className="mt-0.5 flex items-center gap-1.5 text-[11px] text-neutral-400">
                            <PlatformIcon platform={g.category} size={12} />
                            <span>
                              {g.slug} · 默认倍率: {defRate}x
                            </span>
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        <span className="text-[11px] text-neutral-400">专属倍率</span>
                        <FormInput
                          type="number"
                          step="0.01"
                          min="0"
                          value={cfgMultipliers[g.id] ?? ''}
                          onChange={(e) =>
                            setCfgMultipliers((prev) => ({ ...prev, [g.id]: e.target.value }))
                          }
                          placeholder={defRate}
                          className="input-field font-mono-num h-8 w-20 px-2.5 text-xs"
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setGroupTarget(null)}
                className="btn-secondary h-9 px-4 text-xs"
              >
                取消
              </button>
              <button
                type="button"
                disabled={savingGroups}
                onClick={() => void handleSaveGroupConfig()}
                className="btn-primary h-9 px-5 text-xs"
              >
                {savingGroups ? '保存中...' : '保存'}
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {/* Edit User Modal (Basic Info Only) */}
      <Dialog
        open={Boolean(editTarget)}
        onClose={() => setEditTarget(null)}
        title={editTarget ? `编辑用户 · ${editTarget.username}` : '编辑用户'}
        description="修改用户名称、邮箱、密码、权限角色与并发限制"
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">用户名</label>
              <FormInput
                value={editUsername}
                onChange={(e) => setEditUsername(e.target.value)}
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">邮箱</label>
              <FormInput
                type="email"
                value={editEmail}
                onChange={(e) => setEditEmail(e.target.value)}
                placeholder="name@example.com"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                重置密码（留空不改）
              </label>
              <FormInput
                type="password"
                value={editPassword}
                onChange={(e) => setEditPassword(e.target.value)}
                placeholder="至少 6 位"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">权限角色</label>
              <Select
                size="md"
                value={editRole}
                onChange={(v) => setEditRole(v as 'user' | 'admin')}
                options={[
                  { value: 'user', label: '普通用户' },
                  { value: 'admin', label: '系统管理员' },
                ]}
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">并发上限</label>
              <FormInput
                type="number"
                value={editConcurrency}
                onChange={(e) => setEditConcurrency(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">备注</label>
              <FormInput
                value={editNote}
                onChange={(e) => setEditNote(e.target.value)}
                placeholder="内部备注信息"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
          </div>

          <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/8">
            <span className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
              账户启用状态
            </span>
            <Switch
              size="sm"
              checked={editActive}
              onChange={setEditActive}
              label={editActive ? '启用' : '已停用'}
            />
          </div>

          <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/8">
            <div>
              <div className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
                允许添加自建账号
              </div>
              <div className="text-[11px] text-neutral-400">
                开启后用户可在门户添加私有渠道（调用免计费，保留完整用量日志）
              </div>
            </div>
            <Switch
              size="sm"
              checked={editAllowSelfAccounts}
              onChange={setEditAllowSelfAccounts}
              label={editAllowSelfAccounts ? '已允许' : '关闭'}
            />
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={() => setEditTarget(null)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              onClick={() => void handleSaveEditUser()}
              className="btn-primary h-9 px-5 text-xs"
            >
              保存修改
            </button>
          </div>
        </div>
      </Dialog>

      {/* Create User Modal */}
      <Dialog
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        title="创建用户"
        description="新增平台用户并配置初始余额与并发上限"
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">用户名</label>
              <FormInput
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                placeholder="例如 Lingqi"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">邮箱</label>
              <FormInput
                type="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder="user@company.com"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">初始密码</label>
              <FormInput
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="留空默认 123456"
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">角色</label>
              <Select
                size="md"
                value={role}
                onChange={(v) => setRole(v as 'user' | 'admin')}
                options={[
                  { value: 'user', label: '普通用户' },
                  { value: 'admin', label: '管理员' },
                ]}
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">初始余额 (¥)</label>
              <FormInput
                type="number"
                value={balance}
                onChange={(e) => setBalance(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">并发上限</label>
              <FormInput
                type="number"
                value={concurrency}
                onChange={(e) => setConcurrency(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
          </div>
          <div>
            <label className="mb-1.5 block text-xs font-medium text-neutral-500">备注</label>
            <FormInput
              value={note}
              onChange={(e) => setNote(e.target.value)}
              placeholder="可选"
              className="input-field h-10 px-3 text-sm"
            />
          </div>
          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={() => setCreateOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              onClick={() => void handleCreateUser()}
              className="btn-primary h-9 px-5 text-xs"
            >
              确认创建
            </button>
          </div>
        </div>
      </Dialog>

      {/* Recharge / Refund Modal */}
      <Dialog
        open={Boolean(balanceModal)}
        onClose={() => setBalanceModal(null)}
        title={
          balanceModal
            ? `${balanceModal.mode === 'recharge' ? '充值' : '退款'} · ${balanceModal.user.email || balanceModal.user.username}`
            : '余额操作'
        }
        maxWidthClass="max-w-md"
      >
        {balanceModal && (
          <div className="space-y-4">
            <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-neutral-50/70 px-3.5 py-2.5 text-xs dark:border-white/8 dark:bg-white/[0.03]">
              <span className="text-neutral-500">当前账户余额</span>
              <span className="font-mono-num font-bold text-neutral-900 dark:text-white">
                {formatCnyShort(balanceModal.user.balance_nano_cny)}
              </span>
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                {balanceModal.mode === 'recharge' ? '充值金额 (¥)' : '退款扣减金额 (¥)'}
              </label>
              <FormInput
                type="number"
                min="0"
                step="0.01"
                value={balanceAmount}
                onChange={(e) => setBalanceAmount(e.target.value)}
                className="input-field font-mono-num h-10 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">备注说明</label>
              <FormInput
                value={balanceReason}
                onChange={(e) => setBalanceReason(e.target.value)}
                className="input-field h-10 px-3 text-sm"
              />
            </div>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setBalanceModal(null)}
                className="btn-secondary h-9 px-4 text-xs"
              >
                取消
              </button>
              <button
                type="button"
                onClick={() => void handleSubmitBalance()}
                className="btn-primary h-9 px-5 text-xs"
              >
                {balanceModal.mode === 'recharge' ? '确认充值' : '确认退款'}
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {/* User API Keys Modal */}
      <Dialog
        open={Boolean(keysTarget)}
        onClose={() => setKeysTarget(null)}
        title={keysTarget ? `API 密钥 · ${keysTarget.email || keysTarget.username}` : 'API 密钥'}
        maxWidthClass="max-w-xl"
      >
        {detailLoading ? (
          <div className="py-10 text-center text-xs text-neutral-400">加载密钥列表...</div>
        ) : detailKeys.length === 0 ? (
          <div className="py-10 text-center text-xs text-neutral-400">该用户暂无已签发的 API 密钥</div>
        ) : (
          <div className="space-y-2">
            {detailKeys.map((k) => (
              <div
                key={k.id}
                className="flex items-center justify-between gap-3 rounded-xl border border-neutral-200/80 px-3.5 py-2.5 text-xs dark:border-white/8"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className={k.active ? 'status-dot-green' : 'status-dot-zinc'} />
                    <span className="truncate font-semibold text-neutral-900 dark:text-neutral-100">
                      {k.name}
                    </span>
                    <span className="font-mono-num text-[11px] text-neutral-400">
                      {k.key_prefix}
                    </span>
                  </div>
                  <div className="mt-1 text-[11px] text-neutral-400">
                    {k.routing_mode === 'auto_best_value' ? '智能路由 · 全模型' : `分组: ${k.group_slug}`}
                  </div>
                </div>
                <span className="font-mono-num shrink-0 font-medium text-neutral-700 dark:text-neutral-200">
                  已用 {formatCnyShort(k.spent_nano_cny)}
                </span>
              </div>
            ))}
          </div>
        )}
      </Dialog>

      {/* User Recharge Records Modal */}
      <Dialog
        open={Boolean(ledgerTarget)}
        onClose={() => setLedgerTarget(null)}
        title={ledgerTarget ? `充值记录 · ${ledgerTarget.email || ledgerTarget.username}` : '充值记录'}
        maxWidthClass="max-w-2xl"
      >
        {detailLoading ? (
          <div className="py-10 text-center text-xs text-neutral-400">加载充值流水...</div>
        ) : detailLedger.length === 0 ? (
          <div className="py-10 text-center text-xs text-neutral-400">暂无充值或退款记录</div>
        ) : (
          <div className="max-h-96 space-y-2 overflow-y-auto pr-1">
            {detailLedger.map((item) => {
              const isPositive = item.delta_nano_cny >= 0;
              const kindLabel = {
                payment: '在线支付',
                redeem: '卡密兑换',
                refund: '余额退款',
                aff_transfer: '返利转入',
              }[item.kind] ?? '人工调整';
              return (
                <div
                  key={item.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-neutral-200/80 px-3.5 py-2.5 text-xs dark:border-white/8"
                >
                  <div>
                    <div className="flex items-center gap-2">
                      <span
                        className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${
                          item.kind === 'refund'
                            ? 'bg-amber-500/12 text-amber-600 dark:text-amber-300'
                            : 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-300'
                        }`}
                      >
                        {kindLabel}
                      </span>
                      <span className="font-medium text-neutral-800 dark:text-neutral-100">
                        {item.reason}
                      </span>
                    </div>
                    <div className="font-mono-num mt-1 text-[10px] text-neutral-400">
                      {new Date(item.created_at).toLocaleString()} · 变更后余额{' '}
                      {formatCnyShort(item.balance_after_nano_cny)}
                    </div>
                  </div>
                  <span
                    className={`font-mono-num text-sm font-bold ${
                      isPositive
                        ? 'text-emerald-600 dark:text-emerald-400'
                        : 'text-amber-600 dark:text-amber-400'
                    }`}
                  >
                    {isPositive ? `+${formatCnyShort(item.delta_nano_cny)}` : formatCnyShort(item.delta_nano_cny)}
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </Dialog>
    </div>
  );
}
