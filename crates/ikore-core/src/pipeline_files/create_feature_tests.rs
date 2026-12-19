#![allow(
    clippy::unwrap_used,
    reason = "Creation tests drive a temporary project and the journey's agents by hand."
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::json;

use super::*;
use crate::feature_forge::{CreateFeatureRequest, FeatureForgeService};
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
        json!({"id": "c1", "outcome": "A receipt email is sent within 60 seconds of the charge.", "why": "Customers want proof.", "verify": "An integration test reads the sent email."}),
    ];
    if with_gap {
        criteria.push(json!({"id": "c2", "outcome": "The receipt lists every item.", "why": "Clarity.", "verify": "A unit test."}));
    }
    format!(
        "```json\n{}\n```",
        json!({
            "criteria": criteria,
            "tasks": [{"id": "t1", "title": "Send the receipt email", "kind": "feature", "description": "Send it after the charge.", "criteria": [{"id": "t1-1", "description": "Sent once."}], "criterionLinks": ["c1"], "destinationHint": "src/receipts.rs", "dependsOn": []}],
            "foundation": false
        })
    )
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
    let mut no_assessment = base.clone();
    no_assessment
        .artifact_types
        .retain(|artifact| artifact.name != "assessment");
    let mut untyped_plan = base.clone();
    untyped_plan.links[1].artifact = None;
    let mut untyped_brief = base.clone();
    untyped_brief.links[0].artifact = None;
    let mut no_plan_checkpoint = base.clone();
    no_plan_checkpoint.agents[1].checkpoint = None;
    let mut no_final_checkpoint = base.clone();
    no_final_checkpoint.agents[2].checkpoint = None;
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
    sky_structure_writes.agents[2]
        .permissions
        .sky
        .as_mut()
        .unwrap()
        .structure_ops = vec![ikore_contracts::custom_pipeline::AgentSkyStructureOp::Ensure];
    let mut disconnected = base.clone();
    disconnected.agents.push(disconnected.agents[1].clone());
    disconnected.agents[3].id = ikore_contracts::identity::AgentId::try_new("extra").unwrap();
    disconnected.links[1].from = ikore_contracts::identity::AgentId::try_new("extra").unwrap();
    let mut missing_export = base.clone();
    missing_export.output = None;
    let mut brief_not_entry = base.clone();
    brief_not_entry.input.delivery = vec![brief_not_entry.agents[1].id.clone()];
    for (index, (variant, code)) in [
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
            "criteria": [{"id": "c1", "outcome": "Receipt sent within 60 seconds.", "why": "Proof.", "verify": "Test."}],
            "tasks": [
                {"id": "t1", "title": "Step one", "kind": "feature", "description": "Do step one.", "criteria": [{"id": "t1-1", "description": "Done."}], "criterionLinks": ["c1"], "dependsOn": ["t3"]},
                {"id": "t2", "title": "Step two", "kind": "feature", "description": "Do step two.", "criteria": [{"id": "t2-1", "description": "Done."}], "criterionLinks": ["c1"], "dependsOn": ["t1"]},
                {"id": "t3", "title": "Step three", "kind": "feature", "description": "Do step three.", "criteria": [{"id": "t3-1", "description": "Done."}], "criterionLinks": ["c1"], "dependsOn": ["t2"]}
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

#[test]
fn pronto_recovers_after_crash_handles_concurrency_and_holds_both_listener_types_until_applied() {
    use crate::custom_pipelines::{
        AgentStep, CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, DomainEvent,
        PipelineStep, PipelineTrigger, SaveCustomPipelineRequest, StepAgent, StepOutput,
        StepTransport,
    };
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
    let project = project();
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
