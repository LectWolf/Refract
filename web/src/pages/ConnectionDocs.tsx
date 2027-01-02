import { ArrowRight, BookOpen, ChevronDown, KeyRound, List, Search } from 'lucide-react';
import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { AgentSetupGuide } from '../components/AgentSetupGuide';
import { AgentConnectAction } from '../components/AgentConnectAction';
import { ApiQuickstart, quickstartSections } from '../components/ApiQuickstart';
import { ApiReferenceArticle, referenceSections } from '../components/ApiReferenceArticle';
import { DocsKeySetup } from '../components/DocsKeySetup';
import { CodexSetup } from '../components/CodexSetup';
import { FormInput } from '../components/ui/FormField';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { claudeSettingsJson } from '../lib/clientConfig';
import { DocsCodeBlock } from '../components/DocsCodeBlock';
import { apiEndpoints } from '../lib/apiReference';
import type { PublicCatalog } from '../lib/types';

const chapters = [
  { id: 'quickstart', label: '首次调用 API', group: '开始使用' },
  { id: 'api', label: 'HTTP 与 SDK', group: 'API 指南' },
  { id: 'gemini', label: 'Gemini API', group: 'API 指南' },
  { id: 'protocols', label: '协议转换与限制', group: 'API 指南' },
  { id: 'images', label: '文生图与图生图', group: '图像' },
  { id: 'agent-setup', label: '客户端与 Agent 配置指南', group: '模型接入' },
  { id: 'agent-codex', label: 'Codex CLI', group: '模型接入' },
  { id: 'claude-code', label: 'Claude Code', group: '模型接入' },
  { id: 'gemini-cli', label: 'Gemini CLI', group: '模型接入' },
  { id: 'opencode', label: 'OpenCode', group: '模型接入' },
  { id: 'desktop', label: 'Magpie / CC-Switch', group: '模型接入' },
  { id: 'troubleshooting', label: '密钥与常见问题', group: '密钥与账号' },
  ...apiEndpoints.map(({ id, label }) => ({ id, label, group: 'API 参考' as const })),
] as const;

type Chapter = typeof chapters[number]['id'];

const titles: Partial<Record<Chapter, string>> = {
  'agent-setup': 'Agent 配置指南', 'agent-codex': 'Codex CLI 接入',
  'claude-code': 'Claude Code 接入', 'gemini-cli': 'Gemini CLI 接入', opencode: 'OpenCode 接入',
  desktop: 'Magpie 与 CC-Switch', api: 'HTTP 与 SDK', gemini: 'Gemini API', images: '文生图与图生图', troubleshooting: '密钥与常见问题',
  protocols: '协议转换与限制',
};

const groups = [...new Set(chapters.map(({ group }) => group))];
type Group = typeof groups[number];

function readChapter(): Chapter {
  const requested = new URLSearchParams(window.location.search).get('page');
  return chapters.find(({ id }) => id === requested)?.id ?? 'quickstart';
}


interface Props {
  origin: string;
  siteName: string;
  signedIn: boolean;
  catalog: PublicCatalog | null;
  navigate: (path: string) => void;
}

export function ConnectionDocs({ origin, siteName, signedIn, catalog, navigate }: Props) {
  const [chapter, setChapter] = useState(readChapter);
  const [shell, setShell] = useState(navigator.platform.toLowerCase().startsWith('win') ? 'powershell' : 'bash');
  const [isMobileGuide, setMobileGuide] = useState(false);
  const [mobileDirectory, setMobileDirectory] = useState(false);
  const [query, setQuery] = useState('');
  const [inputKey, setInputKey] = useState('');
  const [expanded, setExpanded] = useState<Partial<Record<Group, boolean>>>({});
  const searchRef = useRef<HTMLInputElement>(null);
  const current = chapters.find(({ id }) => id === chapter);
  const currentGroup = current?.group;
  const title = titles[chapter] ?? current?.label ?? '接入文档';
  const referencePage = apiEndpoints.find(({ id }) => id === chapter)?.id;
  const contents = chapter === 'quickstart' ? quickstartSections : referencePage ? referenceSections : chapter === 'agent-setup' ? [
    { id: 'setup-steps', label: '4 步完成配置' },
    { id: 'api-key', label: '填入 API 密钥' },
    { id: 'agent-import', label: isMobileGuide ? '聊天 App 配置' : '导入到桌面客户端' },
    ...(!isMobileGuide ? [{ id: 'manual-setup', label: '手动配置客户端' }] : []),
    { id: 'agent-faq', label: '速查与常见问题' },
  ] : [];
  const powershell = shell === 'powershell';
  const base = `${origin}/v1`;
  const messagesExamples = (catalog?.groups ?? []).flatMap((group) =>
    Object.entries(group.model_protocols ?? {})
      .filter(([, protocols]) => protocols.some((protocol) => protocol.endpoint === 'messages'))
      .map(([model]) => ({ model, group: group.name })),
  );
  const claudeExample = messagesExamples.find(({ model }) => model === 'deepseek-v4.1-flash') ?? messagesExamples[0];
  const trimmedKey = inputKey.trim();
  const secret = /^[\w.~/+=-]{8,}$/.test(trimmedKey) ? trimmedKey : '';
  const exampleKey = secret || 'sk-your-api-key';
  const keyPath = signedIn ? '/portal/keys' : '/login';
  const keySetup = <DocsKeySetup signedIn={signedIn} value={inputKey} invalid={Boolean(trimmedKey && !secret)} onChange={setInputKey} onOpenKeys={() => navigate(keyPath)} />;
  const paths = {
    codex: powershell ? '$HOME\\.codex\\config.toml' : '~/.codex/config.toml',
    claude: powershell ? '$HOME\\.claude\\settings.json' : '~/.claude/settings.json',
  };
  useEffect(() => {
    const sync = () => setChapter(readChapter());
    const focusSearch = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'k') return;
      event.preventDefault();
      setMobileDirectory(true);
      requestAnimationFrame(() => searchRef.current?.focus());
    };
    window.addEventListener('popstate', sync);
    window.addEventListener('keydown', focusSearch);
    return () => {
      window.removeEventListener('popstate', sync);
      window.removeEventListener('keydown', focusSearch);
    };
  }, []);

  useEffect(() => {
    const previousTitle = document.title;
    document.title = `${title} · 接入文档 · ${siteName}`;
    return () => { document.title = previousTitle; };
  }, [title, siteName]);

  useEffect(() => {
    const anchor = window.location.hash.slice(1);
    if (anchor) document.getElementById(anchor)?.scrollIntoView();
  }, [chapter]);

  function openChapter(event: MouseEvent<HTMLAnchorElement>, next: Chapter) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    goToChapter(next);
  }

  function goToChapter(next: Chapter) {
    setMobileDirectory(false);
    setQuery('');
    if (next === chapter) return;
    window.history.pushState(null, '', `/docs?page=${next}`);
    setChapter(next);
    const group = chapters.find(({ id }) => id === next)?.group;
    if (group) setExpanded((previous) => ({ ...previous, [group]: true }));
    window.scrollTo({ top: 0 });
  }

  const env = powershell ? `$env:REFRACT_API_KEY = '${exampleKey}'` : `export REFRACT_API_KEY='${exampleKey}'`;
  const models = powershell
    ? `${env}\nInvoke-RestMethod -Uri '${base}/models' -Headers @{ Authorization = "Bearer $env:REFRACT_API_KEY" }`
    : `${env}\ncurl '${base}/models' -H "Authorization: Bearer $REFRACT_API_KEY"`;
  const responses = powershell
    ? `${env}\n$body = @{ model = 'MODEL_ID'; input = 'Reply with OK.' } | ConvertTo-Json\nInvoke-RestMethod -Method Post -Uri '${base}/responses' \`\n  -Headers @{ Authorization = "Bearer $env:REFRACT_API_KEY" } \`\n  -ContentType 'application/json' -Body $body`
    : `${env}\ncurl '${base}/responses' \\\n  -H "Authorization: Bearer $REFRACT_API_KEY" \\\n  -H 'Content-Type: application/json' \\\n  -d '{"model":"MODEL_ID","input":"Reply with OK."}'`;
  const gemini = powershell
    ? `${env}\n$body = @{ contents = @(@{ parts = @(@{ text = 'Reply with OK.' }) }) } | ConvertTo-Json -Depth 6\nInvoke-RestMethod -Method Post -Uri '${origin}/v1beta/models/MODEL_ID:generateContent' \`\n  -Headers @{ 'x-goog-api-key' = $env:REFRACT_API_KEY } \`\n  -ContentType 'application/json' -Body $body`
    : `${env}\ncurl '${origin}/v1beta/models/MODEL_ID:generateContent' \\\n  -H "x-goog-api-key: $REFRACT_API_KEY" \\\n  -H 'Content-Type: application/json' \\\n  -d '{"contents":[{"parts":[{"text":"Reply with OK."}]}]}'`;
  const geminiCli = powershell
    ? `$env:GOOGLE_GEMINI_BASE_URL = '${origin}'\n$env:GOOGLE_GENAI_API_VERSION = 'v1beta'\n$env:GEMINI_API_KEY = '${exampleKey}'\ngemini -m MODEL_ID`
    : `export GOOGLE_GEMINI_BASE_URL='${origin}'\nexport GOOGLE_GENAI_API_VERSION='v1beta'\nexport GEMINI_API_KEY='${exampleKey}'\ngemini -m MODEL_ID`;
  const search = query.trim().toLowerCase();
  const matches = chapters.filter(({ label, group, id }) => `${label} ${group} ${id}`.toLowerCase().includes(search));
  const shellSwitch = <SegmentedControl className="flex-wrap" value={shell} onChange={setShell} size="sm" options={[
    { value: 'bash', label: 'macOS / Linux' }, { value: 'powershell', label: 'Windows PowerShell' },
  ]} />;

  return (
    <>
      <nav aria-label="文档分类" className="border-b border-neutral-200 bg-[#F5F6F7]/95 backdrop-blur md:sticky md:top-16 md:z-30 dark:border-white/8 dark:bg-[#09090B]/95">
        <div className="mx-auto flex max-w-[1680px] flex-wrap items-center gap-x-1 gap-y-1 px-3.5 py-2 sm:gap-x-3 sm:px-6">
          <span className="mr-1 hidden items-center gap-2 text-xs font-semibold sm:flex"><BookOpen className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />API 文档</span>
          {groups.map((group) => {
            const first = chapters.find((entry) => entry.group === group)!;
            return <a key={group} href={`/docs?page=${first.id}`} onClick={(event) => openChapter(event, first.id)}
              aria-current={currentGroup === group ? 'true' : undefined}
                className="rounded-md px-2 py-1 text-xs text-neutral-600 hover:bg-neutral-200/65 aria-current:bg-emerald-500/10 aria-current:font-semibold aria-current:text-emerald-800 sm:text-sm dark:text-neutral-400 dark:hover:bg-white/8 dark:aria-current:text-emerald-300">{group}</a>;
          })}
        </div>
      </nav>
      <main className="mx-auto grid max-w-[1680px] grid-cols-1 items-start gap-4 px-3.5 py-5 sm:px-6 lg:grid-cols-[208px_minmax(0,1fr)] lg:gap-7 lg:py-8 xl:grid-cols-[244px_minmax(0,1fr)_176px] xl:gap-9">
        <nav aria-label="文档目录" className="surface-card hide-scrollbar min-w-0 rounded-xl p-3 lg:sticky lg:top-32 lg:max-h-[calc(100dvh-9rem)] lg:overflow-y-auto">
          <button type="button" aria-expanded={mobileDirectory} onClick={() => setMobileDirectory((value) => !value)}
            className="flex w-full items-center justify-between gap-2 text-left text-xs font-semibold lg:hidden"><span className="flex items-center gap-2"><List className="h-4 w-4" />文档目录</span><ChevronDown className={`h-4 w-4 ${mobileDirectory ? 'rotate-180' : ''}`} /></button>
          <div className={`${mobileDirectory ? 'mt-3' : 'hidden'} lg:mt-0 lg:block`}>
            <div className="relative">
              <Search className="pointer-events-none absolute top-2.5 left-2.5 h-3.5 w-3.5 text-neutral-500" />
              <FormInput ref={searchRef} aria-label="搜索文档" placeholder="搜索文档" value={query} onChange={(event) => setQuery(event.target.value)}
                onKeyDown={(event) => { if (event.key === 'Enter' && search && matches[0]) goToChapter(matches[0].id); }}
                className="input-field h-9 w-full pr-10 pl-8 text-sm" />
              <kbd className="pointer-events-none absolute top-2.5 right-2 text-[10px] text-neutral-500">Ctrl K</kbd>
            </div>
            <div className="mt-2.5 space-y-1">
              {groups.map((group) => {
                const entries = matches.filter((entry) => entry.group === group);
                if (!entries.length) return null;
                const show = Boolean(search) || (expanded[group] ?? group === currentGroup);
                return <div key={group}>
                  <button type="button" aria-expanded={show} disabled={Boolean(search)}
                    onClick={() => setExpanded((previous) => ({ ...previous, [group]: !show }))}
                    className="flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-sm font-semibold hover:bg-neutral-100 dark:hover:bg-white/8">
                    {group}<ChevronDown className={`h-3.5 w-3.5 text-neutral-500 ${show ? '' : '-rotate-90'}`} />
                  </button>
                  {show && <div className="ml-2 space-y-0.5 border-l border-neutral-200 pl-1.5 dark:border-white/10">
                    {entries.map(({ id, label }) => <a key={id} href={`/docs?page=${id}`} aria-current={chapter === id ? 'page' : undefined} onClick={(event) => openChapter(event, id)}
                      className="block rounded-lg px-2 py-1.5 text-sm text-neutral-600 hover:bg-neutral-100 aria-[current=page]:bg-emerald-500/10 aria-[current=page]:font-medium aria-[current=page]:text-emerald-800 dark:text-neutral-300 dark:hover:bg-white/8 dark:aria-[current=page]:text-emerald-300">
                      {id === 'agent-setup' ? <><span className="whitespace-nowrap lg:sr-only xl:not-sr-only">{label}</span><span aria-hidden="true" className="hidden whitespace-nowrap lg:inline xl:hidden">客户端与 Agent 指南</span></> : label}
                    </a>)}
                  </div>}
                </div>;
              })}
              {!matches.length && <p className="px-2 py-2 text-xs text-neutral-500">没有匹配的文档</p>}
            </div>
          </div>
        </nav>

        {chapter === 'agent-setup'
          ? <AgentSetupGuide origin={origin} siteName={siteName} secret={secret} signedIn={signedIn} isMobile={isMobileGuide}
              onModeChange={setMobileGuide} openKeys={() => navigate(keyPath)} navigate={navigate} openChapter={openChapter} keySetup={keySetup} />
          : <article className={`min-w-0 ${chapter === 'quickstart' ? '' : 'surface-card rounded-2xl'} ${contents.length ? '' : 'xl:col-span-2'}`}>
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-neutral-200/80 p-4 sm:p-6 dark:border-white/8">
          <div>
            <h1 className="text-2xl font-bold tracking-tight sm:text-3xl">{title}</h1>
            <p className="mt-1.5 text-sm text-neutral-500 dark:text-neutral-400">{chapter === 'quickstart' ? '从查询模型到发出第一条对话请求。' : `${siteName} API 接入指南`}</p>
          </div>
          <button type="button" onClick={() => navigate(keyPath)} className="btn-secondary h-8 gap-1.5 px-2.5 text-xs"><KeyRound className="h-3.5 w-3.5" />{signedIn ? 'API 密钥' : '登录获取密钥'}</button>
        </header>
        <div key={chapter} className="space-y-5 p-4 text-sm leading-relaxed text-neutral-700 sm:p-6 dark:text-neutral-300">
          {chapter === 'claude-code' && <p className="rounded-xl border border-emerald-500/25 bg-emerald-500/8 p-3">
            Claude Code 是客户端。你可以选用模型广场里支持 <strong>Messages</strong> 的低价模型。标注「转换」的模型由网关把 Claude Code 的请求转成该模型支持的协议，回答和计费都按你选的模型。原生 Claude 供应情况以模型广场为准。
          </p>}
          {['agent-codex', 'claude-code', 'gemini-cli', 'opencode', 'api', 'gemini'].includes(chapter) && keySetup}
          {!referencePage && !['quickstart', 'desktop', 'images', 'troubleshooting', 'protocols'].includes(chapter) && shellSwitch}

          {chapter === 'quickstart' && <>
            <AgentConnectAction siteName={siteName} />
            <ApiQuickstart base={base} models={models} secret={secret} keySetup={keySetup} shellSwitch={shellSwitch} powershell={powershell}
              onShowModels={() => navigate('/models')} onShowReference={(event) => openChapter(event, 'reference-responses')} />
          </>}

          {referencePage && <ApiReferenceArticle page={referencePage} origin={origin} secret={secret} env={`export REFRACT_API_KEY='${exampleKey}'`} />}

          {chapter === 'agent-codex' && <CodexSetup key={secret} base={base} configPath={paths.codex} catalog={catalog}
            secret={secret} envCommand={env} />}

          {chapter === 'claude-code' && <>
            <p>将下面的内容合并到 Claude Code 用户设置的 <code>env</code>。Base URL 填站点根地址，Claude Code 会请求 <code>/v1/messages</code>。</p>
            <DocsCodeBlock secret={secret} label={paths.claude} code={claudeSettingsJson(origin, exampleKey)} />
            {claudeExample && <>
              <p>下面使用「{claudeExample.group}」分组。请确认密钥有权使用此分组与模型。其他分组可从<a href="/models" className="mx-1 text-emerald-700 underline dark:text-emerald-300">模型广场</a>选择支持 Messages 的模型 ID。</p>
              <DocsCodeBlock secret={secret} label="指定模型并启动" code={`claude --model ${claudeExample.model}`} />
            </>}
          </>}

          {chapter === 'gemini-cli' && <>
            <p>在启动 Gemini CLI 的终端设置网关地址与密钥。Base URL 填站点根地址，API 版本单独设为 <code>v1beta</code>。</p>
            <DocsCodeBlock secret={secret} label="设置网关并启动" code={geminiCli} />
            <p>模型 ID 需支持 <strong>Gemini</strong> 协议。可以先用 <a href="/docs?page=gemini" onClick={(event) => openChapter(event, 'gemini')} className="text-emerald-700 underline dark:text-emerald-300">Gemini API 示例</a> 验证能否调用。</p>
          </>}

          {chapter === 'opencode' && <>
            <p>在项目根目录的 <code>opencode.json</code> 添加 Refract 提供方。示例使用 Chat Completions，请把两处 <code>MODEL_ID</code> 都替换为同一个支持 <strong>Chat</strong> 的模型 ID。</p>
            <DocsCodeBlock secret={secret} label="opencode.json" code={JSON.stringify({
              $schema: 'https://opencode.ai/config.json', model: 'refract/MODEL_ID', provider: { refract: {
                npm: '@ai-sdk/openai-compatible', name: 'Refract', options: { baseURL: base, apiKey: '{env:REFRACT_API_KEY}' },
                models: { MODEL_ID: { name: 'MODEL_ID' } },
              } },
            }, null, 2)} />
            <DocsCodeBlock secret={secret} label="设置密钥并启动" code={`${env}\nopencode`} />
          </>}

          {chapter === 'desktop' && <>
            <ol className="list-inside list-decimal space-y-2">
              <li>安装并打开 Magpie 或 CC-Switch 桌面客户端。</li>
              <li>在站内「API 密钥」找到要使用的密钥，点击「使用密钥」，切到「CC-Switch / Magpie」。</li>
              <li>选择导入目标，确认地址、密钥、模型后，发送一条短消息验证。</li>
            </ol>
            <p>导入到 CC Switch 时，Refract 会从此密钥可用的模型里自动填写一个 Codex 默认模型。导入后可在 Codex 中用 <code>/model</code> 切换。</p>
            <p>若浏览器没有唤起客户端，可复制导入链接，或复制 JSON 配置后在客户端中手动导入。导入链接包含密钥，请妥善保管。</p>
            <button type="button" onClick={() => navigate(keyPath)} className="btn-primary h-8 px-3 text-xs">前往 API 密钥<ArrowRight className="h-3.5 w-3.5" /></button>
          </>}

          {chapter === 'api' && <>
            <p>OpenAI 兼容客户端的 Base URL 填 <code className="wrap-anywhere">{base}</code>，密钥通过 Bearer 请求头发送。下例使用支持 Responses 的模型。</p>
            <DocsCodeBlock secret={secret} label="发送一条 Responses 请求" code={responses} />
            <DocsCodeBlock secret={secret} label="OpenAI Python SDK（已安装 openai）" code={`import os\nfrom openai import OpenAI\n\nclient = OpenAI(base_url=${JSON.stringify(base)}, api_key=os.environ["REFRACT_API_KEY"])\nresponse = client.responses.create(model="MODEL_ID", input="Reply with OK.")\nprint(response.output_text)`} />
            <p>其他常用端点</p>
            <ul className="grid list-inside list-disc gap-1.5 font-mono text-xs sm:grid-cols-2">
              {['/v1/chat/completions', '/v1/messages', '/v1/images/generations', '/v1/images/edits', '/v1/embeddings'].map((endpoint) => <li key={endpoint} className="wrap-anywhere">POST {endpoint}</li>)}
            </ul>
          </>}

          {chapter === 'gemini' && <>
            <p>使用支持 <strong>Gemini</strong> 协议的模型 ID，通过 <code>x-goog-api-key</code> 请求头发送站内密钥。</p>
            <DocsCodeBlock secret={secret} label="发送一条 generateContent 请求" code={gemini} />
            <p><code>POST /v1beta/models/MODEL_ID:countTokens</code> 返回网关估算值，响应头为 <code>x-refract-token-count: estimated</code>。</p>
          </>}

          {chapter === 'protocols' && <>
            <p>在模型广场选择分组，悬浮模型 ID 查看 Chat、Responses、Messages、Gemini 等可用协议。标记「直连」时保留上游协议；标记「转换」时，网关会翻译请求和响应。</p>
            <dl className="space-y-4">
              <div><dt className="font-semibold">对话与自定义函数</dt><dd>四种对话协议可转换文本、系统提示、流式输出和自定义函数调用。图片与文档作为输入时还取决于目标模型的能力。</dd></div>
              <div><dt className="font-semibold">原生字段与会话</dt><dd>Logprobs、系统指纹、原生缓存字段和 SSE 帧结构请选择同协议直连。提供方的缓存句柄、推理签名和服务端会话句柄只能交给对应服务。跨协议多轮请提交完整历史。</dd></div>
              <div><dt className="font-semibold">结构化输出与内置工具</dt><dd>JSON Schema、推理档位及原生联网搜索的语义会随目标协议和模型而变化。Gemini 的安全设置、缓存句柄和多候选，以及 Chat 的 Logprobs 和多候选，需要相应协议直连。</dd></div>
              <div><dt className="font-semibold">图像、向量与联网工具</dt><dd>使用各自端点。DeepSeek <a href="/docs?page=reference-native-search" onClick={(event) => openChapter(event, 'reference-native-search')} className="text-emerald-700 underline dark:text-emerald-300">原生搜索</a>和<a href="/docs?page=reference-native-fetch" onClick={(event) => openChapter(event, 'reference-native-fetch')} className="text-emerald-700 underline dark:text-emerald-300">网页读取</a>由分组指定的兼容渠道或分组内支持对应能力的渠道处理。Embeddings 走兼容接口直连。</dd></div>
            </dl>
          </>}

          {chapter === 'images' && <>
            <p>先在模型广场确认模型支持 Images，并检查该模型是否开放文生图或图生图。</p>
            <div className="space-y-3">
              <p><code>POST /v1/images/generations</code> · 使用 JSON 发送模型 ID、提示词及模型支持的尺寸。</p>
              <p><code>POST /v1/images/edits</code> · 使用 multipart/form-data 上传参考图，填写模型 ID 和提示词。</p>
            </div>
            <p>在网页上操作可前往「生图工作台」，选好模型后上传参考图或直接输入提示词。</p>
            <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={() => navigate(signedIn ? '/studio' : '/login')}>打开生图工作台<ArrowRight className="h-3.5 w-3.5" /></button>
          </>}

          {chapter === 'troubleshooting' && <dl className="space-y-4">
            <div><dt className="font-semibold">401 · 密钥无效</dt><dd>在 API 密钥列表确认状态、有效期和完整密钥。检查客户端是否仍在读取之前设置的密钥。</dd></div>
            <div><dt className="font-semibold">403 / 404 · 分组或模型不可用</dt><dd>检查密钥绑定的分组是否可用，并用该密钥拉取模型列表。模型在列表里但调用失败时，核对模型支持的协议。</dd></div>
            <div><dt className="font-semibold">404 · 请求路径不正确</dt><dd>核对是否重复拼接了 <code>/v1</code>。OpenAI 兼容客户端通常用带 <code>/v1</code> 的 Base URL，Claude Code 用站点根地址。</dd></div>
            <div><dt className="font-semibold">429 · 达到当前限额</dt><dd>检查并发和用量，减少同时发送的请求。重试时可按响应给出的等待时间退避。</dd></div>
            <div><dt className="font-semibold">仍然无法调用</dt><dd>在「使用记录」查看对应请求的时间、模型、分组和错误。反馈时提供请求 ID（如有），请保留密钥私密。</dd></div>
          </dl>}
        </div>
        </article>}
        {contents.length > 0 && (
          <aside className="sticky top-32 hidden space-y-2 pr-1 xl:block">
            <p className="text-xs font-semibold text-neutral-700 dark:text-neutral-300">本页目录</p>
            <nav aria-label="本页目录" className="space-y-1 border-l border-emerald-500/25 pl-3">
              {contents.map(({ id, label }) => <a key={id} href={`#${id}`} className="block py-0.5 text-sm text-neutral-500 hover:text-emerald-600 dark:hover:text-emerald-400">{label}</a>)}
            </nav>
          </aside>
        )}
      </main>
    </>
  );
}
