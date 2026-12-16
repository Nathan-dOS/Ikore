//! Feature 25, M3: the events of the Ikore pipeline that start the
//! developer's pipelines (outbox, dispatch, payload, a project's own trigger).

use rusqlite::{Connection, params};

use super::custom_pipeline_tests::{Fixture, agent, fixture, gate, saved, second_project};
use super::{CreatePulsationRequest, PersistenceService, PulsationStage, PulsationStatus};
use crate::custom_pipelines::{
    CustomPipelineDefinitionV1, CustomPipelineView, DefaultEvent, PipelineRunStatus,
    PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
    SetPipelineTriggerRequest,
};

fn passed(stage: &str) -> PipelineTrigger {
    PipelineTrigger::DefaultEvent {
        event: DefaultEvent::StagePassed,
        stage: Some(stage.into()),
    }
}

fn done() -> PipelineTrigger {
    PipelineTrigger::DefaultEvent {
        event: DefaultEvent::PulsationDone,
        stage: None,
    }
}

impl Fixture {
    fn listening(&self, project: &str, name: &str, trigger: PipelineTrigger) -> CustomPipelineView {
        saved(
            self.service
                .save_custom_pipeline(SaveCustomPipelineRequest {
                    project_id: project.into(),
                    pipeline_id: None,
                    expected_version: None,
                    scope: None,
                    parent_pipeline_id: None,
                    name: name.into(),
                    description: String::new(),
                    definition: CustomPipelineDefinitionV1 {
                        schema_version: 1,
                        trigger,
                        steps: vec![gate("look")],
                    },
                })
                .unwrap(),
        )
    }

    fn pulsation(&self, project: &str, title: &str) -> String {
        self.service
            .create_pulsation(CreatePulsationRequest {
                project_id: project.into(),
                feature_name: title.into(),
            })
            .unwrap()
            .pulsation
            .id
    }

    /// One transition, in its own transaction, as the pipeline makes them.
    fn moves(&self, pulse: &str, status: PulsationStatus, stage: PulsationStage, event: &str) {
        let mut db = self.service.connection().unwrap();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let current = PersistenceService::find_pulsation_by_id(&tx, pulse)
            .unwrap()
            .unwrap();
        PersistenceService::transition_pulsation(&tx, &current, status, stage, event, None)
            .unwrap();
        tx.commit().unwrap();
    }

    /// The stage left forward, the way `stage_auto_advanced` does.
    fn passes(&self, pulse: &str, stage: PulsationStage) {
        self.moves(pulse, PulsationStatus::Running, stage, "job_started");
        self.moves(
            pulse,
            PulsationStatus::Planning,
            stage.next().unwrap(),
            "stage_auto_advanced",
        );
    }

    /// An accepted artifact of `stage` with a publication in `state`, as the
    /// stage's acceptance writes it before the transition.
    fn publishes(&self, pulse: &str, stage: PulsationStage, path: &str, state: &str) -> String {
        let db = self.db();
        let id = uuid::Uuid::new_v4().to_string();
        let (project, version): (String, u64) = db
            .query_row(
                "SELECT project_id,state_version FROM pulsations WHERE id=?1",
                [pulse],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let sha = format!("{:0>64}", path.len());
        db.execute(
            "INSERT INTO artifacts(id,pulsation_id,name,kind,relative_path,content_sha256,created_at,
               updated_at,content,producer_stage,generation,input_revision,producer_state_version,
               output_position,acceptance,publication_state)
             VALUES(?1,?2,'file','stage_output',?3,?4,'t','t','secret body',?5,1,1,?6,0,'accepted',?7)",
            params![
                id,
                pulse,
                path,
                sha,
                stage.as_db_value(),
                version,
                if state == "cancelled" { "pending" } else { state }
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO artifact_publications(artifact_id,project_id,pulsation_id,relative_path,
               desired_sha256,state,updated_at) VALUES(?1,?2,?3,?4,?5,?6,'t')",
            params![id, project, pulse, path, sha, state],
        )
        .unwrap();
        id
    }

    fn publication(&self, artifact: &str, state: &str) {
        self.db()
            .execute(
                "UPDATE artifact_publications SET state=?2 WHERE artifact_id=?1",
                params![artifact, state],
            )
            .unwrap();
    }

    fn outbox(&self) -> Vec<(String, Option<String>, String, Option<String>)> {
        self.db()
            .prepare(
                "SELECT event,stage,state,discard_reason FROM pipeline_trigger_outbox
                  ORDER BY created_at,rowid",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn runs_of(
        &self,
        project: &str,
        pipeline: &str,
    ) -> Vec<crate::custom_pipelines::PipelineRunView> {
        self.service
            .custom_pipelines_snapshot(project)
            .unwrap()
            .runs
            .into_iter()
            .filter(|run| run.pipeline_id == pipeline)
            .collect()
    }
}

fn event(
    event: &str,
    stage: Option<&str>,
    state: &str,
) -> (String, Option<String>, String, Option<String>) {
    (event.into(), stage.map(str::to_owned), state.into(), None)
}

#[test]
fn a_transition_records_an_event_only_when_a_ready_box_listens_to_it() {
    let f = fixture();
    f.listening(&f.project, "By hand", PipelineTrigger::Manual);
    let pulse = f.pulsation(&f.project, "Token expiry");
    f.passes(&pulse, PulsationStage::Intake);
    assert!(f.outbox().is_empty(), "nothing listens to Intake");

    let after_spec = f.listening(&f.project, "After spec", passed("SPECIFICATION"));
    let archived = f.listening(&f.project, "Archived", passed("Contract"));
    saved(
        f.service
            .set_custom_pipeline_archived(&f.project, &archived.id, true)
            .unwrap(),
    );
    // A checkpoint opening is not a passed stage; its approval is.
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Specification,
        "job_started",
    );
    f.moves(
        &pulse,
        PulsationStatus::Checkpoint,
        PulsationStage::Specification,
        "checkpoint_ready",
    );
    assert!(f.outbox().is_empty());
    f.moves(
        &pulse,
        PulsationStatus::Planning,
        PulsationStage::Contract,
        "hitl_approved",
    );
    assert_eq!(
        f.outbox(),
        [event("stage_passed", Some("SPECIFICATION"), "pending")]
    );
    // The archived box listens to Contract: nothing is recorded for it.
    f.passes(&pulse, PulsationStage::Contract);
    assert_eq!(f.outbox().len(), 1);

    // A revision goes back without an event; passing again is a new event.
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Code,
        "job_started",
    );
    f.moves(
        &pulse,
        PulsationStatus::Planning,
        PulsationStage::Specification,
        "hitl_revision_requested",
    );
    assert_eq!(f.outbox().len(), 1);
    f.passes(&pulse, PulsationStage::Specification);
    assert_eq!(
        f.outbox(),
        [
            event("stage_passed", Some("SPECIFICATION"), "pending"),
            event("stage_passed", Some("SPECIFICATION"), "pending"),
        ]
    );

    // `Pulsation done`, and nothing on a failure.
    f.listening(&f.project, "After done", done());
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Integrator,
        "job_started",
    );
    f.moves(
        &pulse,
        PulsationStatus::Done,
        PulsationStage::Integrator,
        "hitl_approved_final",
    );
    assert_eq!(f.outbox()[2], event("pulsation_done", None, "pending"));
    let failing = f.pulsation(&f.project, "Fails");
    f.moves(
        &failing,
        PulsationStatus::Running,
        PulsationStage::Specification,
        "job_started",
    );
    f.moves(
        &failing,
        PulsationStatus::Failed,
        PulsationStage::Specification,
        "stage_failed",
    );
    assert_eq!(f.outbox().len(), 3);

    // The ordinary dispatch: three runs of the two boxes, each once.
    assert!(f.service.dispatch_pipeline_triggers().unwrap());
    assert!(!f.service.dispatch_pipeline_triggers().unwrap());
    assert_eq!(f.runs_of(&f.project, &after_spec.id).len(), 2);
    assert!(f.outbox().iter().all(|row| row.2 == "dispatched"));
}

#[test]
fn dispatch_waits_for_applied_publications_and_discards_what_a_failure_left() {
    let f = fixture();
    let pipeline = f.listening(&f.project, "After code", passed("Code"));
    let pulse = f.pulsation(&f.project, "Token expiry");
    f.publishes(&pulse, PulsationStage::Intake, "docs/intake.md", "applied");
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Code,
        "job_started",
    );
    let artifact = f.publishes(&pulse, PulsationStage::Code, "src/auth.rs", "pending");
    f.moves(
        &pulse,
        PulsationStatus::Planning,
        PulsationStage::Test,
        "stage_auto_advanced",
    );

    // Accepted, not applied yet: no run is born.
    assert!(!f.service.dispatch_pipeline_triggers().unwrap());
    assert_eq!(f.outbox(), [event("stage_passed", Some("Code"), "pending")]);
    assert!(f.runs_of(&f.project, &pipeline.id).is_empty());
    f.publication(&artifact, "applying");
    assert!(!f.service.dispatch_pipeline_triggers().unwrap());

    f.publication(&artifact, "applied");
    assert!(f.service.dispatch_pipeline_triggers().unwrap());
    let runs = f.runs_of(&f.project, &pipeline.id);
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.trigger_kind, "default_event");
    assert_eq!(
        run.trigger_label.as_deref(),
        Some("Stage passed \u{b7} Code")
    );
    assert_eq!(run.source_pulsation_id.as_deref(), Some(pulse.as_str()));
    assert_eq!(run.source_pulsation_title.as_deref(), Some("Token expiry"));
    assert!(!run.source_pulsation_failed);
    assert_eq!(run.status, PipelineRunStatus::WaitingGate);

    // The payload: paths and hashes of what was published until then.
    let payload: serde_json::Value = serde_json::from_str(
        &f.db()
            .query_row(
                "SELECT trigger_payload_json FROM custom_pipeline_runs WHERE id=?1",
                [&run.id],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["event"], "stage_passed");
    assert_eq!(payload["stage"], "Code");
    assert_eq!(payload["pulsation"]["title"], "Token expiry");
    let files = payload["files"].as_array().unwrap();
    let paths: Vec<_> = files
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["docs/intake.md", "src/auth.rs"]);
    assert_eq!(files[1]["stage"], "Code");
    assert_eq!(files[1]["sha256"].as_str().unwrap().len(), 64);
    assert!(
        !payload.to_string().contains("secret body"),
        "no file content"
    );

    // The pulsation fails after the dispatch: the run goes on, marked.
    // Code runs again after a revision, then the pulsation fails before its
    // publication is applied: that event is discarded with the reason.
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Test,
        "job_started",
    );
    f.moves(
        &pulse,
        PulsationStatus::Planning,
        PulsationStage::Code,
        "hitl_revision_requested",
    );
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Code,
        "job_started",
    );
    f.publishes(&pulse, PulsationStage::Code, "src/auth.rs", "pending");
    f.moves(
        &pulse,
        PulsationStatus::Planning,
        PulsationStage::Test,
        "stage_auto_advanced",
    );
    f.moves(
        &pulse,
        PulsationStatus::Running,
        PulsationStage::Test,
        "job_started",
    );
    f.moves(
        &pulse,
        PulsationStatus::Failed,
        PulsationStage::Test,
        "stage_failed",
    );
    assert!(!f.service.dispatch_pipeline_triggers().unwrap());
    let rows = f.outbox();
    assert_eq!(rows[1].2, "discarded");
    assert_eq!(rows[1].3.as_deref(), Some("source_pulsation_failed"));
    let runs = f.runs_of(&f.project, &pipeline.id);
    assert_eq!(runs.len(), 1);
    assert!(runs[0].source_pulsation_failed, "Source pulsation failed");
}

#[test]
fn cancelled_or_conflicting_publications_discard_the_event() {
    let f = fixture();
    f.listening(&f.project, "After code", passed("Code"));
    for (state, reason) in [
        ("cancelled", "publications_cancelled"),
        ("conflict", "publication_conflict"),
    ] {
        let pulse = f.pulsation(&f.project, state);
        f.moves(
            &pulse,
            PulsationStatus::Running,
            PulsationStage::Code,
            "job_started",
        );
        f.publishes(&pulse, PulsationStage::Code, "src/a.rs", state);
        f.moves(
            &pulse,
            PulsationStatus::Planning,
            PulsationStage::Test,
            "stage_auto_advanced",
        );
        f.service.dispatch_pipeline_triggers().unwrap();
        let last = f.outbox().pop().unwrap();
        assert_eq!(
            (last.2.as_str(), last.3.as_deref()),
            ("discarded", Some(reason))
        );
    }
}

#[test]
fn an_event_recorded_before_the_app_closed_starts_its_run_on_the_next_start() {
    let f = fixture();
    let pipeline = f.listening(&f.project, "After intake", passed("Intake"));
    let pulse = f.pulsation(&f.project, "Token expiry");
    f.passes(&pulse, PulsationStage::Intake);
    assert_eq!(f.outbox()[0].2, "pending");
    // A new service on the same data, as the next start of the app.
    let data = f.service.database_path().parent().unwrap().to_path_buf();
    let reopened = PersistenceService::initialize(&data).unwrap();
    reopened.recover_automation_lane().unwrap();
    assert!(reopened.dispatch_pipeline_triggers().unwrap());
    assert_eq!(f.runs_of(&f.project, &pipeline.id).len(), 1);
}

#[test]
fn each_event_starts_each_pipeline_once() {
    let f = fixture();
    let pipeline = f.listening(&f.project, "After intake", passed("Intake"));
    let pulse = f.pulsation(&f.project, "Token expiry");
    f.passes(&pulse, PulsationStage::Intake);
    let db = f.db();
    let (id, version): (String, u64) = db
        .query_row(
            "SELECT id,state_version FROM pipeline_trigger_outbox",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let duplicate = db.execute(
        "INSERT INTO pipeline_trigger_outbox(id,project_id,pulsation_id,event,stage,state_version,created_at)
         VALUES('again',?1,?2,'stage_passed','Intake',?3,'t')",
        params![f.project, pulse, version],
    );
    assert!(duplicate.is_err(), "one row per event");
    let done_twice = |db: &Connection, row: &str| {
        db.execute(
            "INSERT INTO pipeline_trigger_outbox(id,project_id,pulsation_id,event,state_version,created_at)
             VALUES(?1,?2,?3,'pulsation_done',99,'t')",
            params![row, f.project, pulse],
        )
    };
    done_twice(&db, "done-1").unwrap();
    assert!(
        done_twice(&db, "done-2").is_err(),
        "COALESCE keeps a NULL stage unique"
    );
    f.service.dispatch_pipeline_triggers().unwrap();
    let run = f.runs_of(&f.project, &pipeline.id)[0].id.clone();
    let copy = |new: &str, outbox: &str| {
        db.execute(
            "INSERT INTO custom_pipeline_runs(id,pipeline_id,version,project_id,trigger_kind,
               trigger_payload_json,resolved_definition_json,resolved_sha256,status,created_at,
               updated_at,trigger_outbox_id)
             SELECT ?2,pipeline_id,version,project_id,trigger_kind,trigger_payload_json,
                    resolved_definition_json,resolved_sha256,'queued',created_at,updated_at,?3
               FROM custom_pipeline_runs WHERE id=?1",
            params![run, new, outbox],
        )
    };
    copy("other-event", "done-1").unwrap();
    assert!(
        copy("twice", &id).is_err(),
        "one run per pipeline and event"
    );
}

#[test]
fn a_global_pipeline_follows_the_trigger_each_project_chose() {
    let f = fixture();
    let (_workspace, other) = second_project(&f, "Other");
    let global = saved(f.create_in(&f.project, "Shared", "global", None, vec![gate("look")]));
    saved(
        f.service
            .activate_custom_pipeline(&other, &global.id)
            .unwrap(),
    );
    let set = |project: &str, pipeline: &str, trigger: Option<PipelineTrigger>| {
        f.service
            .set_custom_pipeline_trigger(SetPipelineTriggerRequest {
                project_id: project.into(),
                pipeline_id: pipeline.into(),
                trigger,
            })
            .unwrap()
    };
    let shown = saved(set(&other, &global.id, Some(passed("Intake"))));
    assert_eq!(shown.trigger_override, Some(passed("Intake")));
    assert_eq!(shown.effective_trigger(), &passed("Intake"));
    assert_eq!(shown.current_version, 1, "not a new version");

    let here = f.pulsation(&f.project, "Here");
    f.passes(&here, PulsationStage::Intake);
    assert!(
        f.outbox().is_empty(),
        "this project keeps the manual trigger"
    );
    let there = f.pulsation(&other, "There");
    f.passes(&there, PulsationStage::Intake);
    assert!(f.service.dispatch_pipeline_triggers().unwrap());
    assert_eq!(f.runs_of(&other, &global.id).len(), 1);
    assert!(f.runs_of(&f.project, &global.id).is_empty());

    let codes = |outcome: SaveCustomPipelineOutcome| match outcome {
        SaveCustomPipelineOutcome::Invalid { errors } => errors
            .into_iter()
            .map(|error| error.code)
            .collect::<Vec<_>>(),
        SaveCustomPipelineOutcome::Saved { .. } => Vec::new(),
    };
    assert_eq!(
        codes(set(&other, &global.id, Some(passed("Integrator")))),
        ["stage_unknown"]
    );
    let own = saved(f.create_in(&f.project, "Own", "project", None, vec![agent("a")]));
    assert_eq!(
        codes(set(&f.project, &own.id, Some(done()))),
        ["trigger_not_global"]
    );
    let cleared = saved(set(&other, &global.id, None));
    assert_eq!(cleared.trigger_override, None);
    assert_eq!(cleared.effective_trigger(), &PipelineTrigger::Manual);

    // Deleting the project takes its events and its runs of the global one.
    f.moves(
        &there,
        PulsationStatus::Running,
        PulsationStage::Specification,
        "job_started",
    );
    f.moves(
        &there,
        PulsationStatus::Failed,
        PulsationStage::Specification,
        "stage_failed",
    );
    f.service
        .delete_project_permanently(&other, "Other")
        .unwrap();
    let left: u32 = f
        .db()
        .query_row("SELECT count(*) FROM pipeline_trigger_outbox", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn g7_developer_and_always_foreground_custom_pipelines_outrank_background_and_respect_quota() {
    let f = fixture();
    let (_other_dir, other) = second_project(&f, "G7 Other");

    // Pipeline A listens to Intake passing (background origin) with a real Claude CLI step.
    let bg_pipe = saved(
        f.service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: f.project.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "G7 Event Background".into(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: passed("Intake"),
                    steps: vec![agent("bg-step")],
                },
            })
            .unwrap(),
    );
    // Pipeline B is manual (developer origin) on the second project.
    let dev_pipe = saved(
        f.service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: other.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "G7 Manual Developer".into(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::Manual,
                    steps: vec![agent("dev-step")],
                },
            })
            .unwrap(),
    );

    // 1. Trigger background pipeline FIRST via real stage transition + outbox dispatch.
    let pulse = f.pulsation(&f.project, "Trigger BG first");
    f.passes(&pulse, PulsationStage::Intake);
    assert!(f.service.dispatch_pipeline_triggers().unwrap());
    let bg_run_id = f.runs_of(&f.project, &bg_pipe.id)[0].id.clone();

    // 2. Trigger manual developer pipeline SECOND.
    let dev_run_id = f
        .service
        .start_custom_pipeline_run(&other, &dev_pipe.id)
        .unwrap();

    // Verify V95 origin persisted accurately for both runs.
    let origin_of = |run_id: &str| -> String {
        f.db()
            .query_row(
                "SELECT origin FROM custom_pipeline_runs WHERE id=?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(origin_of(&bg_run_id), "background");
    assert_eq!(origin_of(&dev_run_id), "developer");

    // 3. Developer-triggered run MUST be claimed AHEAD of earlier background run!
    let first_claim = f
        .service
        .claim_next_automation_step()
        .unwrap()
        .expect("developer run claimed first");
    assert_eq!(
        first_claim.run_id, dev_run_id,
        "G7: developer-triggered custom pipeline MUST outrank earlier background run"
    );
    assert_eq!(
        first_claim.origin,
        crate::host::policy::JobOrigin::Developer
    );
    assert!(!first_claim.always_foreground);

    // 4. With Claude quota at 92%, normal background run MUST be blocked by QuotaLimit!
    let provider =
        std::sync::Arc::new(crate::host::quota_runtime::InMemoryQuotaUsageProvider::new());
    provider.set_known(
        crate::terminals::CliBackend::Claude,
        crate::host::accounts::PRIMARY_ACCOUNT_ID,
        92.0,
        Some("5h".to_owned()),
        None,
    );
    f.service.set_quota_usage_provider(Some(provider));

    let blocked = f.service.claim_next_automation_step().unwrap();
    assert!(
        blocked.is_none(),
        "G7/G1: background custom pipeline MUST wait when Claude quota is 92%"
    );
    assert!(matches!(
        f.service.admission_wait_reason(&bg_run_id),
        Some(crate::host::admission::WaitReason::QuotaLimit { .. })
    ));

    // 5. Marking the background pipeline `alwaysForeground = true` promotes it to Developer
    // priority -> passes the 92% quota gate with warning and runs in foreground!
    f.service
        .set_custom_pipeline_always_foreground(&bg_pipe.id, true)
        .unwrap();
    assert!(
        f.service
            .custom_pipeline_always_foreground(&bg_pipe.id)
            .unwrap()
    );
    let promoted = f
        .service
        .claim_next_automation_step()
        .unwrap()
        .expect("alwaysForeground promotes scheduled/event custom pipeline past 92% quota");
    assert_eq!(promoted.run_id, bg_run_id);
    assert!(promoted.always_foreground);
}

#[test]
fn g8_viewing_custom_pipeline_run_boosts_claim_order_until_ttl_expires() {
    struct LocalClock(std::sync::Mutex<chrono::DateTime<chrono::Utc>>);
    impl crate::llm::Clock for LocalClock {
        fn now(&self) -> chrono::DateTime<chrono::Utc> {
            *self.0.lock().unwrap()
        }
    }
    struct LocalJitter;
    impl crate::llm::JitterSource for LocalJitter {
        fn factor(&self, _key: &str, _attempt: u32) -> f64 {
            0.0
        }
    }
    struct LocalEmbed;
    impl crate::embedding_service::EmbeddingGateway for LocalEmbed {
        fn embed<'a>(
            &'a self,
            _model: &'a str,
            _prompt: &'a str,
        ) -> crate::embedding_service::EmbeddingFuture<'a> {
            Box::pin(async { Ok(vec![0.0; 4]) })
        }
    }
    struct LocalCreds;
    impl crate::llm::CredentialStore for LocalCreds {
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

    let data = tempfile::tempdir().unwrap();
    let ws1 = tempfile::tempdir().unwrap();
    let ws2 = tempfile::tempdir().unwrap();
    let clock = std::sync::Arc::new(LocalClock(std::sync::Mutex::new(
        "2026-12-16T10:00:00Z".parse().unwrap(),
    )));
    let service = PersistenceService::initialize_with_dependencies(
        data.path(),
        std::sync::Arc::new(crate::llm::NoopEventSink),
        std::sync::Arc::new(LocalCreds),
        std::sync::Arc::new(LocalEmbed),
        clock.clone(),
        std::sync::Arc::new(LocalJitter),
        reqwest::Client::new(),
    )
    .unwrap();
    let p1 = service
        .create_project(crate::persistence_service::CreateProjectRequest {
            workspace_path: ws1.path().to_string_lossy().into_owned(),
            name: Some("G8 Pipe 1".into()),
        })
        .unwrap()
        .project
        .id;
    let p2 = service
        .create_project(crate::persistence_service::CreateProjectRequest {
            workspace_path: ws2.path().to_string_lossy().into_owned(),
            name: Some("G8 Pipe 2".into()),
        })
        .unwrap()
        .project
        .id;

    let save_manual = |project: &str, name: &str| {
        saved(
            service
                .save_custom_pipeline(SaveCustomPipelineRequest {
                    project_id: project.into(),
                    pipeline_id: None,
                    expected_version: None,
                    scope: None,
                    parent_pipeline_id: None,
                    name: name.into(),
                    description: String::new(),
                    definition: CustomPipelineDefinitionV1 {
                        schema_version: 1,
                        trigger: PipelineTrigger::Manual,
                        steps: vec![agent("step")],
                    },
                })
                .unwrap(),
        )
    };
    let pipe1 = save_manual(&p1, "Older pipe");
    let pipe2 = save_manual(&p2, "Newer pipe");

    let run1 = service.start_custom_pipeline_run(&p1, &pipe1.id).unwrap();
    let run2 = service.start_custom_pipeline_run(&p2, &pipe2.id).unwrap();

    // Mark newer run2 as viewed: it MUST be claimed ahead of older run1!
    service.set_viewing_execution(Some(run2.clone()));
    let claimed = service
        .claim_next_automation_step()
        .unwrap()
        .expect("viewed custom pipeline run claimed first");
    assert_eq!(
        claimed.run_id, run2,
        "G8: viewing a custom pipeline run MUST promote it ahead of an older peer run"
    );

    // Advance past 30 s TTL -> viewing expires cleanly and older run1 is claimed next.
    *clock.0.lock().unwrap() += chrono::Duration::seconds(31);
    assert_eq!(service.viewing_execution(), None);
    let next = service
        .claim_next_automation_step()
        .unwrap()
        .expect("older run1 claimed after run2");
    assert_eq!(next.run_id, run1);
}
