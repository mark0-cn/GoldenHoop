-- Preserve the member keys and foreign keys. Admission additionally tests
-- live installation and template capacity before reserving any resources.
SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
ALTER TABLE sandbox_batches
    DROP CONSTRAINT sandbox_batches_replicas_check,
    ADD CONSTRAINT sandbox_batches_replicas_check CHECK (replicas BETWEEN 1 AND 256);
ALTER TABLE sandbox_batch_members
    DROP CONSTRAINT sandbox_batch_members_ordinal_check,
    ADD CONSTRAINT sandbox_batch_members_ordinal_check CHECK (ordinal BETWEEN 0 AND 255);
CREATE INDEX IF NOT EXISTS active_disk_dispatch ON meta (key text_pattern_ops)
    WHERE key LIKE 'disk-active.v1.%';
CREATE INDEX IF NOT EXISTS billed_executions ON executions(sandbox_id)
    WHERE state IN ('pending','running','unknown');
