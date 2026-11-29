-- A fresh allocation and its startup execution are one durable admission.
-- Runtime scheduling is gated separately; no profile gains a capability here.
CREATE TABLE sandbox_startups (
    target_id TEXT PRIMARY KEY REFERENCES sandboxes(id),
    origin_target_id TEXT NOT NULL REFERENCES template_allocations(target_id),
    version_id TEXT NOT NULL REFERENCES template_versions(id),
    execution_id TEXT NOT NULL UNIQUE REFERENCES executions(id),
    version_sha256 TEXT NOT NULL,
    command_sha256 TEXT NOT NULL,
    binding_sha256 TEXT NOT NULL,
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    acknowledged INTEGER NOT NULL DEFAULT 0 CHECK(acknowledged IN(0,1) AND acknowledged<=dispatched),
    created_at TEXT NOT NULL
);
CREATE TRIGGER sandbox_startup_immutable BEFORE UPDATE OF target_id,origin_target_id,version_id,execution_id,version_sha256,command_sha256,binding_sha256,created_at ON sandbox_startups
BEGIN SELECT RAISE(ABORT,'startup execution intent is immutable'); END;
CREATE TRIGGER sandbox_startup_retained BEFORE DELETE ON sandbox_startups
BEGIN SELECT RAISE(ABORT,'startup execution binding must remain replayable'); END;
CREATE TRIGGER sandbox_startup_ack_permanent BEFORE UPDATE OF dispatched,acknowledged ON sandbox_startups
WHEN NEW.dispatched<OLD.dispatched OR NEW.acknowledged<OLD.acknowledged
BEGIN SELECT RAISE(ABORT,'startup dispatch and acknowledgement cannot regress'); END;
CREATE TRIGGER sandbox_startup_original_admission BEFORE INSERT ON sandbox_startups
WHEN NOT EXISTS(
    SELECT 1 FROM template_allocations a
    JOIN template_versions v ON v.id=a.version_id
    JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id
    JOIN executions e ON e.id=NEW.execution_id AND e.sandbox_id=a.target_id
    WHERE a.target_id=NEW.target_id AND NEW.origin_target_id=NEW.target_id
    AND a.version_id=NEW.version_id AND a.version_sha256=NEW.version_sha256
    AND json_type(v.definition,'$.definition.startup')='object'
    AND e.spec=json_extract(v.definition,'$.definition.startup')
    AND e.state='pending' AND r.dispatched=0 AND r.materialized=0 AND r.active=0 AND r.collected=0
    AND NEW.dispatched=0 AND NEW.acknowledged=0)
BEGIN SELECT RAISE(ABORT,'startup requires its original fresh allocation and command'); END;
CREATE TRIGGER sandbox_startup_execution_identity BEFORE UPDATE OF id,sandbox_id,spec ON executions
WHEN EXISTS(SELECT 1 FROM sandbox_startups WHERE execution_id=OLD.id)
BEGIN SELECT RAISE(ABORT,'startup original execution identity and command are immutable'); END;
UPDATE meta SET value='25' WHERE key='schema_version';
