CREATE TABLE templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    create_operation TEXT NOT NULL UNIQUE REFERENCES operations(id),
    current_version TEXT REFERENCES template_versions(id),
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN(0,1)),
    retire_operation TEXT UNIQUE REFERENCES operations(id),
    CHECK((retired=1)=(retire_operation IS NOT NULL))
);
CREATE TABLE template_versions (
    id TEXT PRIMARY KEY,
    template_id TEXT NOT NULL REFERENCES templates(id),
    snapshot_id TEXT NOT NULL REFERENCES snapshots(id),
    publication TEXT NOT NULL UNIQUE REFERENCES operations(id),
    expected_current TEXT REFERENCES template_versions(id),
    definition TEXT NOT NULL CHECK(json_valid(definition)),
    pin_request TEXT NOT NULL CHECK(json_valid(pin_request)),
    pin_request_sha256 TEXT NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN('pending','verifying','ready','unknown','retiring','closed')),
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    source_reserved INTEGER NOT NULL DEFAULT 1 CHECK(source_reserved IN(0,1)),
    created_at TEXT NOT NULL,
    retire_operation TEXT UNIQUE REFERENCES operations(id),
    error TEXT CHECK(error IS NULL OR json_valid(error)),
    close_receipt TEXT CHECK(close_receipt IS NULL OR json_valid(close_receipt)),
    CHECK((phase='closed')=(source_reserved=0)),
    CHECK(phase!='pending' OR dispatched=0),
    CHECK(phase NOT IN('verifying','ready','unknown') OR dispatched=1),
    CHECK(phase NOT IN('retiring','closed') OR retire_operation IS NOT NULL),
    CHECK((phase='closed')=(close_receipt IS NOT NULL))
);
CREATE INDEX template_versions_template ON template_versions(template_id,id);
CREATE INDEX template_versions_source ON template_versions(snapshot_id,source_reserved);
CREATE INDEX template_versions_work ON template_versions(phase,id);
CREATE TRIGGER template_version_immutable BEFORE UPDATE OF
    id,template_id,snapshot_id,publication,expected_current,definition,pin_request,pin_request_sha256,created_at
ON template_versions
BEGIN SELECT RAISE(ABORT,'template version intent is immutable'); END;
CREATE TRIGGER template_version_ready_source BEFORE INSERT ON template_versions
WHEN NOT EXISTS(SELECT 1 FROM snapshots WHERE id=NEW.snapshot_id AND state='ready'
    AND json_extract(payload,'$.kind')='rootfs')
BEGIN SELECT RAISE(ABORT,'template version requires Ready rootfs source'); END;
CREATE TRIGGER template_version_closed_permanently BEFORE UPDATE OF phase ON template_versions
WHEN OLD.phase='closed' AND NEW.phase!='closed'
BEGIN SELECT RAISE(ABORT,'closed template version cannot reopen'); END;
CREATE TRIGGER template_catalog_retired_permanently BEFORE UPDATE OF retired ON templates
WHEN OLD.retired=1 AND NEW.retired=0
BEGIN SELECT RAISE(ABORT,'retired template cannot reopen'); END;
CREATE TRIGGER template_current_ready_version BEFORE UPDATE OF current_version ON templates
WHEN NEW.current_version IS NOT NULL AND NOT EXISTS(
    SELECT 1 FROM template_versions WHERE id=NEW.current_version AND template_id=NEW.id
    AND phase='ready' AND dispatched=1 AND source_reserved=1)
BEGIN SELECT RAISE(ABORT,'template current version requires its own Ready publication'); END;
CREATE TRIGGER template_source_collection_fence BEFORE UPDATE OF state ON snapshots
WHEN NEW.state IN('collecting','collected') AND EXISTS(
    SELECT 1 FROM template_versions WHERE snapshot_id=NEW.id AND source_reserved=1)
BEGIN SELECT RAISE(ABORT,'snapshot has pending template content references'); END;
UPDATE meta SET value='23' WHERE key='schema_version';
