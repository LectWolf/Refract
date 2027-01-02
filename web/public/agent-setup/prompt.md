# Refract API 与客户端接入指南

这份文档用于协助用户配置自己的客户端。以下载本文的站点为准，从同一站点的 `/api/public/catalog` 读取 `site.primary_api_url`。该值为空时使用当前站点根地址。若配置的地址不属于用户预期的服务，请先确认地址再使用密钥。下文用 `BASE` 表示根地址，末尾不含 `/v1`。

## 1. 确认范围并准备密钥

1. 确认用户想接入的工具、模型、操作系统，以及是否需要修改现有配置。只读当前配置来确认已有提供方和默认模型。
2. 引导用户从本站的 `/portal/keys` 创建或选用一把启用的 API 密钥。按需要选择固定分组或智能路由。不要使用登录会话、管理员令牌或账户密码代替推理密钥。
3. 优先让用户通过本机环境变量 `REFRACT_API_KEY` 或客户端的安全凭据输入框提供密钥。避免要求用户将密钥发到聊天里。不要在输出、日志、提交或示例中回显密钥。

## 2. 选定模型及协议

- 请求 `GET BASE/v1/models`，使用 `Authorization: Bearer <API_KEY>`。从返回的 `data[].id` 读取这个密钥可用的模型 ID。这个操作只读取目录。
- 对照本站 `/models` 的协议和价格。Codex 使用 Responses，Claude Code 使用 Messages，OpenCode 的 OpenAI 兼容配置通常使用 Chat Completions，Gemini CLI 使用 Gemini 原生接口。模型和分组必须开放相应协议。
- Claude Code 是客户端。标注 Messages「转换」的模型经网关转换后可用于 Claude Code，回答能力和计费以选定的模型为准。原生 Claude 的供给以模型广场为准。
- DeepSeek 联网工具使用独立端点。搜索发送 `POST BASE/v1/tools/search` 和 `{"query":"DeepSeek","count":1}`，网页读取发送 `POST BASE/v1/tools/fetch` 和 `{"url":"https://example.com/"}`。使用同一 Bearer 密钥，确认当前分组有对应渠道并查看按次费用。详细字段见本站 `/docs?page=reference-native-search` 和 `/docs?page=reference-native-fetch`。
- 遇到 `401`，检查密钥是否正确、已启用和未过期。遇到 `403` 或 `404`，检查分组、模型权限和路径。不要为排查问题自动更换密钥或切换到会产生不同费用的分组。

## 3. 配置所选客户端

只修改用户选定的 Refract 提供方条目，保留其他供应商和用户设置。用实际地址替换 `BASE`，用选定的模型 ID 替换 `MODEL_ID`。

| 客户端 | 地址 | 认证与模型 |
| --- | --- | --- |
| Codex CLI | `BASE/v1` | 自定义提供方使用 `wire_api = "responses"` 和 `env_key = "REFRACT_API_KEY"`，选择支持 Responses 的模型 |
| Claude Code | `BASE` | `ANTHROPIC_BASE_URL`、`ANTHROPIC_AUTH_TOKEN`，使用支持 Messages 的模型 |
| Gemini CLI | `BASE` | `GOOGLE_GEMINI_BASE_URL`、`GOOGLE_GENAI_API_VERSION=v1beta`、`GEMINI_API_KEY` |
| OpenCode / 通用 OpenAI 客户端 | `BASE/v1` | OpenAI 兼容提供方，使用站内推理密钥，选择支持 Chat 的模型 |
| Magpie / CC Switch | 本站文档 `/docs?page=agent-setup` | 使用对应客户端的导入按钮并在桌面应用内确认 |

Codex 的完整示例见本站 `/docs?page=agent-codex`。若希望使用动态模型目录，示例使用 `model_catalog_url = "BASE/v1/codex/models"`；首次接入可先显式设置模型并用 HTTP 方式验证。

## 4. 验证并汇报

先确认客户端读取了正确的地址、模型和认证方式。需要发起真实推理验证时，征得用户同意后发送一条短消息即可。模型目录可读与推理成功应分别确认。保留接口返回的请求 ID 和脱敏错误信息供排查。

汇报配置的客户端、API 地址、模型、修改位置和验证结果。若缺少密钥或模型权限，告诉用户在哪里补齐。不要创建、轮换或删除密钥，也不要调整付款或账户设置。
