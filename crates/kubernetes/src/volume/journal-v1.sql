CREATE TABLE IF NOT EXISTS goldenhoop_kube_volumes_v1 (
    namespace_uid uuid NOT NULL,
    volume_id uuid NOT NULL,
    plan jsonb NOT NULL CHECK (jsonb_typeof(plan) = 'object'),
    phase text NOT NULL CHECK (
        phase IN ('prepared','dispatching','binding','ready','deleting','collected','withdrawn')
    ),
    stop_requested boolean NOT NULL DEFAULT false,
    claim_uid uuid,
    backing jsonb CHECK (jsonb_typeof(backing) = 'object'),
    PRIMARY KEY (namespace_uid, volume_id),
    CHECK ((claim_uid IS NOT NULL) = (phase IN ('binding','ready','deleting','collected'))),
    CHECK ((backing IS NOT NULL) = (phase IN ('ready','deleting','collected'))),
    CHECK (phase IN ('dispatching','binding') OR
           stop_requested = (phase IN ('deleting','collected','withdrawn')))
);
