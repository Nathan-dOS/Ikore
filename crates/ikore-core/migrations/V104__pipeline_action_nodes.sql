-- Feature 28 Sublayer 3D: action nodes the host runs between agents (N46, N126, N127). A node of
-- an execution keeps its run row in `pipeline_node_runs`; this table keeps what the host needs
-- to show and resume it: the result of a commit or pull request, and the polling state of a
-- "wait for checks" node, which holds no CLI slot (I47).
--
-- Additive migration only: no existing table changes and PRAGMA user_version stays 1.

CREATE TABLE IF NOT EXISTS pipeline_action_states (
    node_run_id TEXT PRIMARY KEY REFERENCES pipeline_node_runs(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('commit', 'pull_request', 'wait_checks')),
    progress TEXT,
    warning TEXT,
    checks_json TEXT CHECK (checks_json IS NULL OR json_valid(checks_json)),
    empty_polls INTEGER NOT NULL DEFAULT 0 CHECK (empty_polls >= 0),
    interval_secs INTEGER NOT NULL DEFAULT 60 CHECK (interval_secs BETWEEN 1 AND 900),
    next_check_at TEXT,
    deadline_at TEXT,
    polling INTEGER NOT NULL DEFAULT 0 CHECK (polling IN (0, 1)),
    updated_at TEXT NOT NULL
);
