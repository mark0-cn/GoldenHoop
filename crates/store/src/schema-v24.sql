-- The immutable allocation survives version retirement and current-pointer changes.
-- Independent materialization or positive original-target closure releases its hold.
CREATE TABLE template_allocations (
    target_id TEXT PRIMARY KEY REFERENCES rootfs_snapshot_restorations(target_id),
    version_id TEXT NOT NULL REFERENCES template_versions(id),
    version_sha256 TEXT NOT NULL,
    pin_request_sha256 TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX template_allocations_version ON template_allocations(version_id,target_id);
CREATE TRIGGER template_allocation_immutable BEFORE UPDATE ON template_allocations
BEGIN SELECT RAISE(ABORT,'template allocation intent is immutable'); END;
CREATE TRIGGER template_allocation_retained BEFORE DELETE ON template_allocations
BEGIN SELECT RAISE(ABORT,'template allocation identity must remain replayable'); END;
CREATE TRIGGER template_target_immutable BEFORE UPDATE OF target_id,snapshot_id,operation_id,request_payload
ON rootfs_snapshot_restorations
WHEN EXISTS(SELECT 1 FROM template_allocations WHERE target_id=OLD.target_id)
BEGIN SELECT RAISE(ABORT,'template target original request is immutable'); END;
CREATE TRIGGER template_target_release_permanent BEFORE UPDATE OF materialized,collected ON rootfs_snapshot_restorations
WHEN ((OLD.materialized=1 AND NEW.materialized=0) OR (OLD.collected=1 AND NEW.collected=0))
AND EXISTS(SELECT 1 FROM template_allocations WHERE target_id=OLD.target_id)
BEGIN SELECT RAISE(ABORT,'template target copy or closure acknowledgement cannot regress'); END;
CREATE TRIGGER template_allocation_ready_version BEFORE INSERT ON template_allocations
WHEN NOT EXISTS(
    SELECT 1 FROM template_versions v
    JOIN templates t ON t.id=v.template_id
    JOIN rootfs_snapshot_restorations r ON r.target_id=NEW.target_id
    WHERE v.id=NEW.version_id AND v.phase='ready' AND v.source_reserved=1 AND v.dispatched=1
    AND t.retired=0 AND json_type(v.pin_request,'$.defaults')='object'
    AND NEW.version_sha256=json_extract(v.pin_request,'$.version_sha256')
    AND NEW.pin_request_sha256=v.pin_request_sha256 AND r.snapshot_id=v.snapshot_id
    AND json_extract(r.request_payload,'$.request')=json_extract(v.pin_request,'$.defaults')
    AND json_extract(r.request_payload,'$.source')=json_extract(v.pin_request,'$.source')
    AND json_extract(r.request_payload,'$.manifest')=json_extract(v.pin_request,'$.manifest')
    AND json_extract(r.request_payload,'$.reference')=json_extract(v.pin_request,'$.reference'))
BEGIN SELECT RAISE(ABORT,'template allocation requires its own Ready frozen version'); END;
CREATE TRIGGER template_allocation_retirement_fence BEFORE UPDATE OF source_reserved,phase ON template_versions
WHEN (NEW.source_reserved=0 OR NEW.phase='closed') AND EXISTS(
    SELECT 1 FROM template_allocations a
    JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id
    WHERE a.version_id=NEW.id AND r.materialized=0 AND r.collected=0)
BEGIN SELECT RAISE(ABORT,'template version has pending independent target copies'); END;
UPDATE meta SET value='24' WHERE key='schema_version';
