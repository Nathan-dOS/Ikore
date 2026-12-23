#![allow(
    clippy::unwrap_used,
    reason = "The tests write the waiting rows of a temporary project and read them back."
)]

use rusqlite::params;

use super::*;
use crate::persistence_service::pipeline_checkpoints::{CheckpointQuestion, QuestionChoice};
use crate::persistence_service::{CreateProjectRequest, CreatePulsationRequest};

struct Fixture {
    dir: tempfile::TempDir,
    service: PersistenceService,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(dir.path()).unwrap();
        Self { dir, service }
    }

    fn project(&self, name: &str) -> String {
        let root = self.dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        self.service
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some(name.into()),
            })
            .unwrap()
            .project
            .id
    }

    fn sql(&self, sql: &str, params: impl rusqlite::Params) {
        self.service
            .connection()
            .unwrap()
            .execute(sql, params)
            .unwrap();
    }

    /// A run of a repository pipeline with one agent, Fixer.
    fn run(&self, project: &str, id: &str, silent: bool) {
        let definition = serde_json::json!({
            "schemaVersion": 1, "name": "Bug fix", "silent": silent,
            "agents": [{"id": "fixer", "displayName": "Fixer", "instructions": "Fix it.",
                        "agent": {"transport": "cli", "backend": "codex", "model": "gpt-5"}}],
            "links": [],
            "input": {"delivery": ["fixer"], "trigger": {"kind": "manual"}},
        });
        self.sql(
            "INSERT INTO pipeline_executions
               (id, project_id, pipeline_id, storage, relative_path, content_sha256,
                definition_json, trigger_kind, origin, status, branch, created_at, updated_at)
             VALUES (?1, ?2, 'bugfix', 'repository', '.ikore/pipelines/bugfix.yaml', 'sha',
                     ?3, 'manual', 'developer', 'running', 'main', '2026-12-22T10:00:00Z',
                     '2026-12-22T10:00:00Z')",
            params![id, project, definition.to_string()],
        );
        self.sql(
            "INSERT INTO pipeline_node_runs
               (id, execution_id, agent_id, run_index, agent_version, agent_json, status,
                output_text, created_at)
             VALUES (?1, ?2, 'fixer', 1, 'v2', '{}', 'completed', 'The bug is fixed.',
                     '2026-12-22T10:00:00Z')",
            params![format!("{id}-node"), id],
        );
    }

    fn checkpoint(
        &self,
        project: &str,
        run: &str,
        kind: &str,
        at: &str,
        question: Option<&CheckpointQuestion>,
    ) {
        let parsed = match kind {
            "question" => CheckpointKind::Question,
            "loop_exhausted" => CheckpointKind::LoopExhausted,
            _ => CheckpointKind::AgentReview,
        };
        let tree = crate::persistence_service::pipeline_checkpoints::host_tree(
            parsed,
            "Fixer",
            1,
            Vec::new(),
            None,
            question,
            None,
        );
        self.sql(
            "INSERT INTO pipeline_checkpoints
               (id, execution_id, project_id, agent_id, node_run_id, agent_version, kind, state,
                question_json, host_tree_json, created_at)
             VALUES (?1, ?2, ?3, 'fixer', ?4, 'v2', ?5, 'pending', ?6, ?7, ?8)",
            params![
                format!("{run}-cp"),
                run,
                project,
                format!("{run}-node"),
                kind,
                question.map(|question| serde_json::to_string(question).unwrap()),
                serde_json::to_string(&tree).unwrap(),
                at
            ],
        );
    }

    fn wrote(&self, project: &str, run: &str, path: &str, before: Option<&str>, after: &str) {
        self.sql(
            "INSERT INTO write_history
               (project, execution, author_kind, agent_id, agent_name, agent_version, path,
                before_blob, before_hash, after_blob, after_hash, state, written_at)
             VALUES (?1, ?2, 'agent', 'fixer', 'Fixer', 'v2', ?3, ?4, 'b', ?5, 'a', 'applied',
                     '2026-12-22T10:00:00Z')",
            params![
                project,
                run,
                path,
                before.map(str::as_bytes),
                after.as_bytes()
            ],
        );
    }

    fn waits(&self) -> Vec<NeedsYouItem> {
        self.service.needs_you(&HashMap::new()).unwrap().items
    }
}

#[test]
fn every_project_is_read_and_what_holds_more_comes_before_what_is_older() {
    let f = Fixture::new();
    let (ikore, shop) = (f.project("ikore"), f.project("shop"));
    f.run(&ikore, "old", false);
    f.checkpoint(&ikore, "old", "agent_review", "2026-12-22T09:00:00Z", None);
    f.run(&shop, "holding", false);
    f.checkpoint(
        &shop,
        "holding",
        "agent_review",
        "2026-12-22T11:00:00Z",
        None,
    );
    f.run(&ikore, "middle", false);
    f.checkpoint(
        &ikore,
        "middle",
        "agent_review",
        "2026-12-22T10:00:00Z",
        None,
    );
    // A run of the shop waits for a file the third one holds.
    f.run(&shop, "blocked", false);
    f.sql(
        "INSERT INTO write_owners(project, path_key, path, execution)
         VALUES(?1, 'api.md', 'api.md', 'holding')",
        [&shop],
    );
    f.sql(
        "INSERT INTO write_waiters(project, execution, paths, paused, blockers)
         VALUES(?1, 'blocked', '[\"api.md\"]', 0, '[\"holding\"]')",
        [&shop],
    );
    let waits = f.waits();
    let order: Vec<&str> = waits
        .iter()
        .map(|item| item.run.as_ref().unwrap().execution_id.as_str())
        .collect();
    assert_eq!(order, ["holding", "old", "middle"]);
    let first = &waits[0];
    assert_eq!(
        (first.project_name.as_str(), first.agent.as_deref()),
        ("shop", Some("Fixer"))
    );
    assert_eq!(first.held.files, 1);
    assert_eq!(first.held.runs, [4], "the number of the run that waits");
    let run = first.run.as_ref().unwrap();
    assert_eq!(
        (run.name.as_str(), run.branch.as_deref()),
        ("Bug fix", Some("main"))
    );
}

#[test]
fn a_silent_pipeline_never_waits_for_the_developer() {
    let f = Fixture::new();
    let project = f.project("notes");
    f.run(&project, "scribe", true);
    f.checkpoint(
        &project,
        "scribe",
        "agent_review",
        "2026-12-22T09:00:00Z",
        None,
    );
    assert!(f.waits().is_empty());
}

#[test]
fn a_review_is_counted_once_and_a_big_one_says_so() {
    let f = Fixture::new();
    let project = f.project("ikore");
    f.run(&project, "small", false);
    f.checkpoint(
        &project,
        "small",
        "agent_review",
        "2026-12-22T09:00:00Z",
        None,
    );
    f.wrote(
        &project,
        "small",
        "src\\a.rs",
        Some("one\ntwo\n"),
        "one\n2\nthree\n",
    );
    f.run(&project, "big", false);
    f.checkpoint(
        &project,
        "big",
        "agent_review",
        "2026-12-22T10:00:00Z",
        None,
    );
    let long: String = (0..=SMALL_REVIEW_LINES)
        .map(|n| format!("line {n}\n"))
        .collect();
    f.wrote(&project, "big", "src/b.rs", None, &long);
    let waits = f.waits();
    let sizes: Vec<&ReviewSize> = waits
        .iter()
        .map(|item| match &item.need {
            Need::Review { size, .. } => size,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!((sizes[0].added, sizes[0].removed), (2, 1));
    assert_eq!(sizes[0].files[0].path, "src/a.rs");
    assert!(!sizes[0].is_big());
    assert!(sizes[1].is_big());
    // A size already counted is taken as it is.
    let known = HashMap::from([(
        "small-cp".to_owned(),
        ReviewSize {
            added: 7,
            ..ReviewSize::default()
        },
    )]);
    let again = f.service.needs_you(&known).unwrap().items;
    assert!(matches!(&again[0].need, Need::Review { size, .. } if size.added == 7));
}

#[test]
fn a_question_says_its_place_and_an_exhausted_loop_says_what_failed() {
    let f = Fixture::new();
    let project = f.project("ikore");
    let question = CheckpointQuestion {
        prompt: "Change the contract now?".into(),
        options: vec![QuestionChoice {
            label: "Wait".into(),
            recommended: true,
        }],
    };
    f.run(&project, "asks", false);
    f.checkpoint(
        &project,
        "asks",
        "question",
        "2026-12-22T09:00:00Z",
        Some(&question),
    );
    f.sql(
        "INSERT INTO pipeline_question_batches(checkpoint_id, questions_json, answers_json,
             position, updated_at)
         VALUES('asks-cp', ?1, '[\"Yes\"]', 1, '2026-12-22T09:00:00Z')",
        [serde_json::to_string(&vec![question.clone(); 3]).unwrap()],
    );
    f.run(&project, "failed", false);
    f.checkpoint(
        &project,
        "failed",
        "loop_exhausted",
        "2026-12-22T10:00:00Z",
        None,
    );
    f.sql(
        "INSERT INTO pipeline_node_loops(execution_id, agent_id, state, last_digest_json,
             exhausted_reason, updated_at)
         VALUES('failed', 'fixer', 'exhausted', ?1, 'The same test failed 3 times.', 'now')",
        [serde_json::json!({
            "trigger": "host_check_failed",
            "failedTests": [{"name": "zoom_clamps", "message": "2.40 > 2.00\nat line 3"}],
        })
        .to_string()],
    );
    let waits = f.waits();
    assert!(matches!(
        &waits[0].need,
        Need::Question { position: 1, total: 3, checkpoint } if checkpoint.question.as_ref() == Some(&question)
    ));
    let Need::LoopExhausted {
        failure, output, ..
    } = &waits[1].need
    else {
        panic!("{:?}", waits[1].need);
    };
    assert_eq!(output, "The bug is fixed.");
    assert_eq!(failure.lines, ["FAIL zoom_clamps", "  2.40 > 2.00"]);
    assert_eq!(
        failure.reason.as_deref(),
        Some("The same test failed 3 times.")
    );
}

#[test]
fn a_run_without_quota_waits_until_the_developer_asks_it_to_try_again() {
    let f = Fixture::new();
    let project = f.project("shop");
    let pulsation = f
        .service
        .create_pulsation(CreatePulsationRequest {
            project_id: project.clone(),
            feature_name: "API v2".into(),
        })
        .unwrap()
        .pulsation
        .id;
    f.sql(
        "INSERT INTO quota_wait_states
           (execution_id, project_id, backend, account_id, priority, waiting_quota_until, status,
            created_at, updated_at)
         VALUES (?1, ?2, 'claude', 'work', 'developer', '2026-12-22T15:00:00+00:00', 'needs_human',
                 '2026-12-22T10:00:00Z', '2026-12-22T10:00:00Z')",
        params![pulsation, project],
    );
    let waits = f.waits();
    let Need::Quota(quota) = &waits[0].need else {
        panic!("{:?}", waits[0].need);
    };
    assert!(quota.gave_up);
    assert_eq!(
        (quota.account.as_str(), quota.backend.as_str()),
        ("work", "claude")
    );
    assert_eq!(waits[0].run.as_ref().unwrap().name, "API v2");
    f.service.retry_quota_wait(&pulsation).unwrap();
    let waits = f.waits();
    assert!(matches!(&waits[0].need, Need::Quota(quota) if !quota.gave_up));
    f.sql("UPDATE quota_wait_states SET status='resumed'", []);
    assert!(f.waits().is_empty());
    assert!(f.service.retry_quota_wait(&pulsation).is_err());
}

#[test]
fn a_rule_broken_by_hand_and_a_plan_to_review_wait_with_what_they_are_about() {
    let f = Fixture::new();
    let project = f.project("ikore");
    f.sql(
        "INSERT INTO architecture_cards(id, project_id, kind, subject, path, detail_json, state,
             created_at)
         VALUES('card', ?1, 'manual_exception', 'api/export.rs', 'api/export.rs', '{}', 'open',
             '2026-12-22')",
        [&project],
    );
    f.sql(
        "INSERT INTO forge_features
           (id, project_id, title, original_idea, state, brief_json, evaluation_json, created_at,
            updated_at)
         VALUES ('f1', ?1, 'Search old notes', 'idea', 'planned', '{}', '{}', '2026-12-22',
                 '2026-12-22')",
        [&project],
    );
    f.sql(
        "INSERT INTO forge_architecture_cards(project_id, feature_id, kind, subject)
         VALUES(?1, 'f1', 'review_plan', 'rule-1')",
        [&project],
    );
    let waits = f.waits();
    assert!(waits.iter().any(|item| matches!(
        &item.need,
        Need::Architecture { card, .. } if card.path.as_deref() == Some("api/export.rs")
    )));
    assert!(waits.iter().any(|item| matches!(
        &item.need,
        Need::Feature { ask: FeatureAsk::ReviewPlan, title, .. } if title == "Search old notes"
    )));
    f.service
        .dismiss_architecture_offer(&project, "f1", FeatureAsk::ReviewPlan, "rule-1")
        .unwrap();
    assert!(
        !f.waits()
            .iter()
            .any(|item| matches!(item.need, Need::Feature { .. }))
    );
    assert!(
        f.service
            .dismiss_architecture_offer(&project, "f1", FeatureAsk::ReviewPlan, "rule-1")
            .is_err()
    );
}

#[test]
fn the_last_writer_of_a_line_is_its_author_and_the_untouched_ones_are_from_before() {
    use crate::mediated_writes::Author;
    let f = Fixture::new();
    let project = f.project("ikore");
    f.run(&project, "run", false);
    f.wrote(
        &project,
        "run",
        "a.rs",
        Some("one\ntwo\nthree\n"),
        "one\n2\n3\n",
    );
    f.sql(
        "INSERT INTO write_history
           (project, execution, author_kind, path, before_blob, before_hash, after_blob,
            after_hash, state, written_at)
         VALUES (?1, 'run', 'developer', 'a.rs', ?2, 'b', ?3, 'a', 'applied', 'now')",
        params![
            project,
            "one\n2\n3\n".as_bytes(),
            "one\n2\nIII\n".as_bytes()
        ],
    );
    let changes = f.service.execution_changes(&project, "run").unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].before.as_deref(), Some("one\ntwo\nthree\n"));
    let authors = changes[0].authors.as_ref().unwrap();
    assert_eq!(authors[0], Author::Before);
    assert!(
        matches!(&authors[1], Author::Agent { name, version, .. } if name == "Fixer" && version == "v2")
    );
    assert_eq!(authors[2], Author::Developer);
}

#[test]
fn a_project_that_cannot_be_read_is_named_and_hides_no_other() {
    let f = Fixture::new();
    let (ikore, shop) = (f.project("ikore"), f.project("shop"));
    f.run(&ikore, "fine", false);
    f.checkpoint(&ikore, "fine", "agent_review", "2026-12-22T09:00:00Z", None);
    f.sql(
        "INSERT INTO forge_features
           (id, project_id, title, original_idea, state, brief_json, evaluation_json, created_at,
            updated_at)
         VALUES ('broken', ?1, 'Broken', 'idea', 'incubating', '{}', '{}', 'now', 'now')",
        [&shop],
    );
    let db = f.service.connection().unwrap();
    db.execute_batch(
        "PRAGMA ignore_check_constraints=ON;
         UPDATE forge_features SET brief_json='not json' WHERE id='broken';",
    )
    .unwrap();
    drop(db);
    let read = f.service.needs_you(&HashMap::new()).unwrap();
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.unread, [shop]);
}

#[test]
fn the_quota_wait_of_a_run_that_ended_waits_for_nobody() {
    let f = Fixture::new();
    let project = f.project("ikore");
    f.run(&project, "over", false);
    f.sql(
        "INSERT INTO quota_wait_states
           (execution_id, project_id, backend, account_id, priority, status, created_at, updated_at)
         VALUES ('over', ?1, 'claude', 'work', 'developer', 'poisoned', 'now', 'now')",
        [&project],
    );
    assert_eq!(f.waits().len(), 1);
    f.sql("UPDATE pipeline_executions SET status='cancelled'", []);
    assert!(f.waits().is_empty());
}
