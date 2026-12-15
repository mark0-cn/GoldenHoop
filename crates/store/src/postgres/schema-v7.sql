-- Development metadata belongs to the same installation and transaction
-- domain as sandbox admission. Payloads are opaque, never executed here.
SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    sandbox TEXT UNIQUE REFERENCES sandboxes(id),
    record TEXT NOT NULL,
    UNIQUE (owner,name)
);
CREATE TABLE revisions (
    id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    version BIGINT NOT NULL CHECK(version>0),
    sha TEXT NOT NULL,
    created TEXT NOT NULL,
    archive BYTEA NOT NULL CHECK (length(archive) BETWEEN 1 AND 268435456),
    PRIMARY KEY (id,version)
);
