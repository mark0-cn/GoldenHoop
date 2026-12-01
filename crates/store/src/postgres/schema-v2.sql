ALTER TABLE goldenhoop_control.sandboxes
    ADD COLUMN start_dispatch_id UUID UNIQUE,
    ADD CONSTRAINT root_handle_requires_dispatch CHECK (handle IS NULL OR start_dispatch_id IS NOT NULL),
    ADD CONSTRAINT terminal_cleanup_state CHECK (cleanup <> 'complete' OR state IN ('terminated','failed'));

CREATE UNIQUE INDEX root_one_pending_terminate
    ON goldenhoop_control.operations(resource_id)
    WHERE kind = 'terminate' AND state IN ('pending','running');

CREATE FUNCTION goldenhoop_control.preserve_root_generation() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp
    AS $function$
    BEGIN
        IF (OLD.start_dispatch_id IS NOT NULL AND NEW.start_dispatch_id IS DISTINCT FROM OLD.start_dispatch_id)
            OR (OLD.handle IS NOT NULL AND NEW.handle IS DISTINCT FROM OLD.handle)
            OR (OLD.desired = 'terminated' AND NEW.desired <> 'terminated')
            OR (OLD.cleanup = 'complete' AND (NEW.cleanup <> 'complete' OR NEW.state <> OLD.state)) THEN
            RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'sandbox generation or terminal state cannot change';
        END IF;
        RETURN NEW;
    END;
    $function$;

CREATE TRIGGER sandbox_preserve_root_generation
    BEFORE UPDATE ON goldenhoop_control.sandboxes
    FOR EACH ROW EXECUTE FUNCTION goldenhoop_control.preserve_root_generation();
