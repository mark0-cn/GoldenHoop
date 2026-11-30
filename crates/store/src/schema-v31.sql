CREATE TABLE sandbox_pools (
    id TEXT PRIMARY KEY NOT NULL,
    profile TEXT NOT NULL,
    spec TEXT NOT NULL,
    created_at TEXT NOT NULL,
    retired_at TEXT,
    next_refill_ms INTEGER NOT NULL DEFAULT 0,
    refill_error TEXT
);
CREATE INDEX sandbox_pools_active ON sandbox_pools(id) WHERE retired_at IS NULL;

CREATE TABLE sandbox_pool_slots (
    sandbox_id TEXT PRIMARY KEY NOT NULL REFERENCES sandboxes(id),
    pool_id TEXT NOT NULL REFERENCES sandbox_pools(id),
    expires_at_ms INTEGER NOT NULL,
    worker_id TEXT,
    ready_at_ms INTEGER,
    claimed_at TEXT,
    CHECK ((worker_id IS NULL) = (ready_at_ms IS NULL))
);
CREATE INDEX sandbox_pool_slots_by_pool ON sandbox_pool_slots(pool_id,claimed_at);
CREATE INDEX sandbox_pool_idle_expiry ON sandbox_pool_slots(pool_id,expires_at_ms)
    WHERE claimed_at IS NULL;

CREATE TRIGGER sandbox_pool_claim_permanent
BEFORE UPDATE OF claimed_at ON sandbox_pool_slots
WHEN OLD.claimed_at IS NOT NULL AND NEW.claimed_at IS NOT OLD.claimed_at
BEGIN
    SELECT RAISE(ABORT, 'pool slot already has its only claim');
END;

UPDATE meta SET value='31' WHERE key='schema_version';
