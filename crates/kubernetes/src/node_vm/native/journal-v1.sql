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
