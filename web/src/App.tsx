import { copyTextToClipboard } from './lib/clipboard';
import { AnimatePresence, motion } from 'framer-motion';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ComponentType, type ReactNode } from 'react';
import {
  Activity,
  Bell,
  BookOpen,
  ChartNoAxesCombined,
  ChevronDown,
  ChevronsUpDown,
  Coins,
  ClipboardList,
  FileText,
  Gift,
  Image as ImageIcon,
  KeyRound,
  Layers,
  LayoutDashboard,
  LogOut,
  Megaphone,
  Menu,
  Moon,
  Network,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
  Server,
  Settings,
  Sun,
  Ticket,
  Users,
  Wallet,
  X,
} from 'lucide-react';
import { MarkdownRenderer } from './components/MarkdownRenderer';
import { ConsoleErrorBoundary } from './components/ConsoleErrorBoundary';
import { HoverCard } from './components/HoverCard';
import { NodeServiceNotice } from './components/NodeServiceNotice';
import { PrismLogo } from './components/PrismLogo';
import { VersionDialog } from './components/VersionDialog';
import { CommandPalette, type CommandAction } from './components/ui/CommandPalette';
import { Dialog } from './components/ui/Dialog';
import { LoadingSkeleton } from './components/ui/LoadingSkeleton';
import { ToastViewport, type ToastItem } from './components/ui/Toast';
import { UNDO_WINDOW_MS } from './lib/pendingDeletion';
import { Tooltip } from './components/ui/Tooltip';
import {
  ApiError,
  checkAdminVersion,
  getAdminToken,
  getAuthMe,
  getNodeServiceStatus,
  getOverview,
  getPublicCatalog,
  getPublicVersion,
  getSessionToken,
  getSettings,
  getWalletSummary,
  listAccounts,
  listGroups,
  listPrices,
  listProxies,
  listPublicAnnouncements,
  listRedeemCodes,
  listTenants,
  logoutSession,
  setAdminToken,
  setPendingAffCode,
  setSessionToken,
  validateAffCode,
} from './lib/api';
import { formatCnyShort } from './lib/format';
import { useRouter } from './lib/router';
import type {
  AccountWithHealth,
  AnnouncementRecord,
  AuthUser,
  GroupConfig,
  ModelPriceRule,
  NodeServiceStatus,
  OverviewData,
  ProxyPoolState,
  RedeemCodeRecord,
  SettingsData,
  SiteSettings,
  TenantRecord,
  VersionCheckResult,
} from './lib/types';
function lazyPage<T extends ComponentType<any>>(load: () => Promise<{ default: T }>) {
  let pending: ReturnType<typeof load> | undefined;
  const preload = () => pending ??= load().catch((error) => {
    pending = undefined;
    throw error;
  });
  return Object.assign(lazy<T>(preload), { preload });
}

const AffiliatePage = lazyPage(() => import('./pages/AffiliatePage').then((module) => ({ default: module.AffiliatePage })));
const AnnouncementsPage = lazyPage(() => import('./pages/AnnouncementsPage').then((module) => ({ default: module.AnnouncementsPage })));
const ApiKeysPage = lazyPage(() => import('./pages/ApiKeysPage').then((module) => ({ default: module.ApiKeysPage })));
const RewardsPage = lazyPage(() => import('./pages/RewardsPage').then((module) => ({ default: module.RewardsPage })));
const RewardReminder = lazy(() => import('./components/RewardReminder').then((module) => ({ default: module.RewardReminder })));
const BalancePage = lazyPage(() => import('./pages/BalancePage').then((module) => ({ default: module.BalancePage })));
const ChannelMonitorPage = lazyPage(() => import('./pages/ChannelMonitorPage').then((module) => ({ default: module.ChannelMonitorPage })));
const ChannelsPage = lazyPage(() => import('./pages/ChannelsPage').then((module) => ({ default: module.ChannelsPage })));
const GroupsPage = lazyPage(() => import('./pages/GroupsPage').then((module) => ({ default: module.GroupsPage })));
const LandingPage = lazyPage(() => import('./pages/LandingPage').then((module) => ({ default: module.LandingPage })));
const LoginPage = lazyPage(() => import('./pages/LoginPage').then((module) => ({ default: module.LoginPage })));
const MyAccountsPage = lazyPage(() => import('./pages/MyAccountsPage').then((module) => ({ default: module.MyAccountsPage })));
const OverviewPage = lazyPage(() => import('./pages/OverviewPage').then((module) => ({ default: module.OverviewPage })));
const PricingPage = lazyPage(() => import('./pages/PricingPage').then((module) => ({ default: module.PricingPage })));
const ProxiesPage = lazyPage(() => import('./pages/ProxiesPage').then((module) => ({ default: module.ProxiesPage })));
const RedeemPage = lazyPage(() => import('./pages/RedeemPage').then((module) => ({ default: module.RedeemPage })));
const SettingsPage = lazyPage(() => import('./pages/SettingsPage').then((module) => ({ default: module.SettingsPage })));
const StudioPage = lazyPage(() => import('./pages/StudioPage').then((module) => ({ default: module.StudioPage })));
const UsageRecordsPage = lazyPage(() => import('./pages/UsageRecordsPage').then((module) => ({ default: module.UsageRecordsPage })));
const UsersPage = lazyPage(() => import('./pages/UsersPage').then((module) => ({ default: module.UsersPage })));

const ModelMarketplaceView = lazyPage(() => import('./components/ModelMarketplaceView').then((module) => ({ default: module.ModelMarketplaceView })));

function PageLoading() {
  return <LoadingSkeleton label="正在加载页面" />;
}

const BOOT_CACHE_KEY = 'refract_boot_cache';

interface BootSnapshot {
  userId: string;
  overview: OverviewData;
  fetchedAt: number;
}

function readBootSnapshot(): BootSnapshot | null {
  try {
    const raw = sessionStorage.getItem(BOOT_CACHE_KEY);
    if (!raw) return null;
    const snapshot = JSON.parse(raw) as BootSnapshot;
    return snapshot.fetchedAt > Date.now() - 60_000 ? snapshot : null;
  } catch {
    return null;
  }
}

function writeBootSnapshot(snap: BootSnapshot | null): void {
  try {
    if (!snap) {
      sessionStorage.removeItem(BOOT_CACHE_KEY);
    } else {
      sessionStorage.setItem(BOOT_CACHE_KEY, JSON.stringify(snap));
    }
  } catch {
    // ignore storage quota errors
  }
}

type ViewKey =
  | 'overview'
  | 'usage'
  | 'keys'
  | 'self_accounts'
  | 'models'
  | 'studio'
  | 'billing'
  | 'aff'
  | 'rewards'
  | 'groups'
  | 'channels'
  | 'monitor'
  | 'pricing'
  | 'proxies'
  | 'users'
  | 'redeem'
  | 'announcements'
  | 'settings';

const consolePageChunks = {
  overview: OverviewPage, usage: UsageRecordsPage, keys: ApiKeysPage,
  self_accounts: MyAccountsPage, models: ModelMarketplaceView, studio: StudioPage,
  billing: BalancePage, aff: AffiliatePage, rewards: RewardsPage, groups: GroupsPage, channels: ChannelsPage,
  monitor: ChannelMonitorPage, pricing: PricingPage, proxies: ProxiesPage, users: UsersPage,
  redeem: RedeemPage, announcements: AnnouncementsPage, settings: SettingsPage,
} satisfies Record<ViewKey, { preload: () => Promise<unknown> }>;

const ADMIN_VIEW_DATA = {
  overview: ['overview'],
  groups: ['groups', 'accounts', 'prices'],
  channels: ['groups', 'accounts', 'prices', 'proxies'],
  pricing: ['prices', 'accounts', 'groups'],
  proxies: ['proxies', 'accounts'],
  users: ['users', 'groups'],
  redeem: ['redeem'],
  announcements: [],
  settings: ['settings'],
} as const satisfies Partial<Record<ViewKey, readonly string[]>>;

const consoleViews: Partial<Record<string, ViewKey>> = {
  '/portal': 'keys',
  '/portal/keys': 'keys',
  '/portal/accounts': 'self_accounts',
  '/portal/models': 'models',
  '/portal/usage': 'usage',
  '/portal/logs': 'usage',
  '/portal/monitor': 'monitor',
  '/portal/billing': 'billing',
  '/portal/aff': 'aff',
  '/portal/rewards': 'rewards',
  '/studio': 'studio',
  '/console/logs': 'usage',
  '/console/models': 'models',
  '/console/playground': 'studio',
  '/console/monitor': 'monitor',
  '/console/groups': 'groups',
  '/console/channels': 'channels',
  '/console/pricing': 'pricing',
  '/console/proxies': 'proxies',
  '/console/users': 'users',
  '/console/redeem': 'redeem',
  '/console/announcements': 'announcements',
  '/console/settings': 'settings',
  '/console/affiliates': 'settings',
  '/console/orders': 'settings',
};

const adminOperations = {
  affiliates: { label: '邀请返利', icon: Users, items: [
    { path: '/console/affiliates/invites', label: '邀请记录', view: 'invites' },
    { path: '/console/affiliates/commissions', label: '返利记录', view: 'commissions' },
    { path: '/console/affiliates/transfers', label: '提取记录', view: 'transfers' },
  ] },
  orders: { label: '订单管理', icon: ClipboardList, items: [
    { path: '/console/orders/overview', label: '支付概览', view: 'payment_overview' },
    { path: '/console/orders/list', label: '订单管理', view: 'payment_orders' },
  ] },
} as const;

const SEEN_POPUPS_KEY = 'refract_seen_popup_announcements_v1';
const SEEN_BELL_KEY = 'refract_seen_bell_stamp_v1';
const SIDEBAR_COLLAPSED_KEY = 'refract_sidebar_collapsed';

function readSeenPopupStamps(): string[] {
  try {
    const raw = localStorage.getItem(SEEN_POPUPS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

function markSeenPopupStamp(stamp: string) {
  try {
    const list = readSeenPopupStamps();
    if (!list.includes(stamp)) {
      localStorage.setItem(SEEN_POPUPS_KEY, JSON.stringify([...list.slice(-49), stamp]));
    }
  } catch {
    // ignore storage errors
  }
}

export function App() {
  const { path, navigate } = useRouter();

  const [themePref, setThemePref] = useState<'system' | 'light' | 'dark'>(() => {
    const saved = localStorage.getItem('refract_theme');
    return saved === 'dark' || saved === 'light' ? saved : 'system';
  });
  const [systemDark, setSystemDark] = useState<boolean>(() =>
    typeof window !== 'undefined' && window.matchMedia
      ? window.matchMedia('(prefers-color-scheme: dark)').matches
      : false,
  );
  const dark = themePref === 'system' ? systemDark : themePref === 'dark';
  const toggleTheme = useCallback(() => {
    setThemePref((prev) => {
      const currentlyDark = prev === 'system' ? systemDark : prev === 'dark';
      const next = currentlyDark ? 'light' : 'dark';
      localStorage.setItem('refract_theme', next);
      return next;
    });
  }, [systemDark]);
  const [authChecked, setAuthChecked] = useState(false);
  const [currentUser, setCurrentUser] = useState<AuthUser | null>(null);
  const [rewardClaimRevision, setRewardClaimRevision] = useState(0);
  const [hasTokenAccess, setHasTokenAccess] = useState(() => !getSessionToken() && Boolean(getAdminToken()));
  const startupAuth = useRef<Promise<Awaited<ReturnType<typeof getAuthMe>>> | null>(null);

  const [loading, setLoading] = useState(false);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === 'true',
  );
  const mobileNavTrigger = useRef<HTMLButtonElement | null>(null);
  const mobileNavClose = useRef<HTMLButtonElement | null>(null);
  const [usageInitialUser, setUsageInitialUser] = useState<string | undefined>(undefined);
  const [usageInitialModel, setUsageInitialModel] = useState<string | undefined>(undefined);
  const [channelsInitialGroupFilter, setChannelsInitialGroupFilter] = useState<string | undefined>(
    undefined,
  );
  const [siteSettings, setSiteSettings] = useState<SiteSettings | null>(null);
  useEffect(() => {
    if (!siteSettings) return;
    const brand = siteSettings.site_name?.trim() || 'Refract';
    document.title = siteSettings.site_title?.trim() || `${brand} — 全协议 AI API 商业中转网关`;
  }, [siteSettings]);
  const [publicAnnouncements, setPublicAnnouncements] = useState<AnnouncementRecord[]>([]);
  const [announcementsOpen, setAnnouncementsOpen] = useState(false);
  const [popupAnnouncement, setPopupAnnouncement] = useState<AnnouncementRecord | null>(null);
  const [bellSeenStamp, setBellSeenStamp] = useState<string>(
    () => localStorage.getItem(SEEN_BELL_KEY) || '',
  );
  const [balanceNano, setBalanceNano] = useState<number | null>(null);
  const [todaySpendNano, setTodaySpendNano] = useState<number | null>(null);
  const walletRefreshRun = useRef(0);

  const [avatarOpen, setAvatarOpen] = useState(false);
  const avatarBtnRef = useRef<HTMLButtonElement | null>(null);
  const avatarMenuRef = useRef<HTMLDivElement | null>(null);

  const [overview, setOverview] = useState<OverviewData | null>(null);
  const [version, setVersion] = useState<{ version: string; repo_url: string } | null>(null);
  const [versionOpen, setVersionOpen] = useState(false);
  const [versionCheck, setVersionCheck] = useState<VersionCheckResult | null>(null);
  const [checkingVersion, setCheckingVersion] = useState(false);
  const [versionError, setVersionError] = useState<string | null>(null);
  const adminRequests = useRef(new Map<string, { session: string; pending?: Promise<void>; fetchedAt?: number; settled?: boolean }>());
  const adminRefreshRun = useRef(0);
  const [groups, setGroups] = useState<GroupConfig[]>([]);
  const [accounts, setAccounts] = useState<AccountWithHealth[]>([]);
  const [prices, setPrices] = useState<ModelPriceRule[]>([]);
  const [users, setUsers] = useState<TenantRecord[]>([]);
  const [redeemCodes, setRedeemCodes] = useState<RedeemCodeRecord[]>([]);
  const [settings, setSettings] = useState<SettingsData | null>(null);
  const [nodeService, setNodeService] = useState<NodeServiceStatus | null>(null);
  const [proxiesState, setProxiesState] = useState<ProxyPoolState>({
    configured: false,
    proxies: {},
    pool_items: [],
    clash_subscriptions: [],
    bound_counts: {},
  });

  const isAdmin = currentUser?.role === 'admin' || (!currentUser && hasTokenAccess);
  const canUseSelfAccounts = currentUser?.allow_self_accounts === true;
  const operationsPage = Object.values(adminOperations).flatMap((section) => [...section.items]).find((item) => item.path === path);
  const consoleView = path === '/console'
    ? (isAdmin ? 'overview' : 'keys')
    : operationsPage ? 'settings' : consoleViews[path];
  const isConsole = consoleView !== undefined;
  const isPublic = ['/', '/models', '/docs', '/login', '/register'].includes(path);
  const unknownPath = !isConsole && !isPublic;
  const viewKey: ViewKey = consoleView ?? 'keys';
  useEffect(() => {
    if (!isConsole || !getSessionToken()) return;
    // Start downloading the current screen while authentication and its data are loading.
    const chunk = path === '/console' && !authChecked ? OverviewPage : consolePageChunks[viewKey];
    void chunk.preload().catch(() => {});
  }, [authChecked, isConsole, path, viewKey]);
  useEffect(() => {
    if (unknownPath) navigate('/', true);
  }, [navigate, unknownPath]);
  const [openOperations, setOpenOperations] = useState<Partial<Record<keyof typeof adminOperations, boolean>>>({});
  function renderOperations() {
    if (!isAdmin) return null;
    return (Object.entries(adminOperations) as [keyof typeof adminOperations, typeof adminOperations[keyof typeof adminOperations]][]).map(([key, section]) => {
      const active = section.items.some((item) => item.path === path);
      const open = openOperations[key] ?? active;
      const Icon = section.icon;
      return <div key={key}>
        <button type="button" aria-expanded={open} onClick={() => setOpenOperations((previous) => ({ ...previous, [key]: !open }))}
          className={`flex w-full items-center gap-2.5 rounded-xl px-3 py-2 text-left text-xs font-medium hover:bg-neutral-200/50 dark:hover:bg-white/6 ${active ? 'bg-neutral-200/50 text-neutral-900 dark:bg-white/8 dark:text-white' : 'text-neutral-600 dark:text-neutral-400'}`}>
          <Icon className="h-4 w-4 shrink-0" />{section.label}<ChevronDown className={`ml-auto h-3.5 w-3.5 shrink-0 transition-transform ${open ? 'rotate-180' : ''}`} />
        </button>
        {open && <div className="mt-1.5 ml-5 space-y-0.5 border-l border-neutral-200 pl-2 dark:border-white/10">
          {section.items.map((item) => <button key={item.path} type="button" aria-current={path === item.path ? 'page' : undefined}
            onClick={() => openSidebarPage(item.path)}
            className={`block w-full rounded-lg px-3 py-2 text-left text-xs ${path === item.path ? 'bg-emerald-500/12 font-semibold text-emerald-700 dark:text-emerald-300' : 'text-neutral-600 hover:bg-neutral-200/50 dark:text-neutral-400 dark:hover:bg-white/6'}`}>
            {item.label}
          </button>)}
        </div>}
      </div>;
    });
  }
  const adminViewData = ADMIN_VIEW_DATA[viewKey as keyof typeof ADMIN_VIEW_DATA];
  const adminDataPending = isAdmin && adminViewData?.some((key) => {
    if (key === 'overview' && overview) return false;
    const entry = adminRequests.current.get(key);
    return entry?.session !== getAdminToken() || !entry?.settled;
  });

  useEffect(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);

  useEffect(() => {
    document.documentElement.classList.toggle('dark', dark);
    document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
    if (themePref !== 'system') {
      localStorage.setItem('refract_theme', themePref);
    }
  }, [dark, themePref]);

  useEffect(() => {
    setMobileNavOpen(false);
    setAvatarOpen(false);
  }, [path]);

  useEffect(() => {
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, String(sidebarCollapsed));
  }, [sidebarCollapsed]);

  useEffect(() => {
    if (!mobileNavOpen) return;
    const viewport = window.matchMedia('(min-width: 48rem)');
    const onResize = () => {
      if (viewport.matches) setMobileNavOpen(false);
    };
    viewport.addEventListener('change', onResize);
    const oldOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    mobileNavClose.current?.focus();
    return () => {
      viewport.removeEventListener('change', onResize);
      document.body.style.overflow = oldOverflow;
    };
  }, [mobileNavOpen]);

  function closeMobileNav() {
    setMobileNavOpen(false);
    setAvatarOpen(false);
    requestAnimationFrame(() => mobileNavTrigger.current?.focus());
  }

  function openSidebarPage(target: string) {
    setMobileNavOpen(false);
    setAvatarOpen(false);
    navigate(target);
  }

  // Implicit ?aff=<code> capture: validate against backend, overwrite old pending aff silently, clean URL
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const url = new URL(window.location.href);
    const aff = url.searchParams.get('aff')?.trim();
    if (!aff) return;
    url.searchParams.delete('aff');
    window.history.replaceState({}, '', `${url.pathname}${url.search}${url.hash}`);
    validateAffCode(aff)
      .then((res) => {
        if (res.valid) {
          setPendingAffCode(res.code || aff);
        }
      })
      .catch(() => null);
  }, []);

  const loadPublicSiteAndAnnouncements = useCallback(async (refreshCatalog = true) => {
    const site = getPublicCatalog(refreshCatalog).then((catalog) => {
      if (catalog.site) setSiteSettings(catalog.site);
    }).catch(() => {});
    const announcements = listPublicAnnouncements().then((list) => {
      setPublicAnnouncements(list);
      const seenPopups = readSeenPopupStamps();
      const firstPopup = list.find(
        (a) => a.notify_mode === 'popup' && !seenPopups.includes(`${a.id}:${a.updated_at}`),
      );
      if (firstPopup) {
        setPopupAnnouncement(firstPopup);
      }
    }).catch(() => {});
    await Promise.all([site, announcements]);
  }, []);

  useEffect(() => {
    void loadPublicSiteAndAnnouncements(false);
  }, [loadPublicSiteAndAnnouncements]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setMobileNavOpen(false);
        setAvatarOpen(false);
        setCmdOpen((v) => !v);
      } else if (e.key === 'Escape') {
        if (avatarOpen) {
          setAvatarOpen(false);
          avatarBtnRef.current?.focus();
        } else if (mobileNavOpen) {
          closeMobileNav();
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [avatarOpen, mobileNavOpen]);

  useEffect(() => {
    if (!avatarOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (avatarBtnRef.current?.contains(target) || avatarMenuRef.current?.contains(target)) {
        return;
      }
      setAvatarOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
    };
  }, [avatarOpen]);

  const notify = useCallback(
    (
      message: string,
      variant: 'success' | 'error' | 'info' = 'info',
      action?: { label: string; onClick: () => void | Promise<void> },
    ) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      const durationMs = action ? UNDO_WINDOW_MS : variant === 'error' ? 4200 : 3400;
      setToasts((prev) => {
        const overflow = prev.filter((toast) => !toast.action).slice(0, -3);
        return [...prev.filter((toast) => !overflow.includes(toast)), { id, message, variant, durationMs, action }];
      });
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, durationMs);
    },
    [],
  );

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const clearExpiredSession = useCallback(
    (redirectLogin = false, silent = false) => {
      writeBootSnapshot(null);
      adminRequests.current.clear();
      setSessionToken('');
      setAdminToken('');
      setCurrentUser(null);
      setHasTokenAccess(false);
      setBalanceNano(null);
      setTodaySpendNano(null);
      if (!silent) {
        notify('登录状态已失效，请重新登录', 'info');
      }
      if (redirectLogin) {
        navigate('/login', true);
      }
    },
    [navigate, notify],
  );

  // Verify initial session cleanly — stale tokens after local server restart are wiped silently.
  useEffect(() => {
    let active = true;
    void (async () => {
      const sess = getSessionToken();
      if (sess) {
        try {
          startupAuth.current ??= getAuthMe();
          const res = await startupAuth.current;
          if (!active || getSessionToken() !== (res.renewed_token || sess)) return;
          const cached = readBootSnapshot();
          const cachedOverview = cached?.userId === res.user.id && res.user.role === 'admin'
            ? cached.overview
            : null;
          setOverview(cachedOverview);
          setCurrentUser(res.user);
          setBalanceNano(res.user.balance_nano_cny);
          setHasTokenAccess(true);
          if (!cachedOverview) writeBootSnapshot(null);
        } catch (error) {
          if (!active || getSessionToken() !== sess) return;
          if (!(error instanceof ApiError) || (error.status !== 401 && error.status !== 403)) {
            notify('暂时无法验证登录，请刷新页面重试', 'error');
            setAuthChecked(true);
            return;
          }
          writeBootSnapshot(null);
          setSessionToken('');
          setAdminToken('');
          setCurrentUser(null);
          setHasTokenAccess(false);
        }
      }
      if (active) setAuthChecked(true);
    })();
    return () => { active = false; };
  }, [notify]);

  const refreshBalance = useCallback(async (quiet = false) => {
    const token = getSessionToken();
    if (!token) return;
    const run = ++walletRefreshRun.current;
    try {
      const wallet = await getWalletSummary();
      if (getSessionToken() !== token || walletRefreshRun.current !== run) return;
      setBalanceNano(wallet.balance_nano_cny);
      setTodaySpendNano(wallet.today_nano_cny);
    } catch (error) {
      if (!quiet && getSessionToken() === token) notify(error instanceof Error ? error.message : '余额刷新失败', 'error');
    }
  }, [notify]);

  useEffect(() => {
    if (!isConsole || !authChecked || !currentUser?.id) return;
    const refresh = () => {
      if (!document.hidden) void refreshBalance(true);
    };
    refresh();
    const interval = window.setInterval(refresh, 60_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      window.clearInterval(interval);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [authChecked, isConsole, currentUser?.id, refreshBalance]);

  const loadAdminView = useCallback(async (force: boolean) => {
    const session = getAdminToken();
    const routeData = ADMIN_VIEW_DATA[viewKey as keyof typeof ADMIN_VIEW_DATA];
    const run = ++adminRefreshRun.current;
    if (!routeData?.length || !authChecked || !isConsole || !isAdmin || !session) {
      setLoading(false);
      return;
    }
    const tasks = {
      overview: async () => {
        const value = await getOverview();
        if (getAdminToken() !== session) return;
        setOverview(value);
        if (currentUser?.id) {
          writeBootSnapshot({ userId: currentUser.id, overview: value, fetchedAt: Date.now() });
        }
      },
      groups: async () => { const value = await listGroups(); if (getAdminToken() === session) setGroups(value); },
      accounts: async () => { const value = await listAccounts(); if (getAdminToken() === session) setAccounts(value); },
      prices: async () => { const value = await listPrices(); if (getAdminToken() === session) setPrices(value); },
      users: async () => { const value = await listTenants(); if (getAdminToken() === session) setUsers(value); },
      redeem: async () => { const value = await listRedeemCodes(); if (getAdminToken() === session) setRedeemCodes(value); },
      settings: async () => { const value = await getSettings(); if (getAdminToken() === session) setSettings(value); },
      proxies: async () => { const value = await listProxies(); if (getAdminToken() === session) setProxiesState(value); },
    };
    const pending = routeData.flatMap((key) => {
      const cached = adminRequests.current.get(key);
      if (cached?.session === session && !force) {
        if (cached.pending) return [cached.pending];
        if (cached.fetchedAt && Date.now() - cached.fetchedAt < 15_000) return [];
      }
      const entry: { session: string; pending?: Promise<void>; fetchedAt?: number; settled?: boolean } = {
        session,
        settled: cached?.session === session && cached.settled,
      };
      const request = (async () => {
        // A refresh after a mutation must run after any earlier read of the same resource.
        if (cached?.session === session) await cached.pending;
        if (getAdminToken() !== session) return;
        try {
          await tasks[key]();
          entry.fetchedAt = Date.now();
        } catch (error) {
          if (getAdminToken() !== session) return;
          if (error instanceof ApiError && error.status === 401) clearExpiredSession(true, false);
          else notify(error instanceof Error ? error.message : '加载页面数据失败', 'error');
        } finally {
          entry.pending = undefined;
          entry.settled = true;
        }
      })();
      entry.pending = request;
      adminRequests.current.set(key, entry);
      return [request];
    });
    setLoading(pending.length > 0);
    await Promise.all(pending);
    if (adminRefreshRun.current === run) setLoading(false);
  }, [viewKey, authChecked, isConsole, isAdmin, currentUser?.id, clearExpiredSession, notify]);

  useEffect(() => { void loadAdminView(false); }, [loadAdminView]);

  useEffect(() => {
    if (!authChecked || !isConsole || !isAdmin) {
      setNodeService(null);
      return;
    }
    const controller = new AbortController();
    const refresh = () => {
      if (document.hidden) return;
      void getNodeServiceStatus(controller.signal).then(status => {
        if (!controller.signal.aborted) setNodeService(status);
      }).catch(() => {});
    };
    refresh();
    const timer = window.setInterval(refresh, 10_000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      controller.abort();
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [authChecked, isConsole, isAdmin, currentUser?.id]);

  useEffect(() => {
    if (!isConsole) return;
    let active = true;
    void getPublicVersion().then((value) => { if (active) setVersion(value); }).catch(() => null);
    return () => { active = false; };
  }, [isConsole]);

  useEffect(() => {
    if (!isConsole || !isAdmin || !authChecked) {
      setVersionCheck(null);
      return;
    }
    let active = true;
    const refresh = () => {
      if (document.visibilityState === 'hidden') return;
      void checkAdminVersion().then((value) => {
        if (active) setVersionCheck(value);
      }).catch(() => null);
    };
    refresh();
    const interval = window.setInterval(refresh, 10 * 60 * 1000);
    return () => { active = false; window.clearInterval(interval); };
  }, [isConsole, isAdmin, authChecked]);

  async function refreshVersionCheck(force = false) {
    setCheckingVersion(true);
    setVersionError(null);
    try {
      setVersionCheck(await checkAdminVersion(force));
    } catch (error) {
      setVersionError(error instanceof Error ? error.message : '暂时无法检查更新');
    } finally {
      setCheckingVersion(false);
    }
  }

  const refreshCurrentView = useCallback(() => loadAdminView(true), [loadAdminView]);

  async function handleLogout() {
    setAvatarOpen(false);
    setMobileNavOpen(false);
    writeBootSnapshot(null);
    adminRequests.current.clear();
    setOverview(null);
    setGroups([]);
    setAccounts([]);
    setPrices([]);
    setUsers([]);
    setRedeemCodes([]);
    setSettings(null);
    setProxiesState({ configured: false, proxies: {}, pool_items: [], clash_subscriptions: [], bound_counts: {} });
    await logoutSession();
    setAdminToken('');
    setCurrentUser(null);
    setHasTokenAccess(false);
    setBalanceNano(null);
    setTodaySpendNano(null);
    notify('已退出登录', 'info');
    navigate('/');
  }

  const navGroups: {
    group: string;
    items: { path: string; key: ViewKey; label: string; icon: ReactNode; adminOnly?: boolean }[];
  }[] = useMemo(
    () => [
      {
        group: '概览与审计',
        items: [
          {
            path: '/console',
            key: 'overview',
            label: '数据总览',
            icon: <LayoutDashboard className="h-4 w-4" />,
            adminOnly: true,
          },
        ],
      },
      {
        group: '使用与接入',
        items: [
          {
            path: '/portal/keys',
            key: 'keys',
            label: 'API 密钥',
            icon: <KeyRound className="h-4 w-4" />,
          },
          ...(canUseSelfAccounts
            ? [
                {
                  path: '/portal/accounts',
                  key: 'self_accounts' as ViewKey,
                  label: '我的账号',
                  icon: <Server className="h-4 w-4" />,
                },
              ]
            : []),
          {
            path: '/portal/models',
            key: 'models',
            label: '模型广场',
            icon: <Layers className="h-4 w-4" />,
          },
          {
            path: '/studio',
            key: 'studio',
            label: '生图工作台',
            icon: <ImageIcon className="h-4 w-4" />,
          },
          {
            path: isAdmin ? '/console/logs' : '/portal/usage',
            key: 'usage',
            label: '使用记录',
            icon: <FileText className="h-4 w-4" />,
          },
          {
            path: '/portal/monitor',
            key: 'monitor',
            label: '渠道状态',
            icon: <Activity className="h-4 w-4" />,
          },
          {
            path: '/portal/billing',
            key: 'billing',
            label: '余额与充值',
            icon: <Wallet className="h-4 w-4" />,
          },
          {
            path: '/portal/aff',
            key: 'aff',
            label: '邀请返利',
            icon: <Gift className="h-4 w-4" />,
          },
          {
            path: '/portal/rewards',
            key: 'rewards',
            label: '签到奖励',
            icon: <Gift className="h-4 w-4" />,
          },
        ],
      },
      {
        group: '网关与运营',
        items: [
          {
            path: '/console/groups',
            key: 'groups',
            label: '分组管理',
            icon: <Layers className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/channels',
            key: 'channels',
            label: '渠道管理',
            icon: <Server className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/pricing',
            key: 'pricing',
            label: '模型定价',
            icon: <Coins className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/proxies',
            key: 'proxies',
            label: '代理出站',
            icon: <Network className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/users',
            key: 'users',
            label: '用户管理',
            icon: <Users className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/redeem',
            key: 'redeem',
            label: '兑换码管理',
            icon: <Ticket className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/announcements',
            key: 'announcements',
            label: '公告管理',
            icon: <Megaphone className="h-4 w-4" />,
            adminOnly: true,
          },
          {
            path: '/console/settings',
            key: 'settings',
            label: '系统设置',
            icon: <Settings className="h-4 w-4" />,
            adminOnly: true,
          },
        ],
      },
    ],
    [canUseSelfAccounts, isAdmin],
  );

  const visibleNavGroups = useMemo(
    () =>
      navGroups
        .map((g) => ({
          ...g,
          items: g.items.filter((i) => !i.adminOnly || isAdmin),
        }))
        .filter((g) => g.items.length > 0),
    [navGroups, isAdmin],
  );

  const commandActions: CommandAction[] = useMemo(() => {
    const pageActions: CommandAction[] = visibleNavGroups.flatMap((g) =>
      g.items.map((item) => ({
        id: `nav-${item.path}`,
        label: item.label,
        group: g.group,
        keywords: `${item.label} ${item.path}`,
        icon: item.icon,
        onSelect: () => navigate(item.path),
      })),
    );
    return [
      ...pageActions,
      {
        id: 'act-docs',
        label: 'API 文档',
        group: '页面导航',
        keywords: 'docs 接入文档 指南 Agent',
        icon: <BookOpen className="h-4 w-4" />,
        onSelect: () => navigate('/docs'),
      },
      {
        id: 'act-models',
        label: '前往模型与定价广场',
        group: '页面导航',
        keywords: 'models pricing plaza',
        icon: <Coins className="h-4 w-4" />,
        onSelect: () => navigate('/portal/models'),
      },
      {
        id: 'act-toggle-theme',
        label: dark ? '切换到浅色极简模式' : '切换到暗色黑曜石模式',
        group: '快捷操作',
        keywords: 'theme dark light',
        icon: dark ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />,
        onSelect: toggleTheme,
      },
    ];
  }, [visibleNavGroups, navigate, dark, toggleTheme]);

  // Public Showcase & Docs Routes
  if (unknownPath || path === '/' || path === '/models' || path === '/docs') {
    return (
      <>
        <Suspense fallback={<div className="mx-auto max-w-6xl p-5"><PageLoading /></div>}>
        <LandingPage
          path={unknownPath ? '/' : path}
          navigate={navigate}
          dark={dark}
          onToggleDark={toggleTheme}
          currentUser={currentUser}
          hasAdminAccess={isAdmin}
        />
        </Suspense>
        <ToastViewport items={toasts} onDismiss={dismissToast} />
      </>
    );
  }

  // Auth Routes
  if (path === '/login' || path === '/register') {
    if (authChecked && (currentUser || hasTokenAccess)) {
      navigate(isAdmin ? '/console' : '/portal/keys', true);
      return null;
    }
    return (
      <>
        <Suspense fallback={<div className="mx-auto max-w-md px-5 pt-24"><LoadingSkeleton layout="dialog" label="正在加载登录页面" /></div>}>
        <LoginPage
          path={path}
          navigate={navigate}
          dark={dark}
          onToggleDark={toggleTheme}
          site={siteSettings}
          onLoginSuccess={(user) => {
            setCurrentUser(user);
            setBalanceNano(user.balance_nano_cny);
            setHasTokenAccess(true);
            notify(`欢迎回来，${user.username}`, 'success');
            navigate(user.role === 'admin' ? '/console' : '/portal/keys');
          }}
        />
        </Suspense>
        <ToastViewport items={toasts} onDismiss={dismissToast} />
      </>
    );
  }

  if (!authChecked) {
    return (
      <div className="min-h-screen bg-[#F5F6F7] dark:bg-[#09090B]">
        <div className="mx-auto max-w-[1680px] p-5 md:pl-[17rem]"><PageLoading /></div>
      </div>
    );
  }

  if (!currentUser && !hasTokenAccess) {
    navigate('/login', true);
    return null;
  }

  // Guard admin-only routes cleanly (渠道监控 & 使用记录开放给全部已登录用户)
  const adminOnlyViews: ViewKey[] = [
    'overview',
    'groups',
    'channels',
    'pricing',
    'proxies',
    'users',
    'redeem',
    'announcements',
    'settings',
  ];
  if (!isAdmin && adminOnlyViews.includes(viewKey)) {
    navigate('/portal/keys', true);
    return null;
  }

  const displayName = currentUser?.username || '管理员 Root';
  const displayEmail = currentUser?.email || (isAdmin ? 'admin@refract.local' : 'user@refract.local');
  const avatarInitial = displayName.slice(0, 1).toUpperCase();

  const activeTitle =
    operationsPage?.label ?? visibleNavGroups.flatMap((g) => g.items).find((i) => i.key === viewKey)?.label ?? '控制台';

  const siteBrandName = siteSettings?.site_name?.trim() || 'Refract';
  const siteBrandSubtitle = siteSettings?.site_subtitle?.trim() || '全协议 AI 中转网关';
  const siteContactText = siteSettings?.contact_text?.trim() || '';
  const latestAnnStamp = publicAnnouncements[0]
    ? `${publicAnnouncements[0].id}:${publicAnnouncements[0].updated_at}`
    : '';
  const hasUnreadAnnouncement = Boolean(latestAnnStamp && latestAnnStamp !== bellSeenStamp);
  const versionBadge = version && (
    <span className="hidden shrink-0 font-mono-num text-[11px] text-neutral-500 lg:inline-flex dark:text-neutral-400">
      {isAdmin ? (
        <button
          type="button"
          className={`inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 ${versionCheck?.has_update ? 'border-blue-400/60 bg-blue-500/10 text-blue-700 hover:bg-blue-500/20 dark:border-blue-400/50 dark:text-blue-300' : 'border-neutral-300/80 hover:bg-neutral-200/60 dark:border-white/15 dark:hover:bg-white/8'}`}
          aria-label={versionCheck?.has_update ? `版本 v${version.version}，有可用更新` : `版本 v${version.version}`}
          onClick={() => {
            setMobileNavOpen(false);
            setVersionOpen(true);
            if (!versionCheck) void refreshVersionCheck();
          }}
        >
          v{version.version}
          {versionCheck?.has_update && <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-blue-500" />}
        </button>
      ) : <span className="inline-flex rounded-md border border-neutral-300/80 px-1.5 py-0.5 dark:border-white/15">v{version.version}</span>}
    </span>
  );

  const openAnnouncementsDialog = () => {
    setAnnouncementsOpen(true);
    if (latestAnnStamp) {
      setBellSeenStamp(latestAnnStamp);
      try {
        localStorage.setItem(SEEN_BELL_KEY, latestAnnStamp);
      } catch {
        // ignore storage quota errors
      }
    }
  };

  const dismissPopupAnnouncement = () => {
    if (popupAnnouncement) {
      markSeenPopupStamp(`${popupAnnouncement.id}:${popupAnnouncement.updated_at}`);
    }
    setPopupAnnouncement(null);
  };

  return (
    <div className="min-h-screen bg-[#F5F6F7] text-[#111113] dark:bg-[#09090B] dark:text-[#FAFAFA]">
      {/* Subtle background refresh bar during F5 SWR revalidation */}
      {loading && (
        <div className="delayed-loading fixed inset-x-0 top-0 z-50 h-0.5 overflow-hidden bg-transparent" aria-hidden="true">
          <div className="h-full w-1/3 animate-pulse bg-gradient-to-r from-emerald-500 via-cyan-400 to-emerald-500" />
        </div>
      )}
      <div className="flex min-h-screen">
        <AnimatePresence>
          {mobileNavOpen && (
            <motion.div
              aria-hidden="true"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.16 }}
              onClick={closeMobileNav}
              className="fixed inset-0 z-60 bg-black/50 md:hidden"
            />
          )}
        </AnimatePresence>
        <aside
          id="console-sidebar"
          aria-label="控制台侧边栏"
          role={mobileNavOpen ? 'dialog' : undefined}
          aria-modal={mobileNavOpen || undefined}
          className={`console-sidebar fixed inset-y-0 left-0 z-70 flex h-dvh w-[min(272px,85vw)] shrink-0 flex-col border-r border-neutral-200/80 bg-[#F7F8F9] md:sticky md:top-0 md:z-auto md:w-64 dark:border-white/8 dark:bg-[#0A0A0C] ${mobileNavOpen ? 'console-sidebar-open shadow-2xl' : ''} ${sidebarCollapsed ? 'md:hidden' : 'md:flex'}`}
        >
          <div className="flex h-15 shrink-0 items-center gap-2.5 border-b border-neutral-200/70 px-3.5 md:h-16 dark:border-white/8">
            <button ref={mobileNavClose} type="button" onClick={closeMobileNav} aria-label="关闭导航菜单"
              className="flex size-8 shrink-0 items-center justify-center rounded-lg text-neutral-600 hover:bg-neutral-200/60 md:hidden dark:text-neutral-300 dark:hover:bg-white/8">
              <X className="size-4" />
            </button>
            {siteSettings?.site_logo_data_url ? (
              <img src={siteSettings.site_logo_data_url} alt="" className="size-7 shrink-0 rounded-lg object-cover" />
            ) : (
              <PrismLogo size={28} className="shrink-0" />
            )}
            <div className="min-w-0 flex-1">
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="truncate text-sm font-bold tracking-tight text-neutral-900 dark:text-white">{siteBrandName}</span>
                {versionBadge}
              </div>
              <div className="truncate text-[11px] text-neutral-500 dark:text-neutral-400">{siteBrandSubtitle}</div>
            </div>
          </div>

          <div className="hide-scrollbar min-h-0 flex-1 overflow-y-auto overscroll-contain px-3.5 pt-3.5 pb-4">
            <button type="button" onClick={() => { setMobileNavOpen(false); setAvatarOpen(false); setCmdOpen(true); }}
              className="pill-btn h-9 w-full justify-between px-2.5 text-xs">
              <span className="inline-flex items-center gap-2">
                <Search className="size-4 text-neutral-400" />
                搜索页面
              </span>
              <kbd className="hidden rounded border border-neutral-200/90 bg-white px-1.5 py-0.5 text-[10px] text-neutral-500 md:inline dark:border-white/10 dark:bg-white/6 dark:text-neutral-400">
                {navigator.platform.startsWith('Mac') ? '⌘K' : 'Ctrl K'}
              </kbd>
            </button>

            {currentUser && (
              <section aria-label="账户用量与充值" className="mt-3 border-b border-neutral-200/70 pb-3 dark:border-white/8">
                <dl className="console-wallet space-y-1.5 rounded-xl px-3 py-2.5 text-xs">
                  <div className="flex items-center justify-between gap-2">
                    <dt className="inline-flex shrink-0 items-center gap-1.5 font-medium text-neutral-700 dark:text-neutral-200">
                      <Wallet className="size-3.5 text-emerald-600 dark:text-emerald-400" />余额
                    </dt>
                    <dd className="font-mono-num min-w-0 truncate font-semibold text-neutral-900 dark:text-white" data-testid="sidebar-balance">
                      {balanceNano == null ? '—' : formatCnyShort(balanceNano)}
                    </dd>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-[11px]">
                    <dt className="shrink-0 text-neutral-500 dark:text-neutral-400">今日已用</dt>
                    <dd className="font-mono-num min-w-0 truncate font-medium text-neutral-700 dark:text-neutral-200" data-testid="sidebar-today-spend">
                      {todaySpendNano == null ? '—' : formatCnyShort(todaySpendNano)}
                    </dd>
                  </div>
                </dl>
                <div className="mt-2 grid grid-cols-2 gap-1.5">
                  <button type="button" onClick={() => openSidebarPage('/portal/billing')} className="btn-primary h-8 text-xs">
                    <Coins className="size-3.5" />充值
                  </button>
                  <button type="button" onClick={() => openSidebarPage('/portal/usage')} className="btn-secondary h-8 text-xs">
                    <ChartNoAxesCombined className="size-3.5" />用量
                  </button>
                </div>
              </section>
            )}

            <nav aria-label="控制台导航" className="mt-4 space-y-4">
              {visibleNavGroups.map((grp) => (
                <div key={grp.group}>
                  <div className="mb-1.5 px-2.5 text-xs font-semibold text-neutral-500 dark:text-neutral-400">{grp.group}</div>
                  <div className="space-y-0.5">
                    {grp.items.map((item) => {
                      const active = item.key === viewKey && !operationsPage;
                      return (
                        <button key={item.path} type="button" onClick={() => openSidebarPage(item.path)}
                          aria-current={active ? 'page' : undefined}
                          className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-sm font-medium transition-colors ${active
                            ? 'bg-neutral-200/75 text-neutral-900 dark:bg-white/9 dark:text-white'
                            : 'text-neutral-600 hover:bg-neutral-200/50 hover:text-neutral-900 dark:text-neutral-400 dark:hover:bg-white/5 dark:hover:text-neutral-100'}`}>
                          {item.icon}
                          <span className="min-w-0 truncate">{item.label}</span>
                        </button>
                      );
                    })}
                    {grp.group === '网关与运营' && renderOperations()}
                  </div>
                </div>
              ))}
            </nav>
          </div>

          {isAdmin && nodeService?.paused && (
            <NodeServiceNotice status={nodeService} onUpdate={setNodeService} onNotify={notify} />
          )}
          <div className="relative z-10 flex shrink-0 items-center gap-2 border-t border-neutral-200/80 px-3 py-2 pb-[max(0.5rem,env(safe-area-inset-bottom))] dark:border-white/8">
            <button ref={avatarBtnRef} type="button" aria-label={`用户菜单 · ${displayName}`}
              aria-expanded={avatarOpen} aria-controls={avatarOpen ? 'console-user-menu' : undefined}
              onClick={() => setAvatarOpen((open) => !open)}
              className="flex min-w-0 flex-1 items-center gap-2.5 rounded-xl px-1.5 py-1.5 text-left transition hover:bg-neutral-200/55 dark:hover:bg-white/7">
              <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-emerald-500/12 text-xs font-bold text-emerald-700 dark:text-emerald-300">
                {avatarInitial}
              </span>
              <span className="min-w-0 flex-1 truncate text-sm font-semibold text-neutral-900 dark:text-neutral-100">{displayName}</span>
              <ChevronsUpDown className="mr-0.5 size-3.5 shrink-0 text-neutral-400" />
            </button>
            <HoverCard align="right" side="top" widthClass="w-56" trigger={
              <button type="button" aria-label="API 文档" onClick={() => openSidebarPage('/docs')}
                className="btn-secondary h-8 gap-1.5 px-2 text-xs"><BookOpen className="size-4" /><span className="whitespace-nowrap">文档</span></button>
            }>
              <p className="font-semibold">API 文档</p>
              <p className="mt-1 leading-relaxed text-neutral-500 dark:text-neutral-400">首次调用、端点参数和 Agent 一键接入。</p>
            </HoverCard>
            {avatarOpen && (
              <div ref={avatarMenuRef} id="console-user-menu"
                className="hide-scrollbar surface-card absolute inset-x-2 bottom-full mb-2 max-h-[calc(100dvh-5rem)] overflow-y-auto rounded-xl border border-neutral-200/90 p-2 shadow-xl dark:border-white/12">
                <div className="surface-subtle rounded-lg px-2.5 py-2">
                  <div className="flex items-center justify-between gap-2 text-xs font-semibold">
                    <span className="min-w-0 truncate">{displayName}</span>
                    <span className="shrink-0 rounded bg-emerald-500/12 px-1.5 py-0.5 text-[10px] text-emerald-700 dark:text-emerald-300">{isAdmin ? '管理员' : '用户'}</span>
                  </div>
                  <p className="mt-0.5 truncate text-[11px] text-neutral-500 dark:text-neutral-400">{displayEmail}</p>
                </div>
                <dl className="space-y-1.5 px-2.5 py-2.5 text-[11px]">
                  {currentUser && <div className="flex justify-between gap-2">
                    <dt className="text-neutral-500 dark:text-neutral-400">余额</dt>
                    <dd className="font-mono-num font-semibold">{balanceNano == null ? '—' : formatCnyShort(balanceNano)}</dd>
                  </div>}
                  <div className="flex justify-between gap-2">
                    <dt className="text-neutral-500 dark:text-neutral-400">账号总并发</dt>
                    <dd className="font-mono-num font-semibold">{currentUser?.concurrency_limit ?? 5}</dd>
                  </div>
                </dl>
                {siteContactText && (
                  <button type="button" onClick={async () => {
                    if (await copyTextToClipboard(siteContactText, () => notify('复制联系方式失败', 'error'))) {
                      notify('已复制联系方式', 'success');
                    }
                  }} className="surface-subtle mb-1.5 block w-full rounded-lg px-2.5 py-1.5 text-left text-[11px]">
                    <span className="text-neutral-500 dark:text-neutral-400">复制联系方式</span>
                    <span className="block wrap-anywhere font-medium">{siteContactText}</span>
                  </button>
                )}
                <div className="space-y-0.5 border-y border-neutral-200/70 py-1 dark:border-white/8">
                  {[
                    { label: 'API 密钥管理', target: '/portal/keys', Icon: KeyRound },
                    { label: '生图工作台', target: '/studio', Icon: ImageIcon },
                    { label: '模型与定价广场', target: '/portal/models', Icon: Coins },
                  ].map(({ label, target, Icon }) => (
                    <button key={target} type="button" onClick={() => openSidebarPage(target)}
                      className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs hover:bg-neutral-100 dark:hover:bg-white/6">
                      <Icon className="size-3.5 text-neutral-400" />{label}
                    </button>
                  ))}
                  <button type="button" onClick={toggleTheme}
                    className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs hover:bg-neutral-100 dark:hover:bg-white/6">
                    {dark ? <Sun className="size-3.5 text-neutral-400" /> : <Moon className="size-3.5 text-neutral-400" />}
                    {dark ? '切换浅色外观' : '切换暗色外观'}
                  </button>
                </div>
                <button type="button" onClick={handleLogout}
                  className="mt-1 flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs font-semibold text-rose-600 hover:bg-rose-500/10 dark:text-rose-400">
                  <LogOut className="size-3.5" />退出登录
                </button>
              </div>
            )}
          </div>
        </aside>

        <div className="flex min-w-0 flex-1 flex-col" inert={mobileNavOpen}>
          <header className="sticky top-0 z-30 flex h-14 items-center justify-between gap-2 border-b border-neutral-200/80 bg-white/85 px-3.5 backdrop-blur-xl sm:h-16 sm:px-5 dark:border-white/8 dark:bg-[#09090B]/85">
            <div className="flex min-w-0 items-center gap-2.5">
              <button ref={mobileNavTrigger} type="button" onClick={() => { setAvatarOpen(false); setMobileNavOpen(true); }}
                aria-label="打开导航菜单" aria-controls="console-sidebar" aria-expanded={mobileNavOpen}
                className="btn-secondary size-8 shrink-0 p-0 md:hidden">
                <Menu className="size-4" />
              </button>
              <button type="button" onClick={() => { setAvatarOpen(false); setSidebarCollapsed((collapsed) => !collapsed); }}
                aria-label={sidebarCollapsed ? '展开侧边栏' : '收起侧边栏'} aria-controls="console-sidebar" aria-expanded={!sidebarCollapsed}
                className="btn-secondary hidden size-8 shrink-0 p-0 md:inline-flex">
                {sidebarCollapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
              </button>
              <h1 className="min-w-0 truncate text-sm font-semibold text-neutral-900 sm:text-base dark:text-white">{activeTitle}</h1>
            </div>
            <div className="flex shrink-0 items-center gap-1.5 sm:gap-2">
              <Tooltip content="站点公告">
                <button type="button" onClick={openAnnouncementsDialog} aria-label="站点公告" className="btn-secondary relative size-8 p-0">
                  <Bell className="size-4" />
                  {hasUnreadAnnouncement && <span className="absolute top-1 right-1 size-2 rounded-full bg-rose-500 ring-2 ring-white dark:ring-[#09090B]" />}
                </button>
              </Tooltip>
              <Tooltip content="切换明暗主题">
                <button type="button" onClick={toggleTheme} aria-label="切换明暗主题" className="btn-secondary size-8 p-0">
                  {dark ? <Sun className="size-4" /> : <Moon className="size-4" />}
                </button>
              </Tooltip>
              {balanceNano != null && (
                <button type="button" onClick={() => openSidebarPage('/portal/billing')} aria-label={`余额 ${formatCnyShort(balanceNano)}`}
                  className="console-wallet font-mono-num hidden h-8 items-center gap-1.5 rounded-lg px-2.5 text-xs font-semibold md:inline-flex">
                  <Wallet className="size-3.5 text-emerald-600 dark:text-emerald-400" />{formatCnyShort(balanceNano)}
                </button>
              )}
            </div>
          </header>

          <main className="mx-auto w-full max-w-[1680px] flex-1 p-3 sm:px-5 sm:py-5">
            <AnimatePresence mode="wait">
              <motion.div
                key={viewKey}
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
              >
                <ConsoleErrorBoundary>
                <Suspense fallback={viewKey === 'studio' ? null : <PageLoading />}>
                {adminDataPending ? <PageLoading /> : <>
                {viewKey === 'overview' && isAdmin && (
                  <OverviewPage
                    overview={overview}
                    onNavigate={navigate}
                    onOpenModelLogs={(model) => {
                      setUsageInitialModel(model);
                      navigate('/console/logs');
                    }}
                  />
                )}
                {viewKey === 'usage' && (
                  <UsageRecordsPage
                    key={isAdmin && path === '/console/logs' ? 'admin-usage' : 'personal-usage'}
                    isAdmin={isAdmin}
                    personalView={path !== '/console/logs'}
                    initialUserQuery={usageInitialUser}
                    onConsumeInitialUserQuery={() => setUsageInitialUser(undefined)}
                    initialModelFilter={usageInitialModel}
                    onConsumeInitialModelFilter={() => setUsageInitialModel(undefined)}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'keys' && <ApiKeysPage key={rewardClaimRevision} onNotify={notify} />}
                {viewKey === 'rewards' && <RewardsPage onNotify={notify} onNavigate={navigate} />}
                {viewKey === 'self_accounts' && <MyAccountsPage onNotify={notify} />}
                {viewKey === 'models' && <ModelMarketplaceView compact onNotify={notify} />}
                {viewKey === 'studio' && <StudioPage notify={notify} onNavigate={navigate} />}
                {viewKey === 'monitor' && <ChannelMonitorPage isAdmin={isAdmin} onNotify={notify} />}
                {viewKey === 'billing' && (
                  <BalancePage onNotify={notify} onBalanceChanged={refreshBalance} />
                )}
                {viewKey === 'aff' && (
                  <AffiliatePage onNotify={notify} onBalanceChanged={refreshBalance} />
                )}
                {viewKey === 'groups' && isAdmin && (
                  <GroupsPage
                    groups={groups}
                    accounts={accounts}
                    prices={prices}
                    onRefresh={refreshCurrentView}
                    onNavigate={navigate}
                    onOpenGroupChannels={(gid) => {
                      setChannelsInitialGroupFilter(gid);
                      navigate('/console/channels');
                    }}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'channels' && isAdmin && (
                  <ChannelsPage
                    groups={groups}
                    accounts={accounts}
                    prices={prices}
                    proxiesState={proxiesState}
                    initialGroupFilter={channelsInitialGroupFilter}
                    onConsumeInitialGroupFilter={() => setChannelsInitialGroupFilter(undefined)}
                    onRefresh={refreshCurrentView}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'pricing' && isAdmin && (
                  <PricingPage
                    prices={prices}
                    accounts={accounts}
                    groups={groups}
                    onRefresh={refreshCurrentView}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'proxies' && isAdmin && (
                  <ProxiesPage
                    proxiesState={proxiesState}
                    accounts={accounts}
                    onRefresh={refreshCurrentView}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'users' && isAdmin && (
                  <UsersPage
                    users={users}
                    groups={groups}
                    onRefresh={refreshCurrentView}
                    onViewUsage={(q) => {
                      setUsageInitialUser(q);
                      navigate('/console/logs');
                    }}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'redeem' && isAdmin && (
                  <RedeemPage
                    redeemCodes={redeemCodes}
                    onRefresh={refreshCurrentView}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'announcements' && isAdmin && (
                  <AnnouncementsPage
                    onRefreshPublic={loadPublicSiteAndAnnouncements}
                    onNotify={notify}
                  />
                )}
                {viewKey === 'settings' && isAdmin && (
                  <SettingsPage
                    key={operationsPage?.path ?? "settings"}
                    operationsView={operationsPage?.view}
                    settings={settings}
                    nodeService={nodeService}
                    onNodeServiceChanged={setNodeService}
                    onRefresh={refreshCurrentView}
                    onSiteSettingsChanged={loadPublicSiteAndAnnouncements}
                    onNotify={notify}
                  />
                )}
                </>}
                </Suspense>
                </ConsoleErrorBoundary>
              </motion.div>
            </AnimatePresence>
          </main>
        </div>
      </div>

      {currentUser && siteSettings?.rewards_enabled && viewKey !== 'rewards' && (
        <Suspense fallback={null}>
          <RewardReminder key={currentUser.id} userId={currentUser.id}
            blocked={announcementsOpen || cmdOpen || mobileNavOpen}
            onClaimed={() => setRewardClaimRevision((revision) => revision + 1)} onNotify={notify} />
        </Suspense>
      )}

      {/* Announcements History Dialog */}
      <Dialog
        open={announcementsOpen}
        onClose={() => setAnnouncementsOpen(false)}
        title="站点公告中心"
        description={
          publicAnnouncements.length > 0
            ? `当前共 ${publicAnnouncements.length} 条有效公告`
            : '暂无展示中的系统公告'
        }
        maxWidthClass="max-w-2xl"
      >
        {publicAnnouncements.length === 0 ? (
          <div className="rounded-xl border border-dashed border-neutral-200 py-10 text-center text-xs text-neutral-400 dark:border-white/10">
            当前暂无公告内容
          </div>
        ) : (
          <div className="max-h-[65dvh] space-y-3 overflow-y-auto pr-1">
            {publicAnnouncements.map((ann) => (
              <div
                key={ann.id}
                className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-4 dark:border-white/10 dark:bg-white/[0.03]"
              >
                <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                  <div className="text-sm font-semibold text-neutral-900 dark:text-white">
                    {ann.title}
                  </div>
                  <div className="font-mono-num text-[11px] text-neutral-400">
                    {new Date(ann.updated_at || ann.created_at).toLocaleString('zh-CN')}
                  </div>
                </div>
                <MarkdownRenderer content={ann.content_markdown} />
              </div>
            ))}
          </div>
        )}
      </Dialog>

      {/* One-time Popup Announcement Dialog */}
      <Dialog
        open={Boolean(popupAnnouncement)}
        onClose={dismissPopupAnnouncement}
        title={popupAnnouncement?.title || '系统公告'}
        maxWidthClass="max-w-xl"
      >
        {popupAnnouncement && (
          <div className="space-y-4">
            <div className="max-h-[55dvh] overflow-y-auto rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-4 dark:border-white/10 dark:bg-white/[0.03]">
              <MarkdownRenderer content={popupAnnouncement.content_markdown} />
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={dismissPopupAnnouncement}
                className="btn-primary h-9 px-4 text-xs"
              >
                我已知晓
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {isAdmin && version && (
        <VersionDialog
          open={versionOpen}
          onClose={() => setVersionOpen(false)}
          currentVersion={version.version}
          result={versionCheck}
          checking={checkingVersion}
          error={versionError}
          onCheck={() => void refreshVersionCheck(true)}
        />
      )}
      <CommandPalette open={cmdOpen} onClose={() => setCmdOpen(false)} actions={commandActions} />
      <ToastViewport items={toasts} onDismiss={dismissToast} />
    </div>
  );
}

export default App;
