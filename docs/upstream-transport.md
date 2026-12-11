# 统一出网传输（uTLS 的等价物）

## 为什么不是 uTLS

linksyncx 用 Go 的 `uTLS` 直接伪造 TLS `ClientHello`（JA3/JA4 指纹）。Rust 侧没有等价物：reqwest 的 rustls 后端不暴露密码套件、扩展顺序、曲线或 SNI 扩展的控制点，hyper-rustls 也一样。要在 Rust 里做到需要自己写 `ClientHello` 的字节序列并处理握手状态机，代价远超收益，而且 rustls 明确不支持自定义扩展顺序。

所以这里的等价物是**统一出网**：把"每个请求像谁"收敛到一个模块里，所有上游流量共用同一套身份与连接参数，而不是每个 provider 各写一套 client。uTLS 能影响的东西里，除 `ClientHello` 本身之外（UA、头部顺序、HTTP/2 SETTINGS、ALPN 偏好、TLS 下限、TCP 行为）全部覆盖。

## 结构

`crates/refract-upstream/src/transport.rs`：

```
DeviceProfile  →  NetworkIdentity  →  HttpClientPool::client_for_network
（机器是谁）      （线上长什么样）        （一条连接，按 proxy + identity 缓存）
```

### DeviceProfile

| 字段 | 含义 | 例 |
|---|---|---|
| `os` | 发行版/系统名 | `macOS 15.1` |
| `arch` | 架构 | `aarch64` |
| `terminal` | 终端标识 | `iTerm.app` |
| `cli_version` | CLI 版本，进 `version` 头 | `0.181.2` |

选择规则：`DeviceProfile::for_account(account_id, profile)` 对账号 id 做 SHA-256，取首字节取模，从固定设备表里挑一台——**同一账号永远同一台机器**，不同账号看起来像不同的人。Codex 有 5 台候选（Ubuntu/macOS×2/Windows/Debian），Claude 3 台。

可在账号上钉住：`POST /admin/accounts` 或 `PUT` 的 `device` 字段（`AccountRuntimeDto.device`，`#[serde(default)]`，旧状态文件照常加载）。不传则由账号 id 推导。

### NetworkIdentity

| 项 | 值 / 规则 |
|---|---|
| `user-agent` | Codex：`codex-tui/<ver> (<os>; <arch>) <terminal>`；Claude：`claude-cli/<ver> (external, cli)`；其他：`Refract-Gateway/1.0` |
| `accept` | 按协议：Responses → `text/event-stream`；Anthropic/Gemini → `application/json` |
| `accept-language` | `en-US,en;q=0.9` |
| `accept-encoding` | `identity` ——client 没开 gzip/brotli 解码特性，声明压缩会拿到解不开的字节 |
| HTTP/2 | 初始流窗口 65535、连接窗口 1 MiB、最大帧 16384、自适应窗口开 |
| TLS 下限 | 1.2 |
| TCP | `nodelay` 开 |

`cache_key()` 是这些字段的哈希，连接池用它 + 代理做 key，所以同代理下不同账号不会共用一条带错 UA 的连接。

### 传输参数（所有上游一致）

connect 15s、pool idle 90s、keepalive 30s、每 host 最多 8 条空闲连接。

### 缓存与入口

- `client_for_network(proxy, identity)`：普通账号。
- `client_for_public_network(identity)`：自建账号，强制公网 DNS + 禁重定向 + 禁代理（保留身份）。
- `UpstreamAccountRuntime::identity()` 由 `profile` + `device` 派生，`client()` 走上面两者之一。

## 已经统一的调用点

- driver 的全部 `send_*`：chat / responses（含 SSE 与 WebSocket）/ anthropic messages / gemini / image；
- `/v1/embeddings`（走 `upstream_runtime().client()`）；
- OAuth 刷新与 token 交换（`HttpOAuthRefresher::default()` 使用 Codex 身份默认 UA）；
- 反重力设备指纹仍由凭据里的 `device_os/device_arch` 覆盖 UA（在 identity 默认值之后应用，顺序正确）。

## 有意保留独立身份的地方

支付网关（支付宝）、GitHub release 检查、Clash 订阅拉取（`clash.meta/1.18`）、mihomo 控制器。这些不是 provider 流量，混用 CLI 身份反而错误。

## Codex 身份统一

之前同一份身份散在四处：`routes.rs` 的 authorize URL 写死 `originator=codex_cli_rs`、`profile.rs` 的 `CODEX_ORIGINATOR="codex-tui"`、UA 后缀写死 `Ubuntu 22.4.0; x86_64`、探测里又出现 `codex_cli_rs/0.1.0`。现在：

- `CODEX_ORIGINATOR` 是唯一来源，authorize URL 与出站头都用它（`codex-tui`）；
- UA 由 `DeviceProfile` 生成，不再写死后缀；
- `version` 头取自 `device.cli_version`；
- PKCE verifier 从 32 字节（43 字符）改为 **64 字节（86 字符）**，与官方 CLI 一致。

## 测试

- `transport::tests`：设备选择确定性、UA 形状、identity 缓存键区分、默认头填充不覆盖调用方 `Accept`；
- `driver_integration::device_identity_is_applied_to_upstream_requests`：真实 mock 上游，断言请求里带 `codex-tui/0.181.2 (macOS 15.1; aarch64) iTerm.app`、`originator: codex-tui`、`version: 0.181.2`、`accept-encoding: identity` 且没有 `gzip`。

## 还没做（如实记录）

- 真正的 `ClientHello`/JA3 伪造：rustls 不提供，需自写 TLS 栈，评估后不做；
- 浏览器向（Chrome/Safari）的 HTTP/2 SETTINGS 微调（`SETTINGS_MAX_CONCURRENT_STREAMS`、`INITIAL_WINDOW_SIZE` 细粒度差异）——reqwest 只暴露窗口/帧/自适应三项；
- 头部顺序：reqwest 的 `HeaderMap` 迭代顺序不等于发送顺序，hyper 会按自己的规则编码，无法保证与 Node/Go 完全一致。
