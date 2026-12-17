import { apiEndpoints, referenceSnippet, type ReferencePage } from '../lib/apiReference';
import { DocsCodeBlock } from './DocsCodeBlock';

export const referenceSections = [
  { id: 'endpoint-parameters', label: '请求参数' },
  { id: 'endpoint-example', label: '请求示例' },
  { id: 'endpoint-result', label: '读取响应' },
];

export function ApiReferenceArticle({ page, origin, env, secret }: { page: ReferencePage; origin: string; env: string; secret: string }) {
  const endpoint = apiEndpoints.find(({ id }) => id === page);
  if (!endpoint) return null;
  const fields = 'fields' in endpoint ? endpoint.fields : undefined;

  return (
    <div className="space-y-6">
      <div className="surface-card flex min-w-0 flex-wrap items-start gap-2 rounded-xl p-3.5">
        <span className="rounded-md bg-emerald-500/12 px-1.5 py-0.5 font-mono text-xs font-semibold text-emerald-800 dark:text-emerald-300">{endpoint.method}</span>
        <code className="wrap-anywhere min-w-0 font-mono text-sm">{endpoint.path}</code>
        <p className="basis-full text-sm text-neutral-600 dark:text-neutral-400">{endpoint.description}</p>
      </div>
      <section id="endpoint-parameters" className="scroll-mt-36 space-y-2">
        <h2 className="text-lg font-semibold">请求参数</h2>
        {fields ? <dl className="surface-card divide-y divide-neutral-200/80 rounded-xl dark:divide-white/8">
          {fields.map(([name, type, required, description]) => (
            <div key={name} className="grid min-w-0 gap-1 px-3.5 py-2.5 sm:grid-cols-[9rem_minmax(0,1fr)] sm:gap-3">
              <dt className="flex flex-wrap items-center gap-1.5"><code className="font-semibold">{name}</code><span className="text-xs text-neutral-500">{type}</span>{required && <span className="text-[11px] text-emerald-700 dark:text-emerald-300">必填</span>}</dt>
              <dd>{description}</dd>
            </div>
          ))}
        </dl> : <p>只需提供 API 密钥，无需请求体。</p>}
      </section>
      <section id="endpoint-example" className="scroll-mt-36 space-y-2">
        <h2 className="text-lg font-semibold">请求示例</h2>
        <p className="text-xs text-neutral-500 dark:text-neutral-400">下面是 Bash 示例。Windows 可使用 Git Bash 或 WSL。</p>
        <DocsCodeBlock label="cURL" secret={secret} code={`${env}\n${referenceSnippet(endpoint, origin)}`} />
      </section>
      <section id="endpoint-result" className="scroll-mt-36 space-y-2">
        <h2 className="text-lg font-semibold">读取响应</h2>
        <p>{endpoint.result}</p>
      </section>
    </div>
  );
}
