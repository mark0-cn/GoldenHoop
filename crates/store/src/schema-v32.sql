CREATE TABLE execution_output_acks (
    execution_id TEXT PRIMARY KEY REFERENCES executions(id),
    sandbox_id TEXT NOT NULL REFERENCES sandboxes(id),
    agent_id TEXT NOT NULL,
    agent_cursor INTEGER NOT NULL CHECK (agent_cursor > 0),
    attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX execution_output_acks_sandbox ON execution_output_acks(sandbox_id);
UPDATE meta SET value='32' WHERE key='schema_version';
