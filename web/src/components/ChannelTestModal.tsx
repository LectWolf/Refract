import { CheckCircle2, Info, Loader2, Play, RefreshCw, XCircle } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { ModelIcon } from './ModelIcon';
import { PlatformIcon } from './PlatformIcon';
import { Dialog } from './ui/Dialog';
import { SafeImage } from './ui/SafeImage';
import { SegmentedControl } from './ui/SegmentedControl';
import { Select } from './ui/Select';
import { Tooltip } from './ui/Tooltip';
import { normalizeErrorMessage, testAccountConnection } from '../lib/api';
import { PROTOCOL_SHORT_LABELS } from '../lib/format';
import { isImageModelId } from '../lib/imageCapabilities';
import type { AccountTestResult, AccountWithHealth, Protocol } from '../lib/types';
import { FormInput } from './ui/FormField';

interface ChannelTestModalProps {
  account: AccountWithHealth['account'] | null;
  open: boolean;
  onClose: () => void;
  onProbed?: () => void;
  onNotify?: (msg: string, variant?: 'success' | 'error' | 'info') => void;
  testConnection?: typeof testAccountConnection;
  fetchModels?: (id: string) => Promise<{ models: string[] }>;
  accountLabel?: string;
}

type TestTab = 'chat' | 'image' | 'protocol';
type ChatMode = 'chat' | 'responses' | 'responses_ws' | 'anthropic' | 'gemini';

function defaultChatMode(account: NonNullable<ChannelTestModalProps['account']>): ChatMode {
  if (account.runtime.endpoint.base_url.toLowerCase().includes('/backend-api/codex')) return 'responses';
  const modes = [
    ['open_ai_chat', 'chat'],
    ['open_ai_responses', 'responses'],
    ['anthropic_messages', 'anthropic'],
    ['gemini_gen_ai', 'gemini'],
  ] as const;
  return modes.find(([proto]) => account.probe_results?.[proto]?.status === 'supported')?.[1]
    ?? (account.platform === 'anthropic' ? 'anthropic' : account.platform === 'gemini' ? 'gemini' : undefined)
    ?? modes.find(([proto]) => account.runtime.endpoint.enabled_protocols.includes(proto))?.[1]
    ?? 'chat';
}

export function ChannelTestModal({
  account,
  open,
  onClose,
  onProbed,
  onNotify,
  testConnection = testAccountConnection,
  fetchModels,
  accountLabel = '渠道',
}: ChannelTestModalProps) {
  const [tab, setTab] = useState<TestTab>('chat');
  const [chatProto, setChatProto] = useState<ChatMode>('chat');
  const [selectedModel, setSelectedModel] = useState('');
  const [syncedModels, setSyncedModels] = useState<string[] | null>(null);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [customModel, setCustomModel] = useState('');
  const [prompt, setPrompt] = useState('');
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<AccountTestResult | null>(null);

  const modelChoices = useMemo(() => {
    if (!account) return [];
    const set = new Set<string>();
    for (const m of syncedModels ?? account.upstream_models ?? []) {
      if (m && m !== '*') set.add(m);
    }
    for (const m of account.allowed_models ?? []) {
      if (m && m !== '*') set.add(m);
    }
    for (const [k, v] of Object.entries(account.model_mapping ?? {})) {
      if (k) set.add(k);
      if (v) set.add(v);
    }
    return Array.from(set).sort();
  }, [account, syncedModels]);

  useEffect(() => {
    if (!open || !account) return;
    setResult(null);
    setPrompt('');
    setCustomModel('');
    setSyncedModels(null);
    setChatProto(defaultChatMode(account));
    setTab(account.platform === 'image' ? 'image' : 'chat');
    setSelectedModel('');
  }, [open, account]);

  const preferredModel = tab === 'protocol' ? '' : modelChoices.find((model) => isImageModelId(model) === (tab === 'image')) ?? '';
  const effectiveModel = modelChoices.includes(selectedModel) ? selectedModel : preferredModel;

  const effectiveMode: ChatMode | 'image' | 'protocol' =
    tab === 'chat' ? chatProto : tab;

  const handleRunTest = async () => {
    if (!account) return;
    setRunning(true);
    setResult(null);
    try {
      const modelToSend = customModel.trim() || effectiveModel || undefined;
      const res = await testConnection(account.id, {
        mode: effectiveMode,
        model: modelToSend,
        prompt: prompt.trim() || undefined,
      });
      setResult(res);
      if (effectiveMode === 'protocol') {
        onProbed?.();
      }
      if (onNotify) {
        onNotify(
          res.ok
            ? `${accountLabel}「${account.name}」测试成功 (${res.latency_ms} ms)`
            : `${accountLabel}「${account.name}」测试未通过：${res.error || '请检查参数与模型'}`,
          res.ok ? 'success' : 'error',
        );
      }
    } catch (e) {
      const msg = normalizeErrorMessage((e as Error).message);
      setResult({
        ok: false,
        mode: effectiveMode,
        latency_ms: 0,
        error: msg,
      });
    } finally {
      setRunning(false);
    }
  };

  const handleFetchModels = async () => {
    if (!account || !fetchModels) return;
    setFetchingModels(true);
    try {
      const { models } = await fetchModels(account.id);
      setSyncedModels(models);
      onNotify?.(`已拉取 ${models.length} 个上游模型`, 'success');
    } catch (error) {
      onNotify?.(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setFetchingModels(false);
    }
  };

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={account ? `测试连接 · ${account.name}` : '测试连接'}
      description={`直接向该${accountLabel}发起对话、生图或协议测试，测试请求免平台扣费。`}
      maxWidthClass="max-w-2xl"
    >
      {account && (
        <div className="space-y-4 text-xs">
          {/* Channel Brief */}
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-neutral-200/80 bg-neutral-50/70 px-3.5 py-2.5 dark:border-white/10 dark:bg-white/[0.03]">
            <div className="flex min-w-0 items-center gap-2.5">
              <PlatformIcon platform={account.platform || 'custom'} size={16} withBadge />
              <div className="min-w-0">
                <div className="truncate font-semibold text-neutral-900 dark:text-neutral-100">
                  {account.name}
                </div>
                <div className="truncate font-mono text-[11px] text-neutral-500">
                  {account.runtime.endpoint.base_url}
                </div>
              </div>
            </div>
            <span className="font-mono text-[11px] text-neutral-400">
              {modelChoices.length > 0 ? `可用模型 ${modelChoices.length} 个` : '支持自由输入测试模型'}
            </span>
          </div>

          {/* Test Mode Switcher */}
          <div className="space-y-2">
            <label className="block text-[11px] font-medium text-neutral-500">测试类型</label>
            <SegmentedControl
              layoutId="channel-test-mode"
              size="sm"
              fullWidth
              value={tab}
              onChange={(v) => {
                setTab(v as TestTab);
                setSelectedModel('');
                setResult(null);
              }}
              options={[
                { value: 'chat', label: '测试对话模型' },
                { value: 'image', label: '测试生图接口' },
                { value: 'protocol', label: '测试多协议接口' },
              ]}
            />
          </div>

          {tab === 'chat' && (
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] text-neutral-500">请求格式：</span>
              {(
                [
                  { id: 'chat', label: 'OpenAI Chat' },
                  { id: 'responses', label: 'OpenAI Responses' },
                  { id: 'responses_ws', label: 'Responses WebSocket' },
                  { id: 'anthropic', label: 'Claude Messages' },
                  { id: 'gemini', label: 'Gemini' },
                ] as const
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setChatProto(item.id)}
                  className={`h-7 rounded-lg border px-2.5 text-[11px] font-medium transition ${
                    chatProto === item.id
                      ? 'border-emerald-500/60 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                      : 'border-neutral-200/80 text-neutral-600 hover:border-neutral-300 dark:border-white/10 dark:text-neutral-300'
                  }`}
                >
                  {item.label}
                </button>
              ))}
            </div>
          )}

          {/* Model Selection */}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] font-medium text-neutral-500">
                <span>从已同步模型选择</span>
                {fetchModels && (
                  <button type="button" disabled={fetchingModels} onClick={handleFetchModels} className="inline-flex items-center gap-1 text-emerald-600 hover:text-emerald-500 disabled:opacity-60 dark:text-emerald-400">
                    <RefreshCw className={`h-3 w-3 ${fetchingModels ? 'animate-spin' : ''}`} />
                    {fetchingModels ? '拉取中…' : '拉取上游模型'}
                  </button>
                )}
              </div>
              <Select
                size="sm"
                searchable
                menuMinWidth={340}
                searchPlaceholder="搜索模型..."
                value={effectiveModel}
                onChange={(v) => {
                  setSelectedModel(v);
                  setCustomModel('');
                }}
                placeholder={modelChoices.length > 0 ? '选择测试模型' : '暂无已同步模型'}
                disabled={fetchingModels || running || modelChoices.length === 0}
                options={[...(tab === 'protocol' ? [{ value: '', label: '按协议自动选择' }] : []), ...modelChoices.map((m) => ({
                  value: m,
                  label: m,
                  icon: <ModelIcon model={m} size={14} />,
                }))]}
              />
            </div>

            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                或直接填写指定模型 ID（优先）
              </label>
              <div className="relative">
                <span className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2">
                  <ModelIcon model={customModel || effectiveModel} size={14} />
                </span>
                <FormInput
                  value={customModel}
                  onChange={(e) => setCustomModel(e.target.value)}
                  placeholder={
                    tab === 'image'
                      ? '如 gpt-image-1 / gpt-image-2.6'
                      : '如 gpt-4o-mini / deepseek/deepseek-chat'
                  }
                  className="input-field h-9 pl-8 font-mono text-xs"
                />
              </div>
            </div>
          </div>

          {tab !== 'protocol' && (
            <div>
              <label className="mb-1.5 block text-[11px] font-medium text-neutral-500">
                测试提示词（可选，留空使用轻量默认探针）
              </label>
              <FormInput
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                placeholder={
                  tab === 'image'
                    ? '默认：A minimal glowing glass prism on a clean dark studio background'
                    : '默认：Reply with exactly OK.'
                }
                className="input-field h-9 text-xs"
              />
            </div>
          )}

          {/* Run Action */}
          <div className="flex items-center justify-end gap-2">
            <button type="button" onClick={onClose} className="btn-secondary h-9 px-4 text-xs">
              关闭
            </button>
            <button
              type="button"
              disabled={running}
              onClick={handleRunTest}
              className="btn-primary h-9 px-4 text-xs"
            >
              {running ? (
                <>
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  <span>正在测试...</span>
                </>
              ) : (
                <>
                  <Play className="h-3.5 w-3.5" />
                  <span>立即发送测试</span>
                </>
              )}
            </button>
          </div>

          {/* Result Panel */}
          {result && (
            <div
              className={`space-y-3 rounded-xl border p-4 ${
                result.ok
                  ? 'border-emerald-500/35 bg-emerald-500/6'
                  : 'border-rose-500/35 bg-rose-500/6'
              }`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 font-semibold">
                  {result.ok ? (
                    <>
                      <CheckCircle2 className="h-4 w-4 text-emerald-500" />
                      <span className="text-emerald-600 dark:text-emerald-300">连接测试成功</span>
                    </>
                  ) : (
                    <>
                      <XCircle className="h-4 w-4 text-rose-500" />
                      <span className="text-rose-600 dark:text-rose-300">连接测试失败</span>
                    </>
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-2 font-mono text-[11px] text-neutral-500 dark:text-neutral-300">
                  {result.status_code !== undefined && <span>HTTP {result.status_code}</span>}
                  <span>耗时 {result.latency_ms} ms</span>
                  {result.model && <span>模型 {result.model}</span>}
                </div>
              </div>

              {result.endpoint && (
                <div className="break-all font-mono text-[11px] text-neutral-500 dark:text-neutral-400">
                  端点：{result.endpoint}
                </div>
              )}

              {result.fallback_note && (
                <div className="flex items-start gap-2 rounded-lg border border-sky-500/30 bg-sky-500/8 px-3 py-2 text-[11px] text-sky-700 dark:text-sky-300">
                  <Info className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{result.fallback_note}</span>
                </div>
              )}

              {result.error && (
                <div className="max-h-36 overflow-y-auto rounded-lg bg-black/5 p-2.5 font-mono text-[11px] text-rose-600 dark:bg-black/40 dark:text-rose-300">
                  {result.error}
                </div>
              )}

              {result.output_text && (
                <div className="rounded-lg border border-neutral-200/80 bg-white/80 p-3 dark:border-white/10 dark:bg-[#0D0E13]">
                  <div className="mb-1 text-[10px] font-medium text-neutral-400">上游返回内容</div>
                  <div className="whitespace-pre-wrap break-words text-xs text-neutral-800 dark:text-neutral-100">
                    {result.output_text}
                  </div>
                </div>
              )}

              {result.image_data_url && (
                <div className="rounded-lg border border-neutral-200/80 bg-white/80 p-3 dark:border-white/10 dark:bg-[#0D0E13]">
                  <div className="mb-2 text-[10px] font-medium text-neutral-400">测试生图结果预览</div>
                  <div className="flex justify-center">
                    <SafeImage
                      src={result.image_data_url}
                      alt="测试生成图"
                      className="max-h-64 rounded-lg object-contain"
                    />
                  </div>
                </div>
              )}

              {result.protocol_results && (
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {Object.entries(result.protocol_results).map(([proto, st]) => {
                    const supported = st?.status === 'supported';
                    const unsupported = st?.status === 'unsupported';
                    return (
                      <div
                        key={proto}
                        className="flex items-center justify-between gap-2 rounded-lg border border-neutral-200/80 bg-white/80 px-3 py-2 dark:border-white/10 dark:bg-[#0D0E13]"
                      >
                        <span className="font-medium text-neutral-800 dark:text-neutral-200">
                          {PROTOCOL_SHORT_LABELS[proto as Protocol] ?? proto}
                        </span>
                        {supported ? (
                          <span className="rounded bg-emerald-500/12 px-2 py-0.5 text-[10px] font-semibold text-emerald-600 dark:text-emerald-300">
                            支持直通
                          </span>
                        ) : unsupported ? (
                          <Tooltip content={st.reason || '上游暂不支持该协议'}>
                            <span className="inline-flex cursor-help items-center gap-1 rounded bg-rose-500/12 px-2 py-0.5 text-[10px] font-medium text-rose-500 dark:text-rose-300">
                              <span>不支持</span>
                              <Info className="h-3 w-3 opacity-80" />
                            </span>
                          </Tooltip>
                        ) : (
                          <span className="rounded bg-neutral-200/80 px-2 py-0.5 text-[10px] text-neutral-500">
                            待检测
                          </span>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </Dialog>
  );
}
