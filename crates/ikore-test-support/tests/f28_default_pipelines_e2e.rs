#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 3E end to end: the default `star-repair` and `sky-chart` run in the supervisor's
//! automation lane with a real Sky index, the official CLIs played by the `cli_fixture` binary
//! on PATH (Path C tool calls). A code change makes Sky mark a Star stale and the repair
//! publishes it; a consented chart describes the symbols without a Star; without consent the
//! chart never reaches the CLI. No network, keyring or real provider.

mod composition_support;

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::persistence_service::{ChartStart, CreateProjectRequest, PersistenceService};
use ikore_core::terminals::TerminalService;
use ikore_sky::observatory::{
    StarAuthor, StarMetadataRecord, load_observatory_snapshot, render_star_metadata_file,
};
use ikore_test_support::{FixedEmbeddingGateway, MemoryCredentialStore};
use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

const STAR_REPAIR: &str = "builtin:star-repair";
const SKY_CHART: &str = "builtin:sky-chart";
const ORDER: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const SHIPPING: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F";
const TOTAL_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R3A";

static PATH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct PathRestore(Option<std::ffi::OsString>);

impl Drop for PathRestore {
    fn drop(&mut self) {
        // SAFETY: PATH_LOCK serializes every PATH mutation of this binary.
        unsafe {
            match &self.0 {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

struct Fixtures {
    directory: tempfile::TempDir,
    _restore: PathRestore,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Fixtures {
    fn install() -> Self {
        let lock = PATH_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = tempfile::tempdir().unwrap();
        // Every CLI name, so the host never finds a real CLI of the machine.
        for name in ["codex", "claude", "gemini", "opencode", "agy"] {
            std::fs::copy(
                env!("CARGO_BIN_EXE_cli_fixture"),
                directory
                    .path()
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
            )
            .unwrap();
        }
        let original = std::env::var_os("PATH");
        let mut paths = vec![directory.path().to_path_buf()];
        if let Some(original) = &original {
            paths.extend(std::env::split_paths(original));
        }
        // SAFETY: PATH_LOCK is held, and PathRestore puts the value back.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        Self {
            directory,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }

    /// How many times a default pipeline's agent was called.
    fn default_calls(&self) -> usize {
        std::fs::read_to_string(self.directory.path().join("default-pipelines.calls"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }
}

struct Harness {
    data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

impl Harness {
    fn start(write: impl FnOnce(&Path)) -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        write(workspace.path());
        git(workspace.path(), &["init", "-q", "-b", "main"]);
        git(workspace.path(), &["config", "user.name", "Test"]);
        git(
            workspace.path(),
            &["config", "user.email", "test@example.com"],
        );
        git(workspace.path(), &["add", "."]);
        git(workspace.path(), &["commit", "-q", "-m", "initial"]);
        let deps = ikore_core::AppCoreDependencies::default();
        let service = PersistenceService::initialize_with_dependencies(
            data.path(),
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            deps.clock,
            deps.jitter,
            deps.http_client,
        )
        .unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Defaults".into()),
            })
            .unwrap()
            .project
            .id;
        // The repair and the chart run on the CLI and model the project gave the Integrator.
        Connection::open(service.database_path())
            .unwrap()
            .execute(
                "INSERT INTO cli_agent_configs(project_id, agent_role, execution_mode, backend, model,
                     created_at, updated_at)
                 VALUES(?1, 'integrator', 'cli_process', 'codex', 'gpt-5', 'now', 'now')",
                [&project],
            )
            .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let terminals = TerminalService::new(
            service.database_path(),
            runtime.handle().clone(),
            Arc::new(SilentEvents),
        )
        .unwrap();
        service.attach_terminal_service(Arc::new(terminals));
        let stop = CancellationToken::new();
        let worker = {
            let service = service.clone();
            let stop = stop.clone();
            runtime.spawn(async move { service.run_job_worker_until(stop).await })
        };
        Self {
            data,
            workspace,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        }
    }

    fn root(&self) -> &Path {
        self.workspace.path()
    }

    /// The index as it was before the change, from a Sky that the engine does not use.
    fn baseline(&self) {
        let app =
            ikore_core::sky_host::app::SkyApp::new_with(self.service.database_path(), None, false);
        app.attach_persistence(self.service.clone());
        app.ensure_project(&self.project, self.root()).unwrap();
        app.writer().flush();
    }

    /// The app's own Sky reads the checkout and publishes a generation: the change against the
    /// previous generation reaches the writer as Sky's events.
    fn reindex(&self) {
        let app = ikore_core::sky_host::app::sky_app(self.service.database_path());
        app.attach_persistence(self.service.clone());
        app.ensure_project(&self.project, self.root()).unwrap();
        app.writer().flush();
    }

    fn executions(&self, pipeline: &str) -> Vec<(String, String)> {
        Connection::open(self.service.database_path())
            .unwrap()
            .prepare(
                "SELECT id, status FROM pipeline_executions WHERE pipeline_id=?1 ORDER BY created_at",
            )
            .unwrap()
            .query_map([pipeline], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn wait_finished(&self, pipeline: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some((_, status)) = self
                .executions(pipeline)
                .into_iter()
                .find(|(_, status)| matches!(status.as_str(), "completed" | "failed" | "paused"))
            {
                return status;
            }
            if Instant::now() >= deadline {
                let db = Connection::open(self.service.database_path()).unwrap();
                let dump = |sql: &str| -> Vec<String> {
                    db.prepare(sql)
                        .unwrap()
                        .query_map([], |row| row.get::<_, String>(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap()
                };
                panic!(
                    "{pipeline} never finished\nitems {:?}\nexecutions {:?}\nruns {:?}\nevents {:?}\nsky {:?}",
                    dump("SELECT star_id||' '||state||' '||attempts FROM star_repair_items"),
                    dump(
                        "SELECT pipeline_id||' '||status||' '||COALESCE(error,'') FROM pipeline_executions"
                    ),
                    dump(
                        "SELECT agent_id||' '||status||' '||COALESCE(error,'')||' '||COALESCE(substr(output_text,1,300),'') FROM pipeline_node_runs"
                    ),
                    dump(
                        "SELECT pipeline_id||' '||outcome||' '||reason FROM pipeline_default_events"
                    ),
                    dump("SELECT event||' '||generation_seq FROM sky_events"),
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn shut_down(&mut self) {
        self.stop.cancel();
        self.service.cancel_all_active_jobs();
        if let Some(runtime) = self.runtime.take() {
            if let Some(worker) = self.worker.take() {
                runtime.block_on(async {
                    let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
                });
            }
            runtime.shutdown_timeout(Duration::from_secs(10));
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.shut_down();
    }
}

fn write_metadata(root: &Path) {
    let snapshot = load_observatory_snapshot(root).unwrap();
    for constellation in &snapshot.constellations {
        for star in &constellation.stars {
            std::fs::write(
                root.join(format!("observatory/.sky/stars/{}.md", star.id.0)),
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
}

fn billing(root: &Path) {
    std::fs::create_dir_all(root.join("src/billing")).unwrap();
    std::fs::create_dir_all(root.join("observatory/billing")).unwrap();
    std::fs::create_dir_all(root.join("observatory/.sky/stars")).unwrap();
    std::fs::write(root.join("observatory/sky.toml"), "format_version = 1\n").unwrap();
    std::fs::write(
        root.join("src/billing/order.py"),
        "class Order:\n    def __init__(self, subtotal, shipping):\n        self.subtotal = subtotal\n        self.shipping = shipping\n\n    def total(self):\n        subtotal = self.subtotal\n        shipping = self.shipping\n        return subtotal + shipping\n",
    )
    .unwrap();
    std::fs::write(
        root.join("observatory/billing/order.md"),
        format!(
            "---\ntype: component\nid: {ORDER}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nOrder billing calculates the amount due.\n\n## Stars\n\n> [!star] {TOTAL_STAR} · behavior\n> Shipping is added to the subtotal of an order.\n> coordinates: `src/billing/order.py` · symbol: `billing.order.Order.total` · fp: `return subtotal + shipping`\n\n## Human notes\n\nNone yet.\n"
        ),
    )
    .unwrap();
    write_metadata(root);
}

fn shipping(root: &Path) {
    std::fs::create_dir_all(root.join("src/shipping")).unwrap();
    std::fs::create_dir_all(root.join("observatory/shipping")).unwrap();
    std::fs::create_dir_all(root.join("observatory/.sky/stars")).unwrap();
    std::fs::write(root.join("observatory/sky.toml"), "format_version = 1\n").unwrap();
    std::fs::write(
        root.join("src/shipping/rate.py"),
        "def shipping_rate(weight):\n    return weight * 3\n\n\ndef free_shipping_threshold():\n    return 5000 + 0\n",
    )
    .unwrap();
    std::fs::write(
        root.join("observatory/shipping/rates.md"),
        format!(
            "---\ntype: component\nid: {SHIPPING}\ntitle: Shipping rates\nregion: src/shipping\n---\n## Purpose\n\nShipping rates of the shop.\n\n## Stars\n\n\n## Human notes\n\nNone yet.\n"
        ),
    )
    .unwrap();
}

#[cfg(windows)]
#[test]
fn a_code_change_makes_sky_mark_a_star_stale_and_the_repair_publishes_it_once() {
    let fixtures = Fixtures::install();
    let mut harness = Harness::start(billing);
    harness.baseline();
    assert!(
        harness.executions(STAR_REPAIR).is_empty(),
        "nothing is stale yet"
    );

    // The code changes: the Star's literal is gone, Sky marks it stale, the repair starts.
    std::fs::write(
        harness.root().join("src/billing/order.py"),
        "class Order:\n    def __init__(self, subtotal, shipping):\n        self.subtotal = subtotal\n        self.shipping = shipping\n\n    def total(self):\n        subtotal = self.subtotal\n        shipping = self.shipping\n        return shipping + subtotal\n",
    )
    .unwrap();
    git(
        harness.root(),
        &["commit", "-q", "-am", "reorder the total"],
    );
    harness.reindex();
    assert_eq!(harness.wait_finished(STAR_REPAIR), "completed");
    let items = harness.service.star_repair_items(&harness.project).unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].state, "published", "{items:?}");
    let note =
        std::fs::read_to_string(harness.root().join("observatory/billing/order.md")).unwrap();
    assert!(note.contains("Repaired by the fixture from the code as it is now."));
    assert!(note.contains("return shipping + subtotal"));
    // One round, one agent run: the tool call and the final answer.
    assert_eq!(fixtures.default_calls(), 2);

    // A second pass over the lane starts nothing: one launch per stale event.
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(harness.executions(STAR_REPAIR).len(), 1);
    harness.shut_down();

    // History survives a restart, and a restart starts nothing new.
    let reopened = PersistenceService::initialize(harness.data.path()).unwrap();
    let history = reopened
        .pipeline_executions(&harness.project, STAR_REPAIR)
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(fixtures.default_calls(), 2);
}

#[cfg(windows)]
#[test]
fn a_consented_chart_describes_its_symbols_and_without_consent_never_calls_the_cli() {
    let fixtures = Fixtures::install();
    let harness = Harness::start(shipping);
    harness.reindex();
    let ChartStart::Skipped { reason } =
        harness.service.request_sky_chart(&harness.project).unwrap()
    else {
        panic!("no consent, no chart");
    };
    assert!(reason.contains("consent"));
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(fixtures.default_calls(), 0, "zero calls without consent");

    harness
        .service
        .set_brownfield_onboarding_consent(&harness.project, true)
        .unwrap();
    let ChartStart::Started { symbols, .. } =
        harness.service.request_sky_chart(&harness.project).unwrap()
    else {
        panic!("the consented chart starts");
    };
    assert_eq!(symbols, 2);
    assert_eq!(harness.wait_finished(SKY_CHART), "completed");
    let rates =
        std::fs::read_to_string(harness.root().join("observatory/shipping/rates.md")).unwrap();
    assert_eq!(
        rates
            .matches("Charted by the fixture from the code shown.")
            .count(),
        2,
        "{rates}"
    );
    assert_eq!(fixtures.default_calls(), 2);
}

fn shipping_and_tax(root: &Path) {
    shipping(root);
    std::fs::create_dir_all(root.join("src/tax")).unwrap();
    std::fs::write(
        root.join("src/tax/vat.py"),
        "def vat_amount(amount):\n    return amount * 21 // 100\n",
    )
    .unwrap();
}

fn git_text(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[cfg(windows)]
#[test]
fn the_charge_samples_waits_for_the_developer_then_commits_the_four_layers() {
    use ikore_core::persistence_service::{ChargeStartOutcome, ChargeState};
    let fixtures = Fixtures::install();
    let harness = Harness::start(shipping_and_tax);
    Connection::open(harness.service.database_path())
        .unwrap()
        .execute(
            "INSERT INTO runtime_settings(key, value, updated_at)
             VALUES('sky_chart.max_symbols', '1', 'now')",
            [],
        )
        .unwrap();
    harness.baseline();
    harness
        .service
        .set_brownfield_onboarding_consent(&harness.project, true)
        .unwrap();
    let commits = || -> u32 {
        git_text(harness.root(), &["rev-list", "--count", "HEAD"])
            .parse()
            .unwrap()
    };
    let before = commits();
    let ChargeStartOutcome::Started { estimate, .. } = harness
        .service
        .load_the_rest(&harness.project, true)
        .unwrap()
    else {
        panic!("the charge starts");
    };
    assert_eq!(estimate.counts.symbols_without_star, 3);
    let wait_for = |state: ChargeState| {
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let charge = harness
                .service
                .project_charge(&harness.project)
                .unwrap()
                .unwrap();
            if charge.state == state {
                return charge;
            }
            assert!(
                Instant::now() < deadline && !charge.paused,
                "the charge stopped at {charge:?}, admission and execution = {:?}",
                charge.batches.last().map(|batch| (
                    harness.service.admission_wait_reason(&batch.execution_id),
                    harness
                        .service
                        .pipeline_execution(&batch.execution_id)
                        .unwrap()
                ))
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    // The sample: two batches of the Sky Charter, then it waits for the developer.
    let charge = wait_for(ChargeState::AwaitingConfirmation);
    assert_eq!(charge.estimate.sample.clone().unwrap().batches, 2);
    assert_eq!(commits(), before, "the sample is never committed");
    assert_eq!(
        fixtures.default_calls(),
        4,
        "two batches, a tool call and an answer each"
    );
    // Admission can hold a scheduled batch even after the first layer was committed.
    // Change the resource input and observe the wait and recovery in the real lane.
    let resources = harness.service.host().resources();
    let probe = resources.probe();
    resources.set_probe(Arc::new(ChargeMemory {
        native: probe.clone(),
        available: 64 * 1024 * 1024,
    }));
    harness.service.confirm_project_charge(&charge.id).unwrap();
    let end = Instant::now() + Duration::from_secs(90);
    let held = loop {
        let current = harness
            .service
            .project_charge(&harness.project)
            .unwrap()
            .unwrap();
        if let Some(batch) = current.batches.get(2)
            && matches!(
                harness.service.admission_wait_reason(&batch.execution_id),
                Some(ikore_core::host::admission::WaitReason::InsufficientFreeRam { .. })
            )
        {
            assert_eq!(current.state, ChargeState::Layer2);
            assert_eq!(current.batches.len(), 3);
            assert_eq!(batch.state, "running");
            assert_eq!(fixtures.default_calls(), 4);
            break batch.execution_id.clone();
        }
        assert!(!current.paused && Instant::now() < end, "{current:?}");
        std::thread::yield_now();
    };
    resources.set_probe(Arc::new(ChargeMemory {
        native: probe,
        available: 16 * 1024 * 1024 * 1024,
    }));
    // Layer 1 (the tax Region's Constellation), layer 2 (the last Star), layer 3 (the tax
    // module's Purpose) and layer 4 (the portrait in the hub), one commit each.
    let charge = wait_for(ChargeState::Done);
    assert_eq!(charge.batches[2].execution_id, held);
    assert_eq!(charge.batches[2].state, "completed");
    assert!(harness.service.admission_wait_reason(&held).is_none());
    assert_eq!(commits(), before + 4, "{charge:?}");
    for commit in &charge.commits {
        let sha = commit.commit_sha.clone().unwrap();
        let files = git_text(harness.root(), &["show", "--name-only", "--format=", &sha]);
        assert!(
            files.lines().all(|file| file.starts_with("observatory/")),
            "{files}"
        );
    }
    assert!(git_text(harness.root(), &["status", "--porcelain", "--", "src"]).is_empty());
    assert_eq!(
        fixtures.default_calls(),
        9,
        "three batches of two calls, a summary of two calls and one portrait"
    );
    let hub = std::fs::read_to_string(harness.root().join("observatory/hub/project-overview.md"))
        .unwrap();
    assert!(hub.contains("System. The fixture project"), "{hub}");
    assert!(
        hub.contains(ikore_contracts::architecture::NOT_MEASURED),
        "a project in Python has no import graph: {hub}"
    );
}

/// The offline rehearsal of BB1 (`I86`): one cell of the measurement ledger runs the whole charge
/// through the lane, with `cli_fixture` in place of the models, and records what the real run
/// will record: the time, the tokens the CLI reported, the symbols charted and the score of the
/// portrait's proposals against a written reference. No network, login or provider.
#[cfg(windows)]
#[test]
fn bb1_rehearsal_runs_one_ledger_cell_of_the_charge_offline() {
    use ikore_core::persistence_service::{ChargeStartOutcome, ChargeState};
    use ikore_test_support::f28_bench::{bb1, consumption};
    let fixtures = Fixtures::install();
    let harness = Harness::start(shipping_and_tax);
    Connection::open(harness.service.database_path())
        .unwrap()
        .execute(
            "INSERT INTO runtime_settings(key, value, updated_at)
             VALUES('sky_chart.max_symbols', '1', 'now')",
            [],
        )
        .unwrap();
    harness.baseline();
    harness
        .service
        .set_brownfield_onboarding_consent(&harness.project, true)
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let ledger_path = scratch.path().join("bb1-ledger.json");
    let cells = [("fixture-1".to_owned(), "fixture".to_owned())];
    let mut ledger = consumption::Ledger::new(
        "bb1-rehearsal",
        consumption::Budget {
            total_tokens: 1_000_000,
            per_group_tokens: Default::default(),
        },
        &cells,
    );
    let consumption::Next::Run(cell) = ledger.next_cell() else {
        panic!("the first cell runs");
    };
    ledger.save(&ledger_path).unwrap();
    let started = Instant::now();
    let ChargeStartOutcome::Started { estimate, .. } = harness
        .service
        .load_the_rest(&harness.project, true)
        .unwrap()
    else {
        panic!("the charge starts");
    };
    let wait_for = |state: ChargeState| {
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let charge = harness
                .service
                .project_charge(&harness.project)
                .unwrap()
                .unwrap();
            if charge.state == state {
                return charge;
            }
            assert!(
                Instant::now() < deadline && !charge.paused,
                "the charge stopped at {charge:?}, admission and execution = {:?}",
                charge.batches.last().map(|batch| (
                    harness.service.admission_wait_reason(&batch.execution_id),
                    harness
                        .service
                        .pipeline_execution(&batch.execution_id)
                        .unwrap()
                ))
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let sampled = wait_for(ChargeState::AwaitingConfirmation);
    harness.service.confirm_project_charge(&sampled.id).unwrap();
    wait_for(ChargeState::Done);
    let bound_followups:i64=Connection::open(harness.service.database_path()).unwrap().query_row(
        "SELECT COUNT(*) FROM terminal_runs t JOIN terminal_runs parent ON parent.id=t.parent_run_id
         JOIN pipeline_terminal_accounts a ON a.terminal_run_id=t.id
         JOIN pipeline_terminal_accounts b ON b.terminal_run_id=parent.id
         WHERE t.project_id=?1 AND t.status='completed' AND parent.status='completed'
           AND t.slot_id=parent.slot_id AND a.account_id=b.account_id AND t.backend=parent.backend
           AND parent.native_session_id IS NOT NULL",
        [&harness.project],|r|r.get(0)).unwrap();
    assert!(
        bound_followups > 0,
        "Path C tool results must reach the original session inside the turn"
    );
    let tokens: i64 = Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM token_usage_records",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let review = harness
        .service
        .architecture_review(&harness.project)
        .unwrap()
        .unwrap();
    let decisions: Vec<_> = review
        .proposals
        .iter()
        .map(|proposal| proposal.decision.clone())
        .collect();
    let score = bb1::score(&decisions, &bb1::ikore_reference());
    ledger
        .record(
            &cell,
            consumption::CellStatus::Done {
                tokens: Some(u64::try_from(tokens).unwrap()),
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap(),
                result: serde_json::json!({
                    "symbols": estimate.counts.symbols_without_star,
                    "calls": fixtures.default_calls(),
                    "lightModel": review.light_model,
                    "score": score,
                }),
            },
        )
        .unwrap();
    assert_eq!(ledger.next_cell(), consumption::Next::Finished);
    ledger.save(&ledger_path).unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&ledger_path).unwrap()).unwrap();
    let result = &saved["cells"][0];
    assert_eq!(result["status"]["status"], "done", "{saved}");
    assert!(result["status"]["tokens"].as_u64().unwrap() > 0, "{saved}");
    assert_eq!(result["status"]["result"]["symbols"], 3);
    assert_eq!(
        result["status"]["result"]["score"]["reference"].as_u64(),
        Some(bb1::ikore_reference().len() as u64),
        "a project without the Ikore's crates finds none of its rules"
    );
}

/// Reuse the real process probe. Only the amount of available RAM is controlled.
#[cfg(windows)]
struct ChargeMemory {
    native: Arc<dyn ikore_core::terminals::NativeResourceProbe>,
    available: u64,
}

#[cfg(windows)]
impl ikore_core::terminals::NativeResourceProbe for ChargeMemory {
    fn logical_cores(&self) -> u32 {
        self.native.logical_cores()
    }
    fn system_memory(&self) -> std::io::Result<ikore_core::terminals::SystemMemory> {
        Ok(ikore_core::terminals::SystemMemory {
            total_bytes: 32 * 1024 * 1024 * 1024,
            available_bytes: self.available,
        })
    }
    fn sample_job_light(
        &self,
        job: &ikore_core::terminals::ProcessTreeJob,
    ) -> std::io::Result<ikore_core::terminals::JobLightSample> {
        self.native.sample_job_light(job)
    }
    fn sample_job_detailed(
        &self,
        job: &ikore_core::terminals::ProcessTreeJob,
    ) -> std::io::Result<ikore_core::terminals::JobDetailedSample> {
        self.native.sample_job_detailed(job)
    }
    fn sample_process_table(&self) -> std::io::Result<Vec<ikore_core::terminals::RawProcessEntry>> {
        self.native.sample_process_table()
    }
    fn read_process_identity(
        &self,
        pid: u32,
    ) -> std::io::Result<Option<ikore_core::terminals::OsProcessIdentity>> {
        self.native.read_process_identity(pid)
    }
}
