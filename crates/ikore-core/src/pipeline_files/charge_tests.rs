#![allow(
    clippy::unwrap_used,
    reason = "Charge tests drive a temporary repository, its Sky index and the charge by hand."
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ikore_sky::observatory::load_observatory_snapshot;
use serde_json::{Value, json};

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::{NodeAnswer, NodeClaim, agent_sky_key};
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};

const SHIPPING: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F";
const RATE: &str = "def shipping_rate(weight):\n    return weight * 3\n\n\ndef free_shipping_threshold():\n    return 5000 + 0\n\n\ndef handling_fee(order):\n    return order.items * 2\n";
const VAT: &str = "def vat_amount(amount):\n    return amount * 21 // 100\n";

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

struct Repo {
    _dir: tempfile::TempDir,
    data: PathBuf,
    root: PathBuf,
    service: PersistenceService,
    project: String,
    app: Arc<SkyApp>,
}

/// `src/shipping` with a Constellation and three symbols, `src/tax` with one symbol and none,
/// committed on `main`.
fn setup() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for folder in [
        "src/shipping",
        "src/tax",
        "observatory/shipping",
        "observatory/.sky/stars",
    ] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    std::fs::write(root.join("src/shipping/rate.py"), RATE).unwrap();
    std::fs::write(root.join("src/tax/vat.py"), VAT).unwrap();
    std::fs::write(root.join("README.md"), "# Shop\n").unwrap();
    std::fs::write(root.join("src/logo.py"), b"\x00\x01binary").unwrap();
    std::fs::write(root.join("observatory/sky.toml"), "format_version = 1\n").unwrap();
    std::fs::write(
        root.join("observatory/shipping/rates.md"),
        format!(
            "---\ntype: component\nid: {SHIPPING}\ntitle: Shipping rates\nregion: src/shipping\n---\n## Purpose\n\nShipping rates.\n\n## Stars\n\n\n## Human notes\n\nNone.\n"
        ),
    )
    .unwrap();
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
            name: Some("Charge".to_owned()),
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
    app.ensure_project(&project, &root).unwrap();
    Repo {
        _dir: dir,
        data,
        root,
        service,
        project,
        app,
    }
}

impl Repo {
    fn limit(&self, k: u32) {
        let db = self.service.connection().unwrap();
        PersistenceService::upsert_runtime_setting(
            &db,
            crate::persistence_service::sky_chart::MAX_SYMBOLS_SETTING,
            &k.to_string(),
        )
        .unwrap();
    }

    fn consent(&self) {
        self.service
            .set_brownfield_onboarding_consent(&self.project, true)
            .unwrap();
    }

    fn charge(&self) -> ProjectChargeView {
        self.service.project_charge(&self.project).unwrap().unwrap()
    }

    fn advance(&self) -> bool {
        let charge = self.charge();
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(self.service.advance_project_charge(&charge.id))
            .unwrap()
    }

    fn commits(&self) -> u32 {
        git(&self.root, &["rev-list", "--count", "HEAD"])
            .parse()
            .unwrap()
    }

    /// The Sky Charter's turn: one new Star per chosen symbol, in its Region's Constellation.
    fn answer_batch(&self) {
        let claim: NodeClaim = match self.service.claim_next_pipeline_node().unwrap() {
            Some(claim) => claim,
            None => {
                let charge = self.charge();
                let waits: Vec<_> = charge
                    .batches
                    .iter()
                    .map(|batch| self.service.admission_wait_reason(&batch.execution_id))
                    .collect();
                panic!("no node to claim: {charge:?} {waits:?}");
            }
        };
        let symbols = self
            .service
            .sky_chart_selection(&claim.execution_id)
            .unwrap()
            .unwrap()
            .symbols;
        let snapshot = load_observatory_snapshot(&self.root).unwrap();
        let items: Vec<Value> = symbols
            .iter()
            .map(|symbol| {
                let constellation = snapshot
                    .constellations
                    .iter()
                    .find(|constellation| constellation.region.as_deref() == Some(&symbol.region))
                    .map(|constellation| constellation.id.0.clone())
                    .unwrap_or_else(|| SHIPPING.to_owned());
                let code = std::fs::read_to_string(self.root.join(&symbol.path)).unwrap();
                let name = symbol.locator.rsplit('.').next().unwrap();
                let fp = code
                    .split(&format!("def {name}"))
                    .nth(1)
                    .and_then(|rest| rest.lines().find(|line| line.trim().starts_with("return ")))
                    .unwrap()
                    .trim()
                    .to_owned();
                json!({
                    "op": "upsert",
                    "key": format!("{}#{}", symbol.path, symbol.locator),
                    "constellation": constellation,
                    "heading": "Stars",
                    "kind": "behavior",
                    "text": format!("Charted {name} for the charge."),
                    "coordinates": {"kind": "concrete", "path": symbol.path, "symbol": symbol.locator, "fp": fp},
                    "also": [],
                    "lines": [],
                    "id": null,
                    "base": null,
                })
            })
            .collect();
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let grant = claim.agent.permissions.sky.clone().unwrap();
        let step = self
            .app
            .prepare_pipeline_context(&self.project, &self.root, &key, &grant, None)
            .unwrap();
        self.app.open_pipeline_step(&step, None).unwrap();
        let reply = ikore_sky::tools::dispatch_api_tool_call(
            self.app.transport().tools(),
            &step.transport.context,
            &step.transport.policy,
            "c1",
            "propose_stars",
            &json!({ "items": items }),
        )
        .unwrap();
        assert!(reply["rejected"].as_array().unwrap().is_empty(), "{reply}");
        let answer = self
            .service
            .sky_chart_settle(&claim, "Charted.".into(), None);
        assert!(matches!(answer, NodeAnswer::Answered { .. }));
        self.service
            .finish_pipeline_node(&claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }

    fn claim(&self) -> NodeClaim {
        self.service.claim_next_pipeline_node().unwrap().unwrap()
    }

    fn finish(&self, claim: &NodeClaim, answer: NodeAnswer) {
        assert!(matches!(answer, NodeAnswer::Answered { .. }));
        self.service
            .finish_pipeline_node(claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }

    /// Layer 3: the summarizer writes the Purpose of each module of its batch.
    fn answer_summary(&self) -> Vec<String> {
        use crate::persistence_service::project_portrait::SummaryItem;
        let claim = self.claim();
        assert_eq!(
            claim.pipeline_id,
            super::super::pipeline_defaults::SKY_SUMMARY
        );
        let items: Vec<SummaryItem> = serde_json::from_str(
            &self
                .service
                .connection()
                .unwrap()
                .query_row(
                    "SELECT items_json FROM project_charge_steps WHERE execution_id=?1",
                    [&claim.execution_id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
        )
        .unwrap();
        let context = self.service.sky_summary_context(&claim).unwrap().unwrap();
        assert!(context.contains("Charted vat_amount"), "{context}");
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let grant = claim.agent.permissions.sky.clone().unwrap();
        let step = self
            .app
            .prepare_pipeline_context(&self.project, &self.root, &key, &grant, None)
            .unwrap();
        self.app.open_pipeline_step(&step, None).unwrap();
        for (index, item) in items.iter().enumerate() {
            let call = |id: &str, tool: &str, arguments: Value| {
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
            let inspected = call(
                &format!("i{index}"),
                "propose_constellation",
                json!({"op": "inspect", "path": item.path, "heading": "Purpose"}),
            );
            call(
                &format!("s{index}"),
                "propose_constellation",
                json!({
                    "op": "set_prose",
                    "key": item.id,
                    "constellation": item.id,
                    "heading": "Purpose",
                    "sectionBase": inspected["sectionBase"],
                    "text": "This module computes the value added tax of an amount.",
                }),
            );
        }
        let answer = self
            .service
            .sky_summary_settle(&claim, "Summarized.".into(), None);
        self.finish(&claim, answer);
        items.into_iter().map(|item| item.path).collect()
    }

    /// Layer 4: the Teodolito writes the portrait and proposes nothing.
    fn answer_portrait(&self) {
        let claim = self.claim();
        assert_eq!(
            claim.pipeline_id,
            super::super::pipeline_defaults::ARCHITECTURE_PORTRAIT
        );
        let raw = json!({"map": {
            "system": "A small shop that computes shipping rates and taxes.",
            "parts": "The project is one part.",
            "modules": "Shipping computes rates; tax computes the value added tax.",
            "startHere": "Start with src/shipping/rate.py."
        }, "decisions": []});
        let answer = self
            .service
            .portrait_settle(&claim, format!("```json\n{raw}\n```"), None);
        self.finish(&claim, answer);
    }

    fn started(&self, outcome: ChargeStartOutcome) -> String {
        match outcome {
            ChargeStartOutcome::Started { charge_id, .. } => charge_id,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn without_consent_the_charge_reads_and_starts_nothing() {
    let repo = setup();
    let outcome = repo.service.load_the_rest(&repo.project, true).unwrap();
    assert!(matches!(outcome, ChargeStartOutcome::Refused { .. }));
    repo.service
        .set_brownfield_onboarding_choice(&repo.project, OnboardingChoice::DoNotMap, true)
        .unwrap();
    assert!(
        repo.service
            .project_charge(&repo.project)
            .unwrap()
            .is_none()
    );
    let executions: i64 = repo
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pipeline_executions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(executions, 0);
    // "Little by little" consents without a charge.
    repo.service
        .set_brownfield_onboarding_choice(&repo.project, OnboardingChoice::Gradual, true)
        .unwrap();
    assert!(
        repo.service
            .project_charge(&repo.project)
            .unwrap()
            .is_none()
    );
}

#[test]
fn off_the_main_branch_the_charge_warns_first_and_never_switches() {
    let repo = setup();
    git(&repo.root, &["switch", "-q", "-c", "feature"]);
    let outcome = repo
        .service
        .set_brownfield_onboarding_choice(&repo.project, OnboardingChoice::WholeProjectNow, false)
        .unwrap()
        .unwrap();
    assert_eq!(
        outcome,
        ChargeStartOutcome::NeedsBranchConfirmation {
            branch: "feature".into(),
            main: "main".into()
        }
    );
    assert!(
        repo.service
            .project_charge(&repo.project)
            .unwrap()
            .is_none()
    );
    // Sky indexed `main`; the developer accepts the warning on `feature` once Sky has it.
    repo.app.ensure_project(&repo.project, &repo.root).unwrap();
    let _ = repo.service.load_the_rest(&repo.project, true).unwrap();
    assert_eq!(git(&repo.root, &["branch", "--show-current"]), "feature");
}

#[test]
fn the_count_costs_no_tokens_and_lists_what_is_left_out() {
    let repo = setup();
    let counted = || repo.service.count_project_charge(&repo.project).unwrap();
    assert_eq!(counted(), None, "nothing is read without the consent");
    repo.consent();
    repo.limit(3);
    // The developer sees the count before anything starts (`N262`).
    let before = counted().unwrap();
    assert_eq!(before.counts.symbols_without_star, 4);
    assert!(
        repo.service
            .project_charge(&repo.project)
            .unwrap()
            .is_none()
    );
    let ChargeStartOutcome::Started { estimate, .. } =
        repo.service.load_the_rest(&repo.project, true).unwrap()
    else {
        panic!("the charge starts");
    };
    assert_eq!(estimate, before);
    let counts = &estimate.counts;
    assert_eq!(counts.eligible_files, 2, "rate.py and vat.py");
    assert_eq!(counts.public_symbols, 4);
    assert_eq!(counts.symbols_without_star, 4);
    assert_eq!(counts.regions, 2);
    assert_eq!(counts.batches, 2, "4 symbols, 3 per batch");
    assert_eq!(counts.passes, 1);
    let reasons: Vec<ExclusionReason> = counts.excluded.iter().map(|item| item.reason).collect();
    assert!(
        reasons.contains(&ExclusionReason::UnsupportedLanguage),
        "{counts:?}"
    );
    assert!(reasons.contains(&ExclusionReason::Binary), "{counts:?}");
    assert!(
        estimate.sample.is_none() && estimate.estimate.is_none(),
        "nothing measured yet"
    );
    let executions: i64 = repo
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pipeline_executions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(executions, 0, "the count runs no agent");
}

#[test]
fn more_than_two_thousand_files_take_several_passes() {
    let dir = tempfile::tempdir().unwrap();
    for index in 0..2_001 {
        std::fs::write(dir.path().join(format!("m{index}.py")), "x = 1\n").unwrap();
    }
    let (eligible, _) = count_files(dir.path());
    assert_eq!(eligible, 2_001);
    assert_eq!(eligible.div_ceil(MAX_FILES_PER_PASS), 2);
}

#[test]
fn a_project_with_nothing_to_chart_starts_no_charge() {
    let repo = setup();
    repo.consent();
    repo.limit(64);
    let charge = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    // One batch charts every symbol; Sky indexes them as documented.
    repo.advance();
    repo.answer_batch();
    repo.service.stop_project_charge(&charge).unwrap();
    let outcome = repo.service.load_the_rest(&repo.project, true).unwrap();
    assert!(
        matches!(outcome, ChargeStartOutcome::NothingToChart { .. }),
        "{outcome:?}"
    );
}

#[test]
fn stopping_after_the_sample_keeps_its_stars_locally_without_a_commit() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let before = repo.commits();
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    // Two sample batches, one symbol each.
    for _ in 0..2 {
        assert!(repo.advance(), "a sample batch starts");
        repo.answer_batch();
    }
    assert!(repo.advance(), "the second batch settles");
    repo.advance();
    let charge = repo.charge();
    assert_eq!(charge.state, ChargeState::AwaitingConfirmation);
    let sample = charge.estimate.sample.clone().unwrap();
    assert_eq!((sample.batches, sample.symbols), (2, 2));
    let rest = charge.estimate.estimate.clone().unwrap();
    assert_eq!(rest.remaining_symbols, 2);
    assert_eq!(rest.quota_percent, None);
    repo.service.stop_project_charge(&charge.id).unwrap();
    assert_eq!(
        repo.commits(),
        before,
        "no commit of a layer it did not finish"
    );
    let changed = git(&repo.root, &["status", "--porcelain", "--", "observatory"]);
    assert!(
        !changed.is_empty(),
        "the sample's Stars stay in observatory/"
    );
    let note = std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md")).unwrap();
    assert_eq!(note.matches("for the charge.").count(), 2);
}

#[test]
fn the_layers_commit_only_observatory_and_a_reopened_app_goes_on_without_repeating() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let before = repo.commits();
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    for _ in 0..2 {
        repo.advance();
        repo.answer_batch();
    }
    repo.advance();
    repo.advance();
    let charge = repo.charge();
    repo.service.confirm_project_charge(&charge.id).unwrap();
    // Layer 1: the tax Region gets its Constellation, and one commit.
    assert!(repo.advance());
    assert_eq!(repo.charge().state, ChargeState::Layer2);
    assert_eq!(repo.commits(), before + 1);
    assert!(
        load_observatory_snapshot(&repo.root)
            .unwrap()
            .constellations
            .iter()
            .any(|constellation| constellation.region.as_deref() == Some("src/tax"))
    );
    // Layer 2, first batch; then the app closes and opens again.
    repo.advance();
    repo.answer_batch();
    let reopened = PersistenceService::initialize(&repo.data).unwrap();
    let charged = |service: &PersistenceService| -> i64 {
        service
            .connection()
            .unwrap()
            .query_row("SELECT count(*) FROM project_charge_batches", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(charged(&reopened), 3);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let id = repo.charge().id;
    runtime
        .block_on(reopened.advance_project_charge(&id))
        .unwrap();
    runtime
        .block_on(reopened.advance_project_charge(&id))
        .unwrap();
    repo.answer_batch();
    runtime
        .block_on(reopened.advance_project_charge(&id))
        .unwrap();
    runtime
        .block_on(reopened.advance_project_charge(&id))
        .unwrap();
    let charge = repo.charge();
    // Layer 2 is committed and layer 3 began.
    assert_eq!(charge.state, ChargeState::Layer3, "{charge:?}");
    assert_eq!(
        charged(&reopened),
        4,
        "four symbols, four batches, none repeated"
    );
    // Two commits: the skeleton and the Stars, only observatory/, in the developer's name.
    assert_eq!(repo.commits(), before + 2);
    for layer in [1, 2] {
        let sha = charge.commits[layer - 1].commit_sha.clone().unwrap();
        let files = git(&repo.root, &["show", "--name-only", "--format=", &sha]);
        assert!(
            files.lines().all(|file| file.starts_with("observatory/")),
            "{files}"
        );
        assert_eq!(
            git(&repo.root, &["show", "-s", "--format=%an", &sha]),
            "Developer"
        );
    }
    let stars = std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md"))
        .unwrap()
        .matches("for the charge.")
        .count();
    assert_eq!(stars, 3, "each shipping symbol charted once");
    // Layer 3: the tax module, new and with Stars, gets its Purpose; the shipping module
    // already had one and is left alone.
    let summarized = repo.answer_summary();
    assert_eq!(summarized.len(), 1, "{summarized:?}");
    assert!(repo.advance());
    assert_eq!(repo.charge().state, ChargeState::Layer4);
    assert_eq!(repo.commits(), before + 3);
    let purpose = crate::persistence_service::project_portrait::section_text(
        &repo.root,
        &summarized[0],
        "Purpose",
    );
    assert!(purpose.contains("value added tax"), "{purpose}");
    // Layer 4: the portrait in the hub; a project in Python has no graph, and says so.
    assert!(repo.advance());
    repo.answer_portrait();
    assert!(repo.advance());
    let charge = repo.charge();
    assert_eq!(charge.state, ChargeState::Done, "{charge:?}");
    assert_eq!(repo.commits(), before + 4, "one commit per layer");
    let hub = std::fs::read_to_string(
        repo.root
            .join("observatory")
            .join(crate::persistence_service::project_portrait::HUB_PATH),
    )
    .unwrap();
    assert!(
        hub.contains(ikore_contracts::architecture::NOT_MEASURED),
        "{hub}"
    );
    for layer in [3, 4] {
        let sha = charge.commits[layer - 1].commit_sha.clone().unwrap();
        let files = git(&repo.root, &["show", "--name-only", "--format=", &sha]);
        assert!(
            files.lines().all(|file| file.starts_with("observatory/")),
            "{files}"
        );
    }
    assert!(git(&repo.root, &["status", "--porcelain", "--", "src"]).is_empty());
}

#[test]
fn between_batches_the_charge_yields_to_a_pulsation_and_stops_at_its_ceiling() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let charge = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    repo.service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO pulsations(id, project_id, feature_name, status, stage, queue_sequence,
                 created_at, updated_at)
             VALUES('pulse', ?1, 'Feature', 'running', 'Code', 1, 'now', 'now')",
            [&repo.project],
        )
        .unwrap();
    assert!(!repo.advance(), "the pulsation goes first");
    assert!(repo.charge().batches.is_empty());
    repo.service
        .connection()
        .unwrap()
        .execute("UPDATE pulsations SET status='done'", [])
        .unwrap();
    repo.service
        .set_project_charge_limits(&charge, false, Some(100))
        .unwrap();
    repo.advance();
    repo.answer_batch();
    // The CLI reported 250 tokens for the batch, past the ceiling of 100.
    let execution = repo.charge().batches[0].execution_id.clone();
    let db = repo.service.connection().unwrap();
    db.execute(
        "UPDATE pipeline_node_runs SET terminal_run_id='run-1' WHERE execution_id=?1",
        [&execution],
    )
    .unwrap();
    db.execute(
        "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id, transport,
             provider_id, total_tokens, quality, started_at, updated_at)
         VALUES('terminal_run', 'run-1', 'turn', ?1, 'cli', 'claude', 250, 'complete', 'now', 'now')",
        [&repo.project],
    )
    .unwrap();
    drop(db);
    repo.advance();
    assert_eq!(repo.charge().batches.len(), 1, "no batch past the ceiling");
    assert_eq!(repo.charge().batches[0].tokens, Some(250));
    let view = repo.charge();
    assert!(view.paused);
    assert!(view.pause_reason.unwrap().contains("ceiling"));
}

#[test]
fn a_checkout_on_another_branch_pauses_the_charge() {
    let repo = setup();
    repo.consent();
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    git(&repo.root, &["switch", "-q", "-c", "elsewhere"]);
    assert!(!repo.advance());
    let view = repo.charge();
    assert!(view.paused);
    assert!(view.pause_reason.unwrap().contains("Check out `main`"));
    assert_eq!(git(&repo.root, &["branch", "--show-current"]), "elsewhere");
}

#[test]
fn a_project_smaller_than_two_batches_samples_once() {
    let repo = setup();
    repo.consent();
    repo.limit(64);
    let charge = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    assert!(repo.advance());
    repo.answer_batch();
    repo.advance();
    let view = repo.charge();
    assert_eq!(view.state, ChargeState::AwaitingConfirmation);
    assert_eq!(view.batches.len(), 1, "one batch covers the project");
    assert_eq!(view.estimate.estimate.unwrap().remaining_symbols, 0);
    let _ = charge;
}

struct QuotaCap;

impl crate::host::admission::QuotaAdmissionHook for QuotaCap {
    fn check_quota(
        &self,
        _project_id: &str,
        execution_id: &str,
        priority: crate::host::admission::AdmissionPriority,
        _backend: Option<crate::terminals::CliBackend>,
        _limit_percent: u8,
    ) -> crate::host::admission::QuotaAdmissionOutcome {
        use crate::host::admission::{AdmissionPriority, QuotaAdmissionOutcome, WaitReason};
        let _ = execution_id;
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

#[test]
fn a_charge_a_person_started_is_still_background_work_at_the_quota_cap() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let charge = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    repo.service
        .set_quota_admission_hook(Some(std::sync::Arc::new(QuotaCap)));
    assert!(repo.advance(), "the batch is queued");
    assert!(
        repo.service.claim_next_pipeline_node().unwrap().is_none(),
        "it waits at the cap (`N263`)"
    );
    // The developer lets this charge pass the cap: the next batch pins it.
    repo.service.stop_project_charge(&charge).unwrap();
    let charge = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    repo.service
        .set_project_charge_limits(&charge, true, None)
        .unwrap();
    repo.advance();
    let execution = repo.charge().batches[0].execution_id.clone();
    let pinned: bool = repo
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT json_extract(definition_json, '$.mayExceedQuota') FROM pipeline_executions
              WHERE id=?1",
            [&execution],
            |row| row.get(0),
        )
        .unwrap();
    assert!(pinned);
}

/// Runs the sample to its end: two batches, then the charge waits for the developer.
fn sample(repo: &Repo) {
    for _ in 0..2 {
        repo.advance();
        repo.answer_batch();
    }
    repo.advance();
    assert_eq!(repo.charge().state, ChargeState::AwaitingConfirmation);
}

#[test]
fn a_stopped_charge_never_comes_back_nor_commits_and_starts_no_batch() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let id = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    sample(&repo);
    let before = repo.commits();
    repo.service.confirm_project_charge(&id).unwrap();
    repo.service.stop_project_charge(&id).unwrap();
    // The lane's step after the stop: no skeleton, no commit, no batch.
    repo.advance();
    let charge = repo.charge();
    assert_eq!(charge.state, ChargeState::Stopped);
    assert_eq!(repo.commits(), before);
    assert_eq!(charge.batches.len(), 2);
    assert!(repo.service.confirm_project_charge(&id).is_err());
    // A batch asked for after the stop is refused inside its own start.
    let started = repo
        .service
        .start_sky_chart(
            &repo.project,
            crate::persistence_service::sky_chart::ChartOrigin::Charge {
                charge_id: id.clone(),
                may_exceed_quota: false,
                choice: crate::persistence_service::pipeline_defaults::DefaultAgentChoice {
                    backend: "claude".into(),
                    model: "haiku".into(),
                },
            },
        )
        .unwrap();
    assert!(matches!(
        started,
        crate::persistence_service::sky_chart::ChartStart::Skipped { .. }
    ));
    let executions: i64 = repo
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_executions WHERE status IN ('queued','running')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(executions, 0);
}

#[test]
fn a_layer_commits_only_what_the_charge_wrote() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let id = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    sample(&repo);
    // The developer's own draft in observatory/ is not the charge's.
    std::fs::write(repo.root.join("observatory/drafts.txt"), "my notes\n").unwrap();
    repo.service.confirm_project_charge(&id).unwrap();
    repo.advance();
    let charge = repo.charge();
    let sha = charge.commits[0].commit_sha.clone().unwrap();
    let files = git(&repo.root, &["show", "--name-only", "--format=", &sha]);
    assert!(!files.contains("drafts.txt"), "{files}");
    assert!(
        files.contains("observatory/components/src-tax.md"),
        "{files}"
    );
    assert!(
        git(
            &repo.root,
            &["status", "--porcelain", "--", "observatory/drafts.txt"]
        )
        .starts_with("??")
    );
    assert!(
        git(&repo.root, &["log", "-1", "--format=%B", &sha])
            .contains(&format!("Ikore-Charge: {id} layer 1"))
    );
}

#[test]
fn the_ceiling_never_holds_steps_that_cost_no_tokens() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let id = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    sample(&repo);
    repo.service
        .connection()
        .unwrap()
        .execute("UPDATE project_charge_batches SET tokens=500", [])
        .unwrap();
    repo.service
        .set_project_charge_limits(&id, false, Some(100))
        .unwrap();
    repo.service.confirm_project_charge(&id).unwrap();
    // Layer 1 costs no tokens: it runs and commits despite the ceiling.
    repo.advance();
    assert_eq!(repo.charge().state, ChargeState::Layer2);
    assert_eq!(repo.charge().commits.len(), 1);
    // The next batch would spend tokens: the charge pauses there.
    repo.advance();
    let view = repo.charge();
    assert!(view.paused && view.pause_reason.unwrap().contains("ceiling"));
    assert_eq!(view.batches.len(), 2);
    assert!(
        repo.service
            .set_project_charge_limits(&id, false, Some(0))
            .is_err()
    );
}

#[test]
fn a_sample_estimates_only_from_batches_that_completed() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    // The first batch fails; one failure does not pause, and it is retried.
    repo.advance();
    let claim = repo.service.claim_next_pipeline_node().unwrap().unwrap();
    repo.service
        .finish_pipeline_node(
            &claim,
            NodeAnswer::Failed {
                error: "The CLI exited.".into(),
                terminal_run_id: None,
            },
            false,
        )
        .unwrap();
    repo.service.disk_finished(&claim.slot_token).unwrap();
    repo.advance();
    assert!(!repo.charge().paused);
    repo.answer_batch();
    repo.advance();
    repo.answer_batch();
    repo.advance();
    let charge = repo.charge();
    assert_eq!(charge.state, ChargeState::AwaitingConfirmation);
    let sample = charge.estimate.sample.unwrap();
    assert_eq!(sample.batches, 2, "only the completed ones");
    assert_eq!(charge.batches.len(), 3);
}

#[test]
fn a_pause_for_the_checkout_clears_itself_when_the_branch_is_back() {
    let repo = setup();
    repo.consent();
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    git(&repo.root, &["switch", "-q", "-c", "elsewhere"]);
    repo.advance();
    assert!(repo.charge().paused);
    git(&repo.root, &["switch", "-q", "main"]);
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(repo.service.advance_project_charges())
        .unwrap();
    let view = repo.charge();
    assert!(!view.paused);
    assert_eq!(view.batches.len(), 1, "it went on with its next batch");
}

#[test]
fn a_detached_checkout_starts_no_charge() {
    let repo = setup();
    repo.consent();
    let head = git(&repo.root, &["rev-parse", "HEAD"]);
    git(&repo.root, &["switch", "-q", "--detach", &head]);
    let outcome = repo.service.load_the_rest(&repo.project, true).unwrap();
    assert!(matches!(outcome, ChargeStartOutcome::Refused { reason } if reason.contains("branch")));
}

#[test]
fn declining_the_branch_warning_grants_nothing() {
    let repo = setup();
    git(&repo.root, &["switch", "-q", "-c", "feature"]);
    let outcome = repo
        .service
        .set_brownfield_onboarding_choice(&repo.project, OnboardingChoice::WholeProjectNow, false)
        .unwrap();
    assert!(matches!(
        outcome,
        Some(ChargeStartOutcome::NeedsBranchConfirmation { .. })
    ));
    let consent = crate::persistence_service::sky_chart::consented_in(
        &repo.service.connection().unwrap(),
        &repo.project,
    )
    .unwrap();
    assert!(!consent, "the consent waits for the warning's answer");
}

#[test]
fn a_stop_that_lands_while_a_layer_runs_keeps_the_charge_stopped_and_commits_nothing() {
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let id = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    sample(&repo);
    repo.service.confirm_project_charge(&id).unwrap();
    let before = repo.commits();
    // The lane read the charge in layer 1; the developer stops it before the layer finishes.
    let read = charge_row(&repo.service.connection().unwrap(), &id)
        .unwrap()
        .unwrap();
    repo.service.stop_project_charge(&id).unwrap();
    let moved = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(repo.service.skeleton_step(&read, &repo.root))
        .unwrap();
    assert!(!moved);
    assert_eq!(repo.charge().state, ChargeState::Stopped);
    assert_eq!(repo.commits(), before);
    assert!(repo.charge().commits.is_empty());
}

/// Plays the charge to `until`: the lane's step, and each agent's turn when its step waits for
/// it.
fn drive(repo: &Repo, until: ChargeState) {
    for _ in 0..80 {
        let charge = repo.charge();
        if charge.state == until {
            return;
        }
        assert!(!charge.paused, "{charge:?}");
        let waiting = charge
            .batches
            .iter()
            .filter(|batch| batch.state == "running")
            .find(|batch| {
                let status: String = repo
                    .service
                    .connection()
                    .unwrap()
                    .query_row(
                        "SELECT status FROM pipeline_executions WHERE id=?1",
                        [&batch.execution_id],
                        |row| row.get(0),
                    )
                    .unwrap();
                matches!(status.as_str(), "queued" | "running")
            })
            .map(|batch| batch.phase.clone());
        match waiting.as_deref() {
            Some("sample" | "layer_2") => repo.answer_batch(),
            Some("layer_3") => {
                repo.answer_summary();
            }
            Some(_) => repo.answer_portrait(),
            None => {
                repo.advance();
            }
        }
    }
    panic!("the charge never reached {until:?}: {:?}", repo.charge());
}

fn executions(repo: &Repo, pipeline: &str) -> i64 {
    repo.service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_executions WHERE pipeline_id=?1",
            [pipeline],
            |row| row.get(0),
        )
        .unwrap()
}

/// The decisive proof of 3G: the charge is interrupted after the sample and again between
/// layers 2 and 3; each time the app closes, the developer changes and commits a file, and the
/// charge resumes. It goes on from where it stopped, from the code as it is now, repeats nothing
/// it delivered, writes nothing outside `observatory/`, and commits once per layer.
#[test]
fn decisive_proof_interrupted_after_the_sample_and_between_layers_goes_on_without_repeating() {
    use super::super::pipeline_defaults::{ARCHITECTURE_PORTRAIT, SKY_CHART, SKY_SUMMARY};
    let repo = setup();
    repo.consent();
    repo.limit(1);
    let start = git(&repo.root, &["rev-parse", "HEAD"]);
    let before = repo.commits();
    repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    drive(&repo, ChargeState::AwaitingConfirmation);
    let sampled = repo.charge();
    assert_eq!(sampled.head_oid, start);
    assert_eq!(sampled.estimate.counts.symbols_without_star, 4);
    assert_eq!(repo.commits(), before, "the sample is never committed");
    // First interruption: the app closes after the sample; the developer adds a public symbol.
    drop(PersistenceService::initialize(&repo.data).unwrap());
    let vat = format!("{VAT}\n\ndef reduced_vat(amount):\n    return amount * 10 // 100\n");
    std::fs::write(repo.root.join("src/tax/vat.py"), vat).unwrap();
    git(&repo.root, &["commit", "-qam", "reduced vat"]);
    repo.app
        .reindex_after_human_edit(&repo.project, &repo.root, "src/tax/vat.py")
        .unwrap();
    let changed = git(&repo.root, &["rev-parse", "HEAD"]);
    repo.service.confirm_project_charge(&sampled.id).unwrap();
    drive(&repo, ChargeState::Layer3);
    let layered = repo.charge();
    // The charge follows the code as it is now: the developer's commit, then its own layers.
    assert_ne!(layered.head_oid, start, "the count was revalidated");
    assert_eq!(
        layered.estimate.counts.public_symbols, 5,
        "the new symbol is counted"
    );
    assert!(
        git(
            &repo.root,
            &["merge-base", "--is-ancestor", &changed, "HEAD"]
        )
        .is_empty(),
        "the developer's commit is in the history"
    );
    assert_eq!(
        layered
            .batches
            .iter()
            .filter(|batch| matches!(batch.phase.as_str(), "sample" | "layer_2"))
            .count(),
        5,
        "four symbols and the new one, each charted once"
    );
    // Second interruption, between layers 2 and 3: the app closes; the developer changes a
    // charted function. Its Star goes stale for the repair; the charge does not chart it again.
    drop(PersistenceService::initialize(&repo.data).unwrap());
    let rate = std::fs::read_to_string(repo.root.join("src/shipping/rate.py"))
        .unwrap()
        .replace("return weight * 3", "return weight * 4");
    std::fs::write(repo.root.join("src/shipping/rate.py"), rate).unwrap();
    git(&repo.root, &["commit", "-qam", "new rate"]);
    repo.app
        .reindex_after_human_edit(&repo.project, &repo.root, "src/shipping/rate.py")
        .unwrap();
    drive(&repo, ChargeState::Done);
    let done = repo.charge();
    // Nothing delivered twice: the chart's executions are the five batches, one summary, one
    // portrait; four layer commits beside the developer's two.
    assert_eq!(executions(&repo, SKY_CHART), 5);
    assert_eq!(executions(&repo, SKY_SUMMARY), 1);
    assert_eq!(executions(&repo, ARCHITECTURE_PORTRAIT), 1);
    assert_eq!(done.commits.len(), 4);
    assert_eq!(repo.commits(), before + 2 + 4);
    for commit in &done.commits {
        let sha = commit.commit_sha.clone().unwrap();
        let files = git(&repo.root, &["show", "--name-only", "--format=", &sha]);
        assert!(
            files.lines().all(|file| file.starts_with("observatory/")),
            "{files}"
        );
    }
    // The charge wrote nothing outside observatory/: the developer's own changes are committed
    // and the tree outside observatory/ is clean.
    assert!(
        git(
            &repo.root,
            &["status", "--porcelain", "--", ".", ":!observatory"]
        )
        .is_empty()
    );
    let stars = std::fs::read_to_string(repo.root.join("observatory/shipping/rates.md"))
        .unwrap()
        .matches("for the charge.")
        .count();
    assert_eq!(stars, 3, "each shipping symbol charted once");
    // A project in Python has no graph: the portrait proposes nothing to count.
    let review = repo
        .service
        .architecture_review(&repo.project)
        .unwrap()
        .unwrap();
    assert!(review.proposals.is_empty());
}

#[path = "charge_proposal_limit_tests.rs"]
mod proposal_limit_tests;
