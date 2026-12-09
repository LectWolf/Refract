ALTER TABLE request_logs ADD COLUMN IF NOT EXISTS cost_breakdown JSONB;
