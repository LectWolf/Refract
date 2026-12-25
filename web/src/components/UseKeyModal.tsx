import { copyTextToClipboard } from '../lib/clipboard';
import { ccSwitchImportUrl, claudeSettingsJson, codexConfigToml, magpieImportUrl, type ImportTarget } from '../lib/clientConfig';
import { BookOpen, Check, Copy, ExternalLink, Sparkles, Terminal } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import type { UserApiKeyItem } from '../lib/types';
import { preferredCodexModel, useCodexModels } from '../lib/useCodexModels';
import { CodexModelSelect } from './CodexModelSelect';
import { Dialog } from './ui/Dialog';
import { FormInput } from './ui/FormField';

interface UseKeyModalProps {
  keyItem: UserApiKeyItem | null;
  codexBaseUrl: string;
  open: boolean;
  onClose: () => void;
}

type ClientTab = 'claude' | 'codex' | 'gemini' | 'openai' | 'import';

export function UseKeyModal({ keyItem, codexBaseUrl, open, onClose }: UseKeyModalProps) {
  const [tab, setTab] = useState<ClientTab>('claude');
  const [manualKey, setManualKey] = useState('');
  const [copiedId, setCopiedId] = useState('');
  const [selectedCodexModel, setSelectedCodexModel] = useState('');

  useEffect(() => {
    if (open) {
      setManualKey('');
      setCopiedId('');
      setSelectedCodexModel('');
    }
  }, [open, keyItem]);

  const origin = useMemo(() => {
    if (typeof window === 'undefined') return 'http://127.0.0.1:5173';
    return window.location.origin;
  }, []);

  const rawKey = keyItem?.raw_key || manualKey.trim();
  const effectiveKey = rawKey || `${keyItem?.key_prefix || 'sk-refract'}...<替换为完整密钥>`;
  const codexKey = open && (tab === 'codex' || tab === 'import') && /^[\w.~/+=-]{8,}$/.test(rawKey) ? rawKey : '';
  const codex = useCodexModels(codexKey);
  const codexModel = codex.models.includes(selectedCodexModel) ? selectedCodexModel : preferredCodexModel(codex.models);

  const copyText = async (id: string, value: string) => {
    if (!await copyTextToClipboard(value)) return;
    setCopiedId(id);
    window.setTimeout(() => setCopiedId(''), 1800);
  };

  const providerName = `Refract-${keyItem?.group_slug || 'default'}`;
  const buildCcSwitchUrl = (app: ImportTarget) => ccSwitchImportUrl(app, origin, providerName, effectiveKey,
    { codexBaseUrl, model: app === 'codex' ? codexModel : undefined });
  const buildMagpieUrl = () => magpieImportUrl(origin, providerName, effectiveKey);
  const codexPicker = <CodexModelSelect {...codex} model={codexModel ?? ''} onChange={setSelectedCodexModel}
    hasKey={Boolean(codexKey)} copied={copiedId === 'codex-models'}
    onCopy={() => void copyText('codex-models', codex.models.join('\n'))} />;

  const geminiEnvSnippet = `# macOS / Linux\nexport GOOGLE_GEMINI_BASE_URL="${origin}/v1beta"\nexport GEMINI_API_KEY="${effectiveKey}"\n\n# Windows PowerShell\n$env:GOOGLE_GEMINI_BASE_URL="${origin}/v1beta"\n$env:GEMINI_API_KEY="${effectiveKey}"`;

  const openAiCurlSnippet = `curl ${origin}/v1/chat/completions \\\n  -H "Authorization: Bearer ${effectiveKey}" \\\n  -H "Content-Type: application/json" \\\n  -d '{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"Hello"}]}'`;

  const renderGuideBox = (title: string, steps: string[]) => (
    <div className="rounded-xl border border-emerald-500/25 bg-emerald-500/[0.06] p-3 text-[11px]">
      <div className="mb-1.5 flex items-center gap-1.5 font-semibold text-emerald-700 dark:text-emerald-300">
        <BookOpen className="h-3.5 w-3.5" />
        <span>{title}</span>
      </div>
      <ol className="list-inside list-decimal space-y-1 text-neutral-700 dark:text-neutral-300">
        {steps.map((s, idx) => (
          <li key={idx} className="wrap-anywhere leading-relaxed">
            {s}
          </li>
        ))}
      </ol>
    </div>
  );

  const renderCopyBlock = (id: string, title: string, content: string) => (
    <div className="rounded-xl border border-neutral-200 bg-neutral-50/90 p-3 dark:border-white/10 dark:bg-[#0D0E13]">
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className="text-[11px] font-semibold text-neutral-600 dark:text-neutral-300">
          {title}
        </span>
        <button
          type="button"
          onClick={() => copyText(id, content)}
          className="inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-neutral-200 bg-white px-2.5 text-[11px] font-medium text-neutral-700 transition hover:bg-neutral-100 dark:border-white/10 dark:bg-white/6 dark:text-neutral-200 dark:hover:bg-white/12"
        >
          {copiedId === id ? (
            <>
              <Check className="h-3 w-3 text-emerald-500" />
              <span>已复制</span>
            </>
          ) : (
            <>
              <Copy className="h-3 w-3" />
              <span>复制</span>
            </>
          )}
        </button>
      </div>
      <pre className="whitespace-pre-wrap wrap-anywhere font-mono text-[11px] leading-relaxed text-neutral-800 dark:text-neutral-200">
        {content}
      </pre>
    </div>
  );

  const tabs: { id: ClientTab; label: string }[] = [
    { id: 'claude', label: 'Claude Code' },
    { id: 'codex', label: 'Codex CLI' },
    { id: 'gemini', label: 'Gemini CLI' },
    { id: 'openai', label: 'OpenCode / SDK / cURL' },
    { id: 'import', label: 'CC-Switch / Magpie' },
  ];

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={keyItem ? `使用密钥 · ${keyItem.name}` : '使用密钥'}
      description="同一密钥支持对话补全、Responses、Claude Messages、Gemini 和 GPT 生图。"
      maxWidthClass="max-w-2xl"
    >
      {keyItem && (
        <div className="space-y-4">
          <div className="rounded-xl border border-neutral-200 bg-neutral-50 p-3 dark:border-white/10 dark:bg-white/[0.03]">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex min-w-0 items-center gap-2">
                <Terminal className="h-4 w-4 shrink-0 text-emerald-500" />
                <span className="shrink-0 font-medium text-neutral-700 dark:text-neutral-200">
                  绑定路由：
                </span>
                <span className="min-w-0 rounded-md bg-emerald-500/12 px-2 py-0.5 font-mono text-[11px] wrap-anywhere text-emerald-700 dark:text-emerald-300">
                  {keyItem.routing_mode === 'auto_best_value' ? '智能路由' : keyItem.group_slug}
                </span>
              </div>
              <div className="flex min-w-0 max-w-full items-center gap-2">
                <span className="min-w-0 font-mono text-[11px] wrap-anywhere text-neutral-500">
                  {keyItem.raw_key ? keyItem.raw_key : `${keyItem.key_prefix}***`}
                </span>
                {keyItem.raw_key && (
                  <button
                    type="button"
                    onClick={() => copyText('raw-key', keyItem.raw_key!)}
                    className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-neutral-200 bg-white px-2 text-[10px] font-medium text-neutral-700 hover:bg-neutral-100 dark:border-white/10 dark:bg-white/6 dark:text-neutral-200"
                  >
                    {copiedId === 'raw-key' ? (
                      <>
                        <Check className="h-3 w-3 text-emerald-500" />
                        已复制
                      </>
                    ) : (
                      <>
                        <Copy className="h-3 w-3" />
                        复制密钥
                      </>
                    )}
                  </button>
                )}
              </div>
            </div>

            {!keyItem.raw_key && (
              <div className="mt-2.5">
                <label className="mb-1 block text-[11px] text-neutral-500 dark:text-neutral-400">
                  历史密钥仅保留脱敏前缀；粘贴完整密钥后，下方所有命令与一键导入链接将自动替换：
                </label>
                <FormInput
                  type="text"
                  value={manualKey}
                  onChange={(e) => setManualKey(e.target.value)}
                  placeholder={`粘贴完整 ${keyItem.key_prefix}...`}
                  className="h-9 w-full rounded-lg border border-neutral-200 bg-white px-3 font-mono text-xs text-neutral-900 placeholder:text-neutral-400 focus:border-emerald-500/60 focus:outline-none dark:border-white/10 dark:bg-[#0D0E13] dark:text-white"
                />
              </div>
            )}
          </div>

          <div className="flex flex-wrap gap-1.5 rounded-xl border border-neutral-200 bg-neutral-100/70 p-1 dark:border-white/10 dark:bg-[#0D0E13]">
            {tabs.map((item) => (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`h-8 rounded-lg px-3 text-xs font-medium transition ${
                  tab === item.id
                    ? 'bg-white text-neutral-900 shadow-xs ring-1 ring-neutral-200/80 dark:bg-white/14 dark:text-white dark:ring-white/10'
                    : 'text-neutral-600 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-white'
                }`}
              >
                {item.label}
              </button>
            ))}
          </div>

          {tab === 'claude' && (
            <div className="space-y-3">
              {renderGuideBox('Claude Code 接入说明', [
                `方式一（推荐持久配置）：打开 macOS/Linux 的 ~/.claude/settings.json 或 Windows 的 %USERPROFILE%\\.claude\\settings.json，写入下方 JSON 即可。`,
                `注意 ANTHROPIC_BASE_URL 填写根地址「${origin}」（不要在末尾加 /v1，Claude Code 会自动拼接 /v1/messages）。`,
                '方式二（临时测试）：复制下方环境变量到终端执行后，直接运行 claude 即可开始对话，支持自动转译或直通。',
              ])}
              {renderCopyBlock(
                'claude-env',
                '终端环境变量（macOS / Linux bash & Windows PowerShell）',
                `# macOS / Linux\nexport ANTHROPIC_BASE_URL="${origin}"\nexport ANTHROPIC_AUTH_TOKEN="${effectiveKey}"\n\n# Windows PowerShell\n$env:ANTHROPIC_BASE_URL="${origin}"\n$env:ANTHROPIC_AUTH_TOKEN="${effectiveKey}"`,
              )}
              {renderCopyBlock('claude-json', '~/.claude/settings.json（持久化配置文件）', claudeSettingsJson(origin, effectiveKey))}
            </div>
          )}

          {tab === 'codex' && (
            <div className="space-y-3">
              {renderGuideBox('Codex CLI 接入说明', [
                '将配置合并到 ~/.codex/config.toml（Windows 为 %USERPROFILE%\\.codex\\config.toml）。已有同名设置时，请更新对应条目。',
                '密钥直接写在此配置的 Refract 提供方中。保存后运行 codex，可通过 /model 切换发现的模型。',
              ])}
              {codexPicker}
              {renderCopyBlock('codex-toml', '~/.codex/config.toml', codexConfigToml(codexBaseUrl, codexModel, { bearerToken: effectiveKey }))}
            </div>
          )}

          {tab === 'gemini' && (
            <div className="space-y-3">
              {renderGuideBox('Gemini CLI 接入说明', [
                `设置 GOOGLE_GEMINI_BASE_URL 为「${origin}/v1beta」与 GEMINI_API_KEY 后，启动 gemini 命令即可调用。`,
                '如需切换模型（如 gemini-2.5-pro / gemini-2.5-flash），请确保「模型定价」中已配置对应模型的费率规则。',
              ])}
              {renderCopyBlock('gemini-env', 'Shell 环境变量（Gemini CLI）', geminiEnvSnippet)}
            </div>
          )}

          {tab === 'openai' && (
            <div className="space-y-3">
              {renderGuideBox('OpenCode / OpenAI SDK / 通用客户端说明', [
                `OpenAI 兼容接口地址（Base URL）请填写「${origin}/v1」（部分客户端若自动拼接 /v1，请填写「${origin}」）。`,
                '请求头使用 Authorization: Bearer <你的密钥>；对话补全走 /v1/chat/completions，生图走 /v1/images/generations。',
              ])}
              {renderCopyBlock(
                'opencode-env',
                'OpenCode / OpenAI SDK 通用环境变量',
                `OPENAI_BASE_URL="${origin}/v1"\nOPENAI_API_KEY="${effectiveKey}"`,
              )}
              {renderCopyBlock('openai-curl', 'cURL 连通性快速验证', openAiCurlSnippet)}
            </div>
          )}

          {tab === 'import' && (
            <div className="space-y-3">
              {renderGuideBox('CC-Switch / Magpie 一键导入说明', [
                '已安装 CC-Switch 或 Magpie 桌面客户端时，点击下方「导入」按钮可自动唤醒客户端并填好接口地址与密钥。',
                '若浏览器未拦截成功，可点击右侧复制协议链接，在客户端中选择「从剪贴板/协议链接导入」，或复制下方 JSON 配置手动导入。',
              ])}
              <div className="rounded-xl border border-neutral-200 p-3.5 dark:border-white/10">
                <div className="mb-2 flex items-center gap-2 text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                  <Sparkles className="h-4 w-4 text-emerald-500" />
                  <span>CC-Switch 一键导入</span>
                </div>
                <div className="mb-3 space-y-1.5">
                  {codexPicker}
                  <p className="text-xs text-neutral-500 dark:text-neutral-400">导入 Codex 时会填入模型目录地址，列表随密钥的分组和模型权限更新。</p>
                </div>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                  {(['claude', 'codex', 'gemini'] as const).map((app) => {
                    const url = app === 'codex' && !codexModel ? undefined : buildCcSwitchUrl(app);
                    const labelMap = {
                      claude: '导入到 Claude',
                      codex: '导入到 Codex',
                      gemini: '导入到 Gemini',
                    };
                    return (
                      <div
                        key={app}
                        className="flex items-center justify-between gap-2 rounded-xl border border-neutral-200 bg-neutral-50 p-2.5 dark:border-white/10 dark:bg-white/[0.03]"
                      >
                        <a
                          href={url}
                          aria-disabled={!url}
                          className="inline-flex items-center gap-1.5 text-xs font-medium text-emerald-600 hover:underline aria-disabled:opacity-50 dark:text-emerald-400"
                        >
                          <ExternalLink className="h-3.5 w-3.5" />
                          <span>{labelMap[app]}</span>
                        </a>
                        <button
                          type="button"
                          disabled={!url}
                          onClick={() => { if (url) void copyText(`cc-${app}`, url); }}
                          className="inline-flex h-7 items-center gap-1 rounded-lg border border-neutral-200 bg-white px-2 text-[11px] text-neutral-600 hover:bg-neutral-100 disabled:opacity-50 dark:border-white/10 dark:bg-white/6 dark:text-neutral-300"
                        >
                          {copiedId === `cc-${app}` ? (
                            <Check className="h-3 w-3 text-emerald-500" />
                          ) : (
                            <Copy className="h-3 w-3" />
                          )}
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>

              <div className="rounded-xl border border-neutral-200 p-3.5 dark:border-white/10">
                <div className="mb-2 flex items-center justify-between gap-2">
                  <span className="text-xs font-semibold text-neutral-800 dark:text-neutral-100">
                    Magpie 一键导入
                  </span>
                  <div className="flex items-center gap-2">
                    <a
                      href={buildMagpieUrl()}
                      className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-emerald-500 px-3 text-xs font-medium text-black transition hover:bg-emerald-400"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      <span>唤起 Magpie 导入</span>
                    </a>
                    <button
                      type="button"
                      onClick={() => copyText('magpie-url', buildMagpieUrl())}
                      className="inline-flex h-8 items-center gap-1 rounded-lg border border-neutral-200 px-2.5 text-xs text-neutral-600 hover:bg-neutral-100 dark:border-white/10 dark:text-neutral-300 dark:hover:bg-white/8"
                    >
                      {copiedId === 'magpie-url' ? (
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      <span>复制链接</span>
                    </button>
                  </div>
                </div>
                {renderCopyBlock(
                  'magpie-json',
                  'Magpie / 通用客户端 JSON 配置',
                  JSON.stringify(
                    {
                      name: `Refract-${keyItem.group_slug}`,
                      type: 'openai',
                      baseUrl: `${origin}/v1`,
                      apiKey: effectiveKey,
                    },
                    null,
                    2,
                  ),
                )}
              </div>
            </div>
          )}
        </div>
      )}
    </Dialog>
  );
}
