CREATE TABLE sandbox_batches (
    id TEXT PRIMARY KEY NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    replicas INTEGER NOT NULL CHECK (replicas BETWEEN 1 AND 16),
    termination_requested_at TEXT
);

CREATE TABLE sandbox_batch_members (
    batch_id TEXT NOT NULL REFERENCES sandbox_batches(id),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
    sandbox_id TEXT NOT NULL UNIQUE REFERENCES sandboxes(id),
    termination_operation TEXT UNIQUE REFERENCES operations(id),
    PRIMARY KEY (batch_id, ordinal)
);

UPDATE meta SET value='30' WHERE key='schema_version';
