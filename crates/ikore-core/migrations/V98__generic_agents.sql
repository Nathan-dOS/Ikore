-- Feature 28 Sublayer 3A: generic agents of the app (N12, N32) and their links to the pipeline
-- blocks made from them (N68), and the model a developer chose for an agent whose model the
-- project does not allow (N77).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

-- A generic agent belongs to the app and serves every project (N32).
CREATE TABLE IF NOT EXISTS generic_agents (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    block_json TEXT NOT NULL CHECK (json_valid(block_json)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- A pipeline block that came from a generic agent. It follows the generic's edits while it is
-- what the generic wrote (`block_sha256`); a local edit of the block ends the link (N12, N68).
CREATE TABLE IF NOT EXISTS generic_agent_links (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    generic_id TEXT NOT NULL REFERENCES generic_agents(id) ON DELETE CASCADE,
    linked_version INTEGER NOT NULL CHECK (linked_version >= 1),
    block_sha256 TEXT NOT NULL,
    linked_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id, agent_id)
);
CREATE INDEX IF NOT EXISTS idx_generic_agent_links_generic ON generic_agent_links(generic_id);

-- N77: the permitted model the developer chose here for an agent written with another one.
CREATE TABLE IF NOT EXISTS pipeline_agent_model_choices (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pipeline_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    backend TEXT NOT NULL,
    model TEXT NOT NULL,
    chosen_at TEXT NOT NULL,
    PRIMARY KEY (project_id, pipeline_id, agent_id)
);
