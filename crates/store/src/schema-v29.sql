-- Cold volume imports are independent owners, with fresh quota and a complete
-- reserved mount group even before typed backing references exist.
CREATE TABLE volume_snapshot_restorations (
    target_id TEXT PRIMARY KEY NOT NULL REFERENCES sandboxes(id),
    snapshot_id TEXT NOT NULL REFERENCES snapshots(id),
    operation_id TEXT NOT NULL UNIQUE REFERENCES operations(id),
    binding TEXT NOT NULL,
    binding_sha256 TEXT NOT NULL CHECK(length(binding_sha256)=64 AND binding_sha256 NOT GLOB '*[^0-9a-f]*'),
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    phase TEXT NOT NULL DEFAULT 'pending'
      CHECK(phase IN('pending','importing','materialized','active','discarding','discarded')),
    CHECK((phase='pending' AND dispatched=0)
          OR (phase='discarded')
          OR (phase IN('importing','materialized','active','discarding') AND dispatched=1))
);
CREATE INDEX volume_snapshot_restore_source ON volume_snapshot_restorations(snapshot_id,phase);
CREATE TABLE volume_snapshot_restore_slots (
    volume_id TEXT PRIMARY KEY NOT NULL REFERENCES managed_volumes(id),
    target_id TEXT NOT NULL REFERENCES volume_snapshot_restorations(target_id),
    attachment_id TEXT NOT NULL UNIQUE,
    ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 0 AND 7),
    mount_name TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK(read_only IN(0,1)),
    UNIQUE(target_id,ordinal),
    UNIQUE(target_id,mount_name)
);
CREATE TRIGGER volume_snapshot_restore_admission BEFORE INSERT ON volume_snapshot_restorations
WHEN NOT EXISTS(
    SELECT 1 FROM snapshots
    WHERE id=NEW.snapshot_id AND json_extract(request,'$.kind')='volumes' AND state='ready'
      AND source_sandbox_id<>NEW.target_id AND source_fenced=0 AND runtime_reference IS NOT NULL
)
BEGIN SELECT RAISE(ABORT,'volume restore requires the original ready snapshot'); END;
CREATE TRIGGER volume_snapshot_restore_immutable BEFORE UPDATE OF target_id,snapshot_id,operation_id,binding,binding_sha256
ON volume_snapshot_restorations
BEGIN SELECT RAISE(ABORT,'volume restore authority is immutable'); END;
CREATE TRIGGER volume_snapshot_restore_monotonic BEFORE UPDATE ON volume_snapshot_restorations
WHEN NEW.dispatched<OLD.dispatched OR NOT (
    OLD.phase=NEW.phase OR OLD.phase='pending' AND NEW.phase IN('importing','discarded')
    OR OLD.phase='importing' AND NEW.phase IN('materialized','discarding')
    OR OLD.phase='materialized' AND NEW.phase IN('active','discarding')
    OR OLD.phase='discarding' AND NEW.phase='discarded'
)
BEGIN SELECT RAISE(ABORT,'volume restore cannot replay a spent transition'); END;
CREATE TRIGGER volume_snapshot_restore_retained BEFORE DELETE ON volume_snapshot_restorations
BEGIN SELECT RAISE(ABORT,'volume restore history must remain replayable'); END;
CREATE TRIGGER volume_snapshot_restore_slot_admission BEFORE INSERT ON volume_snapshot_restore_slots
WHEN NOT EXISTS(
    SELECT 1 FROM volume_snapshot_restorations r JOIN managed_volumes v ON v.id=NEW.volume_id
    WHERE r.target_id=NEW.target_id AND r.phase='pending' AND v.phase='pending' AND v.dispatched=0
)
BEGIN SELECT RAISE(ABORT,'volume restore slot requires fresh owned backing'); END;
CREATE TRIGGER volume_snapshot_restore_slot_immutable BEFORE UPDATE ON volume_snapshot_restore_slots
BEGIN SELECT RAISE(ABORT,'volume restore slot is immutable'); END;
CREATE TRIGGER volume_snapshot_restore_slot_retained BEFORE DELETE ON volume_snapshot_restore_slots
BEGIN SELECT RAISE(ABORT,'volume restore slot history must remain replayable'); END;
CREATE TRIGGER volume_snapshot_restore_lease_fence BEFORE INSERT ON managed_volume_attachments
WHEN (
    EXISTS(SELECT 1 FROM volume_snapshot_restorations WHERE target_id=NEW.target_id)
    AND NOT EXISTS(
        SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id)
        WHERE s.target_id=NEW.target_id AND s.volume_id=NEW.volume_id
          AND s.attachment_id=NEW.id AND s.mount_name=NEW.mount_name AND s.read_only=NEW.read_only
          AND r.phase='materialized'
    )
) OR EXISTS(
    SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id)
    WHERE s.volume_id=NEW.volume_id AND s.target_id<>NEW.target_id AND r.phase<>'active'
)
BEGIN SELECT RAISE(ABORT,'volume restore lease differs from the reserved group'); END;
CREATE TRIGGER volume_snapshot_restore_source_fence BEFORE UPDATE OF state ON snapshots
WHEN NEW.state IN('collecting','collected') AND EXISTS(
    SELECT 1 FROM volume_snapshot_restorations
    WHERE snapshot_id=OLD.id AND phase NOT IN('active','discarded')
)
BEGIN SELECT RAISE(ABORT,'volume snapshot is retained by its original restore'); END;
UPDATE meta SET value='29' WHERE key='schema_version';
