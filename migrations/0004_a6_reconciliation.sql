ALTER TABLE request_logs
    ADD COLUMN IF NOT EXISTS a6_cost_nano_cny BIGINT,
    ADD COLUMN IF NOT EXISTS a6_cost_pending BOOLEAN NOT NULL DEFAULT FALSE;

CREATE TABLE IF NOT EXISTS a6_request_attempts (
    a6_user_id TEXT NOT NULL,
    upstream_request_id TEXT NOT NULL,
    request_id UUID NOT NULL,
    channel_id TEXT NOT NULL,
    observed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_lookup_at TIMESTAMPTZ,
    settled BOOLEAN NOT NULL DEFAULT FALSE,
    applied BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (a6_user_id, upstream_request_id)
);
CREATE INDEX IF NOT EXISTS idx_a6_attempts_request ON a6_request_attempts (request_id);
CREATE INDEX IF NOT EXISTS idx_a6_attempts_unapplied ON a6_request_attempts (a6_user_id, observed_at)
    WHERE NOT applied;
CREATE INDEX IF NOT EXISTS idx_request_logs_a6_pending ON request_logs (created_at)
    WHERE a6_cost_pending;

CREATE TABLE IF NOT EXISTS a6_cost_entries (
    a6_user_id TEXT NOT NULL,
    a6_log_id BIGINT NOT NULL,
    upstream_request_id TEXT NOT NULL,
    quota BIGINT NOT NULL,
    quota_per_usd NUMERIC NOT NULL,
    payment_fx_rate NUMERIC NOT NULL,
    cost_nano_cny BIGINT NOT NULL,
    PRIMARY KEY (a6_user_id, a6_log_id),
    FOREIGN KEY (a6_user_id, upstream_request_id)
        REFERENCES a6_request_attempts (a6_user_id, upstream_request_id)
        ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_a6_cost_entries_attempt ON a6_cost_entries (a6_user_id, upstream_request_id);

CREATE TABLE IF NOT EXISTS a6_reconciliation_cursors (
    a6_user_id TEXT PRIMARY KEY,
    cursor TEXT,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
