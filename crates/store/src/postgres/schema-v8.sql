-- Configuration presets are not OCI images or filesystem snapshots.
-- Versioned definitions contain no credential references. Connection secrets
-- are independently encrypted and are never returned by the public API.
SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
CREATE TABLE sandbox_presets (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    version BIGINT NOT NULL CHECK (version > 0),
    payload TEXT NOT NULL CHECK (octet_length(payload) <= 131072),
    UNIQUE (owner, name)
);
CREATE TABLE sandbox_preset_history (
    id TEXT NOT NULL REFERENCES sandbox_presets(id) ON DELETE CASCADE,
    version BIGINT NOT NULL CHECK (version > 0),
    payload TEXT NOT NULL CHECK (octet_length(payload) <= 131072),
    PRIMARY KEY (id, version)
);
CREATE TABLE sandbox_connections (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    metadata TEXT NOT NULL CHECK (octet_length(metadata) <= 8192),
    sealed TEXT NOT NULL CHECK (octet_length(sealed) <= 65536),
    UNIQUE (owner, name)
);
