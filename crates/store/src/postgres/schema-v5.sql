SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
CREATE TABLE desktop_workspace_generations (
    workspace_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    generation BIGINT NOT NULL CHECK(generation > 0),
    sandbox_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES sandboxes(id),
    snapshot_id TEXT COLLATE "C" UNIQUE REFERENCES snapshot_restorations(snapshot_id),
    lifecycle_nonce TEXT NOT NULL UNIQUE,
    hibernate_snapshot_id TEXT UNIQUE REFERENCES snapshots(id),
    resume_sandbox_id TEXT UNIQUE REFERENCES sandboxes(id),
    discard_operation_id TEXT UNIQUE REFERENCES operations(id) DEFERRABLE INITIALLY DEFERRED,
    CHECK(discard_operation_id IS NULL OR (hibernate_snapshot_id IS NOT NULL AND resume_sandbox_id IS NULL)),
    CHECK(resume_sandbox_id IS NULL OR hibernate_snapshot_id IS NOT NULL),
    PRIMARY KEY(workspace_id, generation),
    CHECK((generation = 1 AND workspace_id = sandbox_id AND snapshot_id IS NULL)
       OR (generation > 1 AND workspace_id <> sandbox_id AND snapshot_id IS NOT NULL))
);
UPDATE meta SET value='33' WHERE key='schema_version';
