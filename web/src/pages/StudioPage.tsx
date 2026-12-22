import { copyTextToClipboard } from '../lib/clipboard';
import {
  AlertCircle,
  ArrowRight,
  Bot,
  Check,
  CheckSquare,
  ChevronDown,
  Copy,
  Download,
  ImagePlus,
  KeyRound,
  Link2,
  Loader2,
  Maximize2,
  Pencil,
  Plus,
  RefreshCw,
  Repeat2,
  RotateCcw,
  Search,
  Send,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Star,
  Trash2,
  Upload,
  User,
  X,
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { MarkdownRenderer } from '../components/MarkdownRenderer';
import { ModelIcon } from '../components/ModelIcon';
import { Dialog } from '../components/ui/Dialog';
import { SafeImage } from '../components/ui/SafeImage';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select, type SelectOption } from '../components/ui/Select';
import { Tooltip } from '../components/ui/Tooltip';
import {
  ackStudioJob,
  callStudioAgentChat,
  createStudioJob,
  estimateStudioImage,
  createUserKey,
  getPublicCatalog,
  getSessionToken,
  getStudioApiKey,
  getUserApiKey,
  listPlatformModels,
  listStudioJobs,
  listUserKeys,
  normalizeErrorMessage,
  setStudioApiKey,
  type StudioAgentQuestion,
  type StudioAgentTaskSpec,
  type StudioImageEstimate,
  type StudioImageEstimateInput,
} from '../lib/api';
import { formatCnyShort, formatDuration } from '../lib/format';
import {
  SIZE_RATIOS,
  SIZE_TIERS,
  calculateImageSize,
  formatSizeBadge,
  isImageModelId,
  normalizeImageSize,
  resolveImageCapabilities,
  type SizeRatio,
  type SizeTier,
} from '../lib/imageCapabilities';
import {
  deleteStudioWork,
  listStudioAgentReferences,
  listStudioWorks,
  restoreStudioWorks,
  saveStudioAgentReferences,
  saveStudioWork,
  toggleStudioWorkFavorite,
  type StudioAgentReference,
  type StudioWorkItem,
  type StudioWorkRefImage,
} from '../lib/studioDb';
import type { StudioJobRecord } from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';

interface ToastAction {
  label: string;
  onClick: () => void | Promise<void>;
}

interface Props {
  notify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
  onNavigate: (to: string) => void;
}

interface AgentMessage {
  id: string;
  role: 'user' | 'assistant';
  content: string;
  questions?: StudioAgentQuestion[];
  questionIntro?: string;
  tasks?: AgentImageTask[];
  plan?: 'pending' | 'cancelled';
  taskReferenceIds?: string[];
  jobIds?: string[];
  referenceIds?: string[];
  answersSubmitted?: boolean;
  selectedAnswers?: Record<string, string[]>;
  customAnswers?: Record<string, string>;
  loading?: boolean;
}

type AgentImageTask = StudioAgentTaskSpec & {
  moderation?: string;
  thinking_level?: string;
};

function useStudioEstimates(apiKey: string, inputs: StudioImageEstimateInput[]) {
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<{
    apiKey: string;
    request: string;
    attempt: number;
    values?: StudioImageEstimate[];
    error?: string;
  }>();
  const request = JSON.stringify(inputs);
  const active = !!apiKey && request !== '[]';
  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      const items = JSON.parse(request) as StudioImageEstimateInput[];
      Promise.all(items.map((item) => estimateStudioImage(apiKey, item, controller.signal)))
        .then((values) => {
          if (!controller.signal.aborted) setState({ apiKey, request, attempt, values });
        }, (err: Error) => {
          if (!controller.signal.aborted) setState({ apiKey, request, attempt, error: normalizeErrorMessage(err.message) });
        });
    }, 250);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [active, apiKey, request, attempt]);

  const current = active && state?.apiKey === apiKey && state.request === request && state.attempt === attempt ? state : undefined;
  return { pending: active && !current, values: current?.values, error: current?.error, retry: () => setAttempt((n) => n + 1) };
}

function StudioEstimateLabel({ quote }: { quote: ReturnType<typeof useStudioEstimates> }) {
  const values = quote.values;
  const hasVariableCost = values?.some((value) => value.token_usage_extra);
  const hasKnownCost = values?.some((value) => value.estimated_nano_cny !== null);
  const total = values?.reduce((sum, value) => sum + (value.estimated_nano_cny ?? 0), 0) ?? 0;
  const selfAccount = values?.some((value) => value.may_use_self_account);
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px]" aria-live="polite">
      <span className="shrink-0 text-neutral-500 dark:text-neutral-400">预计费用</span>
      {quote.pending ? <Loader2 className="h-3 w-3 animate-spin text-neutral-400" aria-label="正在计算费用" />
        : quote.error ? (
          <>
            <span className="text-amber-700 dark:text-amber-300">{quote.error}</span>
            <button type="button" className="underline" onClick={quote.retry}>重新估价</button>
          </>
        ) : (
          <span className="font-mono-num text-xs font-semibold text-neutral-900 dark:text-neutral-50">
            {hasKnownCost ? formatCnyShort(total) : values ? '按实际用量计费' : '—'}
            {hasKnownCost && hasVariableCost ? ' + 实际 Token 费用' : ''}
          </span>
        )}
      {selfAccount && <span className="text-neutral-500 dark:text-neutral-400">走自建账号时平台不扣费</span>}
    </div>
  );
}

function AgentImageConfirmation({ apiKey, tasks, referenceCount, submitting, anotherPlanSubmitting, onConfirm, onCancel }: {
  apiKey: string;
  tasks: AgentImageTask[];
  referenceCount: number;
  submitting: boolean;
  anotherPlanSubmitting: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const quote = useStudioEstimates(apiKey, tasks.map((task) => ({
    model: task.model ?? '', size: task.size ?? '1024x1024', quality: task.quality ?? 'high',
    n: task.n ?? 1, reference_image_count: referenceCount,
  })));
  const count = tasks.reduce((sum, task) => sum + (task.n ?? 1), 0);
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-emerald-500/20 bg-emerald-500/5 p-3">
      <div className="space-y-1">
        <div className="font-medium text-neutral-800 dark:text-neutral-200">待确认 · {count} 张图{referenceCount > 0 ? ` · ${referenceCount} 张参考图` : ''}</div>
        <StudioEstimateLabel quote={quote} />
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="btn-secondary h-8 px-2.5 text-[11px]" disabled={submitting} onClick={onCancel}>取消方案</button>
        <button type="button" className="btn-primary h-8 px-2.5 text-[11px]" disabled={submitting || anotherPlanSubmitting || !quote.values} onClick={onConfirm}>
          {submitting ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
          {submitting ? '正在提交' : '确认生成'}
        </button>
      </div>
    </div>
  );
}

interface StudioReferenceImage {
  id: string;
  name: string;
  src: string;
  sourceType: 'upload' | 'paste' | 'drop' | 'url' | 'gallery';
}

type PendingStudioJob = StudioJobRecord & { startedAtMonotonic: number };

const COUNT_OPTIONS = [
  { value: '1', label: '1' },
  { value: '2', label: '2' },
  { value: '4', label: '4' },
];

const BACKGROUND_LABELS: Record<string, string> = {
  auto: '自动',
  transparent: '透明',
  opaque: '不透明',
};

function sizeToRatio(size: string): string {
  if (!size || size === 'auto') return 'auto';
  const parts = size.toLowerCase().split('x').map(Number);
  if (parts.length !== 2 || !Number.isFinite(parts[0]) || !Number.isFinite(parts[1]) || parts[1] === 0) {
    return '1:1';
  }
  const [w, h] = parts;
  const known: Array<[number, string]> = [
    [1, '1:1'],
    [3 / 2, '3:2'],
    [2 / 3, '2:3'],
    [16 / 9, '16:9'],
    [9 / 16, '9:16'],
    [4 / 3, '4:3'],
    [3 / 4, '3:4'],
    [21 / 9, '21:9'],
  ];
  const ratioVal = w / h;
  for (const [target, label] of known) {
    if (Math.abs(ratioVal - target) < 0.04) return label;
  }
  const gcd = (a: number, b: number): number => (b === 0 ? a : gcd(b, a % b));
  const g = gcd(Math.round(w), Math.round(h));
  return `${Math.round(w / g)}:${Math.round(h / g)}`;
}

const STUDIO_AGENT_STORAGE_KEY = 'refract_studio_agent_state_v1';
const STUDIO_MODELS_STORAGE_KEY = 'refract_studio_models_v1';
const MAX_AGENT_MESSAGES = 40;

type StudioModelChoices = {
  gallery?: string;
  agentImage?: string;
  agentChat?: string;
};

function readStudioModelChoices(): StudioModelChoices {
  try {
    const saved = JSON.parse(window.localStorage.getItem(STUDIO_MODELS_STORAGE_KEY) ?? '{}');
    return {
      gallery: typeof saved?.gallery === 'string' ? saved.gallery : undefined,
      agentImage: typeof saved?.agentImage === 'string' ? saved.agentImage : undefined,
      agentChat: typeof saved?.agentChat === 'string' ? saved.agentChat : undefined,
    };
  } catch {
    return {};
  }
}

function availableStudioModel(options: SelectOption[], preferred?: string) {
  return options.find((option) => option.value === preferred)?.value ?? options[0]?.value ?? '';
}

const DEFAULT_AGENT_WELCOME: AgentMessage = {
  id: 'welcome',
  role: 'assistant',
  content:
    '你好！我是对话生图助手。你可以直接描述画面灵感或上传/拖入参考图；需求宽泛时我会先发出选择题。方案准备好后，你可以查看生图参数和预计费用，再确认提交。',
};

function StudioReferencePreviews({ images, label, onPreview }: {
  images: StudioWorkRefImage[];
  label: string;
  onPreview: (image: StudioWorkRefImage) => void;
}) {
  if (!images.length) return null;
  return (
    <div className="space-y-1.5">
      <div className="text-[11px] font-medium opacity-75">{label}</div>
      <div className="flex flex-wrap gap-1.5">
        {images.map((image, index) => (
          <Tooltip key={index} content={image.name}>
            <button
              type="button"
              aria-label={`查看参考图 ${index + 1}，${image.name}`}
              onClick={() => onPreview(image)}
              className="relative h-14 w-14 overflow-hidden rounded-lg border border-black/10 bg-neutral-100 dark:border-white/10 dark:bg-black/25"
            >
              <SafeImage src={image.src} alt={image.name} fallbackSize="xs" className="h-full w-full object-cover" />
              <span className="pointer-events-none absolute bottom-0.5 left-0.5 rounded bg-black/75 px-1 text-[9px] text-white">
                图{index + 1}
              </span>
            </button>
          </Tooltip>
        ))}
      </div>
    </div>
  );
}

function readPersistedStudioState(): {
  tab: 'gallery' | 'agent';
  agentInput: string;
  agentMessages: AgentMessage[];
} {
  try {
    const raw = window.localStorage.getItem(STUDIO_AGENT_STORAGE_KEY);
    if (!raw) {
      return { tab: 'gallery', agentInput: '', agentMessages: [DEFAULT_AGENT_WELCOME] };
    }
    const parsed = JSON.parse(raw) as {
      tab?: string;
      agentInput?: string;
      agentMessages?: AgentMessage[];
    };
    const msgs =
      Array.isArray(parsed.agentMessages) && parsed.agentMessages.length > 0
        ? parsed.agentMessages.map((m) => ({ ...m, loading: false }))
        : [DEFAULT_AGENT_WELCOME];
    return {
      tab: parsed.tab === 'agent' ? 'agent' : 'gallery',
      agentInput: typeof parsed.agentInput === 'string' ? parsed.agentInput : '',
      agentMessages: msgs,
    };
  } catch {
    return { tab: 'gallery', agentInput: '', agentMessages: [DEFAULT_AGENT_WELCOME] };
  }
}

export function StudioPage({ notify }: Props) {
  const persistedInit = useMemo(() => readPersistedStudioState(), []);
  const [studioKey, setStudioKeyState] = useState('');
  const [checkingKey, setCheckingKey] = useState(true);
  const [keyCheckError, setKeyCheckError] = useState('');
  const [keyCheckAttempt, setKeyCheckAttempt] = useState(0);
  const [authorizingKey, setAuthorizingKey] = useState(false);

  const [tab, setTab] = useState<'gallery' | 'agent'>(persistedInit.tab);
  const [works, setWorks] = useState<StudioWorkItem[]>([]);
  const [pendingJobs, setPendingJobs] = useState<PendingStudioJob[]>([]);
  const [nowTick, setNowTick] = useState(() => performance.now());
  const [loadingWorks, setLoadingWorks] = useState(true);
  const ackingJobIdsRef = useRef<Set<string>>(new Set());

  const [imageModelOptions, setImageModelOptions] = useState<SelectOption[]>([]);
  const [imagePolicies, setImagePolicies] = useState<Record<string, { tiers?: SizeTier[]; operation?: 'generate' | 'edit' }>>({});
  const [agentModelOptions, setAgentModelOptions] = useState<SelectOption[]>([]);
  const [loadingModels, setLoadingModels] = useState(false);
  const modelRequestRef = useRef(0);
  const [modelChoices, setModelChoices] = useState(readStudioModelChoices);
  const model = availableStudioModel(imageModelOptions, modelChoices.gallery);
  const agentImageModel = availableStudioModel(imageModelOptions, modelChoices.agentImage);
  const agentModel = availableStudioModel(agentModelOptions, modelChoices.agentChat);

  function selectModel(choice: keyof StudioModelChoices, value: string) {
    setModelChoices((previous) => ({ ...previous, [choice]: value }));
  }

  useEffect(() => {
    try {
      window.localStorage.setItem(STUDIO_MODELS_STORAGE_KEY, JSON.stringify(modelChoices));
    } catch {
      // The current choice is still available when browser storage is disabled.
    }
  }, [modelChoices]);

  // Filters
  const [onlyFav, setOnlyFav] = useState(false);
  const [filterModel, setFilterModel] = useState('all');
  const [searchQuery, setSearchQuery] = useState('');

  // Composer state (aligned with CookSleep/gpt_image_playground)
  const [sizeMode, setSizeMode] = useState<'auto' | 'tier_ratio' | 'custom'>('tier_ratio');
  const [sizeTier, setSizeTier] = useState<SizeTier>('1K');
  const [sizeRatio, setSizeRatio] = useState<SizeRatio>('1:1');
  const [customWidth, setCustomWidth] = useState('1024');
  const [customHeight, setCustomHeight] = useState('1024');
  const [size, setSize] = useState('1024x1024');
  const [sizeModalOpen, setSizeModalOpen] = useState(false);

  const [quality, setQuality] = useState('high');
  const [complexity, setComplexity] = useState('auto');
  const [count, setCount] = useState('1');
  const [outputFormat, setOutputFormat] = useState('png');
  const [bgMode, setBgMode] = useState('auto');
  const [moderation, setModeration] = useState('low');
  const [thinkingLevel, setThinkingLevel] = useState('auto');
  const [showMoreOpts, setShowMoreOpts] = useState(false);
  const [prompt, setPrompt] = useState('');
  const [refImages, setRefImages] = useState<StudioReferenceImage[]>([]);
  const [readingReferenceBatches, setReadingReferenceBatches] = useState(0);
  const [dragActive, setDragActive] = useState(false);
  const [addRefMenuOpen, setAddRefMenuOpen] = useState(false);
  const [urlModalOpen, setUrlModalOpen] = useState(false);
  const [refUrlInput, setRefUrlInput] = useState('');
  const [mentionState, setMentionState] = useState<{
    start: number;
    end: number;
    query: string;
  } | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);
  const [generating, setGenerating] = useState(false);
  const retryingWorks = useRef(new Set<string>());

  // Batch selection (long-press + marquee drag-box) + detail modal states
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const [batchMode, setBatchMode] = useState(false);
  const [selectedWorkIds, setSelectedWorkIds] = useState<string[]>([]);
  const [marquee, setMarquee] = useState<{
    startX: number;
    startY: number;
    curX: number;
    curY: number;
  } | null>(null);
  const [lightboxWork, setLightboxWork] = useState<StudioWorkItem | null>(null);
  const [copiedPrompt, setCopiedPrompt] = useState(false);
  const galleryAreaRef = useRef<HTMLDivElement | null>(null);
  const longPressTimerRef = useRef<number | null>(null);
  const longPressOriginRef = useRef<{ x: number; y: number } | null>(null);
  const suppressCardClickRef = useRef(false);

  // Agent state (persisted across page refresh)
  const [agentInput, setAgentInput] = useState(persistedInit.agentInput);
  const [agentSending, setAgentSending] = useState(false);
  const [submittingPlanId, setSubmittingPlanId] = useState<string | null>(null);
  const submittingPlan = useRef(false);
  const [agentDragActive, setAgentDragActive] = useState(false);
  const [agentMessages, setAgentMessages] = useState<AgentMessage[]>(persistedInit.agentMessages);
  const [agentReferences, setAgentReferences] = useState<Record<string, StudioWorkRefImage>>({});
  const [previewReference, setPreviewReference] = useState<StudioWorkRefImage | null>(null);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const agentBottomRef = useRef<HTMLDivElement | null>(null);
  const moreOptsRef = useRef<HTMLDivElement | null>(null);
  const addRefMenuRef = useRef<HTMLDivElement | null>(null);
  const dragCounterRef = useRef(0);
  const agentDragCounterRef = useRef(0);

  useEffect(() => {
    try {
      const compactMsgs = agentMessages.slice(-MAX_AGENT_MESSAGES).map((m) => ({ ...m, loading: false }));
      window.localStorage.setItem(
        STUDIO_AGENT_STORAGE_KEY,
        JSON.stringify({
          tab,
          agentInput,
          agentMessages: compactMsgs,
        }),
      );
    } catch {
      // ignore storage quota errors
    }
  }, [tab, agentInput, agentMessages]);

  useEffect(() => {
    let active = true;
    const ids = [...new Set(persistedInit.agentMessages.flatMap((message) => [...(message.referenceIds ?? []), ...(message.taskReferenceIds ?? [])]))];
    void listStudioAgentReferences(ids).then((images) => {
      if (!active) return;
      setAgentReferences((current) => ({
        ...Object.fromEntries(images.map(({ id, name, src }) => [id, { name, src }])),
        ...current,
      }));
    }).catch(() => {});
    return () => { active = false; };
  }, [persistedInit]);

  const activeImageModel = tab === 'agent' ? agentImageModel : model;
  const caps = useMemo(() => resolveImageCapabilities(activeImageModel), [activeImageModel]);
  const imagePolicy = imagePolicies[activeImageModel];
  const availableSizeTiers = imagePolicy?.tiers ?? SIZE_TIERS;

  useEffect(() => {
    if (availableSizeTiers.includes(sizeTier) && !(imagePolicy?.tiers && sizeMode === 'auto')) return;
    const nextTier = availableSizeTiers[0];
    if (!nextTier) return;
    setSizeMode('tier_ratio');
    setSizeTier(nextTier);
    setSize(calculateImageSize(nextTier, sizeRatio).size);
  }, [availableSizeTiers, imagePolicy, sizeMode, sizeRatio, sizeTier]);

  const effectiveSize = sizeMode === 'auto' ? 'auto' : size;
  const effectiveAspectRatio = useMemo(() => {
    if (sizeMode === 'auto') return undefined;
    if (sizeMode === 'tier_ratio') return sizeRatio;
    return sizeToRatio(size);
  }, [sizeMode, sizeRatio, size]);

  const galleryQuote = useStudioEstimates(studioKey, tab === 'gallery' && model && !checkingKey ? [{
    model, size: effectiveSize, quality, n: Number(count) || 1, reference_image_count: refImages.length,
  }] : []);

  const normalizedCustomPreview = useMemo(() => {
    const w = Number(customWidth);
    const h = Number(customHeight);
    return normalizeImageSize(Number.isFinite(w) ? w : 1024, Number.isFinite(h) ? h : 1024);
  }, [customWidth, customHeight]);

  const loadGallery = useCallback(async () => {
    setLoadingWorks(true);
    try {
      const items = await listStudioWorks();
      setWorks(items);
    } catch (e) {
      notify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setLoadingWorks(false);
    }
  }, [notify]);

  const syncServerJobs = useCallback(async () => {
    try {
      const requestedAt = performance.now();
      const allJobs = await listStudioJobs();
      const receivedAt = performance.now();
      const stillPending = allJobs.filter((j) => j.status === 'pending');
      const finished = allJobs.filter((j) => j.status === 'completed' || j.status === 'failed');
      setNowTick(receivedAt);
      setPendingJobs((previous) => {
        const known = new Map(previous.map((job) => [job.id, job]));
        const seenIds = new Set(allJobs.map((job) => job.id));
        const pending = stillPending.map((job) => {
          const existing = known.get(job.id)?.startedAtMonotonic;
          const startedAt = job.elapsed_ms === undefined ? receivedAt : receivedAt - job.elapsed_ms;
          return { ...job, startedAtMonotonic: Math.min(existing ?? startedAt, startedAt) };
        });
        return [
          ...previous.filter((job) => job.startedAtMonotonic >= requestedAt && !seenIds.has(job.id)),
          ...pending,
        ];
      });

      if (finished.length === 0) return;

      let harvestedCount = 0;
      let completedImgCount = 0;
      let failedCount = 0;

      for (const job of finished) {
        if (ackingJobIdsRef.current.has(job.id)) continue;
        ackingJobIdsRef.current.add(job.id);
        try {
          const baseTime = Date.parse(job.completed_at || job.created_at) || Date.now();
          if (job.status === 'completed' && job.images.length > 0) {
            for (let idx = 0; idx < job.images.length; idx += 1) {
              const workItem: StudioWorkItem = {
                id: `${job.id}-${idx}`,
                prompt: job.prompt,
                refinedPrompt: job.revised_prompt || undefined,
                model: job.model,
                size: job.size,
                quality: job.quality,
                complexity: job.complexity || undefined,
                aspectRatio: job.aspect_ratio || sizeToRatio(job.size),
                outputFormat: job.output_format || undefined,
                background: job.background || undefined,
                moderation: job.moderation || undefined,
                resolution: job.resolution || undefined,
                thinkingLevel: job.thinking_level || undefined,
                favorite: false,
                source: job.source === 'agent' ? 'agent' : 'studio',
                status: 'completed',
                referenceImages: job.reference_images,
                imageDataUrl: job.images[idx],
                keyName: job.key_name || '创作工作台专用 Key',
                latencyMs: job.latency_ms,
                createdAt: new Date(baseTime + idx).toISOString(),
              };
              await saveStudioWork(workItem);
              completedImgCount += 1;
            }
          } else {
            const failedWork: StudioWorkItem = {
              id: `${job.id}-err`,
              prompt: job.prompt,
              model: job.model,
              size: job.size,
              quality: job.quality,
              complexity: job.complexity || undefined,
              aspectRatio: job.aspect_ratio || sizeToRatio(job.size),
              outputFormat: job.output_format || undefined,
              background: job.background || undefined,
              moderation: job.moderation || undefined,
              resolution: job.resolution || undefined,
              thinkingLevel: job.thinking_level || undefined,
              favorite: false,
              source: job.source === 'agent' ? 'agent' : 'studio',
              status: 'failed',
              errorMessage: normalizeErrorMessage(job.error || '图像生成失败，请重试'),
              requestedCount: job.n,
              referenceImages: job.reference_images,
              imageDataUrl: '',
              keyName: job.key_name || '创作工作台专用 Key',
              latencyMs: job.latency_ms,
              createdAt: new Date(baseTime).toISOString(),
            };
            await saveStudioWork(failedWork);
            failedCount += 1;
          }
          await ackStudioJob(job.id);
          harvestedCount += 1;
        } finally {
          ackingJobIdsRef.current.delete(job.id);
        }
      }

      if (harvestedCount > 0) {
        const items = await listStudioWorks();
        setWorks(items);
        if (completedImgCount > 0) {
          notify(`已获取 ${completedImgCount} 张新生成作品并保存至画廊`, 'success');
        }
        if (failedCount > 0 && completedImgCount === 0) {
          notify(`${failedCount} 项生图任务返回失败，可在画廊卡片直接点击「重试」`, 'error');
        }
      }
    } catch {
      // Transient polling errors are ignored and retried on next tick
    }
  }, [notify]);

  const trackSubmittedJob = useCallback((job: StudioJobRecord) => {
    const receivedAt = performance.now();
    setNowTick(receivedAt);
    setPendingJobs((previous) => [
      { ...job, startedAtMonotonic: receivedAt - (job.elapsed_ms ?? 0) },
      ...previous.filter((item) => item.id !== job.id),
    ]);
  }, []);

  const refreshPlatformModels = useCallback(
    async (explicitKey?: string, silent = true) => {
      const request = ++modelRequestRef.current;
      setLoadingModels(true);
      try {
        const keyToUse = (explicitKey ?? studioKey) || getUserApiKey();
        const sessionTok = getSessionToken();
        const [catalogRes, v1Res] = await Promise.allSettled([
          getPublicCatalog(!silent),
          keyToUse || sessionTok ? listPlatformModels(keyToUse || sessionTok) : Promise.resolve([]),
        ]);
        if (request !== modelRequestRef.current) return;

        if (v1Res.status === 'rejected') throw v1Res.reason;
        const catalogModels = catalogRes.status === 'fulfilled' ? catalogRes.value.models : [];
        const catalogGroups = catalogRes.status === 'fulfilled' ? catalogRes.value.groups : [];
        const gatewayModels = v1Res.value;

        const categoryMap = new Map<string, string>();
        const policies: typeof imagePolicies = {};
        for (const item of catalogModels) {
          categoryMap.set(item.model_id, item.category);
          const mode = item.rule.mode;
          const image = mode.mode === 'per_image' ? mode : mode.mode === 'hybrid' ? mode.image : undefined;
          if (image && (image.strict_resolution || image.image_operation)) {
            const tiers = image.strict_resolution
              ? SIZE_TIERS.filter((tier) => image.tier_overrides?.[tier.toLowerCase()] != null || image.tier_overrides?.[tier] != null)
              : undefined;
            for (const id of [item.model_id, ...(item.rule.model_aliases ?? [])]) {
              policies[id] = { tiers, operation: image.image_operation };
            }
          }
          for (const alias of item.rule?.model_aliases ?? []) {
            if (alias) categoryMap.set(alias, item.category);
          }
        }
        if (catalogRes.status === 'fulfilled') setImagePolicies(policies);

        const allIds: string[] = [];
        const seen = new Set<string>();
        for (const item of gatewayModels) {
          if (item.category) categoryMap.set(item.id, item.category);
          if (item.id && !seen.has(item.id)) {
            seen.add(item.id);
            allIds.push(item.id);
          }
        }
        // Fallback: first collect group available_models, then catalog main model_id + aliases
        if (allIds.length === 0 && !keyToUse && !sessionTok) {
          for (const grp of catalogGroups) {
            for (const mId of grp.available_models ?? []) {
              if (mId && !seen.has(mId)) {
                seen.add(mId);
                allIds.push(mId);
              }
            }
          }
        }
        if (allIds.length === 0 && !keyToUse && !sessionTok) {
          for (const item of catalogModels) {
            if (item.model_id && !seen.has(item.model_id)) {
              seen.add(item.model_id);
              allIds.push(item.model_id);
            }
            for (const alias of item.rule?.model_aliases ?? []) {
              if (alias && !seen.has(alias)) {
                seen.add(alias);
                allIds.push(alias);
              }
            }
          }
        }

        const imgList: SelectOption[] = allIds
          .filter((id) => isImageModelId(id, categoryMap.get(id)))
          .map((id) => ({ value: id, label: id, icon: <ModelIcon model={id} size={14} /> }));

        const chatList: SelectOption[] = allIds
          .filter((id) => {
            const cat = categoryMap.get(id);
            if (cat === 'chat') return true;
            return !isImageModelId(id, cat);
          })
          .map((id) => ({ value: id, label: id, icon: <ModelIcon model={id} size={14} /> }));

        setImageModelOptions(imgList);
        setAgentModelOptions(chatList);

        if (!silent) {
          notify(`已同步平台模型：图像 ${imgList.length} 个，对话 ${chatList.length} 个`, 'success');
        }
      } catch (e) {
        if (!silent && request === modelRequestRef.current) {
          notify(normalizeErrorMessage((e as Error).message), 'error');
        }
      } finally {
        if (request === modelRequestRef.current) setLoadingModels(false);
      }
    },
    [notify, studioKey],
  );

  // Sync parameters when switching model capabilities
  useEffect(() => {
    if (!caps.qualities.includes(quality)) {
      setQuality(caps.qualities[0] ?? 'auto');
    }
    if (caps.supportsComplexity && !caps.complexities.includes(complexity)) {
      setComplexity(caps.complexities[0] ?? 'auto');
    }
    if (!caps.outputFormats.includes(outputFormat)) {
      setOutputFormat(caps.outputFormats[0] ?? 'png');
    }
    if (caps.supportsBackground && !caps.backgrounds.includes(bgMode)) {
      setBgMode(caps.backgrounds[0] ?? 'auto');
    }
    if (caps.supportsModeration && !caps.moderations.includes(moderation)) {
      setModeration(caps.moderations[0] ?? 'auto');
    }
    if (caps.supportsThinkingLevel && !caps.thinkingLevels.includes(thinkingLevel)) {
      setThinkingLevel(caps.thinkingLevels[0] ?? 'auto');
    }
  }, [caps, quality, complexity, outputFormat, bgMode, moderation, thinkingLevel]);

  // Close More popover when clicking outside
  useEffect(() => {
    if (!showMoreOpts) return;
    const onDown = (e: MouseEvent) => {
      if (moreOptsRef.current && !moreOptsRef.current.contains(e.target as Node)) {
        setShowMoreOpts(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [showMoreOpts]);

  // Validate stored studio key against user's active keys
  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const stored = getStudioApiKey();
        const { items } = await listUserKeys();
        if (!active) return;
        const exactMatch = stored ? items.find((k) => !k.reward_key && k.active && k.raw_key === stored) : undefined;
        const namedMatch = items.find((k) => !k.reward_key && k.active && k.raw_key && k.name === '创作工作台专用 Key');
        const verifiedKey = (exactMatch ?? namedMatch)?.raw_key ?? '';
        if (verifiedKey !== stored) setStudioApiKey(verifiedKey);
        setStudioKeyState(verifiedKey);
      } catch (error) {
        if (active) setKeyCheckError(normalizeErrorMessage((error as Error).message));
      } finally {
        if (active) setCheckingKey(false);
      }
    })();

    return () => {
      active = false;
    };
  }, [keyCheckAttempt]);

  const hasStudioAccess = Boolean(studioKey);
  useEffect(() => {
    if (!hasStudioAccess) return;
    void loadGallery();
    void syncServerJobs();
  }, [hasStudioAccess, loadGallery, syncServerJobs]);

  useEffect(() => {
    if (pendingJobs.length === 0) return;
    const pollTimer = window.setInterval(() => {
      void syncServerJobs();
    }, 2000);
    const tickTimer = window.setInterval(() => {
      setNowTick(performance.now());
    }, 1000);
    return () => {
      window.clearInterval(pollTimer);
      window.clearInterval(tickTimer);
    };
  }, [pendingJobs.length, syncServerJobs]);

  useEffect(() => {
    void refreshPlatformModels(studioKey, true);
  }, [studioKey, refreshPlatformModels]);

  useEffect(() => {
    if (!pendingDeleteId) return;
    const t = window.setTimeout(() => setPendingDeleteId(null), 3000);
    return () => window.clearTimeout(t);
  }, [pendingDeleteId]);

  const lastAgentMessage = agentMessages.at(-1);
  useEffect(() => {
    const conversation = agentBottomRef.current?.parentElement;
    conversation?.scrollTo({ top: conversation.scrollHeight, behavior: 'smooth' });
  }, [tab, agentMessages.length, lastAgentMessage?.loading, lastAgentMessage?.jobIds?.length]);

  const handleConsentCreateKey = async () => {
    setAuthorizingKey(true);
    try {
      const { groups } = await listUserKeys().catch(() => ({ groups: [] }));
      const defaultSlug = groups[0]?.slug || 'openai';
      const created = await createUserKey({
        name: '创作工作台专用 Key',
        group_slug: defaultSlug,
        routing_mode: 'auto_best_value',
      });
      setStudioApiKey(created.raw_key);
      setStudioKeyState(created.raw_key);
      notify('已为您授权并创建「创作工作台专用 Key」', 'success');
    } catch (e) {
      notify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setAuthorizingKey(false);
    }
  };

  const handleGenerate = async () => {
    if (!studioKey || generating || readingReferenceBatches > 0) return;
    if (!model) {
      notify('暂无可用图像模型，请先在平台模型定价中配置并启用图像模型', 'error');
      return;
    }
    if (!prompt.trim()) {
      notify('请输入画面描述提示词', 'error');
      return;
    }
    if (imagePolicy?.operation === 'generate' && refImages.length > 0) {
      notify('当前模型仅支持文生图，请移除参考图', 'error');
      return;
    }
    if (imagePolicy?.operation === 'edit' && refImages.length === 0) {
      notify('当前模型仅支持图生图，请添加参考图', 'error');
      return;
    }
    setGenerating(true);
    try {
      const job = await createStudioJob({
        api_key: studioKey,
        model,
        prompt: prompt.trim(),
        size: effectiveSize,
        quality,
        n: Number(count) || 1,
        complexity: caps.supportsComplexity ? complexity : undefined,
        output_format: outputFormat,
        background: caps.supportsBackground ? bgMode : undefined,
        moderation: caps.supportsModeration ? moderation : undefined,
        aspect_ratio: effectiveAspectRatio,
        resolution: sizeMode === 'tier_ratio' ? sizeTier : undefined,
        thinking_level: caps.supportsThinkingLevel ? thinkingLevel : undefined,
        source: 'studio',
        reference_images: refImages.map((r) => ({ name: r.name, src: r.src })),
      });
      trackSubmittedJob(job);
      setTab('gallery');
      notify('已提交至画廊后台生成（刷新页面仍会继续）', 'success');
    } catch (e) {
      notify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setGenerating(false);
    }
  };

  const handleRetryWork = async (item: StudioWorkItem) => {
    if (!studioKey) {
      notify('请先授权创作工作台专用 Key', 'error');
      return;
    }
    if (retryingWorks.current.has(item.id)) return;
    retryingWorks.current.add(item.id);
    try {
      const job = await createStudioJob({
        api_key: studioKey,
        model: item.model,
        prompt: item.prompt,
        size: item.size || '1024x1024',
        quality: item.quality || 'high',
        n: item.requestedCount ?? 1,
        complexity: item.complexity,
        output_format: item.outputFormat,
        background: item.background,
        moderation: item.moderation,
        aspect_ratio: item.aspectRatio,
        resolution: item.resolution,
        thinking_level: item.thinkingLevel,
        source: item.source === 'agent' ? 'agent' : 'studio',
        reference_images: item.referenceImages ?? [],
      });
      trackSubmittedJob(job);
      if (item.source === 'agent') {
        setAgentMessages((previous) => previous.map((message) => {
          const jobIds = message.jobIds?.map((id) => item.id === `${id}-err` ? job.id : id);
          return jobIds?.includes(job.id) ? { ...message, jobIds } : message;
        }));
      }
      setLightboxWork((work) => work?.id === item.id ? null : work);
      await deleteStudioWork(item.id);
      setWorks((prev) => prev.filter((w) => w.id !== item.id));
      notify('已保留原提示词与参考图重新加入生成队列', 'info');
    } catch (e) {
      notify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      retryingWorks.current.delete(item.id);
    }
  };

  const runAgentTurn = async (textOverride?: string) => {
    if (!studioKey || agentSending) return;
    if (readingReferenceBatches > 0) {
      notify('参考图正在读取，请稍候', 'info');
      return;
    }
    const content = (textOverride ?? agentInput).trim();
    if (!content) return;
    if (!agentModel) {
      notify('暂无可用对话思考模型，请先在平台配置或刷新模型列表', 'error');
      return;
    }

    const turnReferences: StudioAgentReference[] = refImages.map(({ id, name, src }) => ({
      id, name, src,
    }));
    const referenceIds = turnReferences.map(({ id }) => id);
    const userMsg: AgentMessage = {
      id: `u-${Date.now()}`,
      role: 'user',
      content,
      referenceIds: referenceIds.length ? referenceIds : undefined,
    };
    const loadingMsgId = `a-${Date.now() + 1}`;
    const historyForApi = [...agentMessages.filter((m) => m.id !== 'welcome'), userMsg].map(
      (m) => {
        const taskNote = m.tasks?.length
          ? `\n[生图方案：${m.jobIds?.length ?? 0} / ${m.tasks.length} 组已提交${m.plan === 'cancelled' ? '，剩余任务已取消' : ''}]`
          : '';
        return {
          role: m.role,
          content: `${m.content}${taskNote}`,
          referenceImages: m.id === userMsg.id ? turnReferences : undefined,
        };
      },
    );

    if (turnReferences.length) {
      setAgentReferences((current) => ({
        ...current,
        ...Object.fromEntries(turnReferences.map((image) => [image.id, image])),
      }));
    }
    setAgentMessages((prev) => [
      ...prev,
      userMsg,
      { id: loadingMsgId, role: 'assistant', content: '正在思考与规划...', loading: true },
    ]);
    if (!textOverride) {
      setAgentInput('');
    }
    setAgentSending(true);
    const plannedTasks: AgentImageTask[] = [];

    try {
      const retainedReferenceIds = [
        ...agentMessages.slice(-(MAX_AGENT_MESSAGES - 2)).flatMap((message) => [...(message.referenceIds ?? []), ...(message.taskReferenceIds ?? [])]),
        ...referenceIds,
      ];
      if (retainedReferenceIds.length) {
        void saveStudioAgentReferences(turnReferences, retainedReferenceIds).catch(() => {
          notify('参考图已附加，但浏览器未能保存聊天附件', 'info');
        });
      }
      const availableImgIds = imageModelOptions.map((option) => option.value).filter((id) => {
        const operation = imagePolicies[id]?.operation;
        return turnReferences.length ? operation !== 'generate' : operation !== 'edit';
      });
      const defaultImageModel = availableImgIds.includes(agentImageModel) ? agentImageModel : availableImgIds[0];
      const chatRes = await callStudioAgentChat(studioKey, historyForApi, agentModel, {
        availableImageModels: availableImgIds,
        defaultImageModel,
      });

      if (chatRes.tasks && chatRes.tasks.length > 0) {
        if (!defaultImageModel) {
          throw new Error(turnReferences.length
            ? '暂无可用图生图模型，请刷新模型后再试'
            : '暂无可用文生图模型，需要编辑原图时请先添加参考图');
        }
        for (const taskSpec of chatRes.tasks) {
          const chosenModel =
            taskSpec.model && availableImgIds.includes(taskSpec.model)
              ? taskSpec.model
              : defaultImageModel;
          const taskCaps = resolveImageCapabilities(chosenModel);
          const firstTier = imagePolicies[chosenModel]?.tiers?.[0];
          const requestedSize = taskSpec.size || effectiveSize;
          const preferredRatio = SIZE_RATIOS.find((ratio) => ratio === taskSpec.aspect_ratio) ?? sizeRatio;
          const chosenSize = requestedSize === 'auto' && firstTier
            ? calculateImageSize(firstTier, preferredRatio).size
            : requestedSize;
          const chosenQuality =
            taskSpec.quality && taskCaps.qualities.includes(taskSpec.quality)
              ? taskSpec.quality
              : quality;
          const chosenComplexity =
            taskCaps.supportsComplexity &&
            taskSpec.complexity &&
            taskCaps.complexities.includes(taskSpec.complexity)
              ? taskSpec.complexity
              : taskCaps.supportsComplexity
                ? complexity
                : undefined;
          const chosenFormat =
            taskSpec.output_format && taskCaps.outputFormats.includes(taskSpec.output_format)
              ? taskSpec.output_format
              : outputFormat;
          const chosenBg =
            taskCaps.supportsBackground &&
            taskSpec.background &&
            taskCaps.backgrounds.includes(taskSpec.background)
              ? taskSpec.background
              : taskCaps.supportsBackground
                ? bgMode
                : undefined;
          const chosenN = Math.max(1, Math.min(4, Math.round(taskSpec.n ?? 1)));
          plannedTasks.push({
            title: taskSpec.title,
            model: chosenModel,
            prompt: taskSpec.prompt,
            size: chosenSize,
            quality: chosenQuality,
            n: chosenN,
            complexity: chosenComplexity,
            output_format: chosenFormat,
            background: chosenBg,
            moderation: taskCaps.supportsModeration ? moderation : undefined,
            aspect_ratio: taskSpec.aspect_ratio || sizeToRatio(chosenSize),
            thinking_level: taskCaps.supportsThinkingLevel ? thinkingLevel : undefined,
          });
        }
      }

      const initialSelected: Record<string, string[]> = {};
      const initialCustom: Record<string, string> = {};
      for (const q of chatRes.questions ?? []) {
        initialSelected[q.id] = [];
        initialCustom[q.id] = '';
      }

      setAgentMessages((prev) =>
        prev.map((m) =>
          m.id === loadingMsgId
            ? {
                ...m,
                content: chatRes.reply,
                questions: chatRes.questions,
                questionIntro: chatRes.questionIntro,
                tasks: plannedTasks,
                plan: plannedTasks.length ? 'pending' : undefined,
                taskReferenceIds: plannedTasks.length ? referenceIds : undefined,
                selectedAnswers: chatRes.questions ? initialSelected : undefined,
                customAnswers: chatRes.questions ? initialCustom : undefined,
                answersSubmitted: false,
                loading: false,
              }
            : m,
        ),
      );
    } catch (e) {
      const msg = normalizeErrorMessage((e as Error).message);
      setAgentMessages((prev) =>
        prev.map((m) =>
          m.id === loadingMsgId
            ? { ...m, content: `对话出错：${msg}`, loading: false }
            : m,
        ),
      );
      notify(msg, 'error');
    } finally {
      setAgentSending(false);
    }
  };

  const confirmAgentPlan = async (message: AgentMessage) => {
    if (!studioKey || message.plan !== 'pending' || !message.tasks || submittingPlan.current) return;
    const referenceImages = (message.taskReferenceIds ?? []).map((id) => agentReferences[id]);
    if (referenceImages.some((image) => !image)) {
      notify('方案参考图尚未加载，请稍后重试', 'error');
      return;
    }
    submittingPlan.current = true;
    setSubmittingPlanId(message.id);
    const jobIds = [...(message.jobIds ?? [])];
    try {
      for (const task of message.tasks.slice(jobIds.length)) {
        const job = await createStudioJob({
          ...task,
          api_key: studioKey,
          model: task.model ?? '',
          size: task.size ?? '1024x1024',
          quality: task.quality ?? 'high',
          n: task.n ?? 1,
          source: 'agent',
          reference_images: referenceImages,
        });
        jobIds.push(job.id);
        trackSubmittedJob(job);
        setAgentMessages((previous) => previous.map((msg) => msg.id === message.id
          ? { ...msg, jobIds: [...jobIds], plan: jobIds.length === message.tasks?.length ? undefined : 'pending' }
          : msg));
      }
      notify('已提交生成任务，可在对话和画廊查看', 'success');
    } catch (error) {
      notify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      submittingPlan.current = false;
      setSubmittingPlanId(null);
    }
  };

  const handleAgentSend = async () => runAgentTurn();

  const toggleAgentQuestionOption = (
    msgId: string,
    q: StudioAgentQuestion,
    optionLabel: string,
  ) => {
    setAgentMessages((prev) =>
      prev.map((m) => {
        if (m.id !== msgId || m.answersSubmitted) return m;
        const curMap = { ...(m.selectedAnswers ?? {}) };
        const curList = curMap[q.id] ?? [];
        if (q.type === 'single') {
          curMap[q.id] = curList.includes(optionLabel) ? [] : [optionLabel];
        } else {
          curMap[q.id] = curList.includes(optionLabel)
            ? curList.filter((x) => x !== optionLabel)
            : [...curList, optionLabel];
        }
        return { ...m, selectedAnswers: curMap };
      }),
    );
  };

  const updateAgentQuestionCustom = (msgId: string, qId: string, val: string) => {
    setAgentMessages((prev) =>
      prev.map((m) => {
        if (m.id !== msgId || m.answersSubmitted) return m;
        return {
          ...m,
          customAnswers: { ...(m.customAnswers ?? {}), [qId]: val },
        };
      }),
    );
  };

  const handleSubmitAgentQuestions = async (msg: AgentMessage) => {
    if (!msg.questions || msg.answersSubmitted || agentSending || readingReferenceBatches > 0) return;
    const lines: string[] = [];
    for (const q of msg.questions) {
      const picked = msg.selectedAnswers?.[q.id] ?? [];
      const custom = (msg.customAnswers?.[q.id] ?? '').trim();
      const parts = [...picked, ...(custom ? [`补充：${custom}`] : [])];
      if (parts.length > 0) {
        lines.push(`- ${q.question}：${parts.join('、')}`);
      }
    }
    if (lines.length === 0) {
      notify('请至少选择一项或填写自定义说明后再提交', 'info');
      return;
    }
    setAgentMessages((prev) =>
      prev.map((m) => (m.id === msg.id ? { ...m, answersSubmitted: true } : m)),
    );
    await runAgentTurn(`这是我的偏好选择，请据此推进并准备待确认的生图方案：\n${lines.join('\n')}`);
  };

  const handleResetAgentChat = () => {
    if (submittingPlan.current) return;
    setAgentReferences({});
    void saveStudioAgentReferences([], []).catch(() => {});
    setAgentMessages([
      {
        id: 'welcome',
        role: 'assistant',
        content:
          '已开启新对话！请描述你的画面主题或创意想法，我会根据需要向你发起结构化提问并自动规划最佳生图参数。',
      },
    ]);
  };

  const handleToggleFavorite = async (id: string) => {
    const next = await toggleStudioWorkFavorite(id);
    setWorks((prev) => prev.map((w) => (w.id === id ? { ...w, favorite: next } : w)));
    setLightboxWork((prev) => (prev && prev.id === id ? { ...prev, favorite: next } : prev));
  };

  const handleSingleDeleteClick = async (item: StudioWorkItem) => {
    if (pendingDeleteId !== item.id) {
      setPendingDeleteId(item.id);
      return;
    }
    setPendingDeleteId(null);
    await deleteStudioWork(item.id);
    setWorks((prev) => prev.filter((x) => x.id !== item.id));
    setSelectedWorkIds((prev) => prev.filter((id) => id !== item.id));
    if (lightboxWork?.id === item.id) setLightboxWork(null);
    notify('已从画廊移除该作品', 'info', {
      label: '撤回',
      onClick: async () => {
        await restoreStudioWorks([item]);
        await loadGallery();
        notify('已撤回恢复该作品', 'success');
      },
    });
  };

  const toggleWorkSelection = (id: string) => {
    setSelectedWorkIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const handleSelectAllFiltered = () => {
    const allFilteredIds = filteredWorks.map((w) => w.id);
    const allSelected =
      allFilteredIds.length > 0 && allFilteredIds.every((id) => selectedWorkIds.includes(id));
    setSelectedWorkIds(allSelected ? [] : allFilteredIds);
  };

  const handleInvertSelection = () => {
    const cur = new Set(selectedWorkIds);
    setSelectedWorkIds(filteredWorks.filter((w) => !cur.has(w.id)).map((w) => w.id));
  };

  const handleBatchFavorite = async () => {
    const selectedSet = new Set(selectedWorkIds);
    const targets = works.filter((w) => selectedSet.has(w.id));
    if (targets.length === 0) {
      notify('请先选择需要收藏或取消收藏的作品', 'info');
      return;
    }
    const nextFav = targets.some((w) => !w.favorite);
    const updated = targets.map((w) => ({ ...w, favorite: nextFav }));
    await restoreStudioWorks(updated);
    setWorks((prev) => prev.map((w) => (selectedSet.has(w.id) ? { ...w, favorite: nextFav } : w)));
    if (lightboxWork && selectedSet.has(lightboxWork.id)) {
      setLightboxWork({ ...lightboxWork, favorite: nextFav });
    }
    notify(
      nextFav ? `已批量收藏 ${targets.length} 项作品` : `已取消 ${targets.length} 项作品的收藏`,
      'success',
    );
  };

  const handleGalleryPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || e.pointerType === 'touch') return;
    if ((e.target as HTMLElement).closest('[data-work-id], button, input, textarea, a, [role="listbox"]')) {
      return;
    }
    const startX = e.clientX;
    const startY = e.clientY;
    const initialSelected = e.shiftKey ? new Set(selectedWorkIds) : new Set<string>();
    let draggingBox = false;

    const onMove = (mv: PointerEvent) => {
      if (!draggingBox && Math.hypot(mv.clientX - startX, mv.clientY - startY) < 6) {
        return;
      }
      draggingBox = true;
      setMarquee({ startX, startY, curX: mv.clientX, curY: mv.clientY });
      const boxLeft = Math.min(startX, mv.clientX);
      const boxRight = Math.max(startX, mv.clientX);
      const boxTop = Math.min(startY, mv.clientY);
      const boxBottom = Math.max(startY, mv.clientY);
      const hits = new Set(initialSelected);
      const cards = galleryAreaRef.current?.querySelectorAll<HTMLElement>('[data-work-id]');
      cards?.forEach((card) => {
        const workId = card.dataset.workId;
        if (!workId) return;
        const rect = card.getBoundingClientRect();
        if (
          rect.right >= boxLeft &&
          rect.left <= boxRight &&
          rect.bottom >= boxTop &&
          rect.top <= boxBottom
        ) {
          hits.add(workId);
        }
      });
      setBatchMode(true);
      setSelectedWorkIds(Array.from(hits));
    };

    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      setMarquee(null);
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
  };

  const handleBatchDownload = () => {
    const selectedSet = new Set(selectedWorkIds);
    const targets = filteredWorks.filter(
      (w) => selectedSet.has(w.id) && w.status !== 'failed' && w.imageDataUrl,
    );
    if (targets.length === 0) {
      notify('所选项目中没有可下载的已生成图像', 'info');
      return;
    }
    targets.forEach((item, idx) => {
      window.setTimeout(() => handleDownload(item), idx * 140);
    });
    notify(`已开始批量下载 ${targets.length} 张图像`, 'success');
  };

  const handleBatchDelete = async () => {
    const selectedSet = new Set(selectedWorkIds);
    const targets = works.filter((w) => selectedSet.has(w.id));
    if (targets.length === 0) return;
    await Promise.all(targets.map((w) => deleteStudioWork(w.id)));
    setWorks((prev) => prev.filter((w) => !selectedSet.has(w.id)));
    setSelectedWorkIds([]);
    setBatchMode(false);
    if (lightboxWork && selectedSet.has(lightboxWork.id)) {
      setLightboxWork(null);
    }
    notify(`已批量删除 ${targets.length} 项作品`, 'info', {
      label: '撤回',
      onClick: async () => {
        await restoreStudioWorks(targets);
        await loadGallery();
        notify(`已恢复 ${targets.length} 项作品`, 'success');
      },
    });
  };

  const clearLongPressTimer = () => {
    if (longPressTimerRef.current !== null) {
      window.clearTimeout(longPressTimerRef.current);
      longPressTimerRef.current = null;
    }
    longPressOriginRef.current = null;
  };

  const handleCardPointerDown = (
    e: React.PointerEvent<HTMLDivElement>,
    itemId: string,
  ) => {
    if (e.button !== 0 && e.pointerType === 'mouse') return;
    if ((e.target as HTMLElement).closest('button')) return;
    clearLongPressTimer();
    longPressOriginRef.current = { x: e.clientX, y: e.clientY };
    longPressTimerRef.current = window.setTimeout(() => {
      longPressTimerRef.current = null;
      suppressCardClickRef.current = true;
      setBatchMode(true);
      setSelectedWorkIds((prev) => (prev.includes(itemId) ? prev : [...prev, itemId]));
    }, 420);
  };

  const handleCardPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const origin = longPressOriginRef.current;
    if (!origin) return;
    if (Math.hypot(e.clientX - origin.x, e.clientY - origin.y) > 8) {
      clearLongPressTimer();
    }
  };

  const addReferenceFiles = useCallback(
    (fileList: FileList | File[], sourceType: 'upload' | 'paste' | 'drop') => {
      const incoming = Array.from(fileList).filter(
        (f) => f.type.startsWith('image/') || /\.(png|jpe?g|webp|gif|svg)$/i.test(f.name),
      );
      if (incoming.length === 0) {
        notify('未检测到有效的图片文件', 'info');
        return;
      }

      const slotsLeft = Math.max(0, 8 - refImages.length);
      if (slotsLeft === 0) {
        notify('最多支持同时附加 8 张参考图', 'info');
        return;
      }

      const slice = incoming.slice(0, slotsLeft);
      setReadingReferenceBatches((current) => current + 1);
      Promise.all(
        slice.map(
          (file) =>
            new Promise<StudioReferenceImage | null>((resolve) => {
              const reader = new FileReader();
              reader.onload = () => {
                if (typeof reader.result === 'string') {
                  resolve({
                    id: `ref-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
                    name: file.name || `${sourceType}-image.png`,
                    src: reader.result,
                    sourceType,
                  });
                } else {
                  resolve(null);
                }
              };
              reader.onerror = () => resolve(null);
              reader.readAsDataURL(file);
            }),
        ),
      ).then((results) => {
        const valid = results.filter((x): x is StudioReferenceImage => Boolean(x));
        if (valid.length === 0) {
          notify('参考图读取失败，请重新添加', 'error');
          return;
        }
        setRefImages((prev) => [...prev, ...valid].slice(0, 8));
        notify(`已添加 ${valid.length} 张参考图`, 'success');
      }).finally(() => setReadingReferenceBatches((current) => current - 1));
    },
    [notify, refImages.length],
  );

  const handleAddReferenceUrl = () => {
    const trimmed = refUrlInput.trim();
    if (!/^https?:\/\/\S+/i.test(trimmed)) {
      notify('请输入有效的 http:// 或 https:// 图片链接', 'error');
      return;
    }
    if (refImages.length >= 8) {
      notify('最多支持同时附加 8 张参考图', 'info');
      return;
    }
    let name = '图片链接';
    try {
      const parsed = new URL(trimmed);
      const lastSeg = parsed.pathname.split('/').filter(Boolean).pop();
      name = lastSeg || parsed.hostname;
    } catch {
      name = '图片链接';
    }
    setRefImages((prev) => [
      ...prev,
      {
        id: `ref-url-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
        name,
        src: trimmed,
        sourceType: 'url',
      },
    ]);
    setRefUrlInput('');
    setUrlModalOpen(false);
    notify('已添加图片链接为参考图，可输入 @ 指定引用', 'success');
  };

  const insertTextAtCursor = (snippet: string) => {
    const el = textareaRef.current;
    if (!el) {
      setPrompt((prev) => `${prev}${prev && !prev.endsWith(' ') ? ' ' : ''}${snippet}`);
      return;
    }
    const start = el.selectionStart ?? prompt.length;
    const end = el.selectionEnd ?? prompt.length;
    const next = `${prompt.slice(0, start)}${snippet}${prompt.slice(end)}`;
    setPrompt(next);
    setMentionState(null);
    window.requestAnimationFrame(() => {
      el.focus();
      const pos = start + snippet.length;
      el.setSelectionRange(pos, pos);
    });
  };

  const updateMentionFromCaret = (value: string, caret: number | null) => {
    if (caret === null) {
      setMentionState(null);
      return;
    }
    const before = value.slice(0, caret);
    const match = before.match(/(?:^|\s)@([^\s@]*)$/);
    if (!match) {
      setMentionState(null);
      return;
    }
    const start = before.length - match[1].length - 1;
    setMentionState({
      start,
      end: caret,
      query: match[1].toLowerCase(),
    });
    setMentionIndex(0);
  };

  const filteredMentionRefs = useMemo(() => {
    const tagged = refImages.map((img, idx) => ({
      img,
      idx,
      tag: `@图${idx + 1}`,
    }));
    if (!mentionState?.query) return tagged;
    const q = mentionState.query;
    return tagged.filter(
      (entry) =>
        entry.tag.toLowerCase().includes(q) ||
        `图${entry.idx + 1}`.includes(q) ||
        String(entry.idx + 1) === q ||
        entry.img.name.toLowerCase().includes(q),
    );
  }, [refImages, mentionState]);

  const applyMentionSelection = (idxZeroBased: number) => {
    const tag = `@图${idxZeroBased + 1} `;
    if (!mentionState) {
      insertTextAtCursor(tag);
      return;
    }
    const { start, end } = mentionState;
    const next = `${prompt.slice(0, start)}${tag}${prompt.slice(end)}`;
    setPrompt(next);
    setMentionState(null);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      const pos = start + tag.length;
      el.setSelectionRange(pos, pos);
    });
  };

  // Close "+" add-reference popover when clicking outside
  useEffect(() => {
    if (!addRefMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (addRefMenuRef.current && !addRefMenuRef.current.contains(e.target as Node)) {
        setAddRefMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [addRefMenuOpen]);

  const filteredWorks = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return works.filter((w) => {
      if (onlyFav && !w.favorite) return false;
      if (filterModel !== 'all' && w.model !== filterModel) return false;
      if (
        q &&
        !w.prompt.toLowerCase().includes(q) &&
        !w.model.toLowerCase().includes(q) &&
        !w.size.toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [works, onlyFav, filterModel, searchQuery]);

  const filterModelSelectOptions = useMemo(() => {
    const uniq = Array.from(new Set(works.map((w) => w.model)));
    return [
      { value: 'all', label: '全部模型' },
      ...uniq.map((m) => ({ value: m, label: m })),
    ];
  }, [works]);

  const handleDownload = (item: StudioWorkItem) => {
    const ext = (item.outputFormat || 'png').toLowerCase();
    const a = document.createElement('a');
    a.href = item.imageDataUrl;
    a.download = `refract-${item.model}-${item.createdAt.slice(0, 19).replace(/[:T]/g, '-')}.${ext}`;
    a.click();
  };

  const handleCopyImage = async (item: StudioWorkItem) => {
    try {
      if (!navigator.clipboard?.write || typeof ClipboardItem === 'undefined') {
        notify('当前浏览器无法复制图片，可以下载原图', 'error');
        return;
      }
      const png = (async () => {
        const response = await fetch(item.imageDataUrl);
        if (!response.ok) throw new Error('读取图片失败');
        const blob = await response.blob();
        if (blob.type === 'image/png') return blob;
        const image = await createImageBitmap(blob);
        try {
          const canvas = document.createElement('canvas');
          canvas.width = image.width;
          canvas.height = image.height;
          const context = canvas.getContext('2d');
          if (!context) throw new Error('读取图片失败');
          context.drawImage(image, 0, 0);
          return await new Promise<Blob>((resolve, reject) => {
            canvas.toBlob((value) => value ? resolve(value) : reject(new Error('转换图片失败')), 'image/png');
          });
        } finally {
          image.close();
        }
      })();
      await Promise.all([png, navigator.clipboard.write([new ClipboardItem({ 'image/png': png })])]);
      notify('已复制图片', 'success');
    } catch {
      notify('复制图片失败，可以下载原图', 'error');
    }
  };

  const handleReuseParams = (item: StudioWorkItem) => {
    selectModel('gallery', item.model);
    if (item.size === 'auto') {
      setSizeMode('auto');
      setSize('auto');
    } else {
      const [w, h] = item.size.split('x');
      if (w && h) {
        setCustomWidth(w);
        setCustomHeight(h);
      }
      setSizeMode(item.resolution ? 'tier_ratio' : 'custom');
      if (item.resolution && (SIZE_TIERS as readonly string[]).includes(item.resolution)) {
        setSizeTier(item.resolution as SizeTier);
      }
      if (item.aspectRatio && (SIZE_RATIOS as readonly string[]).includes(item.aspectRatio)) {
        setSizeRatio(item.aspectRatio as SizeRatio);
      }
      setSize(item.size);
    }
    setQuality(item.quality || 'high');
    if (item.complexity) setComplexity(item.complexity);
    if (item.outputFormat) setOutputFormat(item.outputFormat.toLowerCase());
    if (item.background) setBgMode(item.background.toLowerCase());
    if (item.moderation) setModeration(item.moderation.toLowerCase());
    if (item.thinkingLevel) setThinkingLevel(item.thinkingLevel.toLowerCase());
    if (item.referenceImages && item.referenceImages.length > 0) {
      setRefImages(
        item.referenceImages.map((r, idx) => ({
          id: `ref-reuse-${Date.now()}-${idx}`,
          name: r.name,
          src: r.src,
          sourceType: 'gallery' as const,
        })),
      );
    }
    setPrompt(item.prompt);
    setTab('gallery');
    setLightboxWork(null);
    notify('已将参数与提示词回填至底部生成栏', 'success');
  };

  const handleUseAsReference = (item: StudioWorkItem) => {
    if (!attachExistingReference({ name: `${item.model} 作品`, src: item.imageDataUrl }, 'gallery')) return;
    if (tab === 'gallery') setPrompt(item.prompt);
    setLightboxWork(null);
  };

  function attachExistingReference(image: StudioWorkRefImage, sourceType: StudioReferenceImage['sourceType']) {
    if (refImages.some(({ src }) => src === image.src)) {
      notify('该图已在参考图列表中', 'info');
      return true;
    }
    if (refImages.length >= 8) {
      notify('最多支持同时附加 8 张参考图', 'info');
      return false;
    }
    setRefImages((prev) => [...prev, { ...image, id: crypto.randomUUID(), sourceType }].slice(0, 8));
    notify('已添加参考图', 'success');
    return true;
  }

  if (checkingKey) {
    return <div aria-busy="true" aria-label="正在验证生图工作台授权" />;
  }

  if (keyCheckError) {
    return (
      <div className="surface-card mx-auto mt-16 max-w-md rounded-2xl p-6 text-center">
        <h2 className="text-sm font-semibold">暂时无法验证工作台授权</h2>
        <p className="mt-2 text-xs text-neutral-500 dark:text-neutral-400">{keyCheckError}</p>
        <button type="button" className="btn-secondary mt-4" onClick={() => {
          setKeyCheckError('');
          setCheckingKey(true);
          setKeyCheckAttempt((attempt) => attempt + 1);
        }}>重试</button>
      </div>
    );
  }

  if (!studioKey) {
    return (
      <div className="flex min-h-[76vh] items-center justify-center">
        <div className="surface-card max-w-lg rounded-3xl p-8 text-center">
          <div className="mx-auto flex h-14 w-14 items-center justify-center rounded-2xl bg-gradient-to-br from-emerald-500/20 to-cyan-500/20 text-emerald-600 dark:text-emerald-400">
            <ShieldCheck className="h-7 w-7" />
          </div>
          <h2 className="mt-5 text-lg font-bold text-neutral-900 dark:text-neutral-50">
            授权开启生图工作台
          </h2>
          <p className="mt-2.5 text-xs leading-relaxed text-neutral-600 dark:text-neutral-300">
            生图工作台（含画廊批量创作与对话式 Agent 导演）需要为您签发一枚专用的
            <span className="font-semibold text-neutral-900 dark:text-white">
              「创作工作台专用 Key」
            </span>
            。该密钥将自动开启全模型智能性价比选路，仅用于当前工作台生成与对话润色，并可在「API 密钥」页随时停用或删除。
          </p>

          <div className="mt-5 rounded-2xl border border-neutral-200/80 bg-neutral-50/70 p-4 text-left text-[11px] leading-relaxed text-neutral-500 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-400">
            <div className="flex items-center gap-2 font-semibold text-neutral-700 dark:text-neutral-200">
              <KeyRound className="h-3.5 w-3.5 text-emerald-500" />
              说明
            </div>
            <ul className="mt-1.5 list-disc space-y-1 pl-4">
              <li>点击同意后将自动签发专用密钥并进入生图工作台，无需手动粘贴 Key。</li>
              <li>若您后续在「API 密钥」中停用或删除了该专用 Key，下次进入此页时可一键重新授权。</li>
            </ul>
          </div>

          <button
            type="button"
            disabled={authorizingKey}
            onClick={handleConsentCreateKey}
            className="btn-primary mt-6 inline-flex h-10 items-center justify-center gap-2 px-6 text-xs font-semibold"
          >
            <Sparkles className="h-4 w-4" />
            {authorizingKey ? '正在创建授权密钥...' : '同意并授权创建创作工作台专用 Key'}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-[calc(100vh-8.5rem)] flex-col justify-between gap-6">
      {/* Top Playground Header + Controls */}
      <div className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <h2 className="text-lg font-bold tracking-tight text-neutral-900 dark:text-neutral-50">
              生图工作台
            </h2>
            <span className="hidden items-center gap-1.5 rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-0.5 text-[11px] font-medium text-emerald-700 sm:inline-flex dark:text-emerald-300">
              <span className="status-dot-green" />
              专用 Key 已授权
            </span>
          </div>

          <div className="flex items-center gap-2.5">
            <Tooltip content="从平台与网关重新拉取可用模型">
              <button
                type="button"
                onClick={() => void refreshPlatformModels(studioKey, false)}
                disabled={loadingModels}
                className="btn-secondary h-8 px-2.5 text-xs"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${loadingModels ? 'animate-spin' : ''}`} />
                刷新模型
              </button>
            </Tooltip>
            <SegmentedControl
              layoutId="studio-view-tabs"
              size="sm"
              value={tab}
              onChange={(v) => setTab(v as 'gallery' | 'agent')}
              options={[
                { value: 'gallery', label: '画廊', icon: <Sparkles className="h-3.5 w-3.5" /> },
                { value: 'agent', label: 'Agent', icon: <Bot className="h-3.5 w-3.5" /> },
              ]}
            />
          </div>
        </div>

        {/* Gallery Tab */}
        {tab === 'gallery' && (
          <div
            ref={galleryAreaRef}
            onPointerDown={handleGalleryPointerDown}
            className="min-h-[380px] space-y-4 select-none"
          >
            {/* Filter Search Bar */}
            <div className="flex flex-wrap items-center gap-2.5">
              <Tooltip content={onlyFav ? '显示全部作品' : '仅看收藏作品'}>
                <button
                  type="button"
                  onClick={() => setOnlyFav((v) => !v)}
                  className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border transition ${
                    onlyFav
                      ? 'border-amber-500/60 bg-amber-500/15 text-amber-500'
                      : 'border-neutral-200/90 bg-white text-neutral-400 hover:text-neutral-700 dark:border-white/10 dark:bg-[#141418] dark:hover:text-white'
                  }`}
                >
                  <Star className={`h-4 w-4 ${onlyFav ? 'fill-amber-400' : ''}`} />
                </button>
              </Tooltip>

              <div className="w-32 shrink-0 sm:w-36">
                <Select
                  size="sm"
                  value={filterModel}
                  onChange={setFilterModel}
                  options={filterModelSelectOptions}
                />
              </div>

              <div className="relative min-w-0 flex-1">
                <Search className="pointer-events-none absolute top-1/2 left-3.5 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                <FormInput
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="搜索提示词、参数..."
                  className="input-field h-9 w-full pr-3 pl-9 text-xs"
                />
              </div>

              {filteredWorks.length > 0 && (
                <Tooltip content="支持长按卡片或在画廊空白处拖拽框选批量处理" maxWidth={240}>
                  <button
                    type="button"
                    onClick={() => {
                      if (batchMode) {
                        setBatchMode(false);
                        setSelectedWorkIds([]);
                      } else {
                        setBatchMode(true);
                      }
                    }}
                    className={`h-9 rounded-xl border px-3 text-xs font-medium transition ${
                      batchMode
                        ? 'border-blue-500/50 bg-blue-500/12 text-blue-600 dark:text-blue-300'
                        : 'btn-secondary'
                    }`}
                  >
                    {batchMode ? '退出批量' : '批量管理'}
                  </button>
                </Tooltip>
              )}
            </div>

            {/* Compact Multi-Column Horizontal Gallery Grid */}
            {loadingWorks ? (
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
                {[1, 2, 3, 4, 5, 6].map((i) => (
                  <div
                    key={i}
                    className="h-28 animate-pulse rounded-2xl bg-neutral-200/70 dark:bg-white/5"
                  />
                ))}
              </div>
            ) : pendingJobs.length === 0 && filteredWorks.length === 0 ? (
              <div className="surface-card flex h-64 flex-col items-center justify-center rounded-2xl border-dashed p-6 text-center">
                <Sparkles className="h-7 w-7 text-neutral-300 dark:text-neutral-600" />
                <div className="mt-2.5 text-sm font-medium text-neutral-700 dark:text-neutral-200">
                  {works.length === 0 ? '画廊暂无作品，在下方输入提示词即可生成' : '没有匹配的画廊作品'}
                </div>
                <p className="mt-1 text-xs text-neutral-400">
                  点击生成后任务直接进入顶部画廊；点击卡片查看详情，长按卡片或拖拽空白处可进入批量选择。
                </p>
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-3 pb-4 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
                {pendingJobs.map((job) => {
                  const elapsedSecs = Math.max(
                    0,
                    Math.floor((nowTick - job.startedAtMonotonic) / 1000),
                  );
                  return (
                    <div
                      key={job.id}
                      className="surface-card flex h-28 overflow-hidden rounded-2xl border-emerald-500/35 ring-1 ring-emerald-500/15"
                    >
                      <div className="relative flex h-28 w-28 shrink-0 flex-col items-center justify-center gap-1 overflow-hidden bg-gradient-to-br from-emerald-500/10 via-sky-500/10 to-indigo-500/10 p-2 text-center">
                        <Loader2 className="h-5 w-5 animate-spin text-emerald-500" />
                        <span className="font-mono-num text-[10px] font-semibold text-emerald-600 dark:text-emerald-300">
                          {elapsedSecs}s
                        </span>
                        <div className="absolute top-1.5 left-1.5 flex items-center gap-1">
                          <span className="font-mono-num rounded bg-black/65 px-1.5 py-0.5 text-[9px] font-medium text-white">
                            {job.aspect_ratio || sizeToRatio(job.size)}
                          </span>
                        </div>
                      </div>
                      <div className="flex min-w-0 flex-1 flex-col justify-between p-2.5">
                        <p className="line-clamp-2 text-xs leading-snug font-medium text-neutral-900 dark:text-neutral-100">
                          {job.prompt}
                        </p>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="rounded bg-emerald-500/12 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:text-emerald-300">
                            生成中{job.n > 1 ? ` · ${job.n}张` : ''}
                          </span>
                          <span className="font-mono-num truncate text-[10px] text-neutral-400">
                            {job.model}
                          </span>
                        </div>
                      </div>
                    </div>
                  );
                })}

                {filteredWorks.map((item) => {
                  const isFailed = item.status === 'failed' || !item.imageDataUrl;
                  const isSelected = selectedWorkIds.includes(item.id);
                  return (
                    <div
                      key={item.id}
                      data-work-id={item.id}
                      onPointerDown={(e) => handleCardPointerDown(e, item.id)}
                      onPointerMove={handleCardPointerMove}
                      onPointerUp={clearLongPressTimer}
                      onPointerCancel={clearLongPressTimer}
                      onClick={() => {
                        if (suppressCardClickRef.current) {
                          suppressCardClickRef.current = false;
                          return;
                        }
                        if (batchMode) {
                          toggleWorkSelection(item.id);
                          return;
                        }
                        setCopiedPrompt(false);
                        setLightboxWork(item);
                      }}
                      className={`surface-card group relative flex h-28 overflow-hidden rounded-2xl transition ${
                        'cursor-pointer'
                      } ${
                        isSelected
                          ? 'border-blue-500 ring-2 ring-blue-500/35'
                          : isFailed
                            ? 'border-rose-500/35 hover:border-rose-500/60'
                            : 'hover:border-emerald-500/45'
                      }`}
                    >
                      {/* Left Square Thumbnail / Status Box */}
                      {isFailed ? (
                        <div className="relative flex h-28 w-28 shrink-0 flex-col items-center justify-center gap-1 overflow-hidden bg-rose-500/[0.08] p-2 text-center">
                          <AlertCircle className="h-5 w-5 text-rose-500" />
                            <span className="text-[10px] font-semibold text-rose-600 dark:text-rose-300">
                            生成失败
                          </span>
                          {(item.referenceImages?.length ?? 0) > 0 && (
                            <span className="rounded bg-sky-500/85 px-1.5 py-0.5 text-[9px] font-medium text-white">
                              图×{item.referenceImages!.length}
                            </span>
                          )}
                        </div>
                      ) : (
                        <div className="relative h-28 w-28 shrink-0 overflow-hidden bg-neutral-100 dark:bg-black/40">
                          <SafeImage
                            src={item.imageDataUrl}
                            alt={item.prompt}
                            fallbackSize="sm"
                            className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                          />
                          <div className="absolute top-1.5 left-1.5 flex max-w-[96px] flex-wrap items-center gap-1">
                            <span className="font-mono-num rounded bg-black/65 px-1 py-px text-[9px] font-medium text-white backdrop-blur-xs">
                              {item.aspectRatio || sizeToRatio(item.size)}
                            </span>
                            {item.size && item.size !== 'auto' && (
                              <span className="font-mono-num rounded bg-black/65 px-1 py-px text-[9px] font-medium text-white backdrop-blur-xs">
                                {item.size}
                              </span>
                            )}
                          </div>
                        </div>
                      )}

                      {/* Right Content: Prompt + Compact Meta + Bottom-Right Quick Icons */}
                      <div className="flex min-w-0 flex-1 flex-col justify-between p-2.5">
                        <div className="flex items-start justify-between gap-2">
                          <p className="line-clamp-2 text-xs leading-snug font-medium text-neutral-900 dark:text-neutral-100">
                            {item.prompt}
                          </p>
                          {(batchMode || isSelected) && (
                            <span
                              className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full border transition ${
                                isSelected
                                  ? 'border-blue-500 bg-blue-500 text-white shadow-xs'
                                  : 'border-neutral-300 bg-white/70 text-transparent dark:border-white/25 dark:bg-black/35'
                              }`}
                            >
                              <Check className="h-3 w-3" />
                            </span>
                          )}
                        </div>

                        <div className="flex items-center gap-1.5 overflow-hidden text-[10px] text-neutral-400">
                          <span className="shrink-0 rounded bg-neutral-100 px-1.5 py-0.5 text-neutral-600 dark:bg-white/[0.06] dark:text-neutral-300">
                            {item.source === 'agent' ? 'Agent' : '新配置'}
                          </span>
                          <span className="font-mono-num truncate rounded bg-neutral-100 px-1.5 py-0.5 text-neutral-600 dark:bg-white/[0.06] dark:text-neutral-300">
                            {item.model}
                          </span>
                          {isFailed ? (
                            item.errorMessage && (
                              <span className="truncate text-rose-500/90 dark:text-rose-300/80">
                                {item.errorMessage}
                              </span>
                            )
                          ) : (
                            <span className="font-mono-num shrink-0">
                              {formatDuration(item.latencyMs)}
                            </span>
                          )}
                        </div>

                        <div className="flex items-center justify-end gap-0.5">
                          {isFailed ? (
                            <>
                              <Tooltip content="使用原提示词和参考图重试生成">
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleRetryWork(item);
                                  }}
                                  className="inline-flex h-6 items-center gap-1 rounded-md bg-emerald-500/15 px-2 text-[10px] font-semibold text-emerald-700 transition hover:bg-emerald-500/25 dark:text-emerald-300"
                                >
                                  <RotateCcw className="h-3 w-3" />
                                  重试
                                </button>
                              </Tooltip>
                              <Tooltip content={pendingDeleteId === item.id ? '再次点击确认删除' : '删除作品'}>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleSingleDeleteClick(item);
                                  }}
                                  className={`inline-flex h-6 items-center gap-0.5 rounded-md px-1.5 text-[10px] transition ${
                                    pendingDeleteId === item.id
                                      ? 'bg-rose-500 text-white'
                                      : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500'
                                  }`}
                                >
                                  <Trash2 className="h-3 w-3" />
                                  {pendingDeleteId === item.id && <span>确认</span>}
                                </button>
                              </Tooltip>
                            </>
                          ) : (
                            <>
                              <Tooltip content={item.favorite ? '取消收藏' : '收藏作品'}>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleToggleFavorite(item.id);
                                  }}
                                  className={`flex h-6 w-6 items-center justify-center rounded-md transition ${
                                    item.favorite
                                      ? 'text-amber-500 hover:bg-amber-500/10'
                                      : 'text-neutral-400 hover:bg-neutral-100 hover:text-amber-500 dark:hover:bg-white/8'
                                  }`}
                                >
                                  <Star className={`h-3 w-3 ${item.favorite ? 'fill-amber-400' : ''}`} />
                                </button>
                              </Tooltip>
                              <Tooltip content="复用提示词与参数配置">
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    handleReuseParams(item);
                                  }}
                                  className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-800 dark:hover:bg-white/8 dark:hover:text-neutral-100"
                                >
                                  <RotateCcw className="h-3 w-3" />
                                </button>
                              </Tooltip>
                              <Tooltip content="作为参考图编辑输出">
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    handleUseAsReference(item);
                                  }}
                                  className="flex h-6 w-6 items-center justify-center rounded-md text-neutral-400 transition hover:bg-neutral-100 hover:text-emerald-600 dark:hover:bg-white/8 dark:hover:text-emerald-400"
                                >
                                  <Pencil className="h-3 w-3" />
                                </button>
                              </Tooltip>
                              <Tooltip content={pendingDeleteId === item.id ? '再次点击确认删除' : '删除作品'}>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleSingleDeleteClick(item);
                                  }}
                                  className={`inline-flex h-6 items-center justify-center gap-0.5 rounded-md px-1 text-[10px] transition ${
                                    pendingDeleteId === item.id
                                      ? 'bg-rose-500 text-white'
                                      : 'text-neutral-400 hover:bg-rose-500/10 hover:text-rose-500'
                                  }`}
                                >
                                  <Trash2 className="h-3 w-3" />
                                  {pendingDeleteId === item.id && <span>确认</span>}
                                </button>
                              </Tooltip>
                            </>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Drag-Box Blue Marquee Selection Rectangle */}
            {marquee && (
              <div
                className="pointer-events-none fixed z-40 rounded-md border border-blue-500/80 bg-blue-500/15 shadow-[0_0_0_1px_rgba(59,130,246,0.2)]"
                style={{
                  left: Math.min(marquee.startX, marquee.curX),
                  top: Math.min(marquee.startY, marquee.curY),
                  width: Math.abs(marquee.curX - marquee.startX),
                  height: Math.abs(marquee.curY - marquee.startY),
                }}
              />
            )}
          </div>
        )}

        {/* Agent Conversational Generation View */}
        {tab === 'agent' && (
          <div
            onDragEnter={(e) => {
              e.preventDefault();
              agentDragCounterRef.current += 1;
              if (e.dataTransfer?.types?.includes('Files')) {
                setAgentDragActive(true);
              }
            }}
            onDragOver={(e) => {
              e.preventDefault();
              if (!agentDragActive && e.dataTransfer?.types?.includes('Files')) {
                setAgentDragActive(true);
              }
            }}
            onDragLeave={(e) => {
              e.preventDefault();
              agentDragCounterRef.current = Math.max(0, agentDragCounterRef.current - 1);
              if (agentDragCounterRef.current === 0) {
                setAgentDragActive(false);
              }
            }}
            onDrop={(e) => {
              e.preventDefault();
              agentDragCounterRef.current = 0;
              setAgentDragActive(false);
              if (e.dataTransfer?.files?.length) {
                addReferenceFiles(e.dataTransfer.files, 'drop');
              }
            }}
            className={`surface-card relative flex h-[calc(100dvh-11.5rem)] flex-col overflow-hidden rounded-2xl transition sm:h-[calc(100vh-14.5rem)] ${
              agentDragActive ? 'border-emerald-500 ring-2 ring-emerald-500/35' : ''
            }`}
          >
            {agentDragActive && (
              <div className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center rounded-2xl border-2 border-dashed border-emerald-500 bg-emerald-500/12 text-xs font-semibold text-emerald-700 backdrop-blur-xs dark:text-emerald-200">
                松开即可添加图片作为参考底图
              </div>
            )}
            {/* Agent Header */}
            <div className="flex flex-wrap items-center justify-between gap-2.5 border-b border-neutral-200/80 px-3.5 py-3 sm:px-5 dark:border-white/8">
              <div className="flex items-center gap-2 text-xs text-neutral-600 dark:text-neutral-300">
                <Bot className="h-4 w-4 shrink-0 text-emerald-500" />
                <span className="font-semibold text-neutral-900 dark:text-neutral-50">
                  对话生图
                </span>
                <span className="hidden text-neutral-400 sm:inline">
                  · 支持多轮提问选择与拖入参考图，默认生成 1 张
                </span>
              </div>
              <div className="flex w-full flex-wrap items-center gap-2 sm:w-auto">
                <span className="text-[11px] text-neutral-400">思考模型</span>
                <div className="min-w-0 flex-1 sm:w-40 sm:flex-none">
                  <Select
                    size="sm"
                    searchable
                    menuMinWidth={280}
                    value={agentModel}
                    onChange={(value) => selectModel('agentChat', value)}
                    placeholder="暂无对话模型"
                    options={agentModelOptions}
                  />
                </div>
                <span className="text-[11px] text-neutral-400">默认出图</span>
                <div className="min-w-0 flex-1 sm:w-40 sm:flex-none">
                  <Select
                    size="sm"
                    searchable
                    menuMinWidth={280}
                    value={agentImageModel}
                    onChange={(value) => selectModel('agentImage', value)}
                    placeholder="暂无图像模型"
                    options={imageModelOptions}
                  />
                </div>
                <Tooltip content="清空当前会话并开启新对话">
                  <button
                    type="button"
                    onClick={handleResetAgentChat}
                    className="btn-secondary h-8 px-2.5 text-[11px]"
                  >
                    <RotateCcw className="h-3 w-3" />
                    新对话
                  </button>
                </Tooltip>
              </div>
            </div>

            {/* Chat Messages */}
            <div className="flex-1 space-y-4 overflow-y-auto p-4 sm:p-5">
              {agentMessages.map((msg) => {
                const linkedPending = (msg.jobIds ?? [])
                  .map((jid) => pendingJobs.find((p) => p.id === jid))
                  .filter((job): job is PendingStudioJob => job !== undefined);
                const linkedWorks = (msg.jobIds ?? []).length
                  ? works.filter((w) => msg.jobIds!.some((jid) => w.id.startsWith(`${jid}-`)))
                  : [];
                const attachedImages = (msg.referenceIds ?? []).flatMap((id) => {
                  const image = agentReferences[id];
                  return image ? [image] : [];
                });

                return (
                  <div
                    key={msg.id}
                    className={`flex gap-3 ${msg.role === 'user' ? 'justify-end' : 'justify-start'}`}
                  >
                    {msg.role === 'assistant' && (
                      <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-emerald-500/15 text-emerald-600 dark:text-emerald-400">
                        <Bot className="h-4 w-4" />
                      </div>
                    )}
                    <div
                      className={`min-w-0 max-w-2xl space-y-3 rounded-2xl px-4 py-3 text-xs leading-relaxed ${
                        msg.role === 'user'
                          ? 'border border-emerald-500/25 bg-emerald-500/10 text-neutral-900 dark:border-emerald-400/25 dark:bg-emerald-500/15 dark:text-neutral-50'
                          : 'border border-neutral-200/80 bg-neutral-50/90 text-neutral-800 dark:border-white/10 dark:bg-white/[0.04] dark:text-neutral-200'
                      }`}
                    >
                      {msg.content && (msg.role === 'assistant'
                        ? <MarkdownRenderer content={msg.content} className="[overflow-wrap:anywhere]" />
                        : <div className="whitespace-pre-wrap [overflow-wrap:anywhere]">{msg.content}</div>)}
                      <StudioReferencePreviews images={attachedImages} label="参考图" onPreview={setPreviewReference} />
                      {msg.loading && (
                        <div className="flex items-center gap-2 text-[11px] text-emerald-500">
                          <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                          正在深度构思并决策参数...
                        </div>
                      )}

                      {/* Interactive Questionnaire Tool Card */}
                      {msg.questions && msg.questions.length > 0 && (
                        <div className="space-y-3 rounded-xl border border-neutral-200/90 bg-white/90 p-3.5 dark:border-white/10 dark:bg-[#11131A]">
                          {msg.questions.map((q, qIdx) => {
                            const picked = msg.selectedAnswers?.[q.id] ?? [];
                            const customVal = msg.customAnswers?.[q.id] ?? '';
                            return (
                              <div key={q.id} className="space-y-2">
                                <div className="flex items-center justify-between gap-2">
                                  <span className="font-semibold text-neutral-900 dark:text-neutral-100">
                                    {qIdx + 1}. {q.question}
                                  </span>
                                  <span className="shrink-0 rounded bg-neutral-100 px-1.5 py-0.5 text-[10px] text-neutral-500 dark:bg-white/8 dark:text-neutral-400">
                                    {q.type === 'multiple' ? '多选' : '单选'}
                                  </span>
                                </div>
                                <div className="flex flex-wrap gap-1.5">
                                  {q.options.map((opt) => {
                                    const active = picked.includes(opt);
                                    return (
                                      <button
                                        key={opt}
                                        type="button"
                                        disabled={Boolean(msg.answersSubmitted)}
                                        onClick={() => toggleAgentQuestionOption(msg.id, q, opt)}
                                        className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1.5 text-[11px] transition ${
                                          active
                                            ? 'border-emerald-500/60 bg-emerald-500/14 font-semibold text-emerald-700 dark:text-emerald-300'
                                            : 'border-neutral-200/90 bg-neutral-50/70 text-neutral-700 hover:border-neutral-300 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300'
                                        } disabled:cursor-default disabled:opacity-80`}
                                      >
                                        {active && <Check className="h-3 w-3 shrink-0" />}
                                        <span>{opt}</span>
                                      </button>
                                    );
                                  })}
                                </div>
                                {q.allow_custom !== false && (
                                  <FormInput
                                    type="text"
                                    disabled={Boolean(msg.answersSubmitted)}
                                    value={customVal}
                                    onChange={(e) =>
                                      updateAgentQuestionCustom(msg.id, q.id, e.target.value)
                                    }
                                    placeholder="自定义补充描述（可选）..."
                                    className="input-field h-8 px-2.5 text-[11px] disabled:opacity-70"
                                  />
                                )}
                              </div>
                            );
                          })}

                          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                            {msg.answersSubmitted ? (
                              <span className="inline-flex items-center gap-1 text-[11px] font-medium text-emerald-600 dark:text-emerald-400">
                                <Check className="h-3.5 w-3.5" />
                                已提交偏好选择
                              </span>
                            ) : (
                              <>
                                <button
                                  type="button"
                                  disabled={agentSending || readingReferenceBatches > 0}
                                  onClick={() => {
                                    setAgentMessages((prev) =>
                                      prev.map((m) =>
                                        m.id === msg.id ? { ...m, answersSubmitted: true } : m,
                                      ),
                                    );
                                    void runAgentTurn('请按你最推荐的创意和参数准备待确认的生图方案。');
                                  }}
                                  className="btn-secondary h-8 px-3 text-[11px]"
                                >
                                  直接按推荐方案出图
                                </button>
                                <button
                                  type="button"
                                  disabled={agentSending}
                                  onClick={() => void handleSubmitAgentQuestions(msg)}
                                  className="btn-primary h-8 px-3.5 text-[11px]"
                                >
                                  提交回答并继续
                                </button>
                              </>
                            )}
                          </div>
                        </div>
                      )}

                      {/* AI Planned Tasks Summary */}
                      {msg.tasks && msg.tasks.length > 0 && (
                        <div className="space-y-2">
                          {msg.tasks.map((t, idx) => {
                            const jobId = msg.jobIds?.[idx];
                            const job = linkedPending.find(({ id }) => id === jobId);
                            const work = jobId ? linkedWorks.find(({ id }) => id.startsWith(`${jobId}-`)) : undefined;
                            const references = job?.reference_images ?? work?.referenceImages ?? (idx === 0
                              ? (msg.taskReferenceIds ?? []).flatMap((id) => agentReferences[id] ? [agentReferences[id]] : [])
                              : []);
                            return <div
                              key={idx}
                              className="rounded-xl border border-neutral-200/70 bg-white/80 p-2.5 text-[11px] text-neutral-600 dark:border-white/8 dark:bg-black/30 dark:text-neutral-300"
                            >
                              <div className="mb-1 flex flex-wrap items-center justify-between gap-1.5">
                                <span className="font-semibold text-emerald-600 dark:text-emerald-400">
                                  {t.title || `生成任务 #${idx + 1}`}
                                </span>
                                <span className="font-mono-num text-[10px] text-neutral-400">
                                  {[
                                    t.model || agentImageModel,
                                    t.size || '1024x1024',
                                    t.quality || 'high',
                                    t.complexity && t.complexity !== 'auto'
                                      ? `复杂度 ${t.complexity}`
                                      : null,
                                    `${t.n ?? 1} 张`,
                                  ]
                                    .filter(Boolean)
                                    .join(' · ')}
                                </span>
                              </div>
                              <div className="font-mono-num line-clamp-3 text-[11px]">
                                {t.prompt}
                              </div>
                              {references.length > 0 && (
                                <div className="mt-2">
                                  <StudioReferencePreviews images={references} label="生成使用的参考图" onPreview={setPreviewReference} />
                                </div>
                              )}
                            </div>;
                          })}
                        </div>
                      )}

                      {msg.plan === 'pending' && msg.tasks && (
                        <AgentImageConfirmation
                          apiKey={studioKey}
                          tasks={msg.tasks.slice(msg.jobIds?.length ?? 0)}
                          referenceCount={msg.taskReferenceIds?.length ?? 0}
                          submitting={submittingPlanId === msg.id}
                          anotherPlanSubmitting={submittingPlanId !== null && submittingPlanId !== msg.id}
                          onConfirm={() => void confirmAgentPlan(msg)}
                          onCancel={() => setAgentMessages((previous) => previous.map((current) => current.id === msg.id
                            ? { ...current, plan: 'cancelled' }
                            : current))}
                        />
                      )}
                      {msg.plan === 'cancelled' && <p className="text-neutral-500">未提交的任务已取消</p>}

                      {/* Live Pending Jobs inside Agent Bubble */}
                      {linkedPending.length > 0 && (
                        <div className="flex flex-wrap gap-2">
                          {linkedPending.map((pj) => (
                            <div
                              key={pj.id}
                              className="inline-flex items-center gap-2 rounded-xl border border-emerald-500/35 bg-emerald-500/10 px-3 py-1.5 text-[11px] text-emerald-700 dark:text-emerald-300"
                            >
                              <Loader2 className="h-3.5 w-3.5 animate-spin" />
                              <span>{pj.model} 生成中...</span>
                            </div>
                          ))}
                        </div>
                      )}

                      {/* Finished Images synced into Agent Bubble */}
                      {linkedWorks.length > 0 && (
                        <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3">
                          {linkedWorks.map((img) =>
                            img.status === 'failed' || !img.imageDataUrl ? (
                              <div
                                key={img.id}
                                className="rounded-xl border border-rose-500/30 bg-rose-500/8 p-2.5 text-[11px] text-rose-600 dark:text-rose-300"
                              >
                                <button
                                  type="button"
                                  className="block w-full truncate text-left hover:underline"
                                  onClick={() => setLightboxWork(img)}
                                >
                                  生成失败 · 查看详情
                                </button>
                                <button
                                  type="button"
                                  className="btn-secondary mt-2 px-2 py-1 text-[11px]"
                                  onClick={() => void handleRetryWork(img)}
                                >
                                  <RotateCcw className="h-3 w-3" />
                                  重新生成
                                </button>
                              </div>
                            ) : (
                              <div
                                key={img.id}
                                onClick={() => {
                                  setCopiedPrompt(false);
                                  setLightboxWork(img);
                                }}
                                className="group cursor-pointer overflow-hidden rounded-xl border border-neutral-200/80 bg-neutral-100 dark:border-white/10 dark:bg-black/20"
                              >
                                <SafeImage
                                  src={img.imageDataUrl}
                                  alt={img.prompt}
                                  fallbackSize="sm"
                                  className="aspect-square w-full object-cover transition group-hover:scale-[1.03]"
                                />
                              </div>
                            ),
                          )}
                        </div>
                      )}
                    </div>
                    {msg.role === 'user' && (
                      <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-gradient-to-br from-emerald-500 to-cyan-500 text-white">
                        <User className="h-4 w-4" />
                      </div>
                    )}
                  </div>
                );
              })}
              <div ref={agentBottomRef} />
            </div>

            {/* Agent Input + Reference Attachment Preview */}
            <div className="space-y-2 border-t border-neutral-200/80 p-3.5 dark:border-white/8">
              {refImages.length > 0 && (
                <div className="flex flex-wrap items-center gap-2">
                  {refImages.map((item, idx) => (
                    <div
                      key={item.id}
                      className="group relative h-11 w-11 shrink-0 overflow-hidden rounded-lg border border-neutral-200/90 bg-neutral-100 dark:border-white/12 dark:bg-black/40"
                    >
                      <SafeImage
                        src={item.src}
                        alt={item.name}
                        fallbackSize="xs"
                        className="h-full w-full object-cover"
                      />
                      <span className="font-mono-num pointer-events-none absolute bottom-0.5 left-0.5 rounded bg-black/75 px-1 text-[8px] font-semibold text-white">
                        图{idx + 1}
                      </span>
                      <button
                        type="button"
                        onClick={() => setRefImages((prev) => prev.filter((x) => x.id !== item.id))}
                        aria-label="移除参考图"
                        className="absolute top-0.5 right-0.5 flex h-3.5 w-3.5 items-center justify-center rounded-full bg-black/75 text-white transition hover:bg-rose-500"
                      >
                        <X className="h-2.5 w-2.5" />
                      </button>
                    </div>
                  ))}
                  <span className="rounded-md bg-sky-500/12 px-2 py-0.5 text-[10px] text-sky-600 dark:text-sky-300">
                    已附加 {refImages.length} 张参考图
                  </span>
                </div>
              )}
              <div className="flex min-w-0 items-center gap-1.5 sm:gap-2">
                <Tooltip content="上传参考图片">
                  <button
                    type="button"
                    aria-label="上传参考图"
                    onClick={() => fileInputRef.current?.click()}
                    className="btn-secondary h-10 shrink-0 gap-1.5 px-2.5"
                  >
                    <ImagePlus className="h-4 w-4" />
                    <span className="hidden text-xs sm:inline">参考图</span>
                  </button>
                </Tooltip>
                <Tooltip content="添加参考图链接">
                  <button
                    type="button"
                    aria-label="添加参考图链接"
                    onClick={() => setUrlModalOpen(true)}
                    className="btn-secondary h-10 w-8 shrink-0 p-0"
                  >
                    <Link2 className="h-4 w-4" />
                  </button>
                </Tooltip>
                <FormInput
                  value={agentInput}
                  autoComplete="off"
                  autoCorrect="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  {...{ writingsuggestions: 'false' }}
                  onChange={(e) => setAgentInput(e.target.value)}
                  onPaste={(e) => {
                    const files = e.clipboardData?.files;
                    if (files && files.length > 0) {
                      const hasImg = Array.from(files).some((f) => f.type.startsWith('image/'));
                      if (hasImg) {
                        e.preventDefault();
                        addReferenceFiles(files, 'paste');
                      }
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                      e.preventDefault();
                      void handleAgentSend();
                    }
                  }}
                  placeholder={refImages.length ? '描述想保留或修改的内容' : '描述画面，可拖入或粘贴图片'}
                  className="input-field h-10 min-w-0 flex-1 text-xs"
                />
                <button
                  type="button"
                  disabled={agentSending || readingReferenceBatches > 0 || !agentInput.trim()}
                  onClick={() => void handleAgentSend()}
                  className="btn-primary h-10 shrink-0 px-3 text-xs disabled:opacity-50 sm:px-4"
                >
                  <Send className="h-3.5 w-3.5" />
                  {agentSending ? '思考中' : '发送'}
                </button>
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Shared Hidden File Input (available in both Gallery and Agent tabs) */}
      <FormInput
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        className="hidden"
        onChange={(e) => {
          if (e.target.files?.length) {
            addReferenceFiles(e.target.files, 'upload');
          }
          e.target.value = '';
        }}
      />

      {/* Floating Sticky Bottom Composer Bar + Centered Pill Batch Bar */}
      {tab === 'gallery' && (
        <div className="sticky bottom-2 z-20 mx-auto w-full max-w-6xl sm:bottom-4">
          {batchMode && (
            <div className="mb-2.5 flex justify-center">
              <div className="inline-flex items-center gap-1 rounded-2xl border border-neutral-200/90 bg-white/95 px-2 py-1.5 shadow-xl backdrop-blur-xl dark:border-white/12 dark:bg-[#181920]/95">
                <Tooltip content="退出批量选择">
                  <button
                    type="button"
                    onClick={() => {
                      setBatchMode(false);
                      setSelectedWorkIds([]);
                    }}
                    className="flex h-8 w-8 items-center justify-center rounded-xl text-neutral-500 transition hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-300 dark:hover:bg-white/10 dark:hover:text-white"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </Tooltip>

                <span className="mx-0.5 h-4 w-px bg-neutral-200 dark:bg-white/10" />

                <Tooltip
                  content={
                    filteredWorks.length > 0 &&
                    filteredWorks.every((w) => selectedWorkIds.includes(w.id))
                      ? '取消全选'
                      : '全选当前作品'
                  }
                >
                  <button
                    type="button"
                    onClick={handleSelectAllFiltered}
                    className={`flex h-8 w-8 items-center justify-center rounded-xl transition ${
                      filteredWorks.length > 0 &&
                      filteredWorks.every((w) => selectedWorkIds.includes(w.id))
                        ? 'bg-blue-500/15 text-blue-600 dark:text-blue-400'
                        : 'text-sky-600 hover:bg-sky-500/10 dark:text-sky-400'
                    }`}
                  >
                    <CheckSquare className="h-4 w-4" />
                  </button>
                </Tooltip>

                <Tooltip content="反选当前作品">
                  <button
                    type="button"
                    onClick={handleInvertSelection}
                    className="flex h-8 w-8 items-center justify-center rounded-xl text-indigo-500 transition hover:bg-indigo-500/10 dark:text-indigo-400"
                  >
                    <Repeat2 className="h-4 w-4" />
                  </button>
                </Tooltip>

                <span className="mx-0.5 h-4 w-px bg-neutral-200 dark:bg-white/10" />

                <Tooltip content="批量收藏 / 取消收藏">
                  <button
                    type="button"
                    disabled={selectedWorkIds.length === 0}
                    onClick={() => void handleBatchFavorite()}
                    className="flex h-8 w-8 items-center justify-center rounded-xl text-amber-500 transition hover:bg-amber-500/12 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    <Star className="h-4 w-4" />
                  </button>
                </Tooltip>

                <Tooltip content="批量下载原图">
                  <button
                    type="button"
                    disabled={selectedWorkIds.length === 0}
                    onClick={handleBatchDownload}
                    className="flex h-8 w-8 items-center justify-center rounded-xl text-emerald-600 transition hover:bg-emerald-500/12 disabled:cursor-not-allowed disabled:opacity-40 dark:text-emerald-400"
                  >
                    <Download className="h-4 w-4" />
                  </button>
                </Tooltip>

                <span className="mx-0.5 h-4 w-px bg-neutral-200 dark:bg-white/10" />

                <Tooltip content="批量删除选中作品">
                  <button
                    type="button"
                    disabled={selectedWorkIds.length === 0}
                    onClick={() => void handleBatchDelete()}
                    className="flex h-8 w-8 items-center justify-center rounded-xl text-rose-500 transition hover:bg-rose-500/12 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    <Trash2 className="h-4 w-4" />
                  </button>
                </Tooltip>

                <span className="font-mono-num ml-1 rounded-lg bg-neutral-100 px-2 py-0.5 text-[11px] font-medium text-neutral-600 dark:bg-white/8 dark:text-neutral-300">
                  {selectedWorkIds.length}/{filteredWorks.length}
                </span>
              </div>
            </div>
          )}
          <div
            onDragEnter={(e) => {
              e.preventDefault();
              dragCounterRef.current += 1;
              if (e.dataTransfer?.types?.includes('Files')) {
                setDragActive(true);
              }
            }}
            onDragOver={(e) => {
              e.preventDefault();
              if (!dragActive && e.dataTransfer?.types?.includes('Files')) {
                setDragActive(true);
              }
            }}
            onDragLeave={(e) => {
              e.preventDefault();
              dragCounterRef.current = Math.max(0, dragCounterRef.current - 1);
              if (dragCounterRef.current === 0) {
                setDragActive(false);
              }
            }}
            onDrop={(e) => {
              e.preventDefault();
              dragCounterRef.current = 0;
              setDragActive(false);
              if (e.dataTransfer?.files?.length) {
                addReferenceFiles(e.dataTransfer.files, 'drop');
              }
            }}
            className={`relative rounded-2xl border bg-white/95 p-2.5 shadow-2xl shadow-black/10 backdrop-blur-xl transition sm:p-3.5 dark:bg-[#141418]/95 dark:shadow-black/60 ${
              dragActive
                ? 'border-emerald-500 ring-2 ring-emerald-500/30'
                : 'border-neutral-200/90 dark:border-white/12'
            }`}
          >
            {dragActive && (
              <div className="pointer-events-none absolute inset-0 z-40 flex items-center justify-center rounded-2xl border-2 border-dashed border-emerald-500 bg-emerald-500/12 backdrop-blur-xs">
                <div className="rounded-xl bg-white/95 px-4 py-2 text-xs font-semibold text-emerald-700 shadow-lg dark:bg-[#141418]/95 dark:text-emerald-300">
                  松手即可添加为参考图
                </div>
              </div>
            )}

            {/* "@" Mention Autocomplete Popover */}
            {mentionState && (
              <div className="absolute inset-x-2.5 bottom-full z-40 mb-2 rounded-2xl border border-neutral-200/90 bg-white/98 p-2 shadow-2xl backdrop-blur-xl sm:inset-x-auto sm:left-3.5 sm:w-80 dark:border-white/12 dark:bg-[#18181D]/98">
                <div className="mb-1 flex items-center justify-between px-2 py-0.5 text-[10px] font-medium text-neutral-400">
                  <span>选择要引用的参考图</span>
                  <span>↑↓ 切换 · Enter 插入</span>
                </div>
                {refImages.length === 0 ? (
                  <div className="space-y-2 rounded-xl bg-neutral-50/80 p-2.5 text-[11px] text-neutral-500 dark:bg-white/[0.04] dark:text-neutral-400">
                    <div>暂未添加参考图，请先上传、拖入、粘贴或添加图片链接：</div>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          setMentionState(null);
                          fileInputRef.current?.click();
                        }}
                        className="btn-secondary h-7 flex-1 px-2 text-[11px]"
                      >
                        <Upload className="h-3 w-3" />
                        上传图片
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          setMentionState(null);
                          setUrlModalOpen(true);
                        }}
                        className="btn-secondary h-7 flex-1 px-2 text-[11px]"
                      >
                        <Link2 className="h-3 w-3" />
                        添加链接
                      </button>
                    </div>
                  </div>
                ) : filteredMentionRefs.length === 0 ? (
                  <div className="px-2 py-2 text-[11px] text-neutral-400">
                    没有匹配「@{mentionState.query}」的参考图
                  </div>
                ) : (
                  <div className="max-h-52 space-y-1 overflow-y-auto">
                    {filteredMentionRefs.map((entry, listIdx) => {
                      const active = listIdx === mentionIndex;
                      return (
                        <button
                          key={entry.img.id}
                          type="button"
                          onMouseDown={(e) => {
                            e.preventDefault();
                            applyMentionSelection(entry.idx);
                          }}
                          className={`flex w-full items-center gap-2.5 rounded-xl px-2 py-1.5 text-left text-xs transition ${
                            active
                              ? 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                              : 'text-neutral-700 hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/6'
                          }`}
                        >
                          <SafeImage
                            src={entry.img.src}
                            alt={entry.img.name}
                            fallbackSize="xs"
                            className="h-8 w-8 shrink-0 rounded-lg border border-neutral-200/80 object-cover dark:border-white/10"
                          />
                          <div className="min-w-0 flex-1">
                            <div className="font-mono-num text-xs font-semibold">
                              {entry.tag}
                            </div>
                            <div className="truncate text-[10px] text-neutral-400">
                              {entry.img.name}
                            </div>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            )}

            {/* Multi-Reference Image Thumbnails */}
            {refImages.length > 0 && (
              <div className="mb-2.5 flex flex-wrap items-center gap-2">
                {refImages.map((item, idx) => (
                  <Tooltip key={item.id} content={`${item.name}（点击插入 @图${idx + 1}）`}>
                    <div className="group relative h-14 w-14 shrink-0 overflow-hidden rounded-xl border border-neutral-200/90 bg-neutral-100 dark:border-white/12 dark:bg-black/40">
                      <button
                        type="button"
                        onClick={() => insertTextAtCursor(`@图${idx + 1} `)}
                        className="block h-full w-full focus:outline-none"
                      >
                        <SafeImage
                          src={item.src}
                          alt={item.name}
                          fallbackSize="sm"
                          className="h-full w-full object-cover transition group-hover:scale-105"
                        />
                      </button>
                      <span className="font-mono-num pointer-events-none absolute bottom-0.5 left-0.5 rounded bg-black/75 px-1 py-px text-[9px] leading-tight font-semibold text-white">
                        @图{idx + 1}
                      </span>
                      <Tooltip content="移除该参考图">
                        <button
                          type="button"
                          onClick={() =>
                            setRefImages((prev) => prev.filter((x) => x.id !== item.id))
                          }
                          className="absolute top-0.5 right-0.5 flex h-4 w-4 items-center justify-center rounded-full bg-black/70 text-white transition hover:bg-rose-500"
                        >
                          <X className="h-2.5 w-2.5" />
                        </button>
                      </Tooltip>
                    </div>
                  </Tooltip>
                ))}
                <span className="text-[10px] text-neutral-400">
                  点击缩略图或输入 <code className="font-mono-num">@</code> 引用参考图 · 支持拖入/粘贴
                </span>
              </div>
            )}

            <div className="flex items-start gap-2">
              <FormTextarea
                ref={textareaRef}
                rows={2}
                value={prompt}
                onChange={(e) => {
                  const val = e.target.value;
                  setPrompt(val);
                  updateMentionFromCaret(val, e.target.selectionStart);
                }}
                onClick={(e) => updateMentionFromCaret(e.currentTarget.value, e.currentTarget.selectionStart)}
                onKeyUp={(e) => {
                  if (['ArrowUp', 'ArrowDown', 'Enter', 'Tab', 'Escape'].includes(e.key)) return;
                  updateMentionFromCaret(e.currentTarget.value, e.currentTarget.selectionStart);
                }}
                onPaste={(e) => {
                  const items = Array.from(e.clipboardData?.items ?? []);
                  const files = items
                    .filter((it) => it.kind === 'file' && it.type.startsWith('image/'))
                    .map((it) => it.getAsFile())
                    .filter((f): f is File => Boolean(f));
                  if (files.length > 0) {
                    e.preventDefault();
                    addReferenceFiles(files, 'paste');
                  }
                }}
                onKeyDown={(e) => {
                  if (mentionState) {
                    if (e.key === 'Escape') {
                      e.preventDefault();
                      setMentionState(null);
                      return;
                    }
                    if (filteredMentionRefs.length > 0) {
                      if (e.key === 'ArrowDown') {
                        e.preventDefault();
                        setMentionIndex((i) => (i + 1) % filteredMentionRefs.length);
                        return;
                      }
                      if (e.key === 'ArrowUp') {
                        e.preventDefault();
                        setMentionIndex(
                          (i) => (i - 1 + filteredMentionRefs.length) % filteredMentionRefs.length,
                        );
                        return;
                      }
                      if (e.key === 'Enter' || e.key === 'Tab') {
                        e.preventDefault();
                        const chosen = filteredMentionRefs[mentionIndex] ?? filteredMentionRefs[0];
                        if (chosen) applyMentionSelection(chosen.idx);
                        return;
                      }
                    }
                  }
                  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                    e.preventDefault();
                    void handleGenerate();
                  }
                }}
                placeholder="描述想生成的画面（支持拖入/粘贴图片，输入 @ 引用参考图），Ctrl+Enter 出图..."
                className="w-full resize-none bg-transparent px-1.5 py-1 text-xs leading-relaxed text-neutral-900 placeholder:text-neutral-400 focus:outline-none dark:text-neutral-100"
              />
              {prompt && (
                <Tooltip content="清空提示词">
                  <button
                    type="button"
                    onClick={() => {
                      setPrompt('');
                      setMentionState(null);
                    }}
                    className="rounded-lg p-1 text-neutral-400 hover:bg-neutral-100 hover:text-neutral-700 dark:hover:bg-white/10 dark:hover:text-white"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </Tooltip>
              )}
            </div>

            <div className="mt-2.5 flex flex-wrap items-center gap-1.5 border-t border-neutral-200/70 pt-2.5 dark:border-white/8">
                <Select
                  size="xs"
                  fitWidth
                  searchable
                  menuMinWidth={300}
                  className="max-w-full shrink-0 sm:max-w-[215px]"
                  value={model}
                  onChange={(value) => selectModel('gallery', value)}
                  placeholder={loadingModels ? '加载模型中...' : '暂无可用图像模型'}
                  options={imageModelOptions}
                />

                {/* Size Picker Trigger (opens gpt_image_playground style Size Modal) */}
                <Tooltip content="设置生成分辨率或纵横比">
                  <button
                    type="button"
                    onClick={() => setSizeModalOpen(true)}
                    className="pill-btn h-8 shrink-0 whitespace-nowrap px-2.5 text-[11px]"
                  >
                    <Maximize2 className="h-3 w-3 text-neutral-400" />
                    <span className="text-neutral-500 dark:text-neutral-400">尺寸</span>
                    <span className="font-mono-num font-medium text-neutral-800 dark:text-neutral-100">
                      {formatSizeBadge(effectiveSize)}
                    </span>
                    <ChevronDown className="h-3 w-3 text-neutral-400" />
                  </button>
                </Tooltip>

                {/* Model-adaptive Quality */}
                <Select
                  size="xs"
                  fitWidth
                  className="shrink-0"
                  prefix="质量"
                  value={quality}
                  onChange={setQuality}
                  options={caps.qualities.map((q) => ({ value: q, label: q }))}
                />

                {/* Complexity unlocked on gpt-image-2.6+ */}
                {caps.supportsComplexity && (
                  <Select
                    size="xs"
                    fitWidth
                    className="shrink-0"
                    prefix="复杂度"
                    value={complexity}
                    onChange={setComplexity}
                    options={caps.complexities.map((c) => ({ value: c, label: c }))}
                  />
                )}

                <Select
                  size="xs"
                  fitWidth
                  className="shrink-0"
                  prefix="数量"
                  value={count}
                  onChange={setCount}
                  options={COUNT_OPTIONS}
                />

                {/* More options pill */}
                <div className="static shrink-0 sm:relative" ref={moreOptsRef}>
                  <button
                    type="button"
                    onClick={() => setShowMoreOpts((v) => !v)}
                    className="pill-btn h-8 whitespace-nowrap px-2.5 text-[11px]"
                  >
                    <SlidersHorizontal className="h-3 w-3 text-neutral-400" />
                    更多 · {outputFormat.toUpperCase()}
                    {caps.supportsBackground ? ` · ${BACKGROUND_LABELS[bgMode] || bgMode}` : ''}
                    {caps.supportsModeration && moderation !== 'auto'
                      ? ` · 审核 ${moderation}`
                      : ''}
                    {caps.supportsThinkingLevel && thinkingLevel !== 'auto'
                      ? ` · 思考 ${thinkingLevel}`
                      : ''}
                  </button>
                  {showMoreOpts && (
                    <div className="absolute inset-x-2.5 bottom-full z-30 mb-2 space-y-3 rounded-2xl border border-neutral-200/90 bg-white p-3.5 shadow-2xl sm:inset-x-auto sm:right-0 sm:bottom-10 sm:left-auto sm:mb-0 sm:w-72 dark:border-white/12 dark:bg-[#18181D]">
                      <div>
                        <div className="mb-1.5 text-[11px] font-medium text-neutral-500">
                          输出格式
                        </div>
                        <SegmentedControl
                          layoutId="studio-fmt"
                          size="sm"
                          fullWidth
                          value={outputFormat}
                          onChange={setOutputFormat}
                          options={caps.outputFormats.map((fmt) => ({
                            value: fmt,
                            label: fmt.toUpperCase(),
                          }))}
                        />
                      </div>

                      {caps.supportsBackground && (
                        <div>
                          <div className="mb-1.5 text-[11px] font-medium text-neutral-500">
                            背景
                          </div>
                          <SegmentedControl
                            layoutId="studio-bg"
                            size="sm"
                            fullWidth
                            value={bgMode}
                            onChange={setBgMode}
                            options={caps.backgrounds.map((bg) => ({
                              value: bg,
                              label: BACKGROUND_LABELS[bg] || bg,
                            }))}
                          />
                        </div>
                      )}

                      {caps.supportsModeration && (
                        <div>
                          <div className="mb-1.5 text-[11px] font-medium text-neutral-500">
                            审核等级
                          </div>
                          <SegmentedControl
                            layoutId="studio-mod"
                            size="sm"
                            fullWidth
                            value={moderation}
                            onChange={setModeration}
                            options={caps.moderations.map((m) => ({
                              value: m,
                              label: m,
                            }))}
                          />
                        </div>
                      )}

                      {caps.supportsThinkingLevel && (
                        <div>
                          <div className="mb-1.5 text-[11px] font-medium text-neutral-500">
                            思考等级 (Thinking)
                          </div>
                          <Select
                            size="sm"
                            value={thinkingLevel}
                            onChange={setThinkingLevel}
                            options={caps.thinkingLevels.map((lvl) => ({
                              value: lvl,
                              label: lvl,
                            }))}
                          />
                        </div>
                      )}
                    </div>
                  )}
                </div>

              <div className="ml-auto flex shrink-0 items-center gap-1.5">
                <div className="relative" ref={addRefMenuRef}>
                  <button
                    type="button"
                    aria-label="添加参考图"
                    onClick={() => setAddRefMenuOpen((v) => !v)}
                    className="flex h-8 w-8 items-center justify-center rounded-xl border border-neutral-200/90 bg-neutral-50 text-neutral-600 transition hover:bg-neutral-100 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300 dark:hover:bg-white/12"
                  >
                    <Plus className="h-4 w-4" />
                  </button>
                  {addRefMenuOpen && (
                    <div className="absolute right-0 bottom-10 z-30 w-44 rounded-2xl border border-neutral-200/90 bg-white p-1.5 shadow-2xl dark:border-white/12 dark:bg-[#18181D]">
                      <button
                        type="button"
                        onClick={() => {
                          setAddRefMenuOpen(false);
                          fileInputRef.current?.click();
                        }}
                        className="flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-left text-xs font-medium text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
                      >
                        <Upload className="h-3.5 w-3.5 text-neutral-400" />
                        上传图片
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          setAddRefMenuOpen(false);
                          setUrlModalOpen(true);
                        }}
                        className="flex w-full items-center gap-2 rounded-xl px-2.5 py-2 text-left text-xs font-medium text-neutral-700 transition hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8"
                      >
                        <Link2 className="h-3.5 w-3.5 text-neutral-400" />
                        添加图片链接
                      </button>
                    </div>
                  )}
                </div>
                <Tooltip content="立即生成">
                  <button
                    type="button"
                    aria-label="生成图片"
                    disabled={generating || readingReferenceBatches > 0}
                    onClick={() => void handleGenerate()}
                    className="flex h-8 w-10 items-center justify-center rounded-xl bg-sky-500 text-white shadow-sm transition hover:bg-sky-400 disabled:opacity-50"
                  >
                    {generating ? (
                      <RefreshCw className="h-4 w-4 animate-spin" />
                    ) : (
                      <ArrowRight className="h-4 w-4" />
                    )}
                  </button>
                </Tooltip>
              </div>
            </div>
            <div className="mt-2 flex justify-end">
              <StudioEstimateLabel quote={galleryQuote} />
            </div>
          </div>
        </div>
      )}

      {/* Figure 1 Split Detail Modal */}
      <Dialog
        open={Boolean(lightboxWork)}
        onClose={() => setLightboxWork(null)}
        hideHeader
        noPadding
        maxWidthClass="max-w-5xl"
      >
        {lightboxWork && (
          <div className="grid grid-cols-1 md:grid-cols-[minmax(0,1.25fr)_minmax(320px,0.95fr)]">
            {/* Left Stage: Image + Overlay Ratio/Size & Quick Download */}
            <div className="relative flex min-h-[280px] items-center justify-center bg-neutral-100 p-4 sm:min-h-[460px] dark:bg-[#0D0E12]">
              {lightboxWork.status === 'failed' ? (
                <div className="flex flex-col items-center gap-2 text-rose-600 dark:text-rose-300">
                  <AlertCircle className="h-8 w-8" />
                  <span className="text-sm font-semibold">生成失败</span>
                </div>
              ) : <SafeImage
                src={lightboxWork.imageDataUrl}
                alt={lightboxWork.prompt}
                fallbackSize="md"
                className="max-h-[72vh] w-full rounded-xl object-contain"
                fallbackClassName="flex h-64 w-full flex-col items-center justify-center"
              />}
              <div className="absolute top-3 left-3 flex flex-wrap items-center gap-1.5">
                <span className="font-mono-num rounded-md bg-black/65 px-2 py-0.5 text-[11px] font-medium text-white backdrop-blur-xs">
                  {lightboxWork.aspectRatio || sizeToRatio(lightboxWork.size)}
                </span>
                <span className="font-mono-num rounded-md bg-black/65 px-2 py-0.5 text-[11px] font-medium text-white backdrop-blur-xs">
                  {lightboxWork.size}
                </span>
              </div>
              {lightboxWork.imageDataUrl && (
                <div className="absolute top-3 right-3 flex items-center gap-1.5">
                  <Tooltip content="复制图片">
                    <button
                      type="button"
                      aria-label="复制图片"
                      onClick={() => void handleCopyImage(lightboxWork)}
                      className="flex h-8 w-8 items-center justify-center rounded-lg bg-black/60 text-white backdrop-blur-xs transition hover:bg-black/80"
                    >
                      <Copy className="h-4 w-4" />
                    </button>
                  </Tooltip>
                  <Tooltip content="下载原图">
                    <button
                      type="button"
                      aria-label="下载原图"
                      onClick={() => handleDownload(lightboxWork)}
                      className="flex h-8 w-8 items-center justify-center rounded-lg bg-black/60 text-white backdrop-blur-xs transition hover:bg-black/80"
                    >
                      <Download className="h-4 w-4" />
                    </button>
                  </Tooltip>
                </div>
              )}
            </div>

            {/* Right Panel: Input Content, Parameters Grid, Actions */}
            <div className="flex flex-col justify-between gap-4 border-t border-neutral-200/80 p-5 md:border-t-0 md:border-l dark:border-white/10">
              <div className="space-y-4">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex items-center gap-2 text-xs text-neutral-500 dark:text-neutral-400">
                    <span>输入内容</span>
                    <Tooltip content="复制提示词">
                      <button
                        type="button"
                        onClick={async () => {
                          if (!await copyTextToClipboard(lightboxWork.prompt)) return;
                          setCopiedPrompt(true);
                          window.setTimeout(() => setCopiedPrompt(false), 1800);
                        }}
                        className="rounded p-1 transition hover:bg-neutral-100 hover:text-neutral-800 dark:hover:bg-white/8 dark:hover:text-white"
                      >
                        {copiedPrompt ? (
                          <Check className="h-3.5 w-3.5 text-emerald-500" />
                        ) : (
                          <Copy className="h-3.5 w-3.5" />
                        )}
                      </button>
                    </Tooltip>
                  </div>
                  <button
                    type="button"
                    onClick={() => setLightboxWork(null)}
                    className="rounded-lg p-1 text-neutral-400 transition hover:bg-neutral-100 hover:text-neutral-700 dark:hover:bg-white/10 dark:hover:text-neutral-100"
                    aria-label="关闭详情"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </div>

                {lightboxWork.status === 'failed' && (
                  <div className="rounded-xl border border-rose-500/25 bg-rose-500/8 p-3 text-xs leading-relaxed text-rose-700 dark:text-rose-300">
                    {lightboxWork.errorMessage || '图像生成失败，请重试'}
                  </div>
                )}
                <p className="max-h-28 overflow-y-auto text-sm leading-relaxed font-semibold text-neutral-900 dark:text-neutral-50">
                  {lightboxWork.prompt}
                </p>

                <div className="space-y-2">
                  <div className="text-xs text-neutral-500 dark:text-neutral-400">参数配置</div>
                  <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2.5 dark:border-white/8 dark:bg-white/[0.04]">
                    <div className="text-[10px] text-neutral-400">来源</div>
                    <div className="font-mono-num mt-0.5 truncate text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                      {lightboxWork.source === 'agent' ? 'Agent 导演' : '画廊工作台'} ·{' '}
                      {lightboxWork.model}
                    </div>
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">尺寸</div>
                      <div className="font-mono-num mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {lightboxWork.size}
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">质量</div>
                      <div className="font-mono-num mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {lightboxWork.quality || 'high'}
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">格式</div>
                      <div className="font-mono-num mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {lightboxWork.outputFormat || 'png'}
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">背景</div>
                      <div className="mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {BACKGROUND_LABELS[lightboxWork.background || 'auto'] ||
                          lightboxWork.background ||
                          '自动'}
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">复杂度</div>
                      <div className="font-mono-num mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {lightboxWork.complexity || 'auto'}
                      </div>
                    </div>
                    <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/80 px-3 py-2 dark:border-white/8 dark:bg-white/[0.04]">
                      <div className="text-[10px] text-neutral-400">参考底图</div>
                      <div className="font-mono-num mt-0.5 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                        {(lightboxWork.referenceImages?.length ?? 0) > 0
                          ? `${lightboxWork.referenceImages!.length} 张`
                          : '无'}
                      </div>
                    </div>
                  </div>
                </div>
              </div>

              <div className="space-y-3 border-t border-neutral-200/70 pt-3 dark:border-white/8">
                <div className="font-mono-num text-[11px] text-neutral-400">
                  创建于 {new Date(lightboxWork.createdAt).toLocaleString('zh-CN')} · 耗时{' '}
                  {formatDuration(lightboxWork.latencyMs)}
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  {lightboxWork.status === 'failed' && (
                    <button
                      type="button"
                      onClick={() => void handleRetryWork(lightboxWork)}
                      className="btn-primary h-9 flex-1 gap-1.5 px-3 text-xs"
                    >
                      <RotateCcw className="h-3.5 w-3.5" />
                      重新生成
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => handleReuseParams(lightboxWork)}
                    className="btn-secondary h-9 flex-1 gap-1.5 px-3 text-xs"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    复用配置
                  </button>
                  {lightboxWork.imageDataUrl && <button
                    type="button"
                    onClick={() => handleUseAsReference(lightboxWork)}
                    className="inline-flex h-9 flex-1 items-center justify-center gap-1.5 rounded-[10px] border border-emerald-500/35 bg-emerald-500/12 px-3 text-xs font-semibold text-emerald-700 transition hover:bg-emerald-500/20 dark:text-emerald-300"
                  >
                    <Pencil className="h-3.5 w-3.5" />
                    {tab === 'agent' ? '添加到对话参考图' : '编辑输出'}
                  </button>}
                  <button
                    type="button"
                    onClick={() => void handleSingleDeleteClick(lightboxWork)}
                    className={`inline-flex h-9 items-center justify-center gap-1.5 rounded-[10px] border px-3 text-xs font-medium transition ${
                      pendingDeleteId === lightboxWork.id
                        ? 'border-rose-500 bg-rose-500 text-white'
                        : 'border-rose-500/30 bg-rose-500/10 text-rose-600 hover:bg-rose-500/18 dark:text-rose-300'
                    }`}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    {pendingDeleteId === lightboxWork.id ? '确认删除' : '删除任务'}
                  </button>
                  <Tooltip content={lightboxWork.favorite ? '取消收藏' : '收藏作品'}>
                    <button
                      type="button"
                      onClick={() => void handleToggleFavorite(lightboxWork.id)}
                      className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] border transition ${
                        lightboxWork.favorite
                          ? 'border-amber-500/50 bg-amber-500/15 text-amber-500'
                          : 'border-neutral-200/80 bg-white text-neutral-400 hover:text-amber-500 dark:border-white/10 dark:bg-white/[0.04]'
                      }`}
                    >
                      <Star className={`h-4 w-4 ${lightboxWork.favorite ? 'fill-amber-400' : ''}`} />
                    </button>
                  </Tooltip>
                </div>
              </div>
            </div>
          </div>
        )}
      </Dialog>

      <Dialog
        open={Boolean(previewReference)}
        onClose={() => setPreviewReference(null)}
        title="参考图"
        maxWidthClass="max-w-3xl"
      >
        {previewReference && (
          <div className="space-y-3">
            <SafeImage
              src={previewReference.src}
              alt={previewReference.name}
              className="mx-auto max-h-[65dvh] max-w-full rounded-xl object-contain"
            />
            <div className="flex justify-end">
              <button
                type="button"
                className="btn-secondary h-9 px-3 text-xs"
                onClick={() => {
                  if (attachExistingReference(previewReference, 'gallery')) setPreviewReference(null);
                }}
              >
                <ImagePlus className="h-4 w-4" />
                用于下一轮
              </button>
            </div>
          </div>
        )}
      </Dialog>

      {/* Size Picker Dialog (auto | 1K/2K/4K tier+ratio | custom WxH) */}
      <Dialog
        open={sizeModalOpen}
        onClose={() => setSizeModalOpen(false)}
        title="尺寸与分辨率设置"
        description={imagePolicy?.tiers ? `当前模型支持 ${availableSizeTiers.join('、')}` : '可按比例和档位选择尺寸，也可自定义分辨率'}
        maxWidthClass="max-w-lg"
      >
        <div className="space-y-4">
          <SegmentedControl
            layoutId="studio-size-mode"
            size="sm"
            fullWidth
            value={sizeMode}
            onChange={(v) => {
              const mode = v as 'auto' | 'tier_ratio' | 'custom';
              setSizeMode(mode);
              if (mode === 'auto') {
                setSize('auto');
              } else if (mode === 'tier_ratio') {
                const calc = calculateImageSize(sizeTier, sizeRatio);
                setSize(calc.size);
              } else {
                setSize(normalizedCustomPreview.size);
              }
            }}
            options={[
              ...(!imagePolicy?.tiers ? [{ value: 'auto', label: '自动 (auto)' }] : []),
              { value: 'tier_ratio', label: '比例与档位' },
              { value: 'custom', label: '自定义分辨率' },
            ]}
          />

          {sizeMode === 'auto' && (
            <div className="rounded-2xl border border-neutral-200/80 bg-neutral-50/70 p-4 text-xs leading-relaxed text-neutral-600 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300">
              由模型依据提示词主体与构图自动选择最优比例和分辨率（请求参数 <code className="font-mono-num">size: "auto"</code>）。
            </div>
          )}

          {sizeMode === 'tier_ratio' && (
            <div className="space-y-4">
              <div>
                <div className="mb-1.5 text-[11px] font-medium text-neutral-500">分辨率档位</div>
                <SegmentedControl
                  layoutId="studio-size-tier"
                  size="sm"
                  fullWidth
                  value={sizeTier}
                  onChange={(v) => {
                    const nextTier = v as SizeTier;
                    setSizeTier(nextTier);
                    const calc = calculateImageSize(nextTier, sizeRatio);
                    setSize(calc.size);
                  }}
                  options={availableSizeTiers.map((t) => ({ value: t, label: t }))}
                />
              </div>

              <div>
                <div className="mb-1.5 flex items-center justify-between text-[11px] text-neutral-500">
                  <span className="font-medium">画面纵横比</span>
                  <span className="font-mono-num text-emerald-600 dark:text-emerald-400">
                    输出像素：{calculateImageSize(sizeTier, sizeRatio).size.replace('x', '×')}
                  </span>
                </div>
                <div className="grid grid-cols-4 gap-1.5 sm:gap-2">
                  {SIZE_RATIOS.map((r) => {
                    const calc = calculateImageSize(sizeTier, r);
                    const active = sizeRatio === r;
                    const [rw, rh] = r.split(':').map(Number);
                    const boxW = rw >= rh ? 18 : Math.max(8, Math.round((18 * rw) / rh));
                    const boxH = rh >= rw ? 18 : Math.max(8, Math.round((18 * rh) / rw));
                    return (
                      <button
                        key={r}
                        type="button"
                        onClick={() => {
                          setSizeRatio(r);
                          setSize(calc.size);
                        }}
                        className={`flex flex-col items-center justify-center gap-1 rounded-xl border px-1.5 py-1.5 text-center transition sm:px-2 sm:py-2 ${
                          active
                            ? 'border-emerald-500 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
                            : 'border-neutral-200/80 bg-white hover:border-neutral-300 dark:border-white/10 dark:bg-white/[0.03] dark:hover:border-white/20'
                        }`}
                      >
                        <div className="flex h-5 w-5 items-center justify-center">
                          <div
                            style={{ width: `${boxW}px`, height: `${boxH}px` }}
                            className={`rounded-[3px] border ${
                              active
                                ? 'border-emerald-500 bg-emerald-500/20'
                                : 'border-neutral-400/70 dark:border-neutral-500'
                            }`}
                          />
                        </div>
                        <span className="font-mono-num text-[11px] font-semibold">{r}</span>
                        <span className="font-mono-num text-[10px] text-neutral-400">
                          {calc.size.replace('x', '×')}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>
          )}

          {sizeMode === 'custom' && (
            <div className="space-y-3">
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                    宽度 (px)
                  </label>
                  <FormInput
                    type="number"
                    min={512}
                    max={3840}
                    step={16}
                    value={customWidth}
                    onChange={(e) => {
                      setCustomWidth(e.target.value);
                      const next = normalizeImageSize(
                        Number(e.target.value) || 1024,
                        Number(customHeight) || 1024,
                      );
                      setSize(next.size);
                    }}
                    className="input-field font-mono-num h-9 w-full px-3 text-xs"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[11px] font-medium text-neutral-500">
                    高度 (px)
                  </label>
                  <FormInput
                    type="number"
                    min={512}
                    max={3840}
                    step={16}
                    value={customHeight}
                    onChange={(e) => {
                      setCustomHeight(e.target.value);
                      const next = normalizeImageSize(
                        Number(customWidth) || 1024,
                        Number(e.target.value) || 1024,
                      );
                      setSize(next.size);
                    }}
                    className="input-field font-mono-num h-9 w-full px-3 text-xs"
                  />
                </div>
              </div>
              <div className="rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3 text-[11px] text-neutral-600 dark:border-white/10 dark:bg-white/[0.03] dark:text-neutral-300">
                <div>
                  规范化输出：
                  <span className="font-mono-num ml-1 font-semibold text-emerald-600 dark:text-emerald-400">
                    {normalizedCustomPreview.width}×{normalizedCustomPreview.height}
                  </span>
                </div>
                <div className="mt-1 text-neutral-400">
                  自动对齐 16 的倍数 · 最大边 ≤ 3840px · 宽高比 ≤ 3:1 · 总像素 655,360 ~ 8,294,400
                </div>
              </div>
            </div>
          )}

          <div className="flex justify-end gap-2 border-t border-neutral-200/70 pt-3 dark:border-white/8">
            <button
              type="button"
              onClick={() => {
                if (sizeMode === 'custom') {
                  setSize(normalizedCustomPreview.size);
                } else if (sizeMode === 'tier_ratio') {
                  setSize(calculateImageSize(sizeTier, sizeRatio).size);
                } else {
                  setSize('auto');
                }
                setSizeModalOpen(false);
              }}
              className="btn-primary h-9 px-4 text-xs"
            >
              确定使用 ({formatSizeBadge(effectiveSize)})
            </button>
          </div>
        </div>
      </Dialog>

      {/* Add Reference Image URL Dialog */}
      <Dialog
        open={urlModalOpen}
        onClose={() => setUrlModalOpen(false)}
        title="添加参考图链接"
        description="粘贴公开可访问的图片 URL（http:// 或 https://），添加后可直接在提示词中使用 @ 引用。"
        maxWidthClass="max-w-md"
      >
        <div className="space-y-4">
          <div>
            <label className="mb-1.5 block text-xs font-medium text-neutral-600 dark:text-neutral-300">
              图片 URL
            </label>
            <FormInput
              value={refUrlInput}
              onChange={(e) => setRefUrlInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddReferenceUrl();
                }
              }}
              placeholder="https://example.com/reference.png"
              className="input-field font-mono-num h-10 px-3 text-xs"
            />
          </div>
          {/^https?:\/\/\S+/i.test(refUrlInput.trim()) && (
            <div className="overflow-hidden rounded-xl border border-neutral-200/80 bg-neutral-50 p-2 dark:border-white/10 dark:bg-black/30">
              <SafeImage
                src={refUrlInput.trim()}
                alt="预览"
                fallbackSize="md"
                errorLabel="预览加载失败"
                className="mx-auto max-h-40 rounded-lg object-contain"
                fallbackClassName="flex h-28 w-full flex-col items-center justify-center rounded-lg"
              />
            </div>
          )}
          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setUrlModalOpen(false)}
              className="btn-secondary h-9 px-3.5 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              onClick={handleAddReferenceUrl}
              className="btn-primary h-9 px-4 text-xs"
            >
              添加到参考图
            </button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
