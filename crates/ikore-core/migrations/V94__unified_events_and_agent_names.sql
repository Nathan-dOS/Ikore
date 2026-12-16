-- Feature 28 Sublayer 2D: Unified execution timeline events and fixed agent identities with rename history.
-- Purely additive migration (keeps FORMAT = 1 and PRAGMA user_version = 1).
-- Note: FTS5 history index is intentionally stored in a separate rebuildable cache SQLite file under
-- <data_root>/stage_candidates/cache/history-fts5/history-index.sqlite (N95, N124), NEVER here and NEVER in Sky.

CREATE TABLE IF NOT EXISTS execution_timeline_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  execution_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  agent_id TEXT NOT NULL,
  agent_label_at_event TEXT NOT NULL,
  sequence INTEGER NOT NULL,
  event_kind TEXT NOT NULL,
  occurred_at TEXT NOT NULL,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  summary TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  identifiers_text TEXT NOT NULL DEFAULT '',
  UNIQUE(run_id, sequence)
);

CREATE INDEX IF NOT EXISTS idx_timeline_events_execution
  ON execution_timeline_events(execution_id, id);

CREATE INDEX IF NOT EXISTS idx_timeline_events_agent
  ON execution_timeline_events(agent_id, id);

CREATE INDEX IF NOT EXISTS idx_timeline_events_project_kind
  ON execution_timeline_events(project_id, event_kind, occurred_at);

CREATE TABLE IF NOT EXISTS agent_identities (
  agent_id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  pipeline_id TEXT NOT NULL,
  current_label TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_identities_project_label
  ON agent_identities(project_id, current_label);

CREATE TABLE IF NOT EXISTS agent_label_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  agent_id TEXT NOT NULL REFERENCES agent_identities(agent_id) ON DELETE CASCADE,
  previous_label TEXT NOT NULL,
  new_label TEXT NOT NULL,
  renamed_at_unix_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_label_history_agent
  ON agent_label_history(agent_id, id);

CREATE INDEX IF NOT EXISTS idx_agent_label_history_prev
  ON agent_label_history(previous_label);
