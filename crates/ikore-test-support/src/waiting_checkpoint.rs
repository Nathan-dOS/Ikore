//! A repository pipeline stopped at a checkpoint, written straight into the database of a
//! harness: what the screens of "needs you" and of the review read, with no agent run.
//!
//! The steps use the API transport with no provider, so even a worker could not call a model.

use ikore_contracts::component_tree::{
    COMPONENT_TREE_SCHEMA_VERSION, ComponentTreeV1, ComponentV1, Tone, TreeProvenance,
};
use rusqlite::{Connection, params};

use crate::CoreTestHarness;

/// One write of the run: who made it, where, and the text before and after.
pub struct Write<'a> {
    /// `None` is the developer.
    pub agent: Option<&'a str>,
    pub path: &'a str,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
}

pub struct WaitingCheckpoint<'a> {
    pub project: &'a str,
    /// The id of the run; the checkpoint is `<run>-cp`.
    pub run: &'a str,
    /// `agent_review`, `question` or `loop_exhausted`.
    pub kind: &'a str,
    pub question: Option<serde_json::Value>,
    pub writes: &'a [Write<'a>],
    pub since: &'a str,
}

impl WaitingCheckpoint<'_> {
    /// Writes it and returns the id of the checkpoint.
    pub fn insert(&self, harness: &CoreTestHarness) -> String {
        let db = Connection::open(harness.data_dir().join("ikore.db")).expect("fixture database");
        let step = |id: &str, name: &str| {
            serde_json::json!({
                "id": id, "displayName": name, "instructions": "Do it.",
                "agent": {"transport": "api", "apiRouteId": "no-provider"},
            })
        };
        let mut writer = step("writer", "Cobre");
        writer["checkpoint"] = serde_json::json!({});
        let definition = serde_json::json!({
            "schemaVersion": 1, "name": "Login",
            "agents": [writer, step("publisher", "Garoa")],
            "links": [{"from": "writer", "to": "publisher", "kind": "forward"}],
            "input": {"delivery": ["writer"], "trigger": {"kind": "manual"}},
        });
        db.execute(
            "INSERT INTO pipeline_executions
               (id, project_id, pipeline_id, storage, relative_path, content_sha256,
                definition_json, trigger_kind, origin, status, branch, created_at, updated_at)
             VALUES (?1, ?2, 'login', 'repository', '.ikore/pipelines/login.yaml', 'sha', ?3,
                     'manual', 'developer', 'running', 'develop', ?4, ?4)",
            params![self.run, self.project, definition.to_string(), self.since],
        )
        .expect("fixture run");
        for (agent, status) in [("writer", "completed"), ("publisher", "waiting")] {
            db.execute(
                "INSERT INTO pipeline_node_runs
                   (id, execution_id, agent_id, run_index, agent_version, agent_json, status,
                    output_text, created_at)
                 VALUES (?1, ?2, ?3, 1, 'v3', '{}', ?4, ?5, ?6)",
                params![
                    format!("{}-{agent}", self.run),
                    self.run,
                    agent,
                    status,
                    (agent == "writer").then_some("The login checks the password with argon2."),
                    self.since
                ],
            )
            .expect("fixture node");
        }
        for write in self.writes {
            db.execute(
                "INSERT INTO write_history
                   (project, execution, author_kind, agent_id, agent_name, agent_version, path,
                    before_blob, before_hash, after_blob, after_hash, state, written_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'applied', ?12)",
                params![
                    self.project,
                    self.run,
                    if write.agent.is_some() {
                        "agent"
                    } else {
                        "developer"
                    },
                    write.agent.map(|_| "writer"),
                    write.agent,
                    write.agent.map(|_| "v3"),
                    write.path,
                    write.before.map(str::as_bytes),
                    write.before.map(|_| "before"),
                    write.after.map(str::as_bytes),
                    write.after.map(|_| "after"),
                    self.since
                ],
            )
            .expect("fixture write");
        }
        let tree = ComponentTreeV1 {
            schema_version: COMPONENT_TREE_SCHEMA_VERSION,
            provenance: TreeProvenance::Host,
            root: vec![ComponentV1::CheckpointCard {
                title: "Review `Cobre`".into(),
                summary: None,
                tone: Tone::Info,
                children: vec![ComponentV1::Metric {
                    label: "Return rounds".into(),
                    value: "0".into(),
                    unit: None,
                }],
            }],
        };
        let checkpoint = format!("{}-cp", self.run);
        db.execute(
            "INSERT INTO pipeline_checkpoints
               (id, execution_id, project_id, agent_id, node_run_id, agent_version, kind, state,
                question_json, host_tree_json, created_at)
             VALUES (?1, ?2, ?3, 'writer', ?4, 'v3', ?5, 'pending', ?6, ?7, ?8)",
            params![
                checkpoint,
                self.run,
                self.project,
                format!("{}-writer", self.run),
                self.kind,
                self.question.as_ref().map(ToString::to_string),
                serde_json::to_string(&tree).expect("fixture tree"),
                self.since
            ],
        )
        .expect("fixture checkpoint");
        checkpoint
    }
}

/// What the Visualizer wrote arrives while the checkpoint waits.
pub fn visualizer_wrote(harness: &CoreTestHarness, checkpoint: &str, tree: &ComponentTreeV1) {
    Connection::open(harness.data_dir().join("ikore.db"))
        .expect("fixture database")
        .execute(
            "UPDATE pipeline_checkpoints SET agent_tree_json=?2, visualizer_state='ready'
              WHERE id=?1",
            params![
                checkpoint,
                serde_json::to_string(tree).expect("fixture tree")
            ],
        )
        .expect("fixture presentation");
}

/// A run of the project waits for the quota of its account.
pub fn waits_for_quota(harness: &CoreTestHarness, project: &str, run: &str, until: &str) {
    Connection::open(harness.data_dir().join("ikore.db"))
        .expect("fixture database")
        .execute(
            "INSERT INTO quota_wait_states
               (execution_id, project_id, backend, account_id, priority, waiting_quota_until,
                status, created_at, updated_at)
             VALUES (?1, ?2, 'claude', 'work', 'developer', ?3, 'waiting', ?3, ?3)",
            params![run, project, until],
        )
        .expect("fixture quota wait");
}

/// The agent of a question checkpoint asked several at once; the first one shows.
pub fn question_batch(harness: &CoreTestHarness, checkpoint: &str, prompts: &[&str]) {
    let questions: Vec<serde_json::Value> = prompts
        .iter()
        .map(|prompt| {
            serde_json::json!({
                "prompt": prompt,
                "options": [{"label": "Yes", "recommended": true}, {"label": "No"}],
            })
        })
        .collect();
    let db = Connection::open(harness.data_dir().join("ikore.db")).expect("fixture database");
    db.execute(
        "UPDATE pipeline_checkpoints SET question_json=?2 WHERE id=?1",
        params![checkpoint, questions[0].to_string()],
    )
    .expect("fixture question");
    db.execute(
        "INSERT INTO pipeline_question_batches(checkpoint_id, questions_json, updated_at)
         VALUES(?1, ?2, '2026-12-22T11:00:00Z')",
        params![checkpoint, serde_json::Value::from(questions).to_string()],
    )
    .expect("fixture batch");
}
