-- Private managed volume and attachment authority. No live provider or public
-- VolumeSnapshot capability is enabled by metadata admission.
CREATE TABLE managed_volumes (
    id TEXT PRIMARY KEY,
    installation_id TEXT NOT NULL,
    generation TEXT NOT NULL UNIQUE,
    creation_id TEXT NOT NULL UNIQUE,
    profile TEXT NOT NULL,
    capacity_bytes INTEGER NOT NULL CHECK(capacity_bytes>=4194304 AND capacity_bytes<=17179869184 AND capacity_bytes%4096=0),
    request_sha256 TEXT NOT NULL,
    request TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN('pending','provisioning','ready','unknown','deleting','collected')),
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    reference TEXT,
    delete_requested INTEGER NOT NULL DEFAULT 0 CHECK(delete_requested IN(0,1)),
    delete_dispatched INTEGER NOT NULL DEFAULT 0 CHECK(delete_dispatched IN(0,1) AND delete_dispatched<=delete_requested AND delete_dispatched<=dispatched),
    reserved INTEGER NOT NULL DEFAULT 1 CHECK(reserved IN(0,1)),
    collection TEXT,
    created_at TEXT NOT NULL,
    CHECK((phase='collected')=(reserved=0)),
    CHECK(delete_requested=(phase IN('deleting','collected'))),
    CHECK(phase!='pending' OR dispatched=0),
    CHECK(phase NOT IN('provisioning','ready','unknown') OR dispatched=1),
    CHECK(phase!='ready' OR (dispatched=1 AND reference IS NOT NULL AND delete_requested=0)),
    CHECK(phase!='collected' OR (delete_requested=1 AND collection IS NOT NULL))
);
CREATE INDEX managed_volume_reservations ON managed_volumes(reserved,profile);
CREATE TABLE managed_volume_attachments (
    id TEXT PRIMARY KEY,
    volume_id TEXT NOT NULL REFERENCES managed_volumes(id),
    target_id TEXT NOT NULL REFERENCES sandboxes(id),
    mount_name TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK(read_only IN(0,1)),
    request_sha256 TEXT NOT NULL,
    request TEXT NOT NULL,
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    attached INTEGER NOT NULL DEFAULT 0 CHECK(attached IN(0,1) AND attached<=dispatched),
    closing INTEGER NOT NULL DEFAULT 0 CHECK(closing IN(0,1)),
    closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN(0,1) AND closed<=closing),
    receipt TEXT,
    collection TEXT,
    created_at TEXT NOT NULL,
    CHECK(closed=0 OR collection IS NOT NULL),
    CHECK(attached=0 OR receipt IS NOT NULL)
);
CREATE UNIQUE INDEX managed_volume_target_mount ON managed_volume_attachments(target_id,mount_name) WHERE closed=0;
CREATE UNIQUE INDEX managed_volume_target_backing ON managed_volume_attachments(volume_id,target_id) WHERE closed=0;
CREATE TRIGGER managed_volume_writer_exclusive BEFORE INSERT ON managed_volume_attachments
WHEN EXISTS(SELECT 1 FROM managed_volume_attachments WHERE volume_id=NEW.volume_id AND closed=0 AND (read_only=0 OR NEW.read_only=0))
BEGIN SELECT RAISE(ABORT,'volume writer requires exclusive original attachment'); END;
CREATE TRIGGER managed_volume_attachment_admission BEFORE INSERT ON managed_volume_attachments
WHEN NOT EXISTS(SELECT 1 FROM managed_volumes WHERE id=NEW.volume_id AND phase='ready' AND reserved=1 AND delete_requested=0)
BEGIN SELECT RAISE(ABORT,'volume is not accepting attachments'); END;
CREATE TRIGGER managed_volume_identity BEFORE UPDATE OF id,installation_id,generation,creation_id,profile,capacity_bytes,request_sha256,request,created_at ON managed_volumes
BEGIN SELECT RAISE(ABORT,'original volume intent is immutable'); END;
CREATE TRIGGER managed_volume_permanent BEFORE UPDATE ON managed_volumes
WHEN NEW.dispatched<OLD.dispatched OR NEW.delete_requested<OLD.delete_requested OR NEW.delete_dispatched<OLD.delete_dispatched OR NEW.reserved>OLD.reserved
    OR (OLD.reference IS NOT NULL AND NEW.reference IS NOT OLD.reference)
    OR (OLD.collection IS NOT NULL AND NEW.collection IS NOT OLD.collection)
    OR (OLD.delete_requested=1 AND NEW.phase NOT IN('deleting','collected'))
    OR (OLD.phase='collected' AND NEW.phase!='collected')
BEGIN SELECT RAISE(ABORT,'volume authority cannot be replayed'); END;
CREATE TRIGGER managed_volume_collection_fence BEFORE UPDATE OF reserved ON managed_volumes
WHEN NEW.reserved=0 AND EXISTS(SELECT 1 FROM managed_volume_attachments WHERE volume_id=OLD.id AND closed=0)
BEGIN SELECT RAISE(ABORT,'original volume attachments still require collection'); END;
CREATE TRIGGER managed_volume_attachment_identity BEFORE UPDATE OF id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at ON managed_volume_attachments
BEGIN SELECT RAISE(ABORT,'original volume attachment is immutable'); END;
CREATE TRIGGER managed_volume_attachment_permanent BEFORE UPDATE ON managed_volume_attachments
WHEN NEW.dispatched<OLD.dispatched OR NEW.attached<OLD.attached OR NEW.closing<OLD.closing OR NEW.closed<OLD.closed
    OR (OLD.receipt IS NOT NULL AND NEW.receipt IS NOT OLD.receipt)
    OR (OLD.collection IS NOT NULL AND NEW.collection IS NOT OLD.collection)
BEGIN SELECT RAISE(ABORT,'volume attachment authority cannot be replayed'); END;
CREATE TRIGGER managed_volume_retained BEFORE DELETE ON managed_volumes
BEGIN SELECT RAISE(ABORT,'volume history must remain replayable'); END;
CREATE TRIGGER managed_volume_attachment_retained BEFORE DELETE ON managed_volume_attachments
BEGIN SELECT RAISE(ABORT,'volume attachment history must remain replayable'); END;
UPDATE meta SET value='27' WHERE key='schema_version';
