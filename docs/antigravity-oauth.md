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

- Configure `ANTIGRAVITY_OAUTH_CLIENT_ID` and `ANTIGRAVITY_OAUTH_CLIENT_SECRET` in the server environment.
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
  token 刷新 4 次退避（上限 30s），`invalid_grant` 等不重试。

## 请求/响应变换

- 请求：Gemini body 包进 `{project, requestId:"agent-…", userAgent:"antigravity",
  requestType, model, request}`；`requestType` 在“只有内置搜索工具”时为 `web_search`
  并切到 `gemini-2.5-flash`，其余为 `agent`；补 `toolConfig.functionCallingConfig.mode
  = "VALIDATED"`、`sessionId`（`-<正整数>`，按账号+首条用户消息派生）。
- 身份：注入官方 `You are Antigravity…` 身份与静默边界，用户 system prompt 置于其后，
  末尾加 `[SYSTEM_PROMPT_END]`；先剥离 `x-anthropic-billing-header` 行与
  “You are Claude Code…” 开头句（`REFRACT_ANTIGRAVITY_IDENTITY_PATCH=0` 关闭）。
- Gemini 模型的多轮 thinking / functionCall 部分补
  `thoughtSignature: "skip_thought_signature_validator"`；Claude 模型不补。
- 响应：非流式 `{"response":{…}}` 解包后再进 codec；流式逐事件解包
  `data: {"response":{…}}` → `data: {…}`，跨分片缓冲。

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
