# 分组模型端点（model_endpoints）

## 为什么需要

一个分组里混着三种模型：只回答 chat 的、只做 embedding 的、只出图的。在此之前的粒度是「分组 → 模型白名单」+「渠道 → 协议」，没有「这个模型对外只开放哪个端点」的表达方式。结果是：

- embedding 专用模型（如 `text-embedding-3-small`）出现在 `/v1/models` 里像普通 chat 模型，客户端拿它发 chat 直接吃定价 403 或上游 400；
- 反过来，chat 模型发 `/v1/embeddings` 会一直跑到上游才失败。

新增 `model_endpoints`：**模型模式 → 允许的端点集合**。

## 语义

```json
"model_endpoints": {
  "text-embedding-*": ["embeddings"],
  "gpt-5.1": ["chat", "responses"]
}
```

- **未列出的模型不受限制**（默认放行）——加一条限制不会顺手锁死整个分组；
- 命中的模型只能走列出的端点，其它端点返回 404 并说明原因：
  - 网关：`分组「x」未为模型「y」开放 chat 端点`；
  - embeddings：`分组未为模型「y」开放 embeddings 端点`；
- 模式匹配用现有的通配规则（`*` 后缀），**最长前缀优先**：同时写 `text-*` 和 `text-embedding-*` 时后者生效；
- 端点取值：`chat`（`/v1/chat/completions`）、`responses`、`messages`、`gemini`、`image`、`embeddings`。

## 生效位置

| 位置 | 行为 |
|---|---|
| 路由选择（`refract-router`） | 分组模型白名单之后、选渠道之前校验，未开放直接 404，不消耗渠道 |
| `POST /v1/embeddings` | 先查分组端点策略，未开放直接 404 |
| `GET /v1/models` | 只声明 embeddings 的模型标为 `"category": "embedding"`，即使没有价格规则也会列出来 |
| 管理 API | `POST /admin/groups` 的 `model_endpoints` 字段；省略该字段保留旧值，`{}` 清空 |
| 面板 | 分组编辑弹窗底部「模型端点」：每行一个模型模式 + 端点 chip（多选） |

## 线上配置（日月橙子 / sub.mcii.cc）

要让 `text-embedding-3-small` 和 `text-embedding-3-large` 走 embedding：

1. 渠道（账号）的模型列表含 `text-embedding-3-small`、`text-embedding-3-large`（或用通配）；
2. 渠道启用 `open_ai_chat`（embeddings 复用 OpenAI 兼容路径）；
3. 分组 `supported_models` 放行这两个名字；
4. 分组 `model_endpoints` 声明 `{"text-embedding-*": ["embeddings"]}`（可选，但推荐——能防误走 chat）；
5. 缺价不影响 embeddings（按 0 计费）；chat 仍需要价格规则，0 价也算。

## 测试

- `refract-router::group::tests::endpoint_policy_is_open_until_a_model_is_declared`
- `refract-router::group::tests::endpoint_policy_uses_the_most_specific_pattern`
- `gateway_e2e::embeddings_route_with_model_mapping_and_pass_upstream_errors_through`：端点策略拒绝时 404 且不发上游请求；`/v1/models` 中 `text-embedding-3-small` 的 `category` 为 `embedding`。


## 模型支持哪些协议（展示）

用户的模型广场和管理员的「查看模型终价」按分组及具体模型 ID 展示 `Chat`、`Responses`、`Messages`、`Gemini`、`Images` 和 `Embeddings`。`GET /api/public/catalog`、`GET /admin/groups/{id}/model-protocols` 和 `GET /v1/models` 使用同一套分组协议计算。

- 悬浮具体模型 ID 查看「直连」与「转换」协议。按分组模型白名单、端点配置、分组及渠道映射和已启用的平台渠道计算。同一个协议同时具有直连与转换路径时，优先展示可直连。
- 管理员可逐行验证、输入一个完整的模型 ID 或确认后批量验证。后台白名单列表和批量范围以分组白名单及分组映射入口为准。通配规则只匹配具体模型，`*` 不会展开为整个账号模型库。
- 验证发送小样本请求并检查返回结果，按渠道、实际模型和上游协议保存结果。同一模型共享同一个上游路径的对外协议共用一次请求。测试结果供管理员查看，正常路由使用原有配置。
- 保存、导入、启动和打开模型目录均不会触发推理协议检测。新增账号仍可同步模型元数据，限额刷新及故障恢复检查独立运行。
- 模型或分组映射目标命中 `embed`、`embedding`、`embeddings` 等完整名称段，或以 `bge-`、`gte-`、`voyage-` 开头时，默认开放 Embeddings。`model_endpoints` 显式配置优先，能覆盖推断结果。`/v1/embeddings` 采用直传线路，缺少独立价格规则时按 0 计费。

## 跨协议调用

- Chat、Responses、Messages 和 Gemini `generateContent` 共享对话中间格式。入口与上游一致时保留原生请求和响应，协议不同时先转换请求，再把响应或 SSE 事件转回入口格式。分组的模型端点白名单决定允许哪些入口，`fallback_protocols` 决定可以转换到哪些上游协议。
- 模型广场的「转换」说明该分组有这条调用路径。原生 Logprobs、指纹、缓存字段、SSE 分帧、推理签名和提供方会话状态需要各自的原生协议或原会话。自定义函数、常见输入参数和用量可转换，图片、文档、结构化输出、内置工具及推理档位受目标模型和协议限制。
- `GET /v1beta/models` 和模型详情按 Gemini 路径展示可用模型。`POST /v1beta/models/{model}:countTokens` 返回网关估算，通过 `x-refract-token-count: estimated` 标识。Gemini `generateContent` 和 `streamGenerateContent` 可用 `x-goog-api-key` 或 `?key=` 鉴权。
- DeepSeek 原生搜索通过 `POST /v1/tools/search` 提供。请求可传 `query`、`count`、`need_content` 和用于路由的 `model`（默认 `deepseek-flash`）。目前选择使用 API Key、已经开启 Chat 的 DeepSeek 官方或可达鸭渠道。固定分组或智能路由仍受密钥和分组权限约束。成功返回原生 `results`，按现有联网搜索费计一次。
- DeepSeek 网页读取通过 `POST /v1/tools/fetch` 提供。使用与搜索相同的 Bearer 密钥。请求传入 `url` 和可选的路由 `model`（默认 `deepseek-flash`）。当前由支持 Chat 的可达鸭渠道处理，例如 `{"url":"https://example.com/"}`，成功返回原生 `content` 和上游提供的 `title`。没有可用渠道时返回 `503`。
- 在分组编辑中分别填写联网搜索费和网页读取费，单位为元/次。模型指定搜索费时优先使用模型价格，否则使用分组搜索费。均未填写时，独立 Search / Fetch 以 ¥0.01 为基础单价，对话内搜索按 Token 计费。网页读取费留空则沿用生效的搜索单价，填 `0` 免费。成功的独立 Search / Fetch 请求各计一次，扣费按生效的销售倍率计算，成本按渠道成本倍率计算。失败不扣费。
