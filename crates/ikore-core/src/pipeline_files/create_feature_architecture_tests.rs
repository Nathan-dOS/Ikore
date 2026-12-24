//! Characterization at the host boundary, including the bytes that survive a restart.
use super::*;

fn no_marker(root: &Path, marker: &str) {
    for item in std::fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            no_marker(&path, marker);
        } else {
            let data = std::fs::read(&path).unwrap();
            assert!(
                !data.windows(marker.len()).any(|v| v == marker.as_bytes()),
                "raw architecture retained in {}",
                path.display()
            );
        }
    }
}

#[test]
fn raw_forge_delivers_observations_but_never_keeps_the_graph_or_claims_clearance() {
    let p = project();
    let marker = "volatileforge9471";
    std::fs::write(
        p.root.join("Cargo.toml"),
        format!("[package]\nname = \"{marker}\"\nversion = \"1.0.0\"\n"),
    )
    .unwrap();
    std::fs::write(
        p.root.join(format!("src/{marker}.rs")),
        "pub fn invoice() {}\n",
    )
    .unwrap();
    std::fs::write(p.root.join(".gitignore"), "excluded/\n").unwrap();
    std::fs::create_dir(p.root.join("excluded")).unwrap();
    std::fs::write(
        p.root.join("excluded/Cargo.toml"),
        "[package]\nname = \"invisiblecrate\"\n",
    )
    .unwrap();
    assert!(!p.root.join("observatory").exists());
    let service = &p.service;
    let c = service
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Receipts for invoices.".into(),
            },
        )
        .unwrap();
    let view = serde_json::to_value(&c).unwrap();
    assert_eq!(
        view["architecture"]["context"]["base"], "C",
        "always expose the architecture base"
    );
    assert_eq!(view["architecture"]["offerLoad"], true);
    let amber = p.claim(AMBER);
    let prompt = service.create_feature_context(&amber).unwrap().unwrap();
    assert!(prompt.contains("observed patterns, not rules"));
    assert!(
        prompt.contains(marker),
        "the host must actually read the graph"
    );
    assert!(!prompt.contains("invisiblecrate"));
    assert!(answered(&p.answer(&amber, &brief(&p.billing))));
    let compass = p.claim(COMPASS);
    let prompt = service.create_feature_context(&compass).unwrap().unwrap();
    assert!(prompt.contains(marker));
    assert!(answered(&p.answer(&compass, &plan(false))));
    let reviewer = p.claim(PRUMO);
    assert!(
        service
            .create_feature_context(&reviewer)
            .unwrap()
            .unwrap()
            .contains(marker)
    );
    assert!(answered(&p.answer(&reviewer, &prumo_ok())));
    service
        .decide_creation_card(
            &c.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    service.answer_creation_plan(&c.id, 1, None).unwrap();
    let assessor = p.claim(SEXTANT);
    let prompt = service.create_feature_context(&assessor).unwrap().unwrap();
    assert!(
        prompt.contains("not checked: project has no accepted rules"),
        "{prompt}"
    );
    assert!(prompt.contains("compared with observed patterns, not rules"));
    let bad =
        assessment(None, &p.billing).replace("Small and valuable.", "No architecture conflict.");
    assert!(
        rejected(&p.answer(&assessor, &bad))
            .failed_tests
            .iter()
            .any(|f| f.name == "architectureBase")
    );
    let assessor = p.claim(SEXTANT);
    assert!(answered(
        &p.answer(&assessor, &assessment(None, &p.billing))
    ));
    service.approve_feature_creation(&c.id, 1, 1).unwrap();
    let (wave, _) = service.suggest_creation_wave(&c.id).unwrap();
    service.choose_creation_wave(&c.id, wave).unwrap();
    service
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let reopened = open_with_clock(&p.data, Arc::clone(&p.clock));
    let view = serde_json::to_value(reopened.feature_creation(&c.id).unwrap().unwrap()).unwrap();
    assert_eq!(
        view["assessment"][1]["architectureCheck"],
        "not checked: project has no accepted rules"
    );
    assert!(!view.to_string().contains(marker));
    assert!(!p.root.join("observatory").exists());
    let db = reopened.connection().unwrap();
    for table in [
        "brownfield_source_cache",
        "brownfield_edges",
        "architecture_rules",
        "architecture_portraits",
    ] {
        let count: i64 = db
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE project_id=?1"),
                [&p.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    no_marker(&p.data, marker);
}

use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};
use ikore_contracts::architecture::{ArchitectureRuleV1, FactCitationV1, GraphScope, RuleChecker};
use ikore_contracts::forge::{
    ApproveRuptureV1 as Request, FitMarkV1, RuptureDecisionV1 as Decision, RuptureEntryV1,
};

pub(super) fn indexed(checker: Option<RuleChecker>) -> Project {
    let p = project();
    for (name, text) in [
        ("api", "pub fn receipt() {}"),
        ("db", "pub fn select() {}"),
        ("domain", "pub fn order() {}"),
    ] {
        let dir = p.root.join("crates").join(name);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n"),
        )
        .unwrap();
        std::fs::write(dir.join("src/lib.rs"), text).unwrap();
    }
    std::fs::write(
        p.root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    std::fs::create_dir_all(p.root.join("observatory")).unwrap();
    std::fs::write(p.root.join("observatory/sky.toml"), "format_version = 1\n").unwrap();
    std::fs::create_dir_all(p.root.join("observatory/components")).unwrap();
    std::fs::write(
        p.root.join("observatory/components/api.md"),
        r#"---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Orders
region: crates/api/src
---
## Purpose

The orders API.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R2A · behavior
> Only one receipt is generated per order.
> coordinates: `crates/api/src/lib.rs` · symbol: `api::receipt` · fp: `pub fn receipt() {}`

## Human notes

Preserve order IDs.
"#,
    )
    .unwrap();
    std::fs::create_dir_all(p.root.join("observatory/.sky/stars")).unwrap();
    std::fs::write(p.root.join("ADR-016.md"), "Preserve the author's text.\n").unwrap();
    git(
        &p.root,
        &[
            "add",
            "Cargo.toml",
            "crates",
            "observatory/sky.toml",
            "observatory/components/api.md",
            "ADR-016.md",
        ],
    );
    git(&p.root, &["commit", "-q", "-m", "Workspace"]);
    let app = Arc::new(SkyApp::new_with(p.service.database_path(), None, false));
    app.attach_persistence(p.service.clone());
    install_sky_app_for_tests(p.service.database_path(), app.clone());
    app.ensure_project(&p.id, &p.root).unwrap();
    let Some(checker) = checker else {
        return p;
    };
    p.service
        .set_brownfield_onboarding_consent(&p.id, true)
        .unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let token = tokio_util::sync::CancellationToken::new();
        p.service.enqueue_brownfield_mapping(&p.id).unwrap();
        while p.service.process_brownfield_mapping(&token).await.unwrap() {}
        while p
            .service
            .process_brownfield_resolution(&token)
            .await
            .unwrap()
        {}
    });
    let mut writer = p
        .service
        .host_writer(&p.id, &p.root, "test-forge-rule")
        .unwrap();
    let path = "decisions/only-domain.md";
    let (con, _) = writer
        .ensure(
            path,
            ikore_sky::observatory::ConstellationType::Decision,
            "Only domain",
        )
        .unwrap();
    writer
        .set_prose(
            &con,
            path,
            false,
            "Context",
            "The application has three modules.",
        )
        .unwrap();
    writer
        .set_prose(
            &con,
            path,
            false,
            "Decision",
            "The api crate never imports the db crate.",
        )
        .unwrap();
    writer
        .set_prose(&con, path, false, "Consequences", "Use the domain service.")
        .unwrap();
    writer
        .upsert_decision(&con, "The api crate never imports the db crate.", None)
        .unwrap();
    writer.publish(&p.id, &p.root).unwrap();
    let graph = p.service.architecture_graph(&p.id).unwrap().unwrap();
    let facts = graph.facts(&p.root);
    let db = p.service.connection().unwrap();
    db.execute(
            "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref, head_oid,
                 facts_json, map_json, backend, model, light, created_at)
             VALUES('p1', ?1, 'e1', 'main', ?2, ?3, '{\"system\":\"S.\",\"parts\":\"P.\",\"modules\":\"M.\",\"startHere\":\"H.\"}', 'claude', 'opus', 0, '2026-12-18T00:00:00Z')",
            params![p.id, facts.head_oid, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
    db.execute(
        "INSERT INTO architecture_proposals(id, portrait_id, project_id, rank, key, level, band,
                 checker, origin, divergence, queue, decision_json, fingerprint, cases,
                 exceptions_json, state)
             VALUES('q1', 'p1', ?1, 1, 'api-never-imports-db', 'parts', 'rule', 'app', 'observed',
                    0, 'queue', ?2, 'f', 8, '[]', 'accepted')",
        params![
            p.id,
            serde_json::json!({
                "key": "api-never-imports-db",
                "title": "The api crate never imports the db crate",
                "statement": "The api crate never imports the db crate.",
                "checker": "app",
                "origin": "observed",
                "citation": {"fact": "no_dependency", "scope": "parts", "from": "api", "to": "db"},
                "cases": 8,
                "exceptions": []
            })
            .to_string()
        ],
    )
    .unwrap();
    let rule = ArchitectureRuleV1 {
        schema_version: 1,
        id: "R-07".into(),
        statement: "The api crate never imports the db crate.".into(),
        checker,
        expression: FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "api".into(),
            to: "db".into(),
        },
        exceptions: vec![],
        constellation: con.0,
    };
    db.execute(
            "INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json, created_at)
             VALUES('R-07', ?1, 'q1', ?3, ?2, 'now')",
            params![p.id, serde_json::to_string(&rule).unwrap(), if checker==RuleChecker::App{"app"}else{"agent"}],
        )
        .unwrap();
    db.execute("INSERT INTO architecture_decision_paths(proposal_id,path) VALUES('q1','observatory/decisions/only-domain.md')",[]).unwrap();
    drop(db);
    p
}

fn imports(target: &str) -> String {
    let mut value: serde_json::Value = parse_json_answer(&plan(false)).unwrap();
    value["tasks"][0]["destinationHint"] = json!("crates/api/src/lib.rs");
    value["tasks"][0]["touchedModules"] = json!([{"scope":"parts","name":"api"}]);
    value["tasks"][0]["newDependencies"] = json!([{"scope":"parts","from":"api","to":target}]);
    value.to_string()
}
pub(super) fn review(p: &Project, conversation: bool, m6: bool) -> CreationView {
    let service = &p.service;
    let seed = "Allow api to import db to send receipts.";
    let c = service
        .start_feature_creation(&p.id, CreationSeed::Text { text: seed.into() })
        .unwrap();
    if c.architecture.as_ref().unwrap().context.light_only {
        service.connection().unwrap().execute("INSERT INTO project_allowed_models(project_id,backend,model,updated_at) VALUES(?1,'claude','haiku','now'),(?1,'claude','opus','now')",[&p.id]).unwrap();
    }
    let amber = p.claim(AMBER);
    let context = service.create_feature_context(&amber).unwrap().unwrap();
    assert!(
        context.contains("R-07") && !context.contains("Only one receipt"),
        "Amber needs the rule reference without detailed Stars"
    );
    let mut value: serde_json::Value = parse_json_answer(&brief(&p.billing)).unwrap();
    if conversation {
        value["requestedBreaks"] = json!([{"ruleId":"R-07","developerInput":seed}]);
    }
    assert!(answered(&p.answer(&amber, &value.to_string())));
    for (agent, data) in [(COMPASS, imports("db")), (PRUMO, prumo_ok())] {
        let node = p.claim(agent);
        let context = service.create_feature_context(&node).unwrap().unwrap();
        assert!(context.contains("R-07"));
        assert!(context.contains("never imports"));
        assert!(context.contains("Only one receipt"));
        assert!(answered(&p.answer(&node, &data)));
    }
    service
        .decide_creation_card(
            &c.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    service.answer_creation_plan(&c.id, 1, None).unwrap();
    let sextant = p.claim(SEXTANT);
    let context = service.create_feature_context(&sextant).unwrap().unwrap();
    assert!(context.contains("Fit") && context.contains("api -> db"));
    let answer = assessment(m6.then_some("R-07"), &p.billing).replace("advisory", "blocking");
    assert!(answered(&p.answer(&sextant, &answer)));
    service.feature_creation(&c.id).unwrap().unwrap()
}
fn fast() -> Request {
    Request {
        assessment_version: 1,
        rule_id: "R-07".into(),
        reason: "Meet the delivery deadline.".into(),
        decision_text: None,
        break_now: true,
        link_larger_migration: false,
        decision: Decision::TemporaryException {
            paths: vec!["crates/api/src/lib.rs".into()],
            until: "2031-01-10".into(),
            condition: None,
        },
        migration: vec![],
    }
}
pub(super) fn to_ready(p: &Project, c: &CreationView) {
    let s = &p.service;
    s.approve_feature_creation(&c.id, 1, 1).unwrap();
    let (wave, _) = s.suggest_creation_wave(&c.id).unwrap();
    s.choose_creation_wave(&c.id, wave).unwrap();
}

#[test]
fn a_deterministic_break_requires_exact_approval_and_an_interrupted_sky_write_fences_consumers() {
    let p = indexed(Some(RuleChecker::App));
    let c = review(&p, false, false);
    let s = &p.service;
    let arch = c.architecture.as_ref().unwrap();
    assert_eq!(arch.fits[0].mark, FitMarkV1::Breaks);
    let a = &arch.ruptures[0];
    assert_eq!(a.entry, RuptureEntryV1::Plan);
    assert!(a.reach.files.contains(&"crates/db/src/lib.rs".to_owned()));
    assert!(
        !a.reach
            .files
            .contains(&"crates/domain/src/lib.rs".to_owned())
    );
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
    assert!(
        s.mark_creation_non_conflict(&c.id, 1, "R-07", "Ignore it.")
            .is_err()
    );
    let mut wrong = fast();
    wrong.decision = Decision::Exception {
        paths: vec!["crates/api/src/lib.rs".into()],
    };
    assert!(s.approve_creation_rupture(&c.id, &wrong).is_err());
    wrong.decision = Decision::TemporaryException {
        paths: vec!["crates/api/src/lib.rs".into()],
        until: "".into(),
        condition: Some("The replacement is deployed.".into()),
    };
    assert!(s.approve_creation_rupture(&c.id, &wrong).is_err());
    s.approve_creation_rupture(&c.id, &fast()).unwrap();
    to_ready(&p, &c);
    let digest = crate::exchange::render::sha256_hex(&format!("{}:1:R-07", c.id));
    let note = p
        .root
        .join(format!("observatory/decisions/forge-{}.md", &digest[..24]));
    approval_listeners(&p);
    let service_db = s.connection().unwrap();
    service_db.execute_batch("CREATE TRIGGER interrupt_sky BEFORE UPDATE OF state ON forge_rupture_publications WHEN NEW.state='published' BEGIN SELECT RAISE(ABORT,'power loss after writing Sky'); END;").unwrap();
    drop(service_db);
    assert!(
        s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
            .is_err()
    );
    let published = std::fs::read(&note).unwrap();
    let db = s.connection().unwrap();
    let pending:i64=db.query_row("SELECT count(*) FROM forge_rupture_publications WHERE creation_id=?1 AND state='pending'",[&c.id],|r|r.get(0)).unwrap();
    assert_eq!(pending, 1);
    assert_eq!(s.dispatch_domain_triggers().unwrap(), 0);
    let f = crate::feature_forge::service::feature(&db, &p.id, &c.feature_id).unwrap();
    assert!(!crate::feature_forge::service::creation_publication_ready(&db, &f).unwrap());
    db.execute_batch("DROP TRIGGER interrupt_sky").unwrap();
    drop(db);
    std::fs::write(&note, "Developer content.").unwrap();
    assert!(
        s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(&note).unwrap(),
        "Developer content."
    );
    std::fs::write(&note, &published).unwrap();
    let reopened = open_with_clock(&p.data, Arc::clone(&p.clock));
    reopened.reconcile_pending_feature_creations(&p.id).unwrap();
    assert_eq!(
        reopened.feature_creation(&c.id).unwrap().unwrap().step,
        CreationStep::Done
    );
    assert_eq!(
        reopened.reconcile_pending_feature_creations(&p.id).unwrap(),
        0
    );
    assert_eq!(reopened.dispatch_domain_triggers().unwrap(), 2);
    assert_eq!(reopened.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(
        reopened
            .pipeline_executions(&p.id, "yaml-approval-listener")
            .unwrap()
            .len(),
        1
    );
    let text = std::fs::read_to_string(note).unwrap();
    assert!(
        text.contains("2031-01-10")
            && text.contains("R-07")
            && text.contains("crates/api/src/lib.rs")
    );
    assert_eq!(
        std::fs::read_to_string(p.root.join("ADR-016.md")).unwrap(),
        "Preserve the author's text.\n"
    );
    assert_eq!(s.architecture_rules(&p.id).unwrap()[0].exceptions.len(), 1);
    assert!(s.forge_architecture_offers(&p.id).unwrap().is_empty());
}

use crate::feature_forge::preflight::{PreflightAction, PreflightResolution};
use ikore_contracts::forge::{ArchitectureBaseV1, PlanTaskKindV1};

fn finding(p: &Project, c: &CreationView) -> String {
    let forge = FeatureForgeService::new(p.service.clone());
    forge
        .snapshot(&p.id)
        .unwrap()
        .preflight
        .into_iter()
        .find(|f| f.feature_id == c.feature_id)
        .unwrap()
        .id
}

pub(super) fn compare(p: &Project, c: &CreationView) {
    let s = &p.service;
    let checkpoint = p.pending().remove(0).id;
    assert!(
        s.request_rupture_analysis(&c.id, 1, "R-07").is_err(),
        "one comparison at a time"
    );
    assert!(
        s.change_feature_creation(&c.id, CreationStep::Plan, "Try again.")
            .is_err()
    );
    let resume = |role: &str| {
        let interrupted = p.claim(role);
        let reopened = open_with_clock(&p.data, Arc::clone(&p.clock));
        reopened.recover_pipeline_executions().unwrap();
        reopened.resume_pipeline_execution(&c.execution_id).unwrap();
        assert_eq!(p.pending().remove(0).id, checkpoint);
        let next = p.claim(role);
        assert_ne!(next.node_run_id, interrupted.node_run_id);
        next
    };
    use crate::persistence_service::pipeline_checkpoints::{CheckpointDecision, CheckpointOutcome};
    assert!(matches!(
        s.resolve_pipeline_checkpoint(
            &checkpoint,
            CheckpointDecision::Approve,
            "approve-during-comparison"
        )
        .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    let alternative = resume(COMPASS);
    let prompt = s.create_feature_context(&alternative).unwrap().unwrap();
    assert!(
        prompt.contains("Rupture analysis")
            && prompt.contains("Original:")
            && prompt.contains("R-07")
    );
    assert!(answered(&p.answer(&alternative, &imports("domain"))));
    let mid = s.feature_creation(&c.id).unwrap().unwrap();
    let a = &mid.architecture.as_ref().unwrap().ruptures[0];
    assert_eq!(a.state, "comparing");
    assert_eq!(a.alternative_version, Some(2));
    let alt = a.alternative_reach.as_ref().unwrap();
    assert!(
        alt.files
            .iter()
            .any(|file| file == "crates/domain/src/lib.rs")
    );
    assert!(!alt.files.iter().any(|file| file == "crates/db/src/lib.rs"));
    assert!(
        a.reach
            .files
            .iter()
            .any(|file| file == "crates/db/src/lib.rs")
    );
    assert_eq!(
        a.alternative.as_ref().unwrap().tasks[0].new_dependencies[0].to,
        "domain"
    );
    assert_eq!(mid.plan, c.plan, "the approved candidate stays intact");
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
    let mut comparison = resume(SEXTANT);
    for _ in 0..2 {
        assert!(
            rejected(&p.answer(&comparison, "{}"))
                .failed_tests
                .iter()
                .any(|f| f.name == "rupture")
        );
        comparison = p.claim(SEXTANT);
    }
    let prompt = s.create_feature_context(&comparison).unwrap().unwrap();
    assert!(
        prompt.contains("alternativeCost")
            && prompt.contains("alternativeReach")
            && prompt.contains("crates/domain/src/lib.rs")
    );
    let reply = json!({"currentCost":"One import.","currentRisk":"Tight coupling.","alternativeCost":"Two calls.",
        "alternativeRisk":"A network timeout.","recommendation":"Keep the service boundary.",
        "rationale":"It limits future migrations.","decisionText":"Allow the approved import only in the receipt adapter."});
    assert!(answered(&p.answer(&comparison, &reply.to_string())));
    let end = s.feature_creation(&c.id).unwrap().unwrap();
    let a = &end.architecture.as_ref().unwrap().ruptures[0];
    assert_eq!(a.state, "review");
    assert_eq!(
        a.comparison.as_ref().unwrap().alternative_risk,
        "A network timeout."
    );
    assert_eq!(end.plan, c.plan);
    assert_eq!(end.assessment, c.assessment);
    assert_eq!(p.pending().remove(0).id, checkpoint);
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
}

#[test]
fn m6_compares_inside_the_creation_and_only_an_agent_rule_accepts_a_reason() {
    let p = indexed(Some(RuleChecker::Agent));
    let s = &p.service;
    let forge = FeatureForgeService::new(s.clone());
    let c = review(&p, false, true);
    let arch = c.architecture.as_ref().unwrap();
    assert_eq!(arch.ruptures[0].entry, RuptureEntryV1::Assessment);
    assert_eq!(arch.fits[0].mark, FitMarkV1::Extends);
    assert!(arch.fit_line.contains("to check"));
    let f = finding(&p, &c);
    let snapshot = forge.snapshot(&p.id).unwrap();
    assert!(
        snapshot
            .preflight
            .iter()
            .find(|row| row.id == f)
            .unwrap()
            .can_explain
    );
    let before = snapshot.features.len();
    assert!(
        s.mark_creation_non_conflict(&c.id, 2, "R-07", "Release only.")
            .is_err()
    );
    assert!(
        s.mark_creation_non_conflict(&c.id, 1, "R-07", "   ")
            .is_err()
    );
    let started = forge
        .resolve_preflight(&p.id, &c.feature_id, &f, PreflightAction::BreakOnPurpose)
        .unwrap();
    assert_eq!(started.resolution, PreflightResolution::Pending);
    assert!(started.proposal_feature_id.is_none());
    assert!(
        !forge
            .snapshot(&p.id)
            .unwrap()
            .preflight
            .iter()
            .find(|row| row.id == f)
            .unwrap()
            .can_explain
    );
    assert!(
        forge
            .resolve_preflight(
                &p.id,
                &c.feature_id,
                &f,
                PreflightAction::NotAConflict {
                    reason: "Cannot bypass comparison.".into()
                }
            )
            .is_err()
    );
    assert_eq!(forge.snapshot(&p.id).unwrap().features.len(), before);
    compare(&p, &c);
    let explanation = "Only test code imports this dependency.";
    let decision = forge
        .resolve_preflight(
            &p.id,
            &c.feature_id,
            &f,
            PreflightAction::NotAConflict {
                reason: explanation.into(),
            },
        )
        .unwrap();
    assert_eq!(decision.reason.as_deref(), Some(explanation));
    assert!(
        s.mark_creation_non_conflict(&c.id, 1, "R-07", explanation)
            .is_err()
    );
    let reason: String = s
        .connection()
        .unwrap()
        .query_row(
            "SELECT reason FROM forge_ruptures WHERE creation_id=?1 AND state='not_conflict'",
            [&c.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reason, explanation);
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert!(
        s.architecture_rules(&p.id).unwrap()[0]
            .exceptions
            .is_empty()
    );
    assert!(s.forge_architecture_offers(&p.id).unwrap().is_empty());
}

#[test]
fn a_conversation_break_and_the_app_finding_share_one_rule_and_cannot_be_dismissed() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, true, true);
    let a = c.architecture.as_ref().unwrap();
    assert_eq!(a.ruptures.len(), 1);
    assert_eq!(a.ruptures[0].entry, RuptureEntryV1::Conversation);
    assert!(a.ruptures[0].evidence.contains("Allow api"));
    let forge = FeatureForgeService::new(s.clone());
    let f = finding(&p, &c);
    assert!(
        !forge
            .snapshot(&p.id)
            .unwrap()
            .preflight
            .iter()
            .find(|row| row.id == f)
            .unwrap()
            .can_explain
    );
    assert!(
        forge
            .resolve_preflight(
                &p.id,
                &c.feature_id,
                &f,
                PreflightAction::NotAConflict {
                    reason: "I disagree.".into()
                }
            )
            .is_err()
    );
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
    forge
        .resolve_preflight(&p.id, &c.feature_id, &f, PreflightAction::Adjust)
        .unwrap();
    assert!(s.approve_creation_rupture(&c.id, &fast()).is_err());
    let node = p.claim(COMPASS);
    assert_eq!(node.execution_id, c.execution_id);
    assert!(answered(&p.answer(&node, &imports("domain"))));
    let c = s.feature_creation(&c.id).unwrap().unwrap();
    assert_eq!(c.plan.unwrap().0, 2);
    let a = c.architecture.unwrap();
    assert_ne!(a.fits[0].mark, FitMarkV1::Breaks);
    assert!(a.ruptures.is_empty(), "an older assessment is history only");
}

pub(super) fn comparison_request() -> Request {
    Request {
        break_now: false,
        decision: Decision::Exception {
            paths: vec!["crates/api/src/lib.rs".into()],
        },
        ..fast()
    }
}

fn migration(c: &CreationView, i: usize) -> ikore_contracts::forge::PlanTaskV1 {
    let mut t = c.plan.as_ref().unwrap().1.tasks[0].clone();
    t.kind = PlanTaskKindV1::Foundation;
    t.id = format!("m{i}");
    t.title = format!("Move receipt adapter {i}");
    t.criteria[0].id = format!("move{i}");
    t.new_dependencies.clear();
    t
}

#[test]
fn an_exception_authors_its_scope_and_puts_a_small_migration_before_the_plan() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    let mut r = comparison_request();
    assert!(s.approve_creation_rupture(&c.id, &r).is_err());
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    r.migration.push(migration(&c, 1));
    let mut invalid = r.clone();
    invalid.migration[0].depends_on.push("m1".into());
    assert!(s.approve_creation_rupture(&c.id, &invalid).is_err());
    let preview = s.preview_creation_migration(&c.id, &r).unwrap().unwrap();
    assert!(!preview.separate_feature);
    s.approve_creation_rupture(&c.id, &r).unwrap();
    to_ready(&p, &c);
    let f = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(f.brief.tasks.len(), 2);
    assert!(f.brief.foundation);
    let db = s.connection().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_approved_fits WHERE feature_id=?1",
            [&f.id],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        2
    );
    let text = std::fs::read_dir(p.root.join("observatory/decisions"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Exception for rule R-07")
            && text.contains("Allow the approved import only in the receipt adapter.")
    );
    assert!(s.forge_architecture_offers(&p.id).unwrap().is_empty());
    let rules = s.architecture_rules(&p.id).unwrap();
    assert_eq!(rules[0].exceptions[0].path, "crates/api/src/lib.rs");
    assert!(rules[0].exceptions[0].expires_at.is_none());
}

#[test]
fn sky_without_rules_delivers_only_observations_and_remembers_load_per_project() {
    let p = indexed(None);
    let s = &p.service;
    let api = p.root.join("crates/api/src/lib.rs");
    std::fs::write(&api, "use domain::order;\npub fn receipt() {order();}\n").unwrap();
    let start = || {
        s.start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "Email the receipt in api.".into(),
            },
        )
        .unwrap()
    };
    let c = start();
    let a = c.architecture.as_ref().unwrap();
    assert_eq!(a.context.base, ArchitectureBaseV1::B);
    assert!(
        a.context
            .parts
            .iter()
            .any(|line| line.contains("api /") && line.contains("-> domain /")),
        "{:?}",
        a.context.parts
    );
    std::fs::write(&api, "use db::select;\npub fn receipt() {select();}\n").unwrap();
    for table in ["brownfield_source_cache", "brownfield_edges"] {
        let count: i64 = s
            .connection()
            .unwrap()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    assert!(a.offer_load);
    assert!(a.context.rules.is_empty());
    assert!(
        a.context
            .stars
            .iter()
            .any(|line| line.contains("Only one receipt")),
        "{:?}",
        a.context
    );
    s.answer_creation_load_offer(&c.id, false).unwrap();
    assert!(s.answer_creation_load_offer(&c.id, true).is_err());
    let amber = p.claim(AMBER);
    let prompt = s.create_feature_context(&amber).unwrap().unwrap();
    assert!(prompt.contains("observed patterns, not rules"));
    assert!(!prompt.contains("Only one receipt"));
    assert!(answered(&p.answer(&amber, &brief(&p.billing))));
    for (role, raw) in [(COMPASS, imports("db")), (PRUMO, prumo_ok())] {
        let n = p.claim(role);
        let context = s.create_feature_context(&n).unwrap().unwrap();
        assert!(
            context.contains("Only one receipt")
                && context.contains("observed patterns, not rules")
        );
        assert!(answered(&p.answer(&n, &raw)));
    }
    s.decide_creation_card(
        &c.id,
        CreationStep::Plan,
        1,
        "t1",
        CardDecision::Accept,
        None,
    )
    .unwrap();
    s.answer_creation_plan(&c.id, 1, None).unwrap();
    let n = p.claim(SEXTANT);
    let raw = assessment(None, &p.billing);
    let fake = raw.replace("Small and valuable.", "No conflicts with architecture.");
    assert!(
        rejected(&p.answer(&n, &fake))
            .failed_tests
            .iter()
            .any(|f| f.name == "architectureBase")
    );
    let n = p.claim(SEXTANT);
    assert!(answered(&p.answer(&n, &raw)));
    let at_review = s.feature_creation(&c.id).unwrap().unwrap();
    let view = at_review.architecture.as_ref().unwrap();
    assert_eq!(view.fits[0].mark, FitMarkV1::Extends);
    assert!(view.ruptures.is_empty());
    assert!(
        view.fit_line
            .contains("compared with observed patterns, not rules")
    );
    assert_eq!(
        at_review
            .assessment
            .unwrap()
            .1
            .architecture_check
            .as_deref(),
        Some("not checked: project has no accepted rules")
    );
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let offers = s.forge_architecture_offers(&p.id).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].prompt, "Save these patterns as rules?");
    let another = start();
    let a = another.architecture.unwrap();
    assert!(!a.offer_load);
    assert!(a.context.parts.iter().any(|line| line.contains("-> db /")));
    assert!(
        !a.context
            .parts
            .iter()
            .any(|line| line.contains("-> domain /"))
    );
    assert_eq!(a.load_requested, Some(false));
    assert!(s.architecture_rules(&p.id).unwrap().is_empty());
}

#[test]
fn a_light_team_sees_the_same_fit_and_one_allowed_upgrade_without_switching() {
    let strong = indexed(Some(RuleChecker::App));
    let reference = review(&strong, false, false);
    assert!(reference.architecture.as_ref().unwrap().warning.is_none());
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    s.connection()
        .unwrap()
        .execute(
            "UPDATE cli_agent_configs SET model='haiku' WHERE project_id=?1",
            [&p.id],
        )
        .unwrap();
    let result = review(&p, false, false);
    let a = result.architecture.as_ref().unwrap();
    assert_eq!(a.fits, reference.architecture.as_ref().unwrap().fits);
    assert!(a.warning.as_ref().unwrap().contains("Light model"));
    assert!(result.notices.iter().any(|s| s.contains("Light model")));
    assert_eq!(a.stronger_model.as_deref(), Some("claude/opus"));
    s.acknowledge_stronger_suggestion(&result.id).unwrap();
    let again = s.feature_creation(&result.id).unwrap().unwrap();
    assert!(again.architecture.unwrap().stronger_model.is_none());
    for choice in [
        again.models.amber,
        again.models.compass,
        again.models.prumo,
        again.models.sextant,
    ] {
        assert_eq!(choice.model, "haiku");
    }
}

fn placement(label: &str, target: &str, first: bool) -> serde_json::Value {
    json!({"label":label,"consequence":format!("Displayed in the {label} panel."),"recommended":first,
        "touchedModules":[{"scope":"parts","name":"api"}],
        "newDependencies":[{"scope":"parts","from":"api","to":target}]})
}

#[test]
fn placement_promotes_one_valid_choice_to_an_assumption_and_asks_for_two_before_compass() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let start = || {
        s.start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "An order receipt.".into(),
            },
        )
        .unwrap()
    };
    let c = start();
    let mut body: serde_json::Value = parse_json_answer(&brief(&p.billing)).unwrap();
    let amber = p.claim(AMBER);
    body["placementOptions"] = json!([
        placement("storage", "db", true),
        placement("home", "domain", false)
    ]);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    let b = s.feature_creation(&c.id).unwrap().unwrap().brief.unwrap().1;
    let location = b
        .assumptions
        .iter()
        .find(|a| a.id == "architecture-placement")
        .unwrap();
    assert!(location.text.contains("home"));
    s.stop_feature_creation(&c.id).unwrap();
    let c = start();
    let amber = p.claim(AMBER);
    body["placementOptions"] = json!([
        placement("home", "domain", false),
        placement("alerts", "mail", true)
    ]);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    let q = p.pending().remove(0);
    let choices = q.question.unwrap().options;
    assert!(choices[0].label.starts_with("alerts (Extends)") && choices[0].recommended);
    assert!(choices[1].label.starts_with("home (Extends)") && !choices[1].recommended);
    s.answer_pipeline_question(&q.id, 0, Some(&choices[1].label), "placement-answer")
        .unwrap();
    let amber = p.claim(AMBER);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    assert!(
        p.pending().is_empty(),
        "an identical question has an answer"
    );
    let b = s.feature_creation(&c.id).unwrap().unwrap().brief.unwrap().1;
    assert!(b.decisions.iter().any(|d| d.contains("home")));
    s.stop_feature_creation(&c.id).unwrap();
    let c = start();
    let amber = p.claim(AMBER);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    let previous = p.pending().remove(0);
    let choice = previous.question.unwrap().options[0].label.clone();
    s.answer_pipeline_question(&previous.id, 0, Some(&choice), "pick-location")
        .unwrap();
    let amber = p.claim(AMBER);
    body["placementOptions"][1] = placement("alerts", "outbox", true);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    let changed = p.pending().remove(0);
    assert!(
        changed.question.unwrap().options[0]
            .label
            .contains("outbox")
    );
    s.answer_pipeline_question(&changed.id, 0, None, "skip-location")
        .unwrap();
    let amber = p.claim(AMBER);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    assert!(p.pending().is_empty());
    let resumed = s.feature_creation(&c.id).unwrap().unwrap().brief.unwrap().1;
    assert!(
        resumed
            .assumptions
            .iter()
            .any(|item| item.id == "architecture-placement")
    );
    assert!(
        !resumed
            .decisions
            .iter()
            .any(|item| item.contains("Developer placement"))
    );
    s.stop_feature_creation(&c.id).unwrap();
    let c = start();
    let amber = p.claim(AMBER);
    body["placementOptions"] = json!([placement("storage", "db", true)]);
    assert!(answered(&p.answer(&amber, &body.to_string())));
    let b = s.feature_creation(&c.id).unwrap().unwrap().brief.unwrap().1;
    assert!(
        !b.assumptions
            .iter()
            .any(|a| a.id == "architecture-placement")
    );
    assert!(b.decisions.iter().any(|d| d.contains("R-07")));
    for (role, raw) in [(COMPASS, imports("domain")), (PRUMO, prumo_ok())] {
        let n = p.claim(role);
        assert!(answered(&p.answer(&n, &raw)));
    }
    s.decide_creation_card(
        &c.id,
        CreationStep::Plan,
        1,
        "t1",
        CardDecision::Accept,
        None,
    )
    .unwrap();
    s.answer_creation_plan(&c.id, 1, None).unwrap();
    let n = p.claim(SEXTANT);
    assert!(answered(&p.answer(&n, &assessment(None, &p.billing))));
    let view = s
        .feature_creation(&c.id)
        .unwrap()
        .unwrap()
        .architecture
        .unwrap();
    assert_eq!(view.ruptures[0].rule_id, "R-07");
    assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
}

#[test]
fn a_larger_migration_is_a_linked_draft_only_after_the_developer_accepts_the_suggestion() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    let db = s.connection().unwrap();
    db.execute("INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES('runtime.context_chars_limit','18000','now')",[]).unwrap();
    let mut r = fast();
    for i in 0..12 {
        let mut t = migration(&c, i);
        t.description = "Move the storage boundary before publishing the receipts. ".repeat(20);
        r.migration.push(t);
    }
    let preview = s.preview_creation_migration(&c.id, &r).unwrap().unwrap();
    assert!(
        preview.separate_feature && preview.migration_batches > preview.original_batches,
        "{preview:?}"
    );
    assert!(preview.title.starts_with("Migration: "));
    assert!(
        s.approve_creation_rupture(&c.id, &r).is_err(),
        "creating a separate feature requires explicit acceptance"
    );
    r.link_larger_migration = true;
    s.approve_creation_rupture(&c.id, &r).unwrap();
    to_ready(&p, &c);
    let count = || {
        db.query_row(
            "SELECT count(*) FROM forge_features WHERE title LIKE 'Migration: %'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(count(), 0);
    assert!(
        s.finish_feature_creation(&c.id, ReadyAction::ImplementNow)
            .is_err()
    );
    assert_eq!(count(), 0);
    let f = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(count(), 1);
    let migration:String=db.query_row("SELECT g.id FROM forge_feature_dependencies d JOIN forge_features g ON g.id=d.prerequisite_id WHERE d.feature_id=?1 AND g.title=?2 AND g.approved_revision IS NULL",
        params![f.id,preview.title],|r|r.get(0)).unwrap();
    let m = crate::feature_forge::service::feature(&db, &p.id, &migration).unwrap();
    assert_eq!(f.wave, Some(Wave::Horizon));
    assert_eq!(m.brief.tasks.len(), 12);
    assert!(m.brief.foundation);
    assert_eq!(f.brief.tasks.len(), 1);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(count(), 1);
}

fn planned(p: &Project, wave: Option<&str>, rule: &str) -> String {
    let forge = FeatureForgeService::new(p.service.clone());
    let f = forge
        .create(CreateFeatureRequest {
            project_id: p.id.clone(),
            request_id: uuid::Uuid::new_v4().to_string(),
            title: format!("Related {}", uuid::Uuid::new_v4()),
            idea: "Reuse the same boundary.".into(),
        })
        .unwrap();
    let db = p.service.connection().unwrap();
    db.execute(
        "UPDATE forge_features SET wave=?2, state='planned' WHERE id=?1",
        params![f.id, wave],
    )
    .unwrap();
    db.execute("INSERT INTO forge_approved_fits(project_id,feature_id,revision,task_id,fit_json,decision_json) VALUES(?1,?2,?3,'task',?4,'[]')",
        params![p.id,f.id,f.revision,json!({"touchedRules":[rule]}).to_string()]).unwrap();
    f.id
}

#[test]
fn changing_a_rule_updates_the_right_portrait_section_and_only_the_affected_near_plans() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let expected: BTreeSet<_> = [None, Some("current"), Some("next")]
        .into_iter()
        .map(|w| planned(&p, w, "R-07"))
        .collect();
    planned(&p, Some("horizon"), "R-07");
    planned(&p, Some("next"), "unrelated");
    let c = review(&p, false, false);
    let a = &c.architecture.as_ref().unwrap().ruptures[0];
    assert_eq!(
        a.reach.features.iter().cloned().collect::<BTreeSet<_>>(),
        expected
    );
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    let mut r = comparison_request();
    let mut new = s.architecture_rules(&p.id).unwrap().remove(0);
    let old = new.constellation.clone();
    new.statement = "The domain crate must not import the database.".into();
    new.expression = FactCitationV1::NoDependency {
        scope: GraphScope::Parts,
        from: "domain".into(),
        to: "db".into(),
    };
    r.decision = Decision::ChangeRule {
        replacement: new.clone(),
    };
    let mut unsafe_migration = migration(&c, 0);
    unsafe_migration.touched_modules[0].name = "domain".into();
    unsafe_migration.destination_hint = Some("crates/domain/src/lib.rs".into());
    unsafe_migration.new_dependencies =
        c.plan.as_ref().unwrap().1.tasks[0].new_dependencies.clone();
    unsafe_migration.new_dependencies[0].from = "domain".into();
    r.migration.push(unsafe_migration);
    let e = s.approve_creation_rupture(&c.id, &r).unwrap_err();
    assert!(e.to_string().contains("combined plan"), "{e}");
    r.migration.clear();
    s.approve_creation_rupture(&c.id, &r).unwrap();
    assert!(s.forge_architecture_offers(&p.id).unwrap().is_empty());
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let rules = s.architecture_rules(&p.id).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].statement, new.statement);
    assert_ne!(rules[0].constellation, old);
    let old_note =
        std::fs::read_to_string(p.root.join("observatory/decisions/only-domain.md")).unwrap();
    assert!(old_note.contains(&rules[0].constellation));
    assert!(!old_note.contains("never imports"));
    let map: String = s
        .connection()
        .unwrap()
        .query_row(
            "SELECT map_json FROM architecture_portraits WHERE id='p1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let parts: serde_json::Value = serde_json::from_str(&map).unwrap();
    assert_eq!(parts["system"], "S.");
    assert_eq!(parts["modules"], "M.");
    assert!(parts["parts"].as_str().unwrap().contains(&new.statement));
    let cards = s.forge_architecture_offers(&p.id).unwrap();
    assert!(cards.iter().all(|c| c.kind == "review_plan"));
    assert_eq!(
        cards
            .into_iter()
            .map(|c| c.feature_id)
            .collect::<BTreeSet<_>>(),
        expected
    );
}

fn deliver_imports(p: &Project) {
    let app = crate::sky_host::app::sky_app(p.service.database_path());
    let files = ["crates/api/src/lib.rs", "crates/api/src/extra.rs"];
    for file in files {
        std::fs::write(
            p.root.join(file),
            "use db::select;\npub fn receipt() { select(); }\n",
        )
        .unwrap();
        git(&p.root, &["add", file]);
    }
    git(&p.root, &["commit", "-q", "-m", "Deliver the imports"]);
    for file in files {
        app.reindex_after_human_edit(&p.id, &p.root, file).unwrap();
        p.service
            .record_workspace_change(
                &p.root,
                &crate::workspace_service::WorkspaceChangedEvent {
                    kind: "modify".into(),
                    relative_path: file.into(),
                    timestamp: p.clock.now().to_rfc3339(),
                },
            )
            .unwrap();
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let token = tokio_util::sync::CancellationToken::new();
        p.service.enqueue_brownfield_mapping(&p.id).unwrap();
        while p.service.process_brownfield_mapping(&token).await.unwrap() {}
        while p
            .service
            .process_brownfield_resolution(&token)
            .await
            .unwrap()
        {}
    });
}

#[test]
fn published_tasks_reach_the_real_close_and_a_dated_break_cannot_hide_other_files_or_expiry() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    planned(&p, Some("next"), "R-07");
    let c = review(&p, false, false);
    let expiry = (p.clock.now() + Duration::weeks(2))
        .date_naive()
        .to_string();
    assert_eq!(c.architecture.as_ref().unwrap().suggested_expiry, expiry);
    let mut req = fast();
    let authorized = "crates/api/src/lib.rs".to_owned();
    let outside = "crates/api/src/extra.rs".to_owned();
    req.decision = Decision::TemporaryException {
        paths: vec![authorized.clone()],
        until: expiry,
        condition: None,
    };
    s.approve_creation_rupture(&c.id, &req).unwrap();
    to_ready(&p, &c);
    let f = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let key = f.brief.task_bindings.keys().next().unwrap().clone();
    let pulse = s
        .create_pulsation_from_tasks(crate::feature_forge::CreatePulsationFromTasksRequest {
            project_id: p.id.clone(),
            request_id: "close-architecture".into(),
            title: f.title,
            tasks: vec![crate::feature_forge::TaskSelection {
                task_id: key,
                expected_revision: 1,
                manual_path_hint: None,
            }],
        })
        .unwrap();
    let raw: String = s
        .connection()
        .unwrap()
        .query_row(
            "SELECT fit_json FROM architecture_task_fits WHERE pulsation_id=?1",
            [&pulse.id],
            |r| r.get(0),
        )
        .unwrap();
    let fit: ikore_contracts::architecture::FitDeclarationV1 = serde_json::from_str(&raw).unwrap();
    assert_eq!(fit.touched_rules, ["R-07"]);
    assert_eq!(fit.dependencies[0].to, "db");
    assert_eq!(fit.break_exceptions[0].path, authorized);
    assert!(s.forge_architecture_offers(&p.id).unwrap().is_empty());
    deliver_imports(&p);
    let close = |paths: &[String]| {
        s.architecture_close_findings(&p.id, &pulse.id, paths)
            .unwrap()
    };
    // The foreground Intake job wins over maintenance. Model a completed
    // provider turn, then exercise both real workers on the two files.
    assert!(s.architecture_graph(&p.id).unwrap().unwrap().partial);
    assert_eq!(s.connection().unwrap().execute("UPDATE jobs SET status='done' WHERE pulsation_id=?1 AND job_class='main' AND status='pending'",[&pulse.id]).unwrap(),1);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let token = tokio_util::sync::CancellationToken::new();
        assert!(s.process_brownfield_mapping(&token).await.unwrap());
        while s.process_brownfield_mapping(&token).await.unwrap() {}
        while s.process_brownfield_resolution(&token).await.unwrap() {}
    });
    let graph = s.architecture_graph(&p.id).unwrap().unwrap();
    assert!(!graph.partial && graph.edges.len() >= 2, "{graph:?}");
    let inside = close(std::slice::from_ref(&authorized));
    assert!(
        inside.findings.is_empty() && inside.gaps.is_empty(),
        "{inside:?}"
    );
    let more = close(&[authorized.clone(), outside.clone()]);
    assert!(
        more.findings
            .iter()
            .any(|line| line.contains(&outside) && line.contains("beyond")),
        "{more:?}"
    );
    p.clock.advance(Duration::days(16));
    s.check_architecture(&p.id).unwrap();
    let late = close(std::slice::from_ref(&authorized));
    assert!(
        late.findings.iter().any(|line| line.contains(&authorized)),
        "{late:?}"
    );
    s.connection()
        .unwrap()
        .execute(
            "UPDATE forge_features SET state='done' WHERE id=?1",
            [&f.id],
        )
        .unwrap();
    let offers = s.forge_architecture_offers(&p.id).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].kind, "full_analysis");
    let mut rule = s.architecture_rules(&p.id).unwrap().remove(0);
    rule.exceptions.clear();
    s.connection()
        .unwrap()
        .execute(
            "UPDATE architecture_rules SET rule_json=?1 WHERE id='R-07'",
            [json(&rule).unwrap()],
        )
        .unwrap();
    let removed = close(std::slice::from_ref(&authorized));
    assert!(
        removed
            .findings
            .iter()
            .any(|line| line.contains(&authorized)),
        "{removed:?}"
    );
}

#[test]
fn an_expired_approval_cannot_cross_either_ready_boundary() {
    for after_approval in [false, true] {
        let p = indexed(Some(RuleChecker::App));
        let c = review(&p, false, false);
        let mut r = fast();
        if let Decision::TemporaryException { until, .. } = &mut r.decision {
            *until = (p.clock.now() + Duration::days(1)).to_rfc3339();
        }
        let s = &p.service;
        s.approve_creation_rupture(&c.id, &r).unwrap();
        if after_approval {
            to_ready(&p, &c);
        }
        p.clock.advance(Duration::days(2));
        let error = if after_approval {
            s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
                .unwrap_err()
        } else {
            s.approve_feature_creation(&c.id, 1, 1).unwrap_err()
        };
        assert!(error.to_string().contains("expired"), "{error}");
        assert!(
            s.architecture_rules(&p.id).unwrap()[0]
                .exceptions
                .is_empty()
        );
        assert_eq!(
            s.connection()
                .unwrap()
                .query_row("SELECT count(*) FROM forge_rupture_publications", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn an_existing_exception_expiring_during_review_requires_a_fresh_plan() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let mut rule = s.architecture_rules(&p.id).unwrap().remove(0);
    rule.exceptions
        .push(ikore_contracts::architecture::RuleExceptionV1 {
            path: "crates/api/src/lib.rs".into(),
            debt: false,
            expires_at: Some((p.clock.now() + Duration::days(1)).to_rfc3339()),
            condition: None,
        });
    s.connection()
        .unwrap()
        .execute(
            "UPDATE architecture_rules SET rule_json=?1 WHERE id='R-07'",
            [json(&rule).unwrap()],
        )
        .unwrap();
    let c = review(&p, false, false);
    assert!(c.architecture.unwrap().ruptures.is_empty());
    p.clock.advance(Duration::days(2));
    let e = s.approve_feature_creation(&c.id, 1, 1).unwrap_err();
    assert!(e.to_string().contains("fit changed"), "{e}");
}

#[test]
fn a_review_condition_requires_the_full_path_and_reaches_sky_and_the_rule() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = review(&p, false, false);
    let mut r = comparison_request();
    let condition = "The last legacy import is removed.";
    r.decision = Decision::TemporaryException {
        paths: vec!["crates/api/src/lib.rs".into()],
        until: String::new(),
        condition: Some(condition.into()),
    };
    r.break_now = true;
    assert!(
        s.approve_creation_rupture(&c.id, &r).is_err(),
        "Break now must reject a review condition without a date"
    );
    r.break_now = false;
    assert!(s.approve_creation_rupture(&c.id, &r).is_err());
    s.request_rupture_analysis(&c.id, 1, "R-07").unwrap();
    compare(&p, &c);
    s.approve_creation_rupture(&c.id, &r).unwrap();
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let rule = s.architecture_rules(&p.id).unwrap().remove(0);
    assert_eq!(rule.exceptions[0].condition.as_deref(), Some(condition));
    assert!(rule.exceptions[0].expires_at.is_none());
    let notes = p.root.join("observatory/decisions");
    assert!(std::fs::read_dir(notes).unwrap().flatten().any(|e| {
        std::fs::read_to_string(e.path())
            .unwrap()
            .contains(condition)
    }));
}

#[test]
fn two_rules_share_one_map_and_recover_after_the_second_write() {
    use crate::persistence_service::project_portrait::HUB_PATH;
    use ikore_sky::observatory::ConstellationType;
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let db = s.connection().unwrap();
    let mut second = s.architecture_rules(&p.id).unwrap().remove(0);
    let mut writer = s.host_writer(&p.id, &p.root, "two-rules").unwrap();
    let old = "decisions/boundary.md";
    let (con, _) = writer
        .ensure(old, ConstellationType::Decision, "The API boundary")
        .unwrap();
    second.id = "R-08".into();
    second.statement = "Keep database calls outside the receipt adapter.".into();
    second.constellation = con.0.clone();
    writer
        .set_prose(&con, old, false, "Decision", &second.statement)
        .unwrap();
    writer
        .upsert_decision(&con, &second.statement, None)
        .unwrap();
    let (hub, _) = writer
        .ensure(HUB_PATH, ConstellationType::Hub, "Project overview")
        .unwrap();
    writer
        .set_prose(&hub, HUB_PATH, false, "Map", "Keep this overview.")
        .unwrap();
    writer.publish(&p.id, &p.root).unwrap();
    db.execute("INSERT INTO architecture_proposals(id,portrait_id,project_id,rank,key,level,band,checker,origin,divergence,queue,decision_json,fingerprint,cases,exceptions_json,state)
        SELECT 'q2',portrait_id,project_id,2,'api-boundary',level,band,checker,origin,divergence,queue,decision_json,'f2',cases,exceptions_json,state FROM architecture_proposals WHERE id='q1'",[]).unwrap();
    db.execute("INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json, created_at) VALUES('R-08',?1,'q2','app',?2,'now')",params![p.id,json(&second).unwrap()]).unwrap();
    db.execute("INSERT INTO architecture_decision_paths(proposal_id,path) VALUES('q2','observatory/decisions/boundary.md')",[]).unwrap();
    let c = review(&p, false, false);
    assert_eq!(c.architecture.as_ref().unwrap().ruptures.len(), 2);
    for mut rule in s.architecture_rules(&p.id).unwrap() {
        s.request_rupture_analysis(&c.id, 1, &rule.id).unwrap();
        let alternative = p.claim(COMPASS);
        assert!(answered(&p.answer(&alternative, &imports("domain"))));
        let compare = p.claim(SEXTANT);
        let reply = json!({"currentCost":"One import.","currentRisk":"Tight coupling.","alternativeCost":"Two calls.",
            "alternativeRisk":"A timeout.","recommendation":"Use the boundary.","rationale":"Lower exposure.","decisionText":"Allow the reviewed import."});
        assert!(answered(&p.answer(&compare, &reply.to_string())));
        rule.statement = format!(
            "Keep direct database access out of the domain module under {}.",
            rule.id
        );
        rule.expression = FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "domain".into(),
            to: "db".into(),
        };
        let mut r = comparison_request();
        r.rule_id = rule.id.clone();
        r.decision = Decision::ChangeRule { replacement: rule };
        s.approve_creation_rupture(&c.id, &r).unwrap();
    }
    to_ready(&p, &c);
    db.execute_batch("CREATE TRIGGER stop_second BEFORE UPDATE OF state ON forge_rupture_publications WHEN NEW.rule_id='R-08' AND NEW.state='published' BEGIN SELECT RAISE(ABORT,'interrupt second write'); END;").unwrap();
    let err = s
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap_err();
    assert!(err.to_string().contains("interrupt second write"), "{err}");
    let path = p.root.join("observatory").join(HUB_PATH);
    let map = std::fs::read_to_string(&path).unwrap();
    for marker in ["Keep this overview.", "Rule R-07:", "Rule R-08:"] {
        assert_eq!(map.matches(marker).count(), 1, "{map}");
    }
    db.execute_batch("DROP TRIGGER stop_second").unwrap();
    std::fs::write(&path, map.replace("Keep this overview.", "Human revision.")).unwrap();
    assert!(
        s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
            .is_err()
    );
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("Human revision.")
    );
    std::fs::write(&path, &map).unwrap();
    let reopened = open_with_clock(&p.data, Arc::clone(&p.clock));
    reopened.reconcile_pending_feature_creations(&p.id).unwrap();
    assert_eq!(
        reopened.feature_creation(&c.id).unwrap().unwrap().step,
        CreationStep::Done
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), map);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_rupture_publications WHERE state='published'",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        2
    );
}

#[test]
fn competing_creations_reserve_a_pending_rule_before_committing_either_revision() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let a = review(&p, false, false);
    s.approve_creation_rupture(&a.id, &fast()).unwrap();
    to_ready(&p, &a);
    let b = review(&p, false, false);
    assert!(
        b.architecture.as_ref().unwrap().ruptures[0]
            .reach
            .features
            .contains(&a.feature_id)
    );
    s.approve_creation_rupture(&b.id, &fast()).unwrap();
    to_ready(&p, &b);
    let db = s.connection().unwrap();
    db.execute_batch("CREATE TRIGGER stop_both BEFORE UPDATE OF state ON forge_rupture_publications WHEN NEW.state='published' BEGIN SELECT RAISE(ABORT,'interrupted'); END;").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        [&a.id, &b.id]
            .map(|id| {
                scope.spawn(|| {
                    barrier.wait();
                    s.finish_feature_creation(id, ReadyAction::LeaveInWave)
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    assert!(results.into_iter().all(|r| r.is_err()));
    let winner: String = db
        .query_row(
            "SELECT creation_id FROM forge_rupture_publications",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM forge_creation_approvals", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        1
    );
    db.execute_batch("DROP TRIGGER stop_both").unwrap();
    assert_eq!(s.reconcile_pending_feature_creations(&p.id).unwrap(), 1);
    let other = if winner == a.id { &b.id } else { &a.id };
    assert!(
        s.finish_feature_creation(other, ReadyAction::LeaveInWave)
            .is_err()
    );
    assert!(s.review_creation_architecture(other, 2).is_err());
    s.review_creation_architecture(other, 1).unwrap();
    let v = s.feature_creation(other).unwrap().unwrap();
    assert_eq!(v.step, CreationStep::Plan);
    assert_eq!(v.architecture.unwrap().context.rules[0].exceptions.len(), 1);
    assert_eq!(db.query_row("SELECT json_array_length(context_json,'$.rules[0].exceptions') FROM forge_prior_architecture WHERE creation_id=?1",[other],|r|r.get::<_,u32>(0)).unwrap(),0);
    assert!(
        s.finish_feature_creation(other, ReadyAction::LeaveInWave)
            .is_err()
    );
}

#[test]
fn exceptions_cover_the_source_of_a_cycle_and_never_an_edge_between_two_cycles() {
    let p = indexed(Some(RuleChecker::App));
    let mut g = p.service.architecture_graph(&p.id).unwrap().unwrap();
    let mut rule = p.service.architecture_rules(&p.id).unwrap().remove(0);
    rule.expression = FactCitationV1::NoCycle {
        scope: GraphScope::Parts,
    };
    rule.exceptions
        .push(ikore_contracts::architecture::RuleExceptionV1 {
            path: "db".into(),
            debt: false,
            expires_at: None,
            condition: None,
        });
    let api = "crates/api/src/lib.rs".to_owned();
    let db = "crates/db/src/lib.rs".to_owned();
    g.edges.insert((db.clone(), api.clone()));
    let task = parse_json_answer::<FeaturePlanV1>(&imports("db"))
        .unwrap()
        .tasks
        .remove(0);
    let check = |g: &crate::persistence_service::architecture_graph::ProjectGraph,
                 t: &ikore_contracts::forge::PlanTaskV1| {
        fit::fit_tasks(
            g,
            std::slice::from_ref(&rule),
            std::slice::from_ref(t),
            p.clock.now(),
        )[0]
        .mark
    };
    assert_eq!(check(&g, &task), FitMarkV1::Breaks);
    g.edges.insert((api, db));
    let domain = "crates/domain/src/lib.rs".to_owned();
    let root = "src/lib.rs".to_owned();
    g.edges.insert((domain.clone(), root.clone()));
    g.edges.insert((root, domain));
    let bridge = parse_json_answer::<FeaturePlanV1>(&imports("domain"))
        .unwrap()
        .tasks
        .remove(0);
    assert_eq!(check(&g, &bridge), FitMarkV1::Extends);
}

#[test]
fn agent_checked_expiry_creates_one_home_card_without_a_measured_violation() {
    let p = indexed(Some(RuleChecker::Agent));
    let s = &p.service;
    let c = review(&p, false, true);
    let mut r = fast();
    if let Decision::TemporaryException { until, .. } = &mut r.decision {
        *until = (p.clock.now() + Duration::days(1)).to_rfc3339();
    }
    s.approve_creation_rupture(&c.id, &r).unwrap();
    to_ready(&p, &c);
    s.finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    let cards = || {
        s.architecture_cards(&p.id)
            .unwrap()
            .into_iter()
            .filter(|card| {
                card.kind
                    == crate::persistence_service::architecture_rules::CardKind::ExceptionExpired
            })
            .count()
    };
    assert_eq!(cards(), 0);
    p.clock.advance(Duration::days(2));
    s.check_architecture(&p.id).unwrap();
    s.check_architecture(&p.id).unwrap();
    assert_eq!(cards(), 1);
}

#[test]
fn bb2_real_projection_counts_three_languages_and_rejects_the_reversed_break() {
    use crate::persistence_service::brownfield_resolution::observed_graph;
    use ikore_contracts::architecture::{DeclaredDependencyV1, FitUnitV1};
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../quality/f28-3f-forge-corpus-v1.json"
    ))
    .unwrap();
    let mut counts = [0usize; 3];
    for repo in corpus["projects"].as_array().unwrap() {
        let tmp = tempfile::tempdir().unwrap();
        let scope = if repo["lang"] == "Rust" {
            GraphScope::Parts
        } else {
            GraphScope::Regions
        };
        for file in repo["index"].as_array().unwrap() {
            let name = file[0].as_str().unwrap();
            let path = tmp.path().join(name);
            let source: String = if name == "Cargo.toml" {
                "[workspace]\nmembers=[\"crates/*\"]\n".into()
            } else if name.ends_with("/Cargo.toml") {
                format!(
                    "[package]\nname=\"{}\"\nversion=\"1.0.0\"\n",
                    name.split('/').nth(1).unwrap()
                )
            } else if name.ends_with(".rs") {
                "pub fn demo() {}\n".into()
            } else if name.ends_with(".py") {
                "def demo(): pass\n".into()
            } else if name.ends_with(".ts") {
                "export function demo() {}\n".into()
            } else if name == "package.json" {
                r#"{"name":"ky"}"#.into()
            } else {
                continue;
            };
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, source).unwrap();
        }
        let g = observed_graph(
            tmp.path(),
            "offline",
            crate::orchestration::CollectionBudget::default(),
        )
        .unwrap();
        let seeds = repo["seeds"].as_array().unwrap();
        let edge = &seeds[2];
        let rule = ArchitectureRuleV1 {
            schema_version: 1,
            id: edge["rule"].as_str().unwrap().into(),
            statement: "Keep this boundary.".into(),
            constellation: "fixture".into(),
            checker: RuleChecker::App,
            exceptions: vec![],
            expression: FactCitationV1::NoDependency {
                scope,
                from: edge["from"].as_str().unwrap().into(),
                to: edge["to"].as_str().unwrap().into(),
            },
        };
        for seed in seeds {
            let mut t = parse_json_answer::<FeaturePlanV1>(&plan(false))
                .unwrap()
                .tasks
                .remove(0);
            let from = seed["from"].as_str().unwrap().to_owned();
            t.touched_modules = vec![FitUnitV1 {
                scope,
                name: from.clone(),
            }];
            t.destination_hint = Some(seed["path"].as_str().unwrap().into());
            t.new_dependencies = seed["to"]
                .as_str()
                .map(|target| DeclaredDependencyV1 {
                    scope,
                    from,
                    to: target.into(),
                })
                .into_iter()
                .collect();
            for base in ["A", "B", "C"] {
                for _ in ["strong", "light"] {
                    let rules = if base == "A" {
                        std::slice::from_ref(&rule)
                    } else {
                        &[]
                    };
                    let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
                    let marks = fit::fit_tasks(&g, rules, std::slice::from_ref(&t), now);
                    let expected = match (seed["case"].as_str().unwrap(), base) {
                        ("fits", _) => {
                            counts[0] += 1;
                            FitMarkV1::Fits
                        }
                        ("breaks", "A") => {
                            counts[2] += 1;
                            FitMarkV1::Breaks
                        }
                        _ => {
                            counts[1] += 1;
                            FitMarkV1::Extends
                        }
                    };
                    assert_eq!(marks[0].mark, expected, "{seed} {base} {g:?}");
                    if expected == FitMarkV1::Breaks {
                        assert_eq!(
                            marks[0].broken_rules.as_slice(),
                            std::slice::from_ref(&rule.id)
                        );
                        let mut flipped = t.clone();
                        let d = &mut flipped.new_dependencies[0];
                        std::mem::swap(&mut d.from, &mut d.to);
                        flipped.touched_modules[0].name = d.from.clone();
                        assert_ne!(fit::fit_tasks(&g, rules, &[flipped], now)[0].mark, expected);
                    }
                }
            }
        }
    }
    assert_eq!(counts, [18, 30, 6]);
}

#[test]
fn a_light_planner_receives_related_and_global_rules_before_unrelated_decisions() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let db = s.connection().unwrap();
    db.execute(
        "UPDATE cli_agent_configs SET model='haiku' WHERE project_id=?1",
        [&p.id],
    )
    .unwrap();
    let base: ArchitectureRuleV1 = serde_json::from_str(
        &db.query_row(
            "SELECT rule_json FROM architecture_rules WHERE id='R-07'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
    )
    .unwrap();
    for i in 0..120 {
        let mut r = base.clone();
        r.id = format!("A-{i:03}");
        r.statement = format!("Unrelated {}.", "測試 ".repeat(60));
        r.expression = FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "widgets".into(),
            to: "legacy".into(),
        };
        if i == 119 {
            r.statement = "No cycles across parts.".into();
            r.expression = FactCitationV1::NoCycle {
                scope: GraphScope::Parts,
            };
        }
        db.execute("INSERT INTO architecture_proposals(id,portrait_id,project_id,rank,key,level,band,checker,origin,divergence,queue,decision_json,fingerprint,cases,exceptions_json,state)
            SELECT ?1,portrait_id,project_id,?2,?1,level,band,checker,origin,divergence,queue,decision_json,?1,cases,exceptions_json,state FROM architecture_proposals WHERE id='q1'",
            params![r.id,i+2]).unwrap();
        db.execute("INSERT INTO architecture_rules(id,project_id,proposal_id,checker,rule_json,created_at) VALUES (?1,?2,?1,'app',?3,'before')",
            params![r.id,p.id,json(&r).unwrap()]).unwrap();
    }
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "A receipt in api.".into(),
            },
        )
        .unwrap();
    let row = creation_row(&db, "id", &c.id).unwrap().unwrap();
    for role in [AMBER, COMPASS, PRUMO, SEXTANT] {
        let text = architecture::role_context(&db, &row, role, &mut Vec::new()).unwrap();
        assert!(
            text.contains("[R-07] The api crate never imports"),
            "the rule for api must survive"
        );
        assert!(
            text.contains("[A-119] No cycles"),
            "global rules apply to every scope"
        );
        assert_eq!(text.contains("[A-000]"), role == SEXTANT);
        if role != SEXTANT {
            assert!(text.len() <= PRINCIPLES_FILE_BYTES);
        }
    }
}

#[test]
fn a_region_edge_inside_one_package_is_checked_without_retaining_raw_close_evidence() {
    use ikore_contracts::architecture::{FitDeclarationV1, FitUnitV1};
    let p = project();
    let s = &p.service;
    let marker = "ephemeralarea183";
    std::fs::create_dir_all(p.root.join("src/panel")).unwrap();
    std::fs::create_dir_all(p.root.join("src").join(marker)).unwrap();
    std::fs::write(p.root.join("package.json"), r#"{"name":"shop"}"#).unwrap();
    std::fs::write(
        p.root.join("src").join(marker).join("db.ts"),
        "export function load(){return 1;}\n",
    )
    .unwrap();
    let file = "src/panel/list.ts";
    let close = || {
        s.architecture_close_findings(&p.id, "raw-close", &[file.to_owned()])
            .unwrap()
            .findings
    };
    let fit = FitDeclarationV1 {
        modules: vec![FitUnitV1 {
            scope: GraphScope::Regions,
            name: "src/panel".into(),
        }],
        dependencies: vec![],
        touched_rules: vec![],
        break_exceptions: vec![],
    };
    s.record_task_fit(&p.id, "raw-close", &fit).unwrap();
    s.connection().unwrap().execute("INSERT INTO forge_dispatched_fits(project_id,pulsation_id,base) VALUES(?1,'raw-close','C')",[&p.id]).unwrap();
    std::fs::write(p.root.join(file), "export const list=1;\n").unwrap();
    assert!(close().is_empty());
    std::fs::write(
        p.root.join(file),
        format!("import {{load}} from '../{marker}/db';\nexport const list=load();\n"),
    )
    .unwrap();
    let finding = close();
    assert_eq!(
        finding.len(),
        1,
        "cross-region dependency inside the same part"
    );
    assert!(finding[0].contains("exceeded") && !finding[0].contains(marker));
    assert!(!p.root.join("observatory").exists());
    no_marker(&p.data, marker);
}

#[path = "create_feature_placement_budget_tests.rs"]
mod placement_budget_tests;
