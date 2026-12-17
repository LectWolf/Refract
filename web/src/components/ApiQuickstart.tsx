import { ArrowRight } from 'lucide-react';
import { useState, type MouseEvent, type ReactNode } from 'react';
import { DocsCodeBlock } from './DocsCodeBlock';
import { SegmentedControl } from './ui/SegmentedControl';

export const quickstartSections = [
  { id: 'connection', label: '连接配置' },
  { id: 'before-request', label: '开始之前' },
  { id: 'first-request', label: '发送第一条消息' },
  { id: 'read-response', label: '读取响应' },
  { id: 'other-endpoints', label: '其他协议与图像' },
];

function StepsSection({ index, children }: { index: number; children: ReactNode }) {
  const section = quickstartSections[index];
  return (
    <section id={section.id} className="relative scroll-mt-36 space-y-4 pb-8 pl-5 sm:pl-8">
      <span aria-hidden="true" className="absolute top-0 -left-3 grid size-6 place-items-center rounded-full border border-neutral-200 bg-neutral-50 font-mono text-[11px] text-neutral-600 dark:border-white/15 dark:bg-[#1A1A1E] dark:text-neutral-300">{index + 1}</span>
      <h2 className="text-xl font-bold tracking-tight">{section.label}</h2>
      {children}
    </section>
  );
}

interface Props {
  base: string;
  secret: string;
  models: string;
  keySetup: ReactNode;
  shellSwitch: ReactNode;
  powershell: boolean;
  onShowModels: () => void;
  onShowReference: (event: MouseEvent<HTMLAnchorElement>) => void;
}

export function ApiQuickstart({ base, secret, models, keySetup, shellSwitch, powershell, onShowModels, onShowReference }: Props) {
  const [language, setLanguage] = useState('http');
  const snippets = {
    curl: `curl '${base}/chat/completions' \\\n  -H "Authorization: Bearer $REFRACT_API_KEY" \\\n  -H 'Content-Type: application/json' \\\n  -d '{\n    "model": "MODEL_ID",\n    "messages": [{ "role": "user", "content": "Reply with OK." }]\n  }'`,
    python: `import os\nfrom openai import OpenAI\n\nclient = OpenAI(\n    base_url=${JSON.stringify(base)},\n    api_key=os.environ["REFRACT_API_KEY"],\n)\nresult = client.chat.completions.create(\n    model="MODEL_ID",\n    messages=[{"role": "user", "content": "Reply with OK."}],\n)\nprint(result.choices[0].message.content)`,
    node: `import OpenAI from 'openai';\n\nconst client = new OpenAI({\n  baseURL: ${JSON.stringify(base)},\n  apiKey: process.env.REFRACT_API_KEY,\n});\nconst result = await client.chat.completions.create({\n  model: 'MODEL_ID',\n  messages: [{ role: 'user', content: 'Reply with OK.' }],\n});\nconsole.log(result.choices[0].message.content);`,
  };
  const terminal = powershell ? `$body = @{ model = 'MODEL_ID'; messages = @(@{ role = 'user'; content = 'Reply with OK.' }) } | ConvertTo-Json -Depth 5\nInvoke-RestMethod -Method Post -Uri '${base}/chat/completions' \`\n  -Headers @{ Authorization = "Bearer $env:REFRACT_API_KEY" } \`\n  -ContentType 'application/json' -Body $body` : snippets.curl;
  const snippet = language === 'python' ? snippets.python : language === 'node' ? snippets.node : terminal;

  return (
    <div className="ml-3 border-l border-neutral-200 text-sm leading-relaxed text-neutral-700 dark:border-white/10 dark:text-neutral-300">
      <StepsSection index={0}>
        <dl className="surface-card space-y-2 rounded-xl p-3 sm:px-4">
          <div className="grid min-w-0 gap-1 sm:grid-cols-[9rem_minmax(0,1fr)]"><dt className="font-semibold">Base URL</dt><dd className="wrap-anywhere font-mono text-xs">{base}</dd></div>
          <div className="grid min-w-0 gap-1 sm:grid-cols-[9rem_minmax(0,1fr)]"><dt className="font-semibold">鉴权</dt><dd><code>Authorization: Bearer &lt;API_KEY&gt;</code></dd></div>
          <div className="grid min-w-0 gap-1 sm:grid-cols-[9rem_minmax(0,1fr)]"><dt className="font-semibold">模型 ID</dt><dd>从该密钥返回的模型列表复制完整 ID。</dd></div>
        </dl>
        {keySetup}
      </StepsSection>
      <StepsSection index={1}>
        <p>确认密钥启用、额度可用，并可访问支持 Chat 的模型。站内模型广场可查看各分组的协议和价格。</p>
        {shellSwitch}
        <DocsCodeBlock secret={secret} label="获取模型列表" code={models} />
        <button type="button" className="btn-secondary h-8 px-3 text-xs" onClick={onShowModels}>查看模型广场<ArrowRight className="h-3.5 w-3.5" /></button>
      </StepsSection>
      <StepsSection index={2}>
        <p>沿用上一步的 <code>REFRACT_API_KEY</code>，替换 <code>MODEL_ID</code> 后发送。Python 和 Node.js 示例需要先安装对应的 <code>openai</code> SDK。</p>
        <DocsCodeBlock label="发送第一条消息" code={snippet} controls={<SegmentedControl value={language} size="sm" onChange={setLanguage}
          options={[{ value: 'http', label: powershell ? 'PowerShell' : 'cURL' }, { value: 'python', label: 'Python' }, { value: 'node', label: 'Node.js' }]} />} />
      </StepsSection>
      <StepsSection index={3}>
        <p>普通 Chat 响应可从 <code>choices[0].message.content</code> 读取正文。启用流式时逐条读取 SSE 事件中的 <code>choices[0].delta</code>。</p>
        <DocsCodeBlock label="响应示例" code={JSON.stringify({ model: 'MODEL_ID', choices: [{ message: { role: 'assistant', content: 'OK.' }, finish_reason: 'stop' }] }, null, 2)} />
      </StepsSection>
      <StepsSection index={4}>
        <p>使用 Codex 时选择 Responses，Claude Code 使用 Messages。文生图、图生图和向量接口各有独立参数，见「API 参考」。</p>
        <a href="/docs?page=reference-responses" onClick={onShowReference} className="btn-secondary h-8 px-3 text-xs">查看端点参考<ArrowRight className="h-3.5 w-3.5" /></a>
      </StepsSection>
    </div>
  );
}
