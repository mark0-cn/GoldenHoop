-- Additive tables for the shared API. They do not change legacy worker
-- records or participate in the destructive lifecycle of a sandbox.
CREATE TABLE IF NOT EXISTS flow_spaces (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, title TEXT NOT NULL, created BIGINT NOT NULL,
    quota BIGINT, retention BIGINT, UNIQUE(owner,title)
);
CREATE TABLE IF NOT EXISTS flow_members (
    space TEXT REFERENCES flow_spaces(id), subject TEXT NOT NULL, role TEXT NOT NULL, label TEXT NOT NULL,
    PRIMARY KEY(space,subject)
);
CREATE INDEX IF NOT EXISTS flow_member_by_subject ON flow_members(subject,space);
CREATE TABLE IF NOT EXISTS flow_mounts (
    actor TEXT NOT NULL, workspace TEXT NOT NULL, space TEXT NOT NULL REFERENCES flow_spaces(id),
    collect TEXT NOT NULL, PRIMARY KEY(actor,workspace)
);
CREATE TABLE IF NOT EXISTS flow_files (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), path TEXT NOT NULL, version TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK(size_bytes>=0), created BIGINT NOT NULL, expires BIGINT,
    record TEXT NOT NULL, UNIQUE(space,path,version)
);
CREATE INDEX IF NOT EXISTS flow_files_space ON flow_files(space,id);
CREATE INDEX IF NOT EXISTS flow_files_expiry ON flow_files(expires) WHERE expires IS NOT NULL;
-- A grant is a reference to a single immutable version, never membership.
CREATE TABLE IF NOT EXISTS flow_file_shares (
    id TEXT PRIMARY KEY, file_id TEXT NOT NULL REFERENCES flow_files(id) ON DELETE CASCADE,
    sender TEXT NOT NULL, recipient TEXT NOT NULL, created BIGINT NOT NULL, revoked BIGINT,
    CHECK (sender<>recipient)
);
CREATE INDEX IF NOT EXISTS flow_share_incoming ON flow_file_shares(recipient,created) WHERE revoked IS NULL;
CREATE INDEX IF NOT EXISTS flow_share_sender ON flow_file_shares(sender,created) WHERE revoked IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS flow_share_active ON flow_file_shares(file_id,recipient) WHERE revoked IS NULL;
CREATE TABLE IF NOT EXISTS flow_chunks (
    space TEXT NOT NULL REFERENCES flow_spaces(id), sha TEXT NOT NULL, blob TEXT NOT NULL UNIQUE,
    size_bytes BIGINT NOT NULL, used_at BIGINT NOT NULL, state TEXT NOT NULL,
    PRIMARY KEY(space,sha)
);
CREATE TABLE IF NOT EXISTS flow_refs (
    file_id TEXT NOT NULL REFERENCES flow_files(id) ON DELETE CASCADE, slot BIGINT NOT NULL, blob TEXT NOT NULL REFERENCES flow_chunks(blob),
    PRIMARY KEY(file_id,slot)
);
CREATE INDEX IF NOT EXISTS flow_refs_by_blob ON flow_refs(blob);
CREATE TABLE IF NOT EXISTS flow_uploads (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), actor TEXT NOT NULL,
    expires BIGINT NOT NULL, size_bytes BIGINT NOT NULL, spec TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS flow_upload_expiry ON flow_uploads(expires);
CREATE TABLE IF NOT EXISTS flow_ci_parts (
    upload TEXT REFERENCES flow_uploads(id) ON DELETE CASCADE,
    slot BIGINT NOT NULL, PRIMARY KEY(upload,slot)
);
CREATE TABLE IF NOT EXISTS flow_plans (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), owner TEXT NOT NULL,
    title TEXT NOT NULL, created BIGINT NOT NULL, spec TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS flow_plan_space ON flow_plans(space,created);
CREATE TABLE IF NOT EXISTS flow_runs (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), actor TEXT NOT NULL,
    plan TEXT, previous TEXT, created BIGINT NOT NULL, spec TEXT NOT NULL, auth TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS flow_run_space ON flow_runs(space,created);
CREATE TABLE IF NOT EXISTS flow_pins (
    run TEXT NOT NULL REFERENCES flow_runs(id), file_id TEXT NOT NULL REFERENCES flow_files(id),
    PRIMARY KEY(run,file_id)
);
CREATE INDEX IF NOT EXISTS flow_pins_by_file ON flow_pins(file_id);
CREATE TABLE IF NOT EXISTS flow_steps (
    id TEXT PRIMARY KEY, run TEXT NOT NULL REFERENCES flow_runs(id), ordinal BIGINT NOT NULL,
    state TEXT NOT NULL, revision BIGINT NOT NULL, due BIGINT NOT NULL, claim TEXT, lease BIGINT,
    sandbox TEXT, record TEXT NOT NULL, UNIQUE(run,ordinal)
);
CREATE INDEX IF NOT EXISTS flow_pending ON flow_steps(due,lease) WHERE state NOT IN ('passed','failed','cancelled','delivered');
CREATE INDEX IF NOT EXISTS flow_step_sandbox ON flow_steps(sandbox);
CREATE TABLE IF NOT EXISTS flow_controls (
    id TEXT NOT NULL, step TEXT NOT NULL REFERENCES flow_steps(id), created BIGINT NOT NULL,
    command TEXT NOT NULL, done BIGINT, PRIMARY KEY(id,step)
);
CREATE UNIQUE INDEX IF NOT EXISTS flow_one_decision ON flow_controls(step) WHERE done IS NULL;
CREATE TABLE IF NOT EXISTS flow_actions (
    actor TEXT NOT NULL, space TEXT NOT NULL, request_key TEXT NOT NULL, fingerprint TEXT NOT NULL,
    target TEXT NOT NULL, created BIGINT NOT NULL, receipt TEXT, PRIMARY KEY(actor,space,request_key)
);
CREATE TABLE IF NOT EXISTS flow_events (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), actor TEXT NOT NULL,
    at_ms BIGINT NOT NULL, action TEXT NOT NULL, target TEXT, detail TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS flow_event_space ON flow_events(space,at_ms);
-- One-time CI credentials. Only digests and non-secret scopes are persisted.
CREATE TABLE IF NOT EXISTS flow_integrations (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES flow_spaces(id), plan TEXT NOT NULL REFERENCES flow_plans(id),
    name TEXT NOT NULL, verifier TEXT NOT NULL UNIQUE, expires BIGINT NOT NULL, revoked BIGINT
);
CREATE TABLE IF NOT EXISTS flow_integration_receipts (
    request TEXT PRIMARY KEY, integration TEXT NOT NULL REFERENCES flow_integrations(id), kind TEXT NOT NULL
);
