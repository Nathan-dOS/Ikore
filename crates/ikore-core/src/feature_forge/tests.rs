use super::*;
use crate::feature_forge::AcceptanceCriterion;
use crate::feature_forge::ApproveAndStartRequest;
use crate::feature_forge::CreateFeatureRequest;
use crate::feature_forge::CreateTasksRequest;
use crate::feature_forge::FeatureAgentResponse;
use crate::feature_forge::FeatureAgentRuntime;
use crate::feature_forge::FeatureBrief;
use crate::feature_forge::FeatureForgeService;
use crate::feature_forge::FeatureTurn;
use crate::feature_forge::ForgeNavigation;
use crate::feature_forge::TaskDraft;
use crate::feature_forge::TaskKind;
use crate::feature_forge::TaskService;
use crate::feature_forge::TurnFailureKind;
use crate::feature_forge::TurnKind;
use crate::feature_forge::apply_approval;
use crate::feature_forge::canonical_response_schema;
use crate::feature_forge::dependency_analysis_schema;
use crate::feature_forge::failure_actions;
use crate::feature_forge::pipeline;
use crate::feature_forge::response_schema;
use crate::feature_forge::response_schema_for_backend;
use crate::feature_forge::triage_analysis_schema;
use crate::feature_forge::validate_task;
use crate::feature_forge::{AnswerFeatureQuestionsRequest, FeatureQuestionAnswer};
use crate::orchestration::{ContentSha256, RelativeSourcePath, SourceRevision};
use crate::persistence_service::AgentRuntimeConfig;
use crate::persistence_service::ApplyHitlDecisionRequest;
use crate::persistence_service::EnsureProjectForWorkspaceRequest;
use crate::persistence_service::HitlDecision;
use crate::persistence_service::ListPulsationsRequest;
use crate::persistence_service::StageExecutionResult;
use serde_json::json;
use std::sync::Arc;

#[path = "assumptions_tests.rs"]
mod assumptions_tests;

struct Fixture {
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    service: PersistenceService,
    project: String,
}
impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project = service
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: workspace.path().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        Self {
            _data: data,
            workspace,
            service,
            project,
        }
    }
    fn tasks(&self) -> TaskService {
        TaskService::new(self.service.clone())
    }
    fn forge(&self) -> FeatureForgeService {
        FeatureForgeService::new(self.service.clone())
    }
    fn add(&self, name: &str) -> WorkTask {
        self.tasks()
            .create(CreateTasksRequest {
                project_id: self.project.clone(),
                request_id: id(),
                tasks: vec![draft(name)],
            })
            .unwrap()
            .remove(0)
    }
    fn feature(&self, name: &str) -> Feature {
        let feature = self
            .forge()
            .create(CreateFeatureRequest {
                project_id: self.project.clone(),
                request_id: id(),
                title: name.into(),
                idea: format!("Add {name} with explicit acceptance criteria"),
            })
            .unwrap();
        let brief = FeatureBrief {
            objective: format!("Deliver {name}"),
            audience: "Project developers".into(),
            behavior: "Validate input and display observable results".into(),
            scope: "Bounded validated workflow".into(),
            criteria: vec![criterion()],
            tasks: vec![draft(name)],
            coverage: "unavailable".into(),
            ..Default::default()
        };
        self.forge()
            .revise(&self.project, &feature.id, feature.revision, brief)
            .unwrap()
    }
    fn approved(&self, name: &str) -> Feature {
        let f = self.feature(name);
        self.forge()
            .approve(&self.project, &f.id, f.revision)
            .unwrap();
        self.forge()
            .move_to_wave(&self.project, &f.id, Wave::Current, 0)
            .unwrap()
    }
    fn dispatch(&self, tasks: &[WorkTask]) -> CreatePulsationFromTasksRequest {
        CreatePulsationFromTasksRequest {
            project_id: self.project.clone(),
            request_id: id(),
            title: "Validate the selected acceptance criteria".into(),
            tasks: tasks
                .iter()
                .map(|t| TaskSelection {
                    task_id: t.id.clone(),
                    expected_revision: t.revision,
                    manual_path_hint: None,
                })
                .collect(),
        }
    }
}
fn criterion() -> AcceptanceCriterion {
    AcceptanceCriterion {
        id: "ac-1".into(),
        description: "Reject invalid input and preserve valid results".into(),
    }
}

#[test]
fn approve_and_start_preview_is_read_only_and_covers_wave_capacity() {
    let fixture = Fixture::new();
    fixture.forge().set_wave_limit(&fixture.project, 1).unwrap();
    fixture.approved("Occupied wave");
    let feature = fixture.feature("Preview only");
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id.clone(),
        expected_revision: feature.revision,
        request_id: "preview-only".into(),
    };
    let db = fixture.service.connection().unwrap();
    let before = db.total_changes();
    let preview = fixture.forge().preview_approve_and_start(&request).unwrap();
    assert!(!preview.approved);
    assert!(preview.blockers.iter().any(|b| b.code == "wave_capacity"));
    assert_eq!(db.total_changes(), before);
    assert_eq!(fixture.tasks().list(&fixture.project).unwrap().len(), 1);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_commands WHERE kind='approve_and_start'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn approve_and_start_never_plans_a_newer_revision_after_freezing_its_selection() {
    for newer_already_current in [false, true] {
        let fixture = Fixture::new();
        let feature = fixture.feature("Original revision");
        let forge = fixture.forge();
        let request = ApproveAndStartRequest {
            project_id: fixture.project.clone(),
            feature_id: feature.id.clone(),
            expected_revision: feature.revision,
            request_id: format!("revision-race-{newer_already_current}"),
        };
        let mut newer_snapshot = None;
        let result = forge
            .approve_and_start_after_selection(request, || {
                let mut brief = feature.brief.clone();
                brief.objective = "Deliver the newer independently approved scope".into();
                brief.tasks[0].title = "Newer revision task".into();
                let newer = forge
                    .revise(&fixture.project, &feature.id, feature.revision, brief)
                    .unwrap();
                forge
                    .approve(&fixture.project, &newer.id, newer.revision)
                    .unwrap();
                if newer_already_current {
                    forge
                        .move_to_wave(&fixture.project, &newer.id, Wave::Current, 9)
                        .unwrap();
                }
                newer_snapshot = Some((
                    forge.get(&fixture.project, &newer.id).unwrap(),
                    fixture.tasks().list(&fixture.project).unwrap(),
                ));
            })
            .unwrap();
        assert!(
            result.approved,
            "the original revision was approved before the race"
        );
        assert!(
            !result.planned,
            "a newer revision's wave must not count as this request's planning"
        );
        assert!(result.pulsation_id.is_none());
        assert!(
            result
                .blockers
                .iter()
                .any(|blocker| blocker.code == "stale_revision"),
            "{:?}",
            result.blockers
        );
        let (newer, tasks) = newer_snapshot.unwrap();
        assert_eq!(forge.get(&fixture.project, &newer.id).unwrap(), newer);
        assert_eq!(fixture.tasks().list(&fixture.project).unwrap(), tasks);
        assert!(
            fixture
                .service
                .list_pulsations(ListPulsationsRequest {
                    project_id: fixture.project.clone()
                })
                .unwrap()
                .pulsations
                .is_empty()
        );
    }
}

#[test]
fn dispatch_preflight_reads_routes_and_connections_from_its_transaction() {
    let fixture = Fixture::new();
    let mut db = fixture.service.connection().unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("DELETE FROM provider_route_targets WHERE route_id='legacy-default' AND connection_id='legacy-anthropic'",[]).unwrap();
    tx.execute("UPDATE provider_connections SET provider_id='gemini',display_name='Transaction Gemini',default_model='gemini-2.5-flash-lite' WHERE id='legacy-openai'",[]).unwrap();
    let issues = fixture
        .service
        .stage_preflight(&tx, &fixture.project)
        .unwrap();
    let message = crate::orchestration::stage_preflight::blocking_message(&issues)
        .expect("the same snapshot sees the incompatible provider/model");
    assert!(message.contains("Transaction Gemini"), "{message}");
    assert!(message.contains("gpt-4.1-mini"), "{message}");
    tx.rollback().unwrap();
    let db = fixture.service.connection().unwrap();
    assert!(
        crate::orchestration::stage_preflight::blocking_message(
            &fixture
                .service
                .stage_preflight(&db, &fixture.project)
                .unwrap()
        )
        .is_none()
    );
}

#[test]
fn start_preview_does_not_block_a_worker_waiting_to_commit() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fixture = Fixture::new();
    let feature = fixture.feature("Concurrent preview");
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id,
        expected_revision: feature.revision,
        request_id: "concurrent-preview".into(),
    };
    let writer = fixture.service.connection().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut writes = 0u32;
            while !stop.load(Ordering::Relaxed) {
                if writer.execute("INSERT INTO runtime_settings(key,value,updated_at) VALUES('test.preview_writer',?1,'now') ON CONFLICT(key) DO UPDATE SET value=excluded.value",[writes]).is_ok() {writes += 1;}
            }
            writes
        })
    };
    let results = (0..20)
        .map(|_| {
            let started = std::time::Instant::now();
            let result = fixture.forge().preview_approve_and_start(&request);
            (result, started.elapsed())
        })
        .collect::<Vec<_>>();
    stop.store(true, Ordering::Relaxed);
    assert!(thread.join().unwrap() > 0, "the concurrent writer ran");
    for (result, elapsed) in results {
        let preview = result.unwrap();
        assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
        assert!(
            elapsed < std::time::Duration::from_secs(4),
            "preview stalled for {elapsed:?}"
        );
    }
}

#[test]
fn approve_and_start_preserves_approval_and_resumes_the_same_request_after_wave_failure() {
    let fixture = Fixture::new();
    fixture.forge().set_wave_limit(&fixture.project, 1).unwrap();
    fixture.approved("Occupied wave");
    let feature = fixture.feature("Pending start");
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id.clone(),
        expected_revision: feature.revision,
        request_id: "resume-start".into(),
    };
    let blocked = fixture.forge().approve_and_start(request.clone()).unwrap();
    assert!(blocked.approved);
    assert!(!blocked.planned);
    assert!(blocked.pulsation_id.is_none());
    assert!(blocked.blockers.iter().any(|b| b.code == "wave_capacity"));
    fixture.forge().set_wave_limit(&fixture.project, 2).unwrap();
    let started = fixture.forge().approve_and_start(request.clone()).unwrap();
    assert!(started.approved && started.planned);
    assert!(started.pulsation_id.is_some(), "{:?}", started.blockers);
    let reloaded = FeatureForgeService::new(fixture.service.clone());
    assert_eq!(reloaded.approve_and_start(request).unwrap(), started);
    assert_eq!(
        fixture
            .service
            .list_pulsations(ListPulsationsRequest {
                project_id: fixture.project.clone()
            })
            .unwrap()
            .pulsations
            .len(),
        1
    );
    assert_eq!(fixture.tasks().list(&fixture.project).unwrap().len(), 2);
}

#[test]
fn approve_and_start_rejects_changed_input_and_stale_revision_without_dispatch() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Exact revision");
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id.clone(),
        expected_revision: feature.revision - 1,
        request_id: "exact-request".into(),
    };
    assert!(fixture.forge().approve_and_start(request).is_err());
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id.clone(),
        expected_revision: feature.revision,
        request_id: "exact-request".into(),
    };
    fixture.forge().approve_and_start(request.clone()).unwrap();
    let mut changed = request;
    changed.expected_revision += 1;
    assert!(fixture.forge().approve_and_start(changed).is_err());
}

#[test]
fn approve_and_start_never_moves_or_dispatches_unfinished_prerequisites() {
    let fixture = Fixture::new();
    let prerequisite = fixture.feature("Prerequisite");
    let feature = fixture.feature("Dependent");
    fixture
        .forge()
        .set_dependency(
            &fixture.project,
            &feature.id,
            &prerequisite.id,
            Some("Required before this feature"),
        )
        .unwrap();
    let result = fixture
        .forge()
        .approve_and_start(ApproveAndStartRequest {
            project_id: fixture.project.clone(),
            feature_id: feature.id.clone(),
            expected_revision: feature.revision,
            request_id: "dependent-start".into(),
        })
        .unwrap();
    assert!(result.approved && !result.planned);
    assert!(
        result
            .blockers
            .iter()
            .any(|b| b.code == "feature_dependencies")
    );
    let snapshot = fixture.forge().snapshot(&fixture.project).unwrap();
    let prerequisite = snapshot
        .features
        .iter()
        .find(|f| f.id == prerequisite.id)
        .unwrap();
    assert!(prerequisite.approved_revision.is_none() && prerequisite.wave.is_none());
}

#[test]
fn approve_and_start_concurrent_replay_produces_one_pulsation() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Concurrent start");
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id,
        expected_revision: feature.revision,
        request_id: "same-click".into(),
    };
    let other = fixture.forge();
    let duplicate = request.clone();
    let thread = std::thread::spawn(move || other.approve_and_start(duplicate).unwrap());
    fixture.forge().approve_and_start(request.clone()).unwrap();
    thread.join().unwrap();
    let result = fixture.forge().approve_and_start(request).unwrap();
    assert!(result.pulsation_id.is_some(), "{:?}", result.blockers);
    assert_eq!(
        fixture
            .service
            .list_pulsations(ListPulsationsRequest {
                project_id: fixture.project.clone()
            })
            .unwrap()
            .pulsations
            .len(),
        1
    );
}

#[test]
fn approve_and_start_rechecks_model_configuration_and_preserves_partial_progress() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Configuration recovery");
    crate::terminals::TerminalRepository::new(fixture.service.database_path())
        .ensure_project_configs(&fixture.project, false)
        .unwrap();
    let db = fixture.service.connection().unwrap();
    db.execute("UPDATE cli_agent_configs SET execution_mode='cli_process',backend='custom',custom_executable=NULL WHERE project_id=?1 AND agent_role='test_agent'",[&fixture.project]).unwrap();
    let request = ApproveAndStartRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id,
        expected_revision: feature.revision,
        request_id: "config-recovery".into(),
    };
    assert!(
        fixture
            .forge()
            .preview_approve_and_start(&request)
            .unwrap()
            .blockers
            .iter()
            .any(|b| b.code == "model_configuration")
    );
    let blocked = fixture.forge().approve_and_start(request.clone()).unwrap();
    assert!(blocked.approved && blocked.planned && blocked.pulsation_id.is_none());
    assert!(blocked.blockers.iter().any(|b| b.code == "dispatch"));
    db.execute("UPDATE cli_agent_configs SET execution_mode='api_direct' WHERE project_id=?1 AND agent_role='test_agent'",[&fixture.project]).unwrap();
    assert!(
        fixture
            .forge()
            .approve_and_start(request)
            .unwrap()
            .pulsation_id
            .is_some()
    );
}

#[test]
fn structured_feature_questions_keep_legacy_responses_readable_and_validate_indexes() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Question details");
    let mut value: serde_json::Value =
        serde_json::from_str(&discovery_reply(&feature, "Choose a format", vec![])).unwrap();
    value.as_object_mut().unwrap().remove("questionDetails");
    let legacy: FeatureAgentResponse = serde_json::from_value(value.clone()).unwrap();
    assert!(legacy.question_details.is_empty());
    value["questions"] = json!(["Which format?"]);
    value["questionDetails"] = json!([{
        "questionIndex": 0, "explanation": "Choose the format consumers can read.",
        "options": [{"label":"JSON","explanation":"Preserves structured data."},{"label":"CSV","explanation":"Opens in spreadsheets."}],
        "recommendedOption": 0
    }]);
    let response: FeatureAgentResponse = serde_json::from_value(value).unwrap();
    crate::feature_forge::validate_question_details(&response).unwrap();
    let mut invalid = response.clone();
    invalid.question_details[0].recommended_option = Some(2);
    assert!(crate::feature_forge::validate_question_details(&invalid).is_err());
    invalid = response.clone();
    invalid.question_details[0].question_index = 1;
    assert!(crate::feature_forge::validate_question_details(&invalid).is_err());
    invalid = response;
    invalid
        .question_details
        .push(invalid.question_details[0].clone());
    assert!(crate::feature_forge::validate_question_details(&invalid).is_err());
}

#[test]
fn view_snapshot_keeps_scope_tasks_and_selected_history_project_scoped() {
    let fixture = Fixture::new();
    let feature = fixture.approved("Export workflow");
    let db = fixture.service.connection().unwrap();
    db.execute("INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,assistant_message,created_at,updated_at) VALUES('view-turn',?1,?2,1,'view-request','completed','Explain the scope','Scope is ready','now','now')", rusqlite::params![feature.id, feature.revision]).unwrap();
    let view = fixture
        .forge()
        .view_snapshot(&fixture.project, Some(&feature.id))
        .unwrap();
    assert_eq!(view.selected_feature.as_deref(), Some(feature.id.as_str()));
    assert_eq!(view.history.len(), 1);
    assert_eq!(
        view.history[0].feature_revision,
        view.snapshot.features[0].revision
    );
    assert_eq!(view.snapshot.tasks.len(), 1);
    assert_eq!(
        view.snapshot.tasks[0].draft.feature_id.as_deref(),
        Some(feature.id.as_str())
    );
    let fallback = fixture
        .forge()
        .view_snapshot(&fixture.project, Some("removed-feature"))
        .unwrap();
    assert_eq!(fallback.selected_feature, view.selected_feature);
    let other = Fixture::new();
    let absent = fixture
        .forge()
        .view_snapshot(&other.project, Some(&feature.id))
        .unwrap();
    assert!(absent.snapshot.features.is_empty());
    assert!(absent.snapshot.tasks.is_empty());
    assert!(absent.history.is_empty());
    assert!(absent.selected_feature.is_none());
}
fn draft(name: &str) -> TaskDraft {
    TaskDraft {
        title: name.into(),
        kind: TaskKind::Bug,
        description:
            "When the input is invalid, reject it; when valid, preserve the expected result".into(),
        criteria: vec![criterion()],
        dependencies: vec![],
        feature_id: None,
    }
}

#[test]
fn task_capture_is_idempotent_and_does_not_enqueue_work() {
    let f = Fixture::new();
    let request = CreateTasksRequest {
        project_id: f.project.clone(),
        request_id: id(),
        tasks: vec![draft("Fix parsing"), draft("Fix rendering")],
    };
    let first = f.tasks().create(request.clone()).unwrap();
    let second = f.tasks().create(request.clone()).unwrap();
    assert_eq!(first, second);
    let mut changed = request;
    changed.tasks[0].title = "Different request".into();
    assert!(f.tasks().create(changed).is_err());
    let count: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pulsations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}
#[test]
fn f14_forge_disk_full_keeps_plan_pending_until_retry() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    crate::mediated_writes::atomic::FAIL_NEXT_REPLACE.set(true);
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    let alerts = f.service.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    let state = || {
        f.service
            .connection()
            .unwrap()
            .query_row(
                "SELECT state FROM forge_publications WHERE feature_id=?1",
                [&feature.id],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(state(), "pending");
    f.forge().reconcile_plan_publications(&f.project).unwrap();
    assert_eq!(state(), "pending");
    f.service.resolve_volume(&alerts[0].volume, false).unwrap();
    assert_eq!(state(), "applied");
    assert!(f.forge().publication_issues(&f.project).unwrap().is_empty());
}

#[test]
fn feature_approval_is_explicit_and_does_not_dispatch() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    assert!(f.tasks().list(&f.project).unwrap().is_empty());
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    assert_eq!(f.tasks().list(&f.project).unwrap().len(), 1);
    assert_eq!(
        f.service
            .list_pulsations(ListPulsationsRequest {
                project_id: f.project.clone()
            })
            .unwrap()
            .pulsations
            .len(),
        0
    );
    assert!(
        f.forge()
            .complete(&f.project, &feature.id, feature.revision)
            .is_err()
    );
}
#[test]
fn unresolved_decisions_and_changed_sources_block_approval() {
    let f = Fixture::new();
    let feature = f.feature("Validate input");
    let mut brief = feature.brief.clone();
    brief
        .pending_decisions
        .push("Choose the rejection behavior".into());
    let revised = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, revised.revision)
            .is_err()
    );
    let mut brief = revised.brief;
    brief.pending_decisions.clear();
    std::fs::write(f.workspace.path().join("main.rs"), "fn before() {}\n").unwrap();
    brief.sources.push(SourceRevision {
        project_id: f.project.clone(),
        relative_path: RelativeSourcePath::new("main.rs").unwrap(),
        content_sha256: ContentSha256::of(b"fn before() {}\n"),
    });
    let revised = f
        .forge()
        .revise(&f.project, &feature.id, revised.revision, brief)
        .unwrap();
    std::fs::write(f.workspace.path().join("main.rs"), "fn after() {}\n").unwrap();
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, revised.revision)
            .is_err()
    );
}
#[test]
fn task_dependencies_validate_cycles_and_dispatch_membership() {
    let f = Fixture::new();
    let a = f.add("Validate parser");
    let b = f.add("Validate renderer");
    let mut bd = b.draft.clone();
    bd.dependencies = vec![a.id.clone()];
    let b = f.tasks().revise(&f.project, &b.id, b.revision, bd).unwrap();
    let mut ad = a.draft.clone();
    ad.dependencies = vec![b.id.clone()];
    assert!(f.tasks().revise(&f.project, &a.id, a.revision, ad).is_err());
    assert!(
        f.tasks()
            .dispatch(f.dispatch(std::slice::from_ref(&b)))
            .is_err()
    );
    let pulse = f.tasks().dispatch(f.dispatch(&[b, a.clone()])).unwrap();
    let manifest =
        crate::feature_forge::pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
            .unwrap()
            .unwrap();
    assert_eq!(manifest.tasks[0].id, a.id);
}
#[test]
fn feature_dependencies_and_wave_capacity_are_enforced() {
    let f = Fixture::new();
    let a = f.approved("Foundation");
    f.forge()
        .move_to_wave(&f.project, &a.id, Wave::Next, 0)
        .unwrap();
    let b = f.feature("Interface");
    f.forge().approve(&f.project, &b.id, b.revision).unwrap();
    f.forge()
        .set_dependency(&f.project, &b.id, &a.id, Some("Uses foundation contracts"))
        .unwrap();
    assert!(
        f.forge()
            .set_dependency(&f.project, &a.id, &b.id, Some("Cycle"))
            .is_err()
    );
    assert!(
        f.forge()
            .move_to_wave(&f.project, &b.id, Wave::Current, 0)
            .is_err()
    );
    f.forge()
        .set_dependency(&f.project, &b.id, &a.id, None)
        .unwrap();
    f.forge()
        .move_to_wave(&f.project, &a.id, Wave::Current, 0)
        .unwrap();
    f.forge().set_wave_limit(&f.project, 1).unwrap();
    assert!(
        f.forge()
            .move_to_wave(&f.project, &b.id, Wave::Current, 0)
            .is_err()
    );
    f.forge()
        .move_to_wave(&f.project, &b.id, Wave::Next, 0)
        .unwrap();
    assert!(f.forge().set_wave_limit(&f.project, 0).is_err());
}
#[test]
fn dispatch_freezes_mixed_sources_and_rejects_duplicate_reservations() {
    let f = Fixture::new();
    let a = f.approved("Authentication");
    let b = f.approved("Export");
    f.add("Fix validation");
    let tasks = f.tasks().list(&f.project).unwrap();
    let request = f.dispatch(&tasks);
    let p = f.tasks().dispatch(request.clone()).unwrap();
    let replay = f.tasks().dispatch(request).unwrap();
    assert_eq!(p.id, replay.id);
    assert!(f.tasks().dispatch(f.dispatch(&tasks)).is_err());
    assert!(
        f.tasks()
            .revise(
                &f.project,
                &tasks[0].id,
                tasks[0].revision,
                tasks[0].draft.clone()
            )
            .is_err()
    );
    let manifest =
        crate::feature_forge::pipeline::manifest(&f.service.connection().unwrap(), &p.id)
            .unwrap()
            .unwrap();
    assert_eq!(manifest.features.len(), 2);
    assert_eq!(manifest.tasks.len(), 3);
    assert!(manifest.features.iter().any(|x| x.id == a.id));
    assert!(manifest.features.iter().any(|x| x.id == b.id));
    assert!(
        f.service
            .active_sky_feature(&f.project, Some(&p.id))
            .unwrap()
            .is_none()
    );
}

#[test]
fn custom_pipeline_source_pulsation_resolves_the_single_forge_feature() {
    use crate::custom_pipelines::{
        AgentSkyGrantV1, AgentSkyRole, AgentStep, CustomPipelineDefinitionV1, PipelineStep,
        PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest, StepAgent,
        StepOutput, StepTransport,
    };
    use crate::sky_host::agent_session::custom_step_key;
    use ikore_sky::tools::StepRegistration;

    let f = Fixture::new();
    let feature = f.approved("Shipping");
    let tasks = f.tasks().list(&f.project).unwrap();
    let pulse = f.tasks().dispatch(f.dispatch(&tasks)).unwrap();
    let grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
    let outcome = f
        .service
        .save_custom_pipeline(SaveCustomPipelineRequest {
            project_id: f.project.clone(),
            pipeline_id: None,
            expected_version: None,
            scope: None,
            parent_pipeline_id: None,
            name: "Review shipping".to_owned(),
            description: String::new(),
            definition: CustomPipelineDefinitionV1 {
                schema_version: 1,
                trigger: PipelineTrigger::Manual,
                steps: vec![PipelineStep::Agent(AgentStep {
                    id: "review".to_owned(),
                    label: "Review".to_owned(),
                    agent: StepAgent {
                        transport: StepTransport::Cli,
                        backend: Some("claude".to_owned()),
                        model: Some("haiku".to_owned()),
                        model_profile: None,
                        thinking_level: "default".to_owned(),
                        api_route_id: None,
                    },
                    instructions: "Review the shipping feature.".to_owned(),
                    output: StepOutput::Text,
                    sky: Some(Box::new(grant.clone())),
                })],
            },
        })
        .unwrap();
    let SaveCustomPipelineOutcome::Saved { pipeline } = outcome else {
        panic!("valid pipeline")
    };
    let run = f
        .service
        .start_custom_pipeline_run(&f.project, &pipeline.id)
        .unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE custom_pipeline_runs SET source_pulsation_id=?2 WHERE id=?1",
        rusqlite::params![run, pulse.id],
    )
    .unwrap();
    let source = f.service.source_pulsation_for_run(&run).unwrap();
    assert_eq!(source.as_deref(), Some(pulse.id.as_str()));
    let inherited = f
        .service
        .active_sky_feature(&f.project, source.as_deref())
        .unwrap()
        .unwrap();
    assert_eq!(inherited.feature_id, feature.id);
    let root: String = db
        .query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&f.project],
            |row| row.get(0),
        )
        .unwrap();
    let root = std::path::Path::new(&root);
    let app = crate::sky_host::app::SkyApp::new_with(f.service.database_path(), None, false);
    let key = custom_step_key(&run, 0);
    let step = app
        .prepare_pipeline_context(&f.project, root, &key, &grant, Some(&inherited))
        .unwrap();
    app.transport()
        .open_step(
            StepRegistration::own_project(key, &f.project, 3, 12),
            step.transport.clone(),
        )
        .unwrap();
    let package = app.initial_feature_package(&step).unwrap().unwrap();
    assert_eq!(
        Some(package.constellation_id),
        step.transport.context.active_feature_constellation
    );
    assert!(root.join("observatory/features").is_dir());
}
/// "Haiku Teste 1" (2026-09-26): the legacy connection had become Gemini and
/// the route still sent it `gpt-4.1-mini`. The Contract failed with HTTP 404
/// after Intake, Specification and an 11-minute review.
#[test]
fn a_stage_that_cannot_reach_its_model_blocks_the_dispatch() {
    let f = Fixture::new();
    let task = f.add("Fix validation");
    let db = rusqlite::Connection::open(f.service.database_path()).unwrap();
    // Nathan's route had this one target; a fresh database also seeds Anthropic.
    db.execute(
        "DELETE FROM provider_route_targets WHERE route_id='legacy-default' AND connection_id='legacy-anthropic'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE provider_connections SET provider_id='gemini',display_name='Gemini',default_model='gemini-2.5-flash-lite' WHERE id='legacy-openai'",
        [],
    )
    .unwrap();
    let error = f
        .tasks()
        .dispatch(f.dispatch(std::slice::from_ref(&task)))
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("Pulsation not started"), "{message}");
    assert!(
        message.contains(
            "Contract (contract_agent): the API route `Legacy default` has no usable target: it sends the openai model `gpt-4.1-mini` to the gemini connection `Gemini`."
        ),
        "{message}"
    );
    let pulsations: i64 = db
        .query_row("SELECT COUNT(*) FROM pulsations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pulsations, 0);
    assert_eq!(f.tasks().list(&f.project).unwrap()[0].state, "ready");

    // A second, compatible target makes the first a warning on the pulsation.
    db.execute(
        "INSERT INTO provider_route_targets(route_id,position,connection_id,model_id,enabled,created_at,updated_at) VALUES('legacy-default',1,'legacy-anthropic','claude-3-5-sonnet-latest',1,'now','now')",
        [],
    )
    .unwrap();
    let pulse = f
        .tasks()
        .dispatch(f.dispatch(std::slice::from_ref(&task)))
        .unwrap();
    let warnings: Vec<String> = db
        .prepare("SELECT message FROM pulse_events WHERE pulsation_id=?1 AND event_type='route_preflight_warning'")
        .unwrap()
        .query_map([&pulse.id], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(warnings.len(), 6, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|w| w.contains("will fail and fall back"))
    );
}

#[test]
fn a_cli_stage_without_its_executable_blocks_the_dispatch() {
    let f = Fixture::new();
    let task = f.add("Fix validation");
    let db = rusqlite::Connection::open(f.service.database_path()).unwrap();
    crate::terminals::TerminalRepository::new(f.service.database_path())
        .ensure_project_configs(&f.project, false)
        .unwrap();
    db.execute(
        "UPDATE cli_agent_configs SET execution_mode='cli_process',backend='custom',custom_executable=NULL WHERE project_id=?1 AND agent_role='test_agent'",
        [&f.project],
    )
    .unwrap();
    let message = f
        .tasks()
        .dispatch(f.dispatch(&[task]))
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("Test (test_agent): the custom CLI has no executable."),
        "{message}"
    );
}

#[test]
fn foreign_project_ids_are_rejected() {
    let f = Fixture::new();
    let task = f.add("Fix parser");
    let other = tempfile::tempdir().unwrap();
    let project = f
        .service
        .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
            workspace_path: other.path().to_string_lossy().into(),
            preferred_name: None,
        })
        .unwrap()
        .project
        .id;
    let mut request = f.dispatch(&[task]);
    request.project_id = project;
    assert!(f.tasks().dispatch(request).is_err());
}
#[test]
fn complete_six_stage_batch_requires_approved_integration() {
    let f = Fixture::new();
    let feature = f.approved("Validate parser");
    f.add("Fix rendering");
    let tasks = f.tasks().list(&f.project).unwrap();
    let pulse = f.tasks().dispatch(f.dispatch(&tasks)).unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE pulsation_preparation SET review_state='not_required' WHERE pulsation_id=?1",
        [&pulse.id],
    )
    .unwrap();
    for (stage, name, _) in crate::orchestration::catalog::STAGES {
        let (job, _) = f.service.claim_next_pending_job().unwrap().expect(name);
        let tx = db.unchecked_transaction().unwrap();
        let current = PersistenceService::find_pulsation_by_id(&tx, &pulse.id)
            .unwrap()
            .unwrap();
        PersistenceService::transition_pulsation(
            &tx,
            &current,
            PulsationStatus::Running,
            stage,
            "test_start",
            None,
        )
        .unwrap();
        tx.commit().unwrap();
        let run = f
            .service
            .start_agent_run_for_job(&job, &AgentRuntimeConfig::default())
            .unwrap();
        let fence = PersistenceService::execution_fence(&db, &job.id).unwrap();
        let handoff = f.service.load_stage_handoff(&fence, stage, 80_000).unwrap();
        let evidence=tasks.iter().map(|t|json!({"taskId":t.id,"criterionIds":["ac-1"],"artifactPositions":[0],"summary":"Reviewed acceptance criteria; no command execution claimed"})).collect::<Vec<_>>();
        let structured = json!({"outputLanguage":"en","summary":"Traceable batch result","statusUpdate":if matches!(stage,PulsationStage::Intake|PulsationStage::Code){"advance"}else{"checkpoint_ready"},"notes":[],"artifacts":[{"name":"review","kind":"stage_output","relativePath":null,"content":"# Reviewed task batch\nEvidence is ready for human review."}],"taskEvidence":evidence});
        let result = StageExecutionResult {
            provider_used: "fixture".into(),
            model_used: "fixture".into(),
            route_id: None,
            connection_id: None,
            llm_execution_id: None,
            input_tokens: None,
            output_tokens: None,
            estimated_cost_usd: None,
            request_payload: json!({}),
            response_payload: json!({}),
            raw_output: structured.to_string(),
            structured_output: structured,
            schema_json: json!({}),
            tool_trace: json!([]),
            artifacts: vec![crate::agent_runtime::GeneratedArtifact {
                name: "review".into(),
                kind: "stage_output".into(),
                relative_path: None,
                content: "# Reviewed task batch\nEvidence is ready for human review.".into(),
            }],
        };
        if stage == PulsationStage::Test {
            let mut bad = result.clone();
            bad.structured_output["taskEvidence"][0]["criterionIds"] = json!([]);
            assert!(
                f.service
                    .accept_stage_result(&job, &run, &handoff, &bad, f.workspace.path())
                    .is_err()
            );
        }
        f.service
            .accept_stage_result(&job, &run, &handoff, &result, f.workspace.path())
            .unwrap();
        f.service
            .release_runtime_slot(&PersistenceService::job_slot_token(&job))
            .unwrap();
        f.service.unregister_job_cancellation(&job.id);
        assert!(
            f.tasks()
                .list(&f.project)
                .unwrap()
                .iter()
                .all(|t| t.state != "done")
        );
        if stage.requires_checkpoint() {
            let checkpoint = f.service.get_hitl_checkpoint(&pulse.id).unwrap();
            f.service
                .apply_hitl_decision(ApplyHitlDecisionRequest {
                    pulsation_id: pulse.id.clone(),
                    checkpoint_id: checkpoint.checkpoint_id,
                    expected_state_version: checkpoint.state_version,
                    decision: HitlDecision::Approve,
                    feedback: None,
                })
                .unwrap();
        }
        f.service.complete_integrations().unwrap();
    }
    assert!(
        f.tasks()
            .list(&f.project)
            .unwrap()
            .iter()
            .all(|t| t.state == "done")
    );
    assert_eq!(
        f.forge().get(&f.project, &feature.id).unwrap().state,
        FeatureState::ReadyForReview
    );
    f.forge()
        .complete(&f.project, &feature.id, feature.revision)
        .unwrap();
    let snapshot = f.forge().snapshot(&f.project).unwrap();
    assert_eq!(
        snapshot.integration_evidence.len(),
        snapshot.tasks.iter().filter(|t| t.state == "done").count()
    );
}

/// Field incident, 2026-09-08: a free `OpenCode` model produced ONE artifact
/// for a SPECIFICATION stage but referenced `artifactPositions: [0, 1]` in
/// taskEvidence - apparently padding the position count to match its two
/// `criterionIds`, rather than counting what it actually returned. The host
/// correctly rejected it; this locks that rejection and its diagnostic.
#[test]
fn evidence_referencing_an_artifact_position_the_model_never_produced_is_rejected_with_a_diagnostic()
 {
    let f = Fixture::new();
    f.approved("Lightweight local browser architecture");
    let tasks = f.tasks().list(&f.project).unwrap();
    let pulse = f.tasks().dispatch(f.dispatch(&tasks)).unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE pulsation_preparation SET review_state='not_required' WHERE pulsation_id=?1",
        [&pulse.id],
    )
    .unwrap();
    let (job, _) = f
        .service
        .claim_next_pending_job()
        .unwrap()
        .expect("Intake job");
    let tx = db.unchecked_transaction().unwrap();
    let current = PersistenceService::find_pulsation_by_id(&tx, &pulse.id)
        .unwrap()
        .unwrap();
    PersistenceService::transition_pulsation(
        &tx,
        &current,
        PulsationStatus::Running,
        PulsationStage::Intake,
        "test_start",
        None,
    )
    .unwrap();
    tx.commit().unwrap();
    let run = f
        .service
        .start_agent_run_for_job(&job, &AgentRuntimeConfig::default())
        .unwrap();
    let fence = PersistenceService::execution_fence(&db, &job.id).unwrap();
    let handoff = f
        .service
        .load_stage_handoff(&fence, PulsationStage::Intake, 80_000)
        .unwrap();

    // Two criteria, one artifact - the model padded artifactPositions to [0, 1]
    // instead of leaving it at [0].
    let task = &tasks[0];
    let evidence = json!([{
        "taskId": task.id,
        "criterionIds": ["ac-1"],
        "artifactPositions": [0, 1],
        "summary": "Documented the architecture decision for this task."
    }]);
    let structured = json!({
        "outputLanguage": "en",
        "summary": "Intake result",
        "statusUpdate": "advance",
        "notes": [],
        "artifacts": [{
            "name": "decision",
            "kind": "stage_note",
            "relativePath": null,
            "content": "# Decision\nOnly one artifact was actually produced."
        }],
        "taskEvidence": evidence
    });
    let result = StageExecutionResult {
        provider_used: "fixture".into(),
        model_used: "fixture".into(),
        route_id: None,
        connection_id: None,
        llm_execution_id: None,
        input_tokens: None,
        output_tokens: None,
        estimated_cost_usd: None,
        request_payload: json!({}),
        response_payload: json!({}),
        raw_output: structured.to_string(),
        structured_output: structured,
        schema_json: json!({}),
        tool_trace: json!([]),
        artifacts: vec![crate::agent_runtime::GeneratedArtifact {
            name: "decision".into(),
            kind: "stage_note".into(),
            relative_path: None,
            content: "# Decision\nOnly one artifact was actually produced.".into(),
        }],
    };

    let error = f
        .service
        .accept_stage_result(&job, &run, &handoff, &result, f.workspace.path())
        .expect_err("an out-of-range artifactPositions must be rejected");
    // Model-output-caused, and therefore worth a corrective retry - not the
    // generic Validation a host-side check (e.g. a missing pulsation) would
    // return, which `should_retry` deliberately never retries.
    assert!(
        matches!(error, PersistenceServiceError::ModelOutputInvalid(_)),
        "accept_evidence rejections must be ModelOutputInvalid, got: {error:?}"
    );
    let message = error.to_string();
    assert!(
        message.contains(&task.id),
        "diagnostic should name the task, got: {message}"
    );
    assert!(
        message.contains('1') && message.contains("does not exist"),
        "diagnostic should name the missing index, got: {message}"
    );
    assert!(
        message.contains("independent of criterionIds"),
        "diagnostic should warn against padding positions to match criteria, got: {message}"
    );
}

#[test]
fn conversion_preserves_original_request_without_duplicate_work() {
    let f = Fixture::new();
    let task = f.add("Create a new feature");
    let key = id();
    let feature = f
        .tasks()
        .convert_to_feature(
            &f.project,
            &task.id,
            1,
            &key,
            "New workflow",
            "Explore a richer workflow",
        )
        .unwrap();
    assert!(feature.original_idea.contains(&task.draft.description));
    assert_eq!(f.tasks().list(&f.project).unwrap()[0].state, "superseded");
    assert_eq!(
        feature.id,
        f.tasks()
            .convert_to_feature(
                &f.project,
                &task.id,
                1,
                &key,
                "New workflow",
                "Explore a richer workflow"
            )
            .unwrap()
            .id
    );
    assert!(f.tasks().dispatch(f.dispatch(&[task])).is_err());
}
#[test]
fn failed_batch_requires_reconciliation_before_retry() {
    let f = Fixture::new();
    let task = f.add("Validate parser");
    let pulse = f
        .tasks()
        .dispatch(f.dispatch(std::slice::from_ref(&task)))
        .unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE pulsations SET status='failed' WHERE id=?1",
        [&pulse.id],
    )
    .unwrap();
    db.execute(
        "UPDATE project_pipeline_state SET base_state='needs_review' WHERE project_id=?1",
        [&f.project],
    )
    .unwrap();
    assert!(
        f.tasks()
            .dispatch(f.dispatch(std::slice::from_ref(&task)))
            .is_err()
    );
    db.execute("UPDATE project_pipeline_state SET base_state='ready',active_pulsation_id=NULL WHERE project_id=?1",[&f.project]).unwrap();
    let retried = f.tasks().dispatch(f.dispatch(&[task])).unwrap();
    assert_ne!(pulse.id, retried.id);
}
#[test]
fn plan_publication_preserves_human_content_and_replays_after_restart() {
    let f = Fixture::new();
    let feature = f.feature("Validate parser");
    let path = f.workspace.path().join(format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        feature.id, feature.revision
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "Human owned content").unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "Human owned content"
    );
    assert_eq!(f.forge().publication_issues(&f.project).unwrap().len(), 1);
    let service = PersistenceService::initialize(f._data.path()).unwrap();
    assert_eq!(
        FeatureForgeService::new(service)
            .get(&f.project, &feature.id)
            .unwrap()
            .approved_revision,
        Some(feature.revision)
    );
}

struct PlanningGateway {
    response: String,
    calls: std::sync::atomic::AtomicUsize,
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}
impl crate::llm::LlmGateway for PlanningGateway {
    fn execute<'a>(
        &'a self,
        request: &'a crate::llm::LlmRequest,
        cancellation: &'a CancellationToken,
    ) -> crate::llm::GatewayFuture<'a> {
        Box::pin(async move {
            use crate::llm::*;
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.entered.add_permits(1);
            tokio::select! {_=cancellation.cancelled()=>return Err(LlmError::new(LlmErrorKind::Cancelled,"Cancelled planning")),permit=self.release.acquire()=>permit.unwrap().forget()}
            assert!(request.pulsation_id.is_none());
            assert!(request.job_id.is_none());
            Ok(LlmResponse {
                execution_id: request.execution_id.clone(),
                generation_id: request.generation_id.clone(),
                route_id: RouteId::new("fixture"),
                connection_id: ConnectionId::new("fixture"),
                provider_id: ProviderId::new("fixture"),
                model: "fixture".into(),
                request_payload: json!({}),
                response_payload: json!({}),
                content: if request.target.agent_role() == Some(AgentRole::IntakeRouter) {
                    r#"{"summary":"Observed export behavior","risks":[],"existingComponents":["Export function"]}"#.into()
                } else {
                    self.response.clone()
                },
                usage: LlmUsage::default(),
                finish_reason: None,
                estimated_cost_usd: None,
            })
        })
    }
}
fn planning_runtime(
    f: &Fixture,
    feature: &Feature,
) -> (Arc<FeatureAgentRuntime>, Arc<PlanningGateway>) {
    let mut brief = feature.brief.clone();
    brief.pending_decisions = vec!["Choose export format".into()];
    let response = FeatureAgentResponse {
        output_language: "en".into(),
        message: "Vamos definir o formato da exportação.".into(),
        questions: vec!["Qual formato você prefere?".into()],
        question_details: vec![],
        brief,
        evaluation: Default::default(),
        suggested_dependencies: vec![],
    };
    let gateway = Arc::new(PlanningGateway {
        response: {
            let mut wire = serde_json::to_value(&response).unwrap();
            wire["brief"]["assumptions"] = json!(brief_assumptions_for_wire(&response.brief));
            wire.to_string()
        },
        calls: 0.into(),
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let mut runtime = FeatureAgentRuntime::new(
        f.service.clone(),
        Arc::new(crate::AppEventBus::default()),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    runtime.gateway_override = Some(gateway.clone());
    (Arc::new(runtime), gateway)
}

#[tokio::test]
async fn discovery_question_details_are_persisted_without_an_additional_model_call() {
    for legacy in [true, false] {
        let fixture = Fixture::new();
        let feature = fixture.feature("Question metadata");
        let (mut runtime, mut gateway) = planning_runtime(&fixture, &feature);
        let engine = Arc::get_mut(&mut runtime).unwrap();
        engine.gateway_override = None;
        let provider = Arc::get_mut(&mut gateway).unwrap();
        let mut payload: serde_json::Value = serde_json::from_str(&provider.response).unwrap();
        if legacy {
            payload.as_object_mut().unwrap().remove("questionDetails");
        } else {
            payload["questionDetails"] = json!([{"questionIndex":0,"explanation":"Choose the consumer's format.","options":[{"label":"JSON","explanation":"Preserves structure."},{"label":"CSV","explanation":"Opens in spreadsheets."}],"recommendedOption":0}]);
        }
        provider.response = payload.to_string();
        provider.release.add_permits(1);
        engine.gateway_override = Some(gateway.clone());
        runtime
            .start(
                &fixture.project,
                &feature.id,
                feature.revision,
                &id(),
                "Choose a format",
            )
            .unwrap();
        runtime.wait_for_idle().await;
        let history = runtime.history(&fixture.project, &feature.id).unwrap();
        assert_eq!(history[0].status, "completed", "{:?}", history[0].error);
        assert_eq!(history[0].questions.len(), 1);
        assert_eq!(history[0].question_details.is_empty(), legacy);
        let pending = fixture
            .service
            .list_pending_decisions(&fixture.project)
            .unwrap()
            .into_iter()
            .find(|decision| decision.feature_id.as_deref() == Some(feature.id.as_str()))
            .unwrap();
        let payload = pending.forge_questions.unwrap();
        assert_eq!(payload.turn_id, history[0].id);
        assert_eq!(payload.questions, history[0].questions);
        assert_eq!(payload.question_details, history[0].question_details);
        assert_eq!(gateway.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn dock_feature_answers_are_revision_fenced_idempotent_and_never_approve_or_dispatch() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Answer from the Companion dock");
    let (runtime, gateway) = planning_runtime(&fixture, &feature);
    gateway.release.add_permits(1);
    let source = runtime
        .start(
            &fixture.project,
            &feature.id,
            feature.revision,
            &id(),
            "Choose a format",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    let current = fixture.forge().get(&fixture.project, &feature.id).unwrap();
    let decision = fixture
        .service
        .list_pending_decisions(&fixture.project)
        .unwrap()
        .into_iter()
        .find(|decision| decision.feature_id.as_deref() == Some(feature.id.as_str()))
        .unwrap();
    let questions = decision
        .forge_questions
        .expect("current questions are available without a Forge selection");
    assert_eq!(questions.turn_id, source);
    assert_eq!(questions.feature_revision, current.revision);
    assert_eq!(questions.questions.len(), 1);
    let request = AnswerFeatureQuestionsRequest {
        project_id: fixture.project.clone(),
        feature_id: feature.id.clone(),
        expected_revision: current.revision,
        expected_turn_id: source.clone(),
        request_id: id(),
        answers: vec![FeatureQuestionAnswer {
            question_index: 0,
            text_answer: "I prefer JSON and want to review the updated scope.".into(),
        }],
    };
    let mut stale = request.clone();
    stale.expected_turn_id = "another-turn".into();
    assert!(runtime.answer_questions(stale).is_err());
    let mut missing = request.clone();
    missing.answers.clear();
    assert!(runtime.answer_questions(missing).is_err());
    let mut blank = request.clone();
    blank.answers[0].text_answer = "  ".into();
    assert!(runtime.answer_questions(blank).is_err());
    let turn = runtime.answer_questions(request.clone()).unwrap();
    assert_eq!(runtime.answer_questions(request.clone()).unwrap(), turn);
    let db = fixture.service.connection().unwrap();
    let message: String = db
        .query_row(
            "SELECT user_message FROM forge_turns WHERE id=?1",
            [&turn],
            |row| row.get(0),
        )
        .unwrap();
    assert!(message.contains("I prefer JSON"));
    assert!(
        fixture
            .forge()
            .get(&fixture.project, &feature.id)
            .unwrap()
            .approved_revision
            .is_none()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pulsations", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    gateway.release.add_permits(1);
    runtime.wait_for_idle().await;
    assert_eq!(gateway.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        runtime.answer_questions(request).unwrap(),
        turn,
        "a replay remains the same accepted human action after the next reply"
    );
}
#[tokio::test]
async fn feature_conversation_is_durable_idempotent_and_separate_from_execution() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    let (runtime, gateway) = planning_runtime(&f, &feature);
    let key = id();
    let turn = runtime
        .start(
            &f.project,
            &feature.id,
            feature.revision,
            &key,
            "Vamos especificar",
        )
        .unwrap();
    gateway.entered.acquire().await.unwrap().forget();
    assert_eq!(
        runtime
            .start(
                &f.project,
                &feature.id,
                feature.revision,
                &key,
                "Vamos especificar"
            )
            .unwrap(),
        turn
    );
    gateway.release.add_permits(1);
    runtime.wait_for_idle().await;
    let history = runtime.history(&f.project, &feature.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, "completed", "{:?}", history[0].error);
    assert!(
        history[0]
            .assistant_message
            .as_ref()
            .unwrap()
            .contains("Qual formato")
    );
    assert_eq!(gateway.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    // ADR-037 M2: the finished turn is one item of the feature's stream.
    let keys: Vec<String> = f
        .service
        .connection()
        .unwrap()
        .prepare(
            "SELECT i.idempotency_key FROM exchange_items i JOIN exchange_streams s ON s.id=i.stream_id
             WHERE s.kind='forge' AND s.subject_id=?1",
        )
        .unwrap()
        .query_map([&feature.id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(keys, vec![format!("forge:{}:turn:{turn}", feature.id)]);
    assert!(f.tasks().list(&f.project).unwrap().is_empty());
    let updated = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(updated.revision, feature.revision + 1);
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, updated.revision)
            .is_err()
    );
}
#[tokio::test]
async fn cancelled_feature_response_never_updates_the_brief() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    let (runtime, gateway) = planning_runtime(&f, &feature);
    let turn = runtime
        .start(
            &f.project,
            &feature.id,
            feature.revision,
            &id(),
            "Discuss the scope",
        )
        .unwrap();
    gateway.entered.acquire().await.unwrap().forget();
    assert!(runtime.cancel(&turn));
    runtime.wait_for_idle().await;
    assert_eq!(
        runtime.history(&f.project, &feature.id).unwrap()[0].status,
        "cancelled"
    );
    assert_eq!(
        f.forge().get(&f.project, &feature.id).unwrap().revision,
        feature.revision
    );
}

#[test]
fn approved_task_proposals_resolve_dependencies_and_rollback_cycles() {
    let f = Fixture::new();
    let feature = f.feature("Build export workflow");
    let mut brief = feature.brief.clone();
    brief.tasks = vec![draft("Export interface"), draft("Export foundation")];
    brief.tasks[0].dependencies = vec!["proposal:2".into()];
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief.clone())
        .unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    let tasks = f.tasks().list(&f.project).unwrap();
    let dependent = tasks
        .iter()
        .find(|t| t.draft.title == "Export interface")
        .unwrap();
    let prerequisite = tasks
        .iter()
        .find(|t| t.draft.title == "Export foundation")
        .unwrap();
    assert_eq!(dependent.draft.dependencies, vec![prerequisite.id.clone()]);
    brief.tasks[1].dependencies = vec!["proposal:1".into()];
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, feature.revision)
            .is_err()
    );
    assert_eq!(
        f.tasks().list(&f.project).unwrap(),
        tasks,
        "Approval must roll back every task and superseding change"
    );
}

#[test]
fn stale_dispatch_and_tampered_manifest_are_rejected() {
    let f = Fixture::new();
    let task = f.add("Validate input");
    let stale = f.dispatch(std::slice::from_ref(&task));
    let revised = f
        .tasks()
        .revise(
            &f.project,
            &task.id,
            task.revision,
            draft("Validate query input"),
        )
        .unwrap();
    assert!(f.tasks().dispatch(stale).is_err());
    let pulse = f.tasks().dispatch(f.dispatch(&[revised])).unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE pulsation_batches SET manifest_json='{}' WHERE pulsation_id=?1",
        [&pulse.id],
    )
    .unwrap();
    assert!(pipeline::manifest(&db, &pulse.id).is_err());
}

#[test]
fn restarting_recovers_interrupted_discovery_without_creating_a_second_turn() {
    let f = Fixture::new();
    let feature = f.feature("Plan export");
    let db = f.service.connection().unwrap();
    db.execute("INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,created_at,updated_at) VALUES('interrupted',?1,?2,1,'request','running','Discuss export','now','now')",params![feature.id,feature.revision]).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let agent = Arc::new(
        FeatureAgentRuntime::new(
            f.service.clone(),
            Arc::new(crate::AppEventBus::default()),
            runtime.handle().clone(),
        )
        .unwrap(),
    );
    assert_eq!(
        agent.history(&f.project, &feature.id).unwrap()[0].status,
        "interrupted"
    );
    assert_eq!(
        agent.history(&f.project, &feature.id).unwrap()[0]
            .failure
            .as_ref()
            .map(|failure| failure.kind),
        Some(TurnFailureKind::Interrupted)
    );
    assert_eq!(
        agent
            .start(
                &f.project,
                &feature.id,
                feature.revision,
                "request",
                "Discuss export"
            )
            .unwrap(),
        "interrupted"
    );
    assert_eq!(agent.history(&f.project, &feature.id).unwrap().len(), 1);
}

#[tokio::test]
async fn existing_repository_intake_cache_is_reused_only_while_sources_match() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.workspace.path().join("src")).unwrap();
    let source = f.workspace.path().join("src/export.rs");
    std::fs::write(&source, "pub fn export_records() -> bool { true }\n").unwrap();
    let feature = f.feature("Export records");
    let (runtime, gateway) = planning_runtime(&f, &feature);
    gateway.release.add_permits(10);
    for round in 0..3 {
        if round == 2 {
            std::fs::write(&source, "pub fn export_records() -> bool { false }\n").unwrap();
        }
        let feature = f.forge().get(&f.project, &feature.id).unwrap();
        runtime
            .start(
                &f.project,
                &feature.id,
                feature.revision,
                &id(),
                "Discuss export records",
            )
            .unwrap();
        runtime.wait_for_idle().await;
        let history = runtime.history(&f.project, &feature.id).unwrap();
        let last = history.last().unwrap();
        assert_eq!(last.status, "completed", "{:?}", last.error);
        assert_eq!(
            gateway.calls.load(std::sync::atomic::Ordering::SeqCst),
            [2, 3, 5][round]
        );
    }
    assert!(
        !f.forge()
            .get(&f.project, &feature.id)
            .unwrap()
            .brief
            .sources
            .is_empty()
    );
}

#[tokio::test]
async fn feature_agent_rejects_non_english_artifacts_and_excess_questions() {
    for malformed in ["language", "questions"] {
        let f = Fixture::new();
        let feature = f.feature("Export records");
        let (mut runtime, mut gateway) = planning_runtime(&f, &feature);
        let engine = Arc::get_mut(&mut runtime).unwrap();
        engine.gateway_override = None;
        let provider = Arc::get_mut(&mut gateway).unwrap();
        let mut response: serde_json::Value = serde_json::from_str(&provider.response).unwrap();
        if malformed == "language" {
            response["brief"]["objective"] = json!(
                "Esta funcionalidade deve permitir que o usuário faça a exportação dos registros"
            );
        } else {
            response["questions"] = json!(["One?", "Two?", "Three?", "Four?"]);
        }
        provider.response = response.to_string();
        provider.release.add_permits(1);
        engine.gateway_override = Some(gateway.clone());
        runtime
            .start(
                &f.project,
                &feature.id,
                feature.revision,
                &id(),
                "Discuss export",
            )
            .unwrap();
        runtime.wait_for_idle().await;
        assert_eq!(
            runtime.history(&f.project, &feature.id).unwrap()[0].status,
            "failed"
        );
        assert_eq!(
            f.forge().get(&f.project, &feature.id).unwrap().revision,
            feature.revision
        );
    }
}

#[test]
fn navigation_restores_the_feature_and_forge_section_without_queueing_work() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    let navigation = ForgeNavigation {
        selected_feature_id: Some(feature.id),
        section: 2,
    };
    f.forge().save_navigation(&f.project, &navigation).unwrap();
    let reopened = PersistenceService::initialize(f._data.path()).unwrap();
    assert_eq!(
        FeatureForgeService::new(reopened)
            .snapshot(&f.project)
            .unwrap()
            .navigation,
        navigation
    );
    assert!(f.tasks().list(&f.project).unwrap().is_empty());
}

#[tokio::test]
async fn shutdown_closes_discovery_admission_before_waiting_for_turns() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    let (runtime, _) = planning_runtime(&f, &feature);
    runtime.cancel_all();
    assert!(
        runtime
            .start(
                &f.project,
                &feature.id,
                feature.revision,
                &id(),
                "Discuss export"
            )
            .is_err()
    );
    runtime.wait_for_idle().await;
    assert!(runtime.history(&f.project, &feature.id).unwrap().is_empty());
}

#[test]
fn feature_prerequisites_can_share_a_complete_atomic_batch() {
    let f = Fixture::new();
    let a = f.approved("Foundation");
    let b = f.approved("Export interface");
    f.forge()
        .set_dependency(&f.project, &b.id, &a.id, Some("Uses foundation contracts"))
        .unwrap();
    let tasks = f.tasks().list(&f.project).unwrap();
    let dependent = tasks
        .iter()
        .find(|t| t.draft.feature_id.as_ref() == Some(&b.id))
        .unwrap();
    assert!(
        f.tasks()
            .dispatch(f.dispatch(std::slice::from_ref(dependent)))
            .is_err()
    );
    let pulse = f.tasks().dispatch(f.dispatch(&tasks)).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert_eq!(manifest.feature_dependencies.len(), 1);
    assert_eq!(manifest.tasks.first().unwrap().draft.feature_id, Some(a.id));
    assert_eq!(manifest.tasks.last().unwrap().draft.feature_id, Some(b.id));
}

#[test]
fn feature_discovery_response_schema_is_strictly_compliant_for_cli_adapters() {
    fn assert_strict(schema: &Value) {
        if schema["type"] == "object" {
            assert_eq!(schema["additionalProperties"], false);
            let properties = schema["properties"].as_object().expect("object properties");
            let required = schema["required"].as_array().expect("object required");
            assert_eq!(properties.len(), required.len());
            assert!(properties.keys().all(|key| required.contains(&json!(key))));
            for property in properties.values() {
                assert_strict(property);
            }
        }
        assert!(schema.get("oneOf").is_none());
        if let Some(branches) = schema["anyOf"].as_array() {
            for branch in branches {
                assert_strict(branch);
            }
        }
        if let Some(items) = schema.get("items") {
            assert_strict(items);
        }
    }
    use crate::terminals::CliBackend;

    // OpenAI Codex receives the specialized strict schema
    let codex_schema = response_schema_for_backend(Some(CliBackend::Codex));
    assert_eq!(codex_schema["type"], "object");
    assert_strict(&codex_schema);
    let codex_validator =
        jsonschema::validator_for(&codex_schema).expect("codex schema must be valid");

    // All other backends retain the canonical schema with isolated branches
    let canonical = canonical_response_schema();
    assert_eq!(
        response_schema_for_backend(Some(CliBackend::Claude)),
        canonical
    );
    assert_eq!(
        response_schema_for_backend(Some(CliBackend::Gemini)),
        canonical
    );
    assert_eq!(
        response_schema_for_backend(Some(CliBackend::Opencode)),
        canonical
    );
    assert_eq!(
        response_schema_for_backend(Some(CliBackend::Custom)),
        canonical
    );
    assert_eq!(response_schema_for_backend(None), canonical);
    assert_eq!(response_schema(), canonical);
    let canonical_validator =
        jsonschema::validator_for(&canonical).expect("canonical schema must be valid");

    // The analysis schemas are backend-agnostic: mandatory non-nullable ratings
    // and an `enum` output language remove the two things that force a Codex
    // variant, so one shape has to satisfy the strict rules on its own.
    for schema in [triage_analysis_schema(), dependency_analysis_schema()] {
        assert_eq!(schema["type"], "object");
        assert_strict(&schema);
        assert!(jsonschema::validator_for(&schema).is_ok());
    }

    let sample = json!({
        "outputLanguage": "en",
        "message": "Hello",
        "questions": ["Q1?"],
        "questionDetails": [],
        "brief": {
            "objective": "Obj",
            "audience": "Aud",
            "behavior": "Beh",
            "scope": "Scope",
            "exclusions": "None",
            "alternatives": [],
            "decisions": [],
            "pendingDecisions": [],
            "assumptions": [],
            "criteria": [{"id": "c1", "description": "Crit 1"}],
            "tasks": [{
                "title": "Task 1",
                "kind": "feature",
                "description": "Desc 1",
                "criteria": [{"id": "c1", "description": "Crit 1"}],
                "dependencies": [],
                "featureId": null
            }],
            "sources": [],
            "coverage": "complete",
            "foundation": false
        },
        "evaluation": {
            "value": "Val",
            "alignment": "Align",
            "feasibility": "Feas",
            "usability": "Usab",
            "impact": 5,
            "confidence": 4,
            "effort": null
        },
        "suggestedDependencies": []
    });
    assert!(codex_validator.validate(&sample).is_ok());
    assert!(canonical_validator.validate(&sample).is_ok());
    let mut assumed = sample.clone();
    let item = json!({"id":"SEC-1","text":"Use project authentication.","category":"security","reason":"The project requires it."});
    assumed["brief"]["assumptions"] = json!([item]);
    for validator in [&codex_validator, &canonical_validator] {
        assert!(validator.is_valid(&assumed));
        for (key, bad) in [
            ("id", json!("")),
            ("id", json!("x".repeat(65))),
            ("text", json!("x".repeat(2001))),
            ("reason", json!("")),
            ("category", json!("unknown")),
            ("review", json!({"kind":"flag"})),
        ] {
            let mut invalid = assumed.clone();
            invalid["brief"]["assumptions"][0][key] = bad;
            assert!(!validator.is_valid(&invalid), "{key}");
        }
        let mut oversized = assumed.clone();
        oversized["brief"]["assumptions"] = json!(vec![item.clone(); 33]);
        assert!(!validator.is_valid(&oversized));
    }

    // Strict wire schemas require every declared field. Historical responses
    // remain readable through Serde's default and the admission normalizer,
    // rather than weakening the schema sent to a CLI.
    let mut legacy = sample.clone();
    legacy.as_object_mut().unwrap().remove("questionDetails");
    assert!(codex_validator.validate(&legacy).is_err());
    assert!(canonical_validator.validate(&legacy).is_err());
    let legacy: FeatureAgentResponse = serde_json::from_value(legacy).unwrap();
    assert!(legacy.question_details.is_empty());

    let mut rich = sample.clone();
    rich["questionDetails"] = json!([{
        "questionIndex": 0,
        "explanation": "Choose the format the consumer understands.",
        "options": [
            {"label":"JSON","explanation":"Preserves structured data."},
            {"label":"CSV","explanation":"Opens in spreadsheets."}
        ],
        "recommendedOption": 0
    }]);
    assert!(codex_validator.validate(&rich).is_ok());
    assert!(canonical_validator.validate(&rich).is_ok());
    rich["questionDetails"][0]["recommendedOption"] = Value::Null;
    assert!(codex_validator.validate(&rich).is_ok());
    assert!(canonical_validator.validate(&rich).is_ok());

    let mut forged = rich.clone();
    forged["questionDetails"][0]["approved"] = json!(true);
    assert!(codex_validator.validate(&forged).is_err());
    assert!(canonical_validator.validate(&forged).is_err());
    forged = rich;
    forged["questionDetails"][0]["options"][0]["writeFile"] = json!("src/auth.rs");
    assert!(codex_validator.validate(&forged).is_err());
    assert!(canonical_validator.validate(&forged).is_err());
}

#[test]
fn active_agent_cli_backend_resolves_only_for_configured_cli_process_agents() {
    use crate::terminals::{
        AgentExecutionMode, CliBackend, CliModelSelectionSource, TerminalRepository, ThinkingLevel,
        UpdateCliAgentConfigRequest,
    };

    let fixture = Fixture::new();
    let repository = TerminalRepository::new(fixture.service.database_path());
    let defaults = repository
        .ensure_project_configs(&fixture.project, false)
        .unwrap();
    let backend_agent = defaults
        .iter()
        .find(|config| config.agent_role == AgentRole::BackendAgent)
        .unwrap()
        .clone();

    // Default seeding leaves execution_mode=api_direct, so no CLI backend applies yet.
    assert_eq!(
        fixture
            .service
            .active_agent_cli_backend(&fixture.project, AgentRole::BackendAgent)
            .unwrap(),
        None
    );

    repository
        .update_config(UpdateCliAgentConfigRequest {
            project_id: fixture.project.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Codex,
            model: None,
            model_profile: None,
            model_source: CliModelSelectionSource::Default,
            thinking_level: ThinkingLevel::Medium,
            custom_executable: None,
            custom_args: vec![],
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: backend_agent.version,
        })
        .unwrap();

    assert_eq!(
        fixture
            .service
            .active_agent_cli_backend(&fixture.project, AgentRole::BackendAgent)
            .unwrap(),
        Some(CliBackend::Codex)
    );

    // A different, untouched role stays on the api_direct default.
    assert_eq!(
        fixture
            .service
            .active_agent_cli_backend(&fixture.project, AgentRole::TestAgent)
            .unwrap(),
        None
    );
}

/// Returns one canned payload for every `FeatureAgent` call, without the
/// handshake semaphores `PlanningGateway` uses for its concurrency assertions.
struct AnalysisGateway {
    response: String,
}
impl crate::llm::LlmGateway for AnalysisGateway {
    fn execute<'a>(
        &'a self,
        request: &'a crate::llm::LlmRequest,
        _cancellation: &'a CancellationToken,
    ) -> crate::llm::GatewayFuture<'a> {
        Box::pin(async move {
            use crate::llm::*;
            Ok(LlmResponse {
                execution_id: request.execution_id.clone(),
                generation_id: request.generation_id.clone(),
                route_id: RouteId::new("fixture"),
                connection_id: ConnectionId::new("fixture"),
                provider_id: ProviderId::new("fixture"),
                model: "fixture".into(),
                request_payload: json!({}),
                response_payload: json!({}),
                content: self.response.clone(),
                usage: LlmUsage::default(),
                finish_reason: None,
                estimated_cost_usd: None,
            })
        })
    }
}

fn analysis_runtime(f: &Fixture, response: Value) -> Arc<FeatureAgentRuntime> {
    let mut runtime = FeatureAgentRuntime::new(
        f.service.clone(),
        Arc::new(crate::AppEventBus::default()),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    runtime.gateway_override = Some(Arc::new(AnalysisGateway {
        response: json(&response).unwrap(),
    }));
    Arc::new(runtime)
}

fn triage_payload(recommendation: &str) -> Value {
    json!({
        "outputLanguage": "en",
        "message": "The scope is well bounded and the risk is contained.",
        "evaluation": {
            "value": "Developers currently repeat this by hand every week.",
            "alignment": "Supports the stated planning direction.",
            "feasibility": "The storage layer already exposes what is needed.",
            "usability": "Reachable from the existing screen without new concepts.",
            "impact": 4, "confidence": 4, "effort": 2
        },
        "structuralLevel": 1,
        "recommendation": recommendation,
        "rationale": "The measured benefit clearly exceeds the implementation cost.",
        "architectureConflicts": []
    })
}

#[tokio::test]
async fn triage_analysis_waits_for_the_open_incubation_questions() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    let mut brief = feature.brief.clone();
    brief.pending_decisions = vec!["Choose the export format".into()];
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    let runtime = analysis_runtime(&f, triage_payload("approve"));

    assert!(
        runtime
            .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
            .is_err(),
        "an open question must gate the analysis"
    );

    // Answering the question is what unblocks it.
    let mut brief = feature.brief.clone();
    brief.pending_decisions.clear();
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .expect("analysis runs once nothing is pending");
    runtime.wait_for_idle().await;
}

#[tokio::test]
async fn triage_analysis_records_the_verdict_without_reopening_the_feature() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    let runtime = analysis_runtime(&f, triage_payload("archive"));
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    // The whole point of not routing this through `save_brief`: a discovery turn
    // would have bumped the revision and pushed the feature back to incubating.
    assert_eq!(stored.revision, feature.revision);
    assert_eq!(stored.state, FeatureState::InTriage);
    assert_eq!(stored.structural_level, 1);
    assert_eq!(stored.evaluation.impact, Some(4));
    assert_eq!(stored.evaluation.effort, Some(2));
    assert!(stored.evaluation.value.contains("every week"));
    // Archive is only ever a recommendation; the feature is still live.
    assert!(stored.archive_reason.is_none());

    let turn = runtime
        .history(&f.project, &feature.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Triage)
        .expect("the analysis is recorded as its own turn");
    assert_eq!(turn.status, "completed");
    assert!(turn.assistant_message.unwrap().contains("archive"));
}

#[tokio::test]
async fn triage_analysis_recommending_approval_never_approves_by_itself() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    let runtime = analysis_runtime(&f, triage_payload("approve"));
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    // `N251`: the recommendation is recorded; the approval stays the developer's.
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.state, FeatureState::InTriage);
    assert_eq!(stored.approved_revision, None);
    assert_eq!(stored.evaluation.confidence, Some(4));
    let turn = runtime
        .history(&f.project, &feature.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Triage)
        .unwrap();
    assert!(
        turn.assistant_message
            .unwrap()
            .contains("the developer approves")
    );
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.approved_revision, Some(feature.revision));
}

#[tokio::test]
async fn triage_analysis_keeps_its_verdict_when_approval_is_not_yet_possible() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    // A brief with no tasks cannot be approved, but it can still be triaged.
    let mut brief = feature.brief.clone();
    brief.tasks.clear();
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    let runtime = analysis_runtime(&f, triage_payload("approve"));
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    // The evaluation survives even though the approval it recommended could not
    // be applied -- a turn has no retry, so failing here would lose both.
    assert_eq!(stored.state, FeatureState::InTriage);
    assert_eq!(stored.approved_revision, None);
    assert_eq!(stored.evaluation.impact, Some(4));
    assert_eq!(
        f.forge()
            .snapshot(&f.project)
            .unwrap()
            .tasks
            .iter()
            .filter(|t| t.draft.feature_id.as_deref() == Some(feature.id.as_str()))
            .count(),
        0,
        "a rolled back approval must not leave half-inserted tasks behind"
    );
    let turn = runtime
        .history(&f.project, &feature.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Triage)
        .unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.assistant_message.unwrap().contains("not applied"));
}

#[tokio::test]
async fn dependency_analysis_applies_edges_without_touching_confirmed_ones() {
    let f = Fixture::new();
    let storage = f.feature("Storage layer");
    let export = f.feature("Export workflow");
    let reports = f.feature("Reporting");
    // Triage is the gate for the dependency pass.
    let runtime = analysis_runtime(&f, triage_payload("archive"));
    runtime
        .start_triage_analysis(&f.project, &export.id, export.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    // A relation the developer already confirmed, with their own wording.
    f.forge()
        .set_dependency(
            &f.project,
            &export.id,
            &storage.id,
            Some("Confirmed by hand after reviewing the schema"),
        )
        .unwrap();
    // ...and one that makes the proposed reverse edge a cycle.
    f.forge()
        .set_dependency(
            &f.project,
            &reports.id,
            &export.id,
            Some("Reporting reads the exported records"),
        )
        .unwrap();

    let export = f.forge().get(&f.project, &export.id).unwrap();
    let runtime = analysis_runtime(
        &f,
        json!({
            "outputLanguage": "en",
            "message": "Export builds on storage and cannot precede reporting.",
            "dependencies": [
                {"prerequisiteId": storage.id, "rationale": "Rewritten by the agent"},
                {"prerequisiteId": reports.id, "rationale": "Would invert the reporting order"}
            ]
        }),
    );
    runtime
        .start_dependency_analysis(&f.project, &export.id, export.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let edges = f
        .forge()
        .snapshot(&f.project)
        .unwrap()
        .dependencies
        .into_iter()
        .filter(|edge| edge.feature_id == export.id)
        .collect::<Vec<_>>();
    assert_eq!(
        edges.len(),
        1,
        "the cyclic proposal is skipped, not applied"
    );
    let kept = &edges[0];
    assert_eq!(kept.prerequisite_id, storage.id);
    assert_eq!(kept.origin, DependencyOrigin::Human);
    assert_eq!(
        kept.rationale, "Confirmed by hand after reviewing the schema",
        "an agent pass must never rewrite a human rationale"
    );
    let turn = runtime
        .history(&f.project, &export.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Dependencies)
        .unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.assistant_message.unwrap().contains("Skipped"));
}

#[tokio::test]
async fn dependency_analysis_waits_for_triage() {
    let f = Fixture::new();
    let storage = f.feature("Storage layer");
    let export = f.feature("Export workflow");
    let runtime = analysis_runtime(
        &f,
        json!({"outputLanguage":"en","message":"n/a","dependencies":[{"prerequisiteId":storage.id,"rationale":"Needed first"}]}),
    );
    assert!(
        runtime
            .start_dependency_analysis(&f.project, &export.id, export.revision, &id())
            .is_err(),
        "an untriaged feature has no structural level to reason about"
    );
}

#[tokio::test]
async fn an_analysis_and_a_chat_turn_cannot_run_at_the_same_time() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    let (runtime, gateway) = planning_runtime(&f, &feature);
    let turn = runtime
        .start(&f.project, &feature.id, feature.revision, &id(), "Refine")
        .unwrap();
    gateway.entered.acquire().await.unwrap().forget();

    // The chat turn holds the feature, so the analysis is refused rather than
    // racing it -- both write the same evaluation column.
    assert!(
        runtime
            .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
            .is_err()
    );
    assert!(runtime.cancel(&turn));
    gateway.release.add_permits(1);
    runtime.wait_for_idle().await;
}

#[tokio::test]
async fn analysis_turns_stay_out_of_the_discovery_transcript() {
    let f = Fixture::new();
    let feature = f.feature("Export workflow");
    let runtime = analysis_runtime(&f, triage_payload("archive"));
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let history = runtime.history(&f.project, &feature.id).unwrap();
    // Stored alongside the chat, but tagged so the transcript and, more
    // importantly, the six-turn conversation window can exclude it.
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].kind, TurnKind::Triage);
    assert_eq!(
        history
            .iter()
            .filter(|turn| turn.kind == TurnKind::Discovery)
            .count(),
        0
    );
}

#[tokio::test]
async fn triage_analysis_never_recreates_tasks_for_an_approved_feature() {
    let f = Fixture::new();
    let subject = f.feature("Export workflow");
    f.forge()
        .approve(&f.project, &subject.id, subject.revision)
        .unwrap();
    let before = f.tasks().list(&f.project).unwrap();
    assert_eq!(before.len(), 1);

    // The exact shape of the regression: the feature is already approved and its
    // tasks may be in delivery, and the analysis recommends approving again.
    let runtime = analysis_runtime(&f, triage_payload("approve"));
    runtime
        .start_triage_analysis(&f.project, &subject.id, subject.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let after = f.tasks().list(&f.project).unwrap();
    assert_eq!(
        after, before,
        "re-approving supersedes the delivered tasks and inserts a duplicate of each"
    );
    assert!(after.iter().all(|t| t.state != "superseded"));

    // The evaluation still lands -- declining the approval must not cost the
    // developer the judgement they asked for.
    let stored = f.forge().get(&f.project, &subject.id).unwrap();
    assert_eq!(stored.evaluation.impact, Some(4));
    assert_eq!(stored.approved_revision, Some(subject.revision));

    let turn = runtime
        .history(&f.project, &subject.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Triage)
        .unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.assistant_message.unwrap().contains("already approved"));
}

#[test]
fn apply_approval_is_idempotent_on_the_approved_revision() {
    let f = Fixture::new();
    let subject = f.feature("Export workflow");
    f.forge()
        .approve(&f.project, &subject.id, subject.revision)
        .unwrap();
    let before = f.tasks().list(&f.project).unwrap();

    // Called directly, bypassing the guard `approve` keeps for its own callers.
    // This is the path the agent turn commit takes, so the protection has to
    // live here too and not only in the public method.
    let db = f.service.connection().unwrap();
    let approved = feature(&db, &f.project, &subject.id).unwrap();
    apply_approval(&db, &f.project, &approved, subject.revision).unwrap();

    assert_eq!(f.tasks().list(&f.project).unwrap(), before);
}

#[test]
fn apply_approval_reuses_a_done_tasks_id_instead_of_duplicating_it() {
    let f = Fixture::new();
    let record = f
        .forge()
        .create(CreateFeatureRequest {
            project_id: f.project.clone(),
            request_id: id(),
            title: "Local ToDo app".into(),
            idea: "Add a local ToDo list rendered in the browser".into(),
        })
        .unwrap();
    let architecture = draft("Define lightweight local browser architecture");
    let brief = FeatureBrief {
        objective: "Deliver a local ToDo app".into(),
        audience: "Project developers".into(),
        behavior: "Render and persist ToDo items in the browser".into(),
        scope: "Bounded validated workflow".into(),
        criteria: vec![criterion()],
        tasks: vec![architecture.clone()],
        coverage: "unavailable".into(),
        ..Default::default()
    };
    let record = f
        .forge()
        .revise(&f.project, &record.id, record.revision, brief)
        .unwrap();
    f.forge()
        .approve(&f.project, &record.id, record.revision)
        .unwrap();
    let delivered = f.tasks().list(&f.project).unwrap();
    assert_eq!(delivered.len(), 1);
    let delivered_id = delivered[0].id.clone();
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE work_tasks SET state='done' WHERE id=?1",
        [&delivered_id],
    )
    .unwrap();

    // The Feature Agent "fixes" the brief on a later turn, re-describing the
    // already-delivered task verbatim (it has no way to tell its own past
    // proposal from the finished task) alongside a genuinely new one that
    // depends on it.
    let record = feature(&db, &f.project, &record.id).unwrap();
    let mut wiring = draft("Wire the ToDo list to local storage");
    wiring.dependencies = vec!["proposal:1".into()];
    let brief = FeatureBrief {
        tasks: vec![architecture, wiring],
        ..record.brief.clone()
    };
    let record = f
        .forge()
        .revise(&f.project, &record.id, record.revision, brief)
        .unwrap();
    let record = f
        .forge()
        .approve(&f.project, &record.id, record.revision)
        .unwrap();
    f.forge()
        .move_to_wave(&f.project, &record.id, Wave::Current, 0)
        .unwrap();

    let tasks = f.tasks().list(&f.project).unwrap();
    let matching: Vec<_> = tasks
        .iter()
        .filter(|t| t.draft.title == "Define lightweight local browser architecture")
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "must not duplicate the already-done task: {tasks:?}"
    );
    assert_eq!(matching[0].id, delivered_id);
    assert_eq!(matching[0].state, "done");

    let wiring_task = tasks
        .iter()
        .find(|t| t.draft.title == "Wire the ToDo list to local storage")
        .unwrap();
    assert_eq!(wiring_task.draft.dependencies, vec![delivered_id]);

    // Dispatching the new task alone, without the done one in the same batch,
    // must not raise "Task prerequisites must be completed or included in
    // this batch": that was the observed symptom when the duplicate's fresh
    // (non-done) id was left as the dependency target instead.
    f.tasks()
        .dispatch(f.dispatch(std::slice::from_ref(wiring_task)))
        .unwrap();
}

// ADR-022 clarification loop (P1/A1.2): the Feature Agent is now instructed to
// name explicit workspace-relative paths in a task's title/description. This
// proves that path does not need a new field or a validation change: `text()`
// (the only gate `validate_task` runs on `description`) has no character
// restriction that would reject a path, and `explicit_paths()` (the function
// the dispatch gate in M1/A1.3 and the composed pipeline both already call on
// title+description) extracts it unchanged.
#[test]
fn a_task_description_naming_an_explicit_path_passes_validation_and_is_extracted() {
    let mut task = draft("Reject expired tokens");
    task.description =
        "Change src/auth.rs so expired tokens fail; cover it in tests/auth_test.rs".into();
    validate_task(&task).expect("a path in the description must not fail validation");
    let paths = crate::orchestration::composition::recipes::explicit_paths(&format!(
        "{} {}",
        task.title, task.description
    ));
    assert_eq!(
        paths.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        vec!["src/auth.rs", "tests/auth_test.rs"]
    );
}

#[test]
fn a_task_description_with_no_path_still_passes_validation() {
    // The greenfield/no-sources case: the prompt tells the agent to say so
    // instead of inventing a path, which means an ordinary prose description
    // must remain admissible.
    let task = draft("Sketch the initial module layout");
    validate_task(&task).expect("a description with no path is still a valid task");
    assert!(
        crate::orchestration::composition::recipes::explicit_paths(&format!(
            "{} {}",
            task.title, task.description
        ))
        .is_empty()
    );
}

// ADR-022 clarification loop (P1/A1.3): the dispatch-time file-path
// anchoring gate. It only runs for composed batches (`pipeline_version.
// supports_composition()`, same scope as the pre-existing acceptance-criteria
// gate right beside it), so every test here opts the fixture project in.
fn enable_composition(f: &Fixture) {
    f.service
        .update_composition_settings(
            &f.project,
            crate::orchestration::composition::settings::CompositionSettings {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn empty_repository_feature_dispatch_plans_files_without_reopening_approved_scope() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::create_dir_all(f.workspace.path().join("docs")).unwrap();
    std::fs::write(
        f.workspace.path().join("docs/PROJECT_AGENT.md"),
        "# Project\n",
    )
    .unwrap();
    let feature = f.feature("Define product vision and MVP boundaries");
    let mut brief = feature.brief.clone();
    brief.coverage = "complete".into();
    brief.tasks[0].kind = TaskKind::Foundation;
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    let approved = f
        .forge()
        .move_to_wave(&f.project, &feature.id, Wave::Current, 0)
        .unwrap();
    let selected = f.tasks().list(&f.project).unwrap();
    let pulse = f
        .tasks()
        .dispatch(f.dispatch(&selected))
        .expect("a repository without code must plan its own file destinations");
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    let value = serde_json::to_value(&manifest).unwrap();
    assert!(!value["taskDestinations"].as_array().unwrap().is_empty());
    assert_eq!(
        manifest.tasks, selected,
        "destination planning must not rewrite approved drafts"
    );
    assert_eq!(manifest.features[0].brief, approved.brief);
    assert_eq!(
        manifest.features[0].approved_revision,
        Some(approved.revision)
    );
}

#[test]
fn manual_file_override_is_frozen_in_the_batch_without_changing_the_task() {
    let f = Fixture::new();
    enable_composition(&f);
    let task = f.add("Create the account view");
    let mut request = f.dispatch(std::slice::from_ref(&task));
    request.tasks[0].manual_path_hint = Some("src/account.js".into());
    let pulse = f.tasks().dispatch(request).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    let value = serde_json::to_value(&manifest).unwrap();
    assert_eq!(value["taskDestinations"][0]["paths"][0], "src/account.js");
    assert_eq!(manifest.tasks[0], task);
}

#[test]
fn directory_and_outside_workspace_overrides_cannot_confirm_a_file() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::create_dir_all(f.workspace.path().join("src")).unwrap();
    let task = f.add("Create the account view");
    for path in [
        "src",
        "../account.js",
        "C:/outside/account.js",
        ".env",
        "docs/REVIEW.md",
    ] {
        let mut request = f.dispatch(std::slice::from_ref(&task));
        request.tasks[0].manual_path_hint = Some(path.into());
        assert!(
            f.tasks().dispatch(request).is_err(),
            "invalid file override accepted: {path}"
        );
    }
    assert!(
        f.service
            .list_pulsations(ListPulsationsRequest {
                project_id: f.project
            })
            .unwrap()
            .pulsations
            .is_empty()
    );
}

#[test]
fn dispatch_budgets_selected_context_and_preserves_the_complete_approved_backlog() {
    for composed in [false, true] {
        let f = Fixture::new();
        if composed {
            enable_composition(&f);
        }
        let feature = f.feature("Document product vision");
        let mut brief = feature.brief.clone();
        let mut future = draft("Future implementation");
        future.description = "Detailed future behavior. ".repeat(700);
        brief.tasks.push(future);
        let feature = f
            .forge()
            .revise(&f.project, &feature.id, feature.revision, brief)
            .unwrap();
        f.forge()
            .approve(&f.project, &feature.id, feature.revision)
            .unwrap();
        let approved = f
            .forge()
            .move_to_wave(&f.project, &feature.id, Wave::Current, 0)
            .unwrap();
        let task = f
            .tasks()
            .list(&f.project)
            .unwrap()
            .into_iter()
            .find(|task| task.draft.title == "Document product vision")
            .unwrap();
        let request = f.dispatch(&[task]);
        let pulse = f.tasks().dispatch(request.clone()).expect(
            "unselected backlog is not sent to the agents and must not consume the context budget",
        );
        assert_eq!(
            f.tasks().dispatch(request).unwrap().id,
            pulse.id,
            "dispatch replay remains idempotent"
        );
        let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
            .unwrap()
            .unwrap();
        assert_eq!(manifest.tasks.len(), 1);
        assert_eq!(manifest.features[0].brief, approved.brief);
        assert!(serde_json::to_string(&manifest).unwrap().len() > 16_000);
    }
}

#[test]
fn required_context_overflow_reports_capacity_and_rolls_back_dispatch() {
    let f = Fixture::new();
    enable_composition(&f);
    let feature = f.feature("Document product vision");
    let mut brief = feature.brief.clone();
    brief.behavior = "x".repeat(35_000);
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    f.forge()
        .move_to_wave(&f.project, &feature.id, Wave::Current, 0)
        .unwrap();
    let tasks = f.tasks().list(&f.project).unwrap();
    let error = f
        .tasks()
        .dispatch(f.dispatch(&tasks))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("characters required, 32000 available"),
        "{error}"
    );
    assert!(
        f.service
            .list_pulsations(ListPulsationsRequest {
                project_id: f.project.clone()
            })
            .unwrap()
            .pulsations
            .is_empty()
    );
    assert!(
        f.tasks()
            .list(&f.project)
            .unwrap()
            .iter()
            .all(|task| task.state == "ready")
    );
}

#[test]
fn dispatch_resolves_a_file_when_the_task_has_no_path_in_an_existing_repository() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::write(f.workspace.path().join("existing.rs"), "fn x() {}\n").unwrap();
    let task = f.add("Fix the thing");
    let pulse = f
        .tasks()
        .dispatch(f.dispatch(&[task]))
        .expect("the application must resolve files instead of asking the developer");
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert!(!manifest.task_destinations[0].paths.is_empty());
    assert_eq!(
        manifest.path_confirmation_source,
        PathConfirmationSource::ForgeGate
    );
}

#[test]
fn dispatch_proceeds_and_freezes_an_automatic_file_plan_on_a_greenfield_workspace() {
    let f = Fixture::new();
    enable_composition(&f);
    // Fixture::new's workspace starts empty: no code files, so this loose
    // task qualifies for the greenfield exception without a path.
    let task = f.add("Sketch the initial layout");
    let pulse = f.tasks().dispatch(f.dispatch(&[task])).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        manifest.path_confirmation_source,
        PathConfirmationSource::ForgeGate
    );
}

#[test]
fn dispatch_proceeds_and_records_forge_gate_when_a_task_names_an_explicit_path() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::create_dir_all(f.workspace.path().join("src")).unwrap();
    std::fs::write(f.workspace.path().join("src/existing.rs"), "fn x() {}\n").unwrap();
    let mut with_path = draft("Fix the thing");
    with_path.description = "Update src/existing.rs to fix the bug".into();
    let task = f
        .tasks()
        .create(CreateTasksRequest {
            project_id: f.project.clone(),
            request_id: id(),
            tasks: vec![with_path],
        })
        .unwrap()
        .remove(0);
    let pulse = f.tasks().dispatch(f.dispatch(&[task])).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        manifest.path_confirmation_source,
        PathConfirmationSource::ForgeGate
    );
}

#[test]
fn dispatch_proceeds_when_a_manual_path_hint_satisfies_the_gate() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::write(f.workspace.path().join("existing.rs"), "fn x() {}\n").unwrap();
    let task = f.add("Fix the thing");
    let mut request = f.dispatch(&[task]);
    request.tasks[0].manual_path_hint = Some("existing.rs".into());
    let pulse = f.tasks().dispatch(request).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        manifest.path_confirmation_source,
        PathConfirmationSource::ForgeGate
    );
}

#[test]
fn dispatch_resolves_files_independently_of_a_feature_coverage_label() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::write(f.workspace.path().join("existing.rs"), "fn x() {}\n").unwrap();
    let feature = f.approved("Greenfield feature");
    let task = f
        .tasks()
        .list(&f.project)
        .unwrap()
        .into_iter()
        .find(|t| t.draft.feature_id.as_ref() == Some(&feature.id))
        .unwrap();
    let pulse = f.tasks().dispatch(f.dispatch(&[task])).unwrap();
    let manifest = pipeline::manifest(&f.service.connection().unwrap(), &pulse.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        manifest.path_confirmation_source,
        PathConfirmationSource::ForgeGate
    );
}

#[test]
fn preview_dispatch_gate_matches_the_real_gate_without_dispatching() {
    let f = Fixture::new();
    enable_composition(&f);
    std::fs::write(f.workspace.path().join("existing.rs"), "fn x() {}\n").unwrap();
    let task = f.add("Fix the thing");
    let request = f.dispatch(std::slice::from_ref(&task));
    let status = f
        .tasks()
        .preview_dispatch_gate(&f.project, &request.tasks)
        .unwrap();
    assert!(!status.blocked);
    assert!(!status.greenfield);
    assert!(status.tasks_missing_paths.is_empty());
    assert!(
        f.service
            .list_pulsations(ListPulsationsRequest {
                project_id: f.project.clone()
            })
            .unwrap()
            .pulsations
            .is_empty(),
        "preview must not itself dispatch"
    );

    let mut with_hint = f.dispatch(&[task]);
    with_hint.tasks[0].manual_path_hint = Some("existing.rs".into());
    let status = f
        .tasks()
        .preview_dispatch_gate(&f.project, &with_hint.tasks)
        .unwrap();
    assert!(!status.blocked);
    assert!(status.tasks_missing_paths.is_empty());
    f.tasks().dispatch(with_hint).unwrap();
}

#[test]
fn request_path_clarification_reopens_incubation_and_blocks_reapproval() {
    let f = Fixture::new();
    let feature = f.approved("Needs a path");
    let task = f
        .tasks()
        .list(&f.project)
        .unwrap()
        .into_iter()
        .find(|t| t.draft.feature_id.as_ref() == Some(&feature.id))
        .unwrap();
    f.forge()
        .request_path_clarification(&f.project, &feature.id, &task.draft.title)
        .unwrap();
    let reopened = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(reopened.state, FeatureState::Incubating);
    assert_eq!(reopened.brief.pending_decisions.len(), 1);
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, reopened.revision)
            .is_err(),
        "pending_decisions must block reapproval until answered"
    );
}

// ---------------------------------------------------------------------------
// Failure explanation and host repair (ADR-016, 2026-09-29)
// ---------------------------------------------------------------------------

/// Answers with the next scripted reply (the last one repeats) and keeps every
/// prompt it was sent, so a test can read what the agent was told.
struct ScriptedGateway {
    responses: std::sync::Mutex<std::collections::VecDeque<String>>,
    prompts: std::sync::Mutex<Vec<String>>,
    requests: std::sync::Mutex<Vec<crate::llm::LlmRequest>>,
}
impl ScriptedGateway {
    fn new(responses: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            responses: std::sync::Mutex::new(responses.into()),
            prompts: std::sync::Mutex::new(Vec::new()),
            requests: std::sync::Mutex::new(Vec::new()),
        })
    }
    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}
impl crate::llm::LlmGateway for ScriptedGateway {
    fn execute<'a>(
        &'a self,
        request: &'a crate::llm::LlmRequest,
        _cancellation: &'a CancellationToken,
    ) -> crate::llm::GatewayFuture<'a> {
        Box::pin(async move {
            use crate::llm::*;
            self.prompts
                .lock()
                .unwrap()
                .push(request.user_prompt.clone());
            self.requests.lock().unwrap().push(request.clone());
            let content = {
                let mut queue = self.responses.lock().unwrap();
                if queue.len() > 1 {
                    queue.pop_front().unwrap()
                } else {
                    queue.front().cloned().unwrap_or_default()
                }
            };
            Ok(LlmResponse {
                execution_id: request.execution_id.clone(),
                generation_id: request.generation_id.clone(),
                route_id: RouteId::new("fixture"),
                connection_id: ConnectionId::new("fixture"),
                provider_id: ProviderId::new("fixture"),
                model: "fixture".into(),
                request_payload: json!({}),
                response_payload: json!({}),
                content,
                usage: LlmUsage::default(),
                finish_reason: None,
                estimated_cost_usd: None,
            })
        })
    }
}

#[tokio::test]
async fn forge_requests_preserve_progressive_cli_budgets_and_independent_api_deadlines() {
    let f = Fixture::new();
    let gateway = ScriptedGateway::new(vec!["{}".into()]);
    let cancellation = CancellationToken::new();
    for role in [AgentRole::IntakeRouter, AgentRole::FeatureAgent] {
        let before = std::time::Instant::now();
        f.service
            .execute_feature_request(
                &f.project,
                "budget-fixture",
                role,
                "Intake",
                "Inspect supplied context".into(),
                json!({"type":"object"}),
                &cancellation,
                Some(gateway.as_ref()),
            )
            .await
            .unwrap();
        let requests = gateway.requests.lock().unwrap();
        let request = requests.last().unwrap();
        let budget = request
            .dispatch
            .cli_timeout
            .expect("Forge must supply a CLI budget");
        let policy = crate::agent_timeout::AgentTimeoutPolicy::for_role(role);
        assert_eq!(budget.policy, policy);
        assert!(budget.deadline >= before + policy.max_timeout());
        assert!(request.deadline >= before + policy.base_timeout());
        assert!(request.deadline < budget.deadline);
        assert!(request.pulsation_id.is_none());
    }
}

/// Fails every request the way a provider would.
struct FailingGateway(crate::llm::LlmErrorKind);
impl crate::llm::LlmGateway for FailingGateway {
    fn execute<'a>(
        &'a self,
        _request: &'a crate::llm::LlmRequest,
        _cancellation: &'a CancellationToken,
    ) -> crate::llm::GatewayFuture<'a> {
        Box::pin(async move {
            Err(
                crate::llm::LlmError::new(self.0, "the provider refused the request")
                    .with_target("fixture", "fixture", "fixture"),
            )
        })
    }
}

fn runtime_with(f: &Fixture, gateway: Arc<dyn crate::llm::LlmGateway>) -> Arc<FeatureAgentRuntime> {
    let mut runtime = FeatureAgentRuntime::new(
        f.service.clone(),
        Arc::new(crate::AppEventBus::default()),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    runtime.gateway_override = Some(gateway);
    Arc::new(runtime)
}

fn discovery_reply(feature: &Feature, message: &str, suggested: Vec<FeatureDependency>) -> String {
    let mut brief = feature.brief.clone();
    brief.pending_decisions.clear();
    let mut reply: serde_json::Value = serde_json::from_str(
        &json(&FeatureAgentResponse {
            output_language: "en".into(),
            message: message.into(),
            questions: vec![],
            question_details: vec![],
            brief,
            evaluation: Default::default(),
            suggested_dependencies: suggested,
        })
        .unwrap(),
    )
    .unwrap();
    reply["brief"]["assumptions"] = json!(brief_assumptions_for_wire(&feature.brief));
    // The model's schema has no `origin`: the host stamps it when it stores an edge.
    for dependency in reply["suggestedDependencies"].as_array_mut().unwrap() {
        dependency.as_object_mut().unwrap().remove("origin");
    }
    reply.to_string()
}

#[tokio::test]
async fn discovery_context_omits_old_rounds_without_losing_the_brief_or_latest_message() {
    let f = Fixture::new();
    let feature = f.feature("Study planner");
    let mut brief = feature.brief.clone();
    brief.scope = "Preserve the complete planning scope and its accepted constraints. ".repeat(90);
    brief.pending_decisions =
        vec!["Define the explicit file paths for the study planner task.".into()];
    let feature = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    for ordinal in 1..=6 {
        f.service.connection().unwrap().execute(
            "INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,assistant_message,kind,created_at,updated_at) VALUES(?1,?2,?3,?4,?1,'completed',?5,?6,'discovery','now','now')",
            params![id(),feature.id,feature.revision,ordinal,format!("Earlier developer answer {ordinal}"),"A prior explanation whose decisions are already kept in the evolving brief. ".repeat(55)],
        ).unwrap();
    }
    let gateway = ScriptedGateway::new(vec![discovery_reply(
        &feature,
        "Segue a proposta de caminho.",
        vec![],
    )]);
    let runtime = runtime_with(&f, gateway.clone());
    let latest = "Escolha um caminho padrão. 🧭 Preserve todos os critérios.";
    runtime
        .start(&f.project, &feature.id, feature.revision, &id(), latest)
        .unwrap();
    let turn = only_turn(&runtime, &f, &feature).await;
    assert_eq!(turn.status, "completed", "{:?}", turn.error);
    let prompts = gateway.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].chars().count() <= 16_000);
    let payload: serde_json::Value =
        serde_json::from_str(prompts[0].lines().last().unwrap()).unwrap();
    assert_eq!(payload["feature"], serde_json::to_value(&feature).unwrap());
    let conversation = payload["conversation"].as_array().unwrap();
    assert_eq!(conversation.last().unwrap()["userMessage"], latest);
    assert!(
        payload["contextOmissions"]["conversationTurns"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        payload["contextOmissions"]["notice"]
            .as_str()
            .unwrap()
            .contains("omitted")
    );
    assert_eq!(
        runtime.history(&f.project, &feature.id).unwrap().len(),
        7,
        "prompt projection must not delete persisted conversation rounds"
    );
}

#[tokio::test]
async fn discovery_context_never_truncates_required_scope_or_the_latest_developer_message() {
    for oversized_scope in [true, false] {
        let f = Fixture::new();
        let feature = f.feature("Required context");
        let feature = if oversized_scope {
            let mut brief = feature.brief.clone();
            brief.scope = "Mandatory scope must remain complete. ".repeat(400);
            f.forge()
                .revise(&f.project, &feature.id, feature.revision, brief)
                .unwrap()
        } else {
            feature
        };
        let latest = if oversized_scope {
            "Continue".into()
        } else {
            "Keep this developer request complete. ".repeat(400)
        };
        let gateway = ScriptedGateway::new(vec![discovery_reply(&feature, "Done", vec![])]);
        let runtime = runtime_with(&f, gateway.clone());
        runtime
            .start(&f.project, &feature.id, feature.revision, &id(), &latest)
            .unwrap();
        let turn = only_turn(&runtime, &f, &feature).await;
        assert_eq!(turn.status, "failed", "required scope: {oversized_scope}");
        assert_eq!(turn.failure.unwrap().kind, TurnFailureKind::ContextTooLarge);
        assert_eq!(turn.user_message, latest);
        assert!(gateway.requests.lock().unwrap().is_empty());
        assert_eq!(
            f.forge().get(&f.project, &feature.id).unwrap().brief,
            feature.brief
        );
    }
}

#[path = "path_clarification_tests.rs"]
mod path_clarification_tests;

fn suggestion(feature: &str, prerequisite: &str) -> FeatureDependency {
    FeatureDependency {
        feature_id: feature.into(),
        prerequisite_id: prerequisite.into(),
        rationale: "The interface work builds on the delivered workflow".into(),
        origin: DependencyOrigin::Agent,
    }
}

fn feature_task(f: &Fixture, feature: &Feature) -> WorkTask {
    f.tasks()
        .list(&f.project)
        .unwrap()
        .into_iter()
        .find(|task| task.draft.feature_id.as_ref() == Some(&feature.id))
        .unwrap()
}

async fn only_turn(
    runtime: &Arc<FeatureAgentRuntime>,
    f: &Fixture,
    feature: &Feature,
) -> FeatureTurn {
    runtime.wait_for_idle().await;
    runtime
        .history(&f.project, &feature.id)
        .unwrap()
        .into_iter()
        .next_back()
        .unwrap()
}

#[tokio::test]
async fn a_task_id_named_as_prerequisite_becomes_its_feature_instead_of_failing_the_reply() {
    let f = Fixture::new();
    let delivered = f.approved("ToDo list");
    let task = feature_task(&f, &delivered);
    let feature = f.feature("Interface update");
    let gateway = ScriptedGateway::new(vec![discovery_reply(
        &feature,
        "Vamos seguir com a interface.",
        vec![suggestion(&feature.id, &task.id)],
    )]);
    let runtime = runtime_with(&f, gateway);
    runtime
        .start(&f.project, &feature.id, feature.revision, &id(), "Sim")
        .unwrap();

    let turn = only_turn(&runtime, &f, &feature).await;
    assert_eq!(turn.status, "completed", "{:?}", turn.error);
    assert!(turn.failure.is_none());
    assert_eq!(turn.suggested_dependencies.len(), 1);
    assert_eq!(turn.suggested_dependencies[0].prerequisite_id, delivered.id);
    assert_eq!(turn.notices.len(), 1);
    assert!(turn.notices[0].contains("ToDo list"), "{:?}", turn.notices);
    assert!(
        !turn.notices[0].contains(&task.id) && !turn.notices[0].contains(&delivered.id),
        "notes name features by title, never by id"
    );
    assert!(
        turn.assistant_message.unwrap().contains("Vamos seguir"),
        "the agent's reply is kept"
    );
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.revision, feature.revision + 1, "the brief was saved");
}

#[tokio::test]
async fn unresolvable_dependency_suggestions_are_dropped_with_notes_and_the_reply_is_kept() {
    let f = Fixture::new();
    let delivered = f.approved("ToDo list");
    let own_task = f.feature("Interface update");
    let feature = f.forge().get(&f.project, &own_task.id).unwrap();
    let gateway = ScriptedGateway::new(vec![discovery_reply(
        &feature,
        "Segue o plano.",
        vec![
            suggestion(&feature.id, "no-such-identifier"),
            suggestion(&feature.id, &feature.id),
            suggestion(&delivered.id, &delivered.id),
            suggestion(&feature.id, &delivered.id),
            suggestion(&feature.id, &delivered.id),
        ],
    )]);
    let runtime = runtime_with(&f, gateway);
    runtime
        .start(&f.project, &feature.id, feature.revision, &id(), "Continue")
        .unwrap();

    let turn = only_turn(&runtime, &f, &feature).await;
    assert_eq!(turn.status, "completed", "{:?}", turn.error);
    assert_eq!(
        turn.suggested_dependencies.len(),
        1,
        "the valid suggestion survives once, duplicates collapse"
    );
    assert_eq!(turn.suggested_dependencies[0].prerequisite_id, delivered.id);
    assert_eq!(turn.notices.len(), 3, "{:?}", turn.notices);
    assert!(
        turn.notices
            .iter()
            .all(|note| !note.contains("no-such-identifier"))
    );
}

#[tokio::test]
async fn dependency_analysis_repairs_a_task_id_to_its_feature() {
    let f = Fixture::new();
    let storage = f.approved("Storage layer");
    let task = feature_task(&f, &storage);
    let export = f.feature("Export workflow");
    let triage = analysis_runtime(&f, triage_payload("archive"));
    triage
        .start_triage_analysis(&f.project, &export.id, export.revision, &id())
        .unwrap();
    triage.wait_for_idle().await;

    let export = f.forge().get(&f.project, &export.id).unwrap();
    let runtime = analysis_runtime(
        &f,
        json!({
            "outputLanguage": "en",
            "message": "Export builds on storage.",
            "dependencies": [{"prerequisiteId": task.id, "rationale": "Export reads what storage keeps"}]
        }),
    );
    runtime
        .start_dependency_analysis(&f.project, &export.id, export.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;

    let turn = runtime
        .history(&f.project, &export.id)
        .unwrap()
        .into_iter()
        .find(|turn| turn.kind == TurnKind::Dependencies)
        .unwrap();
    assert_eq!(turn.status, "completed", "{:?}", turn.error);
    assert_eq!(turn.notices.len(), 1, "{:?}", turn.notices);
    let edges = f.forge().snapshot(&f.project).unwrap().dependencies;
    assert!(
        edges
            .iter()
            .any(|edge| edge.feature_id == export.id && edge.prerequisite_id == storage.id),
        "the repaired edge is applied against the owning feature"
    );
}

#[tokio::test]
async fn a_rejected_reply_records_a_typed_failure_and_the_next_prompt_reports_it() {
    let f = Fixture::new();
    let delivered = f.approved("ToDo list");
    let feature = f.feature("Interface update");
    let mut portuguese = serde_json::from_str::<serde_json::Value>(&discovery_reply(
        &feature,
        "Segue o plano.",
        vec![],
    ))
    .unwrap();
    portuguese["brief"]["objective"] =
        json!("Esta funcionalidade deve permitir que o usuário atualize toda a interface");
    let gateway = ScriptedGateway::new(vec![
        portuguese.to_string(),
        discovery_reply(
            &feature,
            "Desculpe, refiz a especificação em inglês.",
            vec![],
        ),
    ]);
    let runtime = runtime_with(&f, gateway.clone());
    runtime
        .start(&f.project, &feature.id, feature.revision, &id(), "Continue")
        .unwrap();
    let failed = only_turn(&runtime, &f, &feature).await;
    assert_eq!(failed.status, "failed");
    let failure = failed.failure.clone().expect("failure is recorded");
    assert_eq!(failure.kind, TurnFailureKind::ReplyLanguage);
    assert!(!failure.technical.is_empty());
    assert_eq!(failed.error.as_deref(), Some(failure.technical.as_str()));
    let history = runtime.history(&f.project, &feature.id).unwrap();
    let (turn_id, actions) = failure_actions(&history, TurnKind::Discovery).unwrap();
    assert_eq!(turn_id, failed.id);
    assert!(actions.retry && actions.ask_agent);

    // The developer asks the agent about it: the prompt tells the agent what
    // the host could not accept, in words, with no raw error and no ids.
    runtime
        .start(
            &f.project,
            &feature.id,
            feature.revision,
            &id(),
            "Your last reply could not be applied. Explain what went wrong.",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    let prompts = gateway.prompts();
    assert_eq!(prompts.len(), 2);
    assert!(
        !prompts[0].contains("hostNotice\":"),
        "nothing had failed yet"
    );
    let asked = &prompts[1];
    assert!(asked.contains("\"hostNotice\""), "{asked}");
    assert!(asked.contains("English-only rule"));
    assert!(!asked.contains(&failure.technical));
    assert!(
        asked.contains(&format!("\"featureId\":\"{}\"", delivered.id)),
        "knownTasks names the feature that owns each task"
    );

    // Once the agent has answered, the failure is history, not news.
    runtime
        .start(
            &f.project,
            &feature.id,
            feature.revision + 1,
            &id(),
            "Thanks",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    let later = gateway.prompts();
    assert_eq!(later.len(), 3);
    assert!(!later[2].contains("\"hostNotice\":"), "{}", later[2]);
    let history = runtime.history(&f.project, &feature.id).unwrap();
    assert!(failure_actions(&history, TurnKind::Discovery).is_none());
}

#[tokio::test]
async fn unreadable_and_provider_failures_are_typed_where_they_happen() {
    let f = Fixture::new();
    let feature = f.feature("Interface update");
    let runtime = runtime_with(
        &f,
        ScriptedGateway::new(vec!["this is not json at all".into()]),
    );
    runtime
        .start(&f.project, &feature.id, feature.revision, &id(), "Continue")
        .unwrap();
    let turn = only_turn(&runtime, &f, &feature).await;
    assert_eq!(turn.status, "failed");
    assert_eq!(turn.failure.unwrap().kind, TurnFailureKind::ReplyUnreadable);

    for (kind, expected, ask_agent) in [
        (
            crate::llm::LlmErrorKind::Authentication,
            TurnFailureKind::ProviderSetup,
            false,
        ),
        (
            crate::llm::LlmErrorKind::Timeout,
            TurnFailureKind::ProviderTransient,
            false,
        ),
    ] {
        let f = Fixture::new();
        let feature = f.feature("Interface update");
        let runtime = runtime_with(&f, Arc::new(FailingGateway(kind)));
        runtime
            .start(&f.project, &feature.id, feature.revision, &id(), "Continue")
            .unwrap();
        let turn = only_turn(&runtime, &f, &feature).await;
        assert_eq!(turn.status, "failed");
        let failure = turn.failure.clone().unwrap();
        assert_eq!(failure.kind, expected);
        assert_eq!(failure.subject.as_deref(), Some("fixture"));
        let history = runtime.history(&f.project, &feature.id).unwrap();
        let (_, actions) = failure_actions(&history, TurnKind::Discovery).unwrap();
        assert!(actions.retry);
        assert_eq!(
            actions.ask_agent, ask_agent,
            "the agent is only asked about replies it wrote"
        );
    }
}

#[tokio::test]
async fn a_cancelled_turn_is_not_an_error() {
    let f = Fixture::new();
    let feature = f.feature("Export records");
    let (runtime, gateway) = planning_runtime(&f, &feature);
    let turn = runtime
        .start(
            &f.project,
            &feature.id,
            feature.revision,
            &id(),
            "Discuss export",
        )
        .unwrap();
    gateway.entered.acquire().await.unwrap().forget();
    assert!(runtime.cancel(&turn));
    runtime.wait_for_idle().await;
    let history = runtime.history(&f.project, &feature.id).unwrap();
    assert_eq!(history[0].status, "cancelled");
    assert_eq!(
        history[0].failure.as_ref().unwrap().kind,
        TurnFailureKind::Cancelled
    );
    assert!(failure_actions(&history, TurnKind::Discovery).is_none());
}

#[test]
fn turns_written_before_typed_failures_are_classified_when_read() {
    let f = Fixture::new();
    let feature = f.feature("Plan export");
    let db = f.service.connection().unwrap();
    db.execute("INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,error,created_at,updated_at) VALUES('old',?1,?2,1,'r1','failed','Answers','Suggested dependency was not supplied by the host','now','now')", params![feature.id, feature.revision]).unwrap();
    db.execute("INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,error,created_at,updated_at) VALUES('older',?1,?2,2,'r2','failed','Continue','expected value at line 1 column 1','now','now')", params![feature.id, feature.revision]).unwrap();
    let history =
        FeatureAgentRuntime::history_from_connection(&db, &f.project, &feature.id).unwrap();
    assert_eq!(
        history[0].failure.as_ref().unwrap().kind,
        TurnFailureKind::DependencyUnresolved
    );
    assert_eq!(
        history[1].failure.as_ref().unwrap().kind,
        TurnFailureKind::ReplyUnreadable
    );
    assert_eq!(
        history[0].error.as_deref(),
        Some("Suggested dependency was not supplied by the host"),
        "the stored text is untouched"
    );
}

// ADR-034 D1: the Forge snapshot tells the batch composer whether the
// project's new batches get the review policy (composition on) or not.
#[test]
fn the_forge_snapshot_reports_whether_new_batches_are_composed() {
    let f = Fixture::new();
    // A project that never touched the setting runs earlier pipelines.
    assert!(!f.forge().snapshot(&f.project).unwrap().composition_enabled);
    enable_composition(&f);
    assert!(f.forge().snapshot(&f.project).unwrap().composition_enabled);
    f.service
        .update_composition_settings(
            &f.project,
            crate::orchestration::composition::settings::CompositionSettings::default(),
        )
        .unwrap();
    assert!(!f.forge().snapshot(&f.project).unwrap().composition_enabled);
    // A snapshot serialized before the field existed still reads, as off.
    let mut earlier = serde_json::to_value(f.forge().snapshot(&f.project).unwrap()).unwrap();
    earlier
        .as_object_mut()
        .unwrap()
        .remove("compositionEnabled")
        .unwrap();
    let decoded: crate::feature_forge::ForgeSnapshot = serde_json::from_value(earlier).unwrap();
    assert!(!decoded.composition_enabled);
}

// ---------------------------------------------------------------------------
// Pre-flight architectural conformance (ADR-034 M6)
// ---------------------------------------------------------------------------

use crate::feature_forge::preflight::{
    DecisionInputsState, PreflightAction, PreflightResolution, SKY_INDEX_UNAVAILABLE_NOTE,
};

const NATIVE_DECISION_TEXT: &str = "The app is one Rust process; no Electron, no IPC.";

impl Fixture {
    fn write(&self, relative: &str, content: &str) {
        let path = self.workspace.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn seed_sky_decision_constellation(
        &self,
        rel_path: &str,
        title: &str,
        stars: &[(&str, ikore_sky::observatory::StarKind)],
    ) -> (ikore_sky::observatory::ConstellationId, Vec<String>) {
        use ikore_sky::observatory::{
            ConstellationType, EnsureConstellationInput, StarAuthor, StarPublishMutation,
            ensure_constellation, load_observatory_snapshot, publish_star_mutations,
        };
        let root = self.workspace.path();
        let ensured = ensure_constellation(
            root,
            &EnsureConstellationInput {
                relative_path: rel_path.to_owned(),
                constellation_type: ConstellationType::Decision,
                title: title.to_owned(),
                region: None,
            },
        )
        .unwrap();
        let mutations: Vec<_> = stars
            .iter()
            .map(|(text, kind)| StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Decision".to_owned(),
                kind: *kind,
                text: (*text).to_owned(),
                primary_coordinate: None,
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Human,
                pulse_id: None,
            })
            .collect();
        let published = publish_star_mutations(root, rel_path, &mutations).unwrap();
        assert!(published.conflicts.is_empty(), "{:?}", published.conflicts);
        let snap = load_observatory_snapshot(root).unwrap();
        let note = snap
            .constellations
            .iter()
            .find(|c| c.id == ensured.id)
            .unwrap();
        let ids = note.stars.iter().map(|s| s.id.0.clone()).collect();
        self.reindex_sky(rel_path);
        (ensured.id, ids)
    }

    fn reindex_sky(&self, rel_path: &str) {
        let app = crate::sky_host::app::SkyApp::new_with(self.service.database_path(), None, false);
        app.ensure_project(&self.project, self.workspace.path())
            .unwrap();
        app.reindex_after_human_edit(
            &self.project,
            self.workspace.path(),
            &format!("observatory/{rel_path}"),
        )
        .unwrap();
    }

    /// One Sky decision Constellation (with a quarantined second Star), one legacy
    /// decision note on disk that must be ignored, and the project agent file.
    fn decisions(&self) {
        self.write("PROJECT_AGENT.md", "Work in small, reviewed steps.\n");
        let (_con_id, star_ids) = self.seed_sky_decision_constellation(
            "decisions/a-native.md",
            "Native Rust",
            &[
                (
                    NATIVE_DECISION_TEXT,
                    ikore_sky::observatory::StarKind::Decision,
                ),
                (
                    "Use Electron for the shell.",
                    ikore_sky::observatory::StarKind::Decision,
                ),
            ],
        );
        // Quarantine the second Star in the active Sky generation so it is excluded.
        let index_dir = self.service.database_path().parent().unwrap().join("sky");
        let [index_file, ..] =
            ikore_sky::index::sky_index_artifact_paths(&index_dir, &self.project).unwrap();
        let index_db = rusqlite::Connection::open(index_file).unwrap();
        index_db
            .execute(
                "UPDATE stars SET state='quarantined' WHERE id=?1 AND to_generation IS NULL",
                [&star_ids[1]],
            )
            .unwrap();
        // Legacy note under knowledge/obsidian/decisions/ must never be read (4-Q120).
        let legacy_path = std::path::Path::new("knowledge")
            .join("obsidian")
            .join("decisions")
            .join("legacy-ignored.md");
        std::fs::create_dir_all(self.workspace.path().join(&legacy_path).parent().unwrap())
            .unwrap();
        std::fs::write(
            self.workspace.path().join(&legacy_path),
            "---\ntype: decision\nstatus: accepted\n---\n# Legacy Vault ADR\nLEGACY_DECISION_SENTINEL_MUST_NOT_APPEAR\n",
        )
        .unwrap();
    }
}

fn triage_with_conflicts(recommendation: &str, conflicts: Value) -> String {
    let mut payload = triage_payload(recommendation);
    payload["architectureConflicts"] = conflicts;
    json(&payload).unwrap()
}

fn blocking_native() -> Value {
    json!([{
        "decisionRef": "decision_1",
        "conflict": "The feature adds an Electron helper process, which the native Rust decision rules out.",
        "severity": "blocking"
    }])
}

async fn triaged(f: &Fixture, feature: &Feature, reply: String) -> Arc<ScriptedGateway> {
    let gateway = ScriptedGateway::new(vec![reply]);
    let runtime = runtime_with(f, gateway.clone());
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    runtime.wait_for_idle().await;
    gateway
}

#[tokio::test]
async fn greenfield_principles_reach_the_triage_prompt_and_finding() {
    let f = Fixture::new();
    crate::workspace_service::bootstrap_greenfield_workspace(f.workspace.path()).unwrap();
    let feature = f.feature("Export workflow");
    let gateway = triaged(&f, &feature, triage_with_conflicts("approve", json!([]))).await;
    let prompts = gateway.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("### `project_agent` (docs/PROJECT_AGENT.md)"));
    assert!(prompts[0].contains("Greenfield project initialized by Ikore."));
    let snapshot = f.forge().snapshot(&f.project).unwrap();
    assert_eq!(
        snapshot.preflight[0].inputs.handle_path("project_agent"),
        Some("docs/PROJECT_AGENT.md"),
    );
}

#[tokio::test]
async fn triage_reads_the_accepted_decisions_and_a_blocking_conflict_stops_approval() {
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    let gateway = triaged(
        &f,
        &feature,
        triage_with_conflicts("approve", blocking_native()),
    )
    .await;

    // The Sky decision Constellation and the agent file reach the model under their
    // handles; the quarantined Star and the legacy decision note on disk do not.
    let prompt = gateway.prompts().pop().unwrap();
    assert!(prompt.contains("ARCHITECTURAL CONFORMANCE"));
    assert!(prompt.contains("### `project_agent` (PROJECT_AGENT.md)"));
    assert!(prompt.contains("### `decision_1` (observatory/decisions/a-native.md)"));
    assert!(prompt.contains("no Electron, no IPC"));
    assert!(!prompt.contains("Use Electron for the shell"));
    assert!(!prompt.contains("LEGACY_DECISION_SENTINEL_MUST_NOT_APPEAR"));

    // The approve recommendation is not applied over a blocking conflict.
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.state, FeatureState::InTriage);
    assert_eq!(stored.approved_revision, None);
    assert_eq!(stored.evaluation.impact, Some(4), "the verdict survives");
    let snapshot = f.forge().snapshot(&f.project).unwrap();
    let finding = &snapshot.preflight[0];
    assert_eq!(finding.feature_revision, feature.revision);
    assert_eq!(finding.blocking, 1);
    assert_eq!(finding.resolution, PreflightResolution::Pending);
    assert_eq!(
        finding.decision_path(&finding.conflicts[0]),
        Some("observatory/decisions/a-native.md")
    );
    assert_eq!(finding.inputs.delivered().count(), 2);
    // Only paths and digests are recorded, never the decisions' text.
    let stored_inputs: String = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT inputs_json FROM forge_preflight_findings WHERE id=?1",
            [&finding.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!stored_inputs.contains("no Electron"));

    // The developer's approval is refused by the host, not only the button.
    let error = f
        .forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap_err();
    assert!(error.to_string().contains("preflight_conflict_unresolved"));

    // Dismissing needs a reason; with one, the feature can be approved.
    assert!(
        f.forge()
            .resolve_preflight(
                &f.project,
                &feature.id,
                &finding.id,
                PreflightAction::Dismiss {
                    reason: "  ".into()
                },
            )
            .is_err()
    );
    let dismissed = f
        .forge()
        .resolve_preflight(
            &f.project,
            &feature.id,
            &finding.id,
            PreflightAction::Dismiss {
                reason: "The helper runs only in the release script, not in the app.".into(),
            },
        )
        .unwrap();
    assert_eq!(dismissed.resolution, PreflightResolution::Dismissed);
    assert!(
        f.forge()
            .resolve_preflight(
                &f.project,
                &feature.id,
                &finding.id,
                PreflightAction::Adjust,
            )
            .is_err(),
        "a dismissal is final for that triage"
    );
    let approved = f
        .forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    assert_eq!(approved.approved_revision, Some(feature.revision));
}

#[tokio::test]
async fn adjusting_or_proposing_a_decision_keeps_the_approval_blocked() {
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    triaged(
        &f,
        &feature,
        triage_with_conflicts("approve", blocking_native()),
    )
    .await;
    let finding = f.forge().snapshot(&f.project).unwrap().preflight[0].clone();

    let proposed = f
        .forge()
        .resolve_preflight(
            &f.project,
            &feature.id,
            &finding.id,
            PreflightAction::ProposeAdr,
        )
        .unwrap();
    assert_eq!(proposed.resolution, PreflightResolution::AdrProposed);
    let proposal_id = proposed.proposal_feature_id.clone().unwrap();
    let proposal = f.forge().get(&f.project, &proposal_id).unwrap();
    assert_eq!(proposal.state, FeatureState::Incubating);
    assert!(proposal.title.contains("Export workflow"));
    assert!(
        proposal
            .original_idea
            .contains("observatory/decisions/a-native.md")
    );
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, feature.revision)
            .unwrap_err()
            .to_string()
            .contains("preflight_conflict_unresolved")
    );

    let adjusted = f
        .forge()
        .resolve_preflight(
            &f.project,
            &feature.id,
            &finding.id,
            PreflightAction::Adjust,
        )
        .unwrap();
    assert_eq!(adjusted.resolution, PreflightResolution::Adjusted);
    assert_eq!(
        adjusted.proposal_feature_id.as_deref(),
        Some(proposal_id.as_str()),
        "the proposal stays linked"
    );
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, feature.revision)
            .is_err()
    );
}

#[tokio::test]
async fn a_changed_decision_or_a_new_revision_needs_a_new_triage() {
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    triaged(
        &f,
        &feature,
        triage_with_conflicts("archive", blocking_native()),
    )
    .await;
    let finding = f.forge().snapshot(&f.project).unwrap().preflight[0].clone();
    f.forge()
        .resolve_preflight(
            &f.project,
            &feature.id,
            &finding.id,
            PreflightAction::Dismiss {
                reason: "Accepted for the release script only.".into(),
            },
        )
        .unwrap();

    // The decision Star changed in a newer Sky generation: the dismissal judged old text.
    let decision_file = f.workspace.path().join("observatory/decisions/a-native.md");
    let before = std::fs::read_to_string(&decision_file).unwrap();
    std::fs::write(
        &decision_file,
        before.replace("no IPC", "no IPC and no helper processes"),
    )
    .unwrap();
    f.reindex_sky("decisions/a-native.md");
    assert!(
        f.forge()
            .approve(&f.project, &feature.id, feature.revision)
            .unwrap_err()
            .to_string()
            .contains("preflight_stale")
    );

    // A new revision was never compared with the decisions.
    let mut brief = feature.brief.clone();
    brief.scope = "Bounded validated workflow without helper processes".into();
    let revised = f
        .forge()
        .revise(&f.project, &feature.id, feature.revision, brief)
        .unwrap();
    assert!(
        f.forge()
            .approve(&f.project, &revised.id, revised.revision)
            .unwrap_err()
            .to_string()
            .contains("preflight_required")
    );
    assert!(
        f.forge()
            .resolve_preflight(
                &f.project,
                &revised.id,
                &finding.id,
                PreflightAction::Adjust
            )
            .is_err(),
        "an old revision's finding cannot be resolved for the new one"
    );

    // Triaging the new revision without conflicts lets the developer's approval through.
    triaged(&f, &revised, triage_with_conflicts("approve", json!([]))).await;
    f.forge()
        .approve(&f.project, &revised.id, revised.revision)
        .unwrap();
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.approved_revision, Some(revised.revision));
    let latest = f.forge().snapshot(&f.project).unwrap().preflight[0].clone();
    assert_eq!(latest.feature_revision, revised.revision);
    assert_eq!(latest.resolution, PreflightResolution::None);
}

#[tokio::test]
async fn an_advisory_conflict_or_a_project_without_decisions_never_blocks() {
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    triaged(
        &f,
        &feature,
        triage_with_conflicts(
            "approve",
            json!([{"decisionRef": "project_agent", "conflict": "The feature is larger than one reviewed step.", "severity": "advisory"}]),
        ),
    )
    .await;
    // `N251`: triage records the verdict; the developer approves without being blocked by an
    // advisory conflict.
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.state, FeatureState::InTriage);
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.state, FeatureState::Approved);
    let finding = &f.forge().snapshot(&f.project).unwrap().preflight[0];
    assert_eq!(finding.blocking, 0);
    assert_eq!(finding.resolution, PreflightResolution::None);

    // No decisions at all: the screen is left out of the prompt.
    let bare = Fixture::new();
    let feature = bare.feature("Export workflow");
    let gateway = triaged(&bare, &feature, triage_with_conflicts("approve", json!([]))).await;
    assert!(
        !gateway
            .prompts()
            .pop()
            .unwrap()
            .contains("ARCHITECTURAL CONFORMANCE")
    );
    assert_eq!(
        bare.forge().get(&bare.project, &feature.id).unwrap().state,
        FeatureState::InTriage
    );
    bare.forge()
        .approve(&bare.project, &feature.id, feature.revision)
        .unwrap();
    assert_eq!(
        bare.forge().get(&bare.project, &feature.id).unwrap().state,
        FeatureState::Approved
    );
    let finding = &bare.forge().snapshot(&bare.project).unwrap().preflight[0];
    assert_eq!(
        finding.inputs.state,
        crate::feature_forge::preflight::DecisionInputsState::Absent
    );
}

#[tokio::test]
async fn a_conflict_citing_a_decision_that_was_not_sent_fails_the_triage() {
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    let runtime = runtime_with(
        &f,
        ScriptedGateway::new(vec![triage_with_conflicts(
            "approve",
            json!([{"decisionRef": "decision_9", "conflict": "Invented decision.", "severity": "blocking"}]),
        )]),
    );
    runtime
        .start_triage_analysis(&f.project, &feature.id, feature.revision, &id())
        .unwrap();
    let turn = only_turn(&runtime, &f, &feature).await;
    assert_eq!(turn.status, "failed");
    assert_eq!(turn.failure.unwrap().kind, TurnFailureKind::ReplyUnreadable);
    // Nothing of the reply was applied: no verdict, no finding.
    let stored = f.forge().get(&f.project, &feature.id).unwrap();
    assert_eq!(stored.evaluation.impact, None);
    assert!(f.forge().snapshot(&f.project).unwrap().preflight.is_empty());
}

#[tokio::test]
async fn decisions_are_sanitized_before_they_reach_the_triage() {
    let f = Fixture::new();
    let (_con_id, star_ids) = f.seed_sky_decision_constellation(
        "decisions/a-native.md",
        "Native Rust",
        &[(
            "Deploy key placeholder.",
            ikore_sky::observatory::StarKind::Decision,
        )],
    );
    // Inject a secret directly into the active Sky index row to verify host-side
    // sanitization still strips secrets before the triage prompt is assembled.
    let index_dir = f.service.database_path().parent().unwrap().join("sky");
    let [index_file, ..] =
        ikore_sky::index::sky_index_artifact_paths(&index_dir, &f.project).unwrap();
    let index_db = rusqlite::Connection::open(index_file).unwrap();
    index_db
        .execute(
            "UPDATE stars SET text='Deploy key: AKIAIOSFODNN7EXAMPLE' WHERE id=?1 AND to_generation IS NULL",
            [&star_ids[0]],
        )
        .unwrap();
    let feature = f.feature("Export workflow");
    let gateway = triaged(&f, &feature, triage_with_conflicts("approve", json!([]))).await;
    let prompt = gateway.prompts().pop().unwrap();
    assert!(prompt.contains("### `decision_1` (observatory/decisions/a-native.md)"));
    assert!(!prompt.contains("AKIAIOSFODNN7EXAMPLE"));
}

#[tokio::test]
async fn preflight_without_sky_index_delivers_only_project_agent_with_partial_state() {
    let f = Fixture::new();
    f.write("PROJECT_AGENT.md", "Work in small, reviewed steps.\n");
    let legacy_path = std::path::Path::new("knowledge")
        .join("obsidian")
        .join("decisions")
        .join("legacy.md");
    std::fs::create_dir_all(f.workspace.path().join(&legacy_path).parent().unwrap()).unwrap();
    std::fs::write(
        f.workspace.path().join(&legacy_path),
        "---\ntype: decision\nstatus: accepted\n---\n# Legacy\nShould never be read.\n",
    )
    .unwrap();
    let feature = f.feature("No Sky index feature");
    let gateway = triaged(&f, &feature, triage_with_conflicts("approve", json!([]))).await;
    let prompt = gateway.prompts().pop().unwrap();
    assert!(prompt.contains("### `project_agent` (PROJECT_AGENT.md)"));
    assert!(!prompt.contains("decision_1"));
    assert!(!prompt.contains("Should never be read."));
    let finding = &f.forge().snapshot(&f.project).unwrap().preflight[0];
    assert_eq!(finding.inputs.state, DecisionInputsState::Partial);
    assert_eq!(
        finding.inputs.note.as_deref(),
        Some(SKY_INDEX_UNAVAILABLE_NOTE)
    );
    assert_eq!(finding.inputs.delivered().count(), 1);
}

#[tokio::test]
async fn preflight_prioritizes_feature_linked_sky_decisions_and_marks_stale_and_component_decisions()
 {
    use ikore_sky::observatory::{
        BootstrapFeatureInput, ConstellationType, EnsureConstellationInput, LineType, StarAuthor,
        StarKind, StarPublishMutation, bootstrap_feature_constellation, ensure_constellation,
        load_observatory_snapshot, publish_star_mutations,
    };

    let f = Fixture::new();
    let root = f.workspace.path();
    let feature = f.feature("Billing export");

    // 1. Unlinked decision Constellation (alphabetically earlier: a-unlinked.md)
    let (_unlinked_id, _) = f.seed_sky_decision_constellation(
        "decisions/a-unlinked.md",
        "Unlinked Policy",
        &[("Keep logs local.", StarKind::Decision)],
    );
    // 2. Feature-linked decision Constellation (alphabetically later: z-linked.md) with stale Star
    let (linked_id, linked_stars) = f.seed_sky_decision_constellation(
        "decisions/z-linked.md",
        "Billing Rules",
        &[("Use integer cents.", StarKind::Decision)],
    );
    // 3. Component Constellation containing a kind: decision Star and a kind: behavior Star
    let comp = ensure_constellation(
        root,
        &EnsureConstellationInput {
            relative_path: "components/ledger.md".to_owned(),
            constellation_type: ConstellationType::Component,
            title: "Ledger".to_owned(),
            region: Some("src/ledger".to_owned()),
        },
    )
    .unwrap();
    let pub_comp = publish_star_mutations(
        root,
        "components/ledger.md",
        &[
            StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Stars".to_owned(),
                kind: StarKind::Decision,
                text: "Ledger entries are append-only.".to_owned(),
                primary_coordinate: None,
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Human,
                pulse_id: None,
            },
            StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Stars".to_owned(),
                kind: StarKind::Behavior,
                text: "Non-decision behavior star must stay out.".to_owned(),
                primary_coordinate: Some(ikore_sky::coordinates::CoordinateSpec::Pending),
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Human,
                pulse_id: None,
            },
        ],
    )
    .unwrap();
    assert!(pub_comp.conflicts.is_empty());

    // 4. Feature Constellation with a Line pointing to z-linked.md
    let feat_note = bootstrap_feature_constellation(
        root,
        &BootstrapFeatureInput {
            feature_id: feature.id.clone(),
            source_title: feature.title.clone(),
        },
    )
    .unwrap();
    let pub_feat = publish_star_mutations(
        root,
        &feat_note.relative_path,
        &[StarPublishMutation {
            star_id: None,
            expected_base: None,
            heading: "Stars".to_owned(),
            kind: StarKind::Behavior,
            text: "Exports billing summary.".to_owned(),
            primary_coordinate: Some(ikore_sky::coordinates::CoordinateSpec::Pending),
            also: Vec::new(),
            lines: vec![ikore_sky::observatory::StarLine {
                line_type: LineType::Link,
                target_raw: "decisions/z-linked".to_owned(),
                target_constellation: Some(linked_id.clone()),
            }],
            author: StarAuthor::Agent,
            pulse_id: None,
        }],
    )
    .unwrap();
    assert!(pub_feat.conflicts.is_empty());
    let _ = (comp, load_observatory_snapshot(root).unwrap());
    f.reindex_sky(&feat_note.relative_path);

    // Mark the Star in z-linked.md as stale in the active generation.
    let index_dir = f.service.database_path().parent().unwrap().join("sky");
    let [index_file, ..] =
        ikore_sky::index::sky_index_artifact_paths(&index_dir, &f.project).unwrap();
    let index_db = rusqlite::Connection::open(index_file).unwrap();
    index_db
        .execute(
            "UPDATE stars SET state='stale' WHERE id=?1 AND to_generation IS NULL",
            [&linked_stars[0]],
        )
        .unwrap();

    let gateway = triaged(&f, &feature, triage_with_conflicts("approve", json!([]))).await;
    let prompt = gateway.prompts().pop().unwrap();
    let finding = &f.forge().snapshot(&f.project).unwrap().preflight[0];
    assert_eq!(finding.inputs.state, DecisionInputsState::Loaded);
    assert_eq!(
        finding.inputs.handle_path("decision_1"),
        Some("observatory/decisions/z-linked.md"),
        "feature-linked Constellation must come first"
    );
    assert_eq!(
        finding.inputs.handle_path("decision_2"),
        Some("observatory/components/ledger.md")
    );
    assert_eq!(
        finding.inputs.handle_path("decision_3"),
        Some("observatory/decisions/a-unlinked.md")
    );
    assert!(prompt.contains("(may be outdated): Use integer cents."));
    assert!(prompt.contains("# Decisions in Ledger"));
    assert!(prompt.contains("Ledger entries are append-only."));
    assert!(!prompt.contains("Non-decision behavior star must stay out."));
}

#[tokio::test]
async fn a_dismissed_conflict_reaches_the_specification_brief_of_the_batch() {
    use crate::orchestration::review_brief::JudgementKind;
    let f = Fixture::new();
    f.decisions();
    let feature = f.feature("Export workflow");
    triaged(
        &f,
        &feature,
        triage_with_conflicts("approve", blocking_native()),
    )
    .await;
    let finding = f.forge().snapshot(&f.project).unwrap().preflight[0].clone();
    f.forge()
        .resolve_preflight(
            &f.project,
            &feature.id,
            &finding.id,
            PreflightAction::Dismiss {
                reason: "The helper runs only in the release script, not in the app.".into(),
            },
        )
        .unwrap();
    f.forge()
        .approve(&f.project, &feature.id, feature.revision)
        .unwrap();
    f.forge()
        .move_to_wave(&f.project, &feature.id, Wave::Current, 0)
        .unwrap();
    // A standalone task travels in the same batch and adds nothing.
    f.add("Fix validation");
    let tasks = f.tasks().list(&f.project).unwrap();
    let pulsation = f.tasks().dispatch(f.dispatch(&tasks)).unwrap();

    let items = crate::feature_forge::service::dismissed_conflicts(
        &f.service.connection().unwrap(),
        &pulsation.id,
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, JudgementKind::DismissedConflict);
    assert_eq!(items[0].label, "Export workflow");
    assert!(items[0].text.contains("release script"));
    assert!(
        items[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("Electron helper")
    );
    assert_eq!(
        items[0].refs,
        vec!["observatory/decisions/a-native.md".to_owned()]
    );
}
#[test]
fn forge_assumptions_round_trip_and_reject_duplicate_ids() {
    let fixture = Fixture::new();
    let feature = fixture.feature("Export records");
    let mut value = serde_json::to_value(&feature.brief).unwrap();
    let assumption = json!({
        "id": "A1", "text": "Export the visible records.",
        "category": "scope", "reason": "The user is reviewing a filtered list."
    });
    value["assumptions"] = json!([assumption]);
    let proposed: FeatureBrief = serde_json::from_value(value.clone()).unwrap();
    let stored = fixture
        .forge()
        .revise(&fixture.project, &feature.id, feature.revision, proposed)
        .unwrap();
    let reopened =
        FeatureForgeService::new(PersistenceService::initialize(fixture._data.path()).unwrap());
    assert_eq!(
        serde_json::to_value(reopened.get(&fixture.project, &feature.id).unwrap().brief).unwrap()["assumptions"],
        value["assumptions"],
    );
    value["assumptions"] = json!([assumption, assumption]);
    let invalid_brief = serde_json::from_value(value).unwrap();
    assert!(
        reopened
            .revise(
                &fixture.project,
                &feature.id,
                stored.revision,
                invalid_brief
            )
            .is_err()
    );
    assert_eq!(
        reopened
            .get(&fixture.project, &feature.id)
            .unwrap()
            .revision,
        stored.revision
    );
}

fn brief_assumptions_for_wire(brief: &FeatureBrief) -> Vec<Value> {
    brief
        .assumptions
        .iter()
        .map(|a| json!({"id":a.id,"text":a.text,"category":a.category,"reason":a.reason}))
        .collect()
}
