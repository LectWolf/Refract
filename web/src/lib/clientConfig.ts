export function claudeSettingsJson(baseUrl: string, token: string): string {
  return JSON.stringify({
    env: { ANTHROPIC_BASE_URL: baseUrl, ANTHROPIC_AUTH_TOKEN: token },
  }, null, 2);
}

export function codexConfigToml(baseUrl: string, model: string | undefined, auth: { envKey: string } | { bearerToken: string }): string {
  const modelLine = model
    ? `model = ${JSON.stringify(model)}\nreview_model = ${JSON.stringify(model)}\n`
    : '# 模型发现后，可用 /model 选择模型\n';
  const authLine = 'envKey' in auth
    ? `env_key = ${JSON.stringify(auth.envKey)}`
    : `experimental_bearer_token = ${JSON.stringify(auth.bearerToken)}`;

  return `model_provider = "refract"
${modelLine}
[model_providers.refract]
name = "Refract"
base_url = ${JSON.stringify(baseUrl)}
model_catalog_url = ${JSON.stringify(`${baseUrl}/codex/models`)}
${authLine}
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false

[features]
api_key_model_discovery = true`;
}

export const importTargets = [
  { id: 'codex', label: 'Codex CLI' },
  { id: 'claude', label: 'Claude Code' },
  { id: 'gemini', label: 'Gemini CLI' },
] as const;

export type ImportTarget = typeof importTargets[number]['id'];

export function ccSwitchImportUrl(app: ImportTarget, origin: string, name: string, apiKey: string, options?: { codexBaseUrl?: string; model?: string }): string {
  const codexBaseUrl = options?.codexBaseUrl ?? `${origin}/v1`;
  const params = new URLSearchParams({ resource: 'provider', app, name, homepage: origin,
    endpoint: app === 'codex' ? codexBaseUrl : origin, apiKey });
  if (options?.model) params.set('model', options.model);
  if (app === 'codex') {
    const config = codexConfigToml(codexBaseUrl, options?.model, { bearerToken: apiKey });
    const bytes = new TextEncoder().encode(config);
    params.set('configFormat', 'toml');
    params.set('config', btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join('')));
  }
  return `ccswitch://v1/import?${params}`;
}

export function magpieImportUrl(origin: string, name: string, key: string, model?: string): string {
  const params = new URLSearchParams({ name, key, chat: `${origin}/v1`, responses: `${origin}/v1`,
    anthropic: origin, gemini: `${origin}/v1beta` });
  if (model) params.set('models', model);
  return `magpie://import?${params}`;
}
