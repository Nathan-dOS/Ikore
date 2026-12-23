#![allow(
    clippy::unwrap_used,
    reason = "Portrait tests drive a temporary Rust workspace, its Sky index and the charge by hand."
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ikore_contracts::architecture::{GraphScope, NOT_MEASURED};
use serde_json::json;

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::{NodeAnswer, NodeClaim};
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};

const README: &str = "# Orders\n\nThe api crate never imports the db crate.\n\nThe db crate never imports the domain crate.\n";

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

struct Workspace {
    root: PathBuf,
    service: PersistenceService,
    project: String,
    _app: Arc<SkyApp>,
    _dir: tempfile::TempDir,
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A Cargo workspace: `api` (8 files) imports `domain`, `db` imports `domain`, and `web` is
/// Python, outside every package. The README declares two decisions; the code keeps one.
fn workspace() -> Workspace {
    workspace_with(|_| {})
}

/// The same workspace with the files `extra` writes, in the initial commit too.
fn workspace_with(extra: impl FnOnce(&Path)) -> Workspace {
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
        "[package]\nname = \"api\"\nversion = \"0.1.0\"\n\n[dependencies]\ndomain = { path = \"../domain\" }\naxum = \"1\"\n",
    );
    let mut modules = String::new();
    for index in 0..6 {
        modules.push_str(&format!("pub mod r{index};\n"));
        write(
            &root,
            &format!("crates/api/src/routes/r{index}.rs"),
            &format!(
                "use domain::model::Order;\n\npub fn route_number_{index}(order: &Order) -> u32 {{\n    order.items + {index}\n}}\n"
            ),
        );
    }
    write(&root, "crates/api/src/routes/mod.rs", &modules);
    write(
        &root,
        "crates/api/src/lib.rs",
        "pub mod routes;\nuse domain::model::Order;\n\npub fn handle_order(order: Order) -> u32 {\n    order.total_items()\n}\n",
    );
    write(
        &root,
        "crates/domain/Cargo.toml",
        "[package]\nname = \"domain\"\nversion = \"0.1.0\"\n",
    );
    write(
        &root,
        "crates/domain/src/lib.rs",
        "pub mod model;\n\npub fn domain_version() -> u32 {\n    1\n}\n",
    );
    write(
        &root,
        "crates/domain/src/model.rs",
        "pub struct Order {\n    pub items: u32,\n}\n\nimpl Order {\n    pub fn total_items(&self) -> u32 {\n        self.items * 2\n    }\n}\n",
    );
    write(
        &root,
        "crates/db/Cargo.toml",
        "[package]\nname = \"db\"\nversion = \"0.1.0\"\n\n[dependencies]\ndomain = { path = \"../domain\" }\nrusqlite = \"0.32\"\n",
    );
    write(
        &root,
        "crates/db/src/lib.rs",
        "use domain::model::Order;\n\npub fn save_order(order: &Order) -> bool {\n    order.items > 0\n}\n",
    );
    write(
        &root,
        "web/app.py",
        "def serve_orders():\n    return 'ok'\n",
    );
    write(&root, "README.md", README);
    write(&root, "AGENTS.md", "Keep the crates small.\n");
    write(&root, "observatory/sky.toml", "format_version = 1\n");
    extra(&root);
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Developer"]);
    git(&root, &["config", "user.email", "developer@example.com"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "initial"]);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let service = PersistenceService::initialize(&data).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: Some("Orders".to_owned()),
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
             VALUES(?1, 'integrator', 'cli_process', 'claude', 'haiku', 'now', 'now')",
            [&project],
        )
        .unwrap();
    service
        .set_brownfield_onboarding_consent(&project, true)
        .unwrap();
    let app = Arc::new(SkyApp::new_with(service.database_path(), None, false));
    app.attach_persistence(service.clone());
    install_sky_app_for_tests(service.database_path(), app.clone());
    app.ensure_project(&project, &root).unwrap();
    let workspace = Workspace {
        _dir: dir,
        root,
        service,
        project,
        _app: app,
    };
    workspace.map_imports();
    workspace
}

impl Workspace {
    /// The brownfield map and the import resolution, as the scheduler runs them.
    fn map_imports(&self) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let cancellation = tokio_util::sync::CancellationToken::new();
            self.service
                .enqueue_brownfield_mapping(&self.project)
                .unwrap();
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

    fn graph(&self) -> ProjectGraph {
        self.service
            .architecture_graph(&self.project)
            .unwrap()
            .unwrap()
    }

    /// A charge already in layer 4, as layers 1 to 3 leave it, with the strong model pinned.
    fn charge_in_layer_4(&self) -> String {
        let id = Uuid::new_v4().to_string();
        let head = self.graph().head;
        let db = self.service.connection().unwrap();
        db.execute(
            "INSERT INTO project_charges(id, project_id, branch_ref, head_oid, state, started_from,
                 backend, model, estimate_json, created_at, updated_at)
             VALUES(?1, ?2, 'main', ?3, 'layer_4', 'load_the_rest', 'claude', 'haiku',
                    '{\"schemaVersion\":1,\"counts\":{\"eligibleFiles\":0,\"publicSymbols\":0,\"symbolsWithoutStar\":0,\"regions\":0,\"batches\":0,\"passes\":1,\"symbolsPerBatch\":12}}',
                    'now', 'now')",
            params![id, self.project, head],
        )
        .unwrap();
        db.execute(
            "INSERT INTO project_charge_portrait_models(charge_id, backend, model, light, created_at)
             VALUES(?1, 'claude', 'opus', 0, 'now')",
            [&id],
        )
        .unwrap();
        id
    }

    fn advance(&self, charge: &str) -> bool {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(self.service.advance_project_charge(charge))
            .unwrap()
    }

    fn claim(&self) -> NodeClaim {
        self.service.claim_next_pipeline_node().unwrap().unwrap()
    }

    /// The Teodolito answers; the host's verdict is recorded like the engine records it.
    fn answer(&self, claim: &NodeClaim, portrait: &serde_json::Value) -> NodeAnswer {
        let raw = format!("Here is the portrait.\n\n```json\n{portrait}\n```\n");
        let answer = self.service.portrait_settle(claim, raw, None);
        let recorded = match &answer {
            NodeAnswer::Answered { raw, .. } => NodeAnswer::Answered {
                raw: raw.clone(),
                terminal_run_id: None,
            },
            NodeAnswer::Rejected {
                trigger, digest, ..
            } => NodeAnswer::Rejected {
                trigger: *trigger,
                digest: digest.clone(),
                terminal_run_id: None,
            },
            NodeAnswer::Failed { error, .. } => NodeAnswer::Failed {
                error: error.clone(),
                terminal_run_id: None,
            },
            _ => panic!("unexpected answer: {}", describe(&answer)),
        };
        self.service
            .finish_pipeline_node(claim, recorded, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
        answer
    }

    fn api_files(&self) -> u32 {
        self.graph()
            .files
            .iter()
            .filter(|(_, file)| file.part == "api" && file.measured)
            .count() as u32
    }
}

fn describe(answer: &NodeAnswer) -> String {
    match answer {
        NodeAnswer::Answered { .. } => "answered".into(),
        NodeAnswer::Rejected { digest, .. } => format!("rejected: {digest:?}"),
        NodeAnswer::Failed { error, .. } => format!("failed: {error}"),
        _ => "other".into(),
    }
}

fn map() -> serde_json::Value {
    json!({
        "system": "Orders is a small Rust workspace that stores orders in SQLite.",
        "parts": "The api crate serves orders and the db crate saves them; both use the domain crate.",
        "modules": "The api routes each read an order; the domain model counts its items.",
        "startHere": "Start with crates/api/src/lib.rs and crates/domain/src/model.rs."
    })
}

fn rule(cases: u32) -> serde_json::Value {
    json!({
        "key": "api-never-imports-db",
        "title": "The api crate never imports the db crate",
        "statement": "The api crate reaches storage only through the domain crate.",
        "checker": "app",
        "origin": "both",
        "citation": {"fact": "no_dependency", "scope": "parts", "from": "api", "to": "db"},
        "cases": cases,
        "exceptions": [],
        "document": {"path": "README.md", "excerpt": "The api crate never imports the db crate."}
    })
}

fn divergence() -> serde_json::Value {
    json!({
        "key": "db-never-imports-domain",
        "title": "The db crate never imports the domain crate",
        "statement": "The README says the db crate never imports the domain crate.",
        "checker": "app",
        "origin": "declared",
        "citation": {"fact": "no_dependency", "scope": "parts", "from": "db", "to": "domain"},
        "cases": 1,
        "exceptions": ["crates/db/src/lib.rs"],
        "document": {"path": "README.md", "excerpt": "The db crate never imports the domain crate."}
    })
}

#[test]
fn plain_prose_drops_lists_and_headings() {
    assert_eq!(
        plain("## Title\n- one\n- two\n1. three"),
        "Title one two three"
    );
}

#[test]
fn the_facts_measure_rust_and_say_what_they_could_not() {
    let workspace = workspace();
    let graph = workspace.graph();
    let facts = graph.facts(&workspace.root);
    let names: Vec<&str> = facts.parts.iter().map(|part| part.name.as_str()).collect();
    assert_eq!(names, [".", "api", "db", "domain"], "{facts:?}");
    assert!(!facts.partial, "{facts:?}");
    let edges: Vec<(&str, &str)> = facts
        .part_edges
        .iter()
        .map(|edge| (edge.from.as_str(), edge.to.as_str()))
        .collect();
    assert!(edges.contains(&("api", "domain")), "{edges:?}");
    assert!(edges.contains(&("db", "domain")), "{edges:?}");
    assert!(!edges.contains(&("api", "db")), "{edges:?}");
    let root = facts
        .unmeasured
        .iter()
        .find(|unmeasured| unmeasured.part == ".")
        .unwrap();
    assert_eq!(root.reason, NOT_MEASURED);
    assert!(
        facts
            .documents
            .iter()
            .any(|document| document.path == "README.md")
    );
    assert!(
        facts
            .technologies
            .iter()
            .any(|technology| technology.part == "db" && technology.name == "rusqlite")
    );
    let count = graph
        .evaluate(&FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "api".into(),
            to: "db".into(),
        })
        .unwrap();
    assert_eq!(count.cases, workspace.api_files());
    assert!(count.cases >= RULE_MIN_CASES);
}

#[test]
fn a_wrong_fact_goes_back_to_the_teodolito_and_the_portrait_lands_in_the_hub() {
    let workspace = workspace();
    let readme_before = std::fs::read(workspace.root.join("README.md")).unwrap();
    let charge = workspace.charge_in_layer_4();
    assert!(workspace.advance(&charge));
    let claim = workspace.claim();
    assert_eq!(claim.pipeline_id, ARCHITECTURE_PORTRAIT);
    assert_eq!(
        claim.agent.agent.model.as_deref(),
        Some("opus"),
        "the pinned strong model"
    );
    // The Teodolito sees the facts and the documents, never the code.
    let context = workspace.service.portrait_context(&claim).unwrap().unwrap();
    assert!(context.contains("\"partEdges\""), "{context}");
    assert!(context.contains("The api crate never imports the db crate."));
    assert!(
        !context.contains("route_number_0"),
        "no code reaches the Teodolito"
    );
    // A wrong count, and a fact on a part without a graph: both go back.
    let unmeasured = json!({
        "key": "web-never-imports-api",
        "title": "The web code never imports the api crate",
        "statement": "The web code is separate.",
        "checker": "app",
        "origin": "observed",
        "citation": {"fact": "no_dependency", "scope": "parts", "from": ".", "to": "api"},
        "cases": 1,
        "exceptions": []
    });
    let wrong = workspace.api_files() + 3;
    let answer = workspace.answer(
        &claim,
        &json!({"map": map(), "decisions": [rule(wrong), unmeasured]}),
    );
    let NodeAnswer::Rejected { digest, .. } = answer else {
        panic!("{}", describe(&answer));
    };
    assert_eq!(digest.failed_tests.len(), 2, "{digest:?}");
    assert!(
        digest.failed_tests[0]
            .message
            .contains(&format!("the app counts {} case(s)", workspace.api_files())),
        "{digest:?}"
    );
    assert!(
        digest.failed_tests[1].message.contains(NOT_MEASURED),
        "{digest:?}"
    );
    // Nothing was published by the rejected round.
    assert!(!workspace.root.join("observatory").join(HUB_PATH).exists());
    let again = workspace.claim();
    assert_eq!(
        (again.execution_id.as_str(), again.agent.id.as_str()),
        (claim.execution_id.as_str(), claim.agent.id.as_str()),
        "the same agent, next round"
    );
    let answer = workspace.answer(
        &again,
        &json!({"map": map(), "decisions": [rule(workspace.api_files()), divergence()]}),
    );
    assert!(
        matches!(answer, NodeAnswer::Answered { .. }),
        "{}",
        describe(&answer)
    );
    let hub = std::fs::read_to_string(workspace.root.join("observatory").join(HUB_PATH)).unwrap();
    assert!(hub.contains("type: hub"), "{hub}");
    assert!(
        hub.contains("System. Orders is a small Rust workspace"),
        "{hub}"
    );
    assert!(hub.contains(&format!("Part `.`: {NOT_MEASURED}")), "{hub}");
    assert!(hub.contains("Where to start reading."), "{hub}");
    // The layer commits the hub alone; the proposals stay in the app.
    let commits_before: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    // One pass records the finished step and commits the layer.
    assert!(workspace.advance(&charge));
    let charge_view = workspace
        .service
        .project_charge(&workspace.project)
        .unwrap()
        .unwrap();
    assert_eq!(
        charge_view.state,
        super::super::project_charge::ChargeState::Done,
        "{charge_view:?}"
    );
    let commits: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    assert_eq!(commits, commits_before + 1);
    let files = git(
        &workspace.root,
        &["show", "--name-only", "--format=", "HEAD"],
    );
    assert_eq!(files, format!("observatory/{HUB_PATH}"));
    assert!(
        !files.contains("decisions/"),
        "no proposal is committed before it is accepted"
    );
    assert_eq!(
        std::fs::read(workspace.root.join("README.md")).unwrap(),
        readme_before,
        "the charge never edits the repository's documents"
    );
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    assert_eq!(review.proposals.len(), 2);
    let first = &review.proposals[0];
    assert_eq!(first.decision.key, "api-never-imports-db");
    assert_eq!(first.band, RuleBand::Rule);
    assert!(!first.divergence);
    let second = &review.proposals[1];
    assert!(
        second.divergence,
        "declared, and the code differs: {second:?}"
    );
    assert_eq!(second.queue, "queue");
}

#[test]
fn only_an_accepted_decision_reaches_the_rules_sky_and_the_forge() {
    let workspace = workspace();
    let charge = workspace.charge_in_layer_4();
    assert!(workspace.advance(&charge));
    let claim = workspace.claim();
    let answer = workspace.answer(
        &claim,
        &json!({"map": map(), "decisions": [rule(workspace.api_files()), divergence()]}),
    );
    assert!(
        matches!(answer, NodeAnswer::Answered { .. }),
        "{}",
        describe(&answer)
    );
    assert!(workspace.advance(&charge));
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    let decisions = || {
        crate::feature_forge::preflight::read_decisions(
            workspace.service.database_path(),
            &workspace.project,
            &workspace.root,
            None,
        )
    };
    // Pending: nothing in the rules, in Sky or in the Forge's M6.
    assert!(
        workspace
            .service
            .architecture_rules(&workspace.project)
            .unwrap()
            .is_empty()
    );
    assert!(!workspace.root.join("observatory/decisions").exists());
    let before = format!("{:?}", decisions());
    assert!(!before.contains("api crate"), "{before}");
    // A near rule's answers do not fit a rule; the answer is checked.
    let rule_id = review.proposals[0].id.clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert!(
        runtime
            .block_on(
                workspace
                    .service
                    .answer_architecture_proposal(&rule_id, ProposalAnswer::AcceptAsDebt)
            )
            .is_err()
    );
    let commits_before: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    runtime
        .block_on(
            workspace
                .service
                .answer_architecture_proposal(&rule_id, ProposalAnswer::Accept),
        )
        .unwrap();
    let rules = workspace
        .service
        .architecture_rules(&workspace.project)
        .unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].checker, RuleChecker::App);
    assert_eq!(
        rules[0].expression,
        FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "api".into(),
            to: "db".into()
        }
    );
    let commits: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    assert_eq!(
        commits,
        commits_before + 1,
        "the accepted decision has its own commit"
    );
    let files = git(
        &workspace.root,
        &["show", "--name-only", "--format=", "HEAD"],
    );
    assert!(
        files.lines().all(|path| path.starts_with("observatory/")),
        "{files}"
    );
    let author = git(&workspace.root, &["log", "-1", "--format=%an"]);
    assert_eq!(author, "Developer");
    let snapshot = ikore_sky::observatory::load_observatory_snapshot(&workspace.root).unwrap();
    let decision = snapshot
        .constellations
        .iter()
        .find(|constellation| constellation.constellation_type == ConstellationType::Decision)
        .unwrap();
    assert_eq!(decision.stars.len(), 1);
    assert_eq!(decision.stars[0].kind, StarKind::Decision);
    // A decision Star has no Coordinate in the Observatory format; the Context names the
    // evidence (F28-Q89).
    assert!(decision.stars[0].primary_coordinate.is_none());
    let context = section_text(&workspace.root, &decision.relative_path, "Context");
    assert!(context.contains("Evidence: `crates/api/src/"), "{context}");
    assert_eq!(rules[0].constellation, decision.id.0);
    // The divergence stays pending: it never became a rule nor a Sky decision.
    let pending = &review.proposals[1];
    assert!(
        rules
            .iter()
            .all(|rule| rule.statement != pending.decision.statement)
    );
    assert_eq!(
        snapshot
            .constellations
            .iter()
            .filter(|constellation| constellation.constellation_type == ConstellationType::Decision)
            .count(),
        1
    );
}

#[test]
fn bands_limit_order_and_a_refusal_that_waits_for_new_evidence() {
    let workspace = workspace();
    let db = workspace.service.connection().unwrap();
    let portrait = |id: &str| {
        db.execute(
            "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref, head_oid,
                 facts_json, map_json, backend, model, light, created_at)
             VALUES(?1, ?2, ?1, 'main', 'abc', '{}', '{}', 'claude', 'opus', 0, ?1)",
            params![id, workspace.project],
        )
        .unwrap();
        PortraitRow {
            id: id.to_owned(),
            project_id: workspace.project.clone(),
            charge_id: None,
            branch: "main".into(),
            facts: workspace.graph().facts(&workspace.root),
            map: None,
            light: false,
            hub: None,
            review_state: "pending".into(),
        }
    };
    let item = |key: &str, citation: FactCitationV1, cases: u32, exceptions: u32| Checked {
        band: RuleBand::classify(cases, exceptions),
        divergence: false,
        decision: ObservedDecisionV1 {
            key: key.into(),
            title: key.into(),
            statement: key.into(),
            checker: RuleChecker::App,
            origin: DecisionOrigin::Observed,
            citation,
            cases,
            exceptions: (0..exceptions)
                .map(|index| format!("x{index}.rs"))
                .collect(),
            document: None,
        },
    };
    let parts = |from: &str, to: &str| FactCitationV1::NoDependency {
        scope: GraphScope::Parts,
        from: from.into(),
        to: to.into(),
    };
    let modules = |pattern: &str| FactCitationV1::Location {
        pattern: pattern.into(),
        within: vec!["crates".into()],
    };
    let batch = |near_cases: u32| {
        vec![
            item("module-rule", modules("*.rs"), 9, 0),
            item("small-rule", parts("db", "api"), 6, 0),
            item("big-rule", parts("api", "db"), 40, 0),
            item("near-rule", parts("api", "web"), near_cases, 2),
            item("weak", parts("domain", "db"), 10, 5),
        ]
    };
    let first = portrait("p1");
    record_proposals(&db, &first, batch(25), 2).unwrap();
    let proposals = proposals_of(&db, "p1").unwrap();
    let order: Vec<(&str, &str)> = proposals
        .iter()
        .map(|proposal| (proposal.decision.key.as_str(), proposal.queue.as_str()))
        .collect();
    // Parts before modules; within a level, reach (cases) first; the limit of 2 fills the queue,
    // the rest is "more", and a weak pattern stays a fact.
    assert_eq!(
        order,
        [
            ("big-rule", "queue"),
            ("near-rule", "queue"),
            ("weak", "fact"),
            ("small-rule", "more"),
            ("module-rule", "more"),
        ]
    );
    assert_eq!(proposals[1].band, RuleBand::NearRule);
    // The developer refuses the near rule: with the same evidence it does not come back.
    let near = proposals[1].id.clone();
    drop(db);
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(
            workspace
                .service
                .answer_architecture_proposal(&near, ProposalAnswer::Refuse),
        )
        .unwrap();
    let db = workspace.service.connection().unwrap();
    let portrait = |id: &str| {
        db.execute(
            "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref, head_oid,
                 facts_json, map_json, backend, model, light, created_at)
             VALUES(?1, ?2, ?1, 'main', 'abc', '{}', '{}', 'claude', 'opus', 0, ?1)",
            params![id, workspace.project],
        )
        .unwrap();
        PortraitRow {
            id: id.to_owned(),
            project_id: workspace.project.clone(),
            charge_id: None,
            branch: "main".into(),
            facts: workspace.graph().facts(&workspace.root),
            map: None,
            light: false,
            hub: None,
            review_state: "pending".into(),
        }
    };
    record_proposals(&db, &portrait("p2"), batch(26), 15).unwrap();
    assert!(
        proposals_of(&db, "p2")
            .unwrap()
            .iter()
            .all(|proposal| proposal.decision.key != "near-rule"),
        "a refusal stands while the evidence barely moves"
    );
    record_proposals(&db, &portrait("p3"), batch(40), 15).unwrap();
    assert!(
        proposals_of(&db, "p3")
            .unwrap()
            .iter()
            .any(|proposal| proposal.decision.key == "near-rule"),
        "the evidence changed by more than a quarter: it comes back"
    );
    drop(db);
    workspace
        .service
        .set_architecture_proposal_limit(&workspace.project, 4)
        .unwrap();
    assert_eq!(
        proposal_limit_in(&workspace.service.connection().unwrap(), &workspace.project).unwrap(),
        4
    );
    assert!(
        workspace
            .service
            .set_architecture_proposal_limit(&workspace.project, 0)
            .is_err()
    );
}

#[test]
fn the_teodolito_gets_the_strongest_model_the_project_allows() {
    let workspace = workspace();
    let db = workspace.service.connection().unwrap();
    let haiku = DefaultAgentChoice {
        backend: "claude".into(),
        model: "haiku".into(),
    };
    for model in ["haiku", "sonnet"] {
        db.execute(
            "INSERT INTO project_allowed_models(project_id, backend, model, updated_at)
             VALUES(?1, 'claude', ?2, 'now')",
            params![workspace.project, model],
        )
        .unwrap();
    }
    let (choice, light) = strongest_model_in(&db, &workspace.project, &haiku).unwrap();
    assert_eq!(choice.model, "sonnet");
    assert!(!light);
    db.execute(
        "DELETE FROM project_allowed_models WHERE project_id=?1 AND model='sonnet'",
        [&workspace.project],
    )
    .unwrap();
    let (choice, light) = strongest_model_in(&db, &workspace.project, &haiku).unwrap();
    assert_eq!(choice.model, "haiku");
    assert!(light, "only a light model: the portrait is marked");
    let facts = workspace.graph().facts(&workspace.root);
    let text = map_text(
        &ArchitectureMapV1 {
            system: "S.".into(),
            parts: "P.".into(),
            modules: "M.".into(),
            start_here: "Start.".into(),
        },
        &facts,
        true,
    );
    assert!(text.ends_with(LIGHT_MODEL_MARK), "{text}");
}

/// A charge in layer 4 whose Teodolito answered with the rule and the divergence.
fn portrait_written(workspace: &Workspace) -> String {
    let charge = workspace.charge_in_layer_4();
    assert!(workspace.advance(&charge));
    let claim = workspace.claim();
    let answer = workspace.answer(
        &claim,
        &json!({"map": map(), "decisions": [rule(workspace.api_files()), divergence()]}),
    );
    assert!(
        matches!(answer, NodeAnswer::Answered { .. }),
        "{}",
        describe(&answer)
    );
    assert!(workspace.advance(&charge));
    charge
}

#[test]
fn the_developer_adjusts_a_portrait_whose_hub_already_exists() {
    let workspace = workspace();
    portrait_written(&workspace);
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    let before: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    let mut adjusted: ArchitectureMapV1 = serde_json::from_value(map()).unwrap();
    adjusted.system = "Orders keeps the orders of a small shop in SQLite.".into();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(workspace.service.review_architecture_portrait(
            &review.portrait_id,
            PortraitAnswer::Adjust { map: adjusted },
        ))
        .unwrap();
    let hub = std::fs::read_to_string(workspace.root.join("observatory").join(HUB_PATH)).unwrap();
    assert!(hub.contains("keeps the orders of a small shop"), "{hub}");
    let after: u32 = git(&workspace.root, &["rev-list", "--count", "HEAD"])
        .parse()
        .unwrap();
    assert_eq!(after, before + 1);
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    assert_eq!(review.review_state, "adjusted");
}

#[test]
fn a_stop_while_the_teodolito_works_publishes_nothing() {
    let workspace = workspace();
    let charge = workspace.charge_in_layer_4();
    assert!(workspace.advance(&charge));
    let claim = workspace.claim();
    workspace
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE project_charges SET state='stopped' WHERE id=?1",
            [&charge],
        )
        .unwrap();
    let raw = format!(
        "```json\n{}\n```",
        json!({"map": map(), "decisions": [rule(workspace.api_files())]})
    );
    let answer = workspace.service.portrait_settle(&claim, raw, None);
    assert!(
        matches!(answer, NodeAnswer::Failed { .. }),
        "{}",
        describe(&answer)
    );
    assert!(!workspace.root.join("observatory").join(HUB_PATH).exists());
    assert!(
        workspace
            .service
            .architecture_review(&workspace.project)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_graph_still_being_resolved_proposes_no_rule() {
    let workspace = workspace();
    workspace
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE brownfield_resolution_state SET state='partial' WHERE project_id=?1",
            [&workspace.project],
        )
        .unwrap();
    assert!(workspace.graph().partial);
    portrait_written(&workspace);
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    assert!(review.partial);
    let rule = review
        .proposals
        .iter()
        .find(|proposal| proposal.decision.key == "api-never-imports-db")
        .unwrap();
    assert_eq!(rule.band, RuleBand::Fact);
    assert_eq!(rule.queue, "fact");
}

#[test]
fn a_refusal_and_an_accept_never_both_land() {
    let workspace = workspace();
    portrait_written(&workspace);
    let review = workspace
        .service
        .architecture_review(&workspace.project)
        .unwrap()
        .unwrap();
    let id = review.proposals[0].id.clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(
            workspace
                .service
                .answer_architecture_proposal(&id, ProposalAnswer::Refuse),
        )
        .unwrap();
    assert!(
        runtime
            .block_on(
                workspace
                    .service
                    .answer_architecture_proposal(&id, ProposalAnswer::Accept)
            )
            .is_err()
    );
    assert!(
        workspace
            .service
            .architecture_rules(&workspace.project)
            .unwrap()
            .is_empty()
    );
    assert!(!workspace.root.join("observatory/decisions").exists());
}

#[test]
fn a_refused_pattern_is_the_same_whatever_the_order_of_its_lists() {
    let one = FactCitationV1::AllowedDependencies {
        scope: GraphScope::Parts,
        from: "api".into(),
        allowed: vec!["domain".into(), "db".into()],
    };
    let two = FactCitationV1::AllowedDependencies {
        scope: GraphScope::Parts,
        from: "api".into(),
        allowed: vec!["db".into(), "domain".into(), "db".into()],
    };
    assert_eq!(fingerprint(&one), fingerprint(&two));
    assert_eq!(tier("gemini-2.5-pro"), 3, "`gemini` is not `mini`");
    assert_eq!(tier("gemini-2.5-flash"), 1);
    assert_eq!(tier("gpt-5-mini"), 1);
    assert_eq!(tier("claude-opus-4"), 3);
    assert_eq!(tier("sonnet"), 2);
}

/// `shell` uses `host`, and `host` re-exports `term`: no file of `shell` ever names `term`.
/// `left` and `right` name each other, one by an import and one by a full path.
fn facade_files(root: &Path) {
    for (name, dependency) in [
        ("term", None),
        ("host", Some("term")),
        ("shell", Some("host")),
        ("left", Some("right")),
        ("right", Some("left")),
    ] {
        let dependency = dependency.map_or_else(String::new, |on| {
            format!("\n[dependencies]\n{on} = {{ path = \"../{on}\" }}\n")
        });
        write(
            root,
            &format!("crates/{name}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{dependency}"),
        );
    }
    for (path, text) in [
        (
            "crates/term/src/lib.rs",
            "pub mod history;\npub mod tabs;\n\npub fn ready() -> u32 {\n    0\n}\n",
        ),
        (
            "crates/term/src/tabs.rs",
            "pub struct Tab;\n\nimpl Tab {\n    pub fn fresh() -> Self {\n        Self\n    }\n}\n\npub fn open_tab() -> u32 {\n    1\n}\n",
        ),
        (
            "crates/term/src/history.rs",
            "pub fn version() -> u32 {\n    2\n}\n",
        ),
        (
            "crates/host/src/lib.rs",
            "pub mod direct;\npub mod history;\npub mod tabs;\n",
        ),
        ("crates/host/src/tabs.rs", "pub use term::tabs::*;\n"),
        (
            "crates/host/src/history.rs",
            "pub use term::history::version;\n",
        ),
        (
            "crates/host/src/direct.rs",
            "pub struct Client;\n\nimpl Client {\n    pub fn ready(&self) -> u32 {\n        3\n    }\n}\n\npub trait Greets {}\n\npub fn ping() -> u32 {\n    4\n}\n",
        ),
        (
            "crates/shell/src/lib.rs",
            "pub mod alias;\npub mod facade_path;\npub mod full_path;\npub mod full_trait;\npub mod glob;\npub mod named;\npub mod renamed;\npub mod shadow;\npub mod variable;\n",
        ),
        (
            "crates/shell/src/named.rs",
            "use host::tabs::{Tab, open_tab};\n\npub fn run(_tab: Tab) -> u32 {\n    open_tab()\n}\n",
        ),
        (
            "crates/shell/src/glob.rs",
            "use host::tabs::*;\n\npub fn make() -> Tab {\n    Tab::fresh()\n}\n",
        ),
        (
            "crates/shell/src/renamed.rs",
            "use host::history::version;\n\npub fn show() -> u32 {\n    version()\n}\n",
        ),
        (
            "crates/shell/src/full_path.rs",
            "pub fn go() -> u32 {\n    host::direct::ping()\n}\n",
        ),
        (
            "crates/shell/src/facade_path.rs",
            "pub fn jump() -> u32 {\n    host::tabs::open_tab()\n}\n",
        ),
        (
            "crates/shell/src/full_trait.rs",
            "pub struct Guest;\n\nimpl host::direct::Greets for Guest {}\n",
        ),
        // A variable and an alias with the name of a crate are not that crate.
        (
            "crates/shell/src/variable.rs",
            "use host::direct::Client;\n\npub fn wait(term: &Client) -> u32 {\n    term.ready()\n}\n",
        ),
        (
            "crates/shell/src/alias.rs",
            "use host::direct as term;\n\npub fn call() -> u32 {\n    term::ready()\n}\n",
        ),
        // A module of `shell` with the name of a crate hides it, declared here or by a glob.
        (
            "crates/shell/src/shadow/mod.rs",
            "pub mod inherited;\npub mod term;\n\npub fn local() -> u32 {\n    term::ready()\n}\n",
        ),
        (
            "crates/shell/src/shadow/inherited.rs",
            "use super::*;\n\npub fn again() -> u32 {\n    term::ready()\n}\n",
        ),
        (
            "crates/shell/src/shadow/term.rs",
            "pub fn ready() -> u32 {\n    5\n}\n",
        ),
        (
            "crates/left/src/lib.rs",
            "use right::right_side;\n\npub fn left_side() -> u32 {\n    right_side()\n}\n",
        ),
        (
            "crates/right/src/lib.rs",
            "pub fn right_side() -> u32 {\n    left::left_side()\n}\n",
        ),
    ] {
        write(root, path, text);
    }
}

/// What a file names is its dependency: the facade it imports or the path it writes, never what
/// stands behind them (`N269`, `F28-Q130`).
fn assert_files_depend_on_what_they_name(graph: &ProjectGraph) {
    let parts_of = |file: &str| {
        let source = format!("crates/shell/src/{file}.rs");
        assert!(graph.files.contains_key(&source), "{source} was not read");
        graph
            .edges
            .iter()
            .filter(|(from, _)| *from == source)
            .map(|(_, to)| graph.files[to].part.as_str())
            .filter(|part| *part != "shell")
            .collect::<BTreeSet<_>>()
    };
    for file in [
        "named",
        "glob",
        "renamed",
        "full_path",
        "facade_path",
        "full_trait",
        "variable",
        "alias",
    ] {
        assert_eq!(parts_of(file), BTreeSet::from(["host"]), "{file}.rs");
    }
    for file in ["shadow/mod", "shadow/inherited"] {
        assert_eq!(parts_of(file), BTreeSet::new(), "{file}.rs");
    }
    let count = |from: &str, to: &str| {
        graph
            .evaluate(&FactCitationV1::NoDependency {
                scope: GraphScope::Parts,
                from: from.into(),
                to: to.into(),
            })
            .unwrap()
            .exceptions
            .len()
    };
    assert_eq!(count("shell", "term"), 0);
    assert_eq!(count("shell", "host"), 8);
    assert_eq!(count("host", "term"), 2);
    // A circle that needs the full path to close is still a circle, and the only one.
    assert_eq!(graph.cycles(GraphScope::Parts), [["left", "right"]]);
}

#[test]
fn the_portrait_graph_stops_at_a_facade_and_counts_a_full_path() {
    let workspace = workspace_with(facade_files);
    assert_files_depend_on_what_they_name(&workspace.graph());
}

#[test]
fn the_read_only_graph_counts_the_same_dependencies_as_the_portrait() {
    let workspace = workspace_with(facade_files);
    let observed = crate::persistence_service::brownfield_resolution::observed_graph(
        &workspace.root,
        &workspace.project,
        crate::orchestration::CollectionBudget::default(),
    )
    .unwrap();
    assert_files_depend_on_what_they_name(&observed);
    assert_eq!(observed.edges, workspace.graph().edges);
}
