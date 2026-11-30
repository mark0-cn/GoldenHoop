-- Install after both the allocation and volume journals with the old
-- writers stopped. One original CSI backing may have one live holder.
CREATE TABLE IF NOT EXISTS goldenhoop_kube_volume_leases_v1 (
    namespace_uid uuid NOT NULL,
    volume_id uuid NOT NULL,
    attachment_id uuid NOT NULL,
    installation_id uuid NOT NULL,
    sandbox_id uuid NOT NULL,
    generation bigint NOT NULL,
    released boolean NOT NULL DEFAULT false,
    PRIMARY KEY (namespace_uid, attachment_id),
    FOREIGN KEY (namespace_uid, volume_id)
        REFERENCES goldenhoop_kube_volumes_v1 (namespace_uid, volume_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS goldenhoop_kube_volume_one_holder
    ON goldenhoop_kube_volume_leases_v1 (namespace_uid, volume_id) WHERE NOT released;
CREATE INDEX IF NOT EXISTS goldenhoop_kube_volume_leases_target
    ON goldenhoop_kube_volume_leases_v1 (installation_id, namespace_uid, sandbox_id, generation);

CREATE OR REPLACE FUNCTION goldenhoop_kube_reserve_volume_leases_v1() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    mount jsonb;
    original goldenhoop_kube_volumes_v1%ROWTYPE;
BEGIN
    IF NOT (NEW.intent->'spec' ? 'volumeMounts') THEN
        RETURN NEW;
    END IF;
    FOR mount IN SELECT value FROM jsonb_array_elements(NEW.intent#>'{spec,volumeMounts}')
                 ORDER BY (value#>>'{volume,volumeId}')::uuid
    LOOP
        SELECT * INTO original FROM goldenhoop_kube_volumes_v1 v
          WHERE v.namespace_uid=NEW.namespace_uid::uuid
            AND v.volume_id=(mount#>>'{volume,volumeId}')::uuid
          FOR UPDATE;
        IF NOT FOUND OR original.phase <> 'ready' OR original.stop_requested
           OR original.plan->'original' IS DISTINCT FROM mount->'volume'
           OR original.plan#>>'{scope,installationId}' IS DISTINCT FROM NEW.installation_id::text
           OR original.backing->>'claimUid' IS DISTINCT FROM mount->>'claimUid'
           OR original.backing->>'persistentVolume' IS DISTINCT FROM mount->>'persistentVolume'
           OR original.backing->>'persistentVolumeUid' IS DISTINCT FROM mount->>'persistentVolumeUid'
        THEN
            RAISE EXCEPTION 'the original CSI backing is not available'
             USING ERRCODE='23514', CONSTRAINT='goldenhoop_kube_volume_not_ready';
        END IF;
        INSERT INTO goldenhoop_kube_volume_leases_v1(
           namespace_uid,volume_id,attachment_id,installation_id,sandbox_id,generation
        ) VALUES (
            NEW.namespace_uid::uuid, original.volume_id, (mount->>'attachmentId')::uuid,
            NEW.installation_id,NEW.sandbox_id,NEW.generation
        );
    END LOOP;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS goldenhoop_kube_reserve_volume_leases ON goldenhoop_kube_allocations_v1;
CREATE TRIGGER goldenhoop_kube_reserve_volume_leases
 AFTER INSERT ON goldenhoop_kube_allocations_v1
 FOR EACH ROW EXECUTE FUNCTION goldenhoop_kube_reserve_volume_leases_v1();

CREATE OR REPLACE FUNCTION goldenhoop_kube_release_volume_leases_v1() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NOT (NEW.intent->'spec' ? 'volumeMounts')
       OR NEW.phase = OLD.phase OR NEW.phase NOT IN ('withdrawn','acknowledged') THEN
        RETURN NEW;
    END IF;
    IF (NEW.phase='withdrawn' AND OLD.phase <> 'prepared')
       OR (NEW.phase='acknowledged' AND (
          OLD.phase <> 'api_collected'
          OR NEW.collection->>'podObjectCollected' IS DISTINCT FROM 'true'
          OR NEW.collection#>>'{status,volumeMountsCollected}' IS DISTINCT FROM 'true'
       )) THEN
        RAISE EXCEPTION 'the original CSI lease does not have collection evidence'
         USING ERRCODE='23514', CONSTRAINT='goldenhoop_kube_volume_not_closed';
    END IF;
    UPDATE goldenhoop_kube_volume_leases_v1
       SET released=true
       WHERE installation_id=NEW.installation_id AND namespace_uid=NEW.namespace_uid::uuid
         AND sandbox_id=NEW.sandbox_id AND generation=NEW.generation AND NOT released;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS goldenhoop_kube_release_volume_leases ON goldenhoop_kube_allocations_v1;
CREATE TRIGGER goldenhoop_kube_release_volume_leases
 AFTER UPDATE OF phase ON goldenhoop_kube_allocations_v1
 FOR EACH ROW EXECUTE FUNCTION goldenhoop_kube_release_volume_leases_v1();

CREATE OR REPLACE FUNCTION goldenhoop_kube_collect_unleased_volume_v1() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.phase='deleting' AND OLD.phase <> 'deleting'
       AND EXISTS (SELECT FROM goldenhoop_kube_volume_leases_v1
                    WHERE namespace_uid=NEW.namespace_uid AND volume_id=NEW.volume_id AND NOT released)
    THEN
        RAISE EXCEPTION 'an original Pod still holds this CSI volume'
          USING ERRCODE='23514', CONSTRAINT='goldenhoop_kube_volume_one_holder';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS goldenhoop_kube_collect_unleased_volume ON goldenhoop_kube_volumes_v1;
CREATE TRIGGER goldenhoop_kube_collect_unleased_volume
 BEFORE UPDATE OF phase ON goldenhoop_kube_volumes_v1
 FOR EACH ROW EXECUTE FUNCTION goldenhoop_kube_collect_unleased_volume_v1();
