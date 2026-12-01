-- PostgreSQL layout for the shared metadata catalog (SQLite schema v31).
-- Run under the installation's write lock and inside the migration transaction.
-- The schema owner and its ACL are verified by the caller.
SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;

CREATE FUNCTION json_valid(body TEXT) RETURNS BOOLEAN
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    AS 'SELECT pg_catalog.pg_input_is_valid(body, ''json'')';

-- Shared queries use simple object paths. JSON (not JSONB) retains the
-- serialized representation of nested request and execution objects.
CREATE FUNCTION json_extract(body TEXT, path TEXT) RETURNS TEXT
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    AS 'SELECT body::json #>> pg_catalog.string_to_array(pg_catalog.substr(path, 3), ''.'')';
CREATE FUNCTION json_type(body TEXT, path TEXT) RETURNS TEXT
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    AS 'SELECT pg_catalog.json_typeof(body::json #> pg_catalog.string_to_array(pg_catalog.substr(path, 3), ''.''))';

-- Preserve the already recorded native root IDs and receipts in place.
ALTER TABLE sandboxes DROP CONSTRAINT sandbox_create_operation,
    DROP CONSTRAINT root_handle_requires_dispatch;
ALTER TABLE operations DROP CONSTRAINT operations_resource_id_fkey;
ALTER TABLE sandbox_scopes
    DROP CONSTRAINT sandbox_scopes_sandbox_id_fkey,
    DROP CONSTRAINT sandbox_scopes_parent_id_fkey,
    DROP CONSTRAINT sandbox_scopes_root_id_fkey;
ALTER TABLE sandboxes
    ALTER COLUMN id TYPE TEXT COLLATE "C" USING id::text,
    ALTER COLUMN create_operation TYPE TEXT COLLATE "C" USING create_operation::text,
    ALTER COLUMN start_dispatch_id TYPE TEXT COLLATE "C" USING start_dispatch_id::text,
    ALTER COLUMN ever_running DROP DEFAULT;
ALTER TABLE sandboxes
    ALTER COLUMN ever_running TYPE BIGINT USING CASE WHEN ever_running THEN 1 ELSE 0 END,
    ALTER COLUMN ever_running SET DEFAULT 0,
    ADD CONSTRAINT ever_running_is_bit CHECK (ever_running IN (0, 1));
ALTER TABLE operations
    ALTER COLUMN id TYPE TEXT COLLATE "C" USING id::text,
    ALTER COLUMN resource_id TYPE TEXT COLLATE "C" USING resource_id::text;
ALTER TABLE idempotency
    ALTER COLUMN resource_id TYPE TEXT COLLATE "C" USING resource_id::text;
ALTER TABLE sandbox_scopes
    ALTER COLUMN sandbox_id TYPE TEXT COLLATE "C" USING sandbox_id::text,
    ALTER COLUMN parent_id TYPE TEXT COLLATE "C" USING parent_id::text,
    ALTER COLUMN root_id TYPE TEXT COLLATE "C" USING root_id::text,
    ALTER COLUMN child_cpu SET DEFAULT 0,
    ALTER COLUMN child_memory SET DEFAULT 0,
    ALTER COLUMN child_pids SET DEFAULT 0;
ALTER TABLE sandbox_scopes
    ADD FOREIGN KEY (sandbox_id) REFERENCES sandboxes(id),
    ADD FOREIGN KEY (parent_id) REFERENCES sandboxes(id),
    ADD FOREIGN KEY (root_id) REFERENCES sandboxes(id);
ALTER TABLE sandboxes ADD CONSTRAINT sandbox_create_operation
    FOREIGN KEY (id, create_operation) REFERENCES operations(resource_id, id)
    DEFERRABLE INITIALLY DEFERRED;

-- Root rows with a native dispatch retain their exact immutable receipt.
-- The common writer also uses this table for local-style root/child records.
CREATE OR REPLACE FUNCTION preserve_root_generation() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp
AS $function$
BEGIN
    IF OLD.start_dispatch_id IS NOT NULL
        AND (NEW.start_dispatch_id IS DISTINCT FROM OLD.start_dispatch_id
          OR (OLD.handle IS NOT NULL AND NEW.handle IS DISTINCT FROM OLD.handle)
          OR (OLD.desired = 'terminated' AND NEW.desired <> 'terminated')
          OR (OLD.cleanup = 'complete' AND (NEW.cleanup <> 'complete' OR NEW.state <> OLD.state))) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'sandbox generation or terminal state cannot change';
    END IF;
    RETURN NEW;
END;
$function$;

ALTER TABLE audit ALTER COLUMN timestamp DROP DEFAULT;
ALTER TABLE audit ALTER COLUMN timestamp TYPE TEXT COLLATE "C"
    USING pg_catalog.to_char(pg_catalog.timezone('UTC', timestamp), 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"');
ALTER TABLE audit ALTER COLUMN timestamp SET DEFAULT
    (pg_catalog.to_char(pg_catalog.timezone('UTC', pg_catalog.clock_timestamp()), 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'));
ALTER TABLE audit ALTER COLUMN observation DROP NOT NULL;

-- Business tables.

CREATE TABLE meta (key TEXT COLLATE "C" PRIMARY KEY, value TEXT COLLATE "C" NOT NULL);

CREATE TABLE executions (
    id TEXT COLLATE "C" PRIMARY KEY,
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    state TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    spec TEXT COLLATE "C" NOT NULL,
    cancel_requested BIGINT NOT NULL DEFAULT 0,
    cursor BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE events (
    execution_id TEXT COLLATE "C" NOT NULL REFERENCES executions(id),
    sequence BIGINT NOT NULL,
    kind TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(execution_id, sequence)
);

CREATE TABLE artifacts (
    id TEXT COLLATE "C" PRIMARY KEY,
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    desired TEXT COLLATE "C" NOT NULL,
    state TEXT COLLATE "C" NOT NULL,
    cleanup TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    request TEXT COLLATE "C" NOT NULL,
    create_operation TEXT COLLATE "C" NOT NULL
);

CREATE TABLE sessions (
    execution_id TEXT COLLATE "C" PRIMARY KEY REFERENCES executions(id),
    spec TEXT COLLATE "C" NOT NULL
);

CREATE TABLE session_controls (
    execution_id TEXT COLLATE "C" NOT NULL REFERENCES sessions(execution_id),
    sequence BIGINT NOT NULL,
    state TEXT COLLATE "C" NOT NULL,
    fingerprint TEXT COLLATE "C" NOT NULL,
    request TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    input_bytes BIGINT NOT NULL,
    PRIMARY KEY(execution_id,sequence)
);

CREATE TABLE code_contexts (
    id TEXT COLLATE "C" PRIMARY KEY,
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    desired TEXT COLLATE "C" NOT NULL,
    state TEXT COLLATE "C" NOT NULL,
    cleanup TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0,
    ever_ready BIGINT NOT NULL DEFAULT 0,
    cursor BIGINT NOT NULL DEFAULT 0,
    event_cursor BIGINT NOT NULL DEFAULT 0,
    background_bytes BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE code_runs (
    rowid BIGINT GENERATED ALWAYS AS IDENTITY UNIQUE,
    id TEXT COLLATE "C" PRIMARY KEY,
    context_id TEXT COLLATE "C" NOT NULL REFERENCES code_contexts(id),
    state TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    spec TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0,
    cancel_requested BIGINT NOT NULL DEFAULT 0,
    settled BIGINT NOT NULL DEFAULT 0,
    pending_result TEXT COLLATE "C",
    output_bytes BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE code_context_sources (
    context_id TEXT COLLATE "C" NOT NULL REFERENCES code_contexts(id),
    sequence BIGINT NOT NULL,
    fingerprint TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(context_id,sequence)
);

CREATE TABLE code_context_events (
    context_id TEXT COLLATE "C" NOT NULL REFERENCES code_contexts(id),
    sequence BIGINT NOT NULL,
    run_id TEXT COLLATE "C",
    kind TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(context_id,sequence)
);

CREATE TABLE network_allocations (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    generation TEXT COLLATE "C" NOT NULL UNIQUE,
    phase TEXT COLLATE "C" NOT NULL CHECK(phase IN ('reserved','provisioning','bound','collecting','collected','unknown')),
    revision BIGINT NOT NULL CHECK(revision>=0),
    network_id TEXT COLLATE "C" UNIQUE,
    bridge TEXT COLLATE "C" NOT NULL,
    ifindex BIGINT,
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE network_allocation_events (
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES network_allocations(sandbox_id),
    revision BIGINT NOT NULL CHECK(revision>=0),
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(sandbox_id,revision)
);

CREATE TABLE network_controllers (
    controller_generation TEXT COLLATE "C" PRIMARY KEY,
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    allocation_generation TEXT COLLATE "C" NOT NULL,
    phase TEXT COLLATE "C" NOT NULL CHECK(phase IN ('reserved','creating','created','starting','running','collecting','collected')),
    revision BIGINT NOT NULL CHECK(revision>=0),
    container_id TEXT COLLATE "C" UNIQUE,
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE network_controller_events (
    controller_generation TEXT COLLATE "C" NOT NULL REFERENCES network_controllers(controller_generation),
    revision BIGINT NOT NULL CHECK(revision>=0),
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(controller_generation,revision)
);

CREATE TABLE network_policies (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    allocation_generation TEXT COLLATE "C" NOT NULL,
    revision BIGINT NOT NULL CHECK(revision>=0),
    desired_revision BIGINT NOT NULL CHECK(desired_revision>=0),
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE network_policy_events (
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES network_policies(sandbox_id),
    revision BIGINT NOT NULL CHECK(revision>=0),
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(sandbox_id, revision)
);

CREATE TABLE network_policy_users (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    revision BIGINT NOT NULL CHECK(revision>0),
    policy TEXT COLLATE "C" NOT NULL
);

CREATE TABLE network_policy_changes (
    operation_id TEXT COLLATE "C" PRIMARY KEY REFERENCES operations(id),
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE network_policy_applied_sources (
    sandbox_id TEXT COLLATE "C" NOT NULL,
    source_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    source_revision BIGINT NOT NULL CHECK(source_revision>=0),
    source_sha256 TEXT COLLATE "C" NOT NULL,
    control_revision BIGINT NOT NULL,
    PRIMARY KEY(sandbox_id, source_id, source_revision),
    FOREIGN KEY(sandbox_id, control_revision)
        REFERENCES network_policy_events(sandbox_id, revision)
);

CREATE TABLE network_create_dispatches (
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    kind TEXT COLLATE "C" NOT NULL CHECK(kind IN('bridge','workload')),
    allocation_generation TEXT COLLATE "C" NOT NULL,
    attempt TEXT COLLATE "C" NOT NULL UNIQUE,
    payload TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY(sandbox_id,kind)
);

CREATE TABLE api_keys (
    id TEXT COLLATE "C" PRIMARY KEY,
    verifier BYTEA NOT NULL CHECK(length(verifier)=32),
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE credential_bindings (
    id TEXT COLLATE "C" PRIMARY KEY,
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    revision BIGINT NOT NULL CHECK(revision>0),
    fingerprint TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    sealed TEXT COLLATE "C"
);

CREATE TABLE credential_cas (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    public_pem TEXT COLLATE "C" NOT NULL,
    public_sha256 TEXT COLLATE "C" NOT NULL,
    sealed TEXT COLLATE "C" NOT NULL
);

CREATE TABLE credential_epochs (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    controller_generation TEXT COLLATE "C" NOT NULL REFERENCES network_controllers(controller_generation),
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE credential_audit_deliveries (
    id TEXT COLLATE "C" PRIMARY KEY,
    controller_generation TEXT COLLATE "C" NOT NULL REFERENCES network_controllers(controller_generation),
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    fingerprint TEXT COLLATE "C" NOT NULL,
    audit_sequence BIGINT NOT NULL REFERENCES audit(sequence)
);

CREATE TABLE credential_controller_history (
    controller_generation TEXT COLLATE "C" PRIMARY KEY REFERENCES network_controllers(controller_generation),
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    payload TEXT COLLATE "C" NOT NULL
);

CREATE TABLE image_jobs (
    id TEXT COLLATE "C" PRIMARY KEY,
    installation_id TEXT COLLATE "C" NOT NULL,
    generation TEXT COLLATE "C" NOT NULL,
    request_sha256 TEXT COLLATE "C" NOT NULL,
    request_json TEXT COLLATE "C" NOT NULL,
    payload_json TEXT COLLATE "C" NOT NULL,
    revision BIGINT NOT NULL CHECK (revision >= 0),
    created_at TEXT COLLATE "C" NOT NULL,
    UNIQUE (installation_id, generation)
);

CREATE TABLE snapshots (
    id TEXT COLLATE "C" PRIMARY KEY,
    source_sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    state TEXT COLLATE "C" NOT NULL,
    payload TEXT COLLATE "C" NOT NULL,
    request TEXT COLLATE "C" NOT NULL,
    source_handle TEXT COLLATE "C" NOT NULL,
    create_operation TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK (dispatched IN (0,1)),
    source_fenced BIGINT NOT NULL DEFAULT 1 CHECK (source_fenced IN (0,1)),
    source_collected BIGINT NOT NULL DEFAULT 0 CHECK (source_collected IN (0,1)),
    runtime_reference TEXT COLLATE "C",
    capture_refusal TEXT COLLATE "C",
    collect_operation TEXT COLLATE "C"
);

CREATE TABLE snapshot_execution_candidates (
    snapshot_id TEXT COLLATE "C" NOT NULL REFERENCES snapshots(id),
    source_execution_id TEXT COLLATE "C" NOT NULL REFERENCES executions(id),
    payload TEXT COLLATE "C" NOT NULL,
    spec TEXT COLLATE "C" NOT NULL,
    cursor BIGINT NOT NULL CHECK (cursor >= 0),
    PRIMARY KEY (snapshot_id,source_execution_id)
);

CREATE TABLE snapshot_restorations (
    snapshot_id TEXT COLLATE "C" PRIMARY KEY REFERENCES snapshots(id),
    target_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES sandboxes(id),
    operation_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES operations(id),
    target_payload TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    active BIGINT NOT NULL DEFAULT 0 CHECK(active IN(0,1)),
    collected BIGINT NOT NULL DEFAULT 0 CHECK(collected IN(0,1)),
    runtime_handle TEXT COLLATE "C"
);

CREATE TABLE restored_execution_bindings (
    execution_id TEXT COLLATE "C" PRIMARY KEY REFERENCES executions(id),
    target_id TEXT COLLATE "C" NOT NULL REFERENCES snapshot_restorations(target_id),
    source_execution_id TEXT COLLATE "C" NOT NULL REFERENCES executions(id),
    agent_id TEXT COLLATE "C" NOT NULL,
    agent_sandbox_id TEXT COLLATE "C" NOT NULL,
    event_offset BIGINT NOT NULL CHECK(event_offset>=0),
    UNIQUE(target_id,agent_id)
);

CREATE TABLE rootfs_snapshot_restorations (
    target_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    snapshot_id TEXT COLLATE "C" NOT NULL REFERENCES snapshots(id),
    operation_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES operations(id),
    request_payload TEXT COLLATE "C" NOT NULL CHECK(json_valid(request_payload)),
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    materialized BIGINT NOT NULL DEFAULT 0 CHECK(materialized IN(0,1)),
    active BIGINT NOT NULL DEFAULT 0 CHECK(active IN(0,1)),
    collected BIGINT NOT NULL DEFAULT 0 CHECK(collected IN(0,1)),
    runtime_handle TEXT COLLATE "C",
    materialization TEXT COLLATE "C",
    CHECK(materialized=0 OR (materialization IS NOT NULL AND json_valid(materialization))),
    CHECK(active=0 OR (dispatched=1 AND materialized=1 AND collected=0)),
    CHECK(collected=0 OR active=0)
);

CREATE TABLE templates (
    id TEXT COLLATE "C" PRIMARY KEY,
    name TEXT COLLATE "C" NOT NULL,
    created_at TEXT COLLATE "C" NOT NULL,
    create_operation TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES operations(id),
    current_version TEXT COLLATE "C",
    retired BIGINT NOT NULL DEFAULT 0 CHECK(retired IN(0,1)),
    retire_operation TEXT COLLATE "C" UNIQUE REFERENCES operations(id),
    CHECK((retired=1)=(retire_operation IS NOT NULL))
);

CREATE TABLE template_versions (
    id TEXT COLLATE "C" PRIMARY KEY,
    template_id TEXT COLLATE "C" NOT NULL REFERENCES templates(id),
    snapshot_id TEXT COLLATE "C" NOT NULL REFERENCES snapshots(id),
    publication TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES operations(id),
    expected_current TEXT COLLATE "C" REFERENCES template_versions(id),
    definition TEXT COLLATE "C" NOT NULL CHECK(json_valid(definition)),
    pin_request TEXT COLLATE "C" NOT NULL CHECK(json_valid(pin_request)),
    pin_request_sha256 TEXT COLLATE "C" NOT NULL,
    phase TEXT COLLATE "C" NOT NULL CHECK(phase IN('pending','verifying','ready','unknown','retiring','closed')),
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    source_reserved BIGINT NOT NULL DEFAULT 1 CHECK(source_reserved IN(0,1)),
    created_at TEXT COLLATE "C" NOT NULL,
    retire_operation TEXT COLLATE "C" UNIQUE REFERENCES operations(id),
    error TEXT COLLATE "C" CHECK(error IS NULL OR json_valid(error)),
    close_receipt TEXT COLLATE "C" CHECK(close_receipt IS NULL OR json_valid(close_receipt)),
    CHECK((phase='closed')=(source_reserved=0)),
    CHECK(phase!='pending' OR dispatched=0),
    CHECK(phase NOT IN('verifying','ready','unknown') OR dispatched=1),
    CHECK(phase NOT IN('retiring','closed') OR retire_operation IS NOT NULL),
    CHECK((phase='closed')=(close_receipt IS NOT NULL))
);

CREATE TABLE template_allocations (
    target_id TEXT COLLATE "C" PRIMARY KEY REFERENCES rootfs_snapshot_restorations(target_id),
    version_id TEXT COLLATE "C" NOT NULL REFERENCES template_versions(id),
    version_sha256 TEXT COLLATE "C" NOT NULL,
    pin_request_sha256 TEXT COLLATE "C" NOT NULL,
    request_sha256 TEXT COLLATE "C" NOT NULL,
    created_at TEXT COLLATE "C" NOT NULL
);

CREATE TABLE sandbox_startups (
    target_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sandboxes(id),
    origin_target_id TEXT COLLATE "C" NOT NULL REFERENCES template_allocations(target_id),
    version_id TEXT COLLATE "C" NOT NULL REFERENCES template_versions(id),
    execution_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES executions(id),
    version_sha256 TEXT COLLATE "C" NOT NULL,
    command_sha256 TEXT COLLATE "C" NOT NULL,
    binding_sha256 TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    acknowledged BIGINT NOT NULL DEFAULT 0 CHECK(acknowledged IN(0,1) AND acknowledged<=dispatched),
    created_at TEXT COLLATE "C" NOT NULL
, source_execution_id TEXT COLLATE "C" REFERENCES executions(id), started_at TEXT COLLATE "C");

CREATE TABLE managed_volumes (
    id TEXT COLLATE "C" PRIMARY KEY,
    installation_id TEXT COLLATE "C" NOT NULL,
    generation TEXT COLLATE "C" NOT NULL UNIQUE,
    creation_id TEXT COLLATE "C" NOT NULL UNIQUE,
    profile TEXT COLLATE "C" NOT NULL,
    capacity_bytes BIGINT NOT NULL CHECK(capacity_bytes>=4194304 AND capacity_bytes<=17179869184 AND capacity_bytes%4096=0),
    request_sha256 TEXT COLLATE "C" NOT NULL,
    request TEXT COLLATE "C" NOT NULL,
    phase TEXT COLLATE "C" NOT NULL CHECK(phase IN('pending','provisioning','ready','unknown','deleting','collected')),
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    reference TEXT COLLATE "C",
    delete_requested BIGINT NOT NULL DEFAULT 0 CHECK(delete_requested IN(0,1)),
    delete_dispatched BIGINT NOT NULL DEFAULT 0 CHECK(delete_dispatched IN(0,1) AND delete_dispatched<=delete_requested AND delete_dispatched<=dispatched),
    reserved BIGINT NOT NULL DEFAULT 1 CHECK(reserved IN(0,1)),
    collection TEXT COLLATE "C",
    created_at TEXT COLLATE "C" NOT NULL,
    CHECK((phase='collected')=(reserved=0)),
    CHECK((delete_requested=1)=(phase IN('deleting','collected'))),
    CHECK(phase!='pending' OR dispatched=0),
    CHECK(phase NOT IN('provisioning','ready','unknown') OR dispatched=1),
    CHECK(phase!='ready' OR (dispatched=1 AND reference IS NOT NULL AND delete_requested=0)),
    CHECK(phase!='collected' OR (delete_requested=1 AND collection IS NOT NULL))
);

CREATE TABLE managed_volume_attachments (
    id TEXT COLLATE "C" PRIMARY KEY,
    volume_id TEXT COLLATE "C" NOT NULL REFERENCES managed_volumes(id),
    target_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    mount_name TEXT COLLATE "C" NOT NULL,
    read_only BIGINT NOT NULL CHECK(read_only IN(0,1)),
    request_sha256 TEXT COLLATE "C" NOT NULL,
    request TEXT COLLATE "C" NOT NULL,
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    attached BIGINT NOT NULL DEFAULT 0 CHECK(attached IN(0,1) AND attached<=dispatched),
    closing BIGINT NOT NULL DEFAULT 0 CHECK(closing IN(0,1)),
    closed BIGINT NOT NULL DEFAULT 0 CHECK(closed IN(0,1) AND closed<=closing),
    receipt TEXT COLLATE "C",
    collection TEXT COLLATE "C",
    created_at TEXT COLLATE "C" NOT NULL,
    CHECK(closed=0 OR collection IS NOT NULL),
    CHECK(attached=0 OR receipt IS NOT NULL)
);

CREATE TABLE volume_snapshot_dispatches (
    snapshot_id TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES snapshots(id),
    store_id TEXT COLLATE "C" NOT NULL CHECK(length(store_id)=36),
    request_sha256 TEXT COLLATE "C" NOT NULL CHECK(length(request_sha256)=64 AND request_sha256 !~ '[^0-9a-f]')
);

CREATE TABLE volume_snapshot_restorations (
    target_id TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES sandboxes(id),
    snapshot_id TEXT COLLATE "C" NOT NULL REFERENCES snapshots(id),
    operation_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES operations(id),
    binding TEXT COLLATE "C" NOT NULL,
    binding_sha256 TEXT COLLATE "C" NOT NULL CHECK(length(binding_sha256)=64 AND binding_sha256 !~ '[^0-9a-f]'),
    dispatched BIGINT NOT NULL DEFAULT 0 CHECK(dispatched IN(0,1)),
    phase TEXT COLLATE "C" NOT NULL DEFAULT 'pending'
      CHECK(phase IN('pending','importing','materialized','active','discarding','discarded')),
    CHECK((phase='pending' AND dispatched=0)
          OR (phase='discarded')
          OR (phase IN('importing','materialized','active','discarding') AND dispatched=1))
);

CREATE TABLE volume_snapshot_restore_slots (
    volume_id TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES managed_volumes(id),
    target_id TEXT COLLATE "C" NOT NULL REFERENCES volume_snapshot_restorations(target_id),
    attachment_id TEXT COLLATE "C" NOT NULL UNIQUE,
    ordinal BIGINT NOT NULL CHECK(ordinal BETWEEN 0 AND 7),
    mount_name TEXT COLLATE "C" NOT NULL,
    read_only BIGINT NOT NULL CHECK(read_only IN(0,1)),
    UNIQUE(target_id,ordinal),
    UNIQUE(target_id,mount_name)
);

CREATE TABLE sandbox_batches (
    id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
    created_at TEXT COLLATE "C" NOT NULL,
    expires_at TEXT COLLATE "C" NOT NULL,
    replicas BIGINT NOT NULL CHECK (replicas BETWEEN 1 AND 16),
    termination_requested_at TEXT COLLATE "C"
);

CREATE TABLE sandbox_batch_members (
    batch_id TEXT COLLATE "C" NOT NULL REFERENCES sandbox_batches(id),
    ordinal BIGINT NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
    sandbox_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES sandboxes(id),
    termination_operation TEXT COLLATE "C" UNIQUE REFERENCES operations(id),
    PRIMARY KEY (batch_id, ordinal)
);

CREATE TABLE sandbox_pools (
    id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
    profile TEXT COLLATE "C" NOT NULL,
    spec TEXT COLLATE "C" NOT NULL,
    created_at TEXT COLLATE "C" NOT NULL,
    retired_at TEXT COLLATE "C",
    next_refill_ms BIGINT NOT NULL DEFAULT 0,
    refill_error TEXT COLLATE "C"
);

CREATE TABLE sandbox_pool_slots (
    sandbox_id TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES sandboxes(id),
    pool_id TEXT COLLATE "C" NOT NULL REFERENCES sandbox_pools(id),
    expires_at_ms BIGINT NOT NULL,
    worker_id TEXT COLLATE "C",
    ready_at_ms BIGINT,
    claimed_at TEXT COLLATE "C",
    CHECK ((worker_id IS NULL) = (ready_at_ms IS NULL))
);

ALTER TABLE templates ADD FOREIGN KEY (current_version) REFERENCES template_versions(id);

-- Shared lookup and exclusion indexes.

CREATE INDEX executions_sandbox ON executions(sandbox_id, state);

CREATE UNIQUE INDEX events_one_completion ON events(execution_id) WHERE kind='completed';

CREATE INDEX artifacts_sandbox ON artifacts(sandbox_id,id);

CREATE INDEX artifacts_work ON artifacts(state,cleanup);

CREATE INDEX session_controls_work ON session_controls(execution_id,state,sequence);

CREATE INDEX code_contexts_work ON code_contexts(sandbox_id,cleanup,id);

CREATE INDEX code_runs_work ON code_runs(context_id,settled,id);

CREATE UNIQUE INDEX code_run_one_completion ON code_context_events(run_id) WHERE kind='run_completed';

CREATE UNIQUE INDEX code_context_one_closed ON code_context_events(context_id) WHERE kind='closed';

CREATE UNIQUE INDEX network_live_bridge ON network_allocations(bridge) WHERE phase<>'collected';

CREATE UNIQUE INDEX network_live_ifindex ON network_allocations(ifindex) WHERE phase<>'collected';

CREATE UNIQUE INDEX network_controller_live ON network_controllers(sandbox_id) WHERE phase<>'collected';

CREATE INDEX credentials_sandbox ON credential_bindings(sandbox_id,id);

CREATE INDEX snapshots_work ON snapshots(state,id);

CREATE UNIQUE INDEX snapshots_one_source_fence ON snapshots(source_sandbox_id) WHERE source_fenced=1;

CREATE INDEX rootfs_restorations_snapshot ON rootfs_snapshot_restorations(snapshot_id,target_id);

CREATE INDEX template_versions_template ON template_versions(template_id,id);

CREATE INDEX template_versions_source ON template_versions(snapshot_id,source_reserved);

CREATE INDEX template_versions_work ON template_versions(phase,id);

CREATE INDEX template_allocations_version ON template_allocations(version_id,target_id);

CREATE INDEX managed_volume_reservations ON managed_volumes(reserved,profile);

CREATE UNIQUE INDEX managed_volume_target_mount ON managed_volume_attachments(target_id,mount_name) WHERE closed=0;

CREATE UNIQUE INDEX managed_volume_target_backing ON managed_volume_attachments(volume_id,target_id) WHERE closed=0;

CREATE INDEX volume_snapshot_restore_source ON volume_snapshot_restorations(snapshot_id,phase);

CREATE INDEX sandbox_pools_active ON sandbox_pools(id) WHERE retired_at IS NULL;

CREATE INDEX sandbox_pool_slots_by_pool ON sandbox_pool_slots(pool_id,claimed_at);

CREATE INDEX sandbox_pool_idle_expiry ON sandbox_pool_slots(pool_id,expires_at_ms)
    WHERE claimed_at IS NULL;

-- Transactional state and audit guards.

CREATE FUNCTION on_audit_sandboxes_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.id,'action','sandbox','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_sandboxes_insert AFTER INSERT ON sandboxes
    FOR EACH ROW EXECUTE FUNCTION on_audit_sandboxes_insert();

CREATE FUNCTION on_audit_sandboxes_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state OR old.cleanup IS DISTINCT FROM new.cleanup OR old.desired IS DISTINCT FROM new.desired) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.id,'action','sandbox','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_sandboxes_update AFTER UPDATE ON sandboxes
    FOR EACH ROW EXECUTE FUNCTION on_audit_sandboxes_update();

CREATE FUNCTION on_audit_operations_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',COALESCE((SELECT id FROM sandboxes WHERE id=new.resource_id),(SELECT sandbox_id FROM artifacts WHERE id=new.resource_id)),'action','operation','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_operations_insert AFTER INSERT ON operations
    FOR EACH ROW EXECUTE FUNCTION on_audit_operations_insert();

CREATE FUNCTION on_audit_operations_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',COALESCE((SELECT id FROM sandboxes WHERE id=new.resource_id),(SELECT sandbox_id FROM artifacts WHERE id=new.resource_id)),'action','operation','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_operations_update AFTER UPDATE ON operations
    FOR EACH ROW EXECUTE FUNCTION on_audit_operations_update();

CREATE FUNCTION on_audit_executions_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','execution','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cancel_requested',new.cancel_requested)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_executions_insert AFTER INSERT ON executions
    FOR EACH ROW EXECUTE FUNCTION on_audit_executions_insert();

CREATE FUNCTION on_audit_executions_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state OR old.cancel_requested IS DISTINCT FROM new.cancel_requested) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','execution','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cancel_requested',new.cancel_requested)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_executions_update AFTER UPDATE ON executions
    FOR EACH ROW EXECUTE FUNCTION on_audit_executions_update();

CREATE FUNCTION on_audit_code_contexts_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','context','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired,'dispatched',new.dispatched)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_code_contexts_insert AFTER INSERT ON code_contexts
    FOR EACH ROW EXECUTE FUNCTION on_audit_code_contexts_insert();

CREATE FUNCTION on_audit_code_contexts_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state OR old.cleanup IS DISTINCT FROM new.cleanup OR old.desired IS DISTINCT FROM new.desired OR old.dispatched IS DISTINCT FROM new.dispatched) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','context','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired,'dispatched',new.dispatched)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_code_contexts_update AFTER UPDATE ON code_contexts
    FOR EACH ROW EXECUTE FUNCTION on_audit_code_contexts_update();

CREATE FUNCTION on_audit_code_runs_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',(SELECT sandbox_id FROM code_contexts WHERE id=new.context_id),'action','code_run','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'dispatched',new.dispatched,'cancel_requested',new.cancel_requested,'settled',new.settled)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_code_runs_insert AFTER INSERT ON code_runs
    FOR EACH ROW EXECUTE FUNCTION on_audit_code_runs_insert();

CREATE FUNCTION on_audit_code_runs_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state OR old.dispatched IS DISTINCT FROM new.dispatched OR old.cancel_requested IS DISTINCT FROM new.cancel_requested OR old.settled IS DISTINCT FROM new.settled) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',(SELECT sandbox_id FROM code_contexts WHERE id=new.context_id),'action','code_run','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'dispatched',new.dispatched,'cancel_requested',new.cancel_requested,'settled',new.settled)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_code_runs_update AFTER UPDATE ON code_runs
    FOR EACH ROW EXECUTE FUNCTION on_audit_code_runs_update();

CREATE FUNCTION on_audit_artifacts_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','artifact','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_artifacts_insert AFTER INSERT ON artifacts
    FOR EACH ROW EXECUTE FUNCTION on_audit_artifacts_insert();

CREATE FUNCTION on_audit_artifacts_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.state IS DISTINCT FROM new.state OR old.cleanup IS DISTINCT FROM new.cleanup OR old.desired IS DISTINCT FROM new.desired) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.id,'sandbox_id',new.sandbox_id,'action','artifact','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('state',new.state,'cleanup',new.cleanup,'desired',new.desired)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_artifacts_update AFTER UPDATE ON artifacts
    FOR EACH ROW EXECUTE FUNCTION on_audit_artifacts_update();

CREATE FUNCTION on_audit_network_policies_insert() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.sandbox_id,'sandbox_id',new.sandbox_id,'action','network','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('revision',new.revision,'desired_revision',new.desired_revision)::text);
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_network_policies_insert AFTER INSERT ON network_policies
    FOR EACH ROW EXECUTE FUNCTION on_audit_network_policies_insert();

CREATE FUNCTION on_audit_network_policies_update() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (old.desired_revision IS DISTINCT FROM new.desired_revision OR json_extract(old.payload,'$.phase') IS DISTINCT FROM json_extract(new.payload,'$.phase')) THEN
        INSERT INTO audit(event,observation) VALUES(pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,'target_id',new.sandbox_id,'sandbox_id',new.sandbox_id,'action','network','phase','observed','http_status',NULL)::text,pg_catalog.json_build_object('revision',new.revision,'desired_revision',new.desired_revision)::text);
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER audit_network_policies_update AFTER UPDATE ON network_policies
    FOR EACH ROW EXECUTE FUNCTION on_audit_network_policies_update();

CREATE FUNCTION on_credential_runtime_collected() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (new.cleanup='complete' AND old.cleanup<>'complete') THEN
        UPDATE credential_bindings SET sealed=NULL,fingerprint='',
                payload=pg_catalog.jsonb_set(pg_catalog.jsonb_set(payload::jsonb,'{state}','"revoked"'),'{applied_revision}',pg_catalog.to_jsonb(revision))::text
                WHERE sandbox_id=new.id;
            INSERT INTO audit(event,observation)
                SELECT pg_catalog.json_build_object('actor','system','key_id',NULL,'request_id',NULL,
                    'target_id',id,'sandbox_id',new.id,'action','credential','phase','observed','http_status',NULL)::text,
                    pg_catalog.json_build_object('state','revoked','revision',revision,'collection','sandbox_runtime')::text
                FROM credential_bindings WHERE sandbox_id=new.id;
            DELETE FROM credential_cas WHERE sandbox_id=new.id;
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER a_credential_runtime_collected AFTER UPDATE OF cleanup ON sandboxes
    FOR EACH ROW EXECUTE FUNCTION on_credential_runtime_collected();

CREATE FUNCTION on_credential_policy_fenced() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (json_extract(new.payload,'$.phase')<>'active') THEN
        UPDATE credential_bindings SET payload=pg_catalog.jsonb_set(pg_catalog.jsonb_set(payload::jsonb,'{state}','"pending"'),'{applied_revision}','null')::text
                WHERE sandbox_id=new.sandbox_id AND json_extract(payload,'$.state')='active';
            DELETE FROM credential_epochs WHERE sandbox_id=new.sandbox_id;
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER credential_policy_fenced AFTER UPDATE ON network_policies
    FOR EACH ROW EXECUTE FUNCTION on_credential_policy_fenced();

CREATE FUNCTION on_credential_controller_collecting() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (new.phase IN ('collecting','collected')) THEN
        UPDATE credential_bindings SET payload=pg_catalog.jsonb_set(pg_catalog.jsonb_set(payload::jsonb,'{state}','"pending"'),'{applied_revision}','null')::text
                WHERE sandbox_id=new.sandbox_id AND json_extract(payload,'$.state')='active';
            DELETE FROM credential_epochs WHERE sandbox_id=new.sandbox_id;
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER credential_controller_collecting AFTER UPDATE OF phase ON network_controllers
    FOR EACH ROW EXECUTE FUNCTION on_credential_controller_collecting();

CREATE FUNCTION on_rootfs_restorations_require_kind() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF ((SELECT json_extract(payload,'$.kind') FROM snapshots WHERE id=NEW.snapshot_id) IS DISTINCT FROM 'rootfs') THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'rootfs restoration requires rootfs snapshot kind';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER rootfs_restorations_require_kind BEFORE INSERT ON rootfs_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_rootfs_restorations_require_kind();

CREATE FUNCTION on_rootfs_restorations_separate_target() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM snapshot_restorations WHERE target_id=NEW.target_id)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'target already belongs to memory restoration';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER rootfs_restorations_separate_target BEFORE INSERT ON rootfs_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_rootfs_restorations_separate_target();

CREATE FUNCTION on_memory_restorations_separate_target() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM rootfs_snapshot_restorations WHERE target_id=NEW.target_id)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'target already belongs to rootfs restoration';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER memory_restorations_separate_target BEFORE INSERT ON snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_memory_restorations_separate_target();

CREATE FUNCTION on_template_version_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template version intent is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_version_immutable BEFORE UPDATE OF
    id,template_id,snapshot_id,publication,expected_current,definition,pin_request,pin_request_sha256,created_at ON template_versions
    FOR EACH ROW EXECUTE FUNCTION on_template_version_immutable();

CREATE FUNCTION on_template_version_ready_source() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT EXISTS(SELECT 1 FROM snapshots WHERE id=NEW.snapshot_id AND state='ready'
    AND json_extract(payload,'$.kind')='rootfs')) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template version requires Ready rootfs source';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_version_ready_source BEFORE INSERT ON template_versions
    FOR EACH ROW EXECUTE FUNCTION on_template_version_ready_source();

CREATE FUNCTION on_template_version_closed_permanently() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (OLD.phase='closed' AND NEW.phase!='closed') THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'closed template version cannot reopen';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_version_closed_permanently BEFORE UPDATE OF phase ON template_versions
    FOR EACH ROW EXECUTE FUNCTION on_template_version_closed_permanently();

CREATE FUNCTION on_template_catalog_retired_permanently() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (OLD.retired=1 AND NEW.retired=0) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'retired template cannot reopen';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_catalog_retired_permanently BEFORE UPDATE OF retired ON templates
    FOR EACH ROW EXECUTE FUNCTION on_template_catalog_retired_permanently();

CREATE FUNCTION on_template_current_ready_version() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.current_version IS NOT NULL AND NOT EXISTS(
    SELECT 1 FROM template_versions WHERE id=NEW.current_version AND template_id=NEW.id
    AND phase='ready' AND dispatched=1 AND source_reserved=1)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template current version requires its own Ready publication';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_current_ready_version BEFORE UPDATE OF current_version ON templates
    FOR EACH ROW EXECUTE FUNCTION on_template_current_ready_version();

CREATE FUNCTION on_template_source_collection_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.state IN('collecting','collected') AND EXISTS(
    SELECT 1 FROM template_versions WHERE snapshot_id=NEW.id AND source_reserved=1)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'snapshot has pending template content references';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_source_collection_fence BEFORE UPDATE OF state ON snapshots
    FOR EACH ROW EXECUTE FUNCTION on_template_source_collection_fence();

CREATE FUNCTION on_template_allocation_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template allocation intent is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_allocation_immutable BEFORE UPDATE ON template_allocations
    FOR EACH ROW EXECUTE FUNCTION on_template_allocation_immutable();

CREATE FUNCTION on_template_allocation_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template allocation identity must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER template_allocation_retained BEFORE DELETE ON template_allocations
    FOR EACH ROW EXECUTE FUNCTION on_template_allocation_retained();

CREATE FUNCTION on_template_target_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM template_allocations WHERE target_id=OLD.target_id)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template target original request is immutable';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_target_immutable BEFORE UPDATE OF target_id,snapshot_id,operation_id,request_payload ON rootfs_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_template_target_immutable();

CREATE FUNCTION on_template_target_release_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (((OLD.materialized=1 AND NEW.materialized=0) OR (OLD.collected=1 AND NEW.collected=0))
AND EXISTS(SELECT 1 FROM template_allocations WHERE target_id=OLD.target_id)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template target copy or closure acknowledgement cannot regress';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_target_release_permanent BEFORE UPDATE OF materialized,collected ON rootfs_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_template_target_release_permanent();

CREATE FUNCTION on_template_allocation_ready_version() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT EXISTS(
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
    AND json_extract(r.request_payload,'$.reference')=json_extract(v.pin_request,'$.reference'))) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template allocation requires its own Ready frozen version';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_allocation_ready_version BEFORE INSERT ON template_allocations
    FOR EACH ROW EXECUTE FUNCTION on_template_allocation_ready_version();

CREATE FUNCTION on_template_allocation_retirement_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF ((NEW.source_reserved=0 OR NEW.phase='closed') AND EXISTS(
    SELECT 1 FROM template_allocations a
    JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id
    WHERE a.version_id=NEW.id AND r.materialized=0 AND r.collected=0)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'template version has pending independent target copies';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER template_allocation_retirement_fence BEFORE UPDATE OF source_reserved,phase ON template_versions
    FOR EACH ROW EXECUTE FUNCTION on_template_allocation_retirement_fence();

CREATE FUNCTION on_sandbox_startup_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup execution binding must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER sandbox_startup_retained BEFORE DELETE ON sandbox_startups
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_retained();

CREATE FUNCTION on_sandbox_startup_ack_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.dispatched<OLD.dispatched OR NEW.acknowledged<OLD.acknowledged) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup dispatch and acknowledgement cannot regress';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_ack_permanent BEFORE UPDATE OF dispatched,acknowledged ON sandbox_startups
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_ack_permanent();

CREATE FUNCTION on_sandbox_startup_execution_identity() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM sandbox_startups WHERE execution_id=OLD.id)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup original execution identity and command are immutable';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_execution_identity BEFORE UPDATE OF id,sandbox_id,spec ON executions
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_execution_identity();

CREATE FUNCTION on_sandbox_startup_started_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (OLD.started_at IS NOT NULL AND NEW.started_at IS DISTINCT FROM OLD.started_at) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup original start observation cannot change';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_started_permanent BEFORE UPDATE OF started_at ON sandbox_startups
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_started_permanent();

CREATE FUNCTION on_sandbox_startup_execution_started() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM sandbox_startups s WHERE s.execution_id=OLD.id AND s.started_at IS NOT NULL
    AND (json_extract(NEW.payload,'$.started_at') IS DISTINCT FROM s.started_at
        OR json_extract(NEW.payload,'$.id') IS DISTINCT FROM s.execution_id
        OR json_extract(NEW.payload,'$.sandbox_id') IS DISTINCT FROM s.target_id))) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup payload must retain its original execution and start identity';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_execution_started BEFORE UPDATE OF payload ON executions
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_execution_started();

CREATE FUNCTION on_sandbox_startup_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup execution intent is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_immutable BEFORE UPDATE OF target_id,origin_target_id,version_id,execution_id,version_sha256,command_sha256,binding_sha256,created_at,source_execution_id ON sandbox_startups
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_immutable();

CREATE FUNCTION on_sandbox_startup_original_admission() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT (
    (NEW.source_execution_id IS NULL AND EXISTS(
        SELECT 1 FROM template_allocations a
        JOIN template_versions v ON v.id=a.version_id
        JOIN rootfs_snapshot_restorations r ON r.target_id=a.target_id
        JOIN executions e ON e.id=NEW.execution_id AND e.sandbox_id=a.target_id
        WHERE a.target_id=NEW.target_id AND NEW.origin_target_id=NEW.target_id
        AND a.version_id=NEW.version_id AND a.version_sha256=NEW.version_sha256
        AND json_type(v.definition,'$.definition.startup')='object'
        AND e.spec=json_extract(v.definition,'$.definition.startup')
        AND e.state='pending' AND r.dispatched=0 AND r.materialized=0 AND r.active=0 AND r.collected=0
        AND NEW.started_at IS NULL
        AND NEW.dispatched=0 AND NEW.acknowledged=0))
    OR (NEW.source_execution_id IS NOT NULL AND EXISTS(
        SELECT 1 FROM snapshot_restorations r
        JOIN restored_execution_bindings b ON b.target_id=r.target_id AND b.execution_id=NEW.execution_id
        JOIN sandbox_startups s ON s.execution_id=b.source_execution_id
        JOIN executions previous ON previous.id=s.execution_id AND previous.sandbox_id=s.target_id
        JOIN executions e ON e.id=b.execution_id AND e.sandbox_id=r.target_id
        JOIN snapshot_execution_candidates c ON c.snapshot_id=r.snapshot_id AND c.source_execution_id=previous.id
        JOIN snapshots snap ON snap.id=r.snapshot_id AND snap.source_sandbox_id=s.target_id
        LEFT JOIN restored_execution_bindings prior_binding ON prior_binding.execution_id=previous.id
        WHERE r.target_id=NEW.target_id AND b.source_execution_id=NEW.source_execution_id
        AND s.origin_target_id=NEW.origin_target_id AND s.version_id=NEW.version_id
        AND s.version_sha256=NEW.version_sha256 AND s.command_sha256=NEW.command_sha256
        AND s.dispatched=1 AND s.acknowledged=1 AND e.spec=c.spec AND e.spec=previous.spec
        AND b.agent_id=COALESCE(prior_binding.agent_id,previous.id)
        AND b.agent_sandbox_id=COALESCE(prior_binding.agent_sandbox_id,previous.sandbox_id)
        AND b.event_offset=c.cursor+COALESCE(prior_binding.event_offset,0)
        AND NEW.started_at=json_extract(c.payload,'$.started_at') AND NEW.started_at=s.started_at
        AND e.state='unknown' AND r.dispatched=0 AND r.active=0 AND r.collected=0
        AND NEW.dispatched=1 AND NEW.acknowledged=0)))) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'startup requires its original fresh or captured execution binding';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_startup_original_admission BEFORE INSERT ON sandbox_startups
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_startup_original_admission();

CREATE FUNCTION on_managed_volume_writer_exclusive() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (EXISTS(SELECT 1 FROM managed_volume_attachments WHERE volume_id=NEW.volume_id AND closed=0 AND (read_only=0 OR NEW.read_only=0))) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume writer requires exclusive original attachment';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_writer_exclusive BEFORE INSERT ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_writer_exclusive();

CREATE FUNCTION on_managed_volume_attachment_admission() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    -- Serialize attachment admission on the same backing before the
    -- exclusivity trigger reads the active attachments.
    PERFORM id FROM managed_volumes WHERE id=NEW.volume_id AND phase='ready'
        AND reserved=1 AND delete_requested=0 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume is not accepting attachments';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_attachment_admission BEFORE INSERT ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_attachment_admission();

CREATE FUNCTION on_managed_volume_identity() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'original volume intent is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_identity BEFORE UPDATE OF id,installation_id,generation,creation_id,profile,capacity_bytes,request_sha256,request,created_at ON managed_volumes
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_identity();

CREATE FUNCTION on_managed_volume_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.dispatched<OLD.dispatched OR NEW.delete_requested<OLD.delete_requested OR NEW.delete_dispatched<OLD.delete_dispatched OR NEW.reserved>OLD.reserved
    OR (OLD.reference IS NOT NULL AND NEW.reference IS DISTINCT FROM OLD.reference)
    OR (OLD.collection IS NOT NULL AND NEW.collection IS DISTINCT FROM OLD.collection)
    OR (OLD.delete_requested=1 AND NEW.phase NOT IN('deleting','collected'))
    OR (OLD.phase='collected' AND NEW.phase!='collected')) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume authority cannot be replayed';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_permanent BEFORE UPDATE ON managed_volumes
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_permanent();

CREATE FUNCTION on_managed_volume_collection_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.reserved=0 AND EXISTS(SELECT 1 FROM managed_volume_attachments WHERE volume_id=OLD.id AND closed=0)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'original volume attachments still require collection';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_collection_fence BEFORE UPDATE OF reserved ON managed_volumes
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_collection_fence();

CREATE FUNCTION on_managed_volume_attachment_identity() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'original volume attachment is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_attachment_identity BEFORE UPDATE OF id,volume_id,target_id,mount_name,read_only,request_sha256,request,created_at ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_attachment_identity();

CREATE FUNCTION on_managed_volume_attachment_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.dispatched<OLD.dispatched OR NEW.attached<OLD.attached OR NEW.closing<OLD.closing OR NEW.closed<OLD.closed
    OR (OLD.receipt IS NOT NULL AND NEW.receipt IS DISTINCT FROM OLD.receipt)
    OR (OLD.collection IS NOT NULL AND NEW.collection IS DISTINCT FROM OLD.collection)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume attachment authority cannot be replayed';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER managed_volume_attachment_permanent BEFORE UPDATE ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_attachment_permanent();

CREATE FUNCTION on_managed_volume_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume history must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER managed_volume_retained BEFORE DELETE ON managed_volumes
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_retained();

CREATE FUNCTION on_managed_volume_attachment_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume attachment history must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER managed_volume_attachment_retained BEFORE DELETE ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_managed_volume_attachment_retained();

CREATE FUNCTION on_volume_snapshot_dispatch_admission() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT EXISTS(
    SELECT 1 FROM snapshots
    WHERE id=NEW.snapshot_id AND json_extract(request,'$.kind')='volumes'
      AND state='pending' AND dispatched=0 AND source_fenced=1
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume snapshot dispatch requires the original pending intent';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_dispatch_admission BEFORE INSERT ON volume_snapshot_dispatches
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_dispatch_admission();

CREATE FUNCTION on_volume_snapshot_dispatch_required() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (json_extract(OLD.request,'$.kind')='volumes' AND (
    NEW.dispatched<OLD.dispatched OR (OLD.dispatched=0 AND NEW.dispatched=1
    AND NOT EXISTS(SELECT 1 FROM volume_snapshot_dispatches WHERE snapshot_id=OLD.id))
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume snapshot dispatch requires an original store binding';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_dispatch_required BEFORE UPDATE OF dispatched ON snapshots
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_dispatch_required();

CREATE FUNCTION on_volume_snapshot_dispatch_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'original volume snapshot dispatch is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_dispatch_immutable BEFORE UPDATE ON volume_snapshot_dispatches
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_dispatch_immutable();

CREATE FUNCTION on_volume_snapshot_dispatch_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'original volume snapshot dispatch must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER volume_snapshot_dispatch_retained BEFORE DELETE ON volume_snapshot_dispatches
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_dispatch_retained();

CREATE FUNCTION on_volume_snapshot_restore_admission() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT EXISTS(
    SELECT 1 FROM snapshots
    WHERE id=NEW.snapshot_id AND json_extract(request,'$.kind')='volumes' AND state='ready'
      AND source_sandbox_id<>NEW.target_id AND source_fenced=0 AND runtime_reference IS NOT NULL
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore requires the original ready snapshot';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_admission BEFORE INSERT ON volume_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_admission();

CREATE FUNCTION on_volume_snapshot_restore_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore authority is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_immutable BEFORE UPDATE OF target_id,snapshot_id,operation_id,binding,binding_sha256 ON volume_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_immutable();

CREATE FUNCTION on_volume_snapshot_restore_monotonic() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.dispatched<OLD.dispatched OR NOT (
    OLD.phase=NEW.phase OR OLD.phase='pending' AND NEW.phase IN('importing','discarded')
    OR OLD.phase='importing' AND NEW.phase IN('materialized','discarding')
    OR OLD.phase='materialized' AND NEW.phase IN('active','discarding')
    OR OLD.phase='discarding' AND NEW.phase='discarded'
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore cannot replay a spent transition';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_monotonic BEFORE UPDATE ON volume_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_monotonic();

CREATE FUNCTION on_volume_snapshot_restore_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore history must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_retained BEFORE DELETE ON volume_snapshot_restorations
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_retained();

CREATE FUNCTION on_volume_snapshot_restore_slot_admission() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NOT EXISTS(
    SELECT 1 FROM volume_snapshot_restorations r JOIN managed_volumes v ON v.id=NEW.volume_id
    WHERE r.target_id=NEW.target_id AND r.phase='pending' AND v.phase='pending' AND v.dispatched=0
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore slot requires fresh owned backing';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_slot_admission BEFORE INSERT ON volume_snapshot_restore_slots
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_slot_admission();

CREATE FUNCTION on_volume_snapshot_restore_slot_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore slot is immutable';
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_slot_immutable BEFORE UPDATE ON volume_snapshot_restore_slots
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_slot_immutable();

CREATE FUNCTION on_volume_snapshot_restore_slot_retained() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore slot history must remain replayable';
    RETURN OLD;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_slot_retained BEFORE DELETE ON volume_snapshot_restore_slots
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_slot_retained();

CREATE FUNCTION on_volume_snapshot_restore_lease_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF ((
    EXISTS(SELECT 1 FROM volume_snapshot_restorations WHERE target_id=NEW.target_id)
    AND NOT EXISTS(
        SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id)
        WHERE s.target_id=NEW.target_id AND s.volume_id=NEW.volume_id
          AND s.attachment_id=NEW.id AND s.mount_name=NEW.mount_name AND s.read_only=NEW.read_only
          AND r.phase='materialized'
    )
) OR EXISTS(
    SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id)
    WHERE s.volume_id=NEW.volume_id AND s.target_id<>NEW.target_id AND r.phase<>'active'
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume restore lease differs from the reserved group';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_lease_fence BEFORE INSERT ON managed_volume_attachments
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_lease_fence();

CREATE FUNCTION on_volume_snapshot_restore_source_fence() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (NEW.state IN('collecting','collected') AND EXISTS(
    SELECT 1 FROM volume_snapshot_restorations
    WHERE snapshot_id=OLD.id AND phase NOT IN('active','discarded')
)) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'volume snapshot is retained by its original restore';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER volume_snapshot_restore_source_fence BEFORE UPDATE OF state ON snapshots
    FOR EACH ROW EXECUTE FUNCTION on_volume_snapshot_restore_source_fence();

CREATE FUNCTION on_sandbox_pool_claim_permanent() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog, goldenhoop_control, pg_temp
AS $body$
BEGIN
    IF (OLD.claimed_at IS NOT NULL AND NEW.claimed_at IS DISTINCT FROM OLD.claimed_at) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'pool slot already has its only claim';
    END IF;
    RETURN NEW;
END;
$body$;
CREATE TRIGGER sandbox_pool_claim_permanent BEFORE UPDATE OF claimed_at ON sandbox_pool_slots
    FOR EACH ROW EXECUTE FUNCTION on_sandbox_pool_claim_permanent();

INSERT INTO meta(key, value) SELECT 'installation_id', installation_id::text FROM metadata WHERE singleton;

INSERT INTO meta(key, value) VALUES ('schema_version','31');
