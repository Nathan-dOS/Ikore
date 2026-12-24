#![allow(
    clippy::unwrap_used,
    reason = "Creation tests drive a temporary project and the journey's agents by hand."
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::json;

use super::*;
use crate::feature_forge::{CreateFeatureRequest, FeatureBrief, FeatureForgeService};
use crate::llm::{Clock, JitterSource};
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_checkpoints::{
    CheckpointDecision, CheckpointKind, CheckpointOutcome,
};

struct TestClock(Mutex<DateTime<Utc>>);
impl TestClock {
    fn new(secs: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            Utc.timestamp_opt(secs, 0).single().unwrap(),
        )))
    }
    fn advance(&self, delta: Duration) {
        let mut guard = self.0.lock().unwrap();
        *guard += delta;
    }
}
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}
struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}
struct NullSink;
impl crate::llm::LlmEventSink for NullSink {
    fn emit(&self, _envelope: &crate::llm::LlmEventEnvelope) {}
}
struct NullEmbedding;
impl crate::embedding_service::EmbeddingGateway for NullEmbedding {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> crate::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}
struct NullCreds;
impl crate::llm::CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, crate::llm::LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), crate::llm::LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, crate::llm::LlmError> {
        Ok(false)
    }
}

fn open_with_clock(dir: &Path, clock: Arc<TestClock>) -> PersistenceService {
    PersistenceService::initialize_with_dependencies(
        dir,
        Arc::new(NullSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbedding),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .unwrap()
}

fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    clock: Arc<TestClock>,
    service: PersistenceService,
    id: String,
    billing: String,
    billing_task: String,
}

/// A project with code, its principles, and an approved feature "Billing" with one task.
fn project() -> Project {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn charge() -> u32 { 1 }\n").unwrap();
    std::fs::write(
        root.join("PROJECT_AGENT.md"),
        "# Principles\n\nKeep it native.\n",
    )
    .unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Developer"]);
    git(&root, &["config", "user.email", "developer@example.com"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "initial"]);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let clock = TestClock::new(1_800_000_000);
    let service = open_with_clock(&data, Arc::clone(&clock));
    let id = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: Some("Shop".to_owned()),
        })
        .unwrap()
        .project
        .id;
    service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO cli_agent_configs(project_id, agent_role, execution_mode, backend, model,
                 created_at, updated_at)
             VALUES(?1, 'integrator', 'cli_process', 'claude', 'opus', 'now', 'now')",
            [&id],
        )
        .unwrap();
    let forge = FeatureForgeService::new(service.clone());
    let billing = forge
        .create(CreateFeatureRequest {
            project_id: id.clone(),
            request_id: "billing".into(),
            title: "Billing".into(),
            idea: "Charge orders.".into(),
        })
        .unwrap();
    let brief = FeatureBrief {
        objective: "Charge orders.".into(),
        audience: "Shop owners.".into(),
        behavior: "An order is charged once.".into(),
        scope: "Charging.".into(),
        exclusions: "Refunds.".into(),
        criteria: vec![AcceptanceCriterion {
            id: "c1".into(),
            description: "An order is charged once.".into(),
        }],
        tasks: vec![TaskDraft {
            title: "Charge an order".into(),
            kind: TaskKind::Feature,
            description: "Charge it.".into(),
            criteria: vec![AcceptanceCriterion {
                id: "t1".into(),
                description: "Charged once.".into(),
            }],
            dependencies: Vec::new(),
            feature_id: None,
        }],
        coverage: "partial".into(),
        ..FeatureBrief::default()
    };
    let revised = forge
        .revise(&id, &billing.id, billing.revision, brief)
        .unwrap();
    forge.approve(&id, &billing.id, revised.revision).unwrap();
    let billing_task: String = service
        .connection()
        .unwrap()
        .query_row(
            "SELECT id FROM work_tasks WHERE feature_id=?1",
            [&billing.id],
            |row| row.get(0),
        )
        .unwrap();
    Project {
        _dir: dir,
        root,
        data,
        clock,
        service,
        id,
        billing: billing.id,
        billing_task,
    }
}

impl Project {
    fn claim(&self, agent: &str) -> NodeClaim {
        let claim = self.service.claim_next_pipeline_node().unwrap().unwrap();
        assert_eq!(claim.agent.id.as_str(), agent);
        claim
    }

    /// An agent answers; the host judges and the engine records it.
    fn answer(&self, claim: &NodeClaim, raw: &str) -> NodeAnswer {
        self.answer_with_run(claim, raw, None)
    }

    fn answer_with_run(
        &self,
        claim: &NodeClaim,
        raw: &str,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        let judged = self
            .service
            .create_feature_settle(claim, raw.to_owned(), terminal_run_id);
        let recorded = match &judged {
            NodeAnswer::Answered {
                raw,
                terminal_run_id,
            } => NodeAnswer::Answered {
                raw: raw.clone(),
                terminal_run_id: terminal_run_id.clone(),
            },
            NodeAnswer::Rejected {
                trigger,
                digest,
                terminal_run_id,
            } => NodeAnswer::Rejected {
                trigger: *trigger,
                digest: digest.clone(),
                terminal_run_id: terminal_run_id.clone(),
            },
            NodeAnswer::Failed {
                error,
                terminal_run_id,
            } => NodeAnswer::Failed {
                error: error.clone(),
                terminal_run_id: terminal_run_id.clone(),
            },
            _ => panic!("unexpected answer"),
        };
        self.service
            .finish_pipeline_node(claim, recorded, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
        judged
    }

    fn pending(
        &self,
    ) -> Vec<crate::persistence_service::pipeline_checkpoints::PipelineCheckpointView> {
        self.service.pending_pipeline_checkpoints(&self.id).unwrap()
    }
}

fn rejected(answer: &NodeAnswer) -> &LoopFailureDigestV1 {
    match answer {
        NodeAnswer::Rejected { digest, .. } => digest,
        NodeAnswer::Failed { error, .. } => panic!("failed: {error}"),
        _ => panic!("not rejected"),
    }
}

fn answered(answer: &NodeAnswer) -> bool {
    matches!(answer, NodeAnswer::Answered { .. })
}

fn brief(prerequisite: &str) -> String {
    format!(
        "```json\n{}\n```",
        json!({
            "title": "Order receipts",
            "stories": [{"id":"s1","title":"Receive a receipt","priority":1,"rationale":"Customers need proof.","independentTest":"Read the receipt in an empty inbox.","scenarios":[{"given":"A paid order","when":"The charge clears","then":"One receipt arrives"}]}],
            "edgeCases": [{"id":"e1","description":"The mailer is offline.","storyIds":["s1"]}],
            "successCriteria": [{"id":"m1","kind":"verifiable","description":"One receipt per charge.","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"Fewer support tickets.","storyIds":["s1"]}],
            "technicalDirection":{"developerInput":null,"recommendation":"Queue receipts.","rationale":"Handle outages.","rejectedAlternatives":["Send synchronously."]},
            "objective": "Send a receipt when an order is charged.",
            "audience": "Shop customers.",
            "behavior": "The customer gets a receipt by email after the charge.",
            "scope": "Email receipts.",
            "exclusions": "Printed receipts.",
            "decisions": ["Receipts go by email."],
            "pendingDecisions": [],
            "assumptions": [{"id": "a1", "text": "Emails are sent in English.", "reason": "No language was asked for.", "category": "ux"}],
            "suggestedPrerequisites": [{"featureId": prerequisite, "rationale": "Receipts follow the charge."}],
            "sources": []
        })
    )
}

fn plan(with_gap: bool) -> String {
    let mut criteria = vec![
        json!({"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds of the charge.", "why": "Customers want proof.", "verify": "An integration test reads the sent email."}),
    ];
    if with_gap {
        criteria.push(json!({"id": "c2", "storyIds": ["s1"], "outcome": "The receipt lists every item.", "why": "Clarity.", "verify": "A unit test."}));
    }
    format!(
        "```json\n{}\n```",
        json!({
            "criteria": criteria,
            "tasks": [{"id": "t1", "title": "Send the receipt email", "kind": "feature", "description": "Send it after the charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}],
            "foundation": false
        })
    )
}

fn prumo_review(problem: Option<(&str, &str, &str)>, caveat: Option<(&str, &str)>) -> String {
    let mut findings = Vec::new();
    if let Some((kind, target, reason)) = problem {
        findings.push(json!({
            "id": "f-problem",
            "targetKind": kind,
            "targetId": target,
            "verdict": "problem",
            "reason": reason,
            "evidenceRefs": ["brief:scope"]
        }));
    }
    if let Some((target, reason)) = caveat {
        findings.push(json!({
            "id": "f-caveat",
            "targetKind": "task",
            "targetId": target,
            "verdict": "caveat",
            "reason": reason,
            "evidenceRefs": ["brief:behavior"]
        }));
    }
    format!(
        "```json\n{}\n```",
        json!({
            "summary": if problem.is_some() {
                "The plan has a blocking defect that Compass must fix."
            } else {
                "The plan covers the brief cleanly."
            },
            "findings": findings,
            "checklist": [
                {"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Invoked after billing charge."},
                {"id": "q2", "question": "What happens on reopen, mid-flow crash, or delete?", "targetRef": "t1", "status": "ok", "fixedQuestion": "reopen_crash_delete", "note": "Idempotent receipt key prevents duplicates."},
                {"id": "q3", "question": "Who still calls or depends on anything being removed?", "targetRef": "gap:removals", "status": "ok", "fixedQuestion": "removed_callers", "note": "Nothing is removed."},
                {"id": "q4", "question": "Is every criterion concretely testable?", "targetRef": "c1", "status": "ok", "note": "Measured within 60 seconds."},
                {"id": "q5", "question": "Does the plan fit one batch without scope creep?", "targetRef": "t1", "status": "ok", "note": "Single task matching the brief."}
            ]
        })
    )
}

fn prumo_ok() -> String {
    prumo_review(None, None)
}

fn assessment(decision: Option<&str>, dependency: &str) -> String {
    let conflicts = decision
        .map(|handle| {
            vec![
                json!({"decisionRef": handle, "conflict": "It conflicts.", "severity": "advisory"}),
            ]
        })
        .unwrap_or_default();
    format!(
        "```json\n{}\n```",
        json!({
            "ice": {"impact": 4, "impactWhy": "Customers ask for it.", "confidence": 4, "confidenceWhy": "Clear scope.", "effort": 2, "effortWhy": "One email."},
            "dimensions": {"value": "Customers get proof of payment.", "alignment": "It fits the shop.", "feasibility": "The mailer exists.", "usability": "No action is needed."},
            "level": 1,
            "recommendation": "approve",
            "rationale": "Small and valuable.",
            "conflicts": conflicts,
            "dependencies": [{"featureId": dependency, "direction": "waits", "confidence": 4, "rationale": "Receipts follow the charge."}]
        })
    )
}

#[test]
fn the_journey_runs_as_one_execution_from_the_conversation_to_ready() {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Customers should get a receipt.".into(),
            },
        )
        .unwrap();
    assert_eq!(creation.step, CreationStep::Conversation);
    assert_eq!(creation.models.amber.model, "opus", "the strongest allowed");
    // Amber asks two questions at once; the developer answers one at a time.
    let amber = project.claim(AMBER);
    let context = project
        .service
        .create_feature_context(&amber)
        .unwrap()
        .unwrap();
    assert!(context.contains("Customers should get a receipt."));
    assert!(
        context.contains("Keep it native."),
        "the principles were frozen"
    );
    assert!(context.contains(&project.billing));
    project.answer(
        &amber,
        "ASK {\"prompt\": \"Email or app notification?\", \"options\": [{\"label\": \"Email\", \"recommended\": true}, {\"label\": \"App\"}]}\nASK {\"prompt\": \"Include taxes?\", \"options\": []}\n",
    );
    let question = project.pending().remove(0);
    project
        .service
        .answer_pipeline_question(&question.id, 0, Some("Email"), "q1")
        .unwrap();
    project
        .service
        .answer_pipeline_question(&question.id, 1, None, "q2")
        .unwrap();
    // The Brief names a task where a feature belongs: the host repairs it with a notice.
    let amber = project.claim(AMBER);
    assert!(answered(
        &project.answer(&amber, &brief(&project.billing_task))
    ));
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(view.step, CreationStep::Plan);
    let (brief_version, saved) = view.brief.clone().unwrap();
    assert_eq!(saved.suggested_prerequisites[0].feature_id, project.billing);
    assert!(
        view.notices
            .iter()
            .any(|notice| notice.starts_with(HOST_ADJUSTED)),
        "{:?}",
        view.notices
    );
    // A criterion without a task goes back to Compass and never becomes a card.
    let compass = project.claim(COMPASS);
    assert!(
        project
            .service
            .create_feature_context(&compass)
            .unwrap()
            .unwrap()
            .contains("The frozen Brief")
    );
    let back = project.answer(&compass, &plan(true));
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|check| check.name == "c2")
    );
    assert!(project.pending().is_empty());
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    let (plan_version, _) = view.plan.clone().unwrap();
    assert_eq!(plan_version, 1, "the rejected plan was never kept");
    assert_eq!(
        project.pending()[0].agent_id,
        COMPASS,
        "the Plan waits at its checkpoint"
    );
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            plan_version,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    project
        .service
        .answer_creation_plan(&creation.id, plan_version, None)
        .unwrap();
    // A decision the host did not deliver goes back to Sextant.
    let sextant = project.claim(SEXTANT);
    let back = project.answer(&sextant, &assessment(Some("adr-999"), &project.billing));
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|check| check.name == "conflicts")
    );
    let sextant = project.claim(SEXTANT);
    assert!(answered(
        &project.answer(&sextant, &assessment(None, &project.billing))
    ));
    assert_eq!(project.pending()[0].agent_id, SEXTANT);
    // A flagged assumption holds the approval; a recommendation never approves by itself.
    project
        .service
        .flag_creation_assumption(&creation.id, "a1", true)
        .unwrap();
    assert!(
        project
            .service
            .approve_feature_creation(&creation.id, brief_version, plan_version)
            .is_err()
    );
    let feature = crate::feature_forge::service::feature(
        &project.service.connection().unwrap(),
        &project.id,
        &creation.feature_id,
    )
    .unwrap();
    assert_eq!(feature.approved_revision, None, "nothing approved yet");
    project
        .service
        .flag_creation_assumption(&creation.id, "a1", false)
        .unwrap();
    project
        .service
        .approve_feature_creation(&creation.id, brief_version, plan_version)
        .unwrap();
    // Dependencies: a cycle is refused; nothing is written to `forge_feature_dependencies`
    // before Pronto (`N249`, `N252`).
    project
        .service
        .decide_creation_dependency(
            &creation.id,
            &project.billing,
            DependencyDirectionV1::Waits,
            true,
        )
        .unwrap();
    assert!(
        project
            .service
            .decide_creation_dependency(
                &creation.id,
                &project.billing,
                DependencyDirectionV1::Frees,
                true
            )
            .is_err()
    );
    let persisted_before_pronto: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_feature_dependencies WHERE feature_id=?1",
            [&creation.feature_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        persisted_before_pronto, 0,
        "dependencies are committed only in Pronto (N249)"
    );
    let (wave, _) = project.service.suggest_creation_wave(&creation.id).unwrap();
    project
        .service
        .choose_creation_wave(&creation.id, wave)
        .unwrap();
    let events = || -> i64 {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM domain_trigger_outbox WHERE event='feature_approved' AND subject_id=?1",
                [&creation.feature_id],
                |row| row.get(0),
            )
            .unwrap()
    };
    let created = project
        .service
        .finish_feature_creation(&creation.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(created.title, "Order receipts");
    assert_eq!(created.approved_revision, Some(created.revision));
    assert_eq!(created.brief.tasks.len(), 1);
    assert_eq!(created.brief.assumptions.len(), 1);
    assert_eq!(created.brief.assumptions[0].id, "a1");
    let origin: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT origin FROM forge_feature_dependencies WHERE feature_id=?1 AND prerequisite_id=?2",
            params![creation.feature_id, project.billing],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(origin, "agent");
    // The repaired canonical Brief (feature id, no fences) is what `pipeline_artifacts` carries,
    // and Sextant exported `"assessment"` into `pipeline_exports`.
    let brief_artifact: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT content FROM pipeline_artifacts WHERE execution_id=?1 AND artifact_type='brief'",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!brief_artifact.contains("```"), "{brief_artifact}");
    assert!(brief_artifact.contains(&project.billing));
    assert!(!brief_artifact.contains(&project.billing_task));
    let exported_count: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_exports WHERE execution_id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exported_count, 1);
    // Pronto again is idempotent: no second set of tasks, no second approval.
    project
        .service
        .finish_feature_creation(&creation.id, ReadyAction::LeaveInWave)
        .unwrap();
    let again = crate::feature_forge::service::feature(
        &project.service.connection().unwrap(),
        &project.id,
        &creation.feature_id,
    )
    .unwrap();
    assert_eq!(again.approved_revision, created.approved_revision);
    assert_eq!(events(), 0, "no pipeline listens in this project");
    let tasks: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1 AND state<>'superseded'",
            [&creation.feature_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tasks, 1);
}

#[test]
fn a_reopened_app_returns_to_the_same_question_and_an_old_answer_is_refused() {
    let project = project();
    project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Note {
                note_id: "n1".into(),
                text: "Receipts for customers.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    let context = project
        .service
        .create_feature_context(&amber)
        .unwrap()
        .unwrap();
    assert!(context.contains("The developer's note, the first answer of the conversation"));
    project.answer(
        &amber,
        "ASK {\"prompt\": \"Email?\", \"options\": []}\nASK {\"prompt\": \"Taxes?\", \"options\": []}\n",
    );
    let question = project.pending().remove(0);
    project
        .service
        .answer_pipeline_question(&question.id, 0, Some("Yes"), "r1")
        .unwrap();
    // The app closes and opens again: the same checkpoint, at the second question.
    let reopened = PersistenceService::initialize(&project.data).unwrap();
    let again = reopened.pipeline_checkpoint(&question.id).unwrap().unwrap();
    assert_eq!(again.state, "pending");
    assert_eq!(again.question.unwrap().prompt, "Taxes?");
    assert!(matches!(
        reopened
            .answer_pipeline_question(&question.id, 0, Some("Again"), "r2")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    // Nothing runs, and no file or CLI is held while it waits.
    assert!(reopened.claim_next_pipeline_node().unwrap().is_none());
}

#[test]
fn a_brief_outside_its_contract_goes_back_to_amber_with_the_field() {
    let project = project();
    project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    let back = project.answer(
        &amber,
        "```json\n{\"title\": \"Receipts\", \"surprise\": true}\n```",
    );
    let digest = rejected(&back);
    assert_eq!(digest.trigger, LoopTrigger::InvalidArtifact);
    assert!(
        digest
            .build_error
            .as_deref()
            .unwrap()
            .contains("outside its contract")
    );
    let amber = project.claim(AMBER);
    let with_secret = brief("none").replace(
        "Receipts go by email.",
        "Use the key sk-proj-abcdefghijklmnopqrstuvwxyz0123456789 to send.",
    );
    let back = project.answer(&amber, &with_secret);
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|check| check.name == "secrets")
    );
}

#[test]
fn a_developer_pipeline_for_create_feature_keeps_every_step_the_app_judges() {
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
    let project = project();
    let opus = DefaultAgentChoice {
        backend: "claude".into(),
        model: "opus".into(),
    };
    let base = create_feature_definition(&CreationModels {
        amber: opus.clone(),
        compass: opus.clone(),
        prumo: opus.clone(),
        sextant: opus,
    });
    let save = |file: &ikore_contracts::pipeline_file::PipelineFileV1, id: &str| {
        project
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project.id.clone(),
                pipeline_id: id.into(),
                yaml: serde_yaml::to_string(file).unwrap(),
                expected_sha256: None,
            })
            .unwrap()
    };
    // The default's own shape saves as the developer's replacement.
    assert!(matches!(
        save(&base, "my-create"),
        SavePipelineDefinitionOutcome::Saved { .. }
    ));
    let mut writes = base.clone();
    writes.agents[1].permissions.write_files.folders = vec!["src".into()];
    let mut commands = base.clone();
    commands.agents[0].permissions.run_commands =
        vec![ikore_contracts::pipeline_file::AllowedCommandV1 {
            executable: "git".into(),
            args: Vec::new(),
        }];
    let mut no_architecture = base.clone();
    no_architecture
        .artifact_types
        .retain(|a| a.name != "architecture_context");
    let mut no_ruptures = base.clone();
    no_ruptures
        .artifact_types
        .retain(|a| a.name != "rupture_decisions");
    let mut forged = base.clone();
    forged.links[0].artifact = Some("architecture_context".into());
    let mut no_assessment = base.clone();
    no_assessment
        .artifact_types
        .retain(|artifact| artifact.name != "assessment");
    let mut untyped_plan = base.clone();
    for link in &mut untyped_plan.links {
        if link.artifact.as_deref() == Some("plan") {
            link.artifact = None;
        }
    }
    let mut untyped_brief = base.clone();
    untyped_brief.links[0].artifact = None;
    let mut no_plan_checkpoint = base.clone();
    no_plan_checkpoint
        .agents
        .iter_mut()
        .find(|a| a.id.as_str() == COMPASS)
        .unwrap()
        .checkpoint = None;
    let mut no_final_checkpoint = base.clone();
    no_final_checkpoint
        .agents
        .iter_mut()
        .find(|a| a.id.as_str() == SEXTANT)
        .unwrap()
        .checkpoint = None;
    let mut with_input = base.clone();
    with_input.input.inputs = vec!["idea".into()];
    let mut sky_proposal_limit = base.clone();
    sky_proposal_limit.agents[0]
        .permissions
        .sky
        .as_mut()
        .unwrap()
        .proposal_limit = Some(1);
    let mut sky_star_writes = base.clone();
    sky_star_writes.agents[1]
        .permissions
        .sky
        .as_mut()
        .unwrap()
        .propose_star_kinds = vec![ikore_contracts::custom_pipeline::AgentSkyStarKind::Behavior];
    let mut sky_structure_writes = base.clone();
    sky_structure_writes
        .agents
        .iter_mut()
        .find(|a| a.id.as_str() == SEXTANT)
        .unwrap()
        .permissions
        .sky
        .as_mut()
        .unwrap()
        .structure_ops = vec![ikore_contracts::custom_pipeline::AgentSkyStructureOp::Ensure];
    let mut disconnected = base.clone();
    let mut extra_planner = disconnected.agents[1].clone();
    extra_planner.id = ikore_contracts::identity::AgentId::try_new("extra").unwrap();
    disconnected.agents.push(extra_planner);
    for link in &mut disconnected.links {
        if link.artifact.as_deref() == Some("plan") && link.to.as_str() == SEXTANT {
            link.from = ikore_contracts::identity::AgentId::try_new("extra").unwrap();
        }
    }
    disconnected
        .links
        .retain(|link| link.from.as_str() != PRUMO && link.to.as_str() != PRUMO);
    disconnected
        .agents
        .retain(|agent| agent.id.as_str() != PRUMO);
    let mut missing_export = base.clone();
    missing_export.output = None;
    let mut brief_not_entry = base.clone();
    brief_not_entry.input.delivery = vec![brief_not_entry.agents[1].id.clone()];
    for (index, (variant, code)) in [
        (
            no_architecture,
            "pipeline_file.create_feature_artifact_missing",
        ),
        (no_ruptures, "pipeline_file.create_feature_artifact_missing"),
        (
            forged,
            "pipeline_file.create_feature_architecture_authority",
        ),
        (writes, "pipeline_file.create_feature_writes"),
        (commands, "pipeline_file.create_feature_writes"),
        (
            no_assessment,
            "pipeline_file.create_feature_artifact_missing",
        ),
        (
            untyped_plan,
            "pipeline_file.create_feature_plan_link_missing",
        ),
        (
            untyped_brief,
            "pipeline_file.create_feature_brief_link_missing",
        ),
        (
            no_plan_checkpoint,
            "pipeline_file.create_feature_checkpoint_missing",
        ),
        (
            no_final_checkpoint,
            "pipeline_file.create_feature_checkpoint_missing",
        ),
        (with_input, "pipeline_file.input_unknown"),
        (
            sky_proposal_limit,
            "pipeline_file.create_feature_sky_writes",
        ),
        (sky_star_writes, "pipeline_file.create_feature_sky_writes"),
        (
            sky_structure_writes,
            "pipeline_file.create_feature_sky_writes",
        ),
        (
            disconnected,
            "pipeline_file.create_feature_links_disconnected",
        ),
        (
            missing_export,
            "pipeline_file.create_feature_assessment_export_missing",
        ),
        (
            brief_not_entry,
            "pipeline_file.create_feature_brief_not_entry",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let outcome = save(&variant, &format!("variant-{index}"));
        let SavePipelineDefinitionOutcome::Invalid { problems } = outcome else {
            panic!("variant {index} saved: {outcome:?}");
        };
        assert!(
            problems.iter().any(|problem| problem.code == code),
            "variant {index}: {problems:?}"
        );
    }
}

#[test]
fn an_approval_reaches_its_listeners_once_and_only_after_its_plan_is_published() {
    use crate::custom_pipelines::{
        AgentStep, CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, DomainEvent,
        PipelineStep, PipelineTrigger, SaveCustomPipelineRequest, StepAgent, StepOutput,
        StepTransport,
    };
    let project = project();
    project
        .service
        .save_custom_pipeline(SaveCustomPipelineRequest {
            project_id: project.id.clone(),
            pipeline_id: None,
            expected_version: None,
            name: "Feature listener".into(),
            description: String::new(),
            definition: CustomPipelineDefinitionV1 {
                schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                trigger: PipelineTrigger::DomainEvent {
                    event: DomainEvent::FeatureApproved,
                    stage: None,
                },
                steps: vec![PipelineStep::Agent(AgentStep {
                    id: "listen".into(),
                    label: "Listener".into(),
                    agent: StepAgent {
                        transport: StepTransport::Cli,
                        backend: Some("claude".into()),
                        model: Some("haiku".into()),
                        model_profile: None,
                        thinking_level: "default".into(),
                        api_route_id: None,
                    },
                    instructions: "Note the approval.".into(),
                    output: StepOutput::Text,
                    sky: None,
                })],
            },
            scope: Some("project".into()),
            parent_pipeline_id: None,
        })
        .unwrap();
    let forge = FeatureForgeService::new(project.service.clone());
    let receipts = forge
        .create(CreateFeatureRequest {
            project_id: project.id.clone(),
            request_id: "receipts".into(),
            title: "Receipts".into(),
            idea: "Send receipts.".into(),
        })
        .unwrap();
    let brief = FeatureBrief {
        objective: "Send receipts.".into(),
        audience: "Customers.".into(),
        behavior: "A receipt is sent.".into(),
        scope: "Email.".into(),
        criteria: vec![AcceptanceCriterion {
            id: "c1".into(),
            description: "Sent once.".into(),
        }],
        tasks: vec![TaskDraft {
            title: "Send it".into(),
            kind: TaskKind::Feature,
            description: "Send the receipt.".into(),
            criteria: vec![AcceptanceCriterion {
                id: "t1".into(),
                description: "Sent once.".into(),
            }],
            dependencies: Vec::new(),
            feature_id: None,
        }],
        coverage: "partial".into(),
        ..FeatureBrief::default()
    };
    let revised = forge
        .revise(&project.id, &receipts.id, receipts.revision, brief)
        .unwrap();
    forge
        .approve(&project.id, &receipts.id, revised.revision)
        .unwrap();
    let db = || project.service.connection().unwrap();
    let outbox = || -> String {
        db().query_row(
            "SELECT state FROM domain_trigger_outbox WHERE event='feature_approved' AND subject_id=?1",
            [&receipts.id],
            |row| row.get(0),
        )
        .unwrap()
    };
    // The plan file met a conflict on disk: the approval waits for the developer's decision.
    db().execute(
        "UPDATE forge_publications SET state='conflict', error='changed on disk' WHERE feature_id=?1",
        [&receipts.id],
    )
    .unwrap();
    assert_eq!(project.service.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(outbox(), "pending");
    // Once the files and the database agree again, it fires, and only once.
    db().execute(
        "UPDATE forge_publications SET state='applied', error=NULL WHERE feature_id=?1",
        [&receipts.id],
    )
    .unwrap();
    assert_eq!(project.service.dispatch_domain_triggers().unwrap(), 1);
    assert_eq!(outbox(), "dispatched");
    assert_eq!(project.service.dispatch_domain_triggers().unwrap(), 0);
}

#[test]
fn each_agent_searches_sky_only_as_far_as_its_grant_and_balance_allow() {
    use ikore_sky::search::{HostSearchContext, SearchQueryType};
    use ikore_sky::tools::state::{StepRegistration, StepStateStore};
    use ikore_sky::tools::{SkyCapability, ToolErrorCode, ToolErrorEnvelope};
    let context = |agent: &str| HostSearchContext {
        project_id: "project".into(),
        branch_ref: "main".into(),
        head_oid: "head".into(),
        execution_id: format!("pipeline-agent:e:{agent}"),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    };
    let policy = |agent: &str, grant: &ikore_contracts::custom_pipeline::AgentSkyGrantV1| {
        crate::sky_host::agent_policy::effective_sky_policy(Some(grant), &context(agent))
    };
    let amber = policy(
        AMBER,
        &crate::pipeline_files::sky_matrix::create_feature_amber_grant(),
    );
    let compass = policy(
        COMPASS,
        &crate::pipeline_files::sky_matrix::create_feature_compass_grant(),
    );
    let sextant = policy(
        SEXTANT,
        &crate::pipeline_files::sky_matrix::create_feature_sextant_grant(),
    );
    // Amber asks for a symbol: refused, outside its grant.
    assert_eq!(
        ikore_sky::tools::authorize_sky_capability(
            &amber,
            &SkyCapability::Search(SearchQueryType::Symbol)
        )
        .unwrap_err(),
        ToolErrorEnvelope::of(ToolErrorCode::TypeNotGranted)
    );
    // `feature` searches the feature's own constellation: offered once Sky knows it.
    let mut with_feature = context(SEXTANT);
    with_feature.active_feature_constellation = Some(ikore_sky::observatory::ConstellationId(
        "con_feature".to_owned(),
    ));
    let sextant_with_feature = crate::sky_host::agent_policy::effective_sky_policy(
        Some(&crate::pipeline_files::sky_matrix::create_feature_sextant_grant()),
        &with_feature,
    );
    for (policy, allowed) in [
        (&amber, SearchQueryType::Docs),
        (&compass, SearchQueryType::Symbol),
        (&compass, SearchQueryType::Path),
        (&sextant, SearchQueryType::Kind),
        (&sextant_with_feature, SearchQueryType::Feature),
    ] {
        ikore_sky::tools::authorize_sky_capability(policy, &SkyCapability::Search(allowed))
            .unwrap();
    }
    assert!(
        ikore_sky::tools::authorize_sky_capability(
            &sextant,
            &SkyCapability::Search(SearchQueryType::Path)
        )
        .is_err()
    );
    assert_eq!(
        (amber.query_limit, compass.query_limit, sextant.query_limit),
        (3, 6, 3)
    );
    assert_eq!(
        (
            amber.proposal_limit,
            compass.proposal_limit,
            sextant.proposal_limit
        ),
        (0, 0, 0),
        "the journey only reads Sky"
    );
    // Compass spends its 6 queries; the seventh, even in a later round, is refused.
    let store = StepStateStore::default();
    let key = crate::persistence_service::pipeline_engine::agent_sky_key("creation", COMPASS);
    store
        .open_step(StepRegistration::own_project(
            key.clone(),
            "project",
            compass.query_limit,
            compass.proposal_limit,
        ))
        .unwrap();
    for _ in 0..6 {
        store.reserve_queries(&key, 1, compass.query_limit).unwrap();
    }
    let round_two = crate::persistence_service::pipeline_engine::agent_sky_key("creation", COMPASS);
    store
        .open_step(StepRegistration::own_project(
            round_two.clone(),
            "project",
            compass.query_limit,
            compass.proposal_limit,
        ))
        .unwrap();
    assert_eq!(
        store
            .reserve_queries(&round_two, 1, compass.query_limit)
            .unwrap_err(),
        ToolErrorEnvelope::of(ToolErrorCode::BudgetExhausted)
    );
}

/// Drives a creation to the Assessment checkpoint, with the plan card `t1` accepted.
fn at_the_assessment(project: &Project) -> CreationView {
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    project
        .service
        .answer_creation_plan(&creation.id, 1, None)
        .unwrap();
    let sextant = project.claim(SEXTANT);
    assert!(answered(
        &project.answer(&sextant, &assessment(None, &project.billing))
    ));
    creation
}

#[test]
fn changing_the_conversation_redoes_the_plan_and_the_assessment_but_not_the_preparation() {
    let project = project();
    let creation = at_the_assessment(&project);
    let frozen = |id: &str| -> String {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT frozen_json FROM forge_creations WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
    };
    let before = frozen(&creation.id);
    assert!(
        project
            .service
            .change_feature_creation(&creation.id, CreationStep::Conversation, "  ")
            .is_err()
    );
    project
        .service
        .change_feature_creation(
            &creation.id,
            CreationStep::Conversation,
            "Receipts also go by SMS.",
        )
        .unwrap();
    assert!(project.pending().is_empty(), "the Assessment gave way");
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(view.step, CreationStep::Conversation);
    // Amber redoes the conversation with the change; the frozen preparation is the same.
    let amber = project.claim(AMBER);
    let context = project
        .service
        .create_feature_context(&amber)
        .unwrap()
        .unwrap();
    assert!(context.contains("Receipts also go by SMS."), "{context}");
    assert!(
        project
            .service
            .change_feature_creation(&creation.id, CreationStep::Plan, "Not now.")
            .is_err(),
        "an agent is working"
    );
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    assert_eq!(frozen(&creation.id), before);
    // Compass plans again; the unchanged task keeps the developer's acceptance.
    let compass = project.claim(COMPASS);
    let context = project
        .service
        .create_feature_context(&compass)
        .unwrap()
        .unwrap();
    assert!(
        !context.contains("Receipts also go by SMS."),
        "the note was Amber's"
    );
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    let decision: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT decision FROM forge_creation_cards
              WHERE creation_id=?1 AND step='plan' AND version=2 AND card='t1'",
            [&creation.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(decision, "accept");
    project
        .service
        .answer_creation_plan(&creation.id, 2, None)
        .unwrap();
    let sextant = project.claim(SEXTANT);
    assert!(answered(
        &project.answer(&sextant, &assessment(None, &project.billing))
    ));
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(view.brief.unwrap().0, 2);
    assert_eq!(view.plan.unwrap().0, 2);
}

#[test]
fn a_spent_budget_pauses_the_creation_at_its_step_until_a_little_more() {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    // The CLI reported more tokens than the creation's balance on the finishing terminal run.
    let db = project.service.connection().unwrap();
    db.execute(
        "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
             provider_id, total_tokens, quality, started_at, updated_at)
         VALUES('terminal_run', 'terminal-amber', 'u', ?1, 'cli', 'claude', ?2, 'complete',
                'now', 'now')",
        params![project.id, CREATION_BUDGET_TOKENS],
    )
    .unwrap();
    drop(db);
    assert!(answered(&project.answer_with_run(
        &amber,
        &brief(&project.billing),
        Some("terminal-amber".into())
    )));
    let status = || -> (String, Option<String>, String) {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT e.status, c.pause_reason, c.step FROM forge_creations c
                   JOIN pipeline_executions e ON e.id=c.execution_id WHERE c.id=?1",
                [&creation.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    };
    assert_eq!(
        status(),
        (
            "paused".to_owned(),
            Some("budget".to_owned()),
            "plan".to_owned()
        )
    );
    assert!(
        project
            .service
            .claim_next_pipeline_node()
            .unwrap()
            .is_none()
    );
    let feature = crate::feature_forge::service::feature(
        &project.service.connection().unwrap(),
        &project.id,
        &creation.feature_id,
    )
    .unwrap();
    assert_eq!(
        feature.approved_revision, None,
        "the feature stays arriving"
    );
    // "A little more" adds to the balance and the creation goes on from where it stopped.
    project
        .service
        .extend_creation_budget(&creation.id)
        .unwrap();
    assert_eq!(status(), ("running".to_owned(), None, "plan".to_owned()));
    project.claim(COMPASS);
}

#[test]
fn the_agents_time_counts_toward_the_balance_but_the_wait_for_the_developer_does_not() {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE forge_creations SET budget_ms=60000 WHERE id=?1",
            [&creation.id],
        )
        .unwrap();
    let paused = || -> Option<String> {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT pause_reason FROM forge_creations WHERE id=?1",
                [&creation.id],
                |row| row.get(0),
            )
            .unwrap()
    };
    // Amber runs 10s of real agent time (clock injected, zero manual SQL timestamp overrides).
    let amber = project.claim(AMBER);
    project.clock.advance(Duration::seconds(10));
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    assert_eq!(paused(), None, "10s of agent time is within the 60s budget");
    // The developer waits 3 hours before Compass runs: developer wait never spends budget.
    project.clock.advance(Duration::hours(3));
    let compass = project.claim(COMPASS);
    project.clock.advance(Duration::seconds(30));
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    assert_eq!(
        paused(),
        None,
        "40s of agent time + 3h developer wait is still within the 60s budget"
    );
    // Another 5 hours waiting at the Plan checkpoint still does not count toward the budget.
    project.clock.advance(Duration::hours(5));
    project
        .service
        .answer_creation_plan(&creation.id, 1, None)
        .unwrap();
    // Sextant works 25s -> cumulative agent time reaches 65s >= 60s -> pauses immediately on finish.
    let sextant = project.claim(SEXTANT);
    project.clock.advance(Duration::seconds(25));
    assert!(answered(
        &project.answer(&sextant, &assessment(None, &project.billing))
    ));
    assert_eq!(paused().as_deref(), Some("budget"));
    let exec_status: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT status FROM pipeline_executions WHERE id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exec_status, "paused");
}

#[test]
fn amber_enforces_three_blocking_questions_in_pass_one_and_sorts_recommended_first() {
    let project = project();
    let _creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Send order receipts.".into(),
            },
        )
        .unwrap();
    // Pass 1: 2 questions, with `recommended: true` listed second -> sorted first in view.
    let amber = project.claim(AMBER);
    project.answer(
        &amber,
        concat!(
            "ASK {\"prompt\": \"Channel?\", \"options\": [{\"label\": \"SMS\"}, {\"label\": \"Email\", \"recommended\": true}]}\n",
            "ASK {\"prompt\": \"Attach PDF?\", \"options\": []}\n",
        ),
    );
    let q1 = project.pending().remove(0);
    let opts = &q1.question.as_ref().unwrap().options;
    assert_eq!(opts[0].label, "Email");
    assert!(opts[0].recommended);
    project
        .service
        .answer_pipeline_question(&q1.id, 0, Some("Email"), "a1")
        .unwrap();
    project
        .service
        .answer_pipeline_question(&q1.id, 1, Some("No"), "a2")
        .unwrap();
    // Question 3 fits inside the pass-1 cap of 3.
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(
        &amber,
        "ASK {\"prompt\": \"Include tax breakdown?\", \"options\": []}\n"
    )));
    let q2 = project.pending().remove(0);
    project
        .service
        .answer_pipeline_question(&q2.id, 0, Some("Yes"), "a3")
        .unwrap();
    // A 4th blocking question in the same pass is refused back to Amber (`I63`).
    let amber = project.claim(AMBER);
    let back = project.answer(
        &amber,
        "ASK {\"prompt\": \"One more blocking question?\", \"options\": []}\n",
    );
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|c| c.name == "questions"),
        "4th question must be rejected"
    );
    assert!(project.pending().is_empty());
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
}

#[test]
fn brief_validates_sources_assumptions_and_principles_precedence() {
    let project = project();
    // Write a second principles file in `docs/PROJECT_AGENT.md` and verify root wins (`I1`).
    std::fs::create_dir_all(project.root.join("docs")).unwrap();
    std::fs::write(
        project.root.join("docs/PROJECT_AGENT.md"),
        "# Secondary\n\nNever read when root exists.\n",
    )
    .unwrap();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    let ctx = project
        .service
        .create_feature_context(&amber)
        .unwrap()
        .unwrap();
    assert!(ctx.contains("Keep it native."));
    assert!(!ctx.contains("Never read when root exists."));

    // Traversal and missing source files are rejected (`I64`).
    let bad_source = brief(&project.billing).replace(
        "\"sources\":[]",
        "\"sources\":[\"../escape.rs\",\"src/does_not_exist.rs\"]",
    );
    let back = project.answer(&amber, &bad_source);
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|c| c.name == "sources")
    );

    // Duplicate/empty assumption id is rejected.
    let amber = project.claim(AMBER);
    let bad_assumption =
        brief(&project.billing).replace("\"id\":\"a1\"", "\"id\":\"bad id with spaces\"");
    let back = project.answer(&amber, &bad_assumption);
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|c| c.name.starts_with("assumptions."))
    );

    // Valid workspace file source passes and reaches `feature.brief.sources` on Pronto.
    let amber = project.claim(AMBER);
    let good = brief(&project.billing).replace("\"sources\":[]", "\"sources\":[\"src/lib.rs\"]");
    assert!(answered(&project.answer(&amber, &good)));
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    project
        .service
        .answer_creation_plan(&creation.id, 1, None)
        .unwrap();
    let sextant = project.claim(SEXTANT);
    assert!(answered(
        &project.answer(&sextant, &assessment(None, &project.billing))
    ));
    project
        .service
        .approve_feature_creation(&creation.id, 1, 1)
        .unwrap();
    let (wave, _) = project.service.suggest_creation_wave(&creation.id).unwrap();
    project
        .service
        .choose_creation_wave(&creation.id, wave)
        .unwrap();
    let created = project
        .service
        .finish_feature_creation(&creation.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(created.brief.sources.len(), 1);
    assert_eq!(
        created.brief.sources[0].relative_path.as_str(),
        "src/lib.rs"
    );

    // Multi-byte UTF-8 truncation at 16 KiB never panics.
    let big = "é".repeat(12_000); // 24,000 bytes
    let (prefix, truncated) = truncate_utf8_bytes(&big, PRINCIPLES_FILE_BYTES);
    assert!(truncated);
    assert!(prefix.len() <= PRINCIPLES_FILE_BYTES);
    assert!(prefix.is_char_boundary(prefix.len()));
}

#[test]
fn multi_task_cycle_and_exhausted_loop_open_loop_exhausted_checkpoint_and_recover() {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    let cyclic_plan = format!(
        "```json\n{}\n```",
        json!({
            "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "Receipt sent within 60 seconds.", "why": "Proof.", "verify": "Test."}],
            "tasks": [
                {"id": "t1", "title": "Step one", "kind": "feature", "description": "Do step one.", "criteria": [{"id": "t1-1", "description": "Done."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t3"]},
                {"id": "t2", "title": "Step two", "kind": "feature", "description": "Do step two.", "criteria": [{"id": "t2-1", "description": "Done."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t1"]},
                {"id": "t3", "title": "Step three", "kind": "feature", "description": "Do step three.", "criteria": [{"id": "t3-1", "description": "Done."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t2"]}
            ],
            "foundation": false
        })
    );
    // Initial attempt + 2 automatic rounds exhaust the loop (`N218`).
    for round in 0..=2 {
        let compass = project.claim(COMPASS);
        let back = project.answer(&compass, &cyclic_plan);
        assert!(
            rejected(&back)
                .failed_tests
                .iter()
                .any(|c| c.message.contains("cycle")),
            "round {round} must report cycle"
        );
    }
    let exec_status: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT status FROM pipeline_executions WHERE id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        exec_status, "paused",
        "exhausted loop pauses with N218 checkpoint instead of failing"
    );
    let pending = project.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, CheckpointKind::LoopExhausted);
    // "Mais uma volta" grants an extra round and lets Compass recover cleanly.
    project
        .service
        .resolve_pipeline_checkpoint(
            &pending[0].id,
            CheckpointDecision::RequestAdjustment {
                note: "Remove the task cycle.".into(),
            },
            "more-round-1",
        )
        .unwrap();
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    assert_eq!(project.pending()[0].kind, CheckpointKind::AgentReview);
}

#[test]
fn dependencies_stay_uncommitted_until_pronto_and_preserve_human_links() {
    let project = project();
    // Create a second feature "Invoicing" with a manual (human) dependency on Billing.
    let forge = FeatureForgeService::new(project.service.clone());
    let invoicing = forge
        .create(CreateFeatureRequest {
            project_id: project.id.clone(),
            request_id: "invoicing".into(),
            title: "Invoicing".into(),
            idea: "Generate invoices.".into(),
        })
        .unwrap();
    forge
        .set_dependency(
            &project.id,
            &invoicing.id,
            &project.billing,
            Some("Manual link"),
        )
        .unwrap();

    // Creation 1: accept "frees" on Billing, then STOP -> Billing must have ZERO new dependencies.
    let c1 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c1.id, 1, 1)
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c1.id, &project.billing, DependencyDirectionV1::Frees, true)
        .unwrap();
    project.service.stop_feature_creation(&c1.id).unwrap();
    let billing_deps: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_feature_dependencies WHERE feature_id=?1",
            [&project.billing],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        billing_deps, 0,
        "stopping after accepting frees must leave Billing untouched"
    );

    // Creation 2: accept "frees" on Billing, then ARCHIVE -> still ZERO mutations on Billing.
    let c2 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c2.id, 1, 1)
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c2.id, &project.billing, DependencyDirectionV1::Frees, true)
        .unwrap();
    project
        .service
        .archive_feature_creation(&c2.id, "No longer needed.")
        .unwrap();
    let billing_deps: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_feature_dependencies WHERE feature_id=?1",
            [&project.billing],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        billing_deps, 0,
        "archiving after accepting frees must leave Billing untouched"
    );

    // Creation 3: refuse "frees", accept "waits" on Invoicing + detect transitive cycle
    // (Invoicing -> Billing exists, so creation -> Invoicing plus Billing -> creation would cycle!).
    let c3 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c3.id, 1, 1)
        .unwrap();
    project
        .service
        .decide_creation_dependency(
            &c3.id,
            &project.billing,
            DependencyDirectionV1::Frees,
            false,
        )
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c3.id, &invoicing.id, DependencyDirectionV1::Waits, true)
        .unwrap();
    // Idempotent repeat of same acceptance succeeds.
    project
        .service
        .decide_creation_dependency(&c3.id, &invoicing.id, DependencyDirectionV1::Waits, true)
        .unwrap();
    // Transitive cycle through existing manual link (c3 waits Invoicing -> waits Billing -> frees Billing = Billing waits c3) is refused!
    assert!(
        project
            .service
            .decide_creation_dependency(
                &c3.id,
                &project.billing,
                DependencyDirectionV1::Frees,
                true
            )
            .is_err()
    );
    // Add a manual link on c3 itself to verify Pronto preserves `'human'` origin.
    forge
        .set_dependency(
            &project.id,
            &c3.feature_id,
            &invoicing.id,
            Some("Hand-authored"),
        )
        .unwrap();
    let (wave, _) = project.service.suggest_creation_wave(&c3.id).unwrap();
    project.service.choose_creation_wave(&c3.id, wave).unwrap();
    project
        .service
        .finish_feature_creation(&c3.id, ReadyAction::LeaveInWave)
        .unwrap();
    let (origin, rationale): (String, String) = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT origin, rationale FROM forge_feature_dependencies WHERE feature_id=?1 AND prerequisite_id=?2",
            params![c3.feature_id, invoicing.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        origin, "human",
        "manual dependency must never be overwritten"
    );
    assert_eq!(rationale, "Hand-authored");
}

#[test]
fn wave_rule_reads_forge_project_settings_respects_prerequisites_and_ice_tie_breaks() {
    let project = project();
    let forge = FeatureForgeService::new(project.service.clone());
    // Set current wave limit to 1 via `forge_project_settings` (not `runtime_settings`).
    forge.set_wave_limit(&project.id, 1).unwrap();
    // Move Billing to Next and give it a higher ICE score (5*5/1 = 25 > 4*4/2 = 8).
    forge
        .move_to_wave(&project.id, &project.billing, Wave::Next, 0)
        .unwrap();
    {
        let db = project.service.connection().unwrap();
        let eval = FeatureEvaluation {
            impact: Some(5),
            confidence: Some(5),
            effort: Some(1),
            ..FeatureEvaluation::default()
        };
        crate::feature_forge::service::apply_evaluation(&db, &project.billing, &eval, 1).unwrap();
    }
    let c1 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c1.id, 1, 1)
        .unwrap();
    // 1 open slot in Now, but Billing in Next has higher ICE (25 > 8) -> rule sends c1 to Next!
    let (wave, by_rule) = project.service.suggest_creation_wave(&c1.id).unwrap();
    assert_eq!(wave, Wave::Next);
    assert!(by_rule, "higher-ICE competitor strictly breaks the tie");

    // Equal ICE (4*4/2 = 8 == 8) -> exact boundary tie -> cannot decide alone (`by_rule == false`).
    {
        let db = project.service.connection().unwrap();
        let eval = FeatureEvaluation {
            impact: Some(4),
            confidence: Some(4),
            effort: Some(2),
            ..FeatureEvaluation::default()
        };
        crate::feature_forge::service::apply_evaluation(&db, &project.billing, &eval, 1).unwrap();
    }
    let (wave, by_rule) = project.service.suggest_creation_wave(&c1.id).unwrap();
    assert_eq!(wave, Wave::Current);
    assert!(
        !by_rule,
        "exact ICE boundary tie requires developer decision"
    );

    // Lower ICE competitor (1*1/5) -> creation wins the contested Now slot by rule!
    {
        let db = project.service.connection().unwrap();
        let eval = FeatureEvaluation {
            impact: Some(1),
            confidence: Some(1),
            effort: Some(5),
            ..FeatureEvaluation::default()
        };
        crate::feature_forge::service::apply_evaluation(&db, &project.billing, &eval, 1).unwrap();
    }
    let (wave, by_rule) = project.service.suggest_creation_wave(&c1.id).unwrap();
    assert_eq!(wave, Wave::Current);
    assert!(by_rule, "strictly higher ICE wins contested slot by rule");

    // Accepting a prerequisite in Next forces Next even when Now has room.
    project
        .service
        .change_feature_creation(&c1.id, CreationStep::Dependencies, "Revisit dependency.")
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c1.id, &project.billing, DependencyDirectionV1::Waits, true)
        .unwrap();
    let (wave, by_rule) = project.service.suggest_creation_wave(&c1.id).unwrap();
    assert_eq!(wave, Wave::Next);
    assert!(by_rule);

    // Moving Billing to Current fills the limit (1/1), so another creation goes to Next by rule.
    forge
        .move_to_wave(&project.id, &project.billing, Wave::Current, 0)
        .unwrap();
    let (wave, by_rule) = project.service.suggest_creation_wave(&c1.id).unwrap();
    assert_eq!(wave, Wave::Next);
    assert!(by_rule, "Now limit reached forces Next by rule");
}

fn approval_listeners(project: &Project) {
    use crate::custom_pipelines::{
        AgentStep, CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, DomainEvent,
        PipelineStep, PipelineTrigger, SaveCustomPipelineRequest, StepAgent, StepOutput,
        StepTransport,
    };
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
    // Register BOTH a legacy custom_pipeline listener and a YAML pipeline_files listener on
    // `FeatureApproved`.
    project
        .service
        .save_custom_pipeline(SaveCustomPipelineRequest {
            project_id: project.id.clone(),
            pipeline_id: None,
            expected_version: None,
            name: "Custom approval listener".into(),
            description: String::new(),
            definition: CustomPipelineDefinitionV1 {
                schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                trigger: PipelineTrigger::DomainEvent {
                    event: DomainEvent::FeatureApproved,
                    stage: None,
                },
                steps: vec![PipelineStep::Agent(AgentStep {
                    id: "listen".into(),
                    label: "Listen".into(),
                    agent: StepAgent {
                        transport: StepTransport::Cli,
                        backend: Some("claude".into()),
                        model: Some("haiku".into()),
                        model_profile: None,
                        thinking_level: "default".into(),
                        api_route_id: None,
                    },
                    instructions: "Note approval.".into(),
                    output: StepOutput::Text,
                    sky: None,
                })],
            },
            scope: Some("project".into()),
            parent_pipeline_id: None,
        })
        .unwrap();
    let yaml_listener = "\
schemaVersion: 1
name: YAML approval listener
agents:
  - id: notifier
    instructions: Note approval.
    agent: {transport: cli, backend: claude, model: haiku}
input: {delivery: [notifier], trigger: {kind: domain_event, event: feature_approved}}
";
    let SavePipelineDefinitionOutcome::Saved { definition } = project
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project.id.clone(),
            pipeline_id: "yaml-approval-listener".into(),
            yaml: yaml_listener.into(),
            expected_sha256: None,
        })
        .unwrap()
    else {
        panic!("yaml listener should save");
    };
    project
        .service
        .activate_pipeline(
            &project.id,
            "yaml-approval-listener",
            definition.content_sha256.as_deref().unwrap(),
        )
        .unwrap();
}

#[test]
fn pronto_recovers_after_crash_handles_concurrency_and_holds_both_listener_types_until_applied() {
    let project = project();
    approval_listeners(&project);

    // Case 1: Disk conflict on the plan note path holds Pronto (`step = Ready`, `pause_reason`),
    // blocks BOTH listener types, and recovers cleanly once resolved!
    let c1 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c1.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c1.id).unwrap();
    project
        .service
        .choose_creation_wave(&c1.id, Wave::Next)
        .unwrap();
    // Pre-create a conflicting file at the target plan note path (revision 2).
    let plan_note_path = project.root.join(format!(
        "knowledge/obsidian/product/features/{}/revision-2.md",
        c1.feature_id
    ));
    std::fs::create_dir_all(plan_note_path.parent().unwrap()).unwrap();
    std::fs::write(&plan_note_path, "# Manual edit on disk\n").unwrap();

    let err = project
        .service
        .finish_feature_creation(&c1.id, ReadyAction::LeaveInWave)
        .unwrap_err();
    assert!(err.to_string().contains("conflict"), "{err}");
    let view = project.service.feature_creation(&c1.id).unwrap().unwrap();
    assert_eq!(view.step, CreationStep::Ready);
    assert_eq!(view.pause_reason.as_deref(), Some("publication_conflict"));
    // Neither custom_pipelines nor YAML pipeline_files listeners fire while conflicted.
    assert_eq!(project.service.dispatch_domain_triggers().unwrap(), 0);
    assert!(
        project
            .service
            .pipeline_executions(&project.id, "yaml-approval-listener")
            .unwrap()
            .is_empty()
    );
    // Simulate reopen after crash + resolving the disk conflict + concurrent recoveries.
    std::fs::remove_file(&plan_note_path).unwrap();
    let reopened = open_with_clock(&project.data, Arc::clone(&project.clock));
    FeatureForgeService::new(reopened.clone())
        .retry_plan_publications(&project.id)
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let r1 = reopened.clone();
    let r2 = reopened.clone();
    let p1 = project.id.clone();
    let p2 = project.id.clone();
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);
    let t1 = std::thread::spawn(move || {
        b1.wait();
        r1.reconcile_pending_feature_creations(&p1).unwrap()
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        r2.reconcile_pending_feature_creations(&p2).unwrap()
    });
    let _ = (t1.join().unwrap(), t2.join().unwrap());
    let view = reopened.feature_creation(&c1.id).unwrap().unwrap();
    assert_eq!(view.step, CreationStep::Done);
    assert_eq!(view.pause_reason, None);
    assert!(plan_note_path.exists());
    // Exactly 1 set of tasks, 1 outbox event, and dispatching reaches both listeners once.
    let task_count: i64 = reopened
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1 AND state<>'superseded'",
            [&c1.feature_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task_count, 1);
    // 1 custom pipeline listener + 1 YAML pipeline_files listener = 2 started executions, once.
    assert_eq!(reopened.dispatch_domain_triggers().unwrap(), 2);
    assert_eq!(reopened.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(
        reopened
            .pipeline_executions(&project.id, "yaml-approval-listener")
            .unwrap()
            .len(),
        1
    );
    // Stop the listener execution so its queued `notifier` node does not sit ahead of Case 2's
    // `amber` claim in the test helper queue.
    let listener_exec = reopened
        .pipeline_executions(&project.id, "yaml-approval-listener")
        .unwrap()
        .remove(0)
        .id;
    reopened.stop_pipeline_execution(&listener_exec).unwrap();

    // Case 2: Two concurrent `finish_feature_creation` calls on a fresh creation succeed with
    // exactly 1 approved revision, 1 task, and 1 outbox event.
    let c2 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c2.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c2.id).unwrap();
    project
        .service
        .choose_creation_wave(&c2.id, Wave::Next)
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let s1 = project.service.clone();
    let s2 = project.service.clone();
    let id1 = c2.id.clone();
    let id2 = c2.id.clone();
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);
    let t1 = std::thread::spawn(move || {
        b1.wait();
        s1.finish_feature_creation(&id1, ReadyAction::LeaveInWave)
            .unwrap()
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        s2.finish_feature_creation(&id2, ReadyAction::LeaveInWave)
            .unwrap()
    });
    let f1 = t1.join().unwrap();
    let f2 = t2.join().unwrap();
    assert_eq!(f1.approved_revision, f2.approved_revision);
    let events: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM domain_trigger_outbox WHERE event='feature_approved' AND subject_id=?1",
            [&c2.feature_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);
}

#[test]
fn implement_now_enforces_wave_prerequisites_and_enters_start_rs_once() {
    let project = project();
    let forge = FeatureForgeService::new(project.service.clone());
    // Place Billing in Current (approved, NOT done yet).
    forge
        .move_to_wave(&project.id, &project.billing, Wave::Current, 0)
        .unwrap();
    // Creation 1 in Next: ImplementNow is refused.
    let c1 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c1.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c1.id).unwrap();
    project
        .service
        .choose_creation_wave(&c1.id, Wave::Next)
        .unwrap();
    let err = project
        .service
        .finish_feature_creation(&c1.id, ReadyAction::ImplementNow)
        .unwrap_err();
    assert!(err.to_string().contains("Now"), "{err}");
    assert_eq!(
        project
            .service
            .feature_creation(&c1.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Ready,
        "failed ImplementNow keeps creation Ready, never silently Done"
    );

    // Creation 2 in Current with unfinished prerequisite Billing: ImplementNow is refused!
    let c2 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c2.id, 1, 1)
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c2.id, &project.billing, DependencyDirectionV1::Waits, true)
        .unwrap();
    project.service.suggest_creation_wave(&c2.id).unwrap();
    project
        .service
        .choose_creation_wave(&c2.id, Wave::Current)
        .unwrap();
    let err = project
        .service
        .finish_feature_creation(&c2.id, ReadyAction::ImplementNow)
        .unwrap_err();
    assert!(
        err.to_string().contains("prerequisite"),
        "unfinished prerequisite must block ImplementNow: {err}"
    );
    assert_eq!(
        project
            .service
            .feature_creation(&c2.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Ready
    );

    // Creation 3 in Current with no open prerequisites: ImplementNow enters `start.rs` and
    // creates exactly 1 pulsation once.
    let c3 = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c3.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c3.id).unwrap();
    project
        .service
        .choose_creation_wave(&c3.id, Wave::Current)
        .unwrap();
    let started = project
        .service
        .finish_feature_creation(&c3.id, ReadyAction::ImplementNow)
        .unwrap();
    assert_eq!(started.wave, Some(Wave::Current));
    assert_eq!(
        project
            .service
            .feature_creation(&c3.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Done
    );
    let pulsations = || -> i64 {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM pulsations WHERE project_id=?1",
                [&project.id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(pulsations(), 1);
    // Idempotent repeat does not start a second pulsation.
    project
        .service
        .finish_feature_creation(&c3.id, ReadyAction::ImplementNow)
        .unwrap();
    assert_eq!(pulsations(), 1);
}

#[test]
fn changing_one_dependency_recomputes_only_wave_with_zero_agent_runs_and_plan_change_reopens_completed()
 {
    let project = project();
    let forge = FeatureForgeService::new(project.service.clone());
    forge
        .move_to_wave(&project.id, &project.billing, Wave::Next, 0)
        .unwrap();
    let c = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c.id, 1, 1)
        .unwrap();
    project
        .service
        .decide_creation_dependency(&c.id, &project.billing, DependencyDirectionV1::Waits, true)
        .unwrap();
    let (wave, _) = project.service.suggest_creation_wave(&c.id).unwrap();
    assert_eq!(wave, Wave::Next);
    project.service.choose_creation_wave(&c.id, wave).unwrap();

    let runs_before: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_node_runs WHERE execution_id=?1",
            [&c.execution_id],
            |row| row.get(0),
        )
        .unwrap();

    // Change ONLY dependencies (`I71`): zero agent runs, approval kept, wave cleared.
    project
        .service
        .change_feature_creation(
            &c.id,
            CreationStep::Dependencies,
            "Receipts do not wait for Billing.",
        )
        .unwrap();
    let runs_after: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_node_runs WHERE execution_id=?1",
            [&c.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        runs_before, runs_after,
        "zero agent runs when changing Dependencies"
    );
    let view = project.service.feature_creation(&c.id).unwrap().unwrap();
    assert_eq!(view.step, CreationStep::Dependencies);
    assert_eq!(view.approved_versions, Some((1, 1)));
    assert_eq!(view.wave, None);
    project
        .service
        .decide_creation_dependency(&c.id, &project.billing, DependencyDirectionV1::Waits, false)
        .unwrap();
    let (wave2, _) = project.service.suggest_creation_wave(&c.id).unwrap();
    assert_eq!(wave2, Wave::Current);
    project.service.choose_creation_wave(&c.id, wave2).unwrap();

    // Changing Plan even after Assessment approval (when `pipeline_executions.status == 'completed'`)
    // reopens the execution, invalidates approval, and lets Compass & Sextant run again.
    project
        .service
        .change_feature_creation(&c.id, CreationStep::Plan, "Add retry task.")
        .unwrap();
    let view = project.service.feature_creation(&c.id).unwrap().unwrap();
    assert_eq!(view.step, CreationStep::Plan);
    assert_eq!(view.approved_versions, None);
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
}

#[test]
fn note_seed_persists_companion_note_feature_link_and_budget_pause_coordinates_with_checkpoints() {
    let project = project();
    // Atomic rollback check: missing Integrator CLI leaves zero orphan features (`I73`).
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "DELETE FROM cli_agent_configs WHERE project_id=?1",
            [&project.id],
        )
        .unwrap();
    let before_features: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_features WHERE project_id=?1",
            [&project.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        project
            .service
            .start_feature_creation(
                &project.id,
                CreationSeed::Text {
                    text: "Should fail atomically.".into(),
                },
            )
            .is_err()
    );
    let after_features: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_features WHERE project_id=?1",
            [&project.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        before_features, after_features,
        "no orphan feature on start error"
    );

    // Restore Integrator CLI + catalog models to test independent model selection and note links.
    {
        let db = project.service.connection().unwrap();
        db.execute(
            "INSERT INTO cli_agent_configs(project_id, agent_role, execution_mode, backend, model,
                 created_at, updated_at)
             VALUES(?1, 'integrator', 'cli_process', 'claude', 'opus', 'now', 'now')",
            [&project.id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO project_allowed_models(project_id, backend, model, updated_at)
             VALUES(?1, 'claude', 'opus', 'now'), (?1, 'claude', 'haiku', 'now')",
            [&project.id],
        )
        .unwrap();
    }
    let c1 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Note {
                note_id: "note-42".into(),
                text: "Receipt idea from note.".into(),
            },
        )
        .unwrap();
    assert_eq!(c1.seed_note_id.as_deref(), Some("note-42"));
    assert_eq!(c1.models.amber.model, "opus");
    assert_eq!(
        c1.models.sextant.model, "haiku",
        "independent lighter model"
    );
    assert_eq!(
        project
            .service
            .feature_links_for_note(&project.id, "note-42")
            .unwrap(),
        vec![c1.feature_id.clone()]
    );

    // Budget exhausted on an ASK turn pauses immediately (`I73`).
    let amber = project.claim(AMBER);
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
                 provider_id, total_tokens, quality, started_at, updated_at)
             VALUES('terminal_run', 'ask-run', 'u', ?1, 'cli', 'claude', ?2, 'complete', 'now', 'now')",
            params![project.id, CREATION_BUDGET_TOKENS],
        )
        .unwrap();
    project.answer_with_run(
        &amber,
        "ASK {\"prompt\": \"Email or SMS?\", \"options\": []}\n",
        Some("ask-run".into()),
    );
    let view = project.service.feature_creation(&c1.id).unwrap().unwrap();
    assert_eq!(view.pause_reason.as_deref(), Some("budget"));
    let q = project.pending().remove(0);
    // Order B: resolve question checkpoint FIRST -> execution MUST stay paused until budget extended!
    project
        .service
        .answer_pipeline_question(&q.id, 0, Some("Email"), "ans-1")
        .unwrap();
    assert!(
        project
            .service
            .claim_next_pipeline_node()
            .unwrap()
            .is_none(),
        "question resolution must not bypass budget pause"
    );
    project.service.extend_creation_budget(&c1.id).unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));

    // Order A: budget exhausted on Compass's Plan checkpoint -> extend budget FIRST, then approve
    // checkpoint -> Sextant runs cleanly!
    let compass = project.claim(COMPASS);
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
                 provider_id, total_tokens, quality, started_at, updated_at)
             VALUES('terminal_run', 'compass-run', 'u', ?1, 'cli', 'claude', ?2, 'complete', 'now', 'now')",
            params![project.id, CREATION_EXTRA_TOKENS],
        )
        .unwrap();
    assert!(answered(&project.answer_with_run(
        &compass,
        &plan(false),
        Some("compass-run".into())
    )));
    assert_eq!(
        project
            .service
            .feature_creation(&c1.id)
            .unwrap()
            .unwrap()
            .pause_reason
            .as_deref(),
        Some("budget")
    );
    project.service.extend_creation_budget(&c1.id).unwrap();
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo, &prumo_ok())));
    assert!(
        project
            .service
            .claim_next_pipeline_node()
            .unwrap()
            .is_none(),
        "Plan checkpoint still holds Sextant until developer approves"
    );
    project
        .service
        .answer_creation_plan(&c1.id, 1, None)
        .unwrap();
    let sextant = project.claim(SEXTANT);
    // Operational CLI failure records pause_reason in Arriving (`I73`).
    project
        .service
        .finish_pipeline_node(
            &sextant,
            NodeAnswer::Failed {
                error: "CLI crashed unexpectedly.".into(),
                terminal_run_id: None,
            },
            false,
        )
        .unwrap();
    project.service.disk_finished(&sextant.slot_token).unwrap();
    let paused_view = project.service.feature_creation(&c1.id).unwrap().unwrap();
    assert!(paused_view.pause_reason.is_some());
    let feat = crate::feature_forge::service::feature(
        &project.service.connection().unwrap(),
        &project.id,
        &c1.feature_id,
    )
    .unwrap();
    assert_eq!(feat.approved_revision, None);
}

#[test]
fn wave_and_cycle_checks_handle_63_features_and_433_tasks() {
    let project = project();
    let forge = FeatureForgeService::new(project.service.clone());
    // Seed 62 additional features (63 total with Billing) and 432 additional tasks (433 total).
    let mut feature_ids = vec![project.billing.clone()];
    for i in 0..62 {
        let f = forge
            .create(CreateFeatureRequest {
                project_id: project.id.clone(),
                request_id: format!("scale-feat-{i}"),
                title: format!("Feature {i:02}"),
                idea: format!("Scale test feature {i}."),
            })
            .unwrap();
        let task_count = if i < 60 { 7 } else { 6 }; // 60*7 + 2*6 = 432 + 1 (Billing) = 433 tasks
        let tasks = (0..task_count)
            .map(|t| TaskDraft {
                title: format!("F{i:02} task {t}"),
                kind: TaskKind::Feature,
                description: format!("Implement F{i:02} task {t}."),
                criteria: vec![AcceptanceCriterion {
                    id: format!("t{t}-1"),
                    description: "Passes test.".into(),
                }],
                dependencies: Vec::new(),
                feature_id: None,
            })
            .collect();
        let brief = FeatureBrief {
            objective: format!("Objective {i}."),
            audience: "Developers.".into(),
            behavior: format!("Behavior {i}."),
            scope: format!("Scope {i}."),
            exclusions: "None.".into(),
            criteria: vec![AcceptanceCriterion {
                id: "c1".into(),
                description: "Delivered.".into(),
            }],
            tasks,
            coverage: "partial".into(),
            ..FeatureBrief::default()
        };
        let rev = forge.revise(&project.id, &f.id, f.revision, brief).unwrap();
        forge.approve(&project.id, &f.id, rev.revision).unwrap();
        let wave = if i < 2 {
            Wave::Current
        } else if i < 25 {
            Wave::Next
        } else {
            Wave::Horizon
        };
        forge
            .move_to_wave(&project.id, &f.id, wave, i as i64)
            .unwrap();
        if i > 0 {
            let db = project.service.connection().unwrap();
            crate::feature_forge::service::upsert_dependency(
                &db,
                &f.id,
                &feature_ids[i],
                "Chain dependency",
                DependencyOrigin::Agent,
            )
            .unwrap();
        }
        feature_ids.push(f.id);
    }
    let (feat_count, task_count): (i64, i64) = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT (SELECT count(*) FROM forge_features WHERE project_id=?1),
                    (SELECT count(*) FROM work_tasks WHERE project_id=?1)",
            [&project.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(feat_count, 63);
    assert_eq!(task_count, 433);

    // Run creation through dependencies + deep transitive cycle check + wave suggestion.
    let c = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c.id, 1, 1)
        .unwrap();
    // Creation waits on the tail of the 62-feature chain (valid DAG).
    let tail = feature_ids.last().unwrap();
    let head = &feature_ids[1];
    project
        .service
        .decide_creation_dependency(&c.id, tail, DependencyDirectionV1::Waits, true)
        .unwrap();
    // Adding `frees` on head would close a 62-hop cycle (c -> tail -> ... -> head -> c): refused!
    assert!(
        project
            .service
            .decide_creation_dependency(&c.id, head, DependencyDirectionV1::Frees, true)
            .is_err()
    );
    // Tail is in Horizon -> wave rule places creation in Horizon by rule.
    let (wave, by_rule) = project.service.suggest_creation_wave(&c.id).unwrap();
    assert_eq!(wave, Wave::Horizon);
    assert!(by_rule);
}

#[test]
fn adversarial_guards_cover_security_state_machines_loops_and_starvation() {
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
    let project = project();
    // C5: Secret inside PROJECT_AGENT.md is redacted before freezing into `frozen_json`.
    std::fs::write(
        project.root.join("PROJECT_AGENT.md"),
        "# Principles\n\nNever hardcode sk-proj-abcdefghijklmnopqrstuvwxyz0123456789 in code.\n",
    )
    .unwrap();
    let c1 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "First parallel draft.".into(),
            },
        )
        .unwrap();
    let frozen_json: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT frozen_json FROM forge_creations WHERE id=?1",
            [&c1.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        !frozen_json.contains("sk-proj-abcdefghijklmnopqrstuvwxyz0123456789"),
        "secret in PROJECT_AGENT.md must be redacted before freezing"
    );

    // H1: A second simultaneous draft in Arriving starts in `running` (Parallel), never starved.
    let c2 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Second parallel draft.".into(),
            },
        )
        .unwrap();
    for exec_id in [&c1.execution_id, &c2.execution_id] {
        let status: String = project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT status FROM pipeline_executions WHERE id=?1",
                [exec_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "running", "parallel creations must not starve");
    }
    project.service.stop_feature_creation(&c2.id).unwrap();

    // H3: 4 ASK lines in a SINGLE turn are rejected instead of silently truncated.
    let amber = project.claim(AMBER);
    let four_questions = concat!(
        "ASK {\"prompt\": \"Q1?\", \"options\": []}\n",
        "ASK {\"prompt\": \"Q2?\", \"options\": []}\n",
        "ASK {\"prompt\": \"Q3?\", \"options\": []}\n",
        "ASK {\"prompt\": \"Q4?\", \"options\": []}\n",
    );
    let back = project.answer(&amber, four_questions);
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|c| c.name == "questions"),
        "4 ASK lines in one turn must be rejected"
    );

    // M1: Answering Question 0 of a 2-question batch updates `host_tree_json` to Question 1.
    let amber = project.claim(AMBER);
    project.answer(
        &amber,
        "ASK {\"prompt\": \"First prompt?\", \"options\": []}\nASK {\"prompt\": \"Second prompt?\", \"options\": []}\n",
    );
    let q = project.pending().remove(0);
    project
        .service
        .answer_pipeline_question(&q.id, 0, Some("A1"), "m1-q0")
        .unwrap();
    let updated = project.service.pipeline_checkpoint(&q.id).unwrap().unwrap();
    let tree_json = serde_json::to_string(&updated.host_tree).unwrap();
    assert!(
        tree_json.contains("Second prompt?"),
        "host_tree must advance to Question 1: {tree_json}"
    );
    assert!(!tree_json.contains("First prompt?"));
    project
        .service
        .answer_pipeline_question(&q.id, 1, Some("A2"), "m1-q1")
        .unwrap();

    // M7: Raw JSON Brief containing triple backticks inside prose parses cleanly without fences.
    let amber = project.claim(AMBER);
    let raw_with_backticks = json!({
        "title": "Order receipts",
        "stories": [{"id":"s1","title":"Receive a receipt","priority":1,"rationale":"Customers need proof.","independentTest":"Read the receipt in an empty inbox.","scenarios":[{"given":"A paid order","when":"The charge clears","then":"One receipt arrives"}]}],
        "edgeCases": [{"id":"e1","description":"The mailer is offline.","storyIds":["s1"]}],
        "successCriteria": [{"id":"m1","kind":"verifiable","description":"One receipt per charge.","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"Fewer support tickets.","storyIds":["s1"]}],
        "technicalDirection":{"developerInput":null,"recommendation":"Queue receipts.","rationale":"Handle outages.","rejectedAlternatives":["Send synchronously."]},
        "objective": "Send a receipt formatted as ```text\\nTotal: 10\\n``` after charging.",
        "audience": "Shop customers.",
        "behavior": "The customer receives an email receipt.",
        "scope": "Email receipts.",
        "exclusions": "Printed receipts.",
        "decisions": ["Receipts go by email."],
        "pendingDecisions": [],
        "assumptions": [{"id": "a1", "text": "Emails are sent in English.", "reason": "No language specified.", "category": "ux"}],
        "suggestedPrerequisites": [],
        "sources": []
    })
    .to_string();
    assert!(answered(&project.answer(&amber, &raw_with_backticks)));

    // H8: `suggest_creation_wave` before approval and `decide_creation_card` on Dependencies are refused.
    assert!(project.service.suggest_creation_wave(&c1.id).is_err());
    assert!(
        project
            .service
            .decide_creation_card(
                &c1.id,
                CreationStep::Dependencies,
                1,
                "waits:x",
                CardDecision::Accept,
                None
            )
            .is_err()
    );

    // C4 + H6: Exhaust Compass's loop, verify invalid `EditAndApprove` is refused, valid JSON
    // settles cleanly, and "Mudar" resets `pipeline_node_loops` + prunes removed flagged assumptions (H2).
    project
        .service
        .flag_creation_assumption(&c1.id, "a1", true)
        .unwrap();
    for _ in 0..=2 {
        let compass = project.claim(COMPASS);
        let _ = project.answer(&compass, &plan(true));
    }
    let exhausted = project.pending().remove(0);
    assert_eq!(exhausted.kind, CheckpointKind::LoopExhausted);
    assert!(matches!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &exhausted.id,
                CheckpointDecision::EditAndApprove {
                    output: "not valid json".into()
                },
                "edit-invalid"
            )
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    assert!(matches!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &exhausted.id,
                CheckpointDecision::EditAndApprove {
                    output: plan(false)
                },
                "edit-valid"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    ));
    let fmt: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT format FROM pipeline_artifacts WHERE execution_id=?1 AND artifact_type='plan' ORDER BY created_at DESC LIMIT 1",
            [&c1.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fmt, "json");

    // H2 + H6: "Mudar" on Conversation while Brief v2 removes assumption `a1` prunes the flag!
    project
        .service
        .change_feature_creation(
            &c1.id,
            CreationStep::Conversation,
            "Resolve a1 into a decision.",
        )
        .unwrap();
    let amber = project.claim(AMBER);
    let brief_without_a1 = json!({
        "title": "Order receipts",
        "stories": [{"id":"s1","title":"Receive a receipt","priority":1,"rationale":"Customers need proof.","independentTest":"Read the receipt in an empty inbox.","scenarios":[{"given":"A paid order","when":"The charge clears","then":"One receipt arrives"}]}],
        "edgeCases": [{"id":"e1","description":"The mailer is offline.","storyIds":["s1"]}],
        "successCriteria": [{"id":"m1","kind":"verifiable","description":"One receipt per charge.","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"Fewer support tickets.","storyIds":["s1"]}],
        "technicalDirection":{"developerInput":null,"recommendation":"Queue receipts.","rationale":"Handle outages.","rejectedAlternatives":["Send synchronously."]},
        "objective": "Send a receipt when an order is charged.",
        "audience": "Shop customers.",
        "behavior": "The customer gets a receipt by email.",
        "scope": "Email receipts.",
        "exclusions": "Printed receipts.",
        "decisions": ["Emails are always sent in English."],
        "pendingDecisions": [],
        "assumptions": [],
        "suggestedPrerequisites": [],
        "sources": []
    })
    .to_string();
    assert!(answered(&project.answer(&amber, &brief_without_a1)));
    let flags_left: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM forge_creation_assumption_flags WHERE creation_id=?1",
            [&c1.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(flags_left, 0, "resolved assumption flag must be pruned");

    // H4: `resume_pipeline_execution` refuses a budget-paused creation.
    let compass = project.claim(COMPASS);
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
                 provider_id, total_tokens, quality, started_at, updated_at)
             VALUES('terminal_run', 'h4-run', 'u', ?1, 'cli', 'claude', ?2, 'complete', 'now', 'now')",
            params![project.id, CREATION_BUDGET_TOKENS],
        )
        .unwrap();
    assert!(answered(&project.answer_with_run(
        &compass,
        &plan(false),
        Some("h4-run".into())
    )));
    assert!(
        project
            .service
            .resume_pipeline_execution(&c1.execution_id)
            .is_err(),
        "resume_pipeline_execution must not bypass budget pause"
    );

    // M5: `validate_create_feature_contract` forbids calls, internet, external_mcp, and non-Brief ask_developer.
    let opus = DefaultAgentChoice {
        backend: "claude".into(),
        model: "opus".into(),
    };
    let base = create_feature_definition(&CreationModels {
        amber: opus.clone(),
        compass: opus.clone(),
        prumo: opus.clone(),
        sextant: opus,
    });
    let mut with_internet = base.clone();
    with_internet.agents[0].permissions.internet = true;
    let mut with_non_brief_ask = base.clone();
    with_non_brief_ask.agents[1].permissions.ask_developer = true;
    for (idx, (variant, expected_code)) in [
        (with_internet, "pipeline_file.create_feature_writes"),
        (
            with_non_brief_ask,
            "pipeline_file.create_feature_ask_developer_forbidden",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let outcome = project
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project.id.clone(),
                pipeline_id: format!("m5-{idx}"),
                yaml: serde_yaml::to_string(&variant).unwrap(),
                expected_sha256: None,
            })
            .unwrap();
        let SavePipelineDefinitionOutcome::Invalid { problems } = outcome else {
            panic!("variant {idx} should be invalid: {outcome:?}");
        };
        assert!(
            problems.iter().any(|p| p.code == expected_code),
            "variant {idx}: {problems:?}"
        );
    }

    // H7: 33 conflicted `FeatureApproved` outbox rows do NOT starve a subsequent `NoteCaptured` event.
    let note_yaml = "\
schemaVersion: 1
name: Note observer
agents:
  - id: reader
    instructions: Read note.
    agent: {transport: cli, backend: claude, model: haiku}
input: {delivery: [reader], trigger: {kind: domain_event, event: note_captured}}
";
    let SavePipelineDefinitionOutcome::Saved { definition } = project
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project.id.clone(),
            pipeline_id: "note-observer".into(),
            yaml: note_yaml.into(),
            expected_sha256: None,
        })
        .unwrap()
    else {
        panic!("note observer should save");
    };
    project
        .service
        .activate_pipeline(
            &project.id,
            "note-observer",
            definition.content_sha256.as_deref().unwrap(),
        )
        .unwrap();
    {
        let db = project.service.connection().unwrap();
        // Force Billing's publication into conflict and seed 33 pending FeatureApproved outbox rows.
        db.execute(
            "UPDATE forge_publications SET state='conflict', error='blocked' WHERE feature_id=?1",
            [&project.billing],
        )
        .unwrap();
        for i in 0..33 {
            db.execute(
                "INSERT INTO domain_trigger_outbox(id, project_id, event, stage, subject_id, payload_json, state, created_at)
                 VALUES(?1, ?2, 'feature_approved', NULL, ?3, ?4, 'pending', ?5)",
                params![
                    format!("blocked-approval-{i:02}"),
                    project.id,
                    project.billing,
                    json!({"kind": "domain_event", "event": "feature_approved", "featureId": project.billing, "revision": 2}).to_string(),
                    format!("2020-01-01T00:00:{i:02}Z")
                ],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO domain_trigger_outbox(id, project_id, event, stage, subject_id, payload_json, state, created_at)
             VALUES('note-after-33', ?1, 'note_captured', NULL, 'n99', '{\"kind\":\"domain_event\",\"event\":\"note_captured\",\"noteId\":\"n99\"}', 'pending', '2020-01-01T00:01:00Z')",
            [&project.id],
        )
        .unwrap();
    }
    assert_eq!(project.service.dispatch_domain_triggers().unwrap(), 1);
    assert_eq!(
        project
            .service
            .pipeline_executions(&project.id, "note-observer")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn prumo_qualifies_known_bad_plans_enforces_n309_and_feeds_caveats_to_card_why() {
    let project = project();
    // Allow both opus and haiku so Prumo receives an independent cheaper model than Compass (`N255`).
    project
        .service
        .connection()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO project_allowed_models(project_id, backend, model, updated_at)
             VALUES('{id}', 'claude', 'opus', 'now'), ('{id}', 'claude', 'haiku', 'now');",
            id = project.id
        ))
        .unwrap();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Send order receipts (secret-raw-conversation-phrase-987).".into(),
            },
        )
        .unwrap();
    assert_eq!(creation.models.compass.model, "opus");
    assert_eq!(
        creation.models.prumo.model, "haiku",
        "Prumo uses a cheaper independent model when allowed (N255)"
    );
    assert_ne!(creation.models.prumo, creation.models.compass);

    // Amber delivers the Brief.
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));

    // Bad plan 1: vague criterion ("fast" without a measure).
    let vague_plan = json!({
        "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is fast.", "why": "UX.", "verify": "Check."}],
        "tasks": [{"id": "t1", "title": "Send receipt email", "kind": "feature", "description": "Send after charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []}],
        "foundation": false
    })
    .to_string();
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &vague_plan)));

    // Prumo runs in its own independent session: sees host vague warning & Brief/Plan, NEVER raw
    // conversation text (`N14`, `N250`) — verify BOTH `create_feature_context` AND full CLI
    // `node_context` (`H1`).
    let prumo = project.claim(PRUMO);
    let prumo_ctx = project
        .service
        .create_feature_context(&prumo)
        .unwrap()
        .unwrap();
    assert!(
        !prumo_ctx.contains("secret-raw-conversation-phrase-987"),
        "Prumo must never see Amber's raw conversation"
    );
    let full_prumo_prompt = project.service.node_context(&prumo).unwrap();
    assert!(
        !full_prumo_prompt
            .user
            .contains("secret-raw-conversation-phrase-987"),
        "H1: raw seed must never leak into Prumo's actual CLI prompt: {}",
        full_prumo_prompt.user
    );
    assert!(
        prumo_ctx.contains("\"fast\" without a measure"),
        "Prumo receives host consistency check report: {prumo_ctx}"
    );

    // Contract enforcement: Prumo omitting one of the 3 fixed N309 questions is rejected back to Prumo.
    let missing_n309 = json!({
        "summary": "Looks fine.",
        "findings": [],
        "checklist": [
            {"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Billing."},
            {"id": "q2", "question": "What happens on reopen, mid-flow crash, or delete?", "targetRef": "t1", "status": "ok", "fixedQuestion": "reopen_crash_delete", "note": "Idempotent."},
            {"id": "q3", "question": "Extra question 1?", "targetRef": "c1", "status": "ok", "note": "Ok."},
            {"id": "q4", "question": "Extra question 2?", "targetRef": "t1", "status": "ok", "note": "Ok."},
            {"id": "q5", "question": "Extra question 3?", "targetRef": "gap:scope", "status": "ok", "note": "Ok."}
        ]
    })
    .to_string();
    let bad_prumo = project.answer(&prumo, &missing_n309);
    assert!(
        rejected(&bad_prumo)
            .failed_tests
            .iter()
            .any(|c| c.message.contains("removed_callers")),
        "missing N309 fixed question must be rejected back to Prumo"
    );

    // Prumo rejects the vague criterion back to Compass carrying ONLY Prumo's opinion (`N214`, `N215`).
    let prumo = project.claim(PRUMO);
    let reject_vague = prumo_review(
        Some((
            "criterion",
            "c1",
            "Criterion c1 uses vague wording 'fast' without a measurable threshold.",
        )),
        None,
    );
    assert!(answered(&project.answer(&prumo, &reject_vague)));
    assert!(
        project.pending().is_empty(),
        "Plan checkpoint must NOT open while Prumo rejects"
    );

    // Compass receives ONLY Prumo's opinion in its return-round digest (`N215`).
    let compass = project.claim(COMPASS);
    let digest_back = crate::persistence_service::pipeline_loops::round_of(
        &project.service.connection().unwrap(),
        &compass.node_run_id,
    )
    .unwrap()
    .expect("Compass must receive Prumo's return-round digest");
    assert_eq!(digest_back.trigger, LoopTrigger::ReviewerRejected);
    let opinion = digest_back.reviewer_opinion.unwrap();
    assert!(opinion.contains("vague wording 'fast'"));
    assert!(!opinion.contains("secret-raw-conversation-phrase-987"));

    // Bad plan 2: out-of-scope task (Brief excludes printed receipts!).
    let out_of_scope_plan = json!({
        "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds.", "why": "Proof.", "verify": "Test."}],
        "tasks": [
            {"id": "t1", "title": "Send receipt email", "kind": "feature", "description": "Send after charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []},
            {"id": "t2", "title": "Print thermal paper receipt", "kind": "feature", "description": "Print paper copies.", "criteria": [{"id": "t2-1", "description": "Prints."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []}
        ],
        "foundation": false
    })
    .to_string();
    assert!(answered(&project.answer(&compass, &out_of_scope_plan)));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(
        &prumo,
        &prumo_review(
            Some((
                "task",
                "t2",
                "Task t2 prints paper receipts, which is explicitly excluded by the Brief."
            )),
            None
        )
    )));

    // Compass now delivers the valid control plan -> Prumo approves with a caveat feeding card `"why"`.
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(
        &prumo,
        &prumo_review(
            None,
            Some((
                "t1",
                "Keep receipt delivery idempotent across relay timeouts."
            ))
        )
    )));
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(project.pending()[0].agent_id, COMPASS);
    assert_eq!(
        view.plan_card_why.get("t1").map(Vec::as_slice),
        Some(&["Keep receipt delivery idempotent across relay timeouts.".to_owned()][..])
    );

    // Bad plans 3 & 4: greenfield without foundation + over-batch plan visibility in Prumo's context.
    let gf_dir = tempfile::tempdir().unwrap();
    let gf_root = gf_dir.path().join("empty_repo");
    std::fs::create_dir_all(&gf_root).unwrap();
    let gf_project = project
        .service
        .create_project(CreateProjectRequest {
            workspace_path: gf_root.to_string_lossy().into_owned(),
            name: Some("Greenfield".into()),
        })
        .unwrap()
        .project
        .id;
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO cli_agent_configs(project_id, agent_role, execution_mode, backend, model, created_at, updated_at)
             VALUES(?1, 'integrator', 'cli_process', 'claude', 'opus', 'now', 'now')",
            [&gf_project],
        )
        .unwrap();
    // Shrink batch context limit so an over-batch plan triggers the host batch-fit warning.
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO runtime_settings(key, value, updated_at)
             VALUES('runtime.context_chars_limit', '1200', 'now')",
            [],
        )
        .unwrap();
    let gf_creation = project
        .service
        .start_feature_creation(
            &gf_project,
            CreationSeed::Text {
                text: "Start a brand new order app.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    let overbatch_no_foundation = json!({
        "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "Orders are stored within 50 ms.", "why": "Core.", "verify": "Integration test."}],
        "tasks": [
            {"id": "t1", "title": "Build full order engine", "kind": "feature", "description": "Implement complete order engine. ".repeat(120), "criteria": [{"id": "t1-1", "description": "Works."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []}
        ],
        "foundation": false
    })
    .to_string();
    let compass = project.claim(COMPASS);
    assert!(answered(
        &project.answer(&compass, &overbatch_no_foundation)
    ));
    let prumo = project.claim(PRUMO);
    let gf_ctx = project
        .service
        .create_feature_context(&prumo)
        .unwrap()
        .unwrap();
    assert!(
        gf_ctx.contains("Greenfield (no application code yet)"),
        "Prumo receives greenfield warning: {gf_ctx}"
    );
    assert!(
        gf_ctx.contains("does not fit one batch"),
        "Prumo receives host over-batch warning: {gf_ctx}"
    );
    assert!(answered(&project.answer(
        &prumo,
        &prumo_review(
            Some((
                "gap",
                "foundation",
                "Greenfield project has no foundation tasks and exceeds one batch."
            )),
            None
        )
    )));
    // Compass gets scheduled for return round after Prumo flags greenfield + over-batch.
    assert_eq!(
        project.claim(COMPASS).execution_id,
        gf_creation.execution_id
    );
}

#[test]
fn prumo_two_auto_rounds_pause_proceed_with_warnings_never_bypasses_host_criticals_and_i9_flag_blocks()
 {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Send order receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));

    // Initial attempt + 2 automatic rounds (`N217`) rejected by Prumo -> pauses (`N218`).
    for round in 0..=2 {
        let compass = project.claim(COMPASS);
        assert!(answered(&project.answer(&compass, &plan(false))));
        let prumo = project.claim(PRUMO);
        assert!(answered(&project.answer(
            &prumo,
            &prumo_review(
                Some((
                    "task",
                    "t1",
                    &format!("Round {round}: missing relay timeout edge case.")
                )),
                None
            )
        )));
    }
    let paused = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(paused.pause_reason.as_deref(), Some("loop_exhausted"));
    let exhausted = project.pending().remove(0);
    assert_eq!(exhausted.kind, CheckpointKind::LoopExhausted);

    // 1) "Mais uma volta" (`MoreRound`) runs Compass again carrying Prumo's opinion, then Prumo reviews again.
    let more = project
        .service
        .resolve_loop_exhausted(
            &creation.execution_id,
            COMPASS,
            ikore_contracts::loop_contract::LoopExhaustedAction::MoreRound,
            "prumo-more-round",
            None,
        )
        .unwrap();
    assert_eq!(
        more,
        crate::persistence_service::pipeline_loops::LoopActionOutcome::Applied
    );
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    let prumo = project.claim(PRUMO);
    assert!(answered(&project.answer(
        &prumo,
        &prumo_review(
            Some(("task", "t1", "Still missing relay timeout backoff.")),
            None
        )
    )));
    assert_eq!(project.pending()[0].kind, CheckpointKind::LoopExhausted);
    // C2: `answer_creation_plan` must refuse while Compass is paused at `LoopExhausted`.
    assert!(
        project
            .service
            .answer_creation_plan(&creation.id, 4, None)
            .is_err(),
        "answer_creation_plan must never match or resolve a LoopExhausted checkpoint"
    );

    // 2) "Seguir com os avisos" (`proceed_creation_plan_with_warnings`): opens Plan checkpoint K1
    // with Prumo's warning preserved on `t1`, NEVER skipping K1, Sextant, M6, or human approval!
    let proceeded = project
        .service
        .proceed_creation_plan_with_warnings(&creation.id, "proceed-warnings-1")
        .unwrap();
    assert_eq!(
        proceeded,
        crate::persistence_service::pipeline_loops::LoopActionOutcome::Applied
    );
    // H5 (`I37`): replaying the same `command_id` returns `Duplicate`, never `Refused`.
    assert!(matches!(
        project
            .service
            .proceed_creation_plan_with_warnings(&creation.id, "proceed-warnings-1")
            .unwrap(),
        crate::persistence_service::pipeline_loops::LoopActionOutcome::Duplicate { .. }
    ));
    let plan_cp = project.pending().remove(0);
    assert_eq!(plan_cp.kind, CheckpointKind::AgentReview);
    assert_eq!(plan_cp.agent_id, COMPASS);
    assert!(
        project
            .service
            .claim_next_pipeline_node()
            .unwrap()
            .is_none(),
        "Sextant must wait for Plan checkpoint K1 even after Proceed with warnings"
    );
    let view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert!(
        view.plan_card_why
            .get("t1")
            .is_some_and(|lines| lines.iter().any(|l| l.contains("timeout backoff"))),
        "Prumo warnings remain visible on the Plan card: {:?}",
        view.plan_card_why
    );
    let plan_v = view.plan.as_ref().unwrap().0;

    // Flag an `I9` checklist item: unreviewed warns without blocking, flagged blocks approval until resolved!
    project
        .service
        .flag_creation_checklist_item(&creation.id, plan_v, "q2", true, None)
        .unwrap();
    project
        .service
        .answer_creation_plan(&creation.id, plan_v, None)
        .unwrap();

    // Also verify `EditAndApprove` on Sextant persists cleanly into `V105` `pipeline_exports`.
    for _ in 0..=2 {
        let sextant = project.claim(SEXTANT);
        let _ = project.answer(&sextant, &assessment(Some("adr-999"), &project.billing));
    }
    let sextant_exhausted = project.pending().remove(0);
    assert_eq!(sextant_exhausted.kind, CheckpointKind::LoopExhausted);
    assert_eq!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &sextant_exhausted.id,
                CheckpointDecision::EditAndApprove {
                    output: assessment(None, &project.billing)
                },
                "sextant-edit-approve"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    let export_count: i64 = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_exports WHERE execution_id=?1 AND agent_id='sextant'",
            [&creation.execution_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(export_count, 1);

    // Approval must be blocked while `I9` checklist item `q2` is flagged, and `CreationView`
    // exposes `checklist_flags` (`L2`).
    let flagged_view = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(flagged_view.checklist_flags.get("q2"), Some(&(true, None)));
    let err = project
        .service
        .approve_feature_creation(&creation.id, 1, plan_v)
        .unwrap_err();
    assert!(
        err.to_string().contains("quality checklist item"),
        "flagged I9 item must block approval: {err}"
    );
    // C4: Resolving the flag lets `approve_feature_creation` succeed cleanly on Sextant's K2
    // checkpoint opened by `EditAndApprove`!
    project
        .service
        .flag_creation_checklist_item(
            &creation.id,
            plan_v,
            "q2",
            false,
            Some("Covered by idempotent key"),
        )
        .unwrap();
    project
        .service
        .approve_feature_creation(&creation.id, 1, plan_v)
        .unwrap();
    assert_eq!(
        project
            .service
            .feature_creation(&creation.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Dependencies
    );

    // 3) Host critical (`I5`) exhaustion MUST refuse "Seguir com os avisos" (`I66`, `N218`) —
    // even when an earlier valid Plan v1 exists before "Ask for another plan" — and "Parar" stops cleanly.
    let c2 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Second creation with host critical.".into(),
            },
        )
        .unwrap();
    let amber2 = project.claim(AMBER);
    assert!(answered(&project.answer(&amber2, &brief(&project.billing))));
    let compass2_v1 = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass2_v1, &plan(false))));
    let prumo2_v1 = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo2_v1, &prumo_ok())));
    project
        .service
        .answer_creation_plan(&c2.id, 1, Some("Add a second criterion."))
        .unwrap();
    for _ in 0..=2 {
        let compass2 = project.claim(COMPASS);
        let _ = project.answer(&compass2, &plan(true)); // missing criterion link -> host critical I5
    }
    let refused = project
        .service
        .proceed_creation_plan_with_warnings(&c2.id, "try-bypass-critical")
        .unwrap();
    assert!(
        matches!(
            refused,
            crate::persistence_service::pipeline_loops::LoopActionOutcome::Refused { .. }
        ),
        "Proceed with warnings must NEVER bypass host critical I5: {refused:?}"
    );
    let stopped = project
        .service
        .resolve_loop_exhausted(
            &c2.execution_id,
            COMPASS,
            ikore_contracts::loop_contract::LoopExhaustedAction::Stop,
            "prumo-stop",
            None,
        )
        .unwrap();
    assert_eq!(
        stopped,
        crate::persistence_service::pipeline_loops::LoopActionOutcome::Applied
    );
    assert_eq!(
        project
            .service
            .feature_creation(&c2.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Stopped
    );
}

#[test]
fn ask_for_another_plan_sends_only_unsent_pertinent_card_notes_keeps_plan_v1_intact_and_reruns_prumo()
 {
    let project = project();
    let creation = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Multi-task order receipts.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));

    let plan_v1 = json!({
        "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 60 seconds.", "why": "Proof.", "verify": "Integration test."}],
        "tasks": [
            {"id": "t1", "title": "Format email template", "kind": "feature", "description": "Render receipt text.", "criteria": [{"id": "t1-1", "description": "Rendered."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []},
            {"id": "t2", "title": "Deliver receipt email", "kind": "feature", "description": "Call mail relay.", "criteria": [{"id": "t2-1", "description": "Delivered."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t1"]},
            {"id": "t3", "title": "Send extra analytics ping", "kind": "improvement", "description": "Track open rate.", "criteria": [{"id": "t3-1", "description": "Pinged."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t2"]}
        ],
        "foundation": false
    })
    .to_string();
    let compass1 = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass1, &plan_v1)));
    let prumo1 = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo1, &prumo_ok())));

    // Developer accepts t1, adjusts t2, refuses t3, and adds a general note (`N121`).
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            1,
            "t2",
            CardDecision::Adjust,
            Some("Add bounded retry on relay timeout."),
        )
        .unwrap();
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            1,
            "t3",
            CardDecision::Refuse,
            Some("Drop analytics ping completely."),
        )
        .unwrap();
    project
        .service
        .answer_creation_plan(&creation.id, 1, Some("Keep everything inside one batch."))
        .unwrap();

    // Compass run 2 receives ONLY pertinent notes (t2, t3) + general note — NEVER accepted t1!
    let compass2 = project.claim(COMPASS);
    let (_, guidance_v2) = crate::persistence_service::pipeline_checkpoints::guidance_for(
        &project.service.connection().unwrap(),
        &creation.execution_id,
        COMPASS,
        compass2.run_index,
    )
    .unwrap()
    .expect("Compass must receive N121 card notes");
    assert!(guidance_v2.contains("Keep everything inside one batch."));
    assert!(guidance_v2.contains("Add bounded retry on relay timeout."));
    assert!(guidance_v2.contains("Drop analytics ping completely."));
    assert!(
        !guidance_v2.contains("`t1`"),
        "accepted card t1 must not be sent: {guidance_v2}"
    );

    let plan_v2 = json!({
        "criteria": [{"id": "c1", "storyIds": ["s1"], "outcome": "A receipt email is sent within 30 seconds.", "why": "Proof.", "verify": "Integration test."}],
        "tasks": [
            {"id": "t1", "title": "Format email template", "kind": "feature", "description": "Render receipt text.", "criteria": [{"id": "t1-1", "description": "Rendered."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": []},
            {"id": "t2", "title": "Deliver receipt email with retry", "kind": "feature", "description": "Call mail relay with bounded retry.", "criteria": [{"id": "t2-1", "description": "Delivered once."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t1"]},
            {"id": "t3", "title": "Send extra analytics ping", "kind": "improvement", "description": "Track open rate.", "criteria": [{"id": "t3-1", "description": "Pinged."}], "storyIds": ["s1"], "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks": ["c1"], "dependsOn": ["t2"]}
        ],
        "foundation": false
    })
    .to_string();
    assert!(answered(&project.answer(&compass2, &plan_v2)));
    // Plan v1 stays intact in history while v2 becomes latest (`I66`).
    let v1_saved = project
        .service
        .creation_plan_version(&creation.id, 1)
        .unwrap()
        .expect("Plan v1 must stay intact");
    assert_eq!(v1_saved.tasks[1].title, "Deliver receipt email");
    assert!(
        project.pending().is_empty(),
        "Plan v2 must pass through Prumo again before Plan checkpoint opens"
    );

    // Prumo reviews Plan v2 in a fresh run before Plan v2 checkpoint opens!
    let prumo2 = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo2, &prumo_ok())));
    assert_eq!(project.pending()[0].agent_id, COMPASS);
    let view_v2 = project
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(view_v2.plan_versions, vec![1, 2]);
    assert_eq!(
        project
            .service
            .creation_plan_reviews(&creation.id, 2)
            .unwrap()
            .len(),
        1
    );

    // On Plan v2: t3's note is unchanged (already delivered), t2's note is edited -> asking for
    // Plan v3 must send ONLY the newly edited t2 note, NOT repeat unchanged t3 (`N121`).
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            2,
            "t3",
            CardDecision::Refuse,
            Some("Drop analytics ping completely."),
        )
        .unwrap();
    project
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            2,
            "t2",
            CardDecision::Adjust,
            Some("Use exponential backoff capped at 10s."),
        )
        .unwrap();
    project
        .service
        .answer_creation_plan(&creation.id, 2, None)
        .unwrap();
    let compass3 = project.claim(COMPASS);
    let (_, guidance_v3) = crate::persistence_service::pipeline_checkpoints::guidance_for(
        &project.service.connection().unwrap(),
        &creation.execution_id,
        COMPASS,
        compass3.run_index,
    )
    .unwrap()
    .expect("Compass must receive edited note");
    assert!(guidance_v3.contains("Use exponential backoff capped at 10s."));
    assert!(
        !guidance_v3.contains("Drop analytics ping completely."),
        "unchanged already-sent card note must not be resent (N121): {guidance_v3}"
    );
}

#[test]
fn prumo_adversarial_guards_cover_c1_c4_h2_h4_h6_m1_m2_m4_m6_and_l1_l2() {
    let project = project();

    // C3: Custom CreateFeature pipeline with unwired plan reviewer (`dummy -> compass` without
    // `dummy -> sextant`) is refused by `validate_create_feature_contract`.
    let opus = DefaultAgentChoice {
        backend: "claude".into(),
        model: "opus".into(),
    };
    let mut unwired = create_feature_definition(&CreationModels {
        amber: opus.clone(),
        compass: opus.clone(),
        prumo: opus.clone(),
        sextant: opus,
    });
    unwired
        .links
        .retain(|l| !(l.from.as_str() == PRUMO && l.to.as_str() == SEXTANT));
    let codes: Vec<String> = unwired.validate().into_iter().map(|v| v.code).collect();
    assert!(
        codes.contains(&"pipeline_file.create_feature_plan_reviewer_unwired".to_owned()),
        "unwired plan reviewer must be rejected: {codes:?}"
    );

    // L1: duplicate fixed_question & cross-set id collision rejected by `PlanReviewV1::validate`.
    let dup_review = json!({
        "summary": "Review.",
        "findings": [{"id": "q1", "targetKind": "task", "targetId": "t1", "verdict": "ok", "reason": "Ok.", "evidenceRefs": []}],
        "checklist": [
            {"id": "q1", "question": "Q1?", "targetRef": "c1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Ok."},
            {"id": "q2", "question": "Q2?", "targetRef": "t1", "status": "ok", "fixedQuestion": "product_entry_point", "note": "Dup."},
            {"id": "q3", "question": "Q3?", "targetRef": "t1", "status": "ok", "fixedQuestion": "reopen_crash_delete", "note": "Ok."},
            {"id": "q4", "question": "Q4?", "targetRef": "gap:removals", "status": "ok", "fixedQuestion": "removed_callers", "note": "Ok."},
            {"id": "q5", "question": "Q5?", "targetRef": "c1", "status": "ok", "note": "Ok."}
        ]
    });
    let parsed_review: PlanReviewV1 = serde_json::from_value(dup_review).unwrap();
    let parsed_plan: FeaturePlanV1 = parse_json_answer(&plan(false)).unwrap();
    let errs = parsed_review.validate(&parsed_plan);
    assert!(errs.iter().any(|e| e.contains("duplicated")), "{errs:?}");
    assert!(errs.iter().any(|e| e.contains("collides")), "{errs:?}");

    // C1: Prumo itself exhausts its loop -> EditAndApprove with a "problem" review routes Compass
    // back without running Sextant; EditAndApprove with an "ok" review opens K1 without skipping it!
    let c1 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Prumo edit-and-approve flow.".into(),
            },
        )
        .unwrap();
    let amber = project.claim(AMBER);
    assert!(answered(&project.answer(&amber, &brief(&project.billing))));
    let compass = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass, &plan(false))));
    for _ in 0..=2 {
        let prumo = project.claim(PRUMO);
        let _ = project.answer(&prumo, "not valid review json");
    }
    let prumo_exhausted = project.pending().remove(0);
    assert_eq!(prumo_exhausted.agent_id, PRUMO);
    assert_eq!(prumo_exhausted.kind, CheckpointKind::LoopExhausted);
    assert_eq!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &prumo_exhausted.id,
                CheckpointDecision::EditAndApprove {
                    output: prumo_review(Some(("task", "t1", "Edited problem finding.")), None),
                },
                "c1-prumo-edit-problem"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    // Compass runs again (not Sextant!) and carries the edited review opinion (`C1`).
    let compass_retry = project.claim(COMPASS);
    // H4 (`N299`): Compass contests `f-problem` on its reviewer-rejected round!
    let contested_answer = format!(
        "{}\nCONTEST f-problem: Already handled by idempotent receipt store.",
        plan(false)
    );
    assert!(answered(&project.answer(&compass_retry, &contested_answer)));
    let prumo2 = project.claim(PRUMO);
    assert!(answered(&project.answer(
        &prumo2,
        &prumo_review(Some(("task", "t1", "Edited problem finding.")), None)
    )));
    // Disagreement pauses for developer WITHOUT spending Compass's remaining auto round, and sets pause_reason!
    let contested_view = project.service.feature_creation(&c1.id).unwrap().unwrap();
    assert!(
        contested_view
            .pause_reason
            .as_deref()
            .is_some_and(|r| r.contains("contested")),
        "H4: contested pause must set pause_reason: {:?}",
        contested_view.pause_reason
    );

    // M2 + M1: Advance clock 2 hours while developer thinks, then EditAndApprove Compass with a
    // MODIFIED Plan -> original `finished_at` preserved (zero budget wait billing, M1) AND Prumo
    // stays waiting to review the edited Plan instead of attaching stale v1 rejection (M2)!
    project.clock.advance(Duration::hours(2));
    let compass_cp = project.pending().remove(0);
    let edited_plan = plan(false).replace("within 60 seconds", "within 45 seconds");
    assert_eq!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &compass_cp.id,
                CheckpointDecision::EditAndApprove {
                    output: edited_plan,
                },
                "m2-compass-edit-modified"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    // Prumo MUST run on the newly edited Plan before K1 opens (`M2`)!
    let prumo_for_edit = project.claim(PRUMO);
    assert_eq!(
        project
            .service
            .feature_creation(&c1.id)
            .unwrap()
            .unwrap()
            .pause_reason,
        None,
        "M1: 2h human wait before EditAndApprove must not trigger budget pause"
    );
    // Exhaust Prumo again and resolve Prumo's EditAndApprove with an OK review -> K1 opens cleanly (`C1`).
    for i in 0..=2 {
        let p = if i == 0 {
            prumo_for_edit.clone()
        } else {
            project.claim(PRUMO)
        };
        let _ = project.answer(&p, "bad json");
    }
    let prumo_ex2 = project.pending().remove(0);
    assert_eq!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &prumo_ex2.id,
                CheckpointDecision::EditAndApprove { output: prumo_ok() },
                "c1-prumo-edit-ok"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    let k1 = project.pending().remove(0);
    assert_eq!(k1.agent_id, COMPASS, "C1: OK Prumo edit opens K1");
    assert_eq!(k1.kind, CheckpointKind::AgentReview);

    // H2: Generic `resolve_pipeline_checkpoint(..., RequestAdjustment)` on K1 re-queues BOTH
    // Compass AND Prumo so Sextant cannot bypass Prumo on the revised Plan!
    assert_eq!(
        project
            .service
            .resolve_pipeline_checkpoint(
                &k1.id,
                CheckpointDecision::RequestAdjustment {
                    note: "Generic checkpoint adjustment.".into(),
                },
                "h2-generic-adjust"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    let compass_adj = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass_adj, &plan(false))));
    assert!(
        project.pending().is_empty(),
        "H2: K1 must wait for Prumo to re-review"
    );
    let prumo_adj = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo_adj, &prumo_ok())));
    assert_eq!(project.pending()[0].agent_id, COMPASS);

    // M4: Accepting a card clears its N121 delivery digest, and `Mudar` clears all digests.
    let v_now = project
        .service
        .feature_creation(&c1.id)
        .unwrap()
        .unwrap()
        .plan
        .unwrap()
        .0;
    project
        .service
        .decide_creation_card(
            &c1.id,
            CreationStep::Plan,
            v_now,
            "t1",
            CardDecision::Adjust,
            Some("Keep retries idempotent."),
        )
        .unwrap();
    project
        .service
        .answer_creation_plan(&c1.id, v_now, None)
        .unwrap();
    let compass_n = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass_n, &plan(false))));
    let prumo_n = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo_n, &prumo_ok())));
    // Mudar on Plan clears card delivery digests (`M4`).
    project
        .service
        .change_feature_creation(&c1.id, CreationStep::Plan, "Redo plan cleanly.")
        .unwrap();
    let compass_m = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass_m, &plan(false))));
    let prumo_m = project.claim(PRUMO);
    assert!(answered(&project.answer(&prumo_m, &prumo_ok())));
    let v_after = project
        .service
        .feature_creation(&c1.id)
        .unwrap()
        .unwrap()
        .plan
        .unwrap()
        .0;
    project
        .service
        .decide_creation_card(
            &c1.id,
            CreationStep::Plan,
            v_after,
            "t1",
            CardDecision::Adjust,
            Some("Keep retries idempotent."),
        )
        .unwrap();
    // Same note text now succeeds cleanly after Mudar (`M4`)!
    project
        .service
        .answer_creation_plan(&c1.id, v_after, None)
        .unwrap();

    // H6: Stopping a creation while Prumo is running ensures `settle_plan_review` never resurrects
    // `step` from `stopped` back to `plan`.
    let compass_stop = project.claim(COMPASS);
    assert!(answered(&project.answer(&compass_stop, &plan(false))));
    let prumo_in_flight = project.claim(PRUMO);
    project.service.stop_feature_creation(&c1.id).unwrap();
    let _ = project.answer(&prumo_in_flight, &prumo_ok());
    assert_eq!(
        project
            .service
            .feature_creation(&c1.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Stopped,
        "H6: finishing agent must never resurrect stopped creation"
    );

    // M6 + C2 + L2: Simultaneous budget exhaustion + Sextant LoopExhausted restores
    // `pause_reason = 'loop_exhausted'` on `extend_creation_budget`, refuses `approve_feature_creation`
    // while Sextant is exhausted (`C2`), and rejects `plan_version = 0` with Validation (`L2`).
    let c2 = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "M6 and C2 verification.".into(),
            },
        )
        .unwrap();
    assert!(
        project
            .service
            .flag_creation_checklist_item(&c2.id, 0, "q1", false, None)
            .is_err(),
        "L2: plan_version = 0 must return Validation error"
    );
    let a2 = project.claim(AMBER);
    assert!(answered(&project.answer(&a2, &brief(&project.billing))));
    let co2 = project.claim(COMPASS);
    assert!(answered(&project.answer(&co2, &plan(false))));
    let pr2 = project.claim(PRUMO);
    assert!(answered(&project.answer(&pr2, &prumo_ok())));
    project
        .service
        .answer_creation_plan(&c2.id, 1, None)
        .unwrap();
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
                 provider_id, total_tokens, quality, started_at, updated_at)
             VALUES('terminal_run', 'm6-sex-run', 'u', ?1, 'cli', 'claude', ?2, 'complete', 'now', 'now')",
            params![project.id, CREATION_BUDGET_TOKENS],
        )
        .unwrap();
    for i in 0..=2 {
        let s = project.claim(SEXTANT);
        let run_id = (i == 2).then(|| "m6-sex-run".to_owned());
        let _ = project.answer_with_run(&s, &assessment(Some("adr-999"), &project.billing), run_id);
    }
    // Budget pause recorded while Sextant is ALSO loop_exhausted.
    assert_eq!(
        project
            .service
            .feature_creation(&c2.id)
            .unwrap()
            .unwrap()
            .pause_reason
            .as_deref(),
        Some("budget")
    );
    // C2: approving while Sextant is exhausted MUST fail.
    assert!(
        project
            .service
            .approve_feature_creation(&c2.id, 1, 1)
            .is_err()
    );
    // M6: extending budget restores `pause_reason = 'loop_exhausted'` since Sextant's loop is still exhausted.
    project.service.extend_creation_budget(&c2.id).unwrap();
    assert_eq!(
        project
            .service
            .feature_creation(&c2.id)
            .unwrap()
            .unwrap()
            .pause_reason
            .as_deref(),
        Some("loop_exhausted")
    );
}

#[test]
fn implement_now_recovers_after_crash_between_start_and_done_marking() {
    let project = project();
    let c = at_the_assessment(&project);
    project
        .service
        .approve_feature_creation(&c.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c.id).unwrap();
    project
        .service
        .choose_creation_wave(&c.id, Wave::Current)
        .unwrap();

    // Simulate a crash right after Phase 4 (`approve_and_start` committed the pulsation and
    // `forge_commands` row) and before Phase 5 sets `forge_creations.step = 'done'`.
    {
        let db = project.service.connection().unwrap();
        db.execute_batch(
            "CREATE TRIGGER crash_before_done
             BEFORE UPDATE OF step ON forge_creations
             WHEN NEW.step = 'done'
             BEGIN
                 SELECT RAISE(ABORT, 'simulated crash between Phase 4 and Phase 5');
             END;",
        )
        .unwrap();
    }
    assert!(
        project
            .service
            .finish_feature_creation(&c.id, ReadyAction::ImplementNow)
            .is_err(),
        "crash trigger must abort Phase 5"
    );
    assert_eq!(
        project
            .service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Ready,
        "creation remains Ready when Phase 5 crashes"
    );
    let pulsations = || -> i64 {
        project
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM pulsations WHERE project_id=?1",
                [&project.id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(pulsations(), 1, "Phase 4 already committed the pulsation");

    {
        let db = project.service.connection().unwrap();
        db.execute_batch("DROP TRIGGER crash_before_done").unwrap();
    }

    // Recovery must recognize the recorded `forge_commands` replay instead of being blocked by
    // `preview_approve_and_start` seeing `state = 'executing'`, and finalize `step = 'done'`.
    let recovered = project
        .service
        .reconcile_pending_feature_creations(&project.id)
        .unwrap();
    assert_eq!(
        recovered, 1,
        "reconciler must complete the stranded creation"
    );
    assert_eq!(
        project
            .service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Done
    );
    assert_eq!(
        pulsations(),
        1,
        "recovery must not launch a second pulsation"
    );
}

#[path = "create_feature_story_tests.rs"]
mod story_tests;

#[path = "create_feature_architecture_tests.rs"]
mod architecture_tests;

#[path = "create_feature_sources_tests.rs"]
mod sources_tests;

#[path = "create_feature_hints_tests.rs"]
mod hints_tests;

#[path = "create_feature_reading_tests.rs"]
mod reading_tests;
