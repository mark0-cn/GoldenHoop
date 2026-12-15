SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
ALTER TABLE desktop_workspace_generations DROP CONSTRAINT desktop_workspace_generations_snapshot_id_fkey;
ALTER TABLE snapshot_restorations DROP CONSTRAINT snapshot_restorations_pkey;
ALTER TABLE snapshot_restorations ADD COLUMN forked BIGINT NOT NULL DEFAULT 0 CHECK (forked IN (0,1));
ALTER TABLE snapshot_restorations ADD PRIMARY KEY (snapshot_id,target_id);
CREATE UNIQUE INDEX single_continuation ON snapshot_restorations(snapshot_id) WHERE forked=0;
ALTER TABLE desktop_workspace_generations ADD FOREIGN KEY(snapshot_id,sandbox_id)
    REFERENCES snapshot_restorations(snapshot_id,target_id);
UPDATE meta SET value='34' WHERE key='schema_version';
