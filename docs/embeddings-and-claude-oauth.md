# Embeddings 端点与 Claude 订阅 OAuth

本轮在反重力（Antigravity）落地之后补的两块：OpenAI 兼容的 `/v1/embeddings`，以及 Claude（Anthropic 订阅）OAuth 登录。

## 一、Embeddings

入口：`POST /v1/embeddings`（`routes.rs` 路由表 → `handle_openai_embeddings`）。语义是 OpenAI 兼容的一次性 JSON 往返：**不流式、不转码、不进 IR 管线**，请求体除模型映射外原样转发。

### 选渠道路径

1. `authenticate_ingress` 鉴权，与 chat 同一套密钥/分组语义。
2. 候选：`enabled` 且未停用、`group_id`/`group_ids` 命中密钥分组、`owner_tenant_id` 为空或等于本租户。
3. 协议：`enabled_protocols` 含 `open_ai_chat` 或 `open_ai_responses`，**为空时按平台默认处理**（与建号时 `default_platforms_protocols` 的展开规则一致）。
4. 模型：`account_supports_model`——`model_mapping` 通配命中、`allowed_models` 命中、`upstream_models` 命中，三者皆空则全放行。
5. 健康：跳过 router 里处于冷却（`Cooldown{until}` 未到）或 `Disabled` 的渠道。
6. 按 `priority` 升序取前 4 个，逐个尝试。

### 上游 URL

`embeddings_upstream_url(base)`：

| base_url | 上游请求 |
|---|---|
| `https://api.openai.com` | `https://api.openai.com/v1/embeddings` |
| `https://api.openai.com/v1` | `https://api.openai.com/v1/embeddings`（不重复拼 `/v1`） |
| `https://sub.mcii.cc` | `https://sub.mcii.cc/v1/embeddings` |
| `https://ark.cn-beijing.volces.com/api/v3/openai` | `…/api/v3/openai/embeddings` |

### 模型映射与错误

- 账号级 `model_mapping` 支持 `*` 前缀通配（复用 `refract_router::resolve_wildcard_map`），映射只改上行 `model` 字段，计费仍按调用方请求的模型名。
- 上游 429 / 5xx：换下一个渠道；全部失败则原样返回最后一个上游响应。
- 上游 4xx（参数错、超长、模型不存在）：**原样透传**，不再是笼统的 503。
- 成功：计费事件 `request_mode = "embeddings"`，`usage.uncached_input_tokens` 取 `usage.prompt_tokens`（缺省为 `total_tokens`/`input_tokens`，再缺省按请求体估算），成本走分组倍率与 `calculate_cost_for_group_with_search`；`FastPath`。

### 线上（日本橙子 `sub.mcii.cc`）配置要点

网关侧要能命中，三处都要齐：

1. 渠道（账号）的 `upstream_models` 或 `allowed_models` 含 `text-embedding-3-small`、`text-embedding-3-large`（或写通配 `text-embedding-*`）；
2. 该渠道要启用 `open_ai_chat`（embeddings 走 OpenAI 兼容路径，没有独立的 embedding 协议）；
3. **分组 `supported_models` 必须放行这两个模型**——这是最常见的“暂无可用 Embedding 渠道”来源，分组没放行时连候选都进不来。
4. 若上游模型名与网关对外名不同，用 `model_mapping: {"text-embedding-*": "<上游名>"}`。

免费模型没有价格行时成本按 0 计，不会因为缺价直接 402；chat 侧缺价仍会报 `ModelPriceNotConfigured`，两条路径互不影响。

### 测试

- `crates/refract-server/tests/gateway_e2e.rs::embeddings_route_with_model_mapping_and_pass_upstream_errors_through`：两个免费模型名 → 同一上游，校验映射后的 `model`、`input` 原样、响应透传、4xx 错误对象透传。
- `embeddings_url_joining_never_doubles_the_version_segment`：URL 拼接 6 组用例。

## 二、Claude 订阅 OAuth

常量集中在 `crates/refract-upstream/src/auth.rs`：

| 项 | 值 |
|---|---|
| client_id | `9d1c250a-e61b-44d9-88ed-5944d1962f5e` |
| authorize | `https://claude.com/cai/oauth/authorize` |
| token | `https://platform.claude.com/v1/oauth/token` |
| redirect_uri | `https://platform.claude.com/oauth/code/callback` |
| 登录 scope | `org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins` |
| 刷新 scope | 同上但去掉 `org:create_api_key`，并保留已授权的 `user:projects:read/write` |

### 流程

1. `POST /api/my/oauth/url`（platform 为 `claude`/`anthropic`）→ 生成 PKCE（S256）与 `state`，返回 `https://claude.com/cai/oauth/authorize?...`。
2. 浏览器登录后跳到官方回调页，页面显示 `code#state`（也可直接粘完整回跳 URL）。
3. `POST /api/my/oauth/exchange`：`parse_claude_authorization_code` 拆出 code，再以**固定 JSON 字段序** `{grant_type, code, redirect_uri, client_id, code_verifier, state}` 交换——上游缺 `state` 直接 400 `Invalid request format`。
4. 建号：base `https://api.anthropic.com`、协议 `anthropic_messages + open_ai_chat`、凭据 `oauth:Claude`。
5. 每次上游请求 `request_headers` 检测到 OAuth 且 provider 为 Claude、协议为 Anthropic Messages 时，应用 `apply_claude_oauth_identity`：UA 改 `claude-cli/2.1.287 (external, cli)`、补 `x-app: cli`、`anthropic-beta` 合并 `oauth-2025-04-20`（与 profile 的 claude-code beta 同列，不覆盖）。
6. 刷新：`refresh_oauth` 的 Claude 分支走 `claude_refresh_request`（JSON，`{grant_type, refresh_token, client_id, scope}`）。
7. 用量探测复用既有的 `GET https://api.anthropic.com/api/oauth/usage`（`anthropic-beta: oauth-2025-04-20`，读 `five_hour`/`seven_day`）。

Web 侧：`PLATFORM_CATALOG` 的 anthropic 增加 `Claude 订阅 OAuth` 账号类型（`oauthProvider: 'claude'`），自建账号页 `SELF_PLATFORMS[anthropic].supportsOAuth = true`，保存时 provider 映射为 `claude`。

### 尚未覆盖（与 linksyncx 的差距）

- `sessionKey` 组织发现链路（`GET claude.ai/api/organizations` → `POST claude.ai/v1/oauth/{org}/authorize`），以及 Cloudflare 质询（403/503 + `cf-mitigated: challenge`）重试。当前只支持“浏览器登录 + 粘贴回调”。
- setup-token（`expires_in = 31536000` 的长期令牌）建号尚未开放，`validate_oauth_entry` 只放行 `oauth` 模式。
- 刷新时不会持久化上游授予的 scope，`user:projects:*` 由常量补入，而非从令牌响应读取。


## 补充：分组模型端点（2026-12-11）

embeddings 复用 `open_ai_chat` 协议，所以「这个模型只能走 embeddings」以前无处表达。现在分组有 `model_endpoints`：`{"text-embedding-*": ["embeddings"]}`。语义与生效位置见 [group-model-endpoints.md](group-model-endpoints.md)。

同时把 503 拆成可诊断的三种：

| 情况 | 报文 |
|---|---|
| 分组下没有启用渠道 | `分组「x」下没有启用的渠道，无法处理 embeddings 请求` |
| 渠道里没有这个模型 | `分组「x」内没有渠道声明模型「y」，请在渠道模型列表或模型映射中加入它` |
| 有模型但协议不对 | `分组「x」中服务模型「y」的渠道未启用 open_ai_chat，embeddings 走 OpenAI 兼容路径` |
