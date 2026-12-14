-- Queue membership changes in the same transaction as the operation itself.
-- Keep finished history out of worker scans on both SQLite and PostgreSQL.
CREATE INDEX IF NOT EXISTS scheduler_live ON sandboxes(id) WHERE cleanup <> 'complete';
CREATE INDEX IF NOT EXISTS scheduler_stopping ON sandboxes(id)
    WHERE cleanup <> 'complete' AND desired = 'terminated';
CREATE INDEX IF NOT EXISTS scheduler_expiring
    ON sandboxes(substr(json_extract(payload,'$.expires_at'),1,19),id)
    WHERE cleanup <> 'complete';
CREATE INDEX IF NOT EXISTS scheduler_operations ON operations(resource_id,kind)
    WHERE state IN ('pending','running');
CREATE INDEX IF NOT EXISTS scheduler_executions ON executions(sandbox_id)
    WHERE state IN ('pending','running','unknown');
CREATE INDEX IF NOT EXISTS scheduler_contexts ON code_contexts(sandbox_id)
    WHERE cleanup <> 'complete';
CREATE INDEX IF NOT EXISTS scheduler_artifacts ON artifacts(id)
    WHERE state IN ('pending','uploading','deleting') OR (state IN ('failed','deleted') AND cleanup <> 'complete');
