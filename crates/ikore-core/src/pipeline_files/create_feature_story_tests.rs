use super::*;

#[test]
fn story_contract_rejects_broken_scenarios_and_unknown_plan_links_before_cards() {
    let project = project();
    let c = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let mut invalid: serde_json::Value =
        serde_json::from_str(answer_json(&brief(&project.billing))).unwrap();
    invalid["stories"][0]["scenarios"][0]["then"] = json!(" ");
    invalid["successCriteria"][0]["criterionIds"] = json!([]);
    invalid["technicalDirection"]["recommendation"] = json!("");
    let response = project.answer(&project.claim(AMBER), &invalid.to_string());
    let failures = &rejected(&response).failed_tests;
    for field in ["stories", "successCriteria", "technicalDirection"] {
        assert!(
            failures.iter().any(|f| f.name.starts_with(field)),
            "missing check for {field}: {failures:?}"
        );
    }
    assert!(
        project
            .service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .brief
            .is_none()
    );
    assert!(answered(
        &project.answer(&project.claim(AMBER), &brief(&project.billing))
    ));
    let mut bad: serde_json::Value = serde_json::from_str(answer_json(&plan(false))).unwrap();
    bad["tasks"][0]["storyIds"] = json!(["ghost"]);
    bad["criteria"][0]["storyIds"] = json!(["s1", "s1"]);
    let back = project.answer(&project.claim(COMPASS), &bad.to_string());
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|f| f.name == "t1" && f.message.contains("ghost"))
    );
    assert!(rejected(&back).failed_tests.iter().any(|f| f.name == "c1"));
    assert!(project.pending().is_empty());
    assert!(
        project
            .service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .plan
            .is_none()
    );
}

fn approved_story(project: &Project) -> (CreationView, Feature) {
    let c = project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Send receipts.\nReuse the mailer.".into(),
            },
        )
        .unwrap();
    let mut draft: serde_json::Value =
        serde_json::from_str(answer_json(&brief(&project.billing))).unwrap();
    draft["technicalDirection"]["developerInput"] = json!("the mailer.");
    let invented = project.answer(&project.claim(AMBER), &draft.to_string());
    assert!(
        rejected(&invented)
            .failed_tests
            .iter()
            .any(|f| f.name == "technicalDirection.developerInput")
    );
    draft["technicalDirection"]["developerInput"] = json!("Reuse the mailer.");
    assert!(answered(
        &project.answer(&project.claim(AMBER), &draft.to_string())
    ));
    let compass = project.claim(COMPASS);
    let context = project
        .service
        .create_feature_context(&compass)
        .unwrap()
        .unwrap();
    assert!(context.contains("independentTest") && context.contains("Queue receipts."));
    assert!(answered(&project.answer(&compass, &plan(false))));
    finish_story(project, &c);
    let approved = project
        .service
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    (c, approved)
}

fn finish_story(project: &Project, c: &CreationView) {
    assert!(answered(
        &project.answer(&project.claim(PRUMO), &prumo_ok())
    ));
    project
        .service
        .answer_creation_plan(&c.id, 1, None)
        .unwrap();
    assert!(answered(&project.answer(
        &project.claim(SEXTANT),
        &assessment(None, &project.billing)
    )));
    project
        .service
        .approve_feature_creation(&c.id, 1, 1)
        .unwrap();
    project.service.suggest_creation_wave(&c.id).unwrap();
    project
        .service
        .choose_creation_wave(&c.id, Wave::Next)
        .unwrap();
}

#[test]
fn approved_story_reaches_the_revision_disk_and_specification_projection() {
    let project = project();
    let (c, feature) = approved_story(&project);
    let saved = project
        .service
        .feature_creation(&c.id)
        .unwrap()
        .unwrap()
        .brief
        .unwrap()
        .1;
    let b = &feature.brief;
    assert_eq!(b.stories, saved.stories);
    assert_eq!(b.success_criteria, saved.success_criteria);
    assert_eq!(b.edge_cases, saved.edge_cases);
    assert_eq!(b.technical_direction, saved.technical_direction);
    let path = project.root.join(format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        feature.id, feature.revision
    ));
    let published = std::fs::read_to_string(path).unwrap();
    for piece in [
        "Receive a receipt",
        "Read the receipt in an empty inbox.",
        "A paid order",
        "The charge clears",
        "One receipt arrives",
        "The mailer is offline.",
        "Post-use",
        "Fewer support tickets.",
        "Send synchronously.",
        "Reuse the mailer.",
        "s1",
        "c1",
        "t1",
    ] {
        assert!(published.contains(piece), "missing {piece}: {published}");
    }
    assert!(
        published.find("Receive a receipt").unwrap() < published.find("Queue receipts.").unwrap()
    );
    let forge = FeatureForgeService::new(project.service.clone());
    forge
        .move_to_wave(&project.id, &feature.id, Wave::Current, 0)
        .unwrap();
    let task_id = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT id FROM work_tasks WHERE feature_id=?1",
            [&feature.id],
            |r| r.get::<_, String>(0),
        )
        .unwrap();
    let request = crate::feature_forge::CreatePulsationFromTasksRequest {
        project_id: project.id.clone(),
        request_id: "approved-story-dispatch".into(),
        title: feature.title.clone(),
        tasks: vec![crate::feature_forge::TaskSelection {
            task_id: task_id.clone(),
            expected_revision: 1,
            manual_path_hint: None,
        }],
    };
    let pulse = project
        .service
        .create_pulsation_from_tasks(request)
        .unwrap();
    let raw: String = project
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT manifest_json FROM pulsation_batches WHERE pulsation_id=?1",
            [pulse.id],
            |r| r.get(0),
        )
        .unwrap();
    let manifest: crate::feature_forge::BatchManifest = serde_json::from_str(&raw).unwrap();
    assert_eq!(manifest.tasks[0].id, task_id);
    assert_eq!(manifest.features[0].brief.task_bindings[&task_id], "t1");
    use crate::orchestration::composition::{
        Stage,
        recipes::{StageInputs, prepare},
    };
    let inputs = StageInputs {
        title: feature.title.clone(),
        manifest: Some(manifest.clone()),
        prior: BTreeMap::new(),
        sources: vec![],
        missing_paths: vec![],
        checks: vec![],
        revision_feedback: None,
        clarification_answers: vec![],
        qualified_recipes: vec![],
        scope_amendments: vec![],
        verification_findings: vec![],
    };
    let text = prepare(Stage::Specification, &inputs)
        .unwrap()
        .extra_instructions
        .unwrap();
    for piece in [
        "task_1",
        "t1",
        "s1",
        "independentTest",
        "Read the receipt in an empty inbox.",
        "technicalDirection",
        "Reuse the mailer.",
        "Queue receipts.",
        "post_use",
        "outside Integrator",
    ] {
        assert!(text.contains(piece), "missing {piece}: {text}");
    }
    let input = crate::feature_forge::batch_budget::batch_prompt_projection(&manifest).unwrap();
    let brief = &input["features"][0]["brief"];
    assert_eq!(brief["stories"][0]["id"], "s1");
    assert_eq!(
        brief["technicalDirection"]["recommendation"],
        "Queue receipts."
    );
    assert_eq!(brief["taskStories"]["t1"][0], "s1");
    assert_eq!(brief["criterionStories"]["c1"][0], "s1");
    assert_eq!(brief["successCriteria"][1]["kind"], "post_use");
}

fn deliver_story(project: &Project, f: &Feature) {
    let db = project.service.connection().unwrap();
    db.execute("INSERT INTO pulsations(id, project_id, feature_name,status,stage,queue_sequence,created_at,updated_at)
                VALUES('delivered',?1,'Receipts','done','Integrator',1,'now','now')",[&project.id]).unwrap();
    db.execute("INSERT INTO jobs(id,pulsation_id,kind,status,created_at,updated_at,project_id,input_revision,generation,state_version,idempotency_key)
                VALUES('proof','delivered','run_stage::Integrator','done','now','now',?1,1,1,1,'proof')",[&project.id]).unwrap();
    assert_eq!(db.execute("UPDATE work_tasks SET state='done',completed_pulsation_id='delivered' WHERE feature_id=?1",[&f.id]).unwrap(),1);
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose)
            VALUES('accepted','delivered','Integrator','approved','now','now','artifact_review',1,7,'proof',1,'artifact_review')",[]).unwrap();
    db.execute(
        "UPDATE pulsations SET integration_checkpoint_id='accepted' WHERE id='delivered'",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO task_evidence(pulsation_id,job_id,generation,stage,task_id,evidence_json)
                SELECT 'delivered','proof',1,'Integrator',id,json_object('taskId',id,'criterionIds',json_array('t1-1'),
                'artifactPositions',json_array(0),'summary','receipt-42') FROM work_tasks WHERE feature_id=?1",[&f.id]).unwrap();
    db.execute(
        "UPDATE forge_features SET state='ready_for_review' WHERE id=?1",
        [&f.id],
    )
    .unwrap();
}

fn evidence_snapshot(db: &Connection, f: &Feature) -> String {
    db.query_row("SELECT json_array(r.brief_json,r.approved_at,t.id,t.draft_json,t.revision,t.state,t.completed_pulsation_id,
                       tr.draft_json,e.evidence_json,e.job_id,e.generation,p.state,p.content)
                  FROM forge_feature_revisions r JOIN work_tasks t ON t.feature_id=r.feature_id AND t.feature_revision=r.revision
                  JOIN work_task_revisions tr ON tr.task_id=t.id AND tr.revision=t.revision
                  JOIN task_evidence e ON e.task_id=t.id AND e.pulsation_id=t.completed_pulsation_id
                  JOIN forge_publications p ON p.feature_id=r.feature_id AND p.revision=r.revision
                  WHERE r.feature_id=?1 AND r.revision=?2",params![f.id,f.revision],|row|row.get(0)).unwrap()
}

fn corrective_seed(f: &Feature) -> CreationSeed {
    CreationSeed::CorrectiveRevision {
        feature_id: f.id.clone(),
        missing_criteria: vec!["c1".into()],
    }
}

#[test]
fn corrective_revision_starts_at_compass_and_keeps_delivered_work_and_evidence_after_ready() {
    let project = project();
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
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

    let s = &project.service;
    let (original, f) = approved_story(&project);
    let db = s.connection().unwrap();
    let first = s.feature_creation(&original.id).unwrap().unwrap();
    assert!(
        s.start_feature_creation(&project.id, corrective_seed(&f))
            .is_err(),
        "do not replace outstanding work"
    );
    deliver_story(&project, &f);
    let before = evidence_snapshot(&db, &f);
    assert!(before.contains("receipt-42"));
    let integration_proof = || {
        FeatureForgeService::new(s.clone())
            .snapshot(&project.id)
            .unwrap()
            .integration_evidence
    };
    let shown = integration_proof();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].summary, "receipt-42");
    assert_eq!(shown[0].criterion_ids, ["t1-1"]);
    assert!(
        s.start_feature_creation(
            &project.id,
            CreationSeed::CorrectiveRevision {
                feature_id: f.id.clone(),
                missing_criteria: vec!["unknown".into()]
            }
        )
        .is_err()
    );
    let barrier = Arc::new(Barrier::new(2));
    let starts: Vec<_> = (0..2)
        .map(|_| {
            let svc = s.clone();
            let id = project.id.clone();
            let seed = corrective_seed(&f);
            let sync = barrier.clone();
            std::thread::spawn(move || {
                sync.wait();
                svc.start_feature_creation(&id, seed).unwrap()
            })
        })
        .collect();
    let mut views = starts.into_iter().map(|t| t.join().unwrap());
    let c = views.next().unwrap();
    assert_eq!(views.next().unwrap().id, c.id, "one draft for one request");
    assert_ne!(c.id, original.id);
    assert_eq!(c.feature_id, f.id);
    assert_eq!(c.step, CreationStep::Plan);
    assert_eq!(c.brief, first.brief);
    assert_eq!(c.brief.as_ref().unwrap().0, 1);
    assert!(
        s.change_feature_creation(&c.id, CreationStep::Conversation, "Rewrite history")
            .is_err()
    );
    let claim = project.claim(COMPASS);
    let ctx = s.create_feature_context(&claim).unwrap().unwrap();
    assert!(
        ctx.contains("Missing criteria") && ctx.contains("c1") && ctx.contains("within 60 seconds"),
        "{ctx}"
    );
    assert_eq!(
        db.query_row(
            "SELECT status FROM pipeline_node_runs WHERE execution_id=?1 AND agent_id='amber'",
            [&c.execution_id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "reused"
    );
    let wrong = plan(false).replace("c1", "elsewhere");
    let back = project.answer(&claim, &wrong);
    assert!(rejected(&back).failed_tests.iter().any(|e| e.name == "c1"));
    let diluted = plan(false).replace("within 60 seconds", "within 60 days");
    let back = project.answer(&project.claim(COMPASS), &diluted);
    assert!(
        rejected(&back)
            .failed_tests
            .iter()
            .any(|e| e.name == "c1" && e.message.contains("Preserve the approved outcome"))
    );
    assert!(answered(
        &project.answer(&project.claim(COMPASS), &plan(false))
    ));
    finish_story(&project, &c);
    assert_eq!(evidence_snapshot(&db, &f), before);
    assert_eq!(
        s.reconcile_pending_feature_creations(&project.id).unwrap(),
        0,
        "a prior publication is not the new approval"
    );
    let count = || {
        db.query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1",
            [&f.id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(count(), 1);
    let updated = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(updated.id, f.id);
    assert_eq!(updated.approved_revision, Some(f.revision + 1));
    assert_eq!(
        count(),
        2,
        "new work gets a fresh id even with the same task title"
    );
    assert_eq!(
        s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
            .unwrap()
            .revision,
        f.revision + 1
    );
    assert_eq!(count(), 2);
    assert_eq!(evidence_snapshot(&db, &f), before);
    assert_eq!(s.feature_creation(&original.id).unwrap().unwrap(), first);
    assert_eq!(
        s.finish_feature_creation(&original.id, ReadyAction::LeaveInWave)
            .unwrap(),
        f,
        "the first receipt still names its own revision"
    );
    assert_eq!(db.query_row("SELECT count(*) FROM domain_trigger_outbox WHERE event='feature_approved' AND subject_id=?1",[&f.id],|r|r.get::<_,i64>(0)).unwrap(),2);
    assert_eq!(
        integration_proof(),
        shown,
        "the approved checkpoint still exposes the delivered proof"
    );
    // A delayed retry from the old review cannot silently become a new correction.
    db.execute(
        "UPDATE work_tasks SET state='done',completed_pulsation_id='delivered'
                  WHERE feature_id=?1 AND feature_revision=?2",
        params![f.id, updated.revision],
    )
    .unwrap();
    db.execute(
        "UPDATE forge_features SET state='ready_for_review' WHERE id=?1",
        [&f.id],
    )
    .unwrap();
    let old = s
        .start_feature_creation(&project.id, corrective_seed(&f))
        .unwrap();
    assert_eq!(old.id, c.id);
    assert_eq!(old.step, CreationStep::Done);
    let old = s
        .start_corrective_revision(&project.id, &f.id, f.revision, vec!["c1".to_owned()])
        .unwrap();
    assert_eq!(old.id, c.id);
    assert!(
        s.start_corrective_revision(&project.id, &f.id, f.revision + 12, vec!["c1".to_owned()])
            .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_corrective_revisions WHERE feature_id=?1",
            [&f.id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let next = s
        .start_corrective_revision(&project.id, &f.id, updated.revision, vec!["c1".to_owned()])
        .unwrap();
    assert_ne!(next.id, c.id);
    assert_eq!(next.step, CreationStep::Plan);
    assert_eq!(next.brief, c.brief);
    assert_eq!(evidence_snapshot(&db, &f), before);
}

#[test]
fn corrective_revision_archive_and_stale_approval_preserve_the_source() {
    let project = project();
    let (_, f) = approved_story(&project);
    deliver_story(&project, &f);
    let s = &project.service;
    let db = s.connection().unwrap();
    let before = evidence_snapshot(&db, &f);
    let c = s
        .start_feature_creation(&project.id, corrective_seed(&f))
        .unwrap();
    s.archive_feature_creation(&c.id, "Defer this fix.")
        .unwrap();
    assert_eq!(
        crate::feature_forge::service::feature(&db, &project.id, &f.id)
            .unwrap()
            .state,
        crate::feature_forge::FeatureState::ReadyForReview
    );
    let next = s
        .start_feature_creation(&project.id, corrective_seed(&f))
        .unwrap();
    assert_ne!(c.id, next.id);
    assert!(answered(
        &project.answer(&project.claim(COMPASS), &plan(false))
    ));
    finish_story(&project, &next);
    db.execute(
        "UPDATE forge_features SET state='done' WHERE id=?1",
        [&f.id],
    )
    .unwrap();
    assert!(
        s.finish_feature_creation(&next.id, ReadyAction::LeaveInWave)
            .is_err()
    );
    assert!(
        s.start_feature_creation(&project.id, corrective_seed(&f))
            .is_err()
    );
    assert_eq!(evidence_snapshot(&db, &f), before);
}

#[test]
fn corrective_publication_recovers_once_and_cannot_be_cancelled_after_approval() {
    let p = project();
    let (_, f) = approved_story(&p);
    deliver_story(&p, &f);
    let s = &p.service;
    let db = s.connection().unwrap();
    let before = evidence_snapshot(&db, &f);
    let c = s
        .start_feature_creation(&p.id, corrective_seed(&f))
        .unwrap();
    assert!(answered(&p.answer(&p.claim(COMPASS), &plan(false))));
    finish_story(&p, &c);
    let note = p.root.join(format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        f.id,
        f.revision + 1
    ));
    std::fs::write(&note, "# Human review\n").unwrap();
    let conflict = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap_err();
    assert!(conflict.to_string().contains("conflict"), "{conflict}");
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "# Human review\n");
    let forge = FeatureForgeService::new(s.clone());
    let request = crate::feature_forge::ApproveAndStartRequest {
        project_id: p.id.clone(),
        feature_id: f.id.clone(),
        expected_revision: f.revision + 1,
        request_id: "blocked-correction".into(),
    };
    let preview = forge.preview_approve_and_start(&request).unwrap();
    assert!(
        preview
            .blockers
            .iter()
            .any(|b| b.code == "publication_pending"),
        "{preview:?}"
    );
    let result = forge.approve_and_start(request).unwrap();
    assert!(
        result.pulsation_id.is_none()
            && result
                .blockers
                .iter()
                .any(|b| b.code == "publication_pending")
    );
    forge.move_to_wave(&p.id, &f.id, Wave::Current, 0).unwrap();
    let task_id: String = db
        .query_row(
            "SELECT id FROM work_tasks WHERE feature_id=?1 AND feature_revision=?2",
            params![f.id, f.revision + 1],
            |r| r.get(0),
        )
        .unwrap();
    let selections = vec![crate::feature_forge::TaskSelection {
        task_id: task_id.clone(),
        expected_revision: 1,
        manual_path_hint: None,
    }];
    let direct = crate::feature_forge::CreatePulsationFromTasksRequest {
        project_id: p.id.clone(),
        request_id: "blocked-direct".into(),
        title: f.title.clone(),
        tasks: selections,
    };
    let error = s.create_pulsation_from_tasks(direct).unwrap_err();
    assert!(error.to_string().contains("publication"), "{error}");
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pulsations WHERE project_id=?1",
            [&p.id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT state FROM work_tasks WHERE id=?1", [task_id], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "ready"
    );
    assert!(s.stop_feature_creation(&c.id).is_err());
    assert!(s.archive_feature_creation(&c.id, "Cannot cancel.").is_err());
    assert_eq!(
        s.feature_creation(&c.id).unwrap().unwrap().step,
        CreationStep::Ready
    );
    assert_eq!(evidence_snapshot(&db, &f), before);
    std::fs::remove_file(&note).unwrap();
    let reopened = open_with_clock(&p.data, Arc::clone(&p.clock));
    FeatureForgeService::new(reopened.clone())
        .retry_plan_publications(&p.id)
        .unwrap();
    reopened.reconcile_pending_feature_creations(&p.id).unwrap();
    assert_eq!(
        reopened.reconcile_pending_feature_creations(&p.id).unwrap(),
        0
    );
    assert_eq!(
        reopened.feature_creation(&c.id).unwrap().unwrap().step,
        CreationStep::Done
    );
    assert_eq!(evidence_snapshot(&db, &f), before);
    let new_tasks: i64 = db
        .query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1 AND feature_revision=?2",
            params![f.id, f.revision + 1],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_tasks, 1);
    assert!(
        std::fs::read_to_string(&note)
            .unwrap()
            .contains("Receive a receipt")
    );
}

#[test]
fn story_batches_put_foundation_first_then_ready_priority_and_expose_an_oversize_task() {
    let p = project();
    let c = p
        .service
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    let mut b: serde_json::Value = serde_json::from_str(answer_json(&brief(&p.billing))).unwrap();
    let mut extra = b["stories"][0].clone();
    extra["priority"] = json!(2);
    extra["id"] = json!("s2");
    extra["title"] = json!("Print a copy");
    b["stories"].as_array_mut().unwrap().push(extra);
    assert!(answered(&p.answer(&p.claim(AMBER), &b.to_string())));
    let mut v: serde_json::Value = serde_json::from_str(answer_json(&plan(false))).unwrap();
    v["criteria"][0]["storyIds"] = json!(["s1", "s2"]);
    let task = |id: &str, kind: &str, stories: &[&str], deps: &[&str]| {
        json!({"id":id,"title":format!("Prepare {id}"),"kind":kind,
        "description":"Send a receipt.","criteria":[{"id":format!("{id}-1"),"description":"Sent once."}],
        "touchedModules": [{"scope":"parts","name":"."}], "newDependencies": [], "criterionLinks":["c1"],"storyIds":stories,"dependsOn":deps})
    };
    v["tasks"] = json!([
        task("late", "feature", &["s2"], &["early"]),
        task("early", "feature", &["s1"], &["bridge"]),
        task("bridge", "feature", &["s2"], &["base"]),
        task("base", "foundation", &[], &[]),
        task("t1", "feature", &["s1"], &[])
    ]);
    v["tasks"][0]["description"] = json!("A longer description of the feature. ".repeat(100));
    assert!(answered(&p.answer(&p.claim(COMPASS), &v.to_string())));
    finish_story(&p, &c);
    let groups = p.service.suggest_creation_batches(&c.id).unwrap();
    let order: Vec<_> = groups
        .iter()
        .flat_map(|batch| batch.task_ids.iter().map(String::as_str))
        .collect();
    assert_eq!(order, ["base", "t1", "bridge", "early", "late"]);
    assert!(groups[0].foundation && groups[0].story_ids.is_empty());
    assert_eq!(groups[1].story_ids, ["s1"]);
    assert!(groups.iter().all(|g| g.required_chars <= g.limit_chars));
    assert_eq!(
        p.service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .suggested_batches,
        groups
    );
    let db = p.service.connection().unwrap();
    db.execute("INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES('runtime.context_chars_limit','1200','now')",[]).unwrap();
    let limited = p.service.suggest_creation_batches(&c.id).unwrap();
    assert!(
        limited
            .iter()
            .any(|g| g.task_ids == ["late"] && g.required_chars > g.limit_chars)
    );
    p.service
        .update_composition_settings(
            &p.id,
            crate::orchestration::composition::settings::CompositionSettings {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
    let composed = p.service.suggest_creation_batches(&c.id).unwrap();
    assert!(
        composed
            .iter()
            .all(|g| g.limit_chars == 32_000 && g.required_chars <= g.limit_chars)
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1",
            [&c.feature_id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn same_story_tasks_share_one_batch_to_the_exact_admission_boundary() {
    let p = project();
    let s = &p.service;
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    assert!(answered(&p.answer(&p.claim(AMBER), &brief(&p.billing))));
    let mut v: serde_json::Value = serde_json::from_str(answer_json(&plan(false))).unwrap();
    let mut t = v["tasks"][0].clone();
    t["id"] = json!("t2");
    t["title"] = json!("Track the receipt");
    t["dependsOn"] = json!(["t1"]);
    v["tasks"].as_array_mut().unwrap().push(t);
    assert!(answered(&p.answer(&p.claim(COMPASS), &v.to_string())));
    finish_story(&p, &c);
    let db = s.connection().unwrap();
    let preview = |limit: usize| {
        db.execute("INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES('runtime.context_chars_limit',?1,'now')",[(2*limit).to_string()]).unwrap();
        s.suggest_creation_batches(&c.id).unwrap()
    };
    let wide = preview(100_000);
    assert_eq!(wide.len(), 1);
    assert_eq!(wide[0].task_ids, ["t1", "t2"]);
    let required = wide[0].required_chars;
    let exact = preview(required);
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].required_chars, exact[0].limit_chars);
    let split = preview(required - 1);
    assert_eq!(split.len(), 2);
    assert_eq!(split[0].task_ids, ["t1"]);
    assert_eq!(split[1].task_ids, ["t2"]);
    assert!(split.iter().all(|g| g.required_chars <= g.limit_chars));
    // Compare the forecast to the admission of actual UUIDs, not another forecast.
    let approved = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let forge = FeatureForgeService::new(s.clone());
    let req = crate::feature_forge::ApproveAndStartRequest {
        project_id: p.id.clone(),
        feature_id: approved.id,
        expected_revision: approved.revision,
        request_id: "compare-real-admission".into(),
    };
    let gate = |limit: usize| {
        db.execute(
            "UPDATE runtime_settings SET value=?1 WHERE key='runtime.context_chars_limit'",
            [(2 * limit).to_string()],
        )
        .unwrap();
        forge
            .preview_approve_and_start(&req)
            .unwrap()
            .blockers
            .into_iter()
            .find(|b| b.code == "context_budget")
    };
    let under = gate(required - 1).expect("one character below the required context must block");
    assert!(
        under
            .message
            .contains(&format!("needs {required} characters")),
        "{under:?}"
    );
    assert_eq!(gate(required), None);
}

#[test]
fn story_scope_is_validated_when_revising_from_the_legacy_forge() {
    let p = project();
    let (_, f) = approved_story(&p);
    let forge = FeatureForgeService::new(p.service.clone());
    let revise = |b| forge.revise(&p.id, &f.id, f.revision, b);
    let mut b = f.brief.clone();
    b.stories[0].priority = 0;
    assert!(revise(b).is_err());
    let mut b = f.brief.clone();
    b.criterion_stories
        .get_mut("c1")
        .unwrap()
        .push("ghost".into());
    assert!(revise(b).is_err());
    let mut b = f.brief.clone();
    b.task_stories.clear();
    assert!(revise(b).is_err());
    let mut b = f.brief.clone();
    b.stories.clear();
    b.edge_cases.clear();
    b.success_criteria.clear();
    b.technical_direction = None;
    b.task_stories.clear();
    b.task_bindings.clear();
    b.task_plan_ids.clear();
    b.task_criterion_links.clear();
    b.criterion_stories.clear();
    b.objective = "Send receipts for every paid order.".into();
    let revised = revise(b).unwrap();
    assert_eq!(revised.brief.stories, f.brief.stories);
    assert_eq!(revised.brief.criterion_stories, f.brief.criterion_stories);
    assert!(revised.brief.task_bindings.is_empty());
}

#[test]
fn excessive_story_bytes_fail_at_amber_before_a_plan_is_requested() {
    let p = project();
    let c = p
        .service
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Send receipts.".into(),
            },
        )
        .unwrap();
    let mut b: serde_json::Value = serde_json::from_str(answer_json(&brief(&p.billing))).unwrap();
    let long = "A repeatable event. ".repeat(80);
    b["stories"][0]["scenarios"] = json!(
        (0..16)
            .map(|n| json!({"given":format!("{n} {long}"),"when":long,"then":long}))
            .collect::<Vec<_>>()
    );
    let story = b["stories"][0].clone();
    for i in 2..=4 {
        let mut copy = story.clone();
        copy["id"] = json!(format!("s{i}"));
        b["stories"].as_array_mut().unwrap().push(copy);
    }
    assert!(b.to_string().len() > 250_000);
    let answer = p.answer(&p.claim(AMBER), &b.to_string());
    assert!(
        rejected(&answer)
            .failed_tests
            .iter()
            .any(|f| f.name == "briefSize")
    );
    assert!(
        p.service
            .feature_creation(&c.id)
            .unwrap()
            .unwrap()
            .brief
            .is_none()
    );
}

#[test]
fn partial_correction_covers_only_the_original_links_for_each_measure() {
    let p = project();
    let s = &p.service;
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Send receipts.".into(),
            },
        )
        .unwrap();
    let mut b: serde_json::Value = serde_json::from_str(answer_json(&brief(&p.billing))).unwrap();
    let mut second = b["stories"][0].clone();
    second["id"] = json!("s2");
    second["title"] = json!("Receipt history");
    b["stories"].as_array_mut().unwrap().push(second);
    b["successCriteria"][0]["criterionIds"] = json!(["c1", "c2"]);
    b["successCriteria"][0]["storyIds"] = json!(["s1", "s2"]);
    assert!(answered(&p.answer(&p.claim(AMBER), &b.to_string())));
    let mut v: serde_json::Value = serde_json::from_str(answer_json(&plan(false))).unwrap();
    for id in ["c2", "c3"] {
        let mut next = v["criteria"][0].clone();
        next["id"] = json!(id);
        next["storyIds"] = json!(["s2"]);
        v["criteria"].as_array_mut().unwrap().push(next);
    }
    v["tasks"][0]["storyIds"] = json!(["s1", "s2"]);
    v["tasks"][0]["criterionLinks"] = json!(["c1", "c2", "c3"]);
    assert!(answered(&p.answer(&p.claim(COMPASS), &v.to_string())));
    finish_story(&p, &c);
    let f = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    deliver_story(&p, &f);
    let change = s
        .start_corrective_revision(&p.id, &f.id, f.revision, vec!["c1".into(), "c3".into()])
        .unwrap();
    v["criteria"].as_array_mut().unwrap().remove(1);
    v["tasks"][0]["criterionLinks"] = json!(["c1", "c3"]);
    assert!(answered(&p.answer(&p.claim(COMPASS), &v.to_string())));
    let prumo = p.claim(PRUMO);
    let context = s.create_feature_context(&prumo).unwrap().unwrap();
    assert!(context.contains("Missing criteria for this corrective revision"));
    assert!(answered(&p.answer(&prumo, &prumo_ok())));
    s.answer_creation_plan(&change.id, 1, None).unwrap();
    let sextant = p.claim(SEXTANT);
    assert!(
        s.create_feature_context(&sextant)
            .unwrap()
            .unwrap()
            .contains("Missing criteria for this corrective revision")
    );
    assert!(answered(&p.answer(&sextant, &assessment(None, &p.billing))));
    s.approve_feature_creation(&change.id, 1, 1).unwrap();
    s.suggest_creation_wave(&change.id).unwrap();
    s.choose_creation_wave(&change.id, Wave::Next).unwrap();
    let updated = s
        .finish_feature_creation(&change.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(updated.brief.criteria.len(), 3);
    assert_eq!(updated.brief.success_criteria, f.brief.success_criteria);
    assert_eq!(updated.brief.criterion_stories, f.brief.criterion_stories);
    assert_eq!(updated.brief.task_criterion_links["t1"], ["c1", "c3"]);
}

#[test]
fn corrective_conflict_requires_a_reason_for_the_exact_assessment_and_leaves_base_untouched() {
    let p =
        super::architecture_tests::indexed(Some(ikore_contracts::architecture::RuleChecker::Agent));
    let s = &p.service;
    let (_, f) = approved_story(&p);
    deliver_story(&p, &f);
    let db = s.connection().unwrap();
    let previous = || {
        crate::feature_forge::service::preflight_finding_for(&db, &f.id, f.revision)
            .unwrap()
            .unwrap()
    };
    let original = previous();
    let c = s
        .start_corrective_revision(&p.id, &f.id, f.revision, vec!["c1".into()])
        .unwrap();
    assert!(answered(&p.answer(&p.claim(COMPASS), &plan(false))));
    assert!(answered(&p.answer(&p.claim(PRUMO), &prumo_ok())));
    s.answer_creation_plan(&c.id, 1, None).unwrap();
    let claim = p.claim(SEXTANT);
    assert!(
        s.create_feature_context(&claim)
            .unwrap()
            .unwrap()
            .contains("project_agent")
    );
    let unlinked = assessment(Some("project_agent"), &p.billing).replace("advisory", "blocking");
    assert!(
        rejected(&p.answer(&claim, &unlinked))
            .failed_tests
            .iter()
            .any(|e| e.name == "conflicts")
    );
    let claim = p.claim(SEXTANT);
    assert!(
        s.create_feature_context(&claim)
            .unwrap()
            .unwrap()
            .contains("[R-07]")
    );
    let conflict = assessment(Some("R-07"), &p.billing).replace("advisory", "blocking");
    assert!(answered(&p.answer(&claim, &conflict)));
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
    assert!(s.explain_corrective_non_conflict(&c.id, 1, " ").is_err());
    assert!(
        s.explain_corrective_non_conflict(&c.id, 2, "An unrelated review.")
            .is_err()
    );
    s.explain_corrective_non_conflict(&c.id, 1, "This correction uses the original native path.")
        .unwrap();
    let resolved = s
        .feature_creation(&c.id)
        .unwrap()
        .unwrap()
        .architecture
        .unwrap();
    assert_eq!(resolved.ruptures[0].state, "not_conflict");
    assert!(
        s.explain_corrective_non_conflict(&c.id, 1, "Overwriting the original.")
            .is_err()
    );
    assert_eq!(previous(), original);
    s.change_feature_creation(&c.id, CreationStep::Assessment, "Recheck the native path.")
        .unwrap();
    let claim = p.claim(SEXTANT);
    s.create_feature_context(&claim).unwrap();
    assert!(answered(&p.answer(&claim, &conflict)));
    assert!(
        s.approve_feature_creation(&c.id, 1, 1).is_err(),
        "previous resolution must not authorize the next finding"
    );
    assert!(
        s.explain_corrective_non_conflict(&c.id, 1, "Stale.")
            .is_err()
    );
    let reason = "Native mail is already supported.";
    s.explain_corrective_non_conflict(&c.id, 2, reason).unwrap();
    s.approve_feature_creation(&c.id, 1, 1).unwrap();
    s.suggest_creation_wave(&c.id).unwrap();
    s.choose_creation_wave(&c.id, Wave::Next).unwrap();
    let fixed = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let new = crate::feature_forge::service::preflight_finding_for(&db, &f.id, fixed.revision)
        .unwrap()
        .unwrap();
    assert_eq!(new.reason.as_deref(), Some(reason));
    assert_eq!(
        new.resolution,
        crate::feature_forge::preflight::PreflightResolution::Dismissed
    );
    assert_eq!(previous(), original);
}

#[test]
fn identical_descriptions_still_dispatch_the_selected_story_by_uuid() {
    let p = project();
    let s = &p.service;
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Send receipts.".into(),
            },
        )
        .unwrap();
    let mut b: serde_json::Value = serde_json::from_str(answer_json(&brief(&p.billing))).unwrap();
    let mut second = b["stories"][0].clone();
    second["id"] = json!("s2");
    second["title"] = json!("Receipt history");
    b["stories"].as_array_mut().unwrap().push(second);
    assert!(answered(&p.answer(&p.claim(AMBER), &b.to_string())));
    let mut v: serde_json::Value = serde_json::from_str(answer_json(&plan(false))).unwrap();
    v["criteria"][0]["storyIds"] = json!(["s1", "s2"]);
    let mut other = v["tasks"][0].clone();
    other["id"] = json!("t2");
    other["storyIds"] = json!(["s2"]);
    v["tasks"].as_array_mut().unwrap().push(other);
    assert!(answered(&p.answer(&p.claim(COMPASS), &v.to_string())));
    finish_story(&p, &c);
    let approved = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let forge = FeatureForgeService::new(s.clone());
    forge
        .move_to_wave(&p.id, &approved.id, Wave::Current, 0)
        .unwrap();
    let key = approved
        .brief
        .task_bindings
        .iter()
        .find(|(_, local)| local.as_str() == "t2")
        .unwrap()
        .0
        .clone();
    let selected = crate::feature_forge::TaskSelection {
        task_id: key.clone(),
        expected_revision: 1,
        manual_path_hint: None,
    };
    let pulse = s
        .create_pulsation_from_tasks(crate::feature_forge::CreatePulsationFromTasksRequest {
            project_id: p.id.clone(),
            request_id: "selected-task".into(),
            title: approved.title,
            tasks: vec![selected],
        })
        .unwrap();
    let raw: String = s
        .connection()
        .unwrap()
        .query_row(
            "SELECT manifest_json FROM pulsation_batches WHERE pulsation_id=?1",
            [pulse.id],
            |r| r.get(0),
        )
        .unwrap();
    let m: crate::feature_forge::BatchManifest = serde_json::from_str(&raw).unwrap();
    assert_eq!(m.tasks.len(), 1);
    assert_eq!(m.tasks[0].id, key);
    use crate::orchestration::composition::{
        Stage,
        recipes::{StageInputs, prepare},
    };
    let input = StageInputs {
        title: m.title.clone(),
        manifest: Some(m),
        ..Default::default()
    };
    let guidance = prepare(Stage::Specification, &input)
        .unwrap()
        .extra_instructions
        .unwrap();
    assert!(
        guidance.contains("task_1: plan t2, stories [s2]"),
        "{guidance}"
    );
    assert!(!guidance.contains("task_1: plan t1"));
}
