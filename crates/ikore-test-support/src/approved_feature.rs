//! A feature that was approved, with its tasks, written straight into the database of a harness:
//! what the board of the Forge reads and changes, with no agent and no approval turn.

use rusqlite::{Connection, params};

use crate::CoreTestHarness;

pub struct ApprovedFeature<'a> {
    pub project: &'a str,
    pub id: &'a str,
    pub title: &'a str,
    /// `current`, `next`, `horizon`, or none when it waits for a wave.
    pub wave: Option<&'a str>,
    /// `approved`, `planned`, `ready_for_review`…
    pub state: &'a str,
    pub criteria: &'a [&'a str],
    /// Each task, and whether it is done.
    pub tasks: &'a [(&'a str, bool)],
}

impl ApprovedFeature<'_> {
    pub fn insert(&self, harness: &CoreTestHarness) {
        const AT: &str = "2026-12-22T10:00:00Z";
        let db = Connection::open(harness.data_dir().join("ikore.db")).expect("fixture database");
        let criterion =
            |id: String, words: &str| serde_json::json!({"id": id, "description": words});
        let criteria: Vec<_> = self
            .criteria
            .iter()
            .enumerate()
            .map(|(index, words)| criterion(format!("{}-c{index}", self.id), words))
            .collect();
        let brief = serde_json::json!({
            "objective": self.title, "audience": "", "behavior": "", "scope": "",
            "exclusions": "", "alternatives": [], "decisions": [], "pendingDecisions": [],
            "criteria": criteria, "tasks": [], "sources": [], "coverage": "",
            "foundation": false,
        })
        .to_string();
        let evaluation = serde_json::json!({
            "value": "", "alignment": "", "feasibility": "", "usability": "",
            "impact": 4, "confidence": 4, "effort": 2,
        })
        .to_string();
        db.execute(
            "INSERT INTO forge_features
               (id, project_id, title, original_idea, revision, approved_revision, state,
                brief_json, evaluation_json, structural_level, wave, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 1, 1, ?4, ?5, ?6, 1, ?7, ?8, ?8)",
            params![
                self.id,
                self.project,
                self.title,
                self.state,
                brief,
                evaluation,
                self.wave,
                AT
            ],
        )
        .expect("fixture feature");
        db.execute(
            "INSERT INTO forge_feature_revisions (feature_id, revision, brief_json, approved_at)
             VALUES (?1, 1, ?2, ?3)",
            params![self.id, brief, AT],
        )
        .expect("fixture revision");
        for (index, (title, done)) in self.tasks.iter().enumerate() {
            let id = format!("{}-t{index}", self.id);
            let draft = serde_json::json!({
                "title": title, "kind": "feature", "description": title,
                "criteria": [criterion(format!("{id}-c"), "It works.")],
                "dependencies": [], "featureId": self.id,
            });
            db.execute(
                "INSERT INTO work_tasks
                   (id, project_id, draft_json, feature_id, feature_revision, state, created_at,
                    updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?6)",
                params![
                    id,
                    self.project,
                    draft.to_string(),
                    self.id,
                    if *done { "done" } else { "ready" },
                    AT
                ],
            )
            .expect("fixture task");
        }
    }
}
