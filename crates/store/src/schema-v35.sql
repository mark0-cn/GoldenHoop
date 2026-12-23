-- Protocol envelopes are wider than the live capacity policy. Rebuild
-- the referencing pair together in the existing BEGIN IMMEDIATE migration.
ALTER TABLE sandbox_batch_members RENAME TO members_v34;
ALTER TABLE sandbox_batches RENAME TO batches_v34;
CREATE TABLE sandbox_batches (
    id TEXT PRIMARY KEY NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    replicas INTEGER NOT NULL CHECK (replicas BETWEEN 1 AND 256),
    termination_requested_at TEXT
);
CREATE TABLE sandbox_batch_members (
    batch_id TEXT NOT NULL REFERENCES sandbox_batches(id),
    ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 255),
    sandbox_id TEXT NOT NULL UNIQUE REFERENCES sandboxes(id),
    termination_operation TEXT UNIQUE REFERENCES operations(id),
    PRIMARY KEY (batch_id, ordinal)
);
INSERT INTO sandbox_batches SELECT id,created_at,expires_at,replicas,termination_requested_at FROM batches_v34;
INSERT INTO sandbox_batch_members SELECT batch_id,ordinal,sandbox_id,termination_operation FROM members_v34;
DROP TABLE members_v34;
DROP TABLE batches_v34;
UPDATE meta SET value='35' WHERE key='schema_version';
