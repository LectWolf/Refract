-- Refract Initial Schema for PostgreSQL 18 (native uuidv7() + daily partitioned request_logs)
-- All monetary amounts are stored as exact integer nano-CNY (1 CNY = 1,000,000,000 nano_cny).

CREATE TABLE IF NOT EXISTS tenants (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    username TEXT NOT NULL UNIQUE,
    email TEXT UNIQUE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'user', -- 'admin' | 'user'
    status TEXT NOT NULL DEFAULT 'active', -- 'active' | 'disabled'
    balance_nano_cny BIGINT NOT NULL DEFAULT 0,
    rate_multiplier_bps INT NOT NULL DEFAULT 10000, -- 10000 = 1.00x
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS groups (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    category TEXT NOT NULL, -- 'openai' | 'claude' | 'gemini' | 'deepseek' | custom
    rate_multiplier_bps INT NOT NULL DEFAULT 10000,
    supported_models TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    fallback_protocols TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    failback_intervals_secs INT[] NOT NULL DEFAULT ARRAY[300, 600],
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS api_keys (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    group_id UUID NOT NULL REFERENCES groups(id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    key_prefix TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    quota_nano_cny BIGINT,
    spent_nano_cny BIGINT NOT NULL DEFAULT 0,
    rpm_limit INT,
    concurrency_limit INT,
    status TEXT NOT NULL DEFAULT 'active', -- 'active' | 'disabled' | 'revoked'
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_api_keys_tenant ON api_keys(tenant_id);

CREATE TABLE IF NOT EXISTS upstream_accounts (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    group_id UUID NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'primary', -- 'primary' | 'backup'
    priority INT NOT NULL DEFAULT 0,
    weight INT NOT NULL DEFAULT 100,
    base_url TEXT NOT NULL,
    protocol_overrides JSONB NOT NULL DEFAULT '{}'::JSONB,
    enabled_protocols TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    probe_results JSONB NOT NULL DEFAULT '{}'::JSONB,
    credential_type TEXT NOT NULL, -- 'api_key' | 'oauth'
    credential_json JSONB NOT NULL,
    proxy_config JSONB NOT NULL DEFAULT '{"mode":"direct"}'::JSONB,
    profile_kind TEXT NOT NULL DEFAULT 'generic',
    balance_probe_config JSONB,
    last_balance_snapshot JSONB,
    capabilities JSONB NOT NULL DEFAULT '{}'::JSONB,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_upstream_accounts_group ON upstream_accounts(group_id);

CREATE TABLE IF NOT EXISTS model_prices (
    model_id TEXT PRIMARY KEY,
    pricing_mode TEXT NOT NULL, -- 'per_token' | 'per_image' | 'hybrid'
    price_config JSONB NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS redeem_codes (
    code_hash TEXT PRIMARY KEY,
    code_prefix TEXT NOT NULL,
    amount_nano_cny BIGINT NOT NULL,
    used_by_tenant_id UUID REFERENCES tenants(id),
    used_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    note TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS payment_orders (
    out_trade_no TEXT PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    channel TEXT NOT NULL, -- 'alipay_qr'
    amount_nano_cny BIGINT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending', -- 'pending' | 'paid' | 'closed'
    external_trade_no TEXT,
    qr_code_url TEXT,
    paid_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_payment_orders_tenant ON payment_orders(tenant_id, created_at DESC);

CREATE TABLE IF NOT EXISTS balance_ledger (
    id UUID PRIMARY KEY DEFAULT uuidv7(),
    tenant_id UUID NOT NULL REFERENCES tenants(id),
    delta_nano_cny BIGINT NOT NULL,
    balance_after_nano_cny BIGINT NOT NULL,
    reason TEXT NOT NULL,
    ref_id TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_balance_ledger_tenant ON balance_ledger(tenant_id, created_at DESC);

CREATE TABLE IF NOT EXISTS system_settings (
    key TEXT PRIMARY KEY,
    value JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO system_settings (key, value)
VALUES ('log_retention_days', '30'::JSONB)
ON CONFLICT (key) DO NOTHING;

-- Daily range-partitioned detailed request & performance logs for fast DROP cleanup.
CREATE TABLE IF NOT EXISTS request_logs (
    id UUID NOT NULL DEFAULT uuidv7(),
    tenant_id UUID NOT NULL,
    api_key_id UUID NOT NULL,
    group_id UUID NOT NULL,
    account_id UUID,
    model TEXT NOT NULL,
    ingress_protocol TEXT NOT NULL,
    upstream_protocol TEXT NOT NULL,
    execution_path TEXT NOT NULL,
    status_code INT NOT NULL,
    cost_nano_cny BIGINT NOT NULL,
    group_multiplier_bps INT NOT NULL,
    user_multiplier_bps INT NOT NULL,
    uncached_input_tokens BIGINT NOT NULL DEFAULT 0,
    cache_read_tokens BIGINT NOT NULL DEFAULT 0,
    cache_write_5m_tokens BIGINT NOT NULL DEFAULT 0,
    cache_write_1h_tokens BIGINT NOT NULL DEFAULT 0,
    output_tokens BIGINT NOT NULL DEFAULT 0,
    reasoning_tokens BIGINT NOT NULL DEFAULT 0,
    image_count INT NOT NULL DEFAULT 0,
    cache_hit_rate DOUBLE PRECISION NOT NULL DEFAULT 0,
    ttft_ms INT,
    total_duration_ms INT NOT NULL DEFAULT 0,
    tps DOUBLE PRECISION NOT NULL DEFAULT 0,
    error_kind TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (id, created_at)
) PARTITION BY RANGE (created_at);

CREATE INDEX IF NOT EXISTS idx_request_logs_tenant_time
    ON request_logs(tenant_id, created_at DESC);

CREATE TABLE IF NOT EXISTS request_logs_default
    PARTITION OF request_logs DEFAULT;
