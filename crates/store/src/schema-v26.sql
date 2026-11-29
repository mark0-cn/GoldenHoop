-- Preserve original fresh bindings. Memory continuation has a new public
-- execution UUID but keeps its captured agent identity and allocation lineage.
ALTER TABLE sandbox_startups ADD COLUMN source_execution_id TEXT REFERENCES executions(id);
ALTER TABLE sandbox_startups ADD COLUMN started_at TEXT;
UPDATE sandbox_startups SET started_at=(
    SELECT json_extract(e.payload,'$.started_at') FROM executions e
    WHERE e.id=sandbox_startups.execution_id AND e.sandbox_id=sandbox_startups.target_id)
WHERE acknowledged=1;
CREATE TRIGGER sandbox_startup_started_permanent BEFORE UPDATE OF started_at ON sandbox_startups
WHEN OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at
BEGIN SELECT RAISE(ABORT,'startup original start observation cannot change'); END;
CREATE TRIGGER sandbox_startup_execution_started BEFORE UPDATE OF payload ON executions
WHEN EXISTS(SELECT 1 FROM sandbox_startups s WHERE s.execution_id=OLD.id AND s.started_at IS NOT NULL
    AND (json_extract(NEW.payload,'$.started_at') IS NOT s.started_at
        OR json_extract(NEW.payload,'$.id') IS NOT s.execution_id
        OR json_extract(NEW.payload,'$.sandbox_id') IS NOT s.target_id))
BEGIN SELECT RAISE(ABORT,'startup payload must retain its original execution and start identity'); END;
DROP TRIGGER sandbox_startup_immutable;
CREATE TRIGGER sandbox_startup_immutable BEFORE UPDATE OF target_id,origin_target_id,version_id,execution_id,version_sha256,command_sha256,binding_sha256,created_at,source_execution_id ON sandbox_startups
BEGIN SELECT RAISE(ABORT,'startup execution intent is immutable'); END;
DROP TRIGGER sandbox_startup_original_admission;
CREATE TRIGGER sandbox_startup_original_admission BEFORE INSERT ON sandbox_startups
WHEN NOT (
    (NEW.source_execution_id IS NULL AND EXISTS(
        SELECT 1 FROM template_allocations a
        JOIN template_versions v ON v.id=a.version_id
        JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id
        JOIN executions e ON e.id=NEW.execution_id AND e.sandbox_id=a.target_id
        WHERE a.target_id=NEW.target_id AND NEW.origin_target_id=NEW.target_id
        AND a.version_id=NEW.version_id AND a.version_sha256=NEW.version_sha256
        AND json_type(v.definition,'$.definition.startup')='object'
        AND e.spec=json_extract(v.definition,'$.definition.startup')
        AND e.state='pending' AND r.dispatched=0 AND r.materialized=0 AND r.active=0 AND r.collected=0
        AND NEW.started_at IS NULL
        AND NEW.dispatched=0 AND NEW.acknowledged=0))
    OR (NEW.source_execution_id IS NOT NULL AND EXISTS(
        SELECT 1 FROM snapshot_restorations r
        JOIN restored_execution_bindings b ON b.target_id=r.target_id AND b.execution_id=NEW.execution_id
        JOIN sandbox_startups s ON s.execution_id=b.source_execution_id
        JOIN executions previous ON previous.id=s.execution_id AND previous.sandbox_id=s.target_id
        JOIN executions e ON e.id=b.execution_id AND e.sandbox_id=r.target_id
        JOIN snapshot_execution_candidates c ON c.snapshot_id=r.snapshot_id AND c.source_execution_id=previous.id
        JOIN snapshots snap ON snap.id=r.snapshot_id AND snap.source_sandbox_id=s.target_id
        LEFT JOIN restored_execution_bindings old ON old.execution_id=previous.id
        WHERE r.target_id=NEW.target_id AND b.source_execution_id=NEW.source_execution_id
        AND s.origin_target_id=NEW.origin_target_id AND s.version_id=NEW.version_id
        AND s.version_sha256=NEW.version_sha256 AND s.command_sha256=NEW.command_sha256
        AND s.dispatched=1 AND s.acknowledged=1 AND e.spec=c.spec AND e.spec=previous.spec
        AND b.agent_id=COALESCE(old.agent_id,previous.id)
        AND b.agent_sandbox_id=COALESCE(old.agent_sandbox_id,previous.sandbox_id)
        AND b.event_offset=c.cursor+COALESCE(old.event_offset,0)
        AND NEW.started_at=json_extract(c.payload,'$.started_at') AND NEW.started_at=s.started_at
        AND e.state='unknown' AND r.dispatched=0 AND r.active=0 AND r.collected=0
        AND NEW.dispatched=1 AND NEW.acknowledged=0)))
BEGIN SELECT RAISE(ABORT,'startup requires its original fresh or captured execution binding'); END;
UPDATE meta SET value='26' WHERE key='schema_version';
