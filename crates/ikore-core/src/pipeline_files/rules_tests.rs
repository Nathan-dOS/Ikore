#![allow(
    clippy::unwrap_used,
    reason = "Rule engine tests drive a temporary Rust workspace, its Sky index and Git by hand."
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::TimeZone;
use ikore_contracts::architecture::{
    BreakExceptionV1, DeclaredDependencyV1, FactCitationV1, FitUnitV1,
};

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    service: PersistenceService,
    id: String,
    app: Arc<SkyApp>,
}

/// `api` (six route files) and `db` both import `domain`; `api` never imports `db`.
fn project() -> Project {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    write(
        &root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    write(
        &root,
        "crates/api/Cargo.toml",
        "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
    );
    let mut modules = String::new();
    for index in 0..6 {
        modules.push_str(&format!("pub mod r{index};\n"));
        write(
            &root,
            &format!("crates/api/src/routes/r{index}.rs"),
            &format!(
                "use domain::Order;\n\npub fn route_number_{index}(order: &Order) -> u32 {{\n    order.items\n}}\n"
            ),
        );
    }
    write(&root, "crates/api/src/routes/mod.rs", &modules);
    write(&root, "crates/api/src/lib.rs", "pub mod routes;\n");
    write(
        &root,
        "crates/domain/Cargo.toml",
        "[package]\nname = \"domain\"\nversion = \"0.1.0\"\n",
    );
    write(
        &root,
        "crates/domain/src/lib.rs",
        "pub struct Order {\n    pub items: u32,\n}\n",
    );
    write(
        &root,
        "crates/db/Cargo.toml",
        "[package]\nname = \"db\"\nversion = \"0.1.0\"\n",
    );
    write(
        &root,
        "crates/db/src/lib.rs",
        "use domain::Order;\n\npub fn save_order(order: &Order) -> bool {\n    order.items > 0\n}\n",
    );
    write(&root, "observatory/sky.toml", "format_version = 1\n");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Developer"]);
    git(&root, &["config", "user.email", "developer@example.com"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "initial"]);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let service = PersistenceService::initialize(&data).unwrap();
    let id = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: Some("Rules".to_owned()),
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
    service
        .set_brownfield_onboarding_consent(&id, true)
        .unwrap();
    let app = Arc::new(SkyApp::new_with(service.database_path(), None, false));
    app.attach_persistence(service.clone());
    install_sky_app_for_tests(service.database_path(), app.clone());
    app.ensure_project(&id, &root).unwrap();
    let project = Project {
        _dir: dir,
        root,
        service,
        id,
        app,
    };
    project.map_imports();
    project
}

impl Project {
    fn map_imports(&self) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let cancellation = tokio_util::sync::CancellationToken::new();
            self.service.enqueue_brownfield_mapping(&self.id).unwrap();
            while self
                .service
                .process_brownfield_mapping(&cancellation)
                .await
                .unwrap()
            {}
            while self
                .service
                .process_brownfield_resolution(&cancellation)
                .await
                .unwrap()
            {}
        });
    }

    /// A commit by hand, then Sky and the import graph read the code again.
    fn commit_by_hand(&self, path: &str, text: &str) {
        write(&self.root, path, text);
        git(&self.root, &["add", "."]);
        git(&self.root, &["commit", "-q", "-m", "by hand"]);
        self.app
            .reindex_after_human_edit(&self.id, &self.root, path)
            .unwrap();
        // The workspace watcher tells the brownfield map which file changed.
        self.service
            .record_workspace_change(
                &self.root,
                &crate::workspace_service::WorkspaceChangedEvent {
                    kind: "modify".into(),
                    relative_path: path.into(),
                    timestamp: PersistenceService::now_iso(),
                },
            )
            .unwrap();
        self.map_imports();
    }

    /// A portrait already written, and an accepted rule "api never imports db".
    fn accept_rule(&self, exceptions: Vec<RuleExceptionV1>) -> String {
        let graph = self.service.architecture_graph(&self.id).unwrap().unwrap();
        let facts = graph.facts(&self.root);
        let db = self.service.connection().unwrap();
        db.execute(
            "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref, head_oid,
                 facts_json, map_json, backend, model, light, created_at)
             VALUES('p1', ?1, 'e1', 'main', ?2, ?3, '{\"system\":\"S.\",\"parts\":\"P.\",\"modules\":\"M.\",\"startHere\":\"H.\"}', 'claude', 'opus', 0, '2026-12-18T00:00:00Z')",
            params![self.id, facts.head_oid, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO architecture_proposals(id, portrait_id, project_id, rank, key, level, band,
                 checker, origin, divergence, queue, decision_json, fingerprint, cases,
                 exceptions_json, state)
             VALUES('q1', 'p1', ?1, 1, 'api-never-imports-db', 'parts', 'rule', 'app', 'observed',
                    0, 'queue', ?2, 'f', 8, '[]', 'accepted')",
            params![
                self.id,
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
            id: "r1".into(),
            statement: "The api crate never imports the db crate.".into(),
            checker: RuleChecker::App,
            expression: FactCitationV1::NoDependency {
                scope: GraphScope::Parts,
                from: "api".into(),
                to: "db".into(),
            },
            exceptions,
            constellation: "con".into(),
        };
        db.execute(
            "INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json, created_at)
             VALUES('r1', ?1, 'q1', 'app', ?2, 'now')",
            params![self.id, serde_json::to_string(&rule).unwrap()],
        )
        .unwrap();
        "r1".into()
    }

    /// Stars for the public symbols under `prefix` but the last `leave_out`, through Sky's tools.
    fn chart(&self, prefix: &str, leave_out: usize) {
        use crate::pipeline_files::sky_matrix::{
            DefaultAgentRole, InitialSkyAccess, initial_sky_access,
        };
        let rows = self
            .service
            .checkout_generation_rows(&self.id)
            .unwrap()
            .unwrap();
        let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
            panic!("no public symbols");
        };
        let mut chosen: Vec<_> = symbols
            .iter()
            .filter(|symbol| symbol.path.replace('\\', "/").starts_with(prefix))
            .collect();
        chosen
            .sort_by(|left, right| (&left.path, &left.locator).cmp(&(&right.path, &right.locator)));
        chosen.truncate(chosen.len().saturating_sub(leave_out));
        let InitialSkyAccess::Grant(mut grant) = initial_sky_access(DefaultAgentRole::SkyChart)
        else {
            panic!("no grant");
        };
        grant.proposal_limit = Some(64);
        let key = ikore_sky::tools::ExecutionId(format!("chart-{prefix}"));
        let step = self
            .app
            .prepare_pipeline_context(&self.id, &self.root, &key, &grant, None)
            .unwrap();
        self.app.open_pipeline_step(&step, None).unwrap();
        let call = |id: &str, tool: &str, arguments: serde_json::Value| {
            ikore_sky::tools::dispatch_api_tool_call(
                self.app.transport().tools(),
                &step.transport.context,
                &step.transport.policy,
                id,
                tool,
                &arguments,
            )
            .unwrap()
        };
        let ensured = call(
            "ensure",
            "propose_constellation",
            serde_json::json!({"op": "ensure", "key": "c", "path": format!("components/{}.md", prefix.trim_end_matches('/').replace('/', "-")), "type": "component", "title": prefix.trim_end_matches('/'), "region": null}),
        );
        let constellation = ensured["constellation"].as_str().unwrap().to_owned();
        let items: Vec<serde_json::Value> = chosen
            .iter()
            .map(|symbol| {
                let code = std::fs::read_to_string(self.root.join(&symbol.path)).unwrap();
                let name = symbol.locator.rsplit([':', '.']).next().unwrap();
                let fp = code
                    .lines()
                    .map(str::trim)
                    .find(|line| line.contains(name) && line.len() >= 10)
                    .unwrap()
                    .to_owned();
                serde_json::json!({
                    "op": "upsert",
                    "key": format!("{}#{}", symbol.path, symbol.locator),
                    "constellation": constellation,
                    "heading": "Stars",
                    "kind": "behavior",
                    "text": format!("Describes {name} for the test."),
                    "coordinates": {"kind": "concrete", "path": symbol.path, "symbol": symbol.locator, "fp": fp},
                    "also": [],
                    "lines": [],
                    "id": null,
                    "base": null,
                })
            })
            .collect();
        let reply = call(
            "stars",
            "propose_stars",
            serde_json::json!({ "items": items }),
        );
        assert!(reply["rejected"].as_array().unwrap().is_empty(), "{reply}");
        self.app.publish_stage(&self.id, &self.root, &key).unwrap();
        self.app.writer().flush();
        self.app.transport().tools().states().discard(&key);
    }

    fn cards(&self) -> Vec<ArchitectureCardView> {
        self.service.architecture_cards(&self.id).unwrap()
    }

    fn open(&self, kind: CardKind) -> Vec<ArchitectureCardView> {
        self.cards()
            .into_iter()
            .filter(|card| card.kind == kind && card.state == "open")
            .collect()
    }
}

const BREAKS: &str = "use domain::Order;\nuse db::save_order;\n\npub fn route_number_0(order: &Order) -> u32 {\n    save_order(order);\n    order.items\n}\n";

#[test]
fn a_change_by_hand_that_breaks_a_rule_becomes_one_card_never_silence() {
    let project = project();
    project.accept_rule(Vec::new());
    assert!(project.service.check_architecture(&project.id).unwrap());
    assert!(project.open(CardKind::ManualException).is_empty());
    project.commit_by_hand("crates/api/src/routes/r0.rs", BREAKS);
    assert!(project.service.check_architecture(&project.id).unwrap());
    let cards = project.open(CardKind::ManualException);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(
        cards[0].path.as_deref(),
        Some("crates/api/src/routes/r0.rs")
    );
    // The same revision is not counted twice, and a later commit does not repeat the card.
    assert!(!project.service.check_architecture(&project.id).unwrap());
    project.commit_by_hand(
        "crates/domain/src/lib.rs",
        "pub struct Order {\n    pub items: u32,\n    pub id: u32,\n}\n",
    );
    assert!(project.service.check_architecture(&project.id).unwrap());
    assert_eq!(project.open(CardKind::ManualException).len(), 1);
    // Accepting the exception closes the card and the engine keeps quiet about that path.
    project
        .service
        .answer_architecture_card(
            &cards[0].id,
            CardAnswer::AcceptException {
                until: None,
                condition: Some("Until the storage moves behind domain.".into()),
            },
        )
        .unwrap();
    assert!(project.service.check_architecture(&project.id).unwrap());
    assert!(project.open(CardKind::ManualException).is_empty());
    let rule = &project.service.architecture_rules(&project.id).unwrap()[0];
    assert_eq!(rule.exceptions.len(), 1);
    assert_eq!(rule.exceptions[0].path, "crates/api/src/routes/r0.rs");
}

#[test]
fn a_violation_fixed_in_the_code_closes_its_card() {
    let project = project();
    project.accept_rule(Vec::new());
    project.service.check_architecture(&project.id).unwrap();
    project.commit_by_hand("crates/api/src/routes/r0.rs", BREAKS);
    project.service.check_architecture(&project.id).unwrap();
    assert_eq!(project.open(CardKind::ManualException).len(), 1);
    project.commit_by_hand(
        "crates/api/src/routes/r0.rs",
        "use domain::Order;\n\npub fn route_number_0(order: &Order) -> u32 {\n    order.items\n}\n",
    );
    project.service.check_architecture(&project.id).unwrap();
    assert!(project.open(CardKind::ManualException).is_empty());
    let card = project
        .cards()
        .into_iter()
        .find(|card| card.kind == CardKind::ManualException)
        .unwrap();
    assert_eq!(card.resolution.as_deref(), Some("fixed"));
    // The new arrow `api` -> `db` also offered to update the portrait.
    assert_eq!(project.open(CardKind::UpdatePortrait).len(), 1);
}

#[test]
fn an_exception_that_expires_gets_one_card() {
    let project = project();
    project.commit_by_hand("crates/api/src/routes/r0.rs", BREAKS);
    project.accept_rule(vec![RuleExceptionV1 {
        path: "crates/api/src/routes/r0.rs".into(),
        debt: true,
        expires_at: Some("2000-01-01".into()),
        condition: None,
    }]);
    let graph = project
        .service
        .architecture_graph(&project.id)
        .unwrap()
        .unwrap();
    let rules = project.service.architecture_rules(&project.id).unwrap();
    let before = Utc.with_ymd_and_hms(1999, 12, 20, 0, 0, 0).unwrap();
    let after = Utc.with_ymd_and_hms(2000, 1, 3, 0, 0, 0).unwrap();
    let valid = check_rules(&rules, &graph, before);
    assert!(valid[0].violations.is_empty() && valid[0].expired.is_empty());
    let expired = check_rules(&rules, &graph, after);
    assert_eq!(expired[0].expired.len(), 1);
    assert_eq!(
        expired[0].violations.len(),
        1,
        "an expired exception is a violation again"
    );
    // Through the engine, the date long past: one card, never repeated, and no second card for
    // the same path as a change by hand.
    project.service.check_architecture(&project.id).unwrap();
    assert_eq!(project.open(CardKind::ExceptionExpired).len(), 1);
    assert!(project.open(CardKind::ManualException).is_empty());
    project
        .service
        .connection()
        .unwrap()
        .execute("DELETE FROM architecture_engine_heads", [])
        .unwrap();
    project.service.check_architecture(&project.id).unwrap();
    assert_eq!(
        project
            .cards()
            .iter()
            .filter(|card| card.kind == CardKind::ExceptionExpired)
            .count(),
        1
    );
}

#[test]
fn at_the_close_a_delivery_inside_the_exception_finds_nothing_and_one_beyond_finds_it() {
    let project = project();
    project.accept_rule(Vec::new());
    project.service.check_architecture(&project.id).unwrap();
    // The pulsation's delivery: r0 and r1 now import `db`, and `db` changed too.
    project.commit_by_hand("crates/api/src/routes/r0.rs", BREAKS);
    project.commit_by_hand(
        "crates/api/src/routes/r1.rs",
        &BREAKS.replace("route_number_0", "route_number_1"),
    );
    // An approved break of the rule that excepts r0 only.
    project
        .service
        .record_task_fit(
            &project.id,
            "pulse-1",
            &FitDeclarationV1 {
                modules: vec![FitUnitV1 {
                    scope: GraphScope::Parts,
                    name: "api".into(),
                }],
                dependencies: vec![DeclaredDependencyV1 {
                    scope: GraphScope::Parts,
                    from: "api".into(),
                    to: "db".into(),
                }],
                touched_rules: vec!["r1".into()],
                break_exceptions: vec![BreakExceptionV1 {
                    rule: "r1".into(),
                    path: "crates/api/src/routes/r0.rs".into(),
                }],
            },
        )
        .unwrap();
    let inside = project
        .service
        .architecture_close_findings(
            &project.id,
            "pulse-1",
            &["crates/api/src/routes/r0.rs".into()],
        )
        .unwrap();
    assert!(inside.findings.is_empty(), "{inside:?}");
    assert!(inside.gaps.is_empty(), "{inside:?}");
    let beyond = project
        .service
        .architecture_close_findings(
            &project.id,
            "pulse-1",
            &[
                "crates/api/src/routes/r0.rs".into(),
                "crates/api/src/routes/r1.rs".into(),
                "crates/db/src/lib.rs".into(),
            ],
        )
        .unwrap();
    assert_eq!(beyond.findings.len(), 2, "{beyond:?}");
    assert!(
        beyond.findings[0].contains("`crates/api/src/routes/r1.rs` goes beyond the exceptions"),
        "{beyond:?}"
    );
    assert!(
        beyond.findings[1].contains("touched `crates/db/src`"),
        "{beyond:?}"
    );
    // After the close, the engine opens no card for what the pulsation did: neither the file
    // within the approved break nor the one beyond it, already the Integrator's. Nothing blocks.
    project.service.check_architecture(&project.id).unwrap();
    let cards = project.open(CardKind::ManualException);
    assert!(cards.is_empty(), "{cards:?}");
}

#[test]
fn a_rule_that_cannot_be_counted_is_a_gap_at_the_close() {
    let project = project();
    project.accept_rule(Vec::new());
    // The rule's target part loses its graph: the claim cannot be counted any more.
    project
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE architecture_rules SET rule_json=json_set(rule_json, '$.expression.to', 'web')",
            [],
        )
        .unwrap();
    let found = project
        .service
        .architecture_close_findings(
            &project.id,
            "pulse-1",
            &["crates/api/src/routes/r0.rs".into()],
        )
        .unwrap();
    assert!(found.findings.is_empty());
    assert_eq!(found.gaps.len(), 1, "{found:?}");
    assert!(found.gaps[0].contains("could not be checked"), "{found:?}");
}

#[test]
fn a_new_part_offers_to_update_the_portrait_once() {
    let project = project();
    project.accept_rule(Vec::new());
    project.service.check_architecture(&project.id).unwrap();
    assert!(project.open(CardKind::UpdatePortrait).is_empty());
    write(
        &project.root,
        "crates/billing/Cargo.toml",
        "[package]\nname = \"billing\"\nversion = \"0.1.0\"\n",
    );
    project.commit_by_hand(
        "crates/billing/src/lib.rs",
        "use domain::Order;\n\npub fn bill_order(order: &Order) -> u32 {\n    order.items * 3\n}\n",
    );
    project.service.check_architecture(&project.id).unwrap();
    let cards = project.open(CardKind::UpdatePortrait);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(cards[0].detail.to_string().contains("new part `billing`"));
    project
        .service
        .answer_architecture_card(&cards[0].id, CardAnswer::Dismiss)
        .unwrap();
    project
        .service
        .connection()
        .unwrap()
        .execute("DELETE FROM architecture_engine_heads", [])
        .unwrap();
    project.service.check_architecture(&project.id).unwrap();
    assert!(
        project.open(CardKind::UpdatePortrait).is_empty(),
        "dismissed stays dismissed"
    );
}

#[test]
fn a_part_at_99_percent_is_not_offered_and_at_100_percent_once() {
    let project = project();
    project.accept_rule(Vec::new());
    let graph = project
        .service
        .architecture_graph(&project.id)
        .unwrap()
        .unwrap();
    assert!(
        project
            .service
            .fully_charted_parts(&project.id, &graph)
            .unwrap()
            .is_empty(),
        "no Star yet"
    );
    // Every public symbol of `domain` gets a Star; `api` keeps one without (one short of 100%).
    project.chart("crates/domain/", 0);
    project.chart("crates/api/", 1);
    let graph = project
        .service
        .architecture_graph(&project.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        project
            .service
            .fully_charted_parts(&project.id, &graph)
            .unwrap(),
        ["domain"]
    );
    project.service.check_architecture(&project.id).unwrap();
    let cards = project.open(CardKind::PortraitPart);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].part.as_deref(), Some("domain"));
    project
        .service
        .answer_architecture_card(&cards[0].id, CardAnswer::Dismiss)
        .unwrap();
    project
        .service
        .connection()
        .unwrap()
        .execute("DELETE FROM architecture_engine_heads", [])
        .unwrap();
    project.service.check_architecture(&project.id).unwrap();
    assert!(
        project.open(CardKind::PortraitPart).is_empty(),
        "offered once"
    );
}

#[test]
fn portraying_a_part_runs_the_teodolito_outside_a_charge_and_commits_the_hub() {
    use crate::persistence_service::pipeline_engine::NodeAnswer;
    let project = project();
    project.accept_rule(Vec::new());
    project.chart("crates/domain/", 0);
    project.service.check_architecture(&project.id).unwrap();
    let card = project.open(CardKind::PortraitPart).remove(0);
    project
        .service
        .answer_architecture_card(&card.id, CardAnswer::Portrait)
        .unwrap();
    let claim = project.service.claim_next_pipeline_node().unwrap().unwrap();
    assert_eq!(claim.pipeline_id, ARCHITECTURE_PORTRAIT);
    let context = project.service.portrait_context(&claim).unwrap().unwrap();
    assert!(
        context.contains("Portray only the part `domain`"),
        "{context}"
    );
    assert!(context.contains("The current map"), "{context}");
    let raw = format!(
        "```json\n{}\n```",
        serde_json::json!({"map": {
            "system": "Rules is a small Rust workspace.",
            "parts": "The domain crate holds the order model; api and db use it.",
            "modules": "The domain module defines the order.",
            "startHere": "Start with crates/domain/src/lib.rs."
        }, "decisions": []})
    );
    let answer = project.service.portrait_settle(&claim, raw, None);
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    project
        .service
        .finish_pipeline_node(&claim, answer, false)
        .unwrap();
    project.service.disk_finished(&claim.slot_token).unwrap();
    let before: u32 = git(&project.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert!(
        runtime
            .block_on(project.service.commit_portrait_updates())
            .unwrap()
    );
    let after: u32 = git(&project.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    assert_eq!(after, before + 1);
    let files = git(&project.root, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, "observatory/hub/project-overview.md");
    assert!(
        !runtime
            .block_on(project.service.commit_portrait_updates())
            .unwrap(),
        "committed once"
    );
}

#[test]
fn a_new_unindexed_file_touched_by_a_delivery_is_checked_against_location_rules_at_close() {
    let project = project();
    project.accept_rule(Vec::new());
    // 1. Add an accepted Location rule alongside `r1` ("The api crate never imports the db crate.").
    let db = project.service.connection().unwrap();
    db.execute(
        "INSERT INTO architecture_proposals(id, portrait_id, project_id, rank, key, level, band,
             checker, origin, divergence, queue, decision_json, fingerprint, cases,
             exceptions_json, state)
         VALUES('q-loc', 'p1', ?1, 2, 'loc-auth', 'modules', 'rule', 'app', 'observed',
                0, 'queue', '{}', 'f2', 5, '[]', 'accepted')",
        [&project.id],
    )
    .unwrap();
    let loc_rule = ikore_contracts::architecture::ArchitectureRuleV1 {
        schema_version: 1,
        id: "r-loc".into(),
        statement: "Authentication checks stay in policy modules.".into(),
        checker: ikore_contracts::architecture::RuleChecker::App,
        expression: ikore_contracts::architecture::FactCitationV1::Location {
            pattern: "*auth.rs".into(),
            within: vec!["crates/api/src/policies".into()],
        },
        exceptions: Vec::new(),
        constellation: "con-loc".into(),
    };
    db.execute(
        "INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json, created_at)
         VALUES('r-loc', ?1, 'q-loc', 'app', ?2, 'now')",
        params![project.id, serde_json::to_string(&loc_rule).unwrap()],
    )
    .unwrap();
    drop(db);

    // 2. Touching a non-code root file produces no false gap on `r1` and no false findings.
    write(&project.root, "README.md", "# Workspace\n");
    let root_only = project
        .service
        .architecture_close_findings(&project.id, "pulse-root", &["README.md".into()])
        .unwrap();
    assert!(
        root_only.gaps.is_empty(),
        "root README must not produce a gap on NoDependency: {root_only:?}"
    );
    assert!(root_only.findings.is_empty(), "{root_only:?}");

    // 3. Create a brand-new unindexed `.rs` file AND test traversal/absolute/missing paths:
    //    Location catches `crates/api/src/auth.rs`, import rules emit an explicit gap (never a
    //    silent pass on unrefreshed `.rs` edits), and traversal/missing paths are ignored.
    write(&project.root, "crates/api/src/auth.rs", "pub fn ok() {}\n");
    let abs = project
        .root
        .join("crates/api/src/auth.rs")
        .to_string_lossy()
        .into_owned();
    let found = project
        .service
        .architecture_close_findings(
            &project.id,
            "pulse-new-file",
            &[
                "crates/api/src/auth.rs".into(),
                "crates/api/src/deleted_auth.rs".into(),
                "../outside_auth.rs".into(),
                abs,
            ],
        )
        .unwrap();
    assert_eq!(found.findings.len(), 1, "{found:?}");
    assert!(
        found.findings[0].contains(
            "Architecture: `crates/api/src/auth.rs` breaks the rule \"Authentication checks stay in policy modules.\""
        ),
        "{found:?}"
    );
    assert!(
        found
            .gaps
            .iter()
            .any(|gap| gap.contains("The api crate never imports the db crate.")),
        "unrefreshed `.rs` delivery must produce an explicit gap on import rules: {found:?}"
    );

    // 4. Delete an ALREADY-INDEXED file: once removed on disk, close evaluation removes it from
    //    `graph.files` instead of falsely reporting a Location violation.
    project.commit_by_hand("crates/api/src/auth.rs", "pub fn ok() {}\n");
    std::fs::remove_file(project.root.join("crates/api/src/auth.rs")).unwrap();
    let deleted = project
        .service
        .architecture_close_findings(
            &project.id,
            "pulse-del-indexed",
            &["crates/api/src/auth.rs".into()],
        )
        .unwrap();
    assert!(
        deleted.findings.is_empty(),
        "deleted already-indexed file must not produce a Location violation: {deleted:?}"
    );
}

#[test]
fn concurrent_card_answers_cannot_retire_a_rule_after_accept_exception_wins() {
    let project = project();
    project.accept_rule(Vec::new());
    project.service.check_architecture(&project.id).unwrap();
    project.commit_by_hand("crates/api/src/routes/r0.rs", BREAKS);
    project.service.check_architecture(&project.id).unwrap();
    let card = project.open(CardKind::ManualException).remove(0);

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let (r_accept, r_change) = std::thread::scope(|scope| {
        let s1 = project.service.clone();
        let b1 = barrier.clone();
        let id1 = card.id.clone();
        let t1 = scope.spawn(move || {
            b1.wait();
            s1.answer_architecture_card(
                &id1,
                CardAnswer::AcceptException {
                    until: None,
                    condition: None,
                },
            )
        });
        let s2 = project.service.clone();
        let b2 = barrier.clone();
        let id2 = card.id.clone();
        let t2 = scope.spawn(move || {
            b2.wait();
            s2.answer_architecture_card(&id2, CardAnswer::ChangeRule)
        });
        (t1.join().unwrap(), t2.join().unwrap())
    });

    assert_ne!(
        r_accept.is_ok(),
        r_change.is_ok(),
        "exactly one concurrent card answer must win: accept={r_accept:?}, change={r_change:?}"
    );
    let active_rules = project.service.architecture_rules(&project.id).unwrap();
    if r_accept.is_ok() {
        assert_eq!(
            active_rules.len(),
            1,
            "rule must stay active when AcceptException won the race"
        );
        assert!(
            active_rules[0]
                .exceptions
                .iter()
                .any(|e| e.path == "crates/api/src/routes/r0.rs")
        );
    } else {
        assert!(
            active_rules.is_empty(),
            "rule must be retired when ChangeRule won the race"
        );
    }
}
