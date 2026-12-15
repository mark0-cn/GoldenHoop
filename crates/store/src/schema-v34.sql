-- One ordinary continuation remains unique. Explicit forks have distinct target IDs.
-- Rebuild the two dependent tables inside the existing BEGIN IMMEDIATE transaction.
DROP TRIGGER rootfs_restorations_separate_target;
DROP TRIGGER memory_restorations_separate_target;
DROP TRIGGER sandbox_startup_original_admission;
ALTER TABLE desktop_workspace_generations RENAME TO desktop_orig_v33;
ALTER TABLE restored_execution_bindings RENAME TO execution_orig_v33;
ALTER TABLE snapshot_restorations RENAME TO restore_orig_v33;
CREATE TABLE snapshot_restorations (
    snapshot_id TEXT NOT NULL REFERENCES snapshots(id),
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES sandboxes(id),
    operation_id TEXT NOT NULL UNIQUE REFERENCES operations(id),
    target_payload TEXT NOT NULL,
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    active INTEGER NOT NULL DEFAULT 0 CHECK(active IN(0,1)),
    collected INTEGER NOT NULL DEFAULT 0 CHECK(collected IN(0,1)),
    runtime_handle TEXT,
    forked INTEGER NOT NULL DEFAULT 0 CHECK(forked IN (0,1)),
    UNIQUE(snapshot_id,target_id)
);
CREATE TABLE restored_execution_bindings (
    execution_id TEXT PRIMARY KEY REFERENCES executions(id),
    target_id TEXT NOT NULL REFERENCES snapshot_restorations(target_id),
    source_execution_id TEXT NOT NULL REFERENCES executions(id),
    agent_id TEXT NOT NULL,
    agent_sandbox_id TEXT NOT NULL,
    event_offset INTEGER NOT NULL CHECK(event_offset>=0),
    UNIQUE(target_id,agent_id)
);
CREATE TABLE desktop_workspace_generations (
    workspace_id TEXT NOT NULL REFERENCES sandboxes(id),
    generation INTEGER NOT NULL CHECK(generation > 0),
    sandbox_id TEXT NOT NULL UNIQUE REFERENCES sandboxes(id),
    snapshot_id TEXT UNIQUE,
    lifecycle_nonce TEXT NOT NULL UNIQUE,
    hibernate_snapshot_id TEXT UNIQUE REFERENCES snapshots(id),
    resume_sandbox_id TEXT UNIQUE REFERENCES sandboxes(id),
    discard_operation_id TEXT UNIQUE REFERENCES operations(id) DEFERRABLE INITIALLY DEFERRED,
    CHECK(discard_operation_id IS NULL OR (hibernate_snapshot_id IS NOT NULL AND resume_sandbox_id IS NULL)),
    CHECK(resume_sandbox_id IS NULL OR hibernate_snapshot_id IS NOT NULL),
    PRIMARY KEY(workspace_id, generation),
    FOREIGN KEY(snapshot_id,sandbox_id) REFERENCES snapshot_restorations(snapshot_id,target_id),
    CHECK((generation = 1 AND workspace_id = sandbox_id AND snapshot_id IS NULL)
       OR (generation > 1 AND workspace_id <> sandbox_id AND snapshot_id IS NOT NULL))
);
INSERT INTO snapshot_restorations(snapshot_id,target_id,operation_id,target_payload,dispatched,active,collected,runtime_handle)
    SELECT snapshot_id,target_id,operation_id,target_payload,dispatched,active,collected,runtime_handle FROM restore_orig_v33;
INSERT INTO restored_execution_bindings SELECT * FROM execution_orig_v33;
INSERT INTO desktop_workspace_generations SELECT * FROM desktop_orig_v33;
DROP TABLE desktop_orig_v33;
DROP TABLE execution_orig_v33;
DROP TABLE restore_orig_v33;
CREATE UNIQUE INDEX single_continuation ON snapshot_restorations(snapshot_id) WHERE forked=0;
CREATE TRIGGER rootfs_restorations_separate_target BEFORE INSERT ON rootfs_snapshot_restorations
WHEN EXISTS(SELECT 1 FROM snapshot_restorations WHERE target_id=NEW.target_id)
BEGIN SELECT RAISE(ABORT,'target already belongs to memory restoration'); END;
CREATE TRIGGER memory_restorations_separate_target BEFORE INSERT ON snapshot_restorations
WHEN EXISTS(SELECT 1 FROM rootfs_snapshot_restorations WHERE target_id=NEW.target_id)
BEGIN SELECT RAISE(ABORT,'target already belongs to rootfs restoration'); END;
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
UPDATE meta SET value='34' WHERE key='schema_version';
