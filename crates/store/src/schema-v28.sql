-- Own the exact provider before granting a volume capture its first dispatch.
-- A pre-v28 in-flight capture cannot be backfilled from today's configuration.
CREATE TABLE volume_snapshot_dispatches (
    snapshot_id TEXT PRIMARY KEY NOT NULL REFERENCES snapshots(id),
    store_id TEXT NOT NULL CHECK(length(store_id)=36),
    request_sha256 TEXT NOT NULL CHECK(length(request_sha256)=64 AND request_sha256 NOT GLOB '*[^0-9a-f]*')
);
CREATE TRIGGER volume_snapshot_dispatch_admission BEFORE INSERT ON volume_snapshot_dispatches
WHEN NOT EXISTS(
    SELECT 1 FROM snapshots
    WHERE id=NEW.snapshot_id AND json_extract(request,'$.kind')='volumes'
      AND state='pending' AND dispatched=0 AND source_fenced=1
)
BEGIN SELECT RAISE(ABORT,'volume snapshot dispatch requires the original pending intent'); END;
CREATE TRIGGER volume_snapshot_dispatch_required BEFORE UPDATE OF dispatched ON snapshots
WHEN json_extract(OLD.request,'$.kind')='volumes' AND (
    NEW.dispatched<OLD.dispatched OR (OLD.dispatched=0 AND NEW.dispatched=1
    AND NOT EXISTS(SELECT 1 FROM volume_snapshot_dispatches WHERE snapshot_id=OLD.id))
)
BEGIN SELECT RAISE(ABORT,'volume snapshot dispatch requires an original store binding'); END;
CREATE TRIGGER volume_snapshot_dispatch_immutable BEFORE UPDATE ON volume_snapshot_dispatches
BEGIN SELECT RAISE(ABORT,'original volume snapshot dispatch is immutable'); END;
CREATE TRIGGER volume_snapshot_dispatch_retained BEFORE DELETE ON volume_snapshot_dispatches
BEGIN SELECT RAISE(ABORT,'original volume snapshot dispatch must remain replayable'); END;
UPDATE meta SET value='28' WHERE key='schema_version';
