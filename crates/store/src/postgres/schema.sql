CREATE SCHEMA goldenhoop_control;
REVOKE ALL ON SCHEMA goldenhoop_control FROM PUBLIC;

CREATE TABLE goldenhoop_control.metadata (
    singleton BOOLEAN PRIMARY KEY CHECK (singleton),
    schema_version SMALLINT NOT NULL CHECK (schema_version > 0),
    installation_id UUID NOT NULL
);

CREATE TABLE goldenhoop_control.sandboxes (
    id UUID PRIMARY KEY,
    desired TEXT NOT NULL,
    state TEXT NOT NULL,
    cleanup TEXT NOT NULL,
    payload TEXT NOT NULL,
    request TEXT NOT NULL,
    handle TEXT,
    ever_running BOOLEAN NOT NULL DEFAULT false,
    cpu_millis BIGINT NOT NULL CHECK (cpu_millis >= 0),
    memory_bytes BIGINT NOT NULL CHECK (memory_bytes >= 0),
    pids BIGINT NOT NULL CHECK (pids >= 0),
    create_operation UUID NOT NULL
);

CREATE TABLE goldenhoop_control.operations (
    id UUID PRIMARY KEY,
    resource_id UUID NOT NULL REFERENCES goldenhoop_control.sandboxes(id),
    kind TEXT NOT NULL,
    state TEXT NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE (resource_id, id)
);
CREATE INDEX operations_pending ON goldenhoop_control.operations(resource_id, kind, state);

ALTER TABLE goldenhoop_control.sandboxes ADD CONSTRAINT sandbox_create_operation
    FOREIGN KEY (id, create_operation) REFERENCES goldenhoop_control.operations(resource_id, id)
    DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE goldenhoop_control.idempotency (
    scope TEXT NOT NULL,
    client_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    resource_id UUID NOT NULL,
    PRIMARY KEY (scope, client_key)
);

CREATE TABLE goldenhoop_control.sandbox_scopes (
    sandbox_id UUID PRIMARY KEY REFERENCES goldenhoop_control.sandboxes(id),
    parent_id UUID REFERENCES goldenhoop_control.sandboxes(id),
    root_id UUID NOT NULL REFERENCES goldenhoop_control.sandboxes(id),
    depth BIGINT NOT NULL CHECK (depth BETWEEN 0 AND 4),
    envelope_cpu BIGINT NOT NULL CHECK (envelope_cpu > 0),
    envelope_memory BIGINT NOT NULL CHECK (envelope_memory > 0),
    envelope_pids BIGINT NOT NULL CHECK (envelope_pids > 0),
    child_cpu BIGINT NOT NULL CHECK (child_cpu >= 0),
    child_memory BIGINT NOT NULL CHECK (child_memory >= 0),
    child_pids BIGINT NOT NULL CHECK (child_pids >= 0),
    feature_limit TEXT,
    CHECK ((parent_id IS NULL AND depth = 0 AND root_id = sandbox_id)
        OR (parent_id IS NOT NULL AND depth > 0 AND parent_id <> sandbox_id))
);
CREATE INDEX sandbox_scopes_parent ON goldenhoop_control.sandbox_scopes(parent_id, sandbox_id);
CREATE INDEX sandbox_scopes_root ON goldenhoop_control.sandbox_scopes(root_id, depth, sandbox_id);

CREATE TABLE goldenhoop_control.audit (
    sequence BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    timestamp TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    event TEXT NOT NULL,
    observation TEXT NOT NULL
);

CREATE FUNCTION goldenhoop_control.reject_audit_mutation() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp
    AS $function$
    BEGIN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'audit records are append only';
    END;
    $function$;

CREATE TRIGGER audit_no_mutation
    BEFORE UPDATE OR DELETE OR TRUNCATE ON goldenhoop_control.audit
    FOR EACH STATEMENT EXECUTE FUNCTION goldenhoop_control.reject_audit_mutation();
