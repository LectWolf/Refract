type Field = [name: string, type: string, required: boolean, description: string];

interface Endpoint {
  id: `reference-${string}`;
  label: string;
  method: 'GET' | 'POST';
  path: `/${string}`;
  description: string;
  fields?: Field[];
  body?: object;
  files?: [name: string, value: string][];
  auth?: 'anthropic' | 'gemini';
  result: string;
}

const model: Field = ['model', 'string', true, '该密钥可用且开放此协议的模型 ID。'];
const stream: Field = ['stream', 'boolean', false, '设为 true 时以 SSE 返回，省略时使用普通 JSON 响应。'];
const message = { role: 'user', content: 'Reply with OK.' };

export const apiEndpoints = [
  { id: 'reference-models', label: '模型列表', method: 'GET', path: '/v1/models',
    description: '查询当前 API 密钥可见的模型。固定分组、模型白名单及模型映射会影响返回结果。',
    result: '读取 data[].id 获取可以写入请求的模型 ID。' },
  { id: 'reference-chat', label: 'Chat Completions', method: 'POST', path: '/v1/chat/completions',
    description: '使用 OpenAI Chat 兼容格式发送多轮消息。', fields: [model, ['messages', 'array', true, '按顺序传入角色和消息内容。'], stream],
    body: { model: 'MODEL_ID', messages: [message], stream: false }, result: '读取 choices[0].message.content。流式请求从 choices[0].delta 读取增量。' },
  { id: 'reference-responses', label: 'Responses', method: 'POST', path: '/v1/responses',
    description: '发送文本或结构化输入。Codex 可使用此端点。', fields: [model, ['input', 'string / array', true, '文本输入或结构化输入项。'], ['instructions', 'string', false, '本次请求的系统级说明。'], stream],
    body: { model: 'MODEL_ID', input: 'Reply with OK.', stream: false }, result: '普通响应的 output[] 包含消息项，消息的 content[] 可包含 output_text。' },
  { id: 'reference-messages', label: 'Messages', method: 'POST', path: '/v1/messages', auth: 'anthropic',
    description: '通过 Anthropic Messages 协议发送对话。Claude Code 使用此端点。', fields: [model, ['messages', 'array', true, '对话消息。系统提示可通过顶层 system 传入。'], ['max_tokens', 'integer', true, '最大输出 Token 数。'], stream],
    body: { model: 'MODEL_ID', max_tokens: 256, messages: [message] }, result: '从 content[] 中读取 type 为 text 的内容项。' },
  { id: 'reference-gemini', label: 'Gemini generateContent', method: 'POST', path: '/v1beta/models/MODEL_ID:generateContent', auth: 'gemini',
    description: '使用 Gemini 原生协议发送内容。将路径中的 MODEL_ID 替换为模型 ID。', fields: [['contents', 'array', true, '包含 parts 数组，每项可传入文本或模型支持的内容。']],
    body: { contents: [{ parts: [{ text: 'Reply with OK.' }] }] }, result: '读取 candidates[].content.parts[]。流式版本使用同一路径下的 :streamGenerateContent?alt=sse。' },
  { id: 'reference-native-search', label: 'DeepSeek 原生搜索', method: 'POST', path: '/v1/tools/search',
    description: '由分组指定的兼容渠道或分组内的原生搜索渠道处理。使用已开放 Chat 的固定分组或智能路由密钥，有搜索结果时按分组设定的最终单价计 1 次，空结果免费。',
    fields: [['query', 'string', true, '搜索词。'], ['count', 'integer', false, '请求结果数，省略时使用上游默认值。'], ['need_content', 'boolean', false, '是否请求正文，由上游决定可用内容。'], ['model', 'string', false, '用于选择分组、渠道和价格，默认 deepseek-flash。']],
    body: { query: 'DeepSeek', count: 1, need_content: false }, result: '原样返回上游 JSON。从 results[] 读取结果，分组没有可用原生搜索渠道时返回 503。' },
  { id: 'reference-native-fetch', label: 'DeepSeek 网页读取', method: 'POST', path: '/v1/tools/fetch',
    description: '读取指定公开网页的正文。使用已开放 Chat 的固定分组或智能路由密钥，需要分组指定或分组内有支持网页读取的渠道。有正文时按分组设定的最终单价计 1 次，空正文免费。网页读取费留空时沿用联网搜索费。',
    fields: [['url', 'string', true, '公开的 HTTP 或 HTTPS 网页地址。'], ['model', 'string', false, '用于选择分组、渠道和价格，默认 deepseek-flash。']],
    body: { url: 'https://example.com/' }, result: '返回上游 JSON。content 是正文，title 是标题（由上游提供）。地址无效返回 400，没有可用网页读取渠道时返回 503。' },
  { id: 'reference-image', label: '文生图', method: 'POST', path: '/v1/images/generations',
    description: '根据提示词生成图片。具体分辨率和输出格式由模型决定。', fields: [model, ['prompt', 'string', true, '图片描述。'], ['size', 'string', false, '使用模型支持的尺寸。']],
    body: { model: 'MODEL_ID', prompt: 'A blue ceramic cup on a wooden table.' }, result: '从 data[] 读取模型支持的图片 URL 或 Base64 数据。' },
  { id: 'reference-image-edit', label: '图生图', method: 'POST', path: '/v1/images/edits',
    description: '使用 multipart/form-data 上传参考图，并填写修改说明。', fields: [model, ['image', 'file', true, '本地参考图片文件。'], ['prompt', 'string', true, '希望对参考图执行的修改。']],
    files: [['model', 'MODEL_ID'], ['image', '@reference.png'], ['prompt', 'Change the background to white.']], result: '从 data[] 读取生成的图片。' },
  { id: 'reference-embeddings', label: 'Embeddings', method: 'POST', path: '/v1/embeddings',
    description: '将文本转成向量。需使用分组开放的向量模型。', fields: [model, ['input', 'string / array', true, '需要向量化的文本或文本数组。']],
    body: { model: 'MODEL_ID', input: 'Example text for embedding.' }, result: '从 data[].embedding 读取向量，使用 index 对应原输入。' },
  { id: 'reference-usage', label: '密钥用量', method: 'GET', path: '/v1/usage',
    description: '查询发起请求的密钥用量。可通过 days 查询最近 1 至 90 天。', fields: [['days', 'integer', false, '查询天数，默认 7 天。']],
    result: '响应包括用量汇总、按日及按模型统计。' },
] satisfies Endpoint[];

export type ReferencePage = typeof apiEndpoints[number]['id'];

export function referenceSnippet(endpoint: Endpoint, origin: string): string {
  const auth = endpoint.auth === 'anthropic' ? ['-H "x-api-key: $REFRACT_API_KEY"', `-H 'anthropic-version: 2023-06-01'`]
    : endpoint.auth === 'gemini' ? ['-H "x-goog-api-key: $REFRACT_API_KEY"']
    : ['-H "Authorization: Bearer $REFRACT_API_KEY"'];
  const request = [`curl${endpoint.method === 'POST' ? ' -X POST' : ''} '${origin}${endpoint.path}'`, ...auth];
  if (endpoint.body) request.push(`-H 'Content-Type: application/json'`, `-d '${JSON.stringify(endpoint.body, null, 2)}'`);
  if (endpoint.files) request.push(...endpoint.files.map(([name, value]) => `-F '${name}=${value}'`));
  return request.join(' \\\n  ');
}
