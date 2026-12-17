-- Feature 28 Sublayer 3C: durable human checkpoints of repository pipelines (N11, N35, N47,
-- N48, N117, N218). A checkpoint is written here before any screen shows it and survives a
-- crash; an answer is recorded only while it is still pending, so the first answer wins and a
-- repeated command id returns its first outcome. Line notes (N121) batch into "Request an
-- adjustment". Notifications record the typed events the app turns into sounds and long-wait
-- reminders (N116); a silent pipeline's are recorded silent (N227).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_checkpoints (
    id TEXT PRIMARY KEY,
    execution_id TEXT NOT NULL REFERENCES pipeline_executions(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    node_run_id TEXT NOT NULL REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    agent_version TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('agent_review', 'question', 'loop_exhausted')),
    state TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'adjusting', 'answered', 'stopped', 'settled')),
    rounds INTEGER NOT NULL DEFAULT 0 CHECK (rounds >= 0),
    question_json TEXT CHECK (question_json IS NULL OR json_valid(question_json)),
    host_tree_json TEXT NOT NULL CHECK (json_valid(host_tree_json)),
    agent_tree_json TEXT CHECK (agent_tree_json IS NULL OR json_valid(agent_tree_json)),
    visualizer_state TEXT NOT NULL DEFAULT 'none'
        CHECK (visualizer_state IN ('none', 'queued', 'running', 'ready', 'omitted')),
    visualizer_attempts INTEGER NOT NULL DEFAULT 0 CHECK (visualizer_attempts >= 0),
    visualizer_error TEXT,
    decision TEXT CHECK (decision IS NULL OR decision IN ('approve', 'adjust', 'edit_and_approve', 'stop', 'answer')),
    decision_text TEXT,
    reminder_30_at TEXT,
    reminder_240_at TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pipeline_checkpoints_run
    ON pipeline_checkpoints(node_run_id, kind);
CREATE INDEX IF NOT EXISTS idx_pipeline_checkpoints_pending
    ON pipeline_checkpoints(project_id, state);

CREATE TABLE IF NOT EXISTS pipeline_checkpoint_actions (
    command_id TEXT PRIMARY KEY,
    checkpoint_id TEXT NOT NULL REFERENCES pipeline_checkpoints(id) ON DELETE CASCADE,
    action TEXT NOT NULL,
    outcome TEXT NOT NULL,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pipeline_checkpoint_notes (
    id TEXT PRIMARY KEY,
    checkpoint_id TEXT NOT NULL REFERENCES pipeline_checkpoints(id) ON DELETE CASCADE,
    agent_version TEXT NOT NULL,
    path TEXT NOT NULL,
    line_start INTEGER NOT NULL CHECK (line_start >= 1),
    line_end INTEGER NOT NULL CHECK (line_end >= line_start),
    excerpt TEXT NOT NULL,
    comment TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('unsent', 'sent')),
    batch_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pipeline_checkpoint_notes
    ON pipeline_checkpoint_notes(checkpoint_id, state);

CREATE TABLE IF NOT EXISTS pipeline_notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    execution_id TEXT,
    checkpoint_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('checkpoint_created', 'execution_completed', 'pipeline_handoff', 'checkpoint_waiting')),
    silent INTEGER NOT NULL DEFAULT 0 CHECK (silent IN (0, 1)),
    text TEXT NOT NULL,
    created_at TEXT NOT NULL
);

-- A repository pipeline execution gives back its files when it ends, by any path (a checkpoint
-- decision, stop, the last agent), like pulsations and pipeline runs (V90).
CREATE TRIGGER IF NOT EXISTS end_pipeline_file_writes AFTER UPDATE OF status ON pipeline_executions
WHEN NEW.status IN ('completed', 'failed', 'cancelled') AND OLD.status <> NEW.status BEGIN
  INSERT INTO finish_execution_writes VALUES(NEW.project_id, NEW.id);
END;
