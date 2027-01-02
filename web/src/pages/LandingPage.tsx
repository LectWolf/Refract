import { ArrowRight, Check, Copy, Gauge, Image, KeyRound, Megaphone, MessageCircle, Monitor, Wallet } from 'lucide-react';
import { lazy, Suspense, useEffect, useState } from 'react';
import { PublicNavbar } from '../components/PublicNavbar';
import { StarterBenefits } from '../components/StarterBenefits';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { copyTextToClipboard } from '../lib/clipboard';
import { formatCnyShort, formatCnySmartNumber } from '../lib/format';
import { catalogGroupUrl, publicHttpUrl, publicImagePrice } from '../lib/publicSite';
import type { AuthUser, PublicCatalog } from '../lib/types';

const ConnectionDocs = lazy(() => import('./ConnectionDocs').then((module) => ({ default: module.ConnectionDocs })));
const ModelMarketplaceView = lazy(() => import('../components/ModelMarketplaceView').then((module) => ({ default: module.ModelMarketplaceView })));

const paymentNames: Record<string, string> = {
  alipay: '支付宝', wechat_listener: '微信', wechat: '微信',
  epay: '易支付', stripe: 'Stripe', airwallex: 'Airwallex',
};

interface LandingPageProps {
  path: string;
  navigate: (to: string, replace?: boolean) => void;
  dark: boolean;
  onToggleDark: () => void;
  currentUser: AuthUser | null;
  hasAdminAccess: boolean;
  catalog: PublicCatalog | null;
  onOpenAnnouncements: () => void;
}

export function LandingPage({ path, navigate, dark, onToggleDark, currentUser, hasAdminAccess, catalog, onOpenAnnouncements }: LandingPageProps) {
  const [copied, setCopied] = useState(false);
  const site = catalog?.site;
  const siteName = site?.site_name?.trim() || 'Refract';
  const statusPage = publicHttpUrl(site?.status_page_url);
  const qqGroup = publicHttpUrl(site?.qq_group_join_url);
  const contact = site?.contact_text?.trim();
  const apiUrl = new URL(publicHttpUrl(site?.primary_api_url) ?? window.location.origin);
  const apiPath = apiUrl.pathname.replace(/\/+$/, '').replace(/\/v1$/, '').replace(/'/g, '%27');
  const origin = `${apiUrl.origin}${apiPath}`;
  const apiBase = `${origin}/v1`;
  const imagePrice = publicImagePrice(catalog);
  const payments = site?.payment_enabled
    ? [...new Set(site.enabled_provider_types?.flatMap((type) => paymentNames[type] ?? []) ?? [])]
    : [];
  const minDeposit = site?.alipay_min_amount_cny;
  const showHero = path !== '/models' && path !== '/docs';
  const signedIn = Boolean(currentUser || hasAdminAccess);

  useEffect(() => {
    if (!copied) return;
    const timeout = window.setTimeout(() => setCopied(false), 1600);
    return () => window.clearTimeout(timeout);
  }, [copied]);

  const linkClass = 'inline-flex items-center gap-1.5 rounded-md text-sm font-medium text-neutral-600 hover:text-emerald-700 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-emerald-500 dark:text-neutral-300 dark:hover:text-emerald-300';
  const publicLinks = (
    <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
      {statusPage && <a className={linkClass} href={statusPage} target="_blank" rel="noopener noreferrer"><Gauge className="size-4" />节点测速</a>}
      <button className={linkClass} type="button" onClick={onOpenAnnouncements}><Megaphone className="size-4" />站点公告</button>
      {qqGroup && <a className={linkClass} href={qqGroup} target="_blank" rel="noopener noreferrer"><MessageCircle className="size-4" />加入 QQ 群</a>}
      {!qqGroup && contact && <span className="flex items-center gap-1.5 text-sm text-neutral-500 dark:text-neutral-400"><MessageCircle className="size-4" />{contact}</span>}
    </div>
  );

  return (
    <div className="min-h-screen bg-[#F5F6F7] text-[#111113] dark:bg-[#09090B] dark:text-[#FAFAFA]">
      <PublicNavbar path={path} navigate={navigate} dark={dark} onToggleDark={onToggleDark}
        currentUser={currentUser} hasAdminAccess={hasAdminAccess} site={site} />

      {showHero && (
        <section className="prism-bg-subtle prism-grid-pattern border-b border-neutral-200/80 dark:border-white/8">
          <div className="mx-auto grid max-w-[1440px] items-center gap-9 px-4 py-10 sm:px-8 sm:py-14 lg:grid-cols-2 lg:gap-16 lg:px-12 lg:py-16">
            <div className="space-y-5">
              <h1 className="text-[2.55rem] leading-[1.12] font-bold tracking-tight text-neutral-950 sm:text-6xl dark:text-white">
                一个账号，<br />
                <span className="prism-text">畅用多种 AI 模型</span>
              </h1>
              <p className="max-w-lg text-sm leading-relaxed text-neutral-600 sm:text-base dark:text-neutral-300">
                国内可直连，聊天、写代码和生图都能按量使用。手机可接入 Chatbox、RikkaHub，电脑可配置 Codex、Claude Code 等工具。
              </p>
              {!signedIn && <StarterBenefits catalog={catalog} />}
              <div className="flex flex-wrap items-center gap-3">
                {signedIn || site?.registration_enabled !== false ? (
                  <button type="button" className="btn-primary h-10 px-4 text-sm"
                    onClick={() => navigate(hasAdminAccess ? '/console' : currentUser ? '/portal/keys' : '/register')}>
                    {signedIn ? '打开控制台' : '注册体验'}<ArrowRight className="size-4" />
                  </button>
                ) : null}
                <button type="button" className="btn-secondary h-10 px-4 text-sm" onClick={() => navigate('/models')}>浏览模型与价格</button>
              </div>
              {publicLinks}
            </div>

            <div className="surface-card rounded-2xl p-5 sm:p-7">
              <h2 className="text-lg font-semibold tracking-tight">接入与费用</h2>
              <dl className="mt-3 divide-y divide-neutral-200/75 dark:divide-white/8">
                <div className="flex items-start gap-3 py-3.5">
                  <Monitor aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <div className="min-w-0 flex-1">
                    <dt className="text-sm font-semibold">手机与电脑都能用</dt>
                    <dd className="mt-1 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">接入指南提供应用下载、配置示例及支持的一键导入方式。</dd>
                  </div>
                  <a href="/docs?page=agent-setup" className="shrink-0 text-xs font-medium text-emerald-700 hover:underline dark:text-emerald-300">接入指南 <ArrowRight className="inline size-3" /></a>
                </div>
                <div className="flex items-start gap-3 py-3.5">
                  <Image aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <div className="min-w-0 flex-1">
                    <dt className="text-sm font-semibold">GPT Image 生图</dt>
                    <dd className="mt-1 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">按张计费，可在模型广场查看分组价格。</dd>
                  </div>
                  {imagePrice && <a href={catalogGroupUrl(imagePrice.slug)} className="shrink-0 text-xs font-semibold text-emerald-700 hover:underline dark:text-emerald-300">
                    <span className="font-mono-num">{formatCnyShort(imagePrice.nano)}</span> / 张起
                  </a>}
                </div>
                <div className="flex items-start gap-3 py-3.5">
                  <Wallet aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <div className="min-w-0 flex-1">
                    <dt className="text-sm font-semibold">人民币按量计费</dt>
                    <dd className="mt-1 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
                      {payments.length > 0 ? `支持${payments.join('、')}充值，到账后按实际用量扣费。` : '费用按模型及实际用量计算。'}
                    </dd>
                  </div>
                  {payments.length > 0 && minDeposit != null && minDeposit > 0 &&
                    <span className="shrink-0 text-xs font-medium">单笔 <span className="font-mono-num">¥{formatCnySmartNumber(minDeposit)}</span> 起</span>}
                </div>
              </dl>
              <div className="mt-2 flex items-center justify-between gap-2 rounded-xl border border-neutral-200/85 bg-neutral-50 px-3 py-2.5 dark:border-white/8 dark:bg-black/20">
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5 text-[11px] text-neutral-500 dark:text-neutral-400"><KeyRound className="size-3" />API 地址</div>
                  <div className="font-mono-num mt-0.5 text-xs font-medium break-all sm:text-sm">{apiBase}</div>
                </div>
                <button type="button" className="btn-secondary h-8 shrink-0 px-2.5 text-xs"
                  onClick={async () => { if (await copyTextToClipboard(apiBase)) setCopied(true); }}>
                  {copied ? <Check className="size-3.5 text-emerald-500" /> : <Copy className="size-3.5" />}
                  {copied ? '已复制' : '复制'}
                </button>
              </div>
            </div>
          </div>
        </section>
      )}

      {path !== '/docs' ? (
        <main className="mx-auto max-w-[1440px] px-4 py-8 sm:px-8 sm:py-10 lg:px-12">
          <Suspense fallback={<LoadingSkeleton layout="cards" label="正在加载模型广场" />}>
            <ModelMarketplaceView key={currentUser?.id ?? (hasAdminAccess ? 'admin' : 'public')}
              accountId={currentUser?.id ?? (hasAdminAccess ? 'admin' : undefined)} />
          </Suspense>
        </main>
      ) : (
        <Suspense fallback={<div className="mx-auto max-w-[1320px] p-5"><LoadingSkeleton label="正在加载接入文档" /></div>}>
          <ConnectionDocs key={currentUser?.id ?? 'guest'} origin={origin} siteName={siteName} signedIn={Boolean(currentUser)} catalog={catalog} navigate={navigate} />
        </Suspense>
      )}

      <footer className="border-t border-neutral-200/80 dark:border-white/8">
        <div className="mx-auto flex max-w-[1440px] flex-wrap items-center justify-between gap-4 px-4 py-6 sm:px-8 lg:px-12">
          <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
            <span className="text-sm font-semibold">{siteName}</span>
            {site?.site_subtitle && <span className="text-xs text-neutral-500 dark:text-neutral-400">{site.site_subtitle}</span>}
          </div>
          {publicLinks}
        </div>
      </footer>
    </div>
  );
}
