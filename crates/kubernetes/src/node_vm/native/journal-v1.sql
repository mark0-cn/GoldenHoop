CREATE TABLE IF NOT EXISTS goldenhoop_kube_firecracker_boots_v1 (
    installation_id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    submission_id uuid NOT NULL,
    boot jsonb NOT NULL CHECK (jsonb_typeof(boot) = 'object'),
    phase text NOT NULL DEFAULT 'placed'
        CHECK (phase IN ('placed', 'starting', 'ready', 'collecting', 'closed')),
    manager_scope text CHECK (manager_scope ~ '^[0-9a-f]{64}$'),
    handle jsonb CHECK (jsonb_typeof(handle) = 'object'),
    collection jsonb CHECK (jsonb_typeof(collection) = 'object'),
    PRIMARY KEY (installation_id, sandbox_id),
    UNIQUE (installation_id, submission_id),
    CHECK (phase <> 'placed' OR (manager_scope IS NULL AND handle IS NULL)),
    CHECK (phase NOT IN ('starting', 'ready', 'closed') OR manager_scope IS NOT NULL),
    CHECK (handle IS NULL OR phase IN ('ready', 'collecting', 'closed')),
    CHECK (phase <> 'ready' OR handle IS NOT NULL),
    CHECK ((phase = 'closed') = (collection IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS goldenhoop_kube_firecracker_requests_v1 (
    installation_id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    submission_id uuid NOT NULL,
    scope_sha256 text NOT NULL CHECK (scope_sha256 ~ '^[0-9a-f]{64}$'),
    request jsonb NOT NULL CHECK (jsonb_typeof(request) = 'object'),
    phase text NOT NULL DEFAULT 'prepared'
        CHECK (phase IN ('prepared', 'submitting', 'recorded', 'withdrawn', 'released')),
    stop_requested boolean NOT NULL DEFAULT false,
    pod_uid uuid,
    PRIMARY KEY (installation_id, sandbox_id),
    UNIQUE (installation_id, submission_id),
    CHECK ((pod_uid IS NOT NULL) = (phase IN ('recorded', 'released'))),
    CHECK (phase <> 'prepared' OR NOT stop_requested),
    CHECK (phase NOT IN ('withdrawn', 'released') OR stop_requested)
);

-- Serializes a first prepare with closure when no original request exists.
CREATE TABLE IF NOT EXISTS goldenhoop_kube_firecracker_request_gates_v1 (
    installation_id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    closed boolean NOT NULL DEFAULT false,
    PRIMARY KEY (installation_id, sandbox_id)
);

CREATE INDEX IF NOT EXISTS goldenhoop_kube_firecracker_requests_active_v1
    ON goldenhoop_kube_firecracker_requests_v1 (installation_id, sandbox_id)
    WHERE phase IN ('prepared', 'submitting', 'recorded');
