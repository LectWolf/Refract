import { ResponsesFallbackBadge } from './ModelProtocolBadges';
import { copyTextToClipboard } from '../lib/clipboard';
import { CheckCircle2, Copy, Info, Loader2, Play, RefreshCw, XCircle } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { ModelIcon } from './ModelIcon';
import { PlatformIcon } from './PlatformIcon';
import { Dialog } from './ui/Dialog';
import { SafeImage } from './ui/SafeImage';
import { SegmentedControl } from './ui/SegmentedControl';
import { Select } from './ui/Select';
import { Tooltip } from './ui/Tooltip';
import { getFingerprintCatalog, normalizeErrorMessage, scoreFingerprint, testAccountConnection, updateFingerprintMonitor } from '../lib/api';
import { PROTOCOL_SHORT_LABELS } from '../lib/format';
import { isImageModelId } from '../lib/imageCapabilities';
import type { AccountTestResult, AccountWithHealth, FingerprintCatalog, FingerprintMonitor, FingerprintReview, Protocol } from '../lib/types';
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
  selfAccount?: boolean;
}

type TestTab = 'chat' | 'model' | 'image' | 'protocol';
type ChatMode = 'chat' | 'responses' | 'responses_ws' | 'anthropic' | 'gemini';
const SAMPLE_SLOTS = [0, 1, 2] as const;
const FINGERPRINT_PROTOCOLS = {
  chat: 'open_ai_chat', responses: 'open_ai_responses', anthropic: 'anthropic_messages', gemini: 'gemini_gen_ai',
} as const;
const fingerprintDate = (value: string) => new Date(value).toLocaleString('zh-CN', { timeZone: 'Asia/Shanghai', hour12: false });
type SampleResult = AccountTestResult | { pending: true; output_text?: string } | undefined;
type FingerprintScoreInput = { expected: string; outputs: Parameters<typeof scoreFingerprint>[1] };
type FingerprintResult =
  | { status: 'scoring' }
  | { status: 'insufficient' | 'error'; message: string }
  | { status: 'complete'; review: FingerprintReview };

const FINGERPRINT_VERDICT = {
  match: { label: '指纹一致', color: 'text-emerald-700 dark:text-emerald-300' },
  mismatch: { label: '指纹不一致', color: 'text-rose-600 dark:text-rose-400' },
  inconclusive: { label: '无法确认', color: 'text-amber-700 dark:text-amber-300' },
} satisfies Record<FingerprintReview['verdict'], { label: string; color: string }>;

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
  selfAccount = false,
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
  const [samplePrompts, setSamplePrompts] = useState(['', '', '']);
  const [sampleSystemPrompt, setSampleSystemPrompt] = useState('');
  const [sampleResults, setSampleResults] = useState<SampleResult[]>([]);
  const [source, setSource] = useState<'manual' | 'lm'>('lm');
  const [fingerprintCatalog, setFingerprintCatalog] = useState<FingerprintCatalog | null>(null);
  const [fingerprintError, setFingerprintError] = useState('');
  const [expectedModel, setExpectedModel] = useState('');
  const [monitor, setMonitor] = useState<FingerprintMonitor | null>(null);
  const [interval, setIntervalMinutes] = useState('60');
  const [monitorBusy, setMonitorBusy] = useState(false);
  const [fingerprintResult, setFingerprintResult] = useState<FingerprintResult | null>(null);
  const fingerprintScoreInput = useRef<FingerprintScoreInput | null>(null);
  const fingerprintBatch = useRef<{ model: string; expected: string; mode: ChatMode | 'image' | 'protocol' } | null>(null);
  const collectedSamples = useRef<(AccountTestResult | undefined)[]>([]);
  const runVersion = useRef(0);
  const sampleAbort = useRef<AbortController | null>(null);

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
    setSource('lm');
    setFingerprintCatalog(null);
    setFingerprintResult(null);
    fingerprintScoreInput.current = null;
    fingerprintBatch.current = null;
    setFingerprintError('');
    setExpectedModel(account.fingerprint_monitor?.settings.reference_model ?? '');
    setMonitor(account.fingerprint_monitor ?? null);
    setIntervalMinutes(String(account.fingerprint_monitor?.settings.interval_minutes ?? 60));
    collectedSamples.current = [];
    setPrompt('');
    setSamplePrompts(['', '', '']);
    setSampleSystemPrompt('');
    setSampleResults([]);
    setRunning(false);
    setCustomModel('');
    setSyncedModels(null);
    setChatProto(defaultChatMode(account));
    setTab(account.platform === 'image' ? 'image' : 'chat');
    setSelectedModel('');
    return () => {
      runVersion.current += 1;
      sampleAbort.current?.abort();
    };
  }, [open, account]);

  const preferredModel = tab === 'protocol' ? '' : modelChoices.find((model) => isImageModelId(model) === (tab === 'image')) ?? '';
  const effectiveModel = modelChoices.includes(selectedModel) ? selectedModel : preferredModel;

  const effectiveMode: ChatMode | 'image' | 'protocol' =
    tab === 'model' && chatProto === 'responses_ws'
      ? 'responses'
      : tab === 'chat' || tab === 'model' ? chatProto : tab;

  const testedModel = customModel.trim() || effectiveModel;
  const actualExpected = expectedModel || (fingerprintCatalog?.models.some((model) => model.id === testedModel) ? testedModel : '');
  const fingerprintProtocol = effectiveMode in FINGERPRINT_PROTOCOLS
    ? FINGERPRINT_PROTOCOLS[effectiveMode as keyof typeof FINGERPRINT_PROTOCOLS] : null;

  useEffect(() => {
    if (!open || tab !== 'model' || source !== 'lm' || fingerprintCatalog) return;
    const controller = new AbortController();
    setFingerprintError('');
    void getFingerprintCatalog(controller.signal).then((value) => {
      if (!controller.signal.aborted) setFingerprintCatalog(value);
    }).catch((error: Error) => {
      if (!controller.signal.aborted) setFingerprintError(normalizeErrorMessage(error.message));
    });
    return () => controller.abort();
  }, [open, tab, source, fingerprintCatalog]);

  const loadMonitorTarget = () => {
    if (!monitor) return;
    setCustomModel(monitor.settings.model);
    setExpectedModel(monitor.settings.reference_model);
    setChatProto((Object.keys(FINGERPRINT_PROTOCOLS) as (keyof typeof FINGERPRINT_PROTOCOLS)[])
      .find((mode) => FINGERPRINT_PROTOCOLS[mode] === monitor.settings.protocol) ?? 'chat');
  };

  const changeSource = (next: 'manual' | 'lm') => {
    if (running || next === source) return;
    setSource(next);
    setSampleResults([]);
    setFingerprintResult(null);
    fingerprintScoreInput.current = null;
    fingerprintBatch.current = null;
    collectedSamples.current = [];
    if (next === 'lm') loadMonitorTarget();
  };

  const saveMonitor = async (action: 'enable' | 'disable' | 'recover') => {
    if (!account || monitorBusy) return;
    if (action === 'enable' && (!testedModel || !actualExpected || !fingerprintProtocol)) return;
    setMonitorBusy(true);
    try {
      const data = await updateFingerprintMonitor(account.id, selfAccount, action,
        action === 'enable' && fingerprintProtocol ? {
          model: testedModel, reference_model: actualExpected, protocol: fingerprintProtocol,
          interval_minutes: Number(interval),
        } : undefined,
      );
      setMonitor(data.monitor);
      onProbed?.();
      onNotify?.('定时指纹检测设置已更新', 'success');
    } catch (error) {
      onNotify?.(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      setMonitorBusy(false);
    }
  };

  const handleCopyOutput = async (text: string) => {
    if (await copyTextToClipboard(text, () => onNotify?.('复制失败，请选中文本后手动复制', 'error'))) {
      onNotify?.('已复制回复', 'success');
    }
  };

  const scoreSamples = async (input: FingerprintScoreInput, controller: AbortController, version: number) => {
    const timeout = AbortSignal.timeout(30_000);
    setFingerprintResult({ status: 'scoring' });
    try {
      const review = await scoreFingerprint(input.expected, input.outputs, AbortSignal.any([controller.signal, timeout]));
      if (!Object.hasOwn(FINGERPRINT_VERDICT, review.verdict) || !Array.isArray(review.candidates)) {
        throw new Error('未收到有效的指纹鉴定结果');
      }
      if (version === runVersion.current) setFingerprintResult({ status: 'complete', review });
    } catch (error) {
      if (version === runVersion.current) setFingerprintResult({
        status: 'error',
        message: timeout.aborted ? '指纹鉴定请求超时' : normalizeErrorMessage((error as Error).message),
      });
    }
  };

  const retryFingerprintScore = async () => {
    const input = fingerprintScoreInput.current;
    if (!input || running) return;
    const version = ++runVersion.current;
    const controller = new AbortController();
    sampleAbort.current = controller;
    setRunning(true);
    try {
      await scoreSamples(input, controller, version);
    } finally {
      if (sampleAbort.current === controller) sampleAbort.current = null;
      if (version === runVersion.current) setRunning(false);
    }
  };

  const handleRunTest = async (retrySlot?: number) => {
    if (!account || running) return;
    const version = ++runVersion.current;
    const previousBatch = retrySlot !== undefined && source === 'lm' ? fingerprintBatch.current : null;
    const model = previousBatch?.model || testedModel || undefined;
    const mode = previousBatch?.mode ?? effectiveMode;
    const expected = previousBatch?.expected ?? actualExpected;
    setRunning(true);
    setResult(null);
    try {
      if (tab === 'model') {
        let batch = fingerprintCatalog;
        setFingerprintResult(null);
        fingerprintScoreInput.current = null;
        const controller = new AbortController();
        sampleAbort.current = controller;
        if (source === 'lm' && retrySlot === undefined) {
          fingerprintBatch.current = null;
          setSampleResults([]);
          collectedSamples.current = [];
          batch = await getFingerprintCatalog(controller.signal);
          if (version !== runVersion.current) return;
          setFingerprintCatalog(batch);
          if (!model || !batch.models.some((candidate) => candidate.id === expected)) {
            throw new Error('当前指纹库未收录期望模型，请重新选择期望指纹');
          }
          fingerprintBatch.current = { model, expected, mode };
        }
        const prompts = source === 'lm' ? batch?.challenges.map((challenge) => challenge.prompt) ?? [] :
          samplePrompts.map((text) => text.trim() ? text : '');
        if (retrySlot === undefined) collectedSamples.current = [];
        const pending: SampleResult = { pending: true };
        setSampleResults((previous) => prompts.map((text, index) =>
          retrySlot !== undefined && retrySlot !== index ? previous[index] : text ? pending : undefined,
        ));
        await Promise.all(prompts.map(async (text, index) => {
          if (!text || (retrySlot !== undefined && retrySlot !== index)) return;
          let sample: AccountTestResult;
          let output = '';
          const update = (next: SampleResult) => {
            if (version === runVersion.current) {
              setSampleResults((current) => current.map((item, slot) => slot === index ? next : item));
            }
          };
          try {
            sample = await testConnection(account.id, {
              mode,
              model,
              prompt: text,
              system_prompt: source === 'manual' && sampleSystemPrompt.trim() ? sampleSystemPrompt : undefined,
              model_sample: true,
              sample_expected_count: source === 'lm' ? batch?.challenges[index]?.expected_count : undefined,
            }, {
              signal: controller.signal,
              onDelta: (delta) => {
                output += delta;
                update({ pending: true, output_text: output });
              },
            });
          } catch (error) {
            sample = {
              ok: false,
              mode,
              latency_ms: 0,
              error: normalizeErrorMessage((error as Error).message),
              output_text: output || undefined,
            };
          }
          if (version === runVersion.current) collectedSamples.current[index] = sample;
          update(sample);
        }));
        if (source === 'lm' && batch && version === runVersion.current && expected) {
          const outputs = batch.challenges.flatMap((challenge, index) => {
            const sample = collectedSamples.current[index];
            return sample?.ok && sample.output_text?.trim()
              ? [{ text: sample.output_text, expected_count: challenge.expected_count }] : [];
          });
          if (outputs.length === 0) {
            setFingerprintResult({ status: 'insufficient', message: '没有完整的样本回复，请重试失败的样本。' });
          } else {
            const input = { expected, outputs };
            fingerprintScoreInput.current = input;
            await scoreSamples(input, controller, version);
          }
        }
        return;
      }
      const res = await testConnection(account.id, {
        mode: effectiveMode,
        model,
        prompt: prompt.trim() || undefined,
      });
      if (version !== runVersion.current) return;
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
      if (version !== runVersion.current) return;
      const msg = normalizeErrorMessage((e as Error).message);
      if (tab === 'model' && source === 'lm') {
        setFingerprintResult({ status: 'error', message: msg });
        return;
      }
      setResult({
        ok: false,
        mode: effectiveMode,
        latency_ms: 0,
        error: msg,
      });
    } finally {
      if (version === runVersion.current) {
        sampleAbort.current = null;
        setRunning(false);
      }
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
      description={`测试请求直接发往该${accountLabel}，上游可能计费。`}
      maxWidthClass={tab === 'model' ? 'max-w-6xl' : 'max-w-2xl'}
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
              className="flex-wrap [&>button]:basis-[40%] sm:[&>button]:basis-0"
              value={tab}
              onChange={(v) => {
                if (running) return;
                setTab(v as TestTab);
                if (v === 'model' && source === 'lm') loadMonitorTarget();
                setSelectedModel('');
                setResult(null);
              }}
              options={[
                { value: 'chat', label: '对话测试' },
                { value: 'model', label: '模型测试' },
                { value: 'image', label: '生图测试' },
                { value: 'protocol', label: '协议检测' },
              ]}
            />
          </div>

          {(tab === 'chat' || tab === 'model') && (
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
              ).filter((item) => tab !== 'model' || item.id !== 'responses_ws').map((item) => (
                <button
                  key={item.id}
                  type="button"
                  disabled={running}
                  onClick={() => setChatProto(item.id)}
                  className={`h-7 rounded-lg border px-2.5 text-[11px] font-medium transition ${
                    effectiveMode === item.id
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
                  disabled={running}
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

          {(tab === 'chat' || tab === 'image') && (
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

          {tab === 'model' && (
            <div className="space-y-3">
              <SegmentedControl layoutId="fingerprint-source" size="sm" value={source}
                onChange={(value) => changeSource(value as typeof source)}
                options={[{ value: 'lm', label: 'LM 自动取样' }, { value: 'manual', label: '手动样本' }]} />
              {source === 'lm' && (
                <div className="space-y-3 rounded-xl border border-neutral-200 p-3 dark:border-white/10">
                  <div className="grid gap-3 sm:grid-cols-2">
                    <div className="space-y-1.5">
                      <label className="block text-neutral-500">期望指纹</label>
                      <Select ariaLabel="期望指纹" size="sm" searchable value={actualExpected} onChange={setExpectedModel}
                        disabled={running || !fingerprintCatalog}
                        placeholder={fingerprintError ? '指纹库暂不可用' : fingerprintCatalog ? '选择期望模型' : '正在加载指纹库…'}
                        options={(fingerprintCatalog?.models ?? []).map((model) => ({
                          value: model.id, label: model.id, desc: model.display_name === model.id ? model.family : model.display_name,
                        }))} />
                    </div>
                    <div className="space-y-1.5">
                      <label htmlFor="fingerprint-interval" className="block text-neutral-500">定时检测间隔（分钟）</label>
                      <FormInput id="fingerprint-interval" type="number" min={30} max={1440} value={interval}
                        onChange={(event) => setIntervalMinutes(event.target.value)} className="input-field h-8 w-full" />
                    </div>
                  </div>
                  {fingerprintError && <p role="alert" className="text-rose-600 dark:text-rose-400">{fingerprintError}</p>}
                  {fingerprintCatalog && <p className="text-neutral-500">指纹库 {fingerprintDate(fingerprintCatalog.built_at)} · {fingerprintCatalog.models.length} 个模型</p>}
                  <div className="flex flex-wrap items-center gap-2">
                    <button type="button" className="btn-secondary h-8 px-2.5"
                      disabled={monitorBusy || !testedModel || !actualExpected || !fingerprintProtocol || !Number.isInteger(Number(interval)) || Number(interval) < 30 || Number(interval) > 1440}
                      onClick={() => void saveMonitor('enable')}>{monitor ? '更新定时检测' : '启用定时检测'}</button>
                    {monitor && <button type="button" disabled={monitorBusy} className="btn-secondary h-8 px-2.5" onClick={() => void saveMonitor('disable')}>关闭定时检测</button>}
                    {monitor?.paused_model && <button type="button" disabled={monitorBusy} className="btn-secondary h-8 px-2.5" onClick={() => void saveMonitor('recover')}>恢复模型调度</button>}
                  </div>
                  {monitor && <p className="wrap-anywhere text-neutral-500">
                    {monitor.settings.model} · 每 {monitor.settings.interval_minutes} 分钟 · 下次 {fingerprintDate(monitor.next_at)}
                  </p>}
                  {monitor?.last && <p className="wrap-anywhere text-neutral-500">
                    上次 {fingerprintDate(monitor.last.tested_at)} · {monitor.last.reason}
                    {monitor.paused_model && ` · 已暂停 ${monitor.paused_model}`}
                  </p>}
                </div>
              )}
              {source === 'manual' && <label className="block space-y-1.5 text-xs text-neutral-600 dark:text-neutral-300">
                <span>系统提示词（可选，三个样本共用）</span>
                <textarea
                  value={sampleSystemPrompt}
                  disabled={running}
                  onChange={(event) => {
                    setSampleSystemPrompt(event.target.value);
                    setSampleResults([]);
                  }}
                  rows={2}
                  className="input-field w-full resize-y p-2.5 text-xs"
                />
              </label>}
              {source === 'lm' && fingerprintResult && (
                <div aria-live="polite" className="space-y-1.5 rounded-xl border border-neutral-200 p-3 dark:border-white/10">
                  <h3 className="font-semibold text-neutral-900 dark:text-neutral-100">指纹鉴定结果</h3>
                  {fingerprintBatch.current && (
                    <p className="wrap-anywhere text-neutral-500">
                      {fingerprintBatch.current.model} · 期望 {fingerprintBatch.current.expected}
                    </p>
                  )}
                  {fingerprintResult.status === 'scoring' && (
                    <p className="flex items-center gap-1.5 text-neutral-500">
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />正在鉴定样本…
                    </p>
                  )}
                  {fingerprintResult.status === 'insufficient' && (
                    <p className="text-amber-700 dark:text-amber-300">无法确认 · {fingerprintResult.message}</p>
                  )}
                  {fingerprintResult.status === 'error' && (
                    <>
                      <p className="wrap-anywhere text-rose-600 dark:text-rose-400">{fingerprintResult.message}</p>
                      {fingerprintScoreInput.current && (
                        <button type="button" disabled={running} onClick={() => void retryFingerprintScore()} className="btn-secondary h-7 px-2 text-xs">
                          <RefreshCw className="h-3 w-3" />重试鉴定
                        </button>
                      )}
                    </>
                  )}
                  {fingerprintResult.status === 'complete' && (
                    <>
                      <p className={FINGERPRINT_VERDICT[fingerprintResult.review.verdict].color}>
                        <strong>{fingerprintResult.review.valid_samples < 3 && fingerprintResult.review.candidates.length > 0
                          ? '初步排名' : FINGERPRINT_VERDICT[fingerprintResult.review.verdict].label}</strong>
                        {' · '}有效样本 {fingerprintResult.review.valid_samples}/3
                      </p>
                      <p className="text-neutral-500">{fingerprintResult.review.reason}</p>
                      {fingerprintResult.review.candidates.map((candidate, index) => (
                        <div key={candidate.model} className="flex justify-between gap-3 text-neutral-500">
                          <span className="wrap-anywhere">{index + 1}. {candidate.model}</span>
                          {candidate.probability != null && <span>{(candidate.probability * 100).toFixed(1)}%</span>}
                        </div>
                      ))}
                    </>
                  )}
                </div>
              )}
              <div className="grid gap-3 md:grid-cols-3">
                {SAMPLE_SLOTS.map((index) => {
                  const sample = sampleResults[index];
                  const pending = sample && 'pending' in sample;
                  const outcome = sample && 'ok' in sample ? sample : undefined;
                  const output = sample?.output_text;
                  return (
                    <section key={index} className="min-w-0 space-y-3 rounded-xl border border-neutral-200 p-3 dark:border-white/10">
                      <div className="flex items-center justify-between gap-2">
                        <h3 className="font-semibold text-neutral-900 dark:text-neutral-100">样本 {index + 1}</h3>
                        <span className={outcome && !outcome.ok ? 'text-rose-600 dark:text-rose-400' : 'text-neutral-500 dark:text-neutral-400'}>
                          {pending ? '生成中…' : outcome ? (outcome.ok ? `${outcome.latency_ms} ms` : '失败') : '待测'}
                        </span>
                      </div>
                      {source === 'manual' ? <textarea
                        aria-label={`样本 ${index + 1} 提示词`}
                        placeholder="粘贴样本提示词"
                        value={samplePrompts[index]}
                        disabled={running}
                        onChange={(event) => {
                          const text = event.target.value;
                          setSamplePrompts((current) => current.map((value, slot) => slot === index ? text : value));
                          setSampleResults((current) => current.map((value, slot) => slot === index ? undefined : value));
                        }}
                        className="input-field min-h-32 w-full resize-y p-2.5 text-xs"
                      /> : (
                        <details className="text-neutral-500">
                          <summary className="cursor-pointer">查看挑战题</summary>
                          <p className="mt-2 whitespace-pre-wrap wrap-anywhere">{fingerprintCatalog?.challenges[index]?.prompt}</p>
                        </details>
                      )}
                      <div className="space-y-2 border-t border-neutral-200 pt-3 dark:border-white/10">
                        <div className="flex items-center justify-between gap-2 text-neutral-500 dark:text-neutral-400">
                          <span>回复</span>
                          {output && (
                            <button type="button" onClick={() => void handleCopyOutput(output)} className="inline-flex items-center gap-1 text-emerald-700 hover:underline dark:text-emerald-300">
                              <Copy className="h-3.5 w-3.5" />复制
                            </button>
                          )}
                        </div>
                        {outcome?.error && <p className="break-words text-rose-600 dark:text-rose-400">{outcome.error}</p>}
                        {outcome && !outcome.ok && (
                          <button type="button" disabled={running} onClick={() => void handleRunTest(index)} className="btn-secondary h-7 px-2 text-xs">
                            <RefreshCw className="h-3 w-3" />重试此样本
                          </button>
                        )}
                        {output && (
                          <div className="max-h-56 overflow-y-auto whitespace-pre-wrap break-words rounded-lg bg-neutral-100 p-2.5 text-neutral-800 dark:bg-white/5 dark:text-neutral-100">
                            {output}
                          </div>
                        )}
                      </div>
                    </section>
                  );
                })}
              </div>
            </div>
          )}

          {/* Run Action */}
          <div className="flex items-center justify-end gap-2">
            <button type="button" onClick={onClose} className="btn-secondary h-9 px-4 text-xs">
              关闭
            </button>
            <button
              type="button"
              disabled={running || (tab === 'model' && (source === 'lm'
                ? !testedModel || !actualExpected || !fingerprintCatalog
                : !samplePrompts.some((text) => text.trim())))}
              onClick={() => void handleRunTest()}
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
                  <span>{tab === 'model' ? '并发测试' : '立即发送测试'}</span>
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
                  <div className="mb-1 flex items-center justify-between gap-2 text-[10px] font-medium text-neutral-400">
                    <span>回复</span>
                    <button type="button" onClick={() => void handleCopyOutput(result.output_text!)} className="inline-flex items-center gap-1 text-emerald-700 hover:underline dark:text-emerald-300">
                      <Copy className="h-3.5 w-3.5" />复制
                    </button>
                  </div>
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
                        {proto === 'open_ai_responses' && result.responses_via_chat ? (
                          <ResponsesFallbackBadge reason={st && 'reason' in st ? st.reason : undefined} />
                        ) : supported ? (
                          <span className="rounded bg-emerald-500/12 px-2 py-0.5 text-[10px] font-semibold text-emerald-600 dark:text-emerald-300">
                            支持直通
                          </span>
                        ) : st?.status === 'inconclusive' ? (
                          <Tooltip content={st.reason}>
                            <span className="text-[10px] text-amber-600 dark:text-amber-400">验证异常</span>
                          </Tooltip>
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
