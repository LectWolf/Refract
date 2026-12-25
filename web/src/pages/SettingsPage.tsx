import { useAffiliatePagination } from '../lib/useAffiliatePagination';
import { Pagination } from '../components/ui/Pagination';
import { commissionSource } from '../components/LedgerBadge';
import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent } from 'react';
import {
  Activity,
  Code2,
  CreditCard,
  Database,
  Edit3,
  ExternalLink,
  Eye,
  Gift,
  Globe,
  ImagePlus,
  Mail,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Send,
  Server,
  Shield,
  ShieldAlert,
  Trash2,
  UserCheck,
  X,
} from 'lucide-react';
import { BalanceAlertForm } from '../components/BalanceAlertForm';
import { MarkdownRenderer } from '../components/MarkdownRenderer';
import { PaymentOverview, paymentMethodLabel, paymentStatusLabel } from '../components/PaymentOverview';
import { PrismLogo } from '../components/PrismLogo';
import { RewardSettingsForm } from '../components/RewardSettingsForm';
import { WechatPaymentSettingsCard } from '../components/WechatPaymentSettingsCard';
import { Dialog } from '../components/ui/Dialog';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import { Switch } from '../components/ui/Switch';
import {
  clearRiskControlBlocks,
  checkAdminVersion,
  createErrorPassthroughRule,
  deleteErrorPassthroughRule,
  deletePaymentProvider,
  getAdminAffOverview,
  listAdminPaymentOrders,
  listErrorPassthroughRules,
  listRiskControlBlocks,
  normalizeErrorMessage,
  refundAdminPaymentOrder,
  setLogRetention,
  setNodeServiceSettings,
  syncCodexClientVersion,
  previewEmail,
  testSmtpEmail,
  triggerUpstreamRateProbe,
  unblockRiskControlSession,
  updateErrorPassthroughRule,
  updateGeneralSettings,
} from '../lib/api';
import { cnyToNano, formatCnyShort, nanoToCnyNumber } from '../lib/format';
import type {
  AdminAffOverview,
  AdminPaymentOrderItem,
  ApiEndpointConfig,
  CyberBlockedSession,
  EmailTemplateConfig,
  ErrorPassthroughRule,
  NodeServiceStatus,
  PaymentProviderInstance,
  SettingsData,
  UpstreamProbeRuntimeStatus,
  VersionCheckResult,
} from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import type { ToastAction } from '../components/ui/Toast';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';

type EmailTemplateKey = 'register_verify' | 'password_reset' | 'recharge_success' | 'low_balance' | 'channel_low_balance' | 'wechat_payment_offline' | 'login_alert';

const EMAIL_TEMPLATE_META: {
  key: EmailTemplateKey;
  label: string;
  desc: string;
  vars: string[];
  defaultSubject: string;
}[] = [
  {
    key: 'register_verify',
    label: '注册验证码',
    desc: '新用户注册邮箱身份核验',
    vars: ['{{site_name}}', '{{code}}', '{{expires_minutes}}', '{{contact_text}}'],
    defaultSubject: '您的 {{site_name}} 注册验证码',
  },
  {
    key: 'password_reset',
    label: '忘记密码',
    desc: '找回密码 / 重置密码验证码',
    vars: ['{{site_name}}', '{{username}}', '{{code}}', '{{expires_minutes}}', '{{contact_text}}'],
    defaultSubject: '{{site_name}} 密码重置验证码',
  },
  {
    key: 'recharge_success',
    label: '充值通知',
    desc: '卡密兑换 / 充值到账提醒',
    vars: [
      '{{site_name}}',
      '{{username}}',
      '{{amount}}',
      '{{balance}}',
      '{{method}}',
      '{{order_no}}',
      '{{time}}',
      '{{contact_text}}',
    ],
    defaultSubject: '{{site_name}} 充值到账通知 (+¥{{amount}})',
  },
  {
    key: 'low_balance',
    label: '余额提醒',
    desc: '账户余额低于用户设定的金额时发送',
    vars: ['{{site_name}}', '{{username}}', '{{balance}}', '{{threshold}}', '{{contact_text}}'],
    defaultSubject: '{{site_name}} 余额不足提醒',
  },
  {
    key: 'channel_low_balance',
    label: '渠道余额提醒',
    desc: '平台渠道余额低于提醒金额时发送给管理员',
    vars: ['{{site_name}}', '{{channel_name}}', '{{balance}}', '{{threshold}}', '{{contact_text}}'],
    defaultSubject: '{{site_name}} 渠道余额不足提醒 · {{channel_name}}',
  },
  {
    key: 'wechat_payment_offline',
    label: '微信收款离线',
    desc: '微信收款监听不可用时通知指定管理员',
    vars: ['{{site_name}}', '{{contact_text}}'],
    defaultSubject: '{{site_name}} 微信收款监听不可用',
  },
  {
    key: 'login_alert',
    label: '安全通知',
    desc: '账号异常登录或重要变更告警',
    vars: ['{{site_name}}', '{{username}}', '{{ip}}', '{{time}}', '{{contact_text}}'],
    defaultSubject: '{{site_name}} 账号安全登录提醒',
  },
];

const PAYMENT_PROVIDER_TYPES: { value: string; label: string; badge: string }[] = [
  { value: 'epay', label: '易支付', badge: '易支付' },
  { value: 'alipay', label: '支付宝官方', badge: '支付宝' },
  { value: 'wechat', label: '微信支付', badge: '微信支付' },
  { value: 'stripe', label: 'Stripe', badge: 'Stripe' },
  { value: 'airwallex', label: 'Airwallex', badge: 'Airwallex' },
];

function createEmptyProviderDraft(providerType = 'alipay'): PaymentProviderInstance {
  const meta = PAYMENT_PROVIDER_TYPES.find((p) => p.value === providerType);
  return {
    id: `pay-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    name: meta?.label || '支付宝官方',
    provider_type: providerType,
    enabled: true,
    allow_refund: false,
    app_id: '',
    private_key: '',
    public_key: '',
    sandbox: false,
    weight: 100,
    endpoint_url: '',
    merchant_id: '',
    merchant_key: '',
  };
}

interface Props {
  settings: SettingsData | null;
  nodeService: NodeServiceStatus | null;
  onNodeServiceChanged: (status: NodeServiceStatus) => void;
  operationsView?: AffAuditTab | "payment_overview" | "payment_orders";
  onRefresh: () => void;
  onSiteSettingsChanged?: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

type SettingsSection =
  | 'general'
  | 'registration'
  | 'payment'
  | 'security'
  | 'risk'
  | 'passthrough'
  | 'upstream'
  | 'aff'
  | 'rewards'
  | 'version';

type AffAuditTab = 'invites' | 'commissions' | 'transfers';

const PRESET_EMAIL_DOMAINS = [
  'gmail.com',
  'qq.com',
  '163.com',
  '126.com',
  'outlook.com',
  'foxmail.com',
  'icloud.com',
];

const NAV_ITEMS: { key: SettingsSection; label: string; desc: string; icon: React.ReactNode }[] = [
  {
    key: 'general',
    label: '通用与站点',
    desc: '品牌 · Logo · API 端点',
    icon: <Globe className="h-4 w-4" />,
  },
  {
    key: 'registration',
    label: '注册与邮件',
    desc: '邮箱白名单 · SMTP · 模板',
    icon: <UserCheck className="h-4 w-4" />,
  },
  {
    key: 'payment',
    label: '支付设置',
    desc: '支付策略 · 服务商管理',
    icon: <CreditCard className="h-4 w-4" />,
  },
  {
    key: 'rewards',
    label: '签到活动',
    desc: '每日额度 · 注册邀请奖励',
    icon: <Gift className="h-4 w-4" />,
  },
  {
    key: 'security',
    label: '安全与整流',
    desc: '接口限流 · 请求整流器',
    icon: <Shield className="h-4 w-4" />,
  },
  {
    key: 'risk',
    label: '风控中心',
    desc: 'Cyber 会话自动屏蔽',
    icon: <ShieldAlert className="h-4 w-4" />,
  },
  {
    key: 'passthrough',
    label: '错误透传规则',
    desc: '上游状态码与响应映射',
    icon: <Code2 className="h-4 w-4" />,
  },
  {
    key: 'upstream',
    label: '上游探测与日志',
    desc: '渠道统计 · 倍率探测 · 分区清理',
    icon: <Activity className="h-4 w-4" />,
  },
  {
    key: 'aff',
    label: '邀请返利 (AFF)',
    desc: '返利策略 · 审计流水',
    icon: <Gift className="h-4 w-4" />,
  },
  {
    key: 'version',
    label: '版本与更新',
    desc: '当前版本 · 检查更新',
    icon: <RefreshCw className="h-4 w-4" />,
  },
];

export function SettingsPage({
  settings,
  nodeService,
  onNodeServiceChanged,
  operationsView,
  onRefresh,
  onSiteSettingsChanged,
  onNotify,
}: Props) {
  const [settingsSection, setSection] = useState<SettingsSection>('general');
  const paymentView = operationsView === 'payment_overview' || operationsView === 'payment_orders';
  const section = operationsView ? paymentView ? 'payment' : 'aff' : settingsSection;
  const [saving, setSaving] = useState(false);
  const [savingNodeSettings, setSavingNodeSettings] = useState(false);

  async function updateNodeSettings(allowWithoutStandby: boolean) {
    if (savingNodeSettings) return;
    setSavingNodeSettings(true);
    try {
      onNodeServiceChanged(await setNodeServiceSettings(allowWithoutStandby));
      onNotify('本站主备设置已保存', 'success');
    } catch (error) {
      onNotify(error instanceof Error ? error.message : '保存主备设置失败', 'error');
    } finally {
      setSavingNodeSettings(false);
    }
  }

  // 1. General & Site
  const [siteName, setSiteName] = useState('Refract');
  const [siteTitle, setSiteTitle] = useState('');
  const [siteSubtitle, setSiteSubtitle] = useState('全协议 AI 中转网关');
  const [siteLogoDataUrl, setSiteLogoDataUrl] = useState('');
  const [contactText, setContactText] = useState('');
  const [statusPageUrl, setStatusPageUrl] = useState('');
  const [primaryApiUrl, setPrimaryApiUrl] = useState('');
  const [extraEndpoints, setExtraEndpoints] = useState<ApiEndpointConfig[]>([]);
  const logoInputRef = useRef<HTMLInputElement | null>(null);

  // 2. Registration, User Defaults & Email SMTP
  const [registrationEnabled, setRegistrationEnabled] = useState(true);
  const [emailVerifyEnabled, setEmailVerifyEnabled] = useState(false);
  const [emailWhitelistEnabled, setEmailWhitelistEnabled] = useState(false);
  const [emailAllowedDomains, setEmailAllowedDomains] = useState<string[]>([
    'gmail.com',
    'qq.com',
    '163.com',
  ]);
  const [domainDraft, setDomainDraft] = useState('');
  const [emailAliasDedupEnabled, setEmailAliasDedupEnabled] = useState(true);
  const [defaultBalanceCny, setDefaultBalanceCny] = useState('0');
  const [defaultConcurrency, setDefaultConcurrency] = useState('5');
  const [defaultRpm, setDefaultRpm] = useState('0');

  const [smtpHost, setSmtpHost] = useState('');
  const [notificationAdminIds, setNotificationAdminIds] = useState<string[]>([]);
  const [smtpPort, setSmtpPort] = useState('465');
  const [smtpUsername, setSmtpUsername] = useState('');
  const [smtpPassword, setSmtpPassword] = useState('');
  const [smtpPasswordSet, setSmtpPasswordSet] = useState(false);
  const [smtpFromName, setSmtpFromName] = useState('Refract');
  const [smtpFromEmail, setSmtpFromEmail] = useState('');
  const [smtpTlsMode, setSmtpTlsMode] = useState('implicit_tls');
  const [smtpSubject, setSmtpSubject] = useState('您的 {{site_name}} 注册验证码');
  const [smtpHtmlTemplate, setSmtpHtmlTemplate] = useState('');
  const [emailTemplates, setEmailTemplates] = useState<Record<string, EmailTemplateConfig>>({});
  const [templateModalOpen, setTemplateModalOpen] = useState(false);
  const [activeTemplateKey, setActiveTemplateKey] = useState<EmailTemplateKey>('register_verify');
  const [templateViewMode, setTemplateViewMode] = useState<'source' | 'preview'>('preview');
  const [previewFrameHeight, setPreviewFrameHeight] = useState(390);
  const [testEmailTo, setTestEmailTo] = useState('');
  const [sendingTestEmail, setSendingTestEmail] = useState(false);

  // 3. Payment (Provider-based Management)
  const [paymentEnabled, setPaymentEnabled] = useState(false);
  const [maxPendingOrders, setMaxPendingOrders] = useState('3');
  const [loadBalanceStrategy, setLoadBalanceStrategy] = useState('round_robin');
  const [cancelLimitEnabled, setCancelLimitEnabled] = useState(false);
  const [cancelLimitWindowVal, setCancelLimitWindowVal] = useState('1');
  const [cancelLimitWindowUnit, setCancelLimitWindowUnit] = useState('hour');
  const [cancelLimitMaxCount, setCancelLimitMaxCount] = useState('10');
  const [alipayForceQr, setAlipayForceQr] = useState(true);
  const [alipayMobileDeeplink, setAlipayMobileDeeplink] = useState(false);
  const [enabledProviderTypes, setEnabledProviderTypes] = useState<string[]>(['alipay']);
  const [paymentMinCny, setPaymentMinCny] = useState('1');
  const [paymentMaxCny, setPaymentMaxCny] = useState('5000');
  const [paymentHelpImage, setPaymentHelpImage] = useState('');
  const [paymentHelpText, setPaymentHelpText] = useState('');
  const [redeemPurchaseUrl, setRedeemPurchaseUrl] = useState('');
  const [paymentProviders, setPaymentProviders] = useState<PaymentProviderInstance[]>([]);
  const helpImgInputRef = useRef<HTMLInputElement | null>(null);
  const [providerModalOpen, setProviderModalOpen] = useState(false);
  const [editingProviderIdx, setEditingProviderIdx] = useState<number | null>(null);
  const [providerDraft, setProviderDraft] = useState<PaymentProviderInstance>(() =>
    createEmptyProviderDraft('alipay'),
  );
  const [paymentOrders, setPaymentOrders] = useState<AdminPaymentOrderItem[]>([]);
  const [ordersLoading, setOrdersLoading] = useState(false);
  const [orderDetails, setOrderDetails] = useState<AdminPaymentOrderItem | null>(null);
  const [refundModal, setRefundModal] = useState<{
    item: AdminPaymentOrderItem;
    step: 1 | 2;
    amountCny: string;
    reason: string;
    deductBalance: boolean;
    force: boolean;
    warning?: string | null;
    submitting: boolean;
  } | null>(null);

  // 4. Security (Rate Limit + Rectifier)
  const [rlEnabled, setRlEnabled] = useState(true);
  const [rlUserRpm, setRlUserRpm] = useState('240');
  const [rlHeavyRpm, setRlHeavyRpm] = useState('60');
  const [rlPublicIpRpm, setRlPublicIpRpm] = useState('300');
  const [rlExemptAdmin, setRlExemptAdmin] = useState(true);

  const [rectEnabled, setRectEnabled] = useState(true);
  const [rectSigEnabled, setRectSigEnabled] = useState(true);
  const [rectBudgetEnabled, setRectBudgetEnabled] = useState(true);
  const [rectCustomPatterns, setRectCustomPatterns] = useState('');

  // 5. Risk Control (Cyber session block)
  const [riskEnabled, setRiskEnabled] = useState(true);
  const [cyberBlockEnabled, setCyberBlockEnabled] = useState(true);
  const [cyberTtlSecs, setCyberTtlSecs] = useState('600');
  const [cyberKeywords, setCyberKeywords] = useState('');
  const [cyberBlocks, setCyberBlocks] = useState<CyberBlockedSession[]>([]);
  const [riskLoading, setRiskLoading] = useState(false);

  // 5b. Error Passthrough Rules
  const [passthroughRules, setPassthroughRules] = useState<ErrorPassthroughRule[]>([]);
  const pendingDeletions = usePendingDeletions();
  const visibleRules = passthroughRules.filter((rule) => !pendingDeletions.has(`error-rule:${rule.id}`));
  const [passthroughLoading, setPassthroughLoading] = useState(false);
  const [ruleModalOpen, setRuleModalOpen] = useState(false);
  const [editingRuleId, setEditingRuleId] = useState<string | null>(null);
  const [rName, setRName] = useState('');
  const [rEnabled, setREnabled] = useState(true);
  const [rPriority, setRPriority] = useState('10');
  const [rCodes, setRCodes] = useState('429, 503');
  const [rKeywords, setRKeywords] = useState('');
  const [rMatchMode, setRMatchMode] = useState<'any' | 'all'>('any');
  const [rPlatforms, setRPlatforms] = useState('');
  const [rPassthroughCode, setRPassthroughCode] = useState(true);
  const [rResponseCode, setRResponseCode] = useState('502');
  const [rPassthroughBody, setRPassthroughBody] = useState(true);
  const [rCustomMsg, setRCustomMsg] = useState('');
  const [rSkipMonitoring, setRSkipMonitoring] = useState(false);
  const [savingRule, setSavingRule] = useState(false);

  // 6. Upstream Probe & Logs
  const [probeEnabled, setProbeEnabled] = useState(true);
  const [probeIntervalMins, setProbeIntervalMins] = useState('30');
  const [channelCacheMinHitPct, setChannelCacheMinHitPct] = useState('10');
  const [channelCacheExcludedUserIds, setChannelCacheExcludedUserIds] = useState<string[]>([]);
  const channelCacheUserOptions = useMemo(() => {
    const options = (settings?.channel_cache_users ?? []).map((user) => ({
      value: user.id, label: user.username, desc: user.email ?? undefined,
    }));
    const known = new Set(options.map((option) => option.value));
    for (const id of settings?.site?.channel_cache_excluded_user_ids ?? []) {
      if (!known.has(id)) options.push({ value: id, label: '已删除用户', desc: id });
    }
    return options;
  }, [settings]);
  const [channelBalanceUsdRate, setChannelBalanceUsdRate] = useState('6.7');
  const [probeMaxMul, setProbeMaxMul] = useState('100');
  const [probeStatus, setProbeStatus] = useState<UpstreamProbeRuntimeStatus | null>(null);
  const [probingNow, setProbingNow] = useState(false);
  const [codexVersionOverride, setCodexVersionOverride] = useState('');
  const [codexVersionSynced, setCodexVersionSynced] = useState('');
  const [codexVersionEffective, setCodexVersionEffective] = useState('0.175.0');
  const [codexAutoSyncEnabled, setCodexAutoSyncEnabled] = useState(true);
  const [codexVersionSyncedAt, setCodexVersionSyncedAt] = useState<string | null>(null);
  const [syncingCodexVersion, setSyncingCodexVersion] = useState(false);
  const [days, setDays] = useState('30');

  // 7. AFF
  const [affEnabled, setAffEnabled] = useState(true);
  const [affRatePct, setAffRatePct] = useState('10');
  const [affMaxCny, setAffMaxCny] = useState('0');
  const [affOverview, setAffOverview] = useState<AdminAffOverview | null>(null);
  const [affLoading, setAffLoading] = useState(false);
  const [settingsAuditTab, setAffAuditTab] = useState<AffAuditTab>('invites');
  const affAuditTab = operationsView && !paymentView ? operationsView : settingsAuditTab;
  const affRecords = useAffiliatePagination(affOverview, affAuditTab);

  // 8. Version & Updates
  const [versionInfo, setVersionInfo] = useState<VersionCheckResult | null>(null);
  const [checkingVersion, setCheckingVersion] = useState(false);

  useEffect(() => {
    if (!settings) return;
    setDays(String(settings.log_retention_days ?? 30));
    if (settings.upstream_probe_status) {
      setProbeStatus(settings.upstream_probe_status);
    }
    const s = settings.site;
    if (!s) return;
    setChannelBalanceUsdRate(String(s.channel_balance_alert?.usd_to_cny ?? 6.7));

    setSiteName(s.site_name || 'Refract');
    setSiteTitle(s.site_title ?? '');
    setSiteSubtitle(s.site_subtitle || '全协议 AI 中转网关');
    setSiteLogoDataUrl(s.site_logo_data_url || '');
    setContactText(s.contact_text || '');
    setStatusPageUrl(s.status_page_url || '');
    setPrimaryApiUrl(s.primary_api_url || '');
    setExtraEndpoints(s.extra_endpoints || []);

    setRegistrationEnabled(s.registration_enabled ?? true);
    setEmailVerifyEnabled(s.email_verify_enabled ?? false);
    setEmailWhitelistEnabled(s.email_whitelist_enabled ?? false);
    setEmailAllowedDomains(s.email_allowed_domains ?? ['gmail.com', 'qq.com', '163.com']);
    setEmailAliasDedupEnabled(s.email_alias_dedup_enabled ?? true);
    setDefaultBalanceCny(String(nanoToCnyNumber(s.default_user_balance_nano_cny ?? 0)));
    setDefaultConcurrency(String(s.default_user_concurrency_limit ?? 5));
    setDefaultRpm(String(s.default_user_rpm_limit ?? 0));

    if (s.smtp) {
      setSmtpHost(s.smtp.host || '');
      setSmtpPort(String(s.smtp.port || 465));
      setSmtpUsername(s.smtp.username || '');
      setSmtpPassword('');
      setSmtpFromName(s.smtp.from_name || 'Refract');
      setSmtpFromEmail(s.smtp.from_email || '');
      setSmtpTlsMode(s.smtp.tls_mode || 'implicit_tls');
      setSmtpSubject(s.smtp.verify_email_subject || '您的 {{site_name}} 注册验证码');
      setSmtpHtmlTemplate(s.smtp.verify_email_html_template || '');
      const tpls = { ...(s.smtp.email_templates ?? {}) };
      if (!tpls.register_verify && (s.smtp.verify_email_subject || s.smtp.verify_email_html_template)) {
        tpls.register_verify = {
          subject: s.smtp.verify_email_subject || '您的 {{site_name}} 注册验证码',
          html: s.smtp.verify_email_html_template || '',
        };
      }
      setEmailTemplates(tpls);
    }
    setSmtpPasswordSet(Boolean(s.smtp_password_set));
    setNotificationAdminIds(s.notification_admin_ids ?? []);

    if (s.payment) {
      setPaymentEnabled(Boolean(s.payment.enabled ?? s.payment.alipay_enabled));
      setMaxPendingOrders(String(s.payment.max_pending_orders ?? 3));
      setLoadBalanceStrategy(s.payment.load_balance_strategy || 'round_robin');
      setCancelLimitEnabled(Boolean(s.payment.cancel_rate_limit_enabled));
      setCancelLimitWindowVal(String(s.payment.cancel_rate_limit_window_value ?? 1));
      setCancelLimitWindowUnit(s.payment.cancel_rate_limit_window_unit || 'hour');
      setCancelLimitMaxCount(String(s.payment.cancel_rate_limit_max_count ?? 10));
      setAlipayForceQr(s.payment.alipay_force_qr ?? true);
      setAlipayMobileDeeplink(Boolean(s.payment.alipay_mobile_f2f_deeplink));
      setEnabledProviderTypes(
        s.payment.enabled_provider_types?.length ? s.payment.enabled_provider_types : ['alipay'],
      );
      setPaymentMinCny(String(s.payment.alipay_min_amount_cny ?? 1));
      setPaymentMaxCny(String(s.payment.alipay_max_amount_cny ?? 5000));
      setPaymentHelpImage(s.payment.help_image_data_url || '');
      setPaymentHelpText(s.payment.help_text || '');
      setRedeemPurchaseUrl(s.payment.redeem_purchase_url || '');
      let providers = s.payment.providers ?? [];
      if (providers.length === 0 && (s.payment.alipay_app_id || s.payment.alipay_enabled)) {
        providers = [
          {
            id: 'legacy-alipay',
            name: '支付宝官方',
            provider_type: 'alipay',
            enabled: Boolean(s.payment.alipay_enabled),
            allow_refund: false,
            app_id: s.payment.alipay_app_id || '',
            private_key: '',
            public_key: s.payment.alipay_public_key || '',
            sandbox: Boolean(s.payment.alipay_sandbox),
            weight: 100,
            endpoint_url: '',
            merchant_id: '',
            merchant_key: '',
            private_key_set: Boolean(s.alipay_private_key_set),
          },
        ];
      }
      setPaymentProviders(providers);
    }

    if (s.panel_rate_limit) {
      setRlEnabled(s.panel_rate_limit.enabled ?? true);
      setRlUserRpm(String(s.panel_rate_limit.user_rpm ?? 240));
      setRlHeavyRpm(String(s.panel_rate_limit.heavy_rpm ?? 60));
      setRlPublicIpRpm(String(s.panel_rate_limit.public_ip_rpm ?? 300));
      setRlExemptAdmin(s.panel_rate_limit.exempt_admin ?? true);
    }

    if (s.rectifier) {
      setRectEnabled(s.rectifier.enabled ?? true);
      setRectSigEnabled(s.rectifier.thinking_signature_enabled ?? true);
      setRectBudgetEnabled(s.rectifier.thinking_budget_enabled ?? true);
      setRectCustomPatterns((s.rectifier.custom_signature_patterns ?? []).join(', '));
    }

    if (s.risk_control) {
      setRiskEnabled(s.risk_control.enabled ?? true);
      setCyberBlockEnabled(s.risk_control.cyber_session_block_enabled ?? true);
      setCyberTtlSecs(String(s.risk_control.cyber_session_block_ttl_secs ?? 600));
      setCyberKeywords((s.risk_control.cyber_keywords ?? []).join(', '));
    }

    if (s.upstream_rate_probe) {
      setProbeEnabled(s.upstream_rate_probe.enabled ?? true);
      setProbeIntervalMins(String(s.upstream_rate_probe.interval_minutes ?? 30));
      setProbeMaxMul(String(s.upstream_rate_probe.max_auto_multiplier ?? 100));
    }
    setChannelCacheMinHitPct(String(s.channel_cache_min_hit_pct ?? 10));
    setChannelCacheExcludedUserIds(s.channel_cache_excluded_user_ids ?? []);

    setCodexVersionOverride(s.openai_codex_client_version ?? '');
    setCodexVersionSynced(s.openai_codex_client_version_synced ?? '');
    setCodexVersionEffective(s.openai_codex_client_version_effective || '0.175.0');
    setCodexAutoSyncEnabled(s.openai_codex_version_auto_sync_enabled ?? true);
    setCodexVersionSyncedAt(s.openai_codex_version_synced_at ?? null);

    setAffEnabled(s.aff_enabled ?? true);
    setAffRatePct(String(Number(((s.aff_rate_bps ?? 1000) / 100).toFixed(2))));
    setAffMaxCny(String(nanoToCnyNumber(s.aff_max_per_user_nano_cny ?? 0)));
  }, [settings]);

  const loadRiskBlocks = useCallback(async () => {
    setRiskLoading(true);
    try {
      setCyberBlocks(await listRiskControlBlocks());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setRiskLoading(false);
    }
  }, [onNotify]);

  const loadAffOverview = useCallback(async () => {
    setAffLoading(true);
    try {
      setAffOverview(await getAdminAffOverview());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setAffLoading(false);
    }
  }, [onNotify]);

  const loadPaymentOrders = useCallback(async () => {
    setOrdersLoading(true);
    try {
      setPaymentOrders(await listAdminPaymentOrders());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setOrdersLoading(false);
    }
  }, [onNotify]);

  const loadVersionCheck = useCallback(
    async (force = false) => {
      setCheckingVersion(true);
      try {
        setVersionInfo(await checkAdminVersion(force));
      } catch (e) {
        onNotify(normalizeErrorMessage((e as Error).message), 'error');
      } finally {
        setCheckingVersion(false);
      }
    },
    [onNotify],
  );

  const loadPassthroughRules = useCallback(async () => {
    setPassthroughLoading(true);
    try {
      setPassthroughRules(await listErrorPassthroughRules());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setPassthroughLoading(false);
    }
  }, [onNotify]);

  useEffect(() => {
    if (section === 'risk') {
      void loadRiskBlocks();
    } else if (section === 'passthrough') {
      void loadPassthroughRules();
    } else if (section === 'aff' && !affOverview) {
      void loadAffOverview();
    } else if (section === 'payment') {
      if (operationsView) void loadPaymentOrders();
    } else if (section === 'version' && !versionInfo) {
      void loadVersionCheck(false);
    }
  }, [
    section,
    operationsView,
    affOverview,
    versionInfo,
    loadAffOverview,
    loadPassthroughRules,
    loadPaymentOrders,
    loadRiskBlocks,
    loadVersionCheck,
  ]);

  function openNewRuleModal() {
    setEditingRuleId(null);
    setRName('');
    setREnabled(true);
    setRPriority('10');
    setRCodes('429, 503');
    setRKeywords('');
    setRMatchMode('any');
    setRPlatforms('');
    setRPassthroughCode(true);
    setRResponseCode('502');
    setRPassthroughBody(true);
    setRCustomMsg('');
    setRSkipMonitoring(false);
    setRuleModalOpen(true);
  }

  function openEditRuleModal(rule: ErrorPassthroughRule) {
    setEditingRuleId(rule.id);
    setRName(rule.name);
    setREnabled(rule.enabled);
    setRPriority(String(rule.priority));
    setRCodes(rule.error_codes.join(', '));
    setRKeywords(rule.keywords.join(', '));
    setRMatchMode(rule.match_mode === 'all' ? 'all' : 'any');
    setRPlatforms(rule.platforms.join(', '));
    setRPassthroughCode(rule.passthrough_code);
    setRResponseCode(String(rule.response_code ?? 502));
    setRPassthroughBody(rule.passthrough_body);
    setRCustomMsg(rule.custom_message ?? '');
    setRSkipMonitoring(rule.skip_monitoring);
    setRuleModalOpen(true);
  }

  async function handleSavePassthroughRule() {
    if (!rName.trim()) {
      onNotify('请填写规则名称', 'error');
      return;
    }
    const payload: Omit<ErrorPassthroughRule, 'id'> = {
      name: rName.trim(),
      enabled: rEnabled,
      priority: Number(rPriority) || 0,
      error_codes: rCodes
        .split(/[\s,]+/)
        .map((s) => Number(s.trim()))
        .filter((n) => Number.isFinite(n) && n >= 100 && n < 600),
      keywords: rKeywords
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      match_mode: rMatchMode,
      platforms: rPlatforms
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      passthrough_code: rPassthroughCode,
      response_code: rPassthroughCode ? null : Number(rResponseCode) || 502,
      passthrough_body: rPassthroughBody,
      custom_message: rPassthroughBody ? null : rCustomMsg.trim() || null,
      skip_monitoring: rSkipMonitoring,
    };
    setSavingRule(true);
    try {
      if (editingRuleId) {
        await updateErrorPassthroughRule(editingRuleId, payload);
        onNotify('错误透传规则已更新', 'success');
      } else {
        await createErrorPassthroughRule(payload);
        onNotify('错误透传规则已创建', 'success');
      }
      setRuleModalOpen(false);
      await loadPassthroughRules();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSavingRule(false);
    }
  }

  async function submitRefund() {
    if (!refundModal) return;
    const amt = Number(refundModal.amountCny);
    if (!Number.isFinite(amt) || amt <= 0) {
      onNotify('请输入有效的退款金额', 'error');
      return;
    }
    setRefundModal((prev) => (prev ? { ...prev, submitting: true } : null));
    try {
      const res = await refundAdminPaymentOrder(refundModal.item.order.id, {
        refund_amount_cny: amt,
        reason: refundModal.reason.trim() || '管理员退款',
        deduct_balance: refundModal.deductBalance,
        force: refundModal.force,
      });
      if (res.require_force) {
        setRefundModal((prev) =>
          prev
            ? {
                ...prev,
                step: 2,
                warning:
                  res.warning ||
                  `用户当前余额 (${res.current_balance_cny}) 小于退款金额，勾选「强制退款」后可继续发起网关退款。`,
                submitting: false,
              }
            : null,
        );
        return;
      }
      if (res.success) {
        onNotify(`订单 ${refundModal.item.order.out_trade_no} 退款成功`, 'success');
        setRefundModal(null);
        await loadPaymentOrders();
        onRefresh();
      }
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
      setRefundModal((prev) => (prev ? { ...prev, submitting: false } : null));
    }
  }

  function handleLogoUpload(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    if (file.size > 1024 * 1024) {
      onNotify('Logo 图片大小建议不超过 1MB', 'error');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        setSiteLogoDataUrl(reader.result);
      }
    };
    reader.readAsDataURL(file);
  }

  function addEmailDomain(raw: string) {
    const clean = raw.trim().replace(/^@+/, '').toLowerCase();
    if (!clean) return;
    setEmailAllowedDomains((prev) => (prev.includes(clean) ? prev : [...prev, clean]));
    setDomainDraft('');
  }

  async function savePartialSettings(
    payload: Parameters<typeof updateGeneralSettings>[0],
    successMsg: string,
  ) {
    setSaving(true);
    try {
      await updateGeneralSettings(payload);
      onNotify(successMsg, 'success');
      onSiteSettingsChanged?.();
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSaving(false);
    }
  }

  function handleHelpImageUpload(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    if (file.size > 1024 * 1024) {
      onNotify('帮助图片大小建议不超过 1MB', 'error');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        setPaymentHelpImage(reader.result);
      }
    };
    reader.readAsDataURL(file);
  }

  function buildPaymentPayload(overrideProviders?: PaymentProviderInstance[]) {
    const providers = overrideProviders ?? paymentProviders;
    const firstAlipay = providers.find((p) => p.provider_type === 'alipay');
    const cleanPrimary = primaryApiUrl.trim().replace(/\/+$/, '');
    const effectiveOrigin =
      cleanPrimary || (typeof window !== 'undefined' ? window.location.origin : '');
    return {
      enabled: paymentEnabled,
      alipay_enabled:
        paymentEnabled &&
        enabledProviderTypes.includes('alipay') &&
        providers.some((p) => p.enabled && p.provider_type === 'alipay'),
      alipay_app_id: firstAlipay?.app_id ?? '',
      alipay_private_key: firstAlipay?.private_key || undefined,
      alipay_public_key: firstAlipay?.public_key ?? '',
      alipay_notify_url: effectiveOrigin ? `${effectiveOrigin}/api/payments/alipay/notify` : '',
      alipay_min_amount_cny: Math.max(0.01, Number(paymentMinCny) || 1),
      alipay_max_amount_cny: Math.max(1, Number(paymentMaxCny) || 5000),
      alipay_sandbox: Boolean(firstAlipay?.sandbox),
      max_pending_orders: Math.max(1, Number(maxPendingOrders) || 3),
      load_balance_strategy: loadBalanceStrategy === 'weight' ? 'weight' : 'round_robin',
      cancel_rate_limit_enabled: cancelLimitEnabled,
      cancel_rate_limit_window_value: Math.max(1, Number(cancelLimitWindowVal) || 1),
      cancel_rate_limit_window_unit: cancelLimitWindowUnit,
      cancel_rate_limit_max_count: Math.max(1, Number(cancelLimitMaxCount) || 10),
      alipay_force_qr: alipayForceQr,
      alipay_mobile_f2f_deeplink: alipayMobileDeeplink,
      enabled_provider_types: enabledProviderTypes,
      help_image_data_url: paymentHelpImage,
      help_text: paymentHelpText.trim(),
      redeem_purchase_url: redeemPurchaseUrl.trim(),
      providers,
    };
  }

  async function handleSendTestEmail(templateKey?: EmailTemplateKey) {
    if (!testEmailTo.trim() || !testEmailTo.includes('@')) {
      onNotify('请输入有效的收件测试邮箱地址', 'error');
      return;
    }
    const key = templateKey || activeTemplateKey;
    const activeTpl = emailTemplates[key];
    setSendingTestEmail(true);
    try {
      const res = await testSmtpEmail({
        to_email: testEmailTo.trim(),
        template_key: key,
        site_name: siteName,
        contact_text: contactText,
        subject_override: activeTpl?.subject,
        html_override: activeTpl?.html,
        smtp: {
          host: smtpHost.trim(),
          port: Number(smtpPort) || 465,
          username: smtpUsername.trim(),
          password: smtpPassword.trim() ? smtpPassword : undefined,
          from_name: smtpFromName.trim(),
          from_email: smtpFromEmail.trim(),
          tls_mode: smtpTlsMode,
          email_templates: emailTemplates,
        },
      });
      onNotify(res.message || '测试邮件发送成功', 'success');
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSendingTestEmail(false);
    }
  }

  async function handleProbeUpstreamNow() {
    setProbingNow(true);
    try {
      const res = await triggerUpstreamRateProbe();
      setProbeStatus(res);
      onNotify(
        `上游倍率探测完成：探测 ${res.probed_count} 个渠道，自动同步 ${res.synced_count} 个`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setProbingNow(false);
    }
  }

  async function handleSyncCodexVersionNow() {
    setSyncingCodexVersion(true);
    try {
      const res = await syncCodexClientVersion();
      setCodexVersionSynced(res.site.openai_codex_client_version_synced ?? res.result.version);
      setCodexVersionEffective(res.site.openai_codex_client_version_effective || res.result.effective);
      setCodexVersionSyncedAt(res.site.openai_codex_version_synced_at ?? res.result.synced_at ?? null);
      onNotify(
        res.result.synced
          ? `Codex 客户端版本已同步至 ${res.result.version}（当前生效：${res.result.effective}）`
          : `Codex 客户端版本已是最新（同步值：${res.result.version}，当前生效：${res.result.effective}）`,
        'success',
      );
      onSiteSettingsChanged?.();
      onRefresh();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSyncingCodexVersion(false);
    }
  }

  async function handleSaveRetention(purgeNow: boolean) {
    try {
      const res = await setLogRetention(Number(days) || 30, purgeNow);
      const partsMsg =
        res.dropped_partitions.length > 0
          ? `、删除 ${res.dropped_partitions.length} 个过期分区`
          : '';
      const logsMsg =
        (res.purged_logs ?? 0) > 0 ? `、释放 ${res.purged_logs} 条过期请求明细` : '';
      onNotify(
        purgeNow
          ? `保留天数已设为 ${res.log_retention_days} 天${partsMsg}${logsMsg}（已保留全部消费账本、充值与兑换记录）`
          : `请求明细日志保留天数已更新为 ${res.log_retention_days} 天`,
        'success',
      );
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : '保存设置失败', 'error');
    }
  }

  const currentTemplateMeta =
    EMAIL_TEMPLATE_META.find((m) => m.key === activeTemplateKey) ?? EMAIL_TEMPLATE_META[0];
  const currentTemplateConfig: EmailTemplateConfig = emailTemplates[activeTemplateKey] ?? {
    subject: currentTemplateMeta.defaultSubject,
    html: '',
  };

  const [emailPreview, setEmailPreview] = useState<{ key: string; html: string } | null>(null);
  const [emailPreviewError, setEmailPreviewError] = useState('');
  const previewDraft = useMemo(() => ({
    template_key: activeTemplateKey,
    subject_override: currentTemplateConfig.subject,
    html_override: emailTemplates[activeTemplateKey]?.html,
    site_name: siteName,
    contact_text: contactText,
  }), [activeTemplateKey, currentTemplateConfig.subject, emailTemplates, siteName, contactText]);

  useEffect(() => {
    if (!templateModalOpen || templateViewMode !== 'preview') return;
    const controller = new AbortController();
    setEmailPreviewError('');
    const timer = window.setTimeout(() => {
      void previewEmail(previewDraft, controller.signal).then(({ html }) => {
        if (controller.signal.aborted) return;
        const style = '<style>html,body{margin:0!important;padding:0!important;}</style>';
        setEmailPreview({ key: previewDraft.template_key, html: /<\/head>/i.test(html) ? html.replace(/<\/head>/i, `${style}</head>`) : `${style}${html}` });
        setPreviewFrameHeight(390);
      }).catch((error: Error) => {
        if (!controller.signal.aborted) setEmailPreviewError(normalizeErrorMessage(error.message));
      });
    }, 150);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [previewDraft, templateModalOpen, templateViewMode]);

  const origin = typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:5173';
  const effectivePrimaryOrigin = primaryApiUrl.trim().replace(/\/+$/, '') || origin;
  const autoNotifyUrl = `${effectivePrimaryOrigin}/api/payments/alipay/notify`;
  const totalCommissionNano = (affOverview?.commissions ?? []).reduce(
    (sum, c) => sum + c.commission_nano_cny,
    0,
  );
  const totalTransferNano = (affOverview?.transfers ?? []).reduce(
    (sum, t) => sum + t.amount_nano_cny,
    0,
  );

  return (
    <div className={`grid min-w-0 grid-cols-1 items-start gap-5 ${operationsView ? "" : "lg:grid-cols-[224px_minmax(0,1fr)]"}`}>
      {/* Left Sticky Settings Navigation */}
      {!operationsView && <aside className="surface-card rounded-2xl p-2 lg:sticky lg:top-20">
        <div className="px-2.5 pt-1.5 pb-2 text-[10px] font-semibold uppercase tracking-wider text-neutral-400">
          系统配置分类
        </div>
        <nav className="grid grid-cols-2 gap-1 sm:grid-cols-3 lg:grid-cols-1">
          {NAV_ITEMS.map((item) => {
            const active = section === item.key;
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => setSection(item.key)}
                className={`flex items-start gap-2.5 rounded-xl px-3 py-2.5 text-left transition ${
                  active
                    ? 'border border-emerald-500/35 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                    : 'border border-transparent text-neutral-600 hover:bg-neutral-100/80 dark:text-neutral-300 dark:hover:bg-white/5'
                }`}
              >
                <span className="mt-0.5 shrink-0">{item.icon}</span>
                <div className="min-w-0">
                  <div className="truncate text-xs font-semibold">{item.label}</div>
                  <div className="truncate text-[10px] text-neutral-400">{item.desc}</div>
                </div>
              </button>
            );
          })}
        </nav>
      </aside>}

      {/* Right Settings Content Area */}
      <div className="min-w-0 space-y-5">
        {/* 1. General & Site */}
        {section === 'general' && (
          <div className="space-y-5">
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    通用与站点品牌设置
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    管理站点名称、Logo、API 地址和公开联络信息
                  </p>
                </div>
                <button
                  type="button"
                  disabled={saving}
                  onClick={() =>
                    void savePartialSettings(
                      {
                        site_name: siteName.trim() || 'Refract',
                        site_title: siteTitle.trim(),
                        site_subtitle: siteSubtitle.trim() || '全协议 AI 中转网关',
                        site_logo_data_url: siteLogoDataUrl,
                        contact_text: contactText.trim(),
                        status_page_url: statusPageUrl.trim(),
                        primary_api_url: primaryApiUrl.trim().replace(/\/+$/, ''),
                        extra_endpoints: extraEndpoints
                          .filter((ep) => ep.url.trim())
                          .map((ep, i) => ({
                            id: ep.id || `ep-${i + 1}`,
                            name: ep.name.trim() || `节点 ${i + 1}`,
                            description: ep.description.trim(),
                            url: ep.url.trim().replace(/\/+$/, ''),
                          })),
                      },
                      '通用与站点设置已保存',
                    )
                  }
                  className="btn-primary h-9 px-4 text-xs"
                >
                  <Save className="h-3.5 w-3.5" />
                  <span>{saving ? '保存中...' : '保存通用设置'}</span>
                </button>
              </div>

              {settings && (
                <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border border-neutral-200/80 px-3 py-2.5 text-xs dark:border-white/8">
                  <span className="inline-flex shrink-0 items-center gap-1.5 text-neutral-500 dark:text-neutral-400">
                    <Server className="h-3.5 w-3.5" aria-hidden />
                    当前服务节点
                  </span>
                  <span className="min-w-0 flex-1 wrap-anywhere font-medium text-neutral-900 dark:text-neutral-100">
                    {settings.node_name || '未命名'}
                  </span>
                  <button type="button" onClick={onRefresh} className="btn-secondary h-7 shrink-0 gap-1 px-2 text-[11px]">
                    <RefreshCw className="h-3 w-3" aria-hidden />
                    刷新
                  </button>
                </div>
              )}

              {nodeService?.enabled && (
                <div className="flex items-center justify-between gap-3 rounded-xl border border-neutral-200/80 px-3 py-2.5 text-xs dark:border-white/8">
                  <div className="min-w-0">
                    <p className="font-medium text-neutral-900 dark:text-neutral-100">允许无备站运行</p>
                    <p className="mt-1 text-neutral-500 dark:text-neutral-400">主域名仍指向本站且本站持有写入权时，备站离线可继续服务。</p>
                  </div>
                  <Switch label="允许无备站运行" checked={nodeService.allow_without_standby} size="sm"
                    disabled={savingNodeSettings} onChange={value => void updateNodeSettings(value)} />
                </div>
              )}

              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div className="md:col-span-2">
                  <label htmlFor="site-title" className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">站点标题</label>
                  <FormInput id="site-title" value={siteTitle} onChange={(event) => setSiteTitle(event.target.value)}
                    maxLength={120} placeholder={`${siteName.trim() || 'Refract'} — 全协议 AI API 商业中转网关`} className="input-field h-9.5 text-xs" />
                  <p className="mt-1 text-[11px] text-neutral-500">显示在浏览器标签页，留空使用默认标题。</p>
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    站点名称
                  </label>
                  <FormInput
                    value={siteName}
                    onChange={(e) => setSiteName(e.target.value)}
                    placeholder="Refract"
                    className="input-field h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    站点副标题
                  </label>
                  <FormInput
                    value={siteSubtitle}
                    onChange={(e) => setSiteSubtitle(e.target.value)}
                    placeholder="全协议 AI 中转网关"
                    className="input-field h-9.5 text-xs"
                  />
                </div>
                <div className="md:col-span-2">
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    主 API 端点地址（留空使用当前站点域名）
                  </label>
                  <FormInput
                    value={primaryApiUrl}
                    onChange={(e) => setPrimaryApiUrl(e.target.value)}
                    placeholder={origin}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>

              <section aria-labelledby="public-support-title" className="space-y-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                <div>
                  <h4 id="public-support-title" className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">备用公告与联系方式</h4>
                  <p className="mt-1 text-[11px] text-neutral-500 dark:text-neutral-400">显示在公开页脚。访问过本站的浏览器也能在离线页看到上次同步的内容。</p>
                </div>
                <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                  <div>
                    <label htmlFor="site-status-page" className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">备用公告链接</label>
                    <FormInput
                      id="site-status-page"
                      type="url"
                      value={statusPageUrl}
                      onChange={(event) => setStatusPageUrl(event.target.value)}
                      placeholder="https://status.example.com"
                      maxLength={2048}
                      className="input-field h-9.5 text-xs"
                    />
                    <p className="mt-1 text-[11px] text-neutral-500 dark:text-neutral-400">可填独立状态页或发布页，留空时隐藏入口。</p>
                  </div>
                  <div>
                    <label htmlFor="site-public-contact" className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">联系方式文本</label>
                    <FormInput
                      id="site-public-contact"
                      value={contactText}
                      onChange={(event) => setContactText(event.target.value)}
                      placeholder="例如 客服邮箱 support@example.com"
                      maxLength={500}
                      className="input-field h-9.5 text-xs"
                    />
                    <p className="mt-1 text-[11px] text-neutral-500 dark:text-neutral-400">保留现有邮件模板中的联系方式，留空时隐藏。</p>
                  </div>
                </div>
              </section>

              {/* Logo Upload */}
              <div className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                <div className="flex items-center gap-3.5">
                  <div className="flex h-12 w-12 shrink-0 items-center justify-center overflow-hidden rounded-xl border border-neutral-200/80 bg-white dark:border-white/10 dark:bg-[#1B1B21]">
                    {siteLogoDataUrl ? (
                      <img src={siteLogoDataUrl} alt={siteName} className="h-full w-full object-cover" />
                    ) : (
                      <PrismLogo size={28} />
                    )}
                  </div>
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      站点 Logo 上传
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      支持 PNG / JPG / SVG / WebP（建议正方形，不超过 1MB）
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <FormInput
                    ref={logoInputRef}
                    type="file"
                    accept="image/*"
                    onChange={handleLogoUpload}
                    className="hidden"
                  />
                  <button
                    type="button"
                    onClick={() => logoInputRef.current?.click()}
                    className="btn-secondary h-8.5 px-3 text-xs"
                  >
                    <ImagePlus className="h-3.5 w-3.5" />
                    上传图片
                  </button>
                  {siteLogoDataUrl && (
                    <button
                      type="button"
                      onClick={() => setSiteLogoDataUrl('')}
                      className="btn-secondary h-8.5 px-3 text-xs text-rose-500"
                    >
                      恢复默认
                    </button>
                  )}
                </div>
              </div>
            </div>

            {/* Extra API Endpoints */}
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    扩展 API 端点列表
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    同步展示于 API 密钥页顶部
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() =>
                    setExtraEndpoints((prev) => [
                      ...prev,
                      { id: `ep-${Date.now()}`, name: '', description: '', url: '' },
                    ])
                  }
                  className="btn-secondary h-8.5 px-3 text-xs"
                >
                  <Plus className="h-3.5 w-3.5" />
                  添加端点
                </button>
              </div>
              {extraEndpoints.length === 0 ? (
                <div className="rounded-xl border border-dashed border-neutral-200 py-6 text-center text-xs text-neutral-400 dark:border-white/10">
                  暂未配置扩展端点
                </div>
              ) : (
                <div className="space-y-2.5">
                  {extraEndpoints.map((ep, idx) => (
                    <div
                      key={ep.id || idx}
                      className="grid grid-cols-1 items-center gap-2.5 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3 md:grid-cols-12 dark:border-white/8 dark:bg-[#141417]"
                    >
                      <div className="md:col-span-3">
                        <FormInput
                          value={ep.name}
                          onChange={(e) =>
                            setExtraEndpoints((p) =>
                              p.map((r, i) => (i === idx ? { ...r, name: e.target.value } : r)),
                            )
                          }
                          placeholder="节点名称（如：Cloudflare加速）"
                          className="input-field h-8.5 text-xs"
                        />
                      </div>
                      <div className="md:col-span-4">
                        <FormInput
                          value={ep.url}
                          onChange={(e) =>
                            setExtraEndpoints((p) =>
                              p.map((r, i) => (i === idx ? { ...r, url: e.target.value } : r)),
                            )
                          }
                          placeholder="https://sub2.example.com"
                          className="input-field font-mono-num h-8.5 text-xs"
                        />
                      </div>
                      <div className="md:col-span-4">
                        <FormInput
                          value={ep.description}
                          onChange={(e) =>
                            setExtraEndpoints((p) =>
                              p.map((r, i) =>
                                i === idx ? { ...r, description: e.target.value } : r,
                              ),
                            )
                          }
                          placeholder="说明（悬浮查看）"
                          className="input-field h-8.5 text-xs"
                        />
                      </div>
                      <div className="flex justify-end md:col-span-1">
                        <button
                          type="button"
                          onClick={() =>
                            setExtraEndpoints((p) => p.filter((_, i) => i !== idx))
                          }
                          className="rounded-lg p-1.5 text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500"
                        >
                          <Trash2 className="h-4 w-4" />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {/* 2. Registration, Email Policy, User Defaults & SMTP */}
        {section === 'registration' && (
          <div className="space-y-5">
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    注册策略与新用户默认值
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    控制注册开放、邮箱域名白名单、Gmail 点号/加号别名防刷及新用户初始配额
                  </p>
                </div>
                <button
                  type="button"
                  disabled={saving}
                  onClick={() =>
                    void savePartialSettings(
                      {
                        registration_enabled: registrationEnabled,
                        email_verify_enabled: emailVerifyEnabled,
                        email_whitelist_enabled: emailWhitelistEnabled,
                        email_allowed_domains: emailAllowedDomains,
                        email_alias_dedup_enabled: emailAliasDedupEnabled,
                        default_user_balance_nano_cny: cnyToNano(
                          Math.max(0, Number(defaultBalanceCny) || 0),
                        ),
                        default_user_concurrency_limit: Math.max(
                          1,
                          Number(defaultConcurrency) || 5,
                        ),
                        default_user_rpm_limit: Math.max(0, Number(defaultRpm) || 0),
                        smtp: {
                          host: smtpHost.trim(),
                          port: Number(smtpPort) || 465,
                          username: smtpUsername.trim(),
                          password: smtpPassword.trim() ? smtpPassword : undefined,
                          from_name: smtpFromName.trim(),
                          from_email: smtpFromEmail.trim(),
                          tls_mode: smtpTlsMode,
                          verify_email_subject:
                            emailTemplates.register_verify?.subject ?? smtpSubject.trim(),
                          verify_email_html_template:
                            emailTemplates.register_verify?.html ?? smtpHtmlTemplate,
                          email_templates: emailTemplates,
                        },
                      },
                      '注册与邮件设置已保存',
                    )
                  }
                  className="btn-primary h-9 px-4 text-xs"
                >
                  <Save className="h-3.5 w-3.5" />
                  <span>{saving ? '保存中...' : '保存注册与邮件设置'}</span>
                </button>
              </div>

              <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      开放用户注册
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      关闭后新用户无法通过注册页创建账号
                    </div>
                  </div>
                  <Switch size="sm" checked={registrationEnabled} onChange={setRegistrationEnabled} />
                </div>

                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      开启邮箱验证码验证
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      开启后注册前需通过 SMTP 接收并核验 6 位验证码
                    </div>
                  </div>
                  <Switch size="sm" checked={emailVerifyEnabled} onChange={setEmailVerifyEnabled} />
                </div>

                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      启用邮箱后缀白名单
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      仅放行下方列表中的主流或机构邮箱后缀
                    </div>
                  </div>
                  <Switch
                    size="sm"
                    checked={emailWhitelistEnabled}
                    onChange={setEmailWhitelistEnabled}
                  />
                </div>

                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      Gmail 点号 / + 别名归一化防刷
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      拦截 user+tag、u.s.e.r 与 googlemail.com 同一收件箱重复注册
                    </div>
                  </div>
                  <Switch
                    size="sm"
                    checked={emailAliasDedupEnabled}
                    onChange={setEmailAliasDedupEnabled}
                  />
                </div>
              </div>

              {/* Domain whitelist chips */}
              <div className="space-y-2.5 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                    允许注册邮箱域名白名单
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {PRESET_EMAIL_DOMAINS.filter((d) => !emailAllowedDomains.includes(d)).map((d) => (
                      <button
                        key={d}
                        type="button"
                        onClick={() => addEmailDomain(d)}
                        className="rounded-md border border-neutral-200/80 bg-white px-2 py-0.5 text-[10.5px] text-neutral-600 transition hover:border-emerald-500/45 hover:text-emerald-600 dark:border-white/10 dark:bg-white/5 dark:text-neutral-300"
                      >
                        + @{d}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {emailAllowedDomains.map((dom) => (
                    <span
                      key={dom}
                      className="font-mono-num inline-flex items-center gap-1 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 text-[11px] font-medium text-emerald-700 dark:text-emerald-300"
                    >
                      @{dom}
                      <button
                        type="button"
                        onClick={() =>
                          setEmailAllowedDomains((prev) => prev.filter((x) => x !== dom))
                        }
                        className="rounded p-0.5 hover:bg-emerald-500/20"
                      >
                        <X className="h-3 w-3" />
                      </button>
                    </span>
                  ))}
                </div>
                <div className="flex gap-2">
                  <FormInput
                    value={domainDraft}
                    onChange={(e) => setDomainDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        addEmailDomain(domainDraft);
                      }
                    }}
                    placeholder="输入自定义域名（如 @company.com 或 *.edu.cn）回车添加"
                    className="input-field h-8.5 flex-1 text-xs"
                  />
                  <button
                    type="button"
                    onClick={() => addEmailDomain(domainDraft)}
                    className="btn-secondary h-8.5 px-3 text-xs"
                  >
                    添加域名
                  </button>
                </div>
              </div>

              {/* User Defaults */}
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    新用户默认余额
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    step="0.1"
                    value={defaultBalanceCny}
                    onChange={(e) => setDefaultBalanceCny(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    新用户默认并发上限
                  </label>
                  <FormInput
                    type="number"
                    min="1"
                    value={defaultConcurrency}
                    onChange={(e) => setDefaultConcurrency(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    默认密钥 RPM 限流 (0=不限)
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    value={defaultRpm}
                    onChange={(e) => setDefaultRpm(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>
            </div>

            <section className="surface-card space-y-3 rounded-2xl p-5 sm:p-6">
              <div>
                <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">管理员通知</h3>
                <p className="mt-1 text-xs text-neutral-500">渠道余额不足和微信收款离线共用这份名单。留空时暂停发送这两类邮件</p>
              </div>
              <div className="flex flex-wrap items-end gap-3">
                <div className="min-w-0 flex-1 sm:max-w-md">
                  <Select multiple searchable ariaLabel="管理员通知收件人" placeholder="选择接收邮件的管理员"
                    value={notificationAdminIds} onChange={setNotificationAdminIds} disabled={saving}
                    emptyText="暂无已绑定邮箱的启用管理员"
                    options={(settings?.notification_admins ?? []).map((admin) => ({ value: admin.id, label: admin.username, desc: admin.email }))} />
                </div>
                <button type="button" disabled={saving || !settings?.site} className="btn-secondary h-9 px-3 text-xs"
                  onClick={() => void savePartialSettings({ notification_admin_ids: notificationAdminIds }, '管理员通知收件人已保存')}>
                  <Save className="h-3.5 w-3.5" />保存收件人
                </button>
              </div>
              {notificationAdminIds.length > 0 && <button type="button" className="text-xs text-neutral-500 hover:text-neutral-900 dark:hover:text-neutral-100"
                disabled={saving} onClick={() => setNotificationAdminIds([])}>清空选择</button>}
            </section>

            {/* SMTP Server & Multi-Scene Mail Templates */}
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div className="flex items-center gap-2">
                  <Mail className="h-4 w-4 text-emerald-500" />
                  <div>
                    <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                      SMTP 发信服务器与多场景邮件模板
                    </h3>
                    <p className="mt-0.5 text-xs text-neutral-400">
                      配置发信服务，并在邮件模板工具中编辑、预览和试发各类通知
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    setTemplateViewMode('preview');
                    setTemplateModalOpen(true);
                  }}
                  className="btn-secondary h-8.5 px-3.5 text-xs"
                >
                  <Eye className="h-3.5 w-3.5 text-emerald-500" />
                  编辑与预览邮件模板
                </button>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    SMTP 服务器地址
                  </label>
                  <FormInput
                    value={smtpHost}
                    onChange={(e) => setSmtpHost(e.target.value)}
                    placeholder="smtp.qq.com / smtp.gmail.com"
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    端口
                  </label>
                  <FormInput
                    type="number"
                    value={smtpPort}
                    onChange={(e) => setSmtpPort(e.target.value)}
                    placeholder="465"
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    加密模式
                  </label>
                  <Select
                    value={smtpTlsMode}
                    onChange={setSmtpTlsMode}
                    options={[
                      { value: 'implicit_tls', label: 'Implicit TLS / SSL (465)' },
                      { value: 'starttls', label: 'STARTTLS (587)' },
                      { value: 'none', label: '明文无加密 (25)' },
                    ]}
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    SMTP 登录用户名
                  </label>
                  <FormInput
                    value={smtpUsername}
                    onChange={(e) => setSmtpUsername(e.target.value)}
                    placeholder="noreply@example.com"
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    SMTP 授权码 / 密码 {smtpPasswordSet ? '（已配置，留空保持不变）' : ''}
                  </label>
                  <FormInput
                    type="password"
                    value={smtpPassword}
                    onChange={(e) => setSmtpPassword(e.target.value)}
                    placeholder={smtpPasswordSet ? '••••••••（留空不修改）' : '输入授权码'}
                    className="input-field h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    发件人邮箱 & 署名
                  </label>
                  <div className="flex gap-2">
                    <FormInput
                      value={smtpFromName}
                      onChange={(e) => setSmtpFromName(e.target.value)}
                      placeholder="Refract"
                      className="input-field h-9.5 w-28 text-xs"
                    />
                    <FormInput
                      value={smtpFromEmail}
                      onChange={(e) => setSmtpFromEmail(e.target.value)}
                      placeholder="noreply@example.com"
                      className="input-field font-mono-num h-9.5 flex-1 text-xs"
                    />
                  </div>
                </div>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/8 dark:bg-[#141417]">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-medium text-neutral-700 dark:text-neutral-200">
                    邮件模板
                  </span>
                  {EMAIL_TEMPLATE_META.map((m) => (
                    <button
                      key={m.key}
                      type="button"
                      onClick={() => {
                        setActiveTemplateKey(m.key);
                        setTemplateViewMode('preview');
                        setTemplateModalOpen(true);
                      }}
                      className="rounded-lg border border-neutral-200/90 bg-white px-2.5 py-1 text-[11px] font-medium text-neutral-700 transition hover:border-emerald-500/45 hover:text-emerald-600 dark:border-white/10 dark:bg-white/6 dark:text-neutral-200"
                    >
                      {m.label}
                    </button>
                  ))}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <FormInput
                    type="email"
                    value={testEmailTo}
                    onChange={(e) => setTestEmailTo(e.target.value)}
                    placeholder="输入测试收件邮箱..."
                    className="input-field h-8.5 w-52 text-xs"
                  />
                  <button
                    type="button"
                    disabled={sendingTestEmail}
                    onClick={() => void handleSendTestEmail('register_verify')}
                    className="btn-secondary h-8.5 px-3 text-xs"
                  >
                    <Send className="h-3.5 w-3.5 text-emerald-500" />
                    {sendingTestEmail ? '发送中...' : '发送测试邮件'}
                  </button>
                </div>
              </div>
            </div>
          </div>
        )}

        {/* 3. Payment Settings (Provider Management) */}
        {section === 'payment' && !operationsView && (
          <div className="space-y-5">
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    在线支付全局策略
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    配置在线充值订单限额、负载均衡、支付宝扫码策略与帮助说明；异步通知地址自动复用主 API 端点
                  </p>
                </div>
                <div className="flex items-center gap-3">
                  <Switch
                    size="sm"
                    checked={paymentEnabled}
                    onChange={setPaymentEnabled}
                    label={paymentEnabled ? '已开启在线充值' : '已关闭'}
                  />
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        { payment: buildPaymentPayload() },
                        '支付策略设置已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    <span>{saving ? '保存中...' : '保存设置'}</span>
                  </button>
                </div>
              </div>

              {/* Row 1: Order Limits & Load Balance */}
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    单用户最大待支付订单数
                  </label>
                  <FormInput
                    type="number"
                    min="1"
                    max="50"
                    value={maxPendingOrders}
                    onChange={(e) => setMaxPendingOrders(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    负载均衡策略
                  </label>
                  <Select
                    value={loadBalanceStrategy}
                    onChange={setLoadBalanceStrategy}
                    options={[
                      { value: 'round_robin', label: '轮询' },
                      { value: 'weight', label: '按权重分配' },
                    ]}
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    单笔最小充值金额 (¥)
                  </label>
                  <FormInput
                    type="number"
                    min="0.01"
                    step="0.5"
                    value={paymentMinCny}
                    onChange={(e) => setPaymentMinCny(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    单笔最大充值金额 (¥)
                  </label>
                  <FormInput
                    type="number"
                    min="1"
                    value={paymentMaxCny}
                    onChange={(e) => setPaymentMaxCny(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>

              {/* Cancel Rate Limit Row */}
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/8 dark:bg-[#141417]">
                <div className="flex items-center gap-3">
                  <Switch
                    size="sm"
                    checked={cancelLimitEnabled}
                    onChange={setCancelLimitEnabled}
                  />
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      限制取消频率
                    </div>
                    <div className="text-[11px] text-neutral-400">
                      防止恶意用户高频创建并取消订单占用通道资源
                    </div>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2 text-xs text-neutral-500">
                  <span>每</span>
                  <FormInput
                    type="number"
                    min="1"
                    value={cancelLimitWindowVal}
                    onChange={(e) => setCancelLimitWindowVal(e.target.value)}
                    className="input-field font-mono-num h-8 w-16 text-center text-xs"
                  />
                  <div className="w-24">
                    <Select
                      value={cancelLimitWindowUnit}
                      onChange={setCancelLimitWindowUnit}
                      options={[
                        { value: 'minute', label: '分钟' },
                        { value: 'hour', label: '小时' },
                        { value: 'day', label: '天' },
                      ]}
                    />
                  </div>
                  <span>最多</span>
                  <FormInput
                    type="number"
                    min="1"
                    value={cancelLimitMaxCount}
                    onChange={(e) => setCancelLimitMaxCount(e.target.value)}
                    className="input-field font-mono-num h-8 w-16 text-center text-xs"
                  />
                  <span>次</span>
                </div>
              </div>

              {/* Alipay Switches matching reference */}
              <div className="space-y-3">
                <div className="flex items-center justify-between gap-4 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      支付宝强制二维码支付
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      启用后，移动端支付宝用户将统一使用二维码扫码支付，不再跳转至手机网站支付
                    </div>
                  </div>
                  <Switch size="sm" checked={alipayForceQr} onChange={setAlipayForceQr} />
                </div>

                <div className="flex items-center justify-between gap-4 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      支付宝移动端当面付唤起
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      启用后，移动端官方支付宝订单调用当面付并尝试打开支付宝；失败时显示动态二维码。该设置优先于强制二维码支付
                    </div>
                  </div>
                  <Switch
                    size="sm"
                    checked={alipayMobileDeeplink}
                    onChange={setAlipayMobileDeeplink}
                  />
                </div>
              </div>

              {/* Enabled Provider Type Pills */}
              <div className="space-y-2">
                <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                  启用的服务商
                </div>
                <div className="flex flex-wrap gap-2">
                  {PAYMENT_PROVIDER_TYPES.map((pt) => {
                    const active = enabledProviderTypes.includes(pt.value);
                    return (
                      <button
                        key={pt.value}
                        type="button"
                        onClick={() =>
                          setEnabledProviderTypes((prev) =>
                            prev.includes(pt.value)
                              ? prev.filter((x) => x !== pt.value)
                              : [...prev, pt.value],
                          )
                        }
                        className={`rounded-xl border px-3.5 py-1.5 text-xs font-medium transition ${
                          active
                            ? 'border-emerald-500/50 bg-emerald-500 text-white shadow-xs'
                            : 'border-neutral-200/90 bg-[#F8F9FA] text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-300'
                        }`}
                      >
                        {pt.badge}
                      </button>
                    );
                  })}
                </div>
                <p className="text-[11px] text-neutral-400">
                  禁用服务商将同时禁用对应的服务商实例
                </p>
              </div>

              {/* Help Image & Help Text */}
              <div>
                <label htmlFor="redeem-purchase-url" className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  卡密购买链接
                </label>
                <FormInput
                  id="redeem-purchase-url"
                  type="url"
                  value={redeemPurchaseUrl}
                  onChange={(event) => setRedeemPurchaseUrl(event.target.value)}
                  placeholder="https://"
                  className="input-field h-9.5 text-xs"
                />
                <p className="mt-1.5 text-[11px] text-neutral-500 dark:text-neutral-400">
                  填写后，充值页会显示「购买卡密」，点击在新标签页打开
                </p>
              </div>

              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div>
                  <div className="mb-1.5 text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    帮助图片
                  </div>
                  <div className="flex items-center gap-3">
                    <div className="flex h-20 w-20 shrink-0 items-center justify-center overflow-hidden rounded-xl border border-dashed border-neutral-300 bg-[#F8F9FA] dark:border-white/15 dark:bg-[#141417]">
                      {paymentHelpImage ? (
                        <img
                          src={paymentHelpImage}
                          alt="支付帮助图片"
                          className="h-full w-full object-cover"
                        />
                      ) : (
                        <ImagePlus className="h-5 w-5 text-neutral-400" />
                      )}
                    </div>
                    <div className="flex flex-col gap-2">
                      <FormInput
                        ref={helpImgInputRef}
                        type="file"
                        accept="image/*"
                        onChange={handleHelpImageUpload}
                        className="hidden"
                      />
                      <button
                        type="button"
                        onClick={() => helpImgInputRef.current?.click()}
                        className="btn-secondary h-8.5 px-3 text-xs"
                      >
                        <ImagePlus className="h-3.5 w-3.5" />
                        上传图片
                      </button>
                      {paymentHelpImage && (
                        <button
                          type="button"
                          onClick={() => setPaymentHelpImage('')}
                          className="text-left text-[11px] text-rose-500 hover:underline"
                        >
                          清除图片
                        </button>
                      )}
                    </div>
                  </div>
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    帮助文本
                  </label>
                  <FormTextarea
                    rows={3}
                    value={paymentHelpText}
                    onChange={(e) => setPaymentHelpText(e.target.value)}
                    placeholder="输入充值帮助说明文本..."
                    className="input-field p-3 text-xs"
                  />
                </div>
              </div>

              {/* Auto-derived Notify Callback Strip */}
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-2.5 text-[11px] dark:border-white/8 dark:bg-[#141417]">
                <span className="text-neutral-500">
                  异步通知回调域名自动使用主 API 端点（无需额外手动设置）：
                </span>
                <code className="font-mono-num rounded bg-white px-2 py-0.5 text-emerald-600 dark:bg-white/6 dark:text-emerald-400">
                  {autoNotifyUrl}
                </code>
              </div>
            </div>

            <WechatPaymentSettingsCard onNotify={onNotify} />

            {/* Provider Instances Management Card */}
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    服务商管理
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    管理支付服务商实例（如支付宝当面付官方通道、易支付等）
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={onRefresh}
                    className="btn-secondary h-8.5 w-8.5 p-0"
                    aria-label="刷新服务商"
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setEditingProviderIdx(null);
                      setProviderDraft(createEmptyProviderDraft('alipay'));
                      setProviderModalOpen(true);
                    }}
                    className="btn-primary h-8.5 px-3.5 text-xs"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    添加服务商
                  </button>
                </div>
              </div>

              {paymentProviders.length === 0 ? (
                <div className="rounded-xl border border-dashed border-neutral-200 py-8 text-center text-xs text-neutral-400 dark:border-white/10">
                  暂未添加支付服务商实例，点击右上角「添加服务商」配置支付宝官方或易支付通道
                </div>
              ) : (
                <div className="space-y-2.5">
                  {paymentProviders.map((prov, idx) => {
                    if (pendingDeletions.has(`payment-provider:${prov.id}`)) return null;
                    const typeMeta = PAYMENT_PROVIDER_TYPES.find(
                      (p) => p.value === prov.provider_type,
                    );
                    const typeEnabled = enabledProviderTypes.includes(prov.provider_type);
                    return (
                      <div
                        key={prov.id || idx}
                        className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-4 py-3 dark:border-white/8 dark:bg-[#141417]"
                      >
                        <div className="flex min-w-0 items-center gap-3">
                          <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-emerald-500/25 bg-emerald-500/10 text-emerald-500">
                            <CreditCard className="h-4 w-4" />
                          </div>
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="truncate text-xs font-semibold text-neutral-900 dark:text-neutral-50">
                                {prov.name || typeMeta?.label || prov.provider_type}
                              </span>
                              <span className="text-[11px] text-neutral-400">
                                {prov.provider_type === 'alipay'
                                  ? prov.app_id
                                    ? `APPID ${prov.app_id}`
                                    : '未填写 APPID'
                                  : prov.endpoint_url || prov.merchant_id || '已配置实例'}
                              </span>
                              <span
                                className={`rounded-md px-2 py-0.5 text-[10.5px] font-medium ${
                                  typeEnabled
                                    ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                                    : 'bg-neutral-200/80 text-neutral-500 dark:bg-white/8 dark:text-neutral-400'
                                }`}
                              >
                                {typeMeta?.badge || prov.provider_type}
                              </span>
                              {prov.sandbox && (
                                <span className="rounded-md bg-amber-500/15 px-1.5 py-0.5 text-[10px] font-medium text-amber-600 dark:text-amber-400">
                                  沙箱
                                </span>
                              )}
                            </div>
                          </div>
                        </div>

                        <div className="flex flex-wrap items-center gap-4">
                          <div className="flex items-center gap-1.5 text-[11px] text-neutral-500">
                            <span>已启用</span>
                            <Switch
                              size="sm"
                              checked={prov.enabled}
                              onChange={(v) => {
                                const next = paymentProviders.map((item, i) =>
                                  i === idx ? { ...item, enabled: v } : item,
                                );
                                setPaymentProviders(next);
                                void savePartialSettings(
                                  { payment: buildPaymentPayload(next) },
                                  v ? '服务商实例已启用' : '服务商实例已停用',
                                );
                              }}
                            />
                          </div>
                          <div className="flex items-center gap-1.5 text-[11px] text-neutral-500">
                            <span>允许退款</span>
                            <Switch
                              size="sm"
                              checked={prov.allow_refund}
                              onChange={(v) => {
                                const next = paymentProviders.map((item, i) =>
                                  i === idx ? { ...item, allow_refund: v } : item,
                                );
                                setPaymentProviders(next);
                                void savePartialSettings(
                                  { payment: buildPaymentPayload(next) },
                                  '退款权限已更新',
                                );
                              }}
                            />
                          </div>
                          <div className="flex items-center gap-1">
                            <button
                              type="button"
                              onClick={() => {
                                setEditingProviderIdx(idx);
                                setProviderDraft({
                                  ...prov,
                                  private_key: '',
                                  merchant_key: '',
                                });
                                setProviderModalOpen(true);
                              }}
                              aria-label="编辑服务商"
                              className="rounded-lg p-1.5 text-neutral-500 transition hover:bg-neutral-200/60 hover:text-neutral-900 dark:hover:bg-white/10 dark:hover:text-white"
                            >
                              <Edit3 className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              onClick={() => {
                                scheduleDeletion({
                                  keys: [`payment-provider:${prov.id}`],
                                  label: `支付服务商「${prov.name}」`,
                                  remove: () => deletePaymentProvider(prov.id),
                                  refresh: onRefresh,
                                  notify: onNotify,
                                });
                              }}
                              aria-label="删除服务商"
                              className="rounded-lg p-1.5 text-neutral-400 transition hover:bg-rose-500/10 hover:text-rose-500"
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                            </button>
                          </div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

          </div>
        )}

        {operationsView === 'payment_overview' && (
          <PaymentOverview orders={paymentOrders} loading={ordersLoading} onRefresh={() => void loadPaymentOrders()} />
        )}

        {operationsView === 'payment_orders' && (
            <div className="surface-card overflow-hidden rounded-2xl">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 px-5 py-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    支付订单与退款管理
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    支持已支付与退款失败订单的原路退回（需二次确认，余额不足可选择强制退款）
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void loadPaymentOrders()}
                  className="btn-secondary h-8.5 px-3 text-xs"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${ordersLoading ? 'animate-spin' : ''}`} />
                  刷新订单
                </button>
              </div>
              {ordersLoading && paymentOrders.length === 0 ? <LoadingSkeleton layout="table" label="正在加载支付订单" /> : paymentOrders.length === 0 ? (
                <div className="py-10 text-center text-xs text-neutral-400">
                  暂无在线支付订单记录
                </div>
              ) : (
                <div className="md:overflow-x-auto">
                  <table className="responsive-records w-full text-left text-xs">
                    <thead className="border-b border-neutral-200/70 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                      <tr>
                        <th className="px-5 py-2.5 font-medium">订单号 / 网关号</th>
                        <th className="px-3 py-2.5 font-medium">用户</th>
                        <th className="px-3 py-2.5 font-medium">服务商</th>
                        <th className="px-3 py-2.5 text-right font-medium">金额</th>
                        <th className="px-3 py-2.5 font-medium">状态</th>
                        <th className="px-3 py-2.5 font-medium">创建时间</th>
                        <th className="px-5 py-2.5 text-right font-medium">操作</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                      {paymentOrders.map((entry) => {
                        const ord = entry.order;
                        const canRefund = ord.status === 'paid' || ord.status === 'refund_failed';
                        return (
                          <tr key={ord.id} className="hover:bg-neutral-50/70 dark:hover:bg-white/[0.02]">
                            <td data-mobile-label="订单号 / 网关号" data-mobile-wide className="px-5 py-2.5">
                              <div className="font-mono-num text-[11px] font-semibold text-neutral-800 dark:text-neutral-100">
                                {ord.out_trade_no}
                              </div>
                              {ord.trade_no && (
                                <div className="font-mono-num text-[10px] text-neutral-400">
                                  {ord.trade_no}
                                </div>
                              )}
                            </td>
                            <td data-mobile-label="用户" className="px-3 py-2.5">
                              <div className="text-neutral-800 dark:text-neutral-100">{ord.username}</div>
                              <div className="text-[10px] text-neutral-400">
                                余额 {formatCnyShort(entry.current_balance_nano_cny)}
                              </div>
                            </td>
                            <td data-mobile-label="服务商" className="px-3 py-2.5 text-neutral-600 dark:text-neutral-300">
                              {ord.provider_name}
                            </td>
                            <td data-mobile-label="金额" className="font-mono-num px-3 py-2.5 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                              ¥{ord.amount_cny}
                            </td>
                            <td data-mobile-label="状态" className="px-3 py-2.5">
                              <span
                                className={`inline-flex rounded-md px-2 py-0.5 text-[10px] font-medium ${
                                  ord.status === 'paid'
                                    ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                                    : ord.status === 'refunded'
                                      ? 'bg-violet-500/12 text-violet-600 dark:text-violet-400'
                                      : ord.status === 'refund_failed'
                                        ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                                        : 'bg-neutral-200/70 text-neutral-600 dark:bg-white/10 dark:text-neutral-300'
                                }`}
                              >
                                {paymentStatusLabel(ord.status)}
                              </span>
                            </td>
                            <td data-mobile-label="创建时间" className="font-mono-num px-3 py-2.5 text-[11px] text-neutral-400">
                              {new Date(ord.created_at).toLocaleString('zh-CN', { hour12: false })}
                            </td>
                            <td className="px-5 py-2.5 text-right">
                              <div className="flex flex-wrap justify-end gap-2 md:flex-nowrap md:whitespace-nowrap">
                                <button type="button" onClick={() => setOrderDetails(entry)} className="btn-secondary h-7 px-2.5 text-[11px]">查看</button>
                                <button
                                  type="button"
                                  disabled={!canRefund || !entry.allow_refund}
                                  title={!entry.allow_refund ? '该服务商未启用退款' : undefined}
                                  onClick={() =>
                                    setRefundModal({
                                      item: entry,
                                      step: 1,
                                      amountCny: ord.amount_cny,
                                      reason: '管理员操作退款',
                                      deductBalance: true,
                                      force: false,
                                      warning: null,
                                      submitting: false,
                                    })
                                  }
                                  className="btn-secondary h-7 px-2.5 text-[11px] text-rose-500 disabled:opacity-40"
                                >
                                  退款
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
        )}

        <Dialog open={Boolean(orderDetails)} onClose={() => setOrderDetails(null)} title="订单详情" maxWidthClass="max-w-xl">
          {orderDetails && (() => {
            const { order, current_balance_nano_cny } = orderDetails;
            const time = (value?: string | null) => value ? new Date(value).toLocaleString('zh-CN', { hour12: false, timeZone: 'Asia/Shanghai' }) : '—';
            const fields = [
              ['商户订单号', order.out_trade_no], ['网关交易号', order.trade_no],
              ['用户', order.username], ['邮箱', order.email],
              ['支付方式', paymentMethodLabel(order.provider_type)], ['服务商', order.provider_name],
              ['订单金额', `¥${order.amount_cny}`], ['当前用户余额', formatCnyShort(current_balance_nano_cny)],
              ['状态', paymentStatusLabel(order.status)], ['创建时间', time(order.created_at)],
              ['支付时间', time(order.paid_at)], ['过期时间', time(order.expires_at)],
              ['退款金额', order.refund_amount_nano_cny ? formatCnyShort(order.refund_amount_nano_cny) : '—'],
              ['退款时间', time(order.refunded_at)], ['退款原因', order.refund_reason], ['退款错误', order.refund_error],
            ];
            return <dl className="grid grid-cols-2 gap-x-4 gap-y-3 text-xs">
              {fields.map(([label, value]) => <div key={label} className="min-w-0"><dt className="text-neutral-500">{label}</dt><dd className="mt-1 break-all font-medium">{value || '—'}</dd></div>)}
            </dl>;
          })()}
        </Dialog>

        {/* 4. Security: Panel Rate Limiter & Request Rectifier */}
        {section === 'rewards' && (
          <RewardSettingsForm settings={settings?.site?.rewards} inviteEnabled={settings?.site?.aff_enabled}
            onSaved={onRefresh} onNotify={onNotify} />
        )}

        {section === 'security' && (
          <div className="space-y-5">
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    控制台与公开接口速率限制
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    保护后端账本免受高频脚本刷接口冲击，支持按用户、重统计查询与公开 IP 分级限流
                  </p>
                </div>
                <div className="flex items-center gap-3">
                  <Switch size="sm" checked={rlEnabled} onChange={setRlEnabled} label={rlEnabled ? '限流已启用' : '已关闭'} />
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        {
                          panel_rate_limit: {
                            enabled: rlEnabled,
                            user_rpm: Math.max(0, Number(rlUserRpm) || 0),
                            heavy_rpm: Math.max(0, Number(rlHeavyRpm) || 0),
                            public_ip_rpm: Math.max(0, Number(rlPublicIpRpm) || 0),
                            exempt_admin: rlExemptAdmin,
                          },
                          rectifier: {
                            enabled: rectEnabled,
                            thinking_signature_enabled: rectSigEnabled,
                            thinking_budget_enabled: rectBudgetEnabled,
                            custom_signature_patterns: rectCustomPatterns
                              .split(/[,，\n]/)
                              .map((s) => s.trim())
                              .filter(Boolean),
                          },
                        },
                        '安全限流与请求整流器配置已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    <span>{saving ? '保存中...' : '保存安全与整流配置'}</span>
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    用户接口每分钟请求上限
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    value={rlUserRpm}
                    onChange={(e) => setRlUserRpm(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                  <p className="mt-1 text-[11px] text-neutral-400">默认 240 次/分钟（0=不限）</p>
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    重统计查询每分钟上限
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    value={rlHeavyRpm}
                    onChange={(e) => setRlHeavyRpm(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                  <p className="mt-1 text-[11px] text-neutral-400">使用记录 / 监控大表默认 60 次/分钟</p>
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    公开接口单 IP 每分钟上限
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    value={rlPublicIpRpm}
                    onChange={(e) => setRlPublicIpRpm(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                  <p className="mt-1 text-[11px] text-neutral-400">登录/注册/公开目录默认 300 次/分钟</p>
                </div>
              </div>

              <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                <div>
                  <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                    管理员账号豁免限流
                  </div>
                  <div className="mt-0.5 text-[11px] text-neutral-400">
                    开启后管理员浏览监控与高频排查不受每分钟接口请求上限约束
                  </div>
                </div>
                <Switch size="sm" checked={rlExemptAdmin} onChange={setRlExemptAdmin} />
              </div>
            </div>

            {/* Request Rectifier */}
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    请求整流器 (Request Rectifier)
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    当上游返回 400 Thinking Block 签名或 Budget 约束错误时自动清洗/修正请求体并原地无感重试
                  </p>
                </div>
                <Switch size="sm" checked={rectEnabled} onChange={setRectEnabled} label={rectEnabled ? '整流器已启用' : '已关闭'} />
              </div>

              <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      Thinking Block 签名校验错误整流
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      命中 invalid signature in thinking block 等错误时自动剔除受损思考块重发
                    </div>
                  </div>
                  <Switch size="sm" checked={rectSigEnabled} onChange={setRectSigEnabled} />
                </div>

                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      Thinking Budget 约束错误整流
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      命中 budget_tokens &gt;= 1024 或 max_tokens 约束时自动调优为 32000 / 64000 重发
                    </div>
                  </div>
                  <Switch size="sm" checked={rectBudgetEnabled} onChange={setRectBudgetEnabled} />
                </div>
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  自定义签名错误匹配关键词（逗号分隔）
                </label>
                <FormInput
                  value={rectCustomPatterns}
                  onChange={(e) => setRectCustomPatterns(e.target.value)}
                  placeholder="例如：thinking_signature_invalid, invalid reasoning block"
                  className="input-field font-mono-num h-9.5 text-xs"
                />
              </div>
            </div>
          </div>
        )}

        {/* 5. Risk Control (Cyber Session Auto-Block) */}
        {section === 'risk' && (
          <div className="space-y-5">
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    风控中心 · Cyber 会话自动屏蔽
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    当上游命中安全阻断特征时自动在 TTL 窗口内隔离该会话（默认 600 秒），防止同会话反复触发导致上游限流或封禁
                  </p>
                </div>
                <div className="flex items-center gap-3">
                  <Switch size="sm" checked={riskEnabled} onChange={setRiskEnabled} label={riskEnabled ? '风控已启用' : '已关闭'} />
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        {
                          risk_control: {
                            enabled: riskEnabled,
                            cyber_session_block_enabled: cyberBlockEnabled,
                            cyber_session_block_ttl_secs: Math.max(30, Number(cyberTtlSecs) || 600),
                            cyber_keywords: cyberKeywords
                              .split(/[,，\n]/)
                              .map((s) => s.trim())
                              .filter(Boolean),
                          },
                        },
                        '风控中心策略已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    <span>{saving ? '保存中...' : '保存风控策略'}</span>
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 dark:border-white/8 dark:bg-[#141417]">
                  <div>
                    <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      Cyber 会话自动屏蔽
                    </div>
                    <div className="mt-0.5 text-[11px] text-neutral-400">
                      触发 cyber_policy 后直接前置拦截同会话后续请求（0 扣费、不降渠道可用率）
                    </div>
                  </div>
                  <Switch size="sm" checked={cyberBlockEnabled} onChange={setCyberBlockEnabled} />
                </div>

                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    自动屏蔽持续时长（秒，默认 600 秒）
                  </label>
                  <FormInput
                    type="number"
                    min="30"
                    max="86400"
                    value={cyberTtlSecs}
                    onChange={(e) => setCyberTtlSecs(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>

              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  扩展风控关键词
                </label>
                <FormInput
                  value={cyberKeywords}
                  onChange={(e) => setCyberKeywords(e.target.value)}
                  placeholder="可选自定义拦截词"
                  className="input-field h-9.5 text-xs"
                />
              </div>
            </div>

            {/* Live Blocked Sessions List */}
            <div className="surface-card overflow-hidden rounded-2xl">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/80 px-5 py-3.5 dark:border-white/8">
                <div className="text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                  当前隔离中的 Cyber 会话 ({cyberBlocks.length})
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={riskLoading}
                    onClick={() => void loadRiskBlocks()}
                    className="btn-secondary h-8 px-3 text-xs"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${riskLoading ? 'animate-spin' : ''}`} />
                    刷新
                  </button>
                  {cyberBlocks.length > 0 && (
                    <button
                      type="button"
                      onClick={() => {
                        void clearRiskControlBlocks().then(() => {
                          onNotify('已清空全部隔离会话', 'info');
                          void loadRiskBlocks();
                        });
                      }}
                      className="btn-secondary h-8 px-3 text-xs text-rose-500"
                    >
                      全部解封
                    </button>
                  )}
                </div>
              </div>

              {cyberBlocks.length === 0 ? (
                <div className="py-10 text-center text-xs text-neutral-400">
                  当前暂无被隔离的高风险会话
                </div>
              ) : (
                <div className="divide-y divide-neutral-200/60 dark:divide-white/6">
                  {cyberBlocks.map((b) => (
                    <div
                      key={b.session_key}
                      className="flex flex-wrap items-center justify-between gap-3 px-5 py-3 text-xs"
                    >
                      <div className="min-w-0 space-y-0.5">
                        <div className="font-mono-num truncate font-semibold text-neutral-800 dark:text-neutral-100">
                          会话指纹：{b.session_key.slice(0, 24)}...
                        </div>
                        <div className="text-[11px] text-neutral-500">
                          原因：{b.reason} · 解封时间：{new Date(b.expires_at).toLocaleString('zh-CN')}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => {
                          void unblockRiskControlSession(b.session_key).then(() => {
                            onNotify('已手动解封该会话', 'success');
                            void loadRiskBlocks();
                          });
                        }}
                        className="btn-secondary h-7.5 px-2.5 text-[11px]"
                      >
                        立即解封
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {/* 5b. Error Passthrough Rules */}
        {section === 'passthrough' && (
          <div className="space-y-5">
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    上游错误透传规则 (Error Passthrough Rules)
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    按优先级匹配上游状态码、平台与关键词，控制向客户端透传状态码/响应体或返回自定义提示，并支持跳过渠道可用性惩罚
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => void loadPassthroughRules()}
                    className="btn-secondary h-9 px-3 text-xs"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${passthroughLoading ? 'animate-spin' : ''}`} />
                    刷新
                  </button>
                  <button
                    type="button"
                    onClick={openNewRuleModal}
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    新增规则
                  </button>
                </div>
              </div>

              {visibleRules.length === 0 ? (
                <div className="rounded-xl border border-dashed border-neutral-200 py-10 text-center text-xs text-neutral-400 dark:border-white/10">
                  暂无错误透传规则，点击右上角「新增规则」添加。
                </div>
              ) : (
                <div className="space-y-2.5">
                  {visibleRules.map((rule) => (
                    <div
                      key={rule.id}
                      className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-neutral-200/80 px-4 py-3 text-xs dark:border-white/10"
                    >
                      <div className="min-w-0 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/10 dark:text-neutral-300">
                            P{rule.priority}
                          </span>
                          <span className="font-semibold text-neutral-900 dark:text-neutral-50">
                            {rule.name}
                          </span>
                          {rule.skip_monitoring && (
                            <span className="rounded-full bg-amber-500/12 px-2 py-0.5 text-[10px] font-medium text-amber-600 dark:text-amber-300">
                              跳过监控惩罚
                            </span>
                          )}
                        </div>
                        <div className="flex flex-wrap items-center gap-2 text-[11px] text-neutral-500">
                          <span>状态码: {rule.error_codes.length ? rule.error_codes.join(', ') : '全部'}</span>
                          <span>·</span>
                          <span>
                            关键词 ({rule.match_mode === 'all' ? '全部命中' : '任一命中'}):{' '}
                            {rule.keywords.length ? rule.keywords.join(', ') : '不限'}
                          </span>
                          <span>·</span>
                          <span>
                            输出: {rule.passthrough_code ? '透传原状态码' : `HTTP ${rule.response_code ?? 502}`} /{' '}
                            {rule.passthrough_body ? '透传上游错误详情' : rule.custom_message || '默认提示'}
                          </span>
                        </div>
                      </div>
                      <div className="flex items-center gap-2">
                        <Switch
                          size="sm"
                          checked={rule.enabled}
                          onChange={(next) => {
                            void updateErrorPassthroughRule(rule.id, { ...rule, enabled: next }).then(() =>
                              void loadPassthroughRules(),
                            );
                          }}
                        />
                        <button
                          type="button"
                          onClick={() => openEditRuleModal(rule)}
                          className="btn-secondary h-8 px-2.5 text-[11px]"
                        >
                          <Edit3 className="h-3 w-3" />
                          编辑
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            scheduleDeletion({
                              keys: [`error-rule:${rule.id}`], label: `错误透传规则「${rule.name}」`,
                              remove: () => deleteErrorPassthroughRule(rule.id),
                              refresh: loadPassthroughRules, notify: onNotify,
                            });
                          }}
                          className="btn-secondary h-8 px-2.5 text-[11px] text-rose-500"
                        >
                          <Trash2 className="h-3 w-3" />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <Dialog
              open={ruleModalOpen}
              onClose={() => setRuleModalOpen(false)}
              title={editingRuleId ? '编辑错误透传规则' : '新增错误透传规则'}
              maxWidthClass="max-w-lg"
            >
              <div className="space-y-3.5 text-xs">
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <div className="sm:col-span-2">
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">规则名称</label>
                    <FormInput
                      value={rName}
                      onChange={(e) => setRName(e.target.value)}
                      placeholder="例如：透传上游 400 参数错误"
                      className="input-field h-9 text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">优先级 (越小越先)</label>
                    <FormInput
                      type="number"
                      value={rPriority}
                      onChange={(e) => setRPriority(e.target.value)}
                      className="input-field font-mono-num h-9 text-xs"
                    />
                  </div>
                </div>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                      匹配状态码 (逗号分隔，留空全部)
                    </label>
                    <FormInput
                      value={rCodes}
                      onChange={(e) => setRCodes(e.target.value)}
                      placeholder="400, 429"
                      className="input-field h-9 font-mono text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                      匹配平台 (逗号分隔，留空全部)
                    </label>
                    <FormInput
                      value={rPlatforms}
                      onChange={(e) => setRPlatforms(e.target.value)}
                      placeholder="openai, anthropic"
                      className="input-field h-9 font-mono text-xs"
                    />
                  </div>
                </div>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <div className="sm:col-span-2">
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                      关键词匹配 (逗号分隔)
                    </label>
                    <FormInput
                      value={rKeywords}
                      onChange={(e) => setRKeywords(e.target.value)}
                      placeholder="context_length_exceeded, content_policy"
                      className="input-field h-9 font-mono text-xs"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-neutral-500">匹配方式</label>
                    <Select
                      value={rMatchMode}
                      onChange={(v) => setRMatchMode(v as 'any' | 'all')}
                      options={[
                        { value: 'any', label: '命中任一 (any)' },
                        { value: 'all', label: '全部命中 (all)' },
                      ]}
                    />
                  </div>
                </div>
                <div className="surface-subtle space-y-2.5 rounded-xl p-3">
                  <div className="flex items-center justify-between">
                    <span>启用该规则</span>
                    <Switch size="sm" checked={rEnabled} onChange={setREnabled} />
                  </div>
                  <div className="flex items-center justify-between">
                    <span>透传上游 HTTP 状态码</span>
                    <Switch size="sm" checked={rPassthroughCode} onChange={setRPassthroughCode} />
                  </div>
                  {!rPassthroughCode && (
                    <FormInput
                      type="number"
                      value={rResponseCode}
                      onChange={(e) => setRResponseCode(e.target.value)}
                      placeholder="自定义 HTTP 状态码 (例如 400)"
                      className="input-field font-mono-num h-8.5 text-xs"
                    />
                  )}
                  <div className="flex items-center justify-between">
                    <span>透传上游错误详情（脱敏后）</span>
                    <Switch size="sm" checked={rPassthroughBody} onChange={setRPassthroughBody} />
                  </div>
                  {!rPassthroughBody && (
                    <FormInput
                      value={rCustomMsg}
                      onChange={(e) => setRCustomMsg(e.target.value)}
                      placeholder="自定义错误消息内容"
                      className="input-field h-8.5 text-xs"
                    />
                  )}
                  <div className="flex items-center justify-between">
                    <span>命中时跳过渠道监控扣分</span>
                    <Switch size="sm" checked={rSkipMonitoring} onChange={setRSkipMonitoring} />
                  </div>
                </div>
                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setRuleModalOpen(false)}
                    className="btn-secondary h-9 px-4 text-xs"
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    disabled={savingRule}
                    onClick={() => void handleSavePassthroughRule()}
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    {savingRule ? '保存中...' : '保存规则'}
                  </button>
                </div>
              </div>
            </Dialog>
          </div>
        )}

        {/* 6. Upstream Multiplier Probe & Log Lifecycle */}
        {section === 'upstream' && (
          <div className="space-y-5">
            <BalanceAlertForm
              title="渠道余额邮件提醒"
              description="收件人统一在「注册与邮件 → 管理员通知」设置。每个渠道在同一低余额期间提醒一次，美元余额按这里的汇率折算。仅统计有明确币种和余额的启用平台渠道"
              value={settings?.site?.channel_balance_alert}
              defaultThreshold={10}
              saving={saving}
              onSave={(alert) => void savePartialSettings({
                channel_balance_alert: { ...alert, usd_to_cny: Number(channelBalanceUsdRate) },
              }, '渠道余额提醒设置已保存')}
            >
              <label className="min-w-32 flex-1 text-xs text-neutral-600 sm:max-w-48 dark:text-neutral-300">
                1 美元折合人民币（元）
                <FormInput
                  type="number"
                  className="input-field mt-1.5 h-9 w-full text-xs"
                  min={0.01}
                  max={100}
                  step="any"
                  required
                  value={channelBalanceUsdRate}
                  onChange={(event) => setChannelBalanceUsdRate(event.target.value)}
                  disabled={saving}
                />
              </label>
            </BalanceAlertForm>
            <form
              className="surface-card space-y-4 rounded-2xl p-5 sm:p-6"
              onSubmit={(event) => {
                event.preventDefault();
                void savePartialSettings(
                  {
                    channel_cache_min_hit_pct: Number(channelCacheMinHitPct),
                    channel_cache_excluded_user_ids: channelCacheExcludedUserIds,
                  },
                  '渠道统计设置已保存',
                );
              }}
            >
              <div>
                <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">渠道状态统计</h3>
                <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                  低于门槛或来自已选用户的请求不参与缓存率计算，仍计入请求数、可用率和首字统计。设为 0% 可关闭门槛过滤。
                </p>
              </div>
              <div className="flex flex-wrap items-end gap-3">
                <label className="w-48 space-y-1.5 text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  <span>缓存率统计门槛（%）</span>
                  <FormInput
                    type="number"
                    min={0}
                    max={100}
                    step={1}
                    required
                    value={channelCacheMinHitPct}
                    onChange={(event) => setChannelCacheMinHitPct(event.target.value)}
                    className="input-field font-mono-num h-9 text-xs"
                  />
                </label>
                <div className="min-w-0 flex-1 space-y-1.5 text-xs font-medium text-neutral-600 dark:text-neutral-300 sm:min-w-56">
                  <div>缓存率统计排除用户</div>
                  <Select multiple searchable size="sm" ariaLabel="缓存率统计排除用户"
                    searchPlaceholder="输入用户名或邮箱" placeholder="选择不计入缓存率的用户"
                    emptyText="没有匹配的用户" disabled={saving || !settings?.site}
                    value={channelCacheExcludedUserIds} onChange={setChannelCacheExcludedUserIds}
                    options={channelCacheUserOptions} />
                </div>
                <button type="submit" disabled={saving || !settings?.site} className="btn-primary h-9 px-4 text-xs">
                  <Save className="h-3.5 w-3.5" />
                  保存统计设置
                </button>
              </div>
            </form>
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    上游倍率定时探测与成本同步
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    仅为启用 Sub2API 余额协议的渠道探测并同步成本倍率
                  </p>
                </div>
                <div className="flex items-center gap-2.5">
                  <Switch
                    size="sm"
                    checked={probeEnabled}
                    onChange={setProbeEnabled}
                    label={probeEnabled ? '自动探测已开启' : '已关闭'}
                  />
                  <button
                    type="button"
                    disabled={probingNow}
                    onClick={() => void handleProbeUpstreamNow()}
                    className="btn-secondary h-9 px-3.5 text-xs"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${probingNow ? 'animate-spin' : ''}`} />
                    {probingNow ? '探测中...' : '立即探测同步'}
                  </button>
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        {
                          upstream_rate_probe: {
                            enabled: probeEnabled,
                            interval_minutes: Math.min(1440, Math.max(5, Number(probeIntervalMins) || 30)),
                            max_auto_multiplier: Math.min(100, Math.max(0.1, Number(probeMaxMul) || 100)),
                          },
                        },
                        '上游倍率探测配置已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    保存探测配置
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    上游倍率探测周期 (分钟)
                  </label>
                  <FormInput
                    type="number"
                    min="5"
                    max="1440"
                    value={probeIntervalMins}
                    onChange={(e) => setProbeIntervalMins(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    自动写入倍率安全上限
                  </label>
                  <FormInput
                    type="number"
                    min="1"
                    max="100"
                    step="0.5"
                    value={probeMaxMul}
                    onChange={(e) => setProbeMaxMul(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>

              {probeStatus && probeStatus.results.length > 0 && (
                <div className="space-y-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3.5 text-xs dark:border-white/8 dark:bg-[#141417]">
                  <div className="font-mono-num text-[11px] text-neutral-500">
                    已探测 {probeStatus.probed_count} 个渠道 · 更新 {probeStatus.synced_count} 个
                  </div>
                  <div className="space-y-1.5">
                    {probeStatus.results.map((r) => (
                      <div
                        key={r.account_id}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-white px-3 py-2 dark:bg-[#18181D]"
                      >
                        <span className="font-medium text-neutral-800 dark:text-neutral-100">
                          {r.account_name}
                        </span>
                        <span className="text-[11px] text-neutral-500">{r.message}</span>
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>

            {/* Codex Client Version Auto-Sync */}
            <div className="surface-card space-y-5 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    ChatGPT Codex 客户端版本与自动同步
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    拉取 Codex 模型清单、协议探测与上游推理共用的客户端版本；每 6 小时自动跟随 GitHub openai/codex 最新稳定版
                  </p>
                </div>
                <div className="flex items-center gap-2.5">
                  <Switch
                    size="sm"
                    checked={codexAutoSyncEnabled}
                    onChange={setCodexAutoSyncEnabled}
                    label={codexAutoSyncEnabled ? '自动同步已开启' : '已关闭'}
                  />
                  <button
                    type="button"
                    disabled={syncingCodexVersion}
                    onClick={() => void handleSyncCodexVersionNow()}
                    className="btn-secondary h-9 px-3.5 text-xs"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${syncingCodexVersion ? 'animate-spin' : ''}`} />
                    {syncingCodexVersion ? '同步中...' : '立即同步版本'}
                  </button>
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        {
                          openai_codex_client_version: codexVersionOverride.trim(),
                          openai_codex_version_auto_sync_enabled: codexAutoSyncEnabled,
                        },
                        'Codex 客户端版本配置已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    保存版本配置
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    管理员固定版本号（可选覆写，留空则跟随自动同步）
                  </label>
                  <FormInput
                    type="text"
                    placeholder="留空自动跟随（示例：0.175.0）"
                    value={codexVersionOverride}
                    onChange={(e) => setCodexVersionOverride(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3.5 py-2.5 text-xs dark:border-white/8 dark:bg-[#141417]">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-neutral-500">当前出站生效版本</span>
                    <span className="font-mono-num rounded bg-emerald-500/12 px-2 py-0.5 font-semibold text-emerald-700 dark:text-emerald-300">
                      {codexVersionEffective}
                    </span>
                  </div>
                  <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-neutral-500">
                    <span>自动同步值：{codexVersionSynced || '尚未同步'}</span>
                    <span>
                      最近同步：
                      {codexVersionSyncedAt ? new Date(codexVersionSyncedAt).toLocaleString('zh-CN') : '-'}
                    </span>
                  </div>
                </div>
              </div>
            </div>

            {/* Log Retention */}
            <div className="surface-card space-y-4 rounded-2xl p-6">
              <div className="flex flex-wrap items-center justify-between gap-4">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    请求日志生命周期与分区清理
                  </h3>
                  <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    仅清理过期模型请求详情与性能审计分区，所有费用、充值及兑换记录永久独立保留。
                  </p>
                </div>

                <div className="flex flex-wrap items-center gap-2.5">
                  <span className="text-xs text-neutral-500">保留天数</span>
                  <FormInput
                    value={days}
                    onChange={(e) => setDays(e.target.value)}
                    className="input-field font-mono-num h-9 w-24 px-3 text-sm"
                  />
                  <button
                    type="button"
                    onClick={() => void handleSaveRetention(false)}
                    className="btn-secondary h-9 px-3.5 text-xs"
                  >
                    保存天数
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleSaveRetention(true)}
                    className="inline-flex h-9 items-center gap-1.5 rounded-[10px] bg-rose-600 px-3.5 text-xs font-medium text-white transition hover:bg-rose-700"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    仅清理过期请求日志
                  </button>
                </div>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
              <StatusCard
                icon={<Database className="h-4.5 w-4.5 text-indigo-500" />}
                title="PostgreSQL 账本与状态"
                status={
                  settings?.pg_connected
                    ? '已连接'
                    : settings?.has_pg
                      ? '连接异常'
                      : '本地文件回退'
                }
                ok={Boolean(settings?.pg_connected ?? settings?.has_pg)}
                desc="支持全量站点状态 JSONB 与请求流水持久化"
              />
              <StatusCard
                icon={<Server className="h-4.5 w-4.5 text-emerald-500" />}
                title="Redis 8 并发与热同步"
                status={
                  settings?.redis_connected
                    ? '已连接'
                    : settings?.has_redis
                      ? '连接异常'
                      : '单机内存调度'
                }
                ok={Boolean(settings?.redis_connected ?? settings?.has_redis)}
                desc="负责并发限流、粘性会话与 OAuth 分布式锁"
              />
              <StatusCard
                icon={<Globe className="h-4.5 w-4.5 text-cyan-500" />}
                title="API 接入地址"
                status="运行中"
                ok
                desc={`同时承载 Web 控制台与 ${origin}/v1 API`}
              />
            </div>
          </div>
        )}

        {/* 7. AFF Config & Audit */}
        {section === 'aff' && (
          <div className="space-y-5">
            {!operationsView && <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-4 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    邀请返利 (AFF) 全局规则
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    好友通过邀请链接注册后，仅在线支付成功的充值订单计入返利。
                  </p>
                </div>
                <div className="flex items-center gap-3">
                  <Switch
                    size="sm"
                    checked={affEnabled}
                    onChange={setAffEnabled}
                    label={affEnabled ? '返利已开启' : '已关闭'}
                  />
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() =>
                      void savePartialSettings(
                        {
                          aff_enabled: affEnabled,
                          aff_rate_bps: Math.min(10_000, Math.max(0, Math.round((Number(affRatePct) || 0) * 100))),
                          aff_max_per_user_nano_cny: cnyToNano(Math.max(0, Number(affMaxCny) || 0)),
                        },
                        '邀请返利设置已保存',
                      )
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <Save className="h-3.5 w-3.5" />
                    <span>{saving ? '保存中...' : '保存返利配置'}</span>
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    在线支付返利比例 (%)
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    max="100"
                    step="0.5"
                    value={affRatePct}
                    onChange={(e) => setAffRatePct(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>

                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    单名受邀用户返利上限 (¥，0 为不限)
                  </label>
                  <FormInput
                    type="number"
                    min="0"
                    step="1"
                    value={affMaxCny}
                    onChange={(e) => setAffMaxCny(e.target.value)}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>
            </div>}

            <div className="surface-card overflow-hidden rounded-2xl">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-neutral-200/80 px-5 py-4 dark:border-white/8">
                <div className="flex flex-wrap items-center gap-3">
                  {operationsView ? <h2 className="text-sm font-semibold">{{ invites: "邀请记录", commissions: "返利记录", transfers: "提取记录" }[affAuditTab]}</h2> : <SegmentedControl
                    layoutId="admin-aff-audit-tab"
                    size="sm"
                    value={affAuditTab}
                    onChange={(v) => setAffAuditTab(v as AffAuditTab)}
                    options={[
                      { value: 'invites', label: `邀请记录 (${affOverview?.invites.length ?? 0})` },
                      { value: 'commissions', label: `返利记录 (${affOverview?.commissions.length ?? 0})` },
                      { value: 'transfers', label: `提取记录 (${affOverview?.transfers.length ?? 0})` },
                    ]}
                  />}
                  <div className="font-mono-num flex items-center gap-3 text-[11px] text-neutral-500">
                    <span>
                      累计返利{' '}
                      <strong className="text-emerald-600 dark:text-emerald-400">
                        {formatCnyShort(totalCommissionNano)}
                      </strong>
                    </span>
                    <span>
                      累计提取{' '}
                      <strong className="text-neutral-900 dark:text-neutral-100">
                        {formatCnyShort(totalTransferNano)}
                      </strong>
                    </span>
                  </div>
                </div>
                <button
                  type="button"
                  disabled={affLoading}
                  onClick={() => void loadAffOverview()}
                  className="btn-secondary h-8 px-3 text-xs"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${affLoading ? 'animate-spin' : ''}`} />
                  刷新审计
                </button>
              </div>

              {affAuditTab === 'invites' && (
                <div className="md:overflow-x-auto">
                  <table className="responsive-records w-full text-left text-xs">
                    <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                      <tr>
                        <th className="px-5 py-3 font-medium">邀请人</th>
                        <th className="px-4 py-3 font-medium">受邀新用户</th>
                        <th className="px-4 py-3 font-medium">使用邀请码</th>
                        <th className="px-5 py-3 text-right font-medium">绑定时间</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                      {(affOverview?.invites ?? []).length === 0 ? (
                        <tr>
                          <td colSpan={4} className="py-10 text-center text-neutral-400">
                            暂无邀请绑定记录
                          </td>
                        </tr>
                      ) : (
                        affRecords.invites.map((inv) => (
                          <tr key={inv.id}>
                            <td data-mobile-label="邀请人" className="px-5 py-3 font-medium text-neutral-900 dark:text-neutral-100">
                              {inv.inviter_username || inv.inviter_id}
                            </td>
                            <td data-mobile-label="受邀新用户" className="px-4 py-3 text-neutral-700 dark:text-neutral-200">
                              {inv.invitee_username}
                              {inv.invitee_email ? ` (${inv.invitee_email})` : ''}
                            </td>
                            <td data-mobile-label="使用邀请码" className="font-mono-num px-4 py-3 text-neutral-500">
                              {inv.aff_code}
                            </td>
                            <td data-mobile-label="绑定时间" className="font-mono-num px-5 py-3 text-right text-neutral-400">
                              {new Date(inv.created_at).toLocaleString('zh-CN')}
                            </td>
                          </tr>
                        ))
                      )}
                    </tbody>
                  </table>
                </div>
              )}

              {affAuditTab === 'commissions' && (
                <div className="md:overflow-x-auto">
                  <table className="responsive-records w-full text-left text-xs">
                    <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                      <tr>
                        <th className="px-5 py-3 font-medium">受益邀请人</th>
                        <th className="px-4 py-3 font-medium">充值用户</th>
                        <th className="px-4 py-3 font-medium">来源</th>
                        <th className="px-4 py-3 text-right font-medium">充值金额</th>
                        <th className="px-4 py-3 text-right font-medium">发放返利</th>
                        <th className="px-5 py-3 text-right font-medium">时间</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                      {(affOverview?.commissions ?? []).length === 0 ? (
                        <tr>
                          <td colSpan={6} className="py-10 text-center text-neutral-400">
                            暂无返利流水记录
                          </td>
                        </tr>
                      ) : (
                        affRecords.commissions.map((c) => (
                          <tr key={c.id}>
                            <td data-mobile-label="受益邀请人" className="px-5 py-3 font-medium text-neutral-900 dark:text-neutral-100">
                              {c.inviter_username || c.inviter_id}
                            </td>
                            <td data-mobile-label="充值用户" className="px-4 py-3 text-neutral-700 dark:text-neutral-200">
                              {c.invitee_username}
                            </td>
                            <td data-mobile-label="来源" className="px-4 py-3">
                              <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                                {commissionSource(c.source_kind)}
                              </span>
                            </td>
                            <td data-mobile-label="充值金额" className="font-mono-num px-4 py-3 text-right text-neutral-600 dark:text-neutral-300">
                              {formatCnyShort(c.recharge_nano_cny)}
                            </td>
                            <td data-mobile-label="发放返利" className="font-mono-num px-4 py-3 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                              +{formatCnyShort(c.commission_nano_cny)}
                            </td>
                            <td data-mobile-label="时间" className="font-mono-num px-5 py-3 text-right text-neutral-400">
                              {new Date(c.created_at).toLocaleString('zh-CN')}
                            </td>
                          </tr>
                        ))
                      )}
                    </tbody>
                  </table>
                </div>
              )}

              {affAuditTab === 'transfers' && (
                <div className="md:overflow-x-auto">
                  <table className="responsive-records w-full text-left text-xs">
                    <thead className="border-b border-neutral-200/80 bg-[#F8F9FA] text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                      <tr>
                        <th className="px-5 py-3 font-medium">提取用户</th>
                        <th className="px-4 py-3 text-right font-medium">转入账户金额</th>
                        <th className="px-4 py-3 text-right font-medium">转入后账户余额</th>
                        <th className="px-5 py-3 text-right font-medium">提取时间</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-neutral-200/60 dark:divide-white/6">
                      {(affOverview?.transfers ?? []).length === 0 ? (
                        <tr>
                          <td colSpan={4} className="py-10 text-center text-neutral-400">
                            暂无返利转余额提取记录
                          </td>
                        </tr>
                      ) : (
                        affRecords.transfers.map((t) => (
                          <tr key={t.id}>
                            <td data-mobile-label="提取用户" data-mobile-wide className="px-5 py-3 font-medium text-neutral-900 dark:text-neutral-100">
                              {t.username || t.tenant_id}
                              {t.email ? ` (${t.email})` : ''}
                            </td>
                            <td data-mobile-label="转入账户金额" className="font-mono-num px-4 py-3 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                              {formatCnyShort(t.amount_nano_cny)}
                            </td>
                            <td data-mobile-label="转入后账户余额" className="font-mono-num px-4 py-3 text-right text-neutral-600 dark:text-neutral-300">
                              {formatCnyShort(t.balance_after_nano_cny)}
                            </td>
                            <td data-mobile-label="提取时间" data-mobile-wide className="font-mono-num px-5 py-3 text-right text-neutral-400">
                              {new Date(t.created_at).toLocaleString('zh-CN')}
                            </td>
                          </tr>
                        ))
                      )}
                    </tbody>
                  </table>
                </div>
              )}
              <Pagination {...affRecords.pagination} />
            </div>
          </div>
        )}

        {/* 8. Version & Updates */}
        {section === 'version' && (
          <div className="space-y-5">
            <div className="surface-card space-y-4 rounded-2xl p-5 sm:p-6">
              <div className="flex flex-wrap items-center justify-between gap-4 border-b border-neutral-200/70 pb-4 dark:border-white/8">
                <div>
                  <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                    Refract 版本与发布状态
                  </h3>
                  <p className="mt-0.5 text-xs text-neutral-400">
                    开源仓库与 GHCR 镜像发布状态实时检测
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <a
                    href={versionInfo?.repo_url || settings?.repo_url || 'https://github.com/LectWolf/Refract'}
                    target="_blank"
                    rel="noreferrer"
                    className="btn-secondary h-9 px-3.5 text-xs"
                  >
                    <ExternalLink className="h-3.5 w-3.5" />
                    GitHub 仓库
                  </a>
                  <button
                    type="button"
                    disabled={checkingVersion}
                    onClick={() => void loadVersionCheck(true)}
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${checkingVersion ? 'animate-spin' : ''}`} />
                    {checkingVersion ? '检查中...' : '检查更新'}
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                  <div className="text-[11px] text-neutral-500">当前运行版本</div>
                  <div className="font-mono-num mt-1.5 text-lg font-semibold text-neutral-900 dark:text-white">
                    v{versionInfo?.current_version || settings?.version || '0.1.2.20'}
                  </div>
                </div>

                <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                  <div className="text-[11px] text-neutral-500">远端最新版本</div>
                  <div className="mt-1.5 flex items-center gap-2">
                    <span className="font-mono-num text-lg font-semibold text-neutral-900 dark:text-white">
                      v{versionInfo?.latest_version || settings?.version || '0.1.2.20'}
                    </span>
                    {versionInfo?.has_update ? (
                      <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10.5px] font-medium text-emerald-600 dark:text-emerald-400">
                        发现新版本
                      </span>
                    ) : versionInfo && !versionInfo.check_error ? (
                      <span className="rounded-full bg-neutral-200/80 px-2 py-0.5 text-[10.5px] font-medium text-neutral-600 dark:bg-white/10 dark:text-neutral-300">
                        已是最新
                      </span>
                    ) : null}
                  </div>
                </div>

                <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                  <div className="text-[11px] text-neutral-500">数据与并发引擎</div>
                  <div className="mt-1.5 flex flex-wrap items-center gap-1.5 text-xs font-medium">
                    <span className="inline-flex items-center gap-1 rounded-md bg-white px-2 py-0.5 text-neutral-700 dark:bg-[#18181D] dark:text-neutral-200">
                      <span className={settings?.pg_connected ? 'status-dot-green' : 'status-dot-amber'} />
                      {settings?.pg_connected ? 'PG 已连接' : settings?.has_pg ? 'PG 离线' : '本地 JSON'}
                    </span>
                    <span className="inline-flex items-center gap-1 rounded-md bg-white px-2 py-0.5 text-neutral-700 dark:bg-[#18181D] dark:text-neutral-200">
                      <span className={settings?.redis_connected ? 'status-dot-green' : 'status-dot-amber'} />
                      {settings?.redis_connected ? 'Redis 已连接' : settings?.has_redis ? 'Redis 离线' : '内存缓存'}
                    </span>
                  </div>
                </div>
              </div>

              {versionInfo?.check_error && (
                <div className="rounded-xl border border-amber-500/30 bg-amber-500/8 px-4 py-3 text-xs text-amber-800 dark:text-amber-300">
                  更新检测提示：{versionInfo.check_error}
                </div>
              )}

              {versionInfo?.release_notes && (
                <div className="space-y-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-semibold text-neutral-800 dark:text-neutral-100">
                      发行说明 · v{versionInfo.latest_version}
                    </span>
                    <a
                      href={versionInfo.release_url}
                      target="_blank"
                      rel="noreferrer"
                      className="inline-flex items-center gap-1 text-emerald-600 hover:underline dark:text-emerald-400"
                    >
                      查看 Release 详情
                      <ExternalLink className="h-3 w-3" />
                    </a>
                  </div>
                  <MarkdownRenderer content={versionInfo.release_notes} />
                </div>
              )}

              <div className="space-y-2 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-4 dark:border-white/8 dark:bg-[#141417]">
                <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                  Docker Compose 一键升级命令
                </div>
                <pre className="font-mono-num rounded-lg bg-neutral-900 px-3.5 py-2.5 text-[11.5px] whitespace-pre-wrap wrap-anywhere text-neutral-100 dark:bg-black/40">
                  docker compose pull &amp;&amp; docker compose up -d
                </pre>
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Multi-Scene Email Template Editor & Preview Dialog */}
      <Dialog
        open={templateModalOpen}
        onClose={() => setTemplateModalOpen(false)}
        title="邮件模板配置与实时预览"
        description="左侧切换通知场景，右侧自定义邮件标题、HTML 模板并可实时预览无滚动条效果"
        maxWidthClass="max-w-5xl"
      >
        <div className="grid grid-cols-1 gap-4 md:grid-cols-[210px_minmax(0,1fr)]">
          {/* Left: Scene List & Variable Chips */}
          <div className="space-y-3">
            <div className="space-y-1">
              {EMAIL_TEMPLATE_META.map((item) => {
                const active = activeTemplateKey === item.key;
                return (
                  <button
                    key={item.key}
                    type="button"
                    onClick={() => {
                      setActiveTemplateKey(item.key);
                      setPreviewFrameHeight(390);
                    }}
                    className={`w-full rounded-xl border px-3 py-2.5 text-left transition ${
                      active
                        ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                        : 'border-neutral-200/80 bg-[#F8F9FA] text-neutral-700 hover:border-neutral-300 dark:border-white/8 dark:bg-[#141417] dark:text-neutral-300'
                    }`}
                  >
                    <div className="text-xs font-semibold">{item.label}</div>
                    <div className="mt-0.5 text-[10.5px] text-neutral-400">{item.desc}</div>
                  </button>
                );
              })}
            </div>

            <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3 dark:border-white/8 dark:bg-[#141417]">
              <div className="mb-2 text-[11px] font-semibold text-neutral-600 dark:text-neutral-300">
                当前场景可用变量
              </div>
              <div className="flex flex-wrap gap-1.5">
                {currentTemplateMeta.vars.map((v) => (
                  <button
                    key={v}
                    type="button"
                    onClick={() => {
                      navigator.clipboard?.writeText(v).catch(() => {});
                      onNotify(`已复制变量 ${v}`, 'info');
                    }}
                    className="font-mono-num rounded-md border border-neutral-200 bg-white px-1.5 py-0.5 text-[10px] text-neutral-600 hover:border-emerald-500/40 hover:text-emerald-600 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300"
                  >
                    {v}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {/* Right: Subject + Source/Preview + Test Send */}
          <div className="min-w-0 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-[220px] flex-1">
                <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                  邮件标题
                </label>
                <FormInput
                  value={currentTemplateConfig.subject}
                  onChange={(e) => {
                    const val = e.target.value;
                    setEmailTemplates((prev) => ({
                      ...prev,
                      [activeTemplateKey]: {
                        subject: val,
                        html: prev[activeTemplateKey]?.html ?? currentTemplateConfig.html,
                      },
                    }));
                  }}
                  className="input-field h-9 text-xs"
                />
              </div>
              <div className="flex items-end gap-2 self-end">
                <SegmentedControl
                  size="sm"
                  value={templateViewMode}
                  onChange={(v) => setTemplateViewMode(v as 'source' | 'preview')}
                  options={[
                    { value: 'preview', label: '实时预览', icon: <Eye className="h-3 w-3" /> },
                    { value: 'source', label: 'HTML 源码', icon: <Code2 className="h-3 w-3" /> },
                  ]}
                />
                <button
                  type="button"
                  onClick={() => {
                    const orig = settings?.site?.smtp?.email_templates?.[activeTemplateKey];
                    if (orig) {
                      setEmailTemplates((prev) => ({
                        ...prev,
                        [activeTemplateKey]: { ...orig },
                      }));
                      onNotify('已还原当前模板至上次保存状态', 'info');
                    }
                  }}
                  className="btn-secondary h-8.5 px-2.5 text-xs"
                >
                  <RotateCcw className="h-3 w-3" />
                  还原
                </button>
              </div>
            </div>

            {templateViewMode === 'source' ? (
              <FormTextarea
                rows={15}
                value={currentTemplateConfig.html}
                onChange={(e) => {
                  const val = e.target.value;
                  setEmailTemplates((prev) => ({
                    ...prev,
                    [activeTemplateKey]: {
                      subject:
                        prev[activeTemplateKey]?.subject ?? currentTemplateMeta.defaultSubject,
                      html: val,
                    },
                  }));
                }}
                className="input-field font-mono-num min-h-[360px] p-3 text-[11px] leading-relaxed"
              />
            ) : (
              <div className="overflow-hidden rounded-xl border border-neutral-200/80 bg-[#09090b] dark:border-white/10">
                {emailPreviewError ? (
                  <p role="alert" className="p-5 text-sm text-red-400">{emailPreviewError}</p>
                ) : emailPreview?.key === activeTemplateKey ? (
                  <iframe
                    key={activeTemplateKey}
                    title="HTML Email Preview"
                    sandbox="allow-same-origin"
                    scrolling="no"
                    srcDoc={emailPreview.html}
                    style={{ height: `${previewFrameHeight}px` }}
                    onLoad={(e) => {
                      const doc = e.currentTarget.contentDocument;
                      if (doc) {
                        const measured = Math.max(
                          doc.documentElement.scrollHeight || 0,
                          doc.body?.scrollHeight || 0,
                        );
                        if (measured > 120) {
                          setPreviewFrameHeight(measured);
                        }
                      }
                    }}
                    className="block w-full overflow-hidden border-0 bg-[#09090b]"
                  />
                ) : <p className="p-5 text-sm text-neutral-300">正在生成预览…</p>}
              </div>
            )}

            <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
              <FormInput
                type="email"
                value={testEmailTo}
                onChange={(e) => setTestEmailTo(e.target.value)}
                placeholder="输入测试收件邮箱..."
                className="input-field h-8.5 w-56 text-xs"
              />
              <button
                type="button"
                disabled={sendingTestEmail}
                onClick={() => void handleSendTestEmail(activeTemplateKey)}
                className="btn-secondary h-8.5 px-3 text-xs"
              >
                <Send className="h-3.5 w-3.5 text-emerald-500" />
                {sendingTestEmail ? '发送中...' : '测试发送此模板'}
              </button>
            </div>
          </div>
        </div>
        <div className="mt-4 flex justify-end gap-2.5 border-t border-neutral-200/70 pt-4 dark:border-white/8">
          <button
            type="button"
            onClick={() => setTemplateModalOpen(false)}
            className="btn-secondary h-9 px-4 text-xs"
          >
            关闭
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={() =>
              void savePartialSettings(
                {
                  smtp: {
                    verify_email_subject:
                      emailTemplates.register_verify?.subject ?? smtpSubject.trim(),
                    verify_email_html_template:
                      emailTemplates.register_verify?.html ?? smtpHtmlTemplate,
                    email_templates: emailTemplates,
                  },
                },
                '邮件模板已保存',
              ).then(() => setTemplateModalOpen(false))
            }
            className="btn-primary h-9 px-4 text-xs"
          >
            <Save className="h-3.5 w-3.5" />
            <span>{saving ? '保存中...' : '保存邮件模板'}</span>
          </button>
        </div>
      </Dialog>

      {/* Add / Edit Payment Provider Instance Dialog */}
      <Dialog
        open={providerModalOpen}
        onClose={() => setProviderModalOpen(false)}
        title={editingProviderIdx !== null ? '编辑支付服务商实例' : '添加支付服务商实例'}
        description="配置官方支付宝当面付或第三方聚合通道凭证；支付宝异步通知地址自动跟随主 API 端点"
        maxWidthClass="max-w-xl"
      >
        <div className="space-y-4">
          <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-3">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                服务商类型
              </label>
              <Select
                value={providerDraft.provider_type}
                onChange={(val) => {
                  const meta = PAYMENT_PROVIDER_TYPES.find((p) => p.value === val);
                  setProviderDraft((prev) => ({
                    ...prev,
                    provider_type: val,
                    name: prev.name || meta?.label || val,
                  }));
                }}
                options={PAYMENT_PROVIDER_TYPES.map((p) => ({ value: p.value, label: p.label }))}
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                实例名称
              </label>
              <FormInput
                value={providerDraft.name}
                onChange={(e) => setProviderDraft((p) => ({ ...p, name: e.target.value }))}
                placeholder="支付宝官方"
                className="input-field h-9.5 text-xs"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                负载均衡权重
              </label>
              <FormInput
                type="number"
                min="1"
                value={providerDraft.weight}
                onChange={(e) =>
                  setProviderDraft((p) => ({
                    ...p,
                    weight: Math.max(1, Number(e.target.value) || 100),
                  }))
                }
                className="input-field font-mono-num h-9.5 text-xs"
              />
            </div>
          </div>

          {providerDraft.provider_type === 'alipay' ? (
            <div className="space-y-3.5">
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  支付宝应用 APPID
                </label>
                <FormInput
                  value={providerDraft.app_id}
                  onChange={(e) => setProviderDraft((p) => ({ ...p, app_id: e.target.value }))}
                  placeholder="202100..."
                  className="input-field font-mono-num h-9.5 text-xs"
                />
              </div>
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  应用私钥 PKCS8 (RSA2){' '}
                  {providerDraft.private_key_set ? '（已安全保存，留空不修改）' : ''}
                </label>
                <FormTextarea
                  rows={4}
                  value={providerDraft.private_key}
                  onChange={(e) =>
                    setProviderDraft((p) => ({ ...p, private_key: e.target.value }))
                  }
                  placeholder={
                    providerDraft.private_key_set ? '留空保持原有私钥不变...' : 'MIIEv...'
                  }
                  className="input-field font-mono-num p-3 text-[11px]"
                />
              </div>
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  支付宝公钥 (RSA2 验签公钥)
                </label>
                <FormTextarea
                  rows={3}
                  value={providerDraft.public_key}
                  onChange={(e) =>
                    setProviderDraft((p) => ({ ...p, public_key: e.target.value }))
                  }
                  placeholder="MIIBIjAN..."
                  className="input-field font-mono-num p-3 text-[11px]"
                />
              </div>
              <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3.5 py-2.5 text-[11px] text-neutral-500 dark:border-white/8 dark:bg-[#141417]">
                异步通知与回跳域名自动复用主 API 端点：<code className="font-mono-num wrap-anywhere text-emerald-500">{autoNotifyUrl}</code>
              </div>
            </div>
          ) : (
            <div className="space-y-3.5">
              <div>
                <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                  网关地址
                </label>
                <FormInput
                  value={providerDraft.endpoint_url}
                  onChange={(e) =>
                    setProviderDraft((p) => ({ ...p, endpoint_url: e.target.value }))
                  }
                  placeholder="https://pay.example.com"
                  className="input-field font-mono-num h-9.5 text-xs"
                />
              </div>
              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    商户 ID
                  </label>
                  <FormInput
                    value={providerDraft.merchant_id}
                    onChange={(e) =>
                      setProviderDraft((p) => ({ ...p, merchant_id: e.target.value }))
                    }
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    商户密钥 {providerDraft.merchant_key_set ? '（已保存，留空不变）' : ''}
                  </label>
                  <FormInput
                    type="password"
                    value={providerDraft.merchant_key}
                    onChange={(e) =>
                      setProviderDraft((p) => ({ ...p, merchant_key: e.target.value }))
                    }
                    placeholder={providerDraft.merchant_key_set ? '••••••••' : '输入密钥'}
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
              </div>
            </div>
          )}

          <div className="flex flex-wrap items-center gap-6 pt-1">
            <Switch
              size="sm"
              checked={providerDraft.enabled}
              onChange={(v) => setProviderDraft((p) => ({ ...p, enabled: v }))}
              label="启用该实例"
            />
            <Switch
              size="sm"
              checked={providerDraft.allow_refund}
              onChange={(v) => setProviderDraft((p) => ({ ...p, allow_refund: v }))}
              label="允许退款"
            />
            <Switch
              size="sm"
              checked={providerDraft.sandbox}
              onChange={(v) => setProviderDraft((p) => ({ ...p, sandbox: v }))}
              label="沙箱模式"
            />
          </div>
          <div className="mt-2 flex justify-end gap-2.5 border-t border-neutral-200/70 pt-4 dark:border-white/8">
            <button
              type="button"
              onClick={() => setProviderModalOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => {
                if (!providerDraft.name.trim()) {
                  onNotify('请输入服务商实例名称', 'error');
                  return;
                }
                const next =
                  editingProviderIdx !== null
                    ? paymentProviders.map((item, i) =>
                        i === editingProviderIdx ? providerDraft : item,
                      )
                    : [...paymentProviders, providerDraft];
                setPaymentProviders(next);
                setProviderModalOpen(false);
                void savePartialSettings(
                  { payment: buildPaymentPayload(next) },
                  editingProviderIdx !== null ? '服务商实例已更新' : '服务商实例已添加',
                );
              }}
              className="btn-primary h-9 px-4 text-xs"
            >
              <Save className="h-3.5 w-3.5" />
              <span>{saving ? '保存中...' : '保存实例'}</span>
            </button>
          </div>
        </div>
      </Dialog>

      {/* LinkSyncx 2-Step Admin Refund Confirmation Dialog */}
      <Dialog
        open={Boolean(refundModal)}
        onClose={() => setRefundModal(null)}
        title={refundModal?.step === 2 ? '二次确认：不可逆退款操作' : '订单退款设置'}
        description={
          refundModal
            ? `${refundModal.item.order.username} · 订单 ${refundModal.item.order.out_trade_no}`
            : undefined
        }
        maxWidthClass="max-w-md"
      >
        {refundModal && (
          <div className="space-y-4 text-xs">
            <div className="grid grid-cols-2 gap-3 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3 dark:border-white/10 dark:bg-white/[0.04]">
              <div>
                <div className="text-[11px] text-neutral-400">订单原金额</div>
                <div className="font-mono-num mt-0.5 text-sm font-semibold text-neutral-900 dark:text-white">
                  ¥{refundModal.item.order.amount_cny}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-neutral-400">用户当前余额</div>
                <div className="font-mono-num mt-0.5 text-sm font-semibold text-emerald-600 dark:text-emerald-400">
                  {formatCnyShort(refundModal.item.current_balance_nano_cny)}
                </div>
              </div>
            </div>

            {refundModal.step === 1 ? (
              <>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    退款金额
                  </label>
                  <FormInput
                    type="number"
                    min="0.01"
                    max={refundModal.item.order.amount_cny}
                    step="0.01"
                    value={refundModal.amountCny}
                    onChange={(e) =>
                      setRefundModal((p) => (p ? { ...p, amountCny: e.target.value } : null))
                    }
                    className="input-field font-mono-num h-9.5 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
                    退款原因
                  </label>
                  <FormInput
                    value={refundModal.reason}
                    onChange={(e) =>
                      setRefundModal((p) => (p ? { ...p, reason: e.target.value } : null))
                    }
                    className="input-field h-9.5 text-xs"
                  />
                </div>
                <div className="flex items-center justify-between rounded-xl border border-neutral-200/80 px-3.5 py-2.5 dark:border-white/10">
                  <div>
                    <div className="font-medium text-neutral-800 dark:text-neutral-100">
                      同步扣减用户账户余额
                    </div>
                    <div className="text-[11px] text-neutral-400">
                      退款成功时自动从用户账户扣回对应金额
                    </div>
                  </div>
                  <Switch
                    size="sm"
                    checked={refundModal.deductBalance}
                    onChange={(v) =>
                      setRefundModal((p) => (p ? { ...p, deductBalance: v } : null))
                    }
                  />
                </div>
                <div className="flex justify-end gap-2 pt-2">
                  <button
                    type="button"
                    onClick={() => setRefundModal(null)}
                    className="btn-secondary h-9 px-4 text-xs"
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setRefundModal((p) => (p ? { ...p, step: 2, warning: null } : null))
                    }
                    className="btn-primary h-9 px-4 text-xs"
                  >
                    下一步（二次确认）
                  </button>
                </div>
              </>
            ) : (
              <>
                <div className="rounded-xl border border-amber-500/30 bg-amber-500/8 p-3.5 text-amber-800 dark:text-amber-300">
                  即将向网关发起 <strong className="font-mono-num">¥{refundModal.amountCny}</strong>{' '}
                  原路退款{refundModal.deductBalance ? '并扣回用户对应余额' : '（不扣减余额）'}。
                  若网关失败，预扣余额将自动回滚。
                </div>

                {refundModal.warning && (
                  <div className="space-y-2.5 rounded-xl border border-rose-500/35 bg-rose-500/10 p-3.5 text-rose-700 dark:text-rose-300">
                    <div>{refundModal.warning}</div>
                    <div className="flex items-center justify-between pt-1">
                      <span className="font-medium">强制退款（清零可用余额并继续退回原路）</span>
                      <Switch
                        size="sm"
                        checked={refundModal.force}
                        onChange={(v) => setRefundModal((p) => (p ? { ...p, force: v } : null))}
                      />
                    </div>
                  </div>
                )}

                <div className="flex justify-end gap-2 pt-2">
                  <button
                    type="button"
                    disabled={refundModal.submitting}
                    onClick={() =>
                      setRefundModal((p) => (p ? { ...p, step: 1, warning: null } : null))
                    }
                    className="btn-secondary h-9 px-4 text-xs"
                  >
                    返回修改
                  </button>
                  <button
                    type="button"
                    disabled={refundModal.submitting || (Boolean(refundModal.warning) && !refundModal.force)}
                    onClick={() => void submitRefund()}
                    className="btn-primary h-9 bg-rose-600 px-4 text-xs text-white hover:bg-rose-500 disabled:opacity-50"
                  >
                    {refundModal.submitting ? '正在向网关退款...' : '确认执行退款'}
                  </button>
                </div>
              </>
            )}
          </div>
        )}
      </Dialog>
    </div>
  );
}

function StatusCard({
  icon,
  title,
  status,
  ok,
  desc,
}: {
  icon: React.ReactNode;
  title: string;
  status: string;
  ok: boolean;
  desc: string;
}) {
  return (
    <div className="surface-card rounded-2xl p-5">
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2 text-sm font-semibold text-neutral-900 dark:text-neutral-50">
          <span className="shrink-0">{icon}</span>
          <span className="truncate">{title}</span>
        </div>
        <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-xs font-medium text-neutral-700 dark:text-neutral-200">
          <span className={ok ? 'status-dot-green' : 'status-dot-amber'} />
          {status}
        </span>
      </div>
      <p className="mt-2.5 text-xs text-neutral-500 dark:text-neutral-400">{desc}</p>
    </div>
  );
}
