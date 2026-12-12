# Antigravity（反重力）订阅 OAuth 接入

本条链路与 LinkSyncx（`Wei-Shaw/sub2api` v0.2.8）的 `internal/pkg/antigravity` 对齐：
Google 登录 → 项目发现 → `v1internal` 中转 → 客户端指纹 → 额度。参考实现的每个
行为都能在下表找到落点。

## 代码落点

| 能力 | Refract | LinkSyncx 参照 |
| --- | --- | --- |
| 常量、设备画像、指纹头 | `crates/refract-upstream/src/antigravity.rs` | `internal/pkg/antigravity/oauth.go` |
| OAuth / PKCE / token 刷新 | 同上 + `crates/refract-upstream/src/auth.rs` | `internal/service/antigravity_oauth_service.go` |
| 项目发现（loadCodeAssist / onboardUser） | `antigravity.rs` | `internal/pkg/antigravity/client.go:706-861` |
| 隐私握手（setUserSettings / fetchUserInfo） | `antigravity.rs` | `antigravity_privacy_service.go` |
| `v1internal` 包装 / SSE 解包 | `antigravity.rs` + `driver.rs` | `request_transformer.go`、`gemini_types.go` |
| 设备画像与 UA | `antigravity.rs::DeviceIdentity` | `account_device_profile.go` + `oauth.go:123-243` |
| 额度与模型目录 | `antigravity.rs`、`crates/refract-server/src/antigravity_usage.rs` | `antigravity_quota_fetcher.go`、`client.go:920+` |
| HTTP 入口 | `crates/refract-server/src/routes.rs` | `handler/admin/antigravity_oauth_handler.go` |

## 对齐的固定值

- 默认使用与 LinkSyncx 相同的内置桌面 OAuth 客户端，可直接授权。
  服务端的 `ANTIGRAVITY_OAUTH_CLIENT_SECRET` 和 `ANTIGRAVITY_OAUTH_CLIENT_ID`
  可以覆盖默认凭据。使用自定义 ID 时需同时配置该客户端的密钥。
- 回调 `http://localhost:8085/callback`；scope 为 `cloud-platform`、`userinfo.email`、
  `userinfo.profile`、`cclog`、`experimentsandconfigs`；`access_type=offline`、
  `prompt=consent`、S256 PKCE。
- UA `antigravity/<ver> <goos>/<goarch>`，版本默认 `2.23.1`
  （`ANTIGRAVITY_USER_AGENT_VERSION` 覆盖）。
- `X-Goog-Api-Client: google-cloud-sdk vscode_cloudshelleditor/0.1`
  （隐私接口用 `gl-node/22.21.1`）。
- `Client-Metadata: {"ideType":"ANTIGRAVITY","platform":<WINDOWS|MACOS|LINUX>,"pluginType":"GEMINI"}`。
- 设备五选一：`darwin/arm64`、`darwin/amd64`、`linux/arm64`、`linux/amd64`、
  `windows/amd64`；非法组合回落 `windows/amd64`。
- 推理走 `daily-cloudcode-pa.googleapis.com` 优先、生产域兜底；项目发现与额度查询
  生产域优先、daily 兜底。不可用主机 5 分钟内跳过，成功主机下次优先。
- 项目发现 3 次重试（退避 1/2/4s，上限 8s），空项目时 `onboardUser` 轮询 2s；
  onboarding 的 tier 取 `allowedTiers` 中 `isDefault` 的那一项，其次当前/付费 tier，
  都没有就放弃本轮（不再硬编码 `free-tier`）。
- 登录时项目发现失败**不阻塞**账号创建：凭据照常落库、`project_id` 留空并带
  `project_id_missing`，之后每次 token 刷新会补做发现并回填。
- token 刷新 4 次退避（上限 30s），`invalid_grant` 等不重试。
- 刷新时机分两层（对齐 LinkSyncx `token_refresh_service` + `*TokenRefreshSkew`）：
  1. **后台任务**（`spawn_oauth_refresh_loop`）：每 60s 扫一遍 OAuth 账号，到期前
     **5 分钟**内的立即刷新，失败按 30s→60s→…→600s 退避，成功后写回内存并由持久化
    循环落盘；
  2. **请求路径兜底**：后台没来得及跑时按 provider 的窗口判断——OpenAI Codex /
     Gemini / Antigravity **3 分钟**、Claude **5 分钟**（`provider_refresh_skew_secs`）；
  3. 上游 401 仍会强制刷新一次（先比对被拒的 token，避免重复刷新）。
- 多副本部署时（配置了 `REDIS_URL`）刷新还有跨进程协调：每次刷新先取 Redis
  租约 `refract:oauth_lock:<account>`（TTL 120s，覆盖 Antigravity 4 次重试的
  最坏耗时），拿到租约的副本刷新后把 token 写进 `refract:oauth_snapshot:<account>`
  （7 天 TTL）；抢不到租约的副本先读快照直接采用，快照不存在才轮询等租约，
  仍拿不到就返回 503「OAuth token 正在其他实例刷新」。这样同一账号的 refresh
  token 不会被两个副本同时轮换（OpenAI 会立即作废旧 token）。Redis 不可用时
  退化为进程内单飞，行为与单实例一致。
- `fetchAvailableModels` / `retrieveUserQuotaSummary` 使用受限重定向的 HTTP 客户端：
  只允许跟随回 `cloudcode-pa.googleapis.com`、`daily-cloudcode-pa.googleapis.com`
  的重定向，最多 10 跳（对齐 LinkSyncx 的同名 allowlist）。
- 每次 token 刷新后重做隐私握手（`setUserSettings` + `fetchUserInfo`），与 LinkSyncx
  在 `token_refresh_service` 中的行为一致；登录时的握手仍是 best-effort。
- OAuth 会话 TTL 30 分钟（与 LinkSyncx `SessionTTL` 相同），PKCE verifier 为 32 字节
  随机数（43 个 base64url 字符）。
- `loadCodeAssist` 的 tier 归一化为 `Free` / `Pro` / `Ultra`（未知 tier 原样透传），
  当 `ineligibleTiers` 非空且套餐为 Free 时标记为 `Abnormal`，并回传
  `subscription_status` / `subscription_error`。
- 模型目录 `fetchAvailableModels` 进程内缓存：60 秒内直接复用，超过 60 秒先返回旧值
  并后台刷新，5 分钟后才阻塞等待上游。

## 请求/响应变换

- 请求：Gemini body 包进 `{project, requestId:"agent-<uuid v4>", userAgent:"antigravity",
  requestType, model, request}`；`requestType` 在“只有内置搜索工具”时为 `web_search`
  并切到 `gemini-2.5-flash`，其余为 `agent`；补 `toolConfig.functionCallingConfig.mode
  = "VALIDATED"`。
- `sessionId`（`-<正整数>`，官方形态）：优先用下游 `metadata.user_id` 派生
  （`user_…_session_<id>` 取后半段，JSON 形态取 `session_id`），否则用首条用户文本；
  开启 `REFRACT_ANTIGRAVITY_SESSION_MASKING=1` 时收敛到 15 分钟时间桶的账号级固定 ID
  （对齐 LinkSyncx `MaskSessionID`，默认关闭）。
- 身份：注入官方 `You are Antigravity…` 身份与静默边界，用户 system prompt 置于其后，
  末尾加 `[SYSTEM_PROMPT_END]`；先剥离 `x-anthropic-billing-header` 行与
  “You are Claude Code…” 开头句（`REFRACT_ANTIGRAVITY_IDENTITY_PATCH=0` 关闭）。
- Gemini 模型的多轮 thinking / functionCall 部分补
  `thoughtSignature: "skip_thought_signature_validator"`；Claude 模型不补。
- 响应：非流式 `{"response":{…}}` 解包后再进 codec；流式逐事件解包
  `data: {"response":{…}}` → `data: {…}`，跨分片缓冲。

## 网络行为

- **无总超时**：转发到上游 LLM 的请求不再设置 `Client::timeout`（原先推理 300s、
  图片 600s 的总时限已移除）；只保留 `connect_timeout(15s)`、连接池空闲 90s 与
  流式连接的读写等待。OAuth、模型列表、额度等控制面调用仍各自带 10–30s 短超时。
- **压缩**：reqwest 启用 `gzip`，所有出站请求自动带 `Accept-Encoding: gzip` 并在读取时
  解压（含 SSE 流），与 Go 默认行为一致。
- **请求头**：非流式推理不发 `Accept`（仅流式发 `text/event-stream`）；token 交换也只发
  `Content-Type` + `User-Agent`。流式/非流式都带 `User-Agent`、`X-Goog-Api-Client`、
  `Client-Metadata`、`Authorization`、`Content-Type` 五件套，并剥离 `x-goog-api-key`。
- **重定向**：OAuth 流程不跟随；模型/额度只放行 Google 反重力主机；推理跟随但同样受
  `validate_public_url` 约束。

## 账号与额度

- 凭据 `OAuthTokenState` 增加 `project_id` / `device_os` / `device_arch`
  （`#[serde(default)]`，旧数据兼容），并在刷新后保留。
- `/admin/oauth/generate-url`、`/admin/oauth/exchange`、`/admin/oauth/refresh-token`
  按 `platform=antigravity` 走 Google 流程；`/admin/accounts/{id}/oauth-credential`
  接受 `provider: "antigravity"`。
- 额度：先 `retrieveUserQuotaSummary`（进程内 120s 缓存、失败 60s 退避），失败回落
  `REFRACT_ANTIGRAVITY_QUOTA_DIR` / `agy` CLI 快照，输出结构不变。
- 模型列表：`/admin/accounts/fetch-models` 对反重力账号改走
  `v1internal:fetchAvailableModels`，剔除 `deprecatedModelIds`。

## 已知差异

- TLS ClientHello（uTLS）没有 Rust 等价实现：HTTP 层指纹（UA、`X-Goog-Api-Client`、
  `Client-Metadata`、设备三元组一致性）逐字对齐，但 JA3 无法伪装。
- 路由层的 `internal500` 惩罚、粘性保持、代理故障转移在 LinkSyncx 是反重力专用逻辑；
  Refract 用通用 router 的 failover / 冷却 / 代理配置覆盖同等能力，没有按平台复刻。
