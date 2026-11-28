CREATE TABLE rootfs_snapshot_restorations (
    target_id TEXT PRIMARY KEY REFERENCES sandboxes(id),
    snapshot_id TEXT NOT NULL REFERENCES snapshots(id),
    operation_id TEXT NOT NULL UNIQUE REFERENCES operations(id),
    request_payload TEXT NOT NULL CHECK(json_valid(request_payload)),
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    materialized INTEGER NOT NULL DEFAULT 0 CHECK(materialized IN(0,1)),
    active INTEGER NOT NULL DEFAULT 0 CHECK(active IN(0,1)),
    collected INTEGER NOT NULL DEFAULT 0 CHECK(collected IN(0,1)),
    runtime_handle TEXT,
    materialization TEXT,
    CHECK(materialized=0 OR (materialization IS NOT NULL AND json_valid(materialization))),
    CHECK(active=0 OR (dispatched=1 AND materialized=1 AND collected=0)),
    CHECK(collected=0 OR active=0)
);
CREATE INDEX rootfs_restorations_snapshot ON rootfs_snapshot_restorations(snapshot_id,target_id);
CREATE TRIGGER rootfs_restorations_require_kind BEFORE INSERT ON rootfs_snapshot_restorations
WHEN (SELECT json_extract(payload,'$.kind') FROM snapshots WHERE id=NEW.snapshot_id) IS NOT 'rootfs'
BEGIN SELECT RAISE(ABORT,'rootfs restoration requires rootfs snapshot kind'); END;
CREATE TRIGGER rootfs_restorations_separate_target BEFORE INSERT ON rootfs_snapshot_restorations
WHEN EXISTS(SELECT 1 FROM snapshot_restorations WHERE target_id=NEW.target_id)
BEGIN SELECT RAISE(ABORT,'target already belongs to memory restoration'); END;
CREATE TRIGGER memory_restorations_separate_target BEFORE INSERT ON snapshot_restorations
WHEN EXISTS(SELECT 1 FROM rootfs_snapshot_restorations WHERE target_id=NEW.target_id)
BEGIN SELECT RAISE(ABORT,'target already belongs to rootfs restoration'); END;
UPDATE meta SET value='22' WHERE key='schema_version';
