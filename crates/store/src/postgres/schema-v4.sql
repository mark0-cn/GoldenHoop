SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;
CREATE TABLE execution_output_acks (
    execution_id TEXT COLLATE "C" PRIMARY KEY REFERENCES executions(id),
    sandbox_id TEXT COLLATE "C" NOT NULL REFERENCES sandboxes(id),
    agent_id TEXT COLLATE "C" NOT NULL,
    agent_cursor BIGINT NOT NULL CHECK (agent_cursor > 0),
    attempts BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX execution_output_acks_sandbox ON execution_output_acks(sandbox_id);
UPDATE meta SET value='32' WHERE key='schema_version';
