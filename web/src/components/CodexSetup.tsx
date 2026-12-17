import { useEffect, useState } from 'react';
import { codexConfigToml } from '../lib/clientConfig';
import type { PublicCatalog } from '../lib/types';
import { DocsCodeBlock } from './DocsCodeBlock';
import { Select } from './ui/Select';

interface Props {
  base: string;
  configPath: string;
  catalog: PublicCatalog | null;
  secret: string;
  envCommand: string;
}

function publicResponsesModels(catalog: PublicCatalog | null): string[] {
  const ids = new Set<string>();
  for (const group of catalog?.groups ?? []) {
    for (const [id, protocols] of Object.entries(group.model_protocols ?? {})) {
      if (protocols.some(({ endpoint }) => endpoint === 'responses')) ids.add(id);
    }
  }
  return [...ids];
}

export function CodexSetup({ base, configPath, catalog, secret, envCommand }: Props) {
  const [result, setResult] = useState<{ models: string[]; error?: string } | null>(null);
  const [selected, setSelected] = useState('');
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!secret) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        const response = await fetch('/v1/codex/models', {
          headers: { Authorization: `Bearer ${secret}` }, signal: controller.signal,
          redirect: 'error', cache: 'no-store',
        });
        if (!response.ok) {
          const message = response.status === 401 || response.status === 403
            ? '密钥无效或无权访问绑定分组，请检查后重试。' : '无法读取密钥的模型列表，请重试。';
          throw new Error(message);
        }
        const data: { models?: { slug?: unknown }[] } = await response.json();
        if (!Array.isArray(data.models)) throw new Error('模型列表格式异常，请重试。');
        const models = data.models.map((item) => item.slug).filter((id): id is string => typeof id === 'string' && !!id && !id.includes('*'));
        if (!controller.signal.aborted) setResult({ models: [...new Set(models)] });
      } catch (error) {
        if (!controller.signal.aborted) setResult({ models: [], error: error instanceof Error ? error.message : '无法读取密钥的模型列表。' });
      }
    }, 250);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [attempt, secret]);

  const models = secret ? result?.models ?? [] : publicResponsesModels(catalog);
  const model = models.includes(selected) ? selected : models.includes('gpt-6.2-sol') ? 'gpt-6.2-sol' : models[0];

  return (
    <div className="space-y-4">
      <p>将下方配置合并到 Codex 的配置文件。已有同名配置项时，更新原项。所选模型会同时填入默认模型和审查模型。</p>
      {model && <div className="flex flex-wrap items-center gap-2.5">
        <div className="w-full sm:w-64">
          <Select ariaLabel="Codex 模型" value={model} options={models.map((id) => ({ value: id, label: id }))} searchable size="sm" onChange={setSelected} />
        </div>
        <span className="text-xs text-neutral-500 dark:text-neutral-400">
          {secret ? '此密钥可用的 Responses 模型' : '本站公开模型。填入密钥后会按密钥权限筛选。'}
        </span>
      </div>}
      {model ? <DocsCodeBlock label={configPath} code={codexConfigToml(base, model, { envKey: 'REFRACT_API_KEY' })} />
        : result?.error ? <div className="flex flex-wrap items-center gap-2 text-sm text-amber-700 dark:text-amber-300">
          <span role="status">{result.error}</span>
          <button type="button" className="btn-secondary h-7 px-2 text-xs" onClick={() => { setResult(null); setAttempt((value) => value + 1); }}>重试</button>
        </div> : <p role="status" className="text-xs text-neutral-500 dark:text-neutral-400">
          {secret ? result ? '此密钥暂无可用的 Responses 模型，请选择其他密钥或调整分组权限。' : '正在查询此密钥可用的模型…'
            : catalog ? '公开目录暂无可用的 Responses 模型，请填入密钥查看。' : '等待公开模型目录，也可以填入密钥查看可用模型。'}
        </p>}
      {secret && model ? <>
        <p>保存配置后，在启动 Codex 的终端运行以下命令。</p>
        <DocsCodeBlock secret={secret} label="设置密钥并启动" code={`${envCommand}\ncodex`} />
      </> : !secret && <p>填入 API 密钥即可生成带密钥的启动命令。已设置 <code>REFRACT_API_KEY</code> 的终端可以直接运行 <code>codex</code>。</p>}
    </div>
  );
}
