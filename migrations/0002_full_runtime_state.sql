-- Extend request_logs with full commercial audit fields and add full runtime state store.

ALTER TABLE request_logs
    ADD COLUMN IF NOT EXISTS api_key_name TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS upstream_cost_nano_cny BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS profit_nano_cny BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS request_mode TEXT,
    ADD COLUMN IF NOT EXISTS reasoning_effort TEXT,
    ADD COLUMN IF NOT EXISTS upstream_status_code INT,
    ADD COLUMN IF NOT EXISTS upstream_error_message TEXT,
    ADD COLUMN IF NOT EXISTS upstream_error_detail TEXT,
    ADD COLUMN IF NOT EXISTS web_search_calls INT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS web_search_nano_cny BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS service_tier TEXT,
    ADD COLUMN IF NOT EXISTS is_self_account BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS client_ip TEXT;

CREATE INDEX IF NOT EXISTS idx_request_logs_created_at
    ON request_logs(created_at DESC);

CREATE TABLE IF NOT EXISTS refract_runtime_state (
    state_key TEXT PRIMARY KEY,
    payload JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
