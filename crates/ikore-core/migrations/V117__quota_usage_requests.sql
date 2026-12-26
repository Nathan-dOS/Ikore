-- Feature 28 4F (ADR-028 amendment): the plan-quota history of the usage request of Claude Code
-- itself (`get_usage`). Strictly additive: `quota_snapshots` only accepts the six sources of V48
-- and does not change shape, so the seventh keeps its rows in a table of its own, with the same
-- rules. Holds no token, account identifier, e-mail or response body. Pruned after 30 days.
CREATE TABLE quota_request_snapshots (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  backend TEXT NOT NULL CHECK (backend IN ('codex','claude','gemini','opencode','antigravity')),
  scope TEXT CHECK (scope IS NULL OR length(scope) <= 48),
  window_minutes INTEGER CHECK (window_minutes IS NULL OR window_minutes > 0),
  used_percent REAL NOT NULL CHECK (used_percent >= 0 AND used_percent <= 100),
  resets_at TEXT,
  source TEXT NOT NULL CHECK (source IN ('claude_usage_request')),
  plan TEXT CHECK (plan IS NULL OR length(plan) <= 48),
  observed_at TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('sample','run_start','run_end')),
  run_id TEXT,
  pulsation_id TEXT,
  CHECK ((kind = 'sample') = (run_id IS NULL))
);

CREATE INDEX idx_quota_request_snapshots_window
  ON quota_request_snapshots(backend, scope, window_minutes, observed_at);
CREATE INDEX idx_quota_request_snapshots_run
  ON quota_request_snapshots(run_id) WHERE run_id IS NOT NULL;
CREATE INDEX idx_quota_request_snapshots_observed
  ON quota_request_snapshots(observed_at);

-- What the meter reads: every source together.
CREATE VIEW quota_history AS
  SELECT id, backend, scope, window_minutes, used_percent, resets_at, source, plan, observed_at,
         kind, run_id, pulsation_id FROM quota_snapshots
  UNION ALL
  SELECT id, backend, scope, window_minutes, used_percent, resets_at, source, plan, observed_at,
         kind, run_id, pulsation_id FROM quota_request_snapshots;
