//! What the Forge reads of a creation and the choices of the developer that ask no agent.

use super::architecture_tests::{compare, comparison_request, indexed, review, to_ready};
use super::*;
use crate::feature_forge::{CompletionReceipt, FeatureState, Wave};
use crate::persistence_service::PlanChoice;
use ikore_contracts::architecture::{FactCitationV1, RuleChecker};
use ikore_contracts::forge::RuptureDecisionV1;

fn read(p: &Project, id: &str) -> crate::persistence_service::CreationReading {
    p.service.creation_reading(id).unwrap().unwrap()
}

fn approved(p: &Project, title: &str) -> String {
    let forge = FeatureForgeService::new(p.service.clone());
    let made = forge
        .create(CreateFeatureRequest {
            project_id: p.id.clone(),
            request_id: title.into(),
            title: title.into(),
            idea: format!("{title} for orders."),
        })
        .unwrap();
    let mut brief = forge.get(&p.id, &p.billing).unwrap().brief;
    brief.task_bindings.clear();
    let revised = forge.revise(&p.id, &made.id, made.revision, brief).unwrap();
    forge.approve(&p.id, &made.id, revised.revision).unwrap();
    made.id
}

fn wave_of_board(p: &Project, wave: Option<Wave>) -> Vec<String> {
    let mut found: Vec<_> = p
        .service
        .forge_reading(&p.id)
        .unwrap()
        .snapshot
        .features
        .into_iter()
        .filter(|f| f.wave == wave)
        .collect();
    found.sort_by_key(|f| f.position);
    found.into_iter().map(|f| f.title).collect()
}

#[test]
fn the_conversation_is_read_with_its_answers_and_the_question_that_waits() {
    let p = project();
    let s = &p.service;
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Receipts by mail.".into(),
            },
        )
        .unwrap();
    let start = read(&p, &c.id);
    assert_eq!(start.seed, "Receipts by mail.");
    assert!(start.talk.is_empty() && start.question.is_none());
    assert_eq!(start.agents.len(), 4);
    assert_eq!(start.agents[0].name, "Amber");
    assert_eq!(start.agents[0].runs, 0, "nobody worked yet");
    assert_eq!(start.principles, ["PROJECT_AGENT.md"]);

    let amber = p.claim(AMBER);
    p.answer(
        &amber,
        "ASK {\"prompt\":\"Who reads it?\",\"options\":[{\"label\":\"Shop owners\",\"recommended\":true},{\"label\":\"Buyers\"}]}\nASK {\"prompt\":\"In which format?\",\"options\":[{\"label\":\"PDF\"}]}",
    );
    let asked = read(&p, &c.id);
    let question = asked.question.clone().unwrap();
    assert_eq!((question.position, question.total), (0, 2));
    assert_eq!(question.question.prompt, "Who reads it?");
    assert_eq!(asked.talk.len(), 1, "one question at a time");
    assert!(asked.talk[0].answer.is_none());

    s.answer_pipeline_question(&question.checkpoint_id, 0, Some("Buyers"), "one")
        .unwrap();
    let next = read(&p, &c.id);
    assert_eq!(next.question.as_ref().unwrap().position, 1);
    assert_eq!(next.talk[0].answer.as_deref(), Some("Buyers"));
    assert_eq!(next.talk[1].prompt, "In which format?");
    s.answer_pipeline_question(&question.checkpoint_id, 1, None, "two")
        .unwrap();
    let done = read(&p, &c.id);
    assert!(done.question.is_none());
    assert!(done.talk[1].skipped);
    let all = s.forge_reading(&p.id).unwrap();
    assert_eq!(all.creations.len(), 1);
    assert!(all.can_create);
}

#[test]
fn the_cards_and_the_flags_are_read_back_and_a_grade_is_the_developers() {
    let p = project();
    let s = &p.service;
    let c = at_the_assessment(&p);
    let before = read(&p, &c.id);
    assert_eq!(before.plan_cards["t1"].decision, CardDecision::Accept);
    assert!(before.waits_for_review);
    assert!(before.assessed_ice.is_none());
    let ice = before.view.assessment.as_ref().unwrap().1.ice.clone();
    let impact = if ice.impact == 5 { 1 } else { ice.impact + 1 };
    s.grade_creation_assessment(&c.id, 1, (impact, ice.confidence, ice.effort))
        .unwrap();
    let after = read(&p, &c.id);
    assert_eq!(after.view.assessment.as_ref().unwrap().1.ice.impact, impact);
    assert_eq!(
        after.view.assessment.as_ref().unwrap().0,
        1,
        "no new version"
    );
    assert_eq!(after.assessed_ice.unwrap().impact, ice.impact);
    assert!(s.grade_creation_assessment(&c.id, 2, (1, 1, 1)).is_err());
    assert!(s.grade_creation_assessment(&c.id, 1, (0, 1, 1)).is_err());
    s.approve_feature_creation(&c.id, 1, 1).unwrap();
    s.decide_creation_dependency(
        &c.id,
        &p.billing,
        ikore_contracts::forge::DependencyDirectionV1::Waits,
        true,
    )
    .unwrap();
    let key = format!("waits:{}", p.billing);
    assert_eq!(
        read(&p, &c.id).dependency_cards[&key].decision,
        CardDecision::Accept
    );
    let (wave, _) = s.suggest_creation_wave(&c.id).unwrap();
    s.choose_creation_wave(&c.id, wave).unwrap();
    let f = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(f.evaluation.impact, Some(impact), "the grade goes with it");
    let all = s.forge_reading(&p.id).unwrap();
    assert!(all.creations.is_empty(), "a finished one is a feature");
    assert_eq!(all.created_by[&c.execution_id], f.id);
}

#[test]
fn a_break_comes_with_the_paths_the_reworded_rule_and_the_arrows() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    let found = read(&p, &c.id);
    let choices = &found.choices["R-07"];
    assert_eq!(choices.paths, ["crates/api/src/lib.rs"]);
    assert!(
        choices
            .arrows
            .iter()
            .any(|a| a.from == "api" && a.to == "db" && a.new)
    );
    let replacement = choices.replacement.clone().unwrap();
    assert!(matches!(
        &replacement.expression,
        FactCitationV1::AllowedDependencies { from, allowed, .. }
            if from == "api" && allowed == &["db"]
    ));
    // The wording the host offers is one it accepts.
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    let mut request = comparison_request();
    request.decision = RuptureDecisionV1::ChangeRule { replacement };
    request.decision_text = Some("The API may read the store directly.".into());
    s.approve_creation_rupture(&c.id, &request).unwrap();
    let decided = read(&p, &c.id);
    assert_eq!(decided.ruptures["R-07"].request.as_ref(), Some(&request));
}

#[test]
fn the_words_the_developer_adjusted_are_the_ones_that_go_to_sky() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    let mut request = comparison_request();
    request.decision_text = Some("Só este arquivo pode abrir o banco.".into());
    assert!(
        s.approve_creation_rupture(&c.id, &request).is_err(),
        "the prose of Sky is English"
    );
    request.decision_text = Some("Only the receipt file may open the store.".into());
    s.approve_creation_rupture(&c.id, &request).unwrap();
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let text = std::fs::read_dir(p.root.join("observatory/decisions"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Only the receipt file may open the store."));
    assert!(!text.contains("Allow the approved import only"));
}

#[test]
fn version_two_becomes_the_plan_without_compass_and_version_one_comes_back() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    let alternative = PlanChoice::Alternative {
        assessment_version: 1,
        rule_id: "R-07".into(),
    };
    assert!(
        s.use_creation_plan(&c.id, &alternative).is_err(),
        "there is no alternative before the analysis"
    );
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    assert_eq!(s.use_creation_plan(&c.id, &alternative).unwrap(), 2);
    let two = read(&p, &c.id);
    assert_eq!(two.view.step, CreationStep::Plan);
    assert_eq!(two.view.plan_versions, [1, 2]);
    let architecture = two.view.architecture.as_ref().unwrap();
    assert!(
        architecture
            .fits
            .iter()
            .all(|fit| fit.broken_rules.is_empty())
    );
    assert!(!two.waits_for_review, "Prumo looks at it first");
    let prumo = p.claim(PRUMO);
    assert!(answered(&p.answer(&prumo, &prumo_ok())));
    assert!(read(&p, &c.id).waits_for_review);
    s.answer_creation_plan(&c.id, 2, None).unwrap();
    let sextant = p.claim(SEXTANT);
    assert!(answered(&p.answer(&sextant, &assessment(None, &p.billing))));
    let assessed = read(&p, &c.id);
    assert!(
        assessed
            .view
            .architecture
            .as_ref()
            .unwrap()
            .ruptures
            .is_empty()
    );
    s.approve_feature_creation(&c.id, 1, 2).unwrap();

    assert_eq!(
        s.use_creation_plan(&c.id, &PlanChoice::Version(1)).unwrap(),
        3
    );
    let back = read(&p, &c.id);
    assert_eq!(back.view.approved_versions, None);
    assert_eq!(
        back.view.plan.as_ref().unwrap().1,
        s.creation_plan_version(&c.id, 1).unwrap().unwrap()
    );
    let architecture = back.view.architecture.as_ref().unwrap();
    assert_eq!(architecture.fits[0].broken_rules, ["R-07"]);
    assert!(s.use_creation_plan(&c.id, &PlanChoice::Version(9)).is_err());
}

#[test]
fn a_fourth_feature_enters_now_and_waits_for_a_place_to_start() {
    let p = project();
    let forge = FeatureForgeService::new(p.service.clone());
    let names = ["One", "Two", "Three", "Four"];
    let ids: Vec<String> = names.iter().map(|name| approved(&p, name)).collect();
    for id in &ids {
        forge.place(&p.id, id, Some(Wave::Current), None).unwrap();
    }
    assert_eq!(wave_of_board(&p, Some(Wave::Current)), names);
    let start = |id: &str| {
        let f = forge.get(&p.id, id).unwrap();
        forge
            .preview_approve_and_start(&crate::feature_forge::ApproveAndStartRequest {
                project_id: p.id.clone(),
                feature_id: id.to_owned(),
                expected_revision: f.revision,
                request_id: "start".into(),
            })
            .unwrap()
            .blockers
            .into_iter()
            .find(|blocker| blocker.code == "wave_capacity")
    };
    assert!(start(&ids[2]).is_none());
    assert!(start(&ids[3]).unwrap().message.contains("4 of 3"));
    let snapshot = forge.snapshot(&p.id).unwrap();
    let task = snapshot
        .tasks
        .iter()
        .find(|t| t.draft.feature_id.as_deref() == Some(ids[3].as_str()))
        .unwrap();
    let batch = crate::feature_forge::CreatePulsationFromTasksRequest {
        project_id: p.id.clone(),
        request_id: "batch".into(),
        title: "Four".into(),
        tasks: vec![crate::feature_forge::TaskSelection {
            task_id: task.id.clone(),
            expected_revision: task.revision,
            manual_path_hint: None,
        }],
    };
    let refused = p.service.create_pulsation_from_tasks(batch.clone());
    assert!(refused.unwrap_err().to_string().contains("4 of 3"));

    // Its place in the order is what counts, and a feature that leaves makes room.
    forge
        .place(&p.id, &ids[3], Some(Wave::Current), Some(&ids[0]))
        .unwrap();
    assert_eq!(
        wave_of_board(&p, Some(Wave::Current)),
        ["Four", "One", "Two", "Three"]
    );
    assert!(start(&ids[3]).is_none());
    assert!(start(&ids[2]).is_some());
    let away = forge.place(&p.id, &ids[0], None, None).unwrap();
    assert_eq!((away.wave, away.state), (None, FeatureState::Approved));
    assert!(start(&ids[2]).is_none());
}

#[test]
fn a_delivery_lacks_one_proof_and_is_closed_with_the_reason() {
    let p = project();
    let s = &p.service;
    let forge = FeatureForgeService::new(s.clone());
    let f = forge.get(&p.id, &p.billing).unwrap();
    let ask = || forge.request_evidence(&p.id, &p.billing, f.revision, "c1");
    assert!(ask().is_err(), "nothing was delivered yet");
    let db = s.connection().unwrap();
    db.execute(
        "UPDATE work_tasks SET state='done' WHERE id=?1",
        [&p.billing_task],
    )
    .unwrap();
    db.execute(
        "UPDATE forge_features SET state='ready_for_review' WHERE id=?1",
        [&p.billing],
    )
    .unwrap();
    drop(db);
    let task = ask().unwrap();
    assert_eq!(task.state, "ready");
    assert_eq!(task.draft.criteria[0].id, "c1");
    assert!(
        task.draft
            .title
            .starts_with("Evidence: An order is charged once")
    );
    assert!(ask().is_err(), "asked once");
    assert!(forge.complete(&p.id, &p.billing, f.revision).is_err());
    // The core counts the proofs itself: neither way of closing takes the word of the screen.
    let unproven = forge.complete_proven(&p.id, &p.billing, f.revision);
    assert!(unproven.unwrap_err().to_string().contains("no evidence"));
    let receipt = CompletionReceipt {
        reason: "Checked by hand on the trackpad.".into(),
        missing: Vec::new(),
    };
    forge
        .complete_with_reason(&p.id, &p.billing, f.revision, &receipt)
        .unwrap();
    let written: String = s
        .connection()
        .unwrap()
        .query_row(
            "SELECT result_json FROM forge_commands WHERE kind='complete_feature'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(written.contains("\"missing\":[\"c1\"]"), "{written}");
    let all = s.forge_reading(&p.id).unwrap();
    assert_eq!(
        all.delivered[&p.billing].reason.as_deref(),
        Some("Checked by hand on the trackpad.")
    );
    let task = all.snapshot.tasks.iter().find(|t| t.id == task.id).unwrap();
    assert_eq!(task.state, "superseded");
}

#[test]
fn a_creation_leaves_its_feature_in_a_full_now() {
    let p = project();
    let forge = FeatureForgeService::new(p.service.clone());
    for name in ["One", "Two", "Three"] {
        let id = approved(&p, name);
        forge.place(&p.id, &id, Some(Wave::Current), None).unwrap();
    }
    let c = at_the_assessment(&p);
    p.service.approve_feature_creation(&c.id, 1, 1).unwrap();
    p.service.suggest_creation_wave(&c.id).unwrap();
    p.service
        .choose_creation_wave(&c.id, Wave::Current)
        .unwrap();
    // Asked to start in a full Now, it refuses before anything is written.
    let refused = p
        .service
        .finish_feature_creation(&c.id, ReadyAction::ImplementNow);
    assert!(refused.unwrap_err().to_string().contains("4 of 3"));
    assert_eq!(read(&p, &c.id).view.step, CreationStep::Ready);
    let placed = p
        .service
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(placed.wave, Some(Wave::Current));
    assert_eq!(wave_of_board(&p, Some(Wave::Current)).len(), 4);
}

#[test]
fn the_first_card_that_is_dragged_leaves_the_others_as_the_board_showed_them() {
    let p = project();
    let forge = FeatureForgeService::new(p.service.clone());
    let ids: Vec<String> = ["Low", "High", "Moved"]
        .iter()
        .map(|name| approved(&p, name))
        .collect();
    let db = p.service.connection().unwrap();
    for (id, impact) in ids.iter().zip([1, 5, 3]) {
        // The first Forge gave everyone the same place: the higher ICE comes first.
        db.execute(
            "UPDATE forge_features SET wave='next', position=0, evaluation_json=json_set(
                evaluation_json,'$.impact',?2,'$.confidence',3,'$.effort',1) WHERE id=?1",
            rusqlite::params![id, impact],
        )
        .unwrap();
    }
    drop(db);
    assert_eq!(
        wave_of_board(&p, Some(Wave::Next)),
        ["High", "Moved", "Low"]
    );
    forge
        .place(&p.id, &ids[2], Some(Wave::Next), Some(&ids[1]))
        .unwrap();
    assert_eq!(
        wave_of_board(&p, Some(Wave::Next)),
        ["Moved", "High", "Low"]
    );
}
