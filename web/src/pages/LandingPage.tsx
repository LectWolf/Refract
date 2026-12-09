import { motion } from 'framer-motion';
import { lazy, Suspense, useEffect, useState } from 'react';
import {
  ArrowRight,
  Check,
  Copy,
  Cpu,
  Play,
  ShieldCheck,
  Sparkles,
  Terminal,
  Zap,
} from 'lucide-react';
import { PublicNavbar } from '../components/PublicNavbar';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { getPublicCatalog, getUserApiKey, getV1Models } from '../lib/api';
import type { AuthUser, PublicCatalog } from '../lib/types';

const ModelMarketplaceView = lazy(() => import('../components/ModelMarketplaceView').then((module) => ({ default: module.ModelMarketplaceView })));

interface LandingPageProps {
  path: string;
  navigate: (to: string, replace?: boolean) => void;
  dark: boolean;
  onToggleDark: () => void;
  currentUser: AuthUser | null;
  hasAdminAccess: boolean;
}

type SdkTab = 'claude_code' | 'codex' | 'openai_py' | 'anthropic_sdk' | 'curl';

export function LandingPage({
  path,
  navigate,
  dark,
  onToggleDark,
  currentUser,
  hasAdminAccess,
}: LandingPageProps) {
  const [catalog, setCatalog] = useState<PublicCatalog | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [sdkTab, setSdkTab] = useState<SdkTab>('claude_code');
  const [probeState, setProbeState] = useState<{
    loading: boolean;
    result: string | null;
    error: string | null;
  }>({ loading: false, result: null, error: null });

  const customPrimary = catalog?.site?.primary_api_url?.trim();
  const origin =
    (customPrimary && customPrimary.replace(/\/+$/, '')) ||
    (typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:5173');
  const apiBaseV1 = `${origin}/v1`;
  const siteBrandName = catalog?.site?.site_name?.trim() || 'Refract';
  const siteContactText = catalog?.site?.contact_text?.trim() || '';

  useEffect(() => {
    getPublicCatalog()
      .then(setCatalog)
      .catch(() => setCatalog(null));
  }, []);

  const copyText = (id: string, text: string) => {
    navigator.clipboard.writeText(text);
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1600);
  };

  const sdkSnippets: Record<SdkTab, { label: string; badge: string; code: string }> = {
    claude_code: {
      label: 'Claude Code',
      badge: 'Anthropic Messages',
      code: `# 与前端控制台共享同一端口直接接入 Messages 协议
export ANTHROPIC_BASE_URL="${origin}"
export ANTHROPIC_AUTH_TOKEN="sk-your-api-key"
claude`,
    },
    codex: {
      label: 'Codex CLI',
      badge: 'OpenAI Responses',
      code: `# Codex CLI 使用 /v1/responses 与 /v1/models
export OPENAI_BASE_URL="${apiBaseV1}"
export OPENAI_API_KEY="sk-your-api-key"
codex`,
    },
    openai_py: {
      label: 'OpenAI SDK',
      badge: 'Chat / Images / Models',
      code: `from openai import OpenAI

client = OpenAI(
    base_url="${apiBaseV1}",
    api_key="sk-your-api-key",
)

print([m.id for m in client.models.list().data])
resp = client.chat.completions.create(
    model="gpt-6-luna",
    messages=[{"role": "user", "content": "Hello Refract"}],
)`,
    },
    anthropic_sdk: {
      label: 'Anthropic SDK',
      badge: '自动直通 / 转译',
      code: `import anthropic

client = anthropic.Anthropic(
    base_url="${origin}",
    api_key="sk-your-api-key",
)

msg = client.messages.create(
    model="claude-opus-4-6",
    max_tokens=512,
    messages=[{"role": "user", "content": "你好"}],
)`,
    },
    curl: {
      label: 'cURL 验证',
      badge: '单端口探测',
      code: `# 1. 拉取当前已启用定价的模型列表
curl ${apiBaseV1}/models \\
  -H "Authorization: Bearer sk-your-api-key"

# 2. 对话补全请求
curl ${apiBaseV1}/chat/completions \\
  -H "Authorization: Bearer sk-your-api-key" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"gpt-6-luna","messages":[{"role":"user","content":"Hi"}]}'`,
    },
  };

  const testLiveModels = async () => {
    setProbeState({ loading: true, result: null, error: null });
    try {
      const res = await getV1Models(getUserApiKey());
      setProbeState({
        loading: false,
        result: JSON.stringify(res, null, 2),
        error: null,
      });
    } catch (e) {
      setProbeState({
        loading: false,
        result: null,
        error: e instanceof Error ? e.message : String(e),
      });
    }
  };

  const isModelsRoute = path === '/models';
  const isDocsRoute = path === '/docs';
  const showHero = !isModelsRoute && !isDocsRoute;

  return (
    <div className="min-h-screen bg-[#F5F6F7] text-[#111113] dark:bg-[#09090B] dark:text-[#FAFAFA]">
      <PublicNavbar
        path={path}
        navigate={navigate}
        dark={dark}
        onToggleDark={onToggleDark}
        currentUser={currentUser}
        hasAdminAccess={hasAdminAccess}
        site={catalog?.site}
      />

      {showHero && (
        <section className="prism-bg-subtle prism-grid-pattern relative overflow-hidden border-b border-neutral-200/80 dark:border-white/8">
          <div className="mx-auto grid max-w-[1680px] grid-cols-1 items-center gap-12 px-4 py-16 sm:px-6 lg:grid-cols-12 lg:px-8 lg:py-22">
            {/* Left Value Prop */}
            <motion.div
              initial={{ opacity: 0, y: 12 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.35, ease: [0.16, 1, 0.3, 1] }}
              className="space-y-6 lg:col-span-6"
            >
              <div className="inline-flex items-center gap-2 rounded-full border border-neutral-200/90 bg-white/95 px-3 py-1 text-xs font-medium text-neutral-700 shadow-2xs dark:border-white/10 dark:bg-[#141417] dark:text-neutral-300">
                <span className="status-dot-green" />
                <span>单端口统一承载</span>
                <span className="text-neutral-300 dark:text-neutral-600">|</span>
                <span className="font-mono-num text-emerald-600 dark:text-emerald-400">
                  {apiBaseV1}
                </span>
              </div>

              <h1 className="text-4xl font-bold tracking-tight text-neutral-900 sm:text-5xl dark:text-white">
                一处接入，
                <span className="prism-text">全协议无损折射</span>
              </h1>

              <p className="max-w-xl text-base leading-relaxed text-neutral-600 dark:text-neutral-300">
                面向 AI 工具链与商业中转场景的统一 API 网关。原生支持 OpenAI Chat、Responses、Anthropic
                Messages、Gemini 与 GPT Image 互转，内置多主多备自动回切、分账户代理及 5 维缓存精确人民币计费。
              </p>

              <div className="space-y-3 pt-1">
                <div className="flex max-w-md items-center justify-between gap-3 rounded-xl border border-neutral-200/90 bg-white px-4 py-2.5 shadow-2xs dark:border-white/10 dark:bg-[#141417]">
                  <div className="min-w-0">
                    <div className="text-[10px] font-medium uppercase tracking-wider text-neutral-400">
                      API Base URL（与控制台同端口）
                    </div>
                    <div className="font-mono-num truncate text-sm font-semibold text-neutral-900 dark:text-neutral-100">
                      {apiBaseV1}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => copyText('hero-url', apiBaseV1)}
                    className="pill-btn h-8 shrink-0 px-3 text-xs font-medium"
                  >
                    {copiedId === 'hero-url' ? (
                      <>
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                        <span>已复制</span>
                      </>
                    ) : (
                      <>
                        <Copy className="h-3.5 w-3.5" />
                        <span>复制</span>
                      </>
                    )}
                  </button>
                </div>

                <div className="flex flex-wrap items-center gap-3">
                  <button
                    type="button"
                    onClick={() =>
                      navigate(currentUser || hasAdminAccess ? '/console' : '/register')
                    }
                    className="btn-primary h-10 shrink-0 px-5 text-sm"
                  >
                    <span>{currentUser || hasAdminAccess ? '打开控制台' : '创建密钥并接入'}</span>
                    <ArrowRight className="h-4 w-4" />
                  </button>
                  <button
                    type="button"
                    onClick={() => navigate('/models')}
                    className="btn-secondary h-10 shrink-0 px-4 text-sm"
                  >
                    浏览模型定价
                  </button>
                </div>
              </div>
            </motion.div>

            {/* Right Refraction Topology Card */}
            <motion.div
              initial={{ opacity: 0, y: 14 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.4, delay: 0.08, ease: [0.16, 1, 0.3, 1] }}
              className="lg:col-span-6"
            >
              <div className="surface-card rounded-2xl p-5 sm:p-6">
                <div className="mb-4 flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <Sparkles className="h-4 w-4 text-emerald-500" />
                    <span className="text-xs font-semibold tracking-wide text-neutral-800 dark:text-neutral-100">
                      双引擎折射调度拓扑
                    </span>
                  </div>
                  <span className="rounded-full bg-emerald-500/12 px-2.5 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                    FastPath + Canonical IR
                  </span>
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <div className="space-y-2">
                    <div className="text-[11px] font-medium text-neutral-400">入口协议</div>
                    {[
                      { label: 'OpenAI Chat', ep: '/v1/chat/completions' },
                      { label: 'Responses', ep: '/v1/responses' },
                      { label: 'Messages', ep: '/v1/messages' },
                      { label: 'Gemini / Image', ep: '/v1beta · /v1/images' },
                    ].map((p) => (
                      <div
                        key={p.label}
                        className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] px-3 py-2 dark:border-white/8 dark:bg-[#16161A]"
                      >
                        <div className="text-xs font-medium text-neutral-800 dark:text-neutral-100">
                          {p.label}
                        </div>
                        <div className="font-mono-num truncate text-[10px] text-neutral-400">
                          {p.ep}
                        </div>
                      </div>
                    ))}
                  </div>

                  <div className="flex flex-col justify-between rounded-xl border border-emerald-500/25 bg-emerald-500/6 p-3.5 dark:border-emerald-500/20 dark:bg-emerald-500/8">
                    <div>
                      <div className="text-[11px] font-medium text-emerald-600 dark:text-emerald-400">
                        Refract 网关核心
                      </div>
                      <div className="mt-1 text-sm font-semibold text-neutral-900 dark:text-white">
                        智能分流核
                      </div>
                    </div>
                    <div className="my-3 space-y-2 text-[11px]">
                      <div className="rounded-lg border border-neutral-200/60 bg-white/95 px-2.5 py-2 dark:border-white/8 dark:bg-[#141417]">
                        <div className="font-medium text-emerald-700 dark:text-emerald-300">
                          FastPath 零拷贝
                        </div>
                        <div className="text-neutral-500 dark:text-neutral-400">
                          同协议直通 + 旁路审计
                        </div>
                      </div>
                      <div className="rounded-lg border border-neutral-200/60 bg-white/95 px-2.5 py-2 dark:border-white/8 dark:bg-[#141417]">
                        <div className="font-medium text-indigo-600 dark:text-indigo-300">
                          IR 跨协议转译
                        </div>
                        <div className="text-neutral-500 dark:text-neutral-400">
                          Thinking / 工具流状态机
                        </div>
                      </div>
                    </div>
                    <div className="font-mono-num text-[10px] text-neutral-500 dark:text-neutral-400">
                      403 未定价拦截 · 精确纳元计费
                    </div>
                  </div>

                  <div className="space-y-2">
                    <div className="text-[11px] font-medium text-neutral-400">上游账户池</div>
                    <div className="rounded-xl border border-emerald-500/30 bg-emerald-500/8 p-2.5">
                      <div className="flex items-center justify-between text-xs font-medium text-emerald-800 dark:text-emerald-200">
                        <span>Primary Pool</span>
                        <span className="status-dot-green" />
                      </div>
                      <div className="mt-0.5 text-[10px] text-emerald-700/80 dark:text-emerald-300/80">
                        按优先级权重优先调度
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-2.5 dark:border-white/8 dark:bg-[#16161A]">
                      <div className="text-xs font-medium text-neutral-800 dark:text-neutral-100">
                        Backup 容灾池
                      </div>
                      <div className="mt-0.5 text-[10px] text-neutral-500 dark:text-neutral-400">
                        503/限流首字节前自动切换
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-2.5 dark:border-white/8 dark:bg-[#16161A]">
                      <div className="text-xs font-medium text-neutral-800 dark:text-neutral-100">
                        5m → 10m 探测回切
                      </div>
                      <div className="mt-0.5 text-[10px] text-neutral-500 dark:text-neutral-400">
                        主号恢复自动切回 + Clash 出站
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </motion.div>
          </div>

          <div className="mx-auto max-w-7xl px-4 pb-12 sm:px-6 lg:px-8">
            <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
              {[
                {
                  icon: Zap,
                  title: '同协议零拷贝，跨协议无损转译',
                  desc: '账号开启对应协议直通开关即自动走 FastPath；未开启时由 IR 自动转译，完整保留思考签名与工具调用。',
                },
                {
                  icon: ShieldCheck,
                  title: '多主多备自动容灾回切',
                  desc: '首字节前失败无感切换备用号，失败主号按 5m → 10m 阶梯探活，恢复后立即自动切回主力号。',
                },
                {
                  icon: Cpu,
                  title: '人民币 5 维缓存与按次计费',
                  desc: '统一人民币计价，精准区分输入、缓存命中、5m/1h 写入、输出、思考链与图片分辨率档位。',
                },
              ].map((item, idx) => {
                const Icon = item.icon;
                return (
                  <motion.div
                    key={item.title}
                    initial={{ opacity: 0, y: 10 }}
                    animate={{ opacity: 1, y: 0 }}
                    transition={{ duration: 0.3, delay: 0.1 + idx * 0.05 }}
                    className="surface-card rounded-2xl p-5"
                  >
                    <div className="mb-3 inline-flex h-9 w-9 items-center justify-center rounded-xl bg-neutral-100 text-neutral-700 dark:bg-white/8 dark:text-emerald-400">
                      <Icon className="h-4.5 w-4.5" />
                    </div>
                    <h3 className="text-sm font-semibold text-neutral-900 dark:text-white">
                      {item.title}
                    </h3>
                    <p className="mt-1.5 text-xs leading-relaxed text-neutral-500 dark:text-neutral-400">
                      {item.desc}
                    </p>
                  </motion.div>
                );
              })}
            </div>
          </div>
        </section>
      )}

      {/* Model Marketplace */}
      {!isDocsRoute && (
        <section className="mx-auto max-w-[1680px] px-4 py-12 sm:px-6 lg:px-8">
          <Suspense fallback={<LoadingSkeleton layout="cards" label="正在加载模型广场" />}>
            <ModelMarketplaceView />
          </Suspense>
        </section>
      )}

      {/* Quick Start Docs */}
      {!isModelsRoute && (
        <section className="mx-auto max-w-[1680px] px-4 pt-4 pb-16 sm:px-6 lg:px-8">
          <div className="surface-card overflow-hidden rounded-2xl">
            <div className="border-b border-neutral-200/80 px-6 py-5 dark:border-white/8">
              <div className="flex flex-col justify-between gap-4 sm:flex-row sm:items-center">
                <div>
                  <div className="flex items-center gap-2 text-xs font-medium text-emerald-600 dark:text-emerald-400">
                    <Terminal className="h-3.5 w-3.5" />
                    <span>单端口统一接入</span>
                  </div>
                  <h2 className="mt-1 text-xl font-bold text-neutral-900 dark:text-white">
                    客户端与 SDK 快速接入指南
                  </h2>
                  <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    控制台与 API 网关共享同一端口（{origin}），支持 /v1/models、/v1/chat/completions、/v1/responses、/v1/messages 与 /v1/images/generations。
                  </p>
                </div>

                <button
                  type="button"
                  onClick={testLiveModels}
                  disabled={probeState.loading}
                  className="btn-secondary h-9 shrink-0 px-3.5 text-xs"
                >
                  <Play className="h-3.5 w-3.5 text-emerald-500" />
                  <span>{probeState.loading ? '探测中...' : '实时测试 GET /v1/models'}</span>
                </button>
              </div>

              <div className="mt-4 overflow-x-auto">
                <SegmentedControl
                  layoutId="landing-sdk-seg"
                  size="sm"
                  value={sdkTab}
                  onChange={(v) => setSdkTab(v as SdkTab)}
                  options={(Object.keys(sdkSnippets) as SdkTab[]).map((tab) => ({
                    value: tab,
                    label: sdkSnippets[tab].label,
                  }))}
                />
              </div>
            </div>

            <div className="grid grid-cols-1 lg:grid-cols-12">
              <div className="bg-[#0B0B0D] p-5 text-neutral-100 lg:col-span-7">
                <div className="mb-3 flex items-center justify-between">
                  <span className="rounded-md border border-white/10 bg-white/6 px-2.5 py-0.5 text-[11px] font-medium text-emerald-300">
                    {sdkSnippets[sdkTab].badge}
                  </span>
                  <button
                    type="button"
                    onClick={() => copyText('sdk-code', sdkSnippets[sdkTab].code)}
                    className="inline-flex items-center gap-1 rounded-lg border border-white/10 bg-white/6 px-2.5 py-1 text-xs text-neutral-200 transition hover:bg-white/12"
                  >
                    {copiedId === 'sdk-code' ? (
                      <>
                        <Check className="h-3.5 w-3.5 text-emerald-400" />
                        <span>已复制</span>
                      </>
                    ) : (
                      <>
                        <Copy className="h-3.5 w-3.5" />
                        <span>复制代码</span>
                      </>
                    )}
                  </button>
                </div>
                <pre className="font-mono-num overflow-x-auto text-xs leading-relaxed text-neutral-200">
                  {sdkSnippets[sdkTab].code}
                </pre>
              </div>

              <div className="border-t border-neutral-200/80 p-5 lg:col-span-5 lg:border-t-0 lg:border-l dark:border-white/8">
                <div className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                  单端口标准端点映射
                </div>
                <div className="mt-3 space-y-2">
                  {(catalog?.protocols ?? [
                    { id: 'models_list', name: 'Models List', endpoint: '/v1/models' },
                    { id: 'open_ai_chat', name: 'OpenAI Chat', endpoint: '/v1/chat/completions' },
                    { id: 'open_ai_responses', name: 'OpenAI Responses', endpoint: '/v1/responses' },
                    { id: 'anthropic_messages', name: 'Anthropic Messages', endpoint: '/v1/messages' },
                    { id: 'gemini_gen_ai', name: 'Gemini GenAI', endpoint: '/v1beta/models/{model}:generateContent' },
                    { id: 'open_ai_image', name: 'OpenAI Image', endpoint: '/v1/images/generations' },
                  ]).map((p) => (
                    <div
                      key={p.id}
                      className="flex items-center justify-between gap-2 rounded-xl bg-[#F8F9FA] px-3 py-2 text-xs dark:bg-[#141417]"
                    >
                      <span className="font-medium text-neutral-700 dark:text-neutral-200">
                        {p.name}
                      </span>
                      <code className="font-mono-num truncate text-[11px] text-emerald-600 dark:text-emerald-400">
                        {p.endpoint}
                      </code>
                    </div>
                  ))}
                </div>

                {(probeState.result || probeState.error) && (
                  <div className="mt-4 rounded-xl border border-neutral-200/80 bg-[#F8F9FA] p-3 dark:border-white/8 dark:bg-[#141417]">
                    <div className="mb-1 text-[11px] font-medium text-neutral-500">
                      GET /v1/models 实时响应
                    </div>
                    {probeState.error ? (
                      <div className="text-xs text-rose-600 dark:text-rose-400">
                        {probeState.error}
                      </div>
                    ) : (
                      <pre className="font-mono-num max-h-40 overflow-auto text-[11px] text-emerald-700 dark:text-emerald-300">
                        {probeState.result}
                      </pre>
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>
        </section>
      )}

      <footer className="border-t border-neutral-200/80 py-6 text-center text-xs text-neutral-400 dark:border-white/8">
        <span>
          {siteBrandName} 全协议 AI API 商业中转网关 · 单端口模式运行于{' '}
          <span className="font-mono-num">{origin}</span>
        </span>
        {siteContactText && (
          <span className="ml-3 text-neutral-500 dark:text-neutral-300">
            · 联系支持：{siteContactText}
          </span>
        )}
      </footer>
    </div>
  );
}
