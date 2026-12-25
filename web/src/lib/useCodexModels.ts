import { useEffect, useState } from 'react';

interface Lookup {
  key: string;
  attempt: number;
  models: string[];
  error?: string;
}

const NO_MODELS: string[] = [];

export function preferredCodexModel(models: string[]): string | undefined {
  return models.find((model) => model === 'gpt-6.3-astra') ?? models[0];
}

export function useCodexModels(apiKey: string) {
  const [lookup, setLookup] = useState<Lookup>();
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!apiKey) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        const response = await fetch('/v1/codex/models', {
          headers: { Authorization: `Bearer ${apiKey}` },
          signal: controller.signal,
          redirect: 'error',
          cache: 'no-store',
        });
        if (!response.ok) {
          throw new Error(response.status === 401 || response.status === 403
            ? '密钥无效或无权访问绑定分组。'
            : '无法读取此密钥的模型列表。');
        }
        const data: { models?: { slug?: unknown }[] } = await response.json();
        if (!Array.isArray(data.models)) throw new Error('模型列表格式异常。');
        const models = data.models.map((item) => item?.slug)
          .filter((id): id is string => typeof id === 'string' && !!id && !id.includes('*'));
        if (!controller.signal.aborted) setLookup({ key: apiKey, attempt, models: [...new Set(models)] });
      } catch (error) {
        if (!controller.signal.aborted) setLookup({
          key: apiKey, attempt, models: [],
          error: error instanceof Error ? error.message : '无法读取此密钥的模型列表。',
        });
      }
    }, 250);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [apiKey, attempt]);

  const result = apiKey !== '' && lookup?.key === apiKey && lookup.attempt === attempt ? lookup : undefined;
  return {
    models: result?.models ?? NO_MODELS,
    loading: Boolean(apiKey && !result),
    error: result?.error,
    retry: () => setAttempt((value) => value + 1),
  };
}
