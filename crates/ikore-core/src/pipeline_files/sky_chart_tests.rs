#![allow(
    clippy::unwrap_used,
    reason = "Sky chart tests build an index and read the selection."
)]

use std::path::PathBuf;
use std::sync::Arc;

use ikore_sky::observatory::{
    StarAuthor, StarMetadataRecord, load_observatory_snapshot, render_star_metadata_file,
};
use serde_json::{Value, json};

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_defaults::SKY_CHART;
use crate::persistence_service::pipeline_engine::NodeClaim;
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};

const ORDER: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const SHIPPING: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F";
const TAX: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0G";
const TOTAL_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R2A";
const VAT_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R2B";

const ORDER_PYTHON: &str =
    include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.py");
const RATE_PYTHON: &str = "def shipping_rate(weight):\n    return weight * 3\n\n\ndef free_shipping_threshold():\n    return 5000 + 0\n";
const VAT_PYTHON: &str = "def vat_amount(amount):\n    return amount * 21 // 100\n";

struct Repo {
    root: PathBuf,
    service: PersistenceService,
    project: String,
    app: Arc<SkyApp>,
    _dir: tempfile::TempDir,
}

fn note(id: &str, title: &str, region: &str, stars: &str, extra: &str) -> String {
    format!(
        "---\ntype: component\nid: {id}\ntitle: {title}\nregion: {region}\n---\n## Purpose\n\n{title} of the shop.\n{extra}\n## Stars\n\n{stars}\n\n## Human notes\n\nNone yet.\n"
    )
}

/// `src/billing` (one symbol charted, a Line to shipping), `src/shipping` (nothing charted)
/// and `src/tax` (everything charted).
fn setup() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let observatory = root.join("observatory");
    for folder in ["src/billing", "src/shipping", "src/tax"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    for folder in ["billing", "shipping", "tax", ".sky/stars"] {
        std::fs::create_dir_all(observatory.join(folder)).unwrap();
    }
    std::fs::write(root.join("src/billing/order.py"), ORDER_PYTHON).unwrap();
    std::fs::write(root.join("src/shipping/rate.py"), RATE_PYTHON).unwrap();
    std::fs::write(root.join("src/tax/vat.py"), VAT_PYTHON).unwrap();
    std::fs::write(observatory.join("sky.toml"), "format_version = 1\n").unwrap();
    std::fs::write(
        observatory.join("billing/order.md"),
        note(
            ORDER,
            "Order billing",
            "src/billing",
            &format!(
                "> [!star] {TOTAL_STAR} · behavior\n> Shipping is added to the subtotal of an order.\n> coordinates: `src/billing/order.py` · symbol: `billing.order.Order.total` · fp: `return subtotal + shipping`"
            ),
            "\ncontracts:: [[shipping/rates]]\n",
        ),
    )
    .unwrap();
    std::fs::write(
        observatory.join("shipping/rates.md"),
        note(SHIPPING, "Shipping rates", "src/shipping", "", ""),
    )
    .unwrap();
    std::fs::write(
        observatory.join("tax/vat.md"),
        note(
            TAX,
            "Value added tax",
            "src/tax",
            &format!(
                "> [!star] {VAT_STAR} · behavior\n> The tax is a fixed share of the amount.\n> coordinates: `src/tax/vat.py` · symbol: `tax.vat.vat_amount` · fp: `return amount * 21 // 100`"
            ),
            "",
        ),
    )
    .unwrap();
    let snapshot = load_observatory_snapshot(&root).unwrap();
    for constellation in &snapshot.constellations {
        for star in &constellation.stars {
            std::fs::write(
                observatory.join(format!(".sky/stars/{}.md", star.id.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: star.id.clone(),
                    constellation_id: constellation.id.clone(),
                    base: star.base.clone(),
                    author: StarAuthor::Agent,
                    origin_pulse: None,
                    last_pulse: None,
                }),
            )
            .unwrap();
        }
    }
    let service = PersistenceService::initialize(dir.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: Some("Chart".to_owned()),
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
    let app = Arc::new(SkyApp::new_with(service.database_path(), None, false));
    app.attach_persistence(service.clone());
    install_sky_app_for_tests(service.database_path(), app.clone());
    Repo {
        _dir: dir,
        root,
        service,
        project,
        app,
    }
}

impl Repo {
    fn index(&self) {
        self.app.ensure_project(&self.project, &self.root).unwrap();
    }

    fn consent(&self, consent: bool) {
        self.service
            .set_brownfield_onboarding_consent(&self.project, consent)
            .unwrap();
    }

    fn limit(&self, k: u32) {
        let db = self.service.connection().unwrap();
        PersistenceService::upsert_runtime_setting(&db, MAX_SYMBOLS_SETTING, &k.to_string())
            .unwrap();
    }

    fn after_pulsation(&self, paths: &[&str]) -> ChartStart {
        self.service
            .start_sky_chart(
                &self.project,
                ChartOrigin::Pulsation {
                    pulsation_id: "pulse".into(),
                    event_id: uuid::Uuid::new_v4().to_string(),
                    touched_paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                },
            )
            .unwrap()
    }

    /// Executions and agent runs of the chart: a skip leaves none, so no model was called.
    fn model_calls(&self) -> (i64, i64) {
        let db = self.service.connection().unwrap();
        let executions = db
            .query_row(
                "SELECT count(*) FROM pipeline_executions WHERE pipeline_id=?1",
                [SKY_CHART],
                |row| row.get(0),
            )
            .unwrap();
        let runs = db
            .query_row(
                "SELECT count(*) FROM pipeline_node_runs n JOIN pipeline_executions e
                    ON e.id=n.execution_id WHERE e.pipeline_id=?1 AND n.status <> 'waiting'",
                [SKY_CHART],
                |row| row.get(0),
            )
            .unwrap();
        (executions, runs)
    }

    fn claim(&self) -> NodeClaim {
        self.service.claim_next_pipeline_node().unwrap().unwrap()
    }

    fn propose(&self, claim: &NodeClaim, call: &str, items: Value) -> Value {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let grant = claim.agent.permissions.sky.clone().unwrap();
        let step = self
            .app
            .prepare_pipeline_context(&self.project, &self.root, &key, &grant, None)
            .unwrap();
        self.app.open_pipeline_step(&step, None).unwrap();
        ikore_sky::tools::dispatch_api_tool_call(
            self.app.transport().tools(),
            &step.transport.context,
            &step.transport.policy,
            call,
            "propose_stars",
            &json!({ "items": items }),
        )
        .unwrap()
    }

    fn finish(&self, claim: &NodeClaim, answer: NodeAnswer) {
        self.service
            .finish_pipeline_node(claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }
}

fn new_star(constellation: &str, path: &str, symbol: &str, fp: &str, text: &str) -> Value {
    json!({
        "op": "upsert",
        "key": format!("{path}#{symbol}"),
        "constellation": constellation,
        "heading": "Stars",
        "kind": "behavior",
        "text": text,
        "coordinates": {"kind": "concrete", "path": path, "symbol": symbol, "fp": fp},
        "also": [],
        "lines": [],
        "id": null,
        "base": null,
    })
}

fn started(start: ChartStart) -> String {
    match start {
        ChartStart::Started { execution_id, .. } => execution_id,
        ChartStart::Skipped { reason } => panic!("skipped: {reason}"),
    }
}

fn skipped(start: ChartStart) -> String {
    match start {
        ChartStart::Skipped { reason } => reason,
        ChartStart::Started { .. } => panic!("the chart started"),
    }
}

#[test]
fn without_consent_or_an_index_or_after_revoking_it_the_chart_ends_before_any_model_call() {
    let repo = setup();
    repo.index();
    assert!(skipped(repo.service.request_sky_chart(&repo.project).unwrap()).contains("consent"));
    repo.consent(true);
    repo.consent(false);
    assert!(
        skipped(repo.after_pulsation(&["src/shipping/rate.py"])).contains("consent"),
        "a revoked consent is no consent"
    );
    assert_eq!(repo.model_calls(), (0, 0));
    // No index yet: nothing to read, nothing to call.
    let fresh = setup();
    fresh.consent(true);
    assert!(skipped(fresh.service.request_sky_chart(&fresh.project).unwrap()).contains("index"));
    assert_eq!(fresh.model_calls(), (0, 0));
    let events = fresh
        .service
        .default_pipeline_events(&fresh.project, SKY_CHART)
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].outcome,
        crate::persistence_service::DefaultEventOutcome::Skipped
    );
}

#[test]
fn a_region_already_charted_ends_with_zero_model_calls() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    let reason = skipped(repo.after_pulsation(&["src/tax/vat.py"]));
    assert!(reason.contains("already has a Star"), "{reason}");
    assert_eq!(repo.model_calls(), (0, 0));
}

#[test]
fn the_pulsation_charts_its_region_first_then_its_neighbours_and_records_k_and_why() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(64);
    let execution = started(repo.after_pulsation(&["src/billing/order.py"]));
    let selection = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap();
    assert_eq!(selection.origin, "pulsation");
    let eligible = usize::try_from(selection.eligible).unwrap();
    assert_eq!(
        selection.symbols.len(),
        eligible,
        "64 fits every eligible symbol"
    );
    assert!(
        selection
            .justification
            .contains(&format!("K = {eligible} of {eligible}")),
        "{}",
        selection.justification
    );
    let regions: Vec<&str> = selection
        .symbols
        .iter()
        .map(|symbol| symbol.region.as_str())
        .collect();
    // The pulsation's Region first, its neighbour next, never the unrelated tax Region.
    let first_shipping = regions
        .iter()
        .position(|region| *region == "src/shipping")
        .expect("the neighbour one Line away is charted too");
    assert!(first_shipping > 0, "the pulsation's own Region comes first");
    assert!(
        regions[..first_shipping]
            .iter()
            .all(|region| *region == "src/billing")
    );
    assert!(
        regions[first_shipping..]
            .iter()
            .all(|region| *region == "src/shipping")
    );
    assert!(
        selection
            .symbols
            .iter()
            .all(|symbol| symbol.locator != "billing.order.Order.total"),
        "a symbol with a Star is not chosen"
    );
    // A second request while it runs starts nothing.
    assert!(skipped(repo.service.request_sky_chart(&repo.project).unwrap()).contains("running"));
    assert_eq!(repo.model_calls().0, 1);
}

#[test]
fn the_charter_describes_only_its_symbols_and_the_host_publishes_them() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(1);
    let execution = started(repo.after_pulsation(&["src/shipping/rate.py"]));
    let symbol = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap()
        .symbols
        .remove(0);
    assert_eq!(symbol.region, "src/shipping");
    let claim = repo.claim();
    let context = repo.service.node_context(&claim).unwrap();
    assert!(context.user.contains(&symbol.locator));
    assert!(context.user.contains("Constellations of this Region"));
    let fp = if symbol.locator.ends_with("free_shipping_threshold") {
        "return 5000 + 0"
    } else {
        "return weight * 3"
    };
    let reply = repo.propose(
        &claim,
        "c1",
        json!([
            new_star(
                SHIPPING,
                &symbol.path,
                &symbol.locator,
                fp,
                "Shipping uses this rule for every order."
            ),
            new_star(
                ORDER,
                "src/billing/order.py",
                "billing.order.outer",
                "return inner()",
                "A symbol nobody asked for."
            ),
        ]),
    );
    assert_eq!(reply["accepted"].as_array().unwrap().len(), 2, "{reply}");
    let answer = repo
        .service
        .sky_chart_settle(&claim, "Charted.".into(), None);
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    repo.finish(&claim, answer);
    let rates = std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md")).unwrap();
    assert!(rates.contains("Shipping uses this rule for every order."));
    let order = std::fs::read_to_string(repo.root.join("observatory/billing/order.md")).unwrap();
    assert!(
        !order.contains("A symbol nobody asked for."),
        "only the chosen symbols"
    );
}

#[test]
fn a_symbol_left_out_goes_back_and_a_consent_revoked_between_rounds_publishes_nothing() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(2);
    let execution = started(repo.after_pulsation(&["src/shipping/rate.py"]));
    let symbols = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap()
        .symbols;
    assert_eq!(symbols.len(), 2);
    let claim = repo.claim();
    let first = &symbols[0];
    let fp = if first.locator.ends_with("free_shipping_threshold") {
        "return 5000 + 0"
    } else {
        "return weight * 3"
    };
    repo.propose(
        &claim,
        "c1",
        json!([new_star(
            SHIPPING,
            &first.path,
            &first.locator,
            fp,
            "The first rule of shipping."
        )]),
    );
    let answer = repo.service.sky_chart_settle(&claim, "Half.".into(), None);
    let NodeAnswer::Rejected { digest, .. } = &answer else {
        panic!("the other symbol goes back");
    };
    assert_eq!(digest.failed_tests.len(), 1);
    assert_eq!(
        digest.failed_tests[0].name,
        format!("{}#{}", symbols[1].path, symbols[1].locator)
    );
    repo.finish(&claim, answer);

    // The developer revokes the consent while the agent works on the round.
    let claim = repo.claim();
    repo.consent(false);
    let answer = repo.service.sky_chart_settle(&claim, "Done.".into(), None);
    let NodeAnswer::Failed { error, .. } = &answer else {
        panic!("a revoked consent stops the chart");
    };
    assert!(error.contains("revoked"));
    repo.finish(&claim, answer);
    let rates = std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md")).unwrap();
    assert!(
        !rates.contains("The first rule of shipping."),
        "nothing was published"
    );
}

#[test]
fn a_commit_after_the_selection_is_judged_against_the_code_as_it_is_now() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(1);
    let execution = started(repo.after_pulsation(&["src/shipping/rate.py"]));
    let symbol = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap()
        .symbols
        .remove(0);
    // The code changes after the host chose the symbol: the literal the agent saw is gone.
    std::fs::write(
        repo.root.join("src/shipping/rate.py"),
        "def shipping_rate(weight):\n    return weight * 4\n\n\ndef free_shipping_threshold():\n    return 7000 + 0\n",
    )
    .unwrap();
    let claim = repo.claim();
    let old_fp = if symbol.locator.ends_with("free_shipping_threshold") {
        "return 5000 + 0"
    } else {
        "return weight * 3"
    };
    let reply = repo.propose(
        &claim,
        "c1",
        json!([new_star(
            SHIPPING,
            &symbol.path,
            &symbol.locator,
            old_fp,
            "A rule from old code."
        )]),
    );
    assert_eq!(reply["rejected"].as_array().unwrap().len(), 1, "{reply}");
    let answer = repo.service.sky_chart_settle(&claim, "Done.".into(), None);
    assert!(
        matches!(answer, NodeAnswer::Rejected { .. }),
        "the symbol goes back"
    );
}

#[test]
fn the_chart_is_background_work_that_waits_at_the_quota_cap() {
    struct Cap;
    impl crate::host::admission::QuotaAdmissionHook for Cap {
        fn check_quota(
            &self,
            _project_id: &str,
            _execution_id: &str,
            priority: crate::host::admission::AdmissionPriority,
            _backend: Option<crate::terminals::CliBackend>,
            _limit_percent: u8,
        ) -> crate::host::admission::QuotaAdmissionOutcome {
            use crate::host::admission::{AdmissionPriority, QuotaAdmissionOutcome, WaitReason};
            if priority == AdmissionPriority::Background {
                QuotaAdmissionOutcome::Wait(WaitReason::QuotaLimit {
                    account: "Primary".into(),
                    used_percent: 95,
                })
            } else {
                QuotaAdmissionOutcome::Allow
            }
        }
    }
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.service.set_quota_admission_hook(Some(Arc::new(Cap)));
    started(repo.after_pulsation(&["src/shipping/rate.py"]));
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_none());
    assert_eq!(repo.model_calls(), (1, 0), "queued, no agent ran");
}

#[test]
fn a_finished_pulsation_asks_for_a_chart_only_in_a_consenting_project() {
    use crate::persistence_service::{Pulsation, PulsationStatus};
    use ikore_contracts::stages::PulsationStage;
    let repo = setup();
    repo.index();
    let pulsation = Pulsation {
        terminal_reason: None,
        id: "pulse-1".into(),
        project_id: repo.project.clone(),
        feature_name: "Feature".into(),
        stage: PulsationStage::Integrator,
        status: PulsationStatus::Checkpoint,
        created_at: "now".into(),
        updated_at: "now".into(),
    };
    let outbox = |repo: &Repo| -> i64 {
        repo.service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM pipeline_trigger_outbox", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let record = |repo: &Repo| {
        let db = repo.service.connection().unwrap();
        crate::persistence_service::custom_pipeline_triggers::record_pipeline_trigger(
            &db,
            &pulsation,
            PulsationStatus::Done,
            PulsationStage::Integrator,
            2,
            "now",
        )
        .unwrap();
    };
    repo.service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO pulsations(id, project_id, feature_name, status, stage, queue_sequence,
                 created_at, updated_at)
             VALUES('pulse-1', ?1, 'Feature', 'checkpoint', 'Integrator', 1, 'now', 'now')",
            [&repo.project],
        )
        .unwrap();
    // Without consent nothing listens: the pulsation's transition records nothing.
    record(&repo);
    assert_eq!(outbox(&repo), 0);
    repo.consent(true);
    record(&repo);
    assert_eq!(outbox(&repo), 1);
    repo.service
        .connection()
        .unwrap()
        .execute("UPDATE pulsations SET status='done' WHERE id='pulse-1'", [])
        .unwrap();
    // The dispatcher hands the chart the files the pulsation published: none here, so it ends
    // at zero tokens with the Region's reason.
    repo.service.dispatch_pipeline_triggers().unwrap();
    let events = repo
        .service
        .default_pipeline_events(&repo.project, SKY_CHART)
        .unwrap();
    assert_eq!(events.len(), 1);
    assert!(
        events[0].reason.contains("pulsation's Regions"),
        "{}",
        events[0].reason
    );
    assert_eq!(repo.model_calls(), (0, 0));
}

#[test]
fn the_chart_reads_the_files_a_pulsation_published_from_its_trigger_payload() {
    let chart = PendingChart::from_payload(
        "project",
        "pulse",
        "event",
        r#"{"kind":"default_event","files":[{"path":"src/shipping/rate.py","sha256":"x"},{"path":"src/tax/vat.py"}]}"#,
    );
    assert_eq!(
        chart.touched_paths,
        ["src/shipping/rate.py", "src/tax/vat.py"]
    );
    assert!(
        PendingChart::from_payload("p", "q", "e", "not json")
            .touched_paths
            .is_empty()
    );
}

#[test]
fn a_stopped_chart_publishes_nothing_and_a_resumed_one_never_publishes_twice() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(1);
    let execution = started(repo.after_pulsation(&["src/shipping/rate.py"]));
    let symbol = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap()
        .symbols
        .remove(0);
    let fp = if symbol.locator.ends_with("free_shipping_threshold") {
        "return 5000 + 0"
    } else {
        "return weight * 3"
    };
    let claim = repo.claim();
    // Two keys for the same symbol: only one Star is published.
    let first = new_star(
        SHIPPING,
        &symbol.path,
        &symbol.locator,
        fp,
        "The first description.",
    );
    let mut second = new_star(
        SHIPPING,
        &symbol.path,
        &symbol.locator,
        fp,
        "A second description.",
    );
    second["key"] = json!("another-key");
    repo.propose(&claim, "c1", json!([first, second]));
    let answer = repo
        .service
        .sky_chart_settle(&claim, "Charted.".into(), None);
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    let rates =
        || std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md")).unwrap();
    let after_first = rates();
    assert_eq!(
        after_first.matches("description.").count(),
        1,
        "one Star per symbol: {after_first}"
    );
    // The app closes before the node is recorded; the resumed answer publishes nothing again.
    let again = repo
        .service
        .sky_chart_settle(&claim, "Charted.".into(), None);
    assert!(matches!(again, NodeAnswer::Answered { .. }));
    assert_eq!(rates(), after_first);
    repo.finish(&claim, again);

    // A chart stopped while its agent answered publishes nothing.
    let other = setup();
    other.index();
    other.consent(true);
    other.limit(1);
    started(other.after_pulsation(&["src/shipping/rate.py"]));
    let claim = other.claim();
    other.propose(
        &claim,
        "c1",
        json!([new_star(
            SHIPPING,
            &symbol.path,
            &symbol.locator,
            fp,
            "Stopped before publishing."
        )]),
    );
    other
        .service
        .stop_pipeline_execution(&claim.execution_id)
        .unwrap();
    let answer = other
        .service
        .sky_chart_settle(&claim, "Charted.".into(), None);
    assert!(matches!(answer, NodeAnswer::Failed { .. }));
    let rates = std::fs::read_to_string(other.root.join("observatory/shipping/rates.md")).unwrap();
    assert!(!rates.contains("Stopped before publishing."));
}

#[test]
fn a_symbol_the_charter_skips_with_a_reason_does_not_go_back() {
    let repo = setup();
    repo.index();
    repo.consent(true);
    repo.limit(2);
    let execution = started(repo.after_pulsation(&["src/shipping/rate.py"]));
    let symbols = repo
        .service
        .sky_chart_selection(&execution)
        .unwrap()
        .unwrap()
        .symbols;
    let claim = repo.claim();
    let raw: String = symbols
        .iter()
        .map(|symbol| {
            format!(
                "{}#{}: skipped: generated code\n",
                symbol.path, symbol.locator
            )
        })
        .collect();
    let answer = repo.service.sky_chart_settle(&claim, raw, None);
    assert!(
        matches!(answer, NodeAnswer::Answered { .. }),
        "no round for a skip"
    );
    repo.finish(&claim, answer);
    let reason: String = repo
        .service
        .connection()
        .unwrap()
        .query_row("SELECT reason FROM sky_chart_misses LIMIT 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(reason, "generated code");
}
