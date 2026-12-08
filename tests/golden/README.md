# Refract Golden Tests & Replay Lab 样本规范

本目录是 **Refract 协议引擎** 的最高回归防线，且数据格式与管理台 **Replay Lab** 导出的脱敏回归包完全同构。

## 1. 目录分类

| 目录 | 覆盖范围 |
| :--- | :--- |
| `fixtures/01_basic_text/` | 4 大对话协议基础单轮/多轮文本（流式 + 非流式） |
| `fixtures/02_reasoning_roundtrip/` | 红线 1：Anthropic `thinking+signature` / Responses `encrypted_content` / Chat `reasoning_content` / Gemini `thoughtSignature` 多轮回环 |
| `fixtures/03_tool_calling/` | 红线 2：并行工具调用、超长 `tool_call_id` 规范化、流式参数分片、Gemini Schema 清洗 |
| `fixtures/04_prompt_caching/` | 红线 3：Anthropic 多断点 `cache_control`、OpenAI `prompt_cache_key`、同协议 Fast-Path 保活 vs 跨协议降级 |
| `fixtures/05_usage_normalization/` | 红线 4：5 维 `NormalizedUsage` 换算（含 5m/1h cache write、`cached_tokens`、`thoughtsTokenCount`） |
| `fixtures/06_stream_edge_cases/` | 红线 5 + 流式边缘：首包前 503/429、首包后断流、thinking→tool_call 切换、UTF-8 跨 chunk 劈开 |
| `fixtures/07_image_generation/` | GPT Image / Gemini Image 生图与编图请求/响应、按次计数元数据 |
| `fixtures/08_client_profiles/` | Claude Code / Codex CLI / Cursor 脱敏请求与兼容特征 |
| `replay/` | 真实线上脱敏抓包回放用例（与 `fixtures/` 同结构，自动纳入 CI） |

## 2. 单个 Case Bundle 目录约定

```text
fixtures/02_reasoning_roundtrip/anthropic_to_responses_stream/
├── meta.toml                  # 源/目标协议、CapabilityFlags、DegradePolicy、是否校验 Fast-Path Tap
├── request.wire.json          # 客户端原始脱敏请求
├── request.ir.golden.json     # 期望解码后的 CanonicalRequest 快照
├── upstream.wire.golden.json  # 期望编码给上游的请求体 + DegradeWarning
├── upstream.sse.raw           # 上游原始 SSE 抓包
├── stream.ir.golden.jsonl     # 期望产出的 IrStreamEvent 逐行序列
├── downstream.sse.golden      # 期望发回客户端的最终 SSE 输出
└── usage.golden.json          # 期望最终 NormalizedUsage（IR-Path 与 Fast-Path Tap 必须一致）
```

## 3. 四条强制自动化不变量

1. **编解码确定性**：`decode(request.wire.json)` 严格匹配 `request.ir.golden.json`；`encode(ir, caps)` 严格匹配 `upstream.wire.golden.json`。
2. **任意字节分片不变性**：所有 `*.sse.raw` 均以整包、按行、1/3/7 字节碎片喂入解析器，产出必须 100% 一致。
3. **计费口径双路径一致**：同协议用例的 `IrPath` 与 `FastPath(PassthroughTap)` 必须产出完全一致的 `NormalizedUsage`。
4. **强制脱敏准入**：所有样本提交前必须脱敏；测试驱动禁止出现真实 `sk-*`、Bearer Token、JWT 或真实 Gemini API Key。
