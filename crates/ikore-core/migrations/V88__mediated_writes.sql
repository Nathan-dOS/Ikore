-- Additive. Checkpoints have no TTL. One durable request per execution.
CREATE TABLE write_owners (
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  path_key TEXT NOT NULL,
  path TEXT NOT NULL,
  execution TEXT NOT NULL,
  PRIMARY KEY(project,path_key)
);
CREATE INDEX owners_by_run ON write_owners(project,execution);
CREATE TABLE write_waiters (
  ticket INTEGER PRIMARY KEY,
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  execution TEXT NOT NULL,
  paths TEXT NOT NULL,
  paused INTEGER NOT NULL DEFAULT 0,
  blockers TEXT NOT NULL,
  UNIQUE(project,execution)
);
CREATE TABLE retired_writers (
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  execution TEXT NOT NULL,
  PRIMARY KEY(project,execution)
);
CREATE TABLE write_history (
  seq INTEGER PRIMARY KEY,
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  execution TEXT NOT NULL,
  author_kind TEXT NOT NULL,
  agent_id TEXT,
  agent_name TEXT,
  agent_version TEXT,
  path TEXT NOT NULL,
  before_blob BLOB,
  before_hash TEXT,
  after_blob BLOB,
  after_hash TEXT,
  state TEXT NOT NULL CHECK(state IN ('prepared','applied','unknown','aborted')),
  written_at TEXT NOT NULL
);
CREATE INDEX history_by_run ON write_history(project,execution,seq);

CREATE TRIGGER end_pulsation_writes AFTER UPDATE OF status ON pulsations
WHEN NEW.status IN ('done','failed') AND OLD.status != NEW.status BEGIN
  DELETE FROM write_waiters WHERE project=NEW.project_id AND execution=NEW.id;
  DELETE FROM write_owners WHERE project=NEW.project_id AND execution=NEW.id;
END;

CREATE TABLE write_commands (
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  execution TEXT NOT NULL,
  PRIMARY KEY(project,execution)
);
