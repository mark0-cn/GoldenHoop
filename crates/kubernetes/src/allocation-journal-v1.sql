CREATE TABLE IF NOT EXISTS goldenhoop_kube_allocations_v1 (
    installation_id uuid NOT NULL,
    namespace_uid text NOT NULL CHECK (namespace_uid <> ''),
    sandbox_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation BETWEEN 1 AND 9007199254740991),
    intent jsonb NOT NULL CHECK (jsonb_typeof(intent) = 'object'),
    phase text NOT NULL DEFAULT 'prepared'
        CHECK (phase IN ('prepared', 'dispatching', 'bound', 'collecting', 'api_collected', 'acknowledged', 'withdrawn')),
    stop_requested boolean NOT NULL DEFAULT false,
    receipt jsonb CHECK (jsonb_typeof(receipt) = 'object'),
    collection jsonb CHECK (jsonb_typeof(collection) = 'object'),
    PRIMARY KEY (installation_id, namespace_uid, sandbox_id, generation),
    CHECK ((receipt IS NOT NULL) = (phase IN ('bound', 'collecting', 'api_collected', 'acknowledged'))),
    CHECK ((collection IS NOT NULL) = (phase IN ('api_collected', 'acknowledged'))),
    CHECK (phase = 'dispatching' OR
       stop_requested = (phase IN ('collecting', 'api_collected', 'acknowledged', 'withdrawn')))
);

-- Keep a submitted name fenced even after API acknowledgement. The journal
-- does not yet have authoritative node process collection to permit reuse.
CREATE UNIQUE INDEX IF NOT EXISTS goldenhoop_kube_allocations_v1_name_fence
    ON goldenhoop_kube_allocations_v1 (namespace_uid, sandbox_id)
    WHERE phase <> 'withdrawn';

-- Preparation and closure both lock this key before inserting or cancelling
-- the intent. Closure survives a stop before the first prepare commit.
CREATE TABLE IF NOT EXISTS goldenhoop_kube_allocation_gates_v1 (
    installation_id uuid NOT NULL,
    namespace_uid text NOT NULL CHECK (namespace_uid <> ''),
    sandbox_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation BETWEEN 1 AND 9007199254740991),
    closed boolean NOT NULL DEFAULT false,
    PRIMARY KEY (installation_id, namespace_uid, sandbox_id, generation)
);
