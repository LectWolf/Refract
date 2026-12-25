import { ArrowDown, ArrowRight, Check, ChevronDown, Clipboard, Download, ExternalLink, KeyRound, Monitor, Smartphone, Terminal, Zap } from 'lucide-react';
import { useState, type MouseEvent, type ReactNode } from 'react';
import { ccSwitchImportUrl, importTargets, magpieImportUrl } from '../lib/clientConfig';
import { preferredCodexModel, useCodexModels } from '../lib/useCodexModels';
import { CodexModelSelect } from './CodexModelSelect';
import { copyTextToClipboard } from '../lib/clipboard';
import { AgentConnectAction } from './AgentConnectAction';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';
import { SegmentedControl } from './ui/SegmentedControl';

const downloads = {
  ccSwitch: 'https://ccswitch.io/zh/',
  magpie: 'https://usemagpie.ai/#get',
  chatbox: 'https://chatboxai.app/zh',
  rikka: 'https://rikka-ai.com/download',
};

const desktopSteps = [
  { title: '安装客户端', detail: '下载 CC Switch 或 Magpie，然后打开应用。已有客户端的用户可以继续下一步。', action: '查看下载', target: '#agent-downloads' },
  { title: '准备 API 密钥', detail: '选择一把已有密钥或创建新的密钥，再将完整密钥填入下方。', action: '填写 API 密钥', target: '#api-key' },
  { title: '导入服务配置', detail: '选择目标工具，导入 Refract 的接口地址和密钥，并在客户端确认。', action: '选择导入目标', target: '#agent-import' },
  { title: '发送第一条消息', detail: '启用 Refract 提供方，选择可用模型，发送一条短消息。收到回复后可在控制台查看用量。', action: '查看使用记录', target: '/portal/usage' },
];

const mobileSteps = [
  { title: '安装聊天 App', detail: '在手机上安装支持自定义 API 的聊天应用。', action: '查看下载', target: '#agent-downloads' },
  desktopSteps[1],
  { title: '添加自定义服务', detail: '选择 OpenAI 兼容协议，填入 Refract 地址和密钥，再添加模型。', action: '查看配置项', target: '#agent-import' },
  desktopSteps[3],
];

function DownloadLink({ href, children }: { href: string; children: ReactNode }) {
  return <a href={href} target="_blank" rel="noopener noreferrer" className="btn-secondary h-9 gap-2 px-3 text-xs">
    <Download className="h-3.5 w-3.5" />{children}<ExternalLink className="h-3 w-3" />
  </a>;
}

interface Props {
  origin: string;
  siteName: string;
  secret: string;
  signedIn: boolean;
  isMobile: boolean;
  onModeChange: (value: boolean) => void;
  openKeys: () => void;
  navigate: (path: string) => void;
  openChapter: (event: MouseEvent<HTMLAnchorElement>, next: 'agent-codex' | 'claude-code' | 'gemini-cli' | 'opencode' | 'troubleshooting') => void;
  keySetup: ReactNode;
}

export function AgentSetupGuide({ origin, siteName, secret, signedIn, isMobile, onModeChange, openKeys, navigate, openChapter, keySetup }: Props) {
  const [step, setStep] = useState(0);
  const [target, setTarget] = useState('codex');
  const [model, setModel] = useState('');
  const [selectedCodex, setSelectedCodex] = useState('');
  const [copyStatus, setCopyStatus] = useState('');
  const steps = isMobile ? mobileSteps : desktopSteps;
  const selectedStep = steps[step];
  const app = importTargets.find(({ id }) => id === target)?.id ?? 'codex';
  const codex = useCodexModels(!isMobile && app === 'codex' ? secret : '');
  const codexModel = codex.models.includes(selectedCodex) ? selectedCodex : preferredCodexModel(codex.models);
  const canImportCcSwitch = Boolean(secret && (app !== 'codex' || codexModel));

  async function copy(value: string, label: string) {
    setCopyStatus(await copyTextToClipboard(value) ? `已复制${label}` : `复制${label}失败`);
  }

  function importUrl(tool: 'ccSwitch' | 'magpie') {
    const modelId = app === 'codex' ? codexModel : model.trim() || undefined;
    return tool === 'ccSwitch'
      ? ccSwitchImportUrl(app, origin, siteName, secret, { model: modelId })
      : magpieImportUrl(origin, siteName, secret, modelId);
  }

  function importConfig(tool: 'ccSwitch' | 'magpie') {
    if (!secret || (tool === 'ccSwitch' && !canImportCcSwitch)) return;
    window.location.href = importUrl(tool);
  }

  return (
    <div className="min-w-0 space-y-7 sm:space-y-8">
      <header id="agent-downloads" className="scroll-mt-36">
        <SegmentedControl className="max-w-full flex-wrap" size="sm" value={isMobile ? 'mobile' : 'desktop'} onChange={(value) => {
          onModeChange(value === 'mobile');
          setStep(0);
          setCopyStatus('');
        }} options={[
          { value: 'desktop', label: '电脑端 · 编程 Agent', icon: <Monitor className="h-3.5 w-3.5" /> },
          { value: 'mobile', label: '手机端 · 聊天 App', icon: <Smartphone className="h-3.5 w-3.5" /> },
        ]} />
        <h1 className="mt-4 text-3xl font-bold tracking-tight sm:text-4xl">{isMobile ? '手机聊天 App 接入' : 'Agent 配置指南'}</h1>
        <p className="mt-2 text-sm leading-relaxed text-neutral-600 dark:text-neutral-400 sm:text-base">
          {isMobile ? `在手机 App 中添加 ${siteName}，用站内密钥选择模型开始聊天。` : `用 CC Switch 或 Magpie 将 ${siteName} 接入编程工具。也可以复制配置手动接入。`}
        </p>
        <div className="mt-5 flex flex-wrap gap-2.5">
          <button type="button" onClick={openKeys} className="btn-primary h-9 px-3 text-xs"><KeyRound className="h-3.5 w-3.5" />前往 API 密钥</button>
          {isMobile ? <><DownloadLink href={downloads.chatbox}>下载 Chatbox</DownloadLink><DownloadLink href={downloads.rikka}>下载 RikkaHub（Android）</DownloadLink></>
            : <><DownloadLink href={downloads.ccSwitch}>下载 CC Switch</DownloadLink><DownloadLink href={downloads.magpie}>下载 Magpie</DownloadLink></>}
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-2 text-xs text-neutral-600 dark:text-neutral-400">
          <button type="button" onClick={() => navigate('/models')} className="hover:text-emerald-600 dark:hover:text-emerald-400">模型广场</button>
          <button type="button" onClick={() => navigate(signedIn ? '/portal/usage' : '/login')} className="hover:text-emerald-600 dark:hover:text-emerald-400">使用记录</button>
          <button type="button" onClick={() => void copy(`${origin}/v1`, 'API 地址')} className="flex min-w-0 flex-wrap items-center gap-1.5 hover:text-emerald-600 dark:hover:text-emerald-400"><Clipboard className="h-3.5 w-3.5" />复制 API 地址<code className="wrap-anywhere rounded bg-neutral-100 px-1.5 dark:bg-white/8">{origin}/v1</code></button>
        </div>
      </header>

      <AgentConnectAction siteName={siteName} />

      <section id="setup-steps" className="scroll-mt-36 space-y-3">
        <h2 className="text-xl font-bold tracking-tight sm:text-2xl">4 步完成配置</h2>
        <div aria-label="配置步骤" className="grid grid-cols-2 gap-2 lg:grid-cols-4">
          {steps.map(({ title }, index) => <button key={title} type="button" aria-pressed={step === index} onClick={() => setStep(index)}
            className="flex min-w-0 items-center gap-2 rounded-xl border border-neutral-200 px-2.5 py-2.5 text-left text-xs font-semibold hover:border-emerald-500/50 aria-pressed:border-emerald-500/55 aria-pressed:bg-emerald-500/8 dark:border-white/12 dark:aria-pressed:border-emerald-500/55">
            <span className="font-mono-num shrink-0 rounded-md bg-neutral-200/70 px-1.5 py-0.5 text-[11px] dark:bg-white/10">{index + 1}</span>{title}
          </button>)}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-neutral-100 p-3 text-sm dark:bg-white/[0.045]">
          <p className="max-w-xl text-neutral-700 dark:text-neutral-300">{selectedStep.detail}</p>
          {selectedStep.target.startsWith('#')
            ? <a href={selectedStep.target} className="btn-secondary h-8 px-2.5 text-xs">{selectedStep.action}<ArrowDown className="h-3.5 w-3.5" /></a>
            : <button type="button" onClick={() => navigate(signedIn ? selectedStep.target : '/login')} className="btn-secondary h-8 px-2.5 text-xs">{selectedStep.action}<ArrowRight className="h-3.5 w-3.5" /></button>}
        </div>
      </section>

      {keySetup}

      <section id="agent-import" className="surface-card scroll-mt-36 space-y-3 rounded-2xl p-4 sm:p-5">
        <h2 className="flex items-center gap-2 text-base font-semibold"><Zap className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />{isMobile ? '聊天 App 配置' : '导入到桌面客户端'}</h2>
        {isMobile ? <>
          <p className="text-sm text-neutral-600 dark:text-neutral-400">在 App 的服务商设置里添加自定义 OpenAI 兼容服务。保存后刷新模型列表，并选一个支持 Chat 的模型。</p>
          <dl className="space-y-2 text-sm">
            <div className="flex flex-wrap items-center gap-2"><dt className="w-24 text-neutral-500">API 地址</dt><dd className="wrap-anywhere min-w-0 font-mono text-xs">{origin}/v1</dd></div>
            <div className="flex flex-wrap items-center gap-2"><dt className="w-24 text-neutral-500">API 密钥</dt><dd>{secret ? <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={() => void copy(secret, '密钥')}>复制密钥</button> : '填入上方的站内密钥'}</dd></div>
          </dl>
        </> : <>
          <p className="text-sm text-neutral-600 dark:text-neutral-400">CC Switch 按工具导入。Magpie 可一次导入本站的 Chat、Responses、Messages 和 Gemini 地址。</p>
          <div className="flex flex-wrap items-center gap-2">
            <div className="w-36">
              <Select ariaLabel="CC Switch 导入目标" options={importTargets.map(({ id, label }) => ({ value: id, label }))} value={target} onChange={setTarget} size="sm" />
            </div>
            {app !== 'codex' && <FormInput aria-label="导入模型 ID（可选）" placeholder="模型 ID（可选）" className="input-field h-9 min-w-0 basis-40 flex-1 text-xs"
              maxLength={128} value={model} onChange={(event) => setModel(event.target.value)} />}
            <button type="button" className="btn-primary h-9 px-3 text-xs" disabled={!canImportCcSwitch} onClick={() => importConfig('ccSwitch')}>导入到 CC Switch<ExternalLink className="h-3.5 w-3.5" /></button>
            <button type="button" className="btn-secondary h-9 px-3 text-xs" disabled={!secret} onClick={() => importConfig('magpie')}>导入到 Magpie<ExternalLink className="h-3.5 w-3.5" /></button>
          </div>
          {app === 'codex' && <>
            <CodexModelSelect {...codex} model={codexModel ?? ''} onChange={setSelectedCodex} hasKey={Boolean(secret)}
              copied={copyStatus === '已复制模型列表'} onCopy={() => void copy(codex.models.join('\n'), '模型列表')} />
            <p className="text-xs text-neutral-500 dark:text-neutral-400">导入 Codex 时会填入此密钥的模型目录地址。模型列表按密钥的分组和模型权限更新。</p>
          </>}
          {secret && <div className="flex flex-wrap gap-3 text-xs text-emerald-700 dark:text-emerald-300">
            {canImportCcSwitch && <button type="button" className="inline-flex items-center gap-1.5 hover:underline" onClick={() => void copy(importUrl('ccSwitch'), 'CC Switch 导入链接')}><Clipboard className="h-3.5 w-3.5" />复制 CC Switch 导入链接</button>}
            <button type="button" className="inline-flex items-center gap-1.5 hover:underline" onClick={() => void copy(importUrl('magpie'), 'Magpie 导入链接')}><Clipboard className="h-3.5 w-3.5" />复制 Magpie 导入链接</button>
          </div>}
          <p className="text-xs text-neutral-500 dark:text-neutral-400">{secret ? '链接内含密钥。请在本机客户端确认导入。' : '填入完整 API 密钥后可以导入。'}</p>
        </>}
      </section>

      {!isMobile && <section id="manual-setup" className="scroll-mt-36 space-y-3">
        <h2 className="flex items-center gap-2 text-xl font-bold tracking-tight"><Terminal className="h-4 w-4 text-emerald-500" />手动配置客户端</h2>
        <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
          {([
            ['agent-codex', 'Codex CLI'], ['claude-code', 'Claude Code'], ['gemini-cli', 'Gemini CLI'], ['opencode', 'OpenCode'],
          ] as const).map(([id, label]) => <a key={id} href={`/docs?page=${id}`} onClick={(event) => openChapter(event, id)}
            className="surface-card flex items-center justify-between gap-1 rounded-xl px-2.5 py-2 text-xs font-semibold hover:text-emerald-600 dark:hover:text-emerald-400">{label}<ArrowRight className="h-3.5 w-3.5 shrink-0" /></a>)}
        </div>
      </section>}

      <section id="agent-faq" className="scroll-mt-36 space-y-2">
        <h2 className="text-xl font-bold tracking-tight">速查与常见问题</h2>
        <details className="surface-card group rounded-xl px-3.5 py-2.5 text-sm">
          <summary className="flex cursor-pointer list-none items-center justify-between gap-2 font-medium">如何确认 Base URL？<ChevronDown className="h-4 w-4 group-open:rotate-180" /></summary>
          <p className="mt-2 text-neutral-600 dark:text-neutral-400">OpenAI 兼容客户端一般填写 <code className="wrap-anywhere">{origin}/v1</code>，Claude Code 填站点根地址。</p>
        </details>
        <a href="/docs?page=troubleshooting" onClick={(event) => openChapter(event, 'troubleshooting')} className="inline-flex items-center gap-1 text-sm text-emerald-700 hover:underline dark:text-emerald-300">查看错误排查<ArrowRight className="h-3.5 w-3.5" /></a>
      </section>
      {copyStatus && <div role="status" className="pointer-events-none fixed right-4 bottom-4 z-50 flex items-center gap-2 rounded-lg border border-neutral-200 bg-white px-3 py-2 text-xs shadow-lg dark:border-white/10 dark:bg-neutral-900"><Check className="h-3.5 w-3.5 text-emerald-500" />{copyStatus}<button type="button" className="pointer-events-auto ml-2 text-neutral-500" onClick={() => setCopyStatus('')}>关闭</button></div>}
    </div>
  );
}
