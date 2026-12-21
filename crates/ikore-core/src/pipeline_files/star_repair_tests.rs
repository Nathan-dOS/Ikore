#![allow(
    clippy::unwrap_used,
    reason = "Star repair tests drive a queue and a Sky step by hand."
)]

use std::path::PathBuf;
use std::sync::Arc;

use ikore_sky::coordinates::{StarState, StarStateTransition};
use ikore_sky::events::{SkyEventCause, SkyEventCauseKind, SkyEventEnvelope, SkyEventKind};
use ikore_sky::observatory::{
    ConstellationId, StarAuthor, StarId, StarMetadataRecord, load_observatory_snapshot,
    render_star_metadata_file,
};
use serde_json::{Value, json};

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::NodeClaim;
use crate::sky_host::app::{SkyApp, install_sky_app_for_tests};

const ORDER: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const DECISIONS: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D";
/// Written by an agent, descriptive: published by the host alone.
const AGENT: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R1A";
/// Written by a person: waits for approval.
const HUMAN: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R1B";
/// The agent proposes deleting it: waits for approval.
const DELETE: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R1C";
/// The agent never gets it right: quarantined.
const BAD: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R1D";
/// A decision: waits for approval.
const DECISION: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R1E";

const ORDER_PYTHON: &str =
    include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.py");

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    service: PersistenceService,
    project: String,
    app: Arc<SkyApp>,
}

fn star(id: &str, kind: &str, text: &str, symbol: &str, fp: &str) -> String {
    format!(
        "> [!star] {id} · {kind}\n> {text}\n> coordinates: `src/billing/order.py` · symbol: `{symbol}` · fp: `{fp}`"
    )
}

fn setup() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let observatory = root.join("observatory");
    std::fs::create_dir_all(root.join("src/billing")).unwrap();
    std::fs::create_dir_all(observatory.join("billing")).unwrap();
    std::fs::create_dir_all(observatory.join(".sky/stars")).unwrap();
    std::fs::write(root.join("src/billing/order.py"), ORDER_PYTHON).unwrap();
    std::fs::write(observatory.join("sky.toml"), "format_version = 1\n").unwrap();
    let stars = [
        star(
            AGENT,
            "behavior",
            "An order total is the subtotal alone.",
            "billing.order.Order.total",
            "return subtotal + shipping",
        ),
        star(
            HUMAN,
            "behavior",
            "The outer helper returns the cap.",
            "billing.order.outer",
            "return inner()",
        ),
        star(
            DELETE,
            "test",
            "The total test covers shipping.",
            "billing.order.test_total_includes_shipping",
            "assert order.total() == 125",
        ),
        star(
            BAD,
            "behavior",
            "An order keeps its shipping.",
            "billing.order.Order.__init__",
            "self.shipping = shipping",
        ),
    ];
    std::fs::write(
        observatory.join("billing/order.md"),
        format!(
            "---\ntype: component\nid: {ORDER}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nOrder billing calculates the amount due.\n\n## Stars\n\n{}\n\n## Human notes\n\nKeep the rounding rule.\n",
            stars.join("\n\n")
        ),
    )
    .unwrap();
    std::fs::write(
        observatory.join("billing/decisions.md"),
        format!(
            "---\ntype: decision\nid: {DECISIONS}\ntitle: Billing decisions\nregion: src/billing\n---\n## Context\n\nTotals needed a rule.\n\n## Decision\n\n> [!star] {DECISION} · decision\n> Totals are stored in integer cents.\n\n## Consequences\n\nEvery total follows it.\n"
        ),
    )
    .unwrap();
    let snapshot = load_observatory_snapshot(&root).unwrap();
    for constellation in &snapshot.constellations {
        for star in &constellation.stars {
            let author = if star.id.0 == HUMAN {
                StarAuthor::Human
            } else {
                StarAuthor::Agent
            };
            std::fs::write(
                observatory.join(format!(".sky/stars/{}.md", star.id.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: star.id.clone(),
                    constellation_id: constellation.id.clone(),
                    base: star.base.clone(),
                    author,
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
            name: Some("Repair".to_owned()),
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
    fn stale(&self, stars: &[(&str, &str)], generation: u64) {
        let mut db = self.service.connection().unwrap();
        let tx = db.transaction().unwrap();
        crate::sky_host::events::emit_sky_events_and_docs_stale_in_tx(
            &tx,
            &SkyEventEnvelope {
                event: SkyEventKind::StarsStale,
                project_id: self.project.clone(),
                branch_ref: "HEAD".into(),
                head_oid: "1111111111111111111111111111111111111111".into(),
                generation_seq: generation,
                cause: SkyEventCause {
                    kind: SkyEventCauseKind::Reindex,
                    paths: vec!["src/billing/order.py".into()],
                },
                stars: stars
                    .iter()
                    .map(|(star, constellation)| StarStateTransition {
                        star_id: StarId((*star).to_owned()),
                        constellation_id: ConstellationId((*constellation).to_owned()),
                        previous_state: StarState::Verified,
                        state: StarState::Stale,
                    })
                    .collect(),
            },
        )
        .unwrap();
        tx.commit().unwrap();
        // The lane's pass: the checkout is outside Git, on `HEAD`.
        self.service.kick_star_repairs().unwrap();
    }

    fn claim(&self) -> NodeClaim {
        self.service.claim_next_pipeline_node().unwrap().unwrap()
    }

    /// The agent's tool call, through the same Sky step every round of the agent shares.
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

    fn base(&self, star: &str) -> String {
        load_observatory_snapshot(&self.root)
            .unwrap()
            .constellations
            .iter()
            .flat_map(|constellation| constellation.stars.iter())
            .find(|candidate| candidate.id.0 == star)
            .map(|candidate| candidate.base.0.clone())
            .unwrap()
    }

    fn upsert(
        &self,
        star: &str,
        constellation: &str,
        kind: &str,
        text: &str,
        symbol: &str,
        fp: &str,
    ) -> Value {
        json!({
            "op": "upsert",
            "key": star,
            "constellation": constellation,
            "heading": if kind == "decision" { "Decision" } else { "Stars" },
            "kind": kind,
            "text": text,
            "coordinates": if symbol.is_empty() { Value::Null } else {
                json!({"kind": "concrete", "path": "src/billing/order.py", "symbol": symbol, "fp": fp})
            },
            "also": [],
            "lines": [],
            "id": star,
            "base": self.base(star),
        })
    }

    fn items(&self) -> Vec<StarRepairItemView> {
        self.service.star_repair_items(&self.project).unwrap()
    }

    fn state_of(&self, star: &str) -> String {
        self.items()
            .into_iter()
            .find(|item| item.star_id == star)
            .unwrap()
            .state
    }

    fn finish(&self, claim: &NodeClaim, answer: NodeAnswer) {
        self.service
            .finish_pipeline_node(claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }
}

fn digest_names(answer: &NodeAnswer) -> Vec<String> {
    match answer {
        NodeAnswer::Rejected { digest, .. } => digest
            .failed_tests
            .iter()
            .map(|check| check.name.clone())
            .collect(),
        NodeAnswer::Answered { .. } => Vec::new(),
        NodeAnswer::Failed { error, .. } => panic!("failed: {error}"),
        _ => panic!("unexpected answer"),
    }
}

#[test]
fn a_mixed_batch_publishes_the_agent_stars_and_parks_the_rest_without_holding_them() {
    let repo = setup();
    repo.stale(
        &[
            (AGENT, ORDER),
            (HUMAN, ORDER),
            (DELETE, ORDER),
            (BAD, ORDER),
            (DECISION, DECISIONS),
        ],
        1,
    );
    // One round started in the Sky writer's own transaction, with every queued Star.
    let items = repo.items();
    assert_eq!(items.len(), 5);
    assert!(items.iter().all(|item| item.state == "in_round"));
    let claim = repo.claim();
    assert_eq!(claim.pipeline_id, STAR_REPAIR);

    // The host hands the agent each Star, why it is stale and the code as it is now.
    let context = repo.service.node_context(&claim).unwrap();
    for star in [AGENT, HUMAN, DELETE, BAD, DECISION] {
        assert!(context.user.contains(star), "{star} is in the prompt");
    }
    assert!(context.user.contains("return subtotal + shipping"));
    assert!(context.user.contains("reindex of src/billing/order.py"));

    let delete_base = repo.base(DELETE);
    let reply = repo.propose(
        &claim,
        "r1",
        json!([
            repo.upsert(AGENT, ORDER, "behavior", "An order total adds shipping to the subtotal.", "billing.order.Order.total", "return subtotal + shipping"),
            repo.upsert(HUMAN, ORDER, "behavior", "The outer helper returns the cap through inner.", "billing.order.outer", "return inner()"),
            {"op": "delete", "key": DELETE, "constellation": ORDER, "id": DELETE, "base": delete_base},
            repo.upsert(BAD, ORDER, "behavior", "An order keeps its shipping.", "billing.order.Order.__init__", "no such literal here"),
            repo.upsert(DECISION, DECISIONS, "decision", "Totals are stored in integer cents and never floats.", "", ""),
        ]),
    );
    assert_eq!(reply["accepted"].as_array().unwrap().len(), 4, "{reply}");
    assert_eq!(reply["rejected"].as_array().unwrap().len(), 1, "{reply}");

    // Only the Star Sky refused goes back, alone (`N215`).
    let answer = repo
        .service
        .star_repair_settle(&claim, "Done.".into(), None);
    assert_eq!(digest_names(&answer), [BAD]);
    repo.finish(&claim, answer);

    // Two more tries, then it is set aside and the rest is published (`N221`).
    for round in 2..=MAX_ATTEMPTS_PER_STAR {
        let claim = repo.claim();
        let context = repo.service.node_context(&claim).unwrap();
        assert!(context.user.contains("Your previous attempt was sent back"));
        repo.propose(
            &claim,
            &format!("r{round}"),
            json!([repo.upsert(
                BAD,
                ORDER,
                "behavior",
                "An order keeps its shipping.",
                "billing.order.Order.__init__",
                "still not there"
            )]),
        );
        let answer = repo
            .service
            .star_repair_settle(&claim, format!("Round {round}."), None);
        if round < MAX_ATTEMPTS_PER_STAR {
            assert_eq!(digest_names(&answer), [BAD]);
        } else {
            assert!(matches!(answer, NodeAnswer::Answered { .. }));
        }
        repo.finish(&claim, answer);
    }

    assert_eq!(repo.state_of(AGENT), "published");
    let note = std::fs::read_to_string(repo.root.join("observatory/billing/order.md")).unwrap();
    assert!(note.contains("An order total adds shipping to the subtotal."));
    for star in [HUMAN, DELETE, DECISION] {
        assert_eq!(repo.state_of(star), "parked", "{star}");
    }
    assert!(
        note.contains("The outer helper returns the cap."),
        "a person's Star is untouched"
    );
    assert!(note.contains(DELETE), "a deletion waits");
    let decisions =
        std::fs::read_to_string(repo.root.join("observatory/billing/decisions.md")).unwrap();
    assert!(decisions.contains("Totals are stored in integer cents.\n"));
    assert_eq!(repo.state_of(BAD), "quarantined");

    let approvals = repo.service.star_repair_approvals(&repo.project).unwrap();
    let reasons: BTreeMap<&str, ApprovalReason> = approvals
        .iter()
        .map(|approval| (approval.star_id.as_str(), approval.reason))
        .collect();
    assert_eq!(reasons[HUMAN], ApprovalReason::HumanAuthor);
    assert_eq!(reasons[DELETE], ApprovalReason::Delete);
    assert_eq!(reasons[DECISION], ApprovalReason::Decision);
    let db = repo.service.connection().unwrap();
    let quarantined: String = db
        .query_row(
            "SELECT envelope_json FROM sky_events WHERE project_id=?1 AND event='stars.quarantined'",
            [&repo.project],
            |row| row.get(0),
        )
        .unwrap();
    assert!(quarantined.contains(BAD));
    let notified: i64 = db
        .query_row(
            "SELECT count(*) FROM pipeline_notifications WHERE project_id=?1 AND text LIKE 'Star repair:%'",
            [&repo.project],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(notified, 1);
    let status: String = db
        .query_row(
            "SELECT status FROM pipeline_executions WHERE pipeline_id=?1",
            [STAR_REPAIR],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "completed");
    drop(db);

    // The developer approves the decision: Sky checks it again and publishes it.
    let decision = approvals
        .iter()
        .find(|approval| approval.star_id == DECISION)
        .unwrap();
    assert_eq!(
        repo.service
            .decide_star_repair_approval(&repo.project, &decision.id, true)
            .unwrap(),
        ApprovalOutcome::Published
    );
    let decisions =
        std::fs::read_to_string(repo.root.join("observatory/billing/decisions.md")).unwrap();
    assert!(decisions.contains("Totals are stored in integer cents and never floats."));
    assert_eq!(repo.state_of(DECISION), "published");
    // A refusal publishes nothing; a decided proposal is not decided twice.
    let human = approvals
        .iter()
        .find(|approval| approval.star_id == HUMAN)
        .unwrap();
    assert_eq!(
        repo.service
            .decide_star_repair_approval(&repo.project, &human.id, false)
            .unwrap(),
        ApprovalOutcome::Rejected
    );
    assert!(matches!(
        repo.service
            .decide_star_repair_approval(&repo.project, &human.id, true)
            .unwrap(),
        ApprovalOutcome::AlreadyDecided { .. }
    ));
    assert_eq!(repo.state_of(HUMAN), "dropped");

    // The quarantine only comes back on demand (`N222`).
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_none());
    let again = repo
        .service
        .request_star_repair(&repo.project, "HEAD")
        .unwrap();
    assert!(again.is_some());
    assert_eq!(repo.state_of(BAD), "in_round");
}

#[test]
fn stale_events_during_a_round_wait_for_the_next_and_an_old_generation_changes_nothing() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 5);
    let claim = repo.claim();
    // During the round: the same Star again, a new one, and a replay of an older generation.
    repo.stale(&[(AGENT, ORDER), (HUMAN, ORDER)], 6);
    repo.stale(&[(DECISION, DECISIONS)], 4);
    assert_eq!(
        repo.state_of(HUMAN),
        "pending",
        "no second round in parallel"
    );
    assert_eq!(repo.state_of(DECISION), "pending");
    let running: i64 = repo
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_executions WHERE pipeline_id=?1",
            [STAR_REPAIR],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(running, 1);

    repo.propose(
        &claim,
        "r1",
        json!([repo.upsert(
            AGENT,
            ORDER,
            "behavior",
            "An order total adds shipping to the subtotal.",
            "billing.order.Order.total",
            "return subtotal + shipping"
        )]),
    );
    let answer = repo
        .service
        .star_repair_settle(&claim, "Done.".into(), None);
    repo.finish(&claim, answer);

    // The next round takes what waited, and the Star that went stale again during the round.
    repo.service.kick_star_repairs().unwrap();
    let next = repo.claim();
    assert_ne!(next.execution_id, claim.execution_id);
    let mut batch: Vec<String> = repo
        .items()
        .into_iter()
        .filter(|item| item.state == "in_round")
        .map(|item| item.star_id)
        .collect();
    batch.sort();
    let mut expected = vec![AGENT.to_owned(), HUMAN.to_owned(), DECISION.to_owned()];
    expected.sort();
    assert_eq!(batch, expected);
}

#[test]
fn no_round_starts_without_a_cli_or_while_a_pulsation_runs_and_the_lane_starts_it_later() {
    let repo = setup();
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
    repo.stale(&[(AGENT, ORDER)], 1);
    assert_eq!(
        repo.state_of(AGENT),
        "pending",
        "the checkout is the pulsation's (`N222`)"
    );
    repo.service
        .connection()
        .unwrap()
        .execute("UPDATE pulsations SET status='done'", [])
        .unwrap();
    assert!(repo.service.kick_star_repairs().unwrap());
    assert_eq!(repo.state_of(AGENT), "in_round");

    // Without a CLI, Stars wait and the reason is recorded once.
    let other = setup();
    other
        .service
        .connection()
        .unwrap()
        .execute("DELETE FROM cli_agent_configs", [])
        .unwrap();
    other.stale(&[(AGENT, ORDER)], 1);
    other.stale(&[(HUMAN, ORDER)], 2);
    assert_eq!(other.state_of(AGENT), "pending");
    let events = other
        .service
        .default_pipeline_events(&other.project, STAR_REPAIR)
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, DefaultEventOutcome::Skipped);
    assert!(other.service.claim_next_pipeline_node().unwrap().is_none());

    // Turned off, the repair queues nothing.
    let off = setup();
    off.service
        .set_default_pipeline_enabled(&off.project, STAR_REPAIR, false)
        .unwrap();
    off.stale(&[(AGENT, ORDER)], 1);
    assert!(off.items().is_empty());
}

#[test]
fn a_failed_round_costs_a_try_and_a_stop_by_the_developer_sets_the_stars_aside() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 1);
    let claim = repo.claim();
    repo.finish(
        &claim,
        NodeAnswer::Failed {
            error: "The CLI exited.".into(),
            terminal_run_id: None,
        },
    );
    let item = repo
        .items()
        .into_iter()
        .find(|item| item.star_id == AGENT)
        .unwrap();
    // The failed execution ended; the Star came back with one try spent.
    assert_eq!(item.attempts, 1);
    assert_eq!(item.state, "pending");
    repo.service.kick_star_repairs().unwrap();
    assert_eq!(repo.state_of(AGENT), "in_round");

    let claim = repo.claim();
    repo.service
        .stop_pipeline_execution(&claim.execution_id)
        .unwrap();
    repo.finish(&claim, NodeAnswer::Cancelled);
    assert_eq!(repo.state_of(AGENT), "dropped");
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_none());
}

#[test]
fn a_conflict_of_meaning_waits_for_the_developer_and_never_goes_back() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 1);
    let claim = repo.claim();
    let answer = repo.service.star_repair_settle(
        &claim,
        format!("{AGENT}: conflict: the total now depends on a carrier rule."),
        None,
    );
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    repo.finish(&claim, answer);
    assert_eq!(repo.state_of(AGENT), "parked");
    let approvals = repo.service.star_repair_approvals(&repo.project).unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].reason, ApprovalReason::Conflict);
    assert!(
        approvals[0].item["conflict"]
            .as_str()
            .unwrap()
            .contains("carrier rule")
    );
}

/// Refuses background work at the quota cap and records each priority it is asked about.
struct CapHook(std::sync::Mutex<Vec<crate::host::admission::AdmissionPriority>>);

impl crate::host::admission::QuotaAdmissionHook for CapHook {
    fn check_quota(
        &self,
        _project_id: &str,
        _execution_id: &str,
        priority: crate::host::admission::AdmissionPriority,
        _backend: Option<crate::terminals::CliBackend>,
        limit_percent: u8,
    ) -> crate::host::admission::QuotaAdmissionOutcome {
        use crate::host::admission::{AdmissionPriority, QuotaAdmissionOutcome, WaitReason};
        self.0.lock().unwrap().push(priority);
        if priority == AdmissionPriority::Background && limit_percent <= 95 {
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
fn the_repair_is_background_work_and_waits_at_the_quota_cap() {
    let repo = setup();
    let hook = Arc::new(CapHook(std::sync::Mutex::new(Vec::new())));
    repo.service.set_quota_admission_hook(Some(hook.clone()));
    repo.stale(&[(AGENT, ORDER)], 1);
    // The round exists, but at 95% of a 90% cap it does not start (`N106`).
    assert_eq!(repo.state_of(AGENT), "in_round");
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_none());
    assert_eq!(
        hook.0.lock().unwrap().as_slice(),
        [crate::host::admission::AdmissionPriority::Background],
        "the developer did not start it and is not watching it (`N153`)"
    );
    repo.service.set_quota_admission_hook(None);
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_some());
}

#[test]
fn a_conflict_the_developer_takes_over_is_acknowledged_and_never_published() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 1);
    let claim = repo.claim();
    let answer =
        repo.service
            .star_repair_settle(&claim, format!("{AGENT}: conflict: carrier rule."), None);
    repo.finish(&claim, answer);
    let approval = repo
        .service
        .star_repair_approvals(&repo.project)
        .unwrap()
        .remove(0);
    let before = std::fs::read_to_string(repo.root.join("observatory/billing/order.md")).unwrap();
    assert_eq!(
        repo.service
            .decide_star_repair_approval(&repo.project, &approval.id, true)
            .unwrap(),
        ApprovalOutcome::Acknowledged
    );
    let item = repo
        .items()
        .into_iter()
        .find(|item| item.star_id == AGENT)
        .unwrap();
    assert_eq!(item.state, "dropped", "nothing was published for it");
    assert_eq!(
        std::fs::read_to_string(repo.root.join("observatory/billing/order.md")).unwrap(),
        before
    );
}

#[test]
fn an_interrupted_round_resumes_and_one_paused_for_the_developer_goes_back_to_the_queue() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 1);
    let claim = repo.claim();
    // The app closes while the agent runs: recovery marks the execution interrupted.
    repo.service.recover_pipeline_executions().unwrap();
    let status = |repo: &Repo| -> String {
        repo.service
            .connection()
            .unwrap()
            .query_row(
                "SELECT status FROM pipeline_executions WHERE id=?1",
                [&claim.execution_id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(status(&repo), "interrupted");
    // Background work resumes by itself on the lane's next pass, with no screen to press.
    repo.service.kick_star_repairs().unwrap();
    assert_eq!(status(&repo), "running");
    let resumed = repo.claim();
    assert_eq!(resumed.execution_id, claim.execution_id);
    // The agent cannot go on and the execution pauses for the developer: it goes back to the
    // queue as a failed round, and the next round starts.
    repo.finish(
        &resumed,
        NodeAnswer::NeedsDeveloper {
            reason: "The CLI kept failing.".into(),
        },
    );
    assert_eq!(status(&repo), "paused");
    repo.service.kick_star_repairs().unwrap();
    assert_eq!(status(&repo), "failed");
    let item = repo
        .items()
        .into_iter()
        .find(|item| item.star_id == AGENT)
        .unwrap();
    assert_eq!(item.attempts, 1);
    assert_eq!(item.state, "in_round", "a new round took it");
    assert_ne!(
        item.execution_id.as_deref(),
        Some(claim.execution_id.as_str())
    );
}

#[test]
fn a_pulsation_taking_the_checkout_mid_round_publishes_nothing_and_costs_no_try() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER)], 1);
    let claim = repo.claim();
    repo.propose(
        &claim,
        "r1",
        json!([repo.upsert(
            AGENT,
            ORDER,
            "behavior",
            "An order total adds shipping to the subtotal.",
            "billing.order.Order.total",
            "return subtotal + shipping"
        )]),
    );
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
    let answer = repo
        .service
        .star_repair_settle(&claim, "Done.".into(), None);
    let NodeAnswer::Failed { error, .. } = &answer else {
        panic!("the pulsation owns the checkout");
    };
    assert!(error.contains("pulsation"));
    repo.finish(&claim, answer);
    let note = std::fs::read_to_string(repo.root.join("observatory/billing/order.md")).unwrap();
    assert!(!note.contains("An order total adds shipping to the subtotal."));
    let item = repo
        .items()
        .into_iter()
        .find(|item| item.star_id == AGENT)
        .unwrap();
    assert_eq!((item.state.as_str(), item.attempts), ("pending", 0));
}

#[test]
fn a_queue_of_another_branch_waits_until_the_checkout_is_on_it() {
    let repo = setup();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.com"],
        &["add", "."],
        &["commit", "-q", "-m", "initial"],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo.root)
                .status()
                .unwrap()
                .success()
        );
    }
    // The stale event names `HEAD`, the checkout is on `main`: nothing starts.
    repo.stale(&[(AGENT, ORDER)], 1);
    assert_eq!(repo.state_of(AGENT), "pending");
    assert!(repo.service.claim_next_pipeline_node().unwrap().is_none());
}

#[test]
fn quarantines_of_one_generation_share_its_sky_event_and_a_failed_last_try_quarantines_too() {
    let repo = setup();
    repo.service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO runtime_settings(key, value, updated_at) VALUES(?1, '1', 'now')",
            [MAX_STARS_SETTING],
        )
        .unwrap();
    repo.stale(&[(AGENT, ORDER), (HUMAN, ORDER)], 9);
    // Each round takes one Star and fails three times.
    for _ in 0..(2 * MAX_ATTEMPTS_PER_STAR) {
        repo.service.kick_star_repairs().unwrap();
        let claim = repo.claim();
        repo.finish(
            &claim,
            NodeAnswer::Failed {
                error: "The CLI exited.".into(),
                terminal_run_id: None,
            },
        );
    }
    assert_eq!(repo.state_of(AGENT), "quarantined");
    assert_eq!(repo.state_of(HUMAN), "quarantined");
    let db = repo.service.connection().unwrap();
    let events: Vec<String> = db
        .prepare("SELECT envelope_json FROM sky_events WHERE event='stars.quarantined'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(events.len(), 1, "one row per generation");
    assert!(
        events[0].contains(AGENT) && events[0].contains(HUMAN),
        "{events:?}"
    );
}

#[test]
fn a_failure_of_the_repair_queue_never_undoes_skys_events() {
    let repo = setup();
    repo.service
        .connection()
        .unwrap()
        .execute_batch("DROP TABLE star_repair_items")
        .unwrap();
    let mut db = repo.service.connection().unwrap();
    let tx = db.transaction().unwrap();
    crate::sky_host::events::emit_sky_events_and_docs_stale_in_tx(
        &tx,
        &SkyEventEnvelope {
            event: SkyEventKind::StarsStale,
            project_id: repo.project.clone(),
            branch_ref: "HEAD".into(),
            head_oid: "1111111111111111111111111111111111111111".into(),
            generation_seq: 3,
            cause: SkyEventCause {
                kind: SkyEventCauseKind::Reindex,
                paths: Vec::new(),
            },
            stars: vec![StarStateTransition {
                star_id: StarId(AGENT.to_owned()),
                constellation_id: ConstellationId(ORDER.to_owned()),
                previous_state: StarState::Verified,
                state: StarState::Stale,
            }],
        },
    )
    .unwrap();
    tx.commit().unwrap();
    let kept: i64 = db
        .query_row("SELECT count(*) FROM sky_events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

#[test]
fn q49_star_repair_schedules_the_default_batch_and_retains_one_overflow_item() {
    for count in [7, 8, 9] {
        let repo = setup();
        let path = repo.root.join("observatory/billing/order.md");
        let mut note = std::fs::read_to_string(&path).unwrap();
        let ids: Vec<_> = (0..count)
            .map(|n| format!("star_01JDXK3M9Q7Z4V8B2N6C5T1R2{n}"))
            .collect();
        for id in &ids {
            let block = star(
                id,
                "behavior",
                "Shipping belongs in the total.",
                "billing.order.Order.total",
                "return subtotal + shipping",
            );
            note = note.replace("## Human notes", &format!("{block}\n\n## Human notes"));
        }
        std::fs::write(&path, note).unwrap();
        let events: Vec<_> = ids.iter().map(|id| (id.as_str(), ORDER)).collect();
        repo.stale(&events, 1);
        let selected = count.min(8);
        let queued = repo.items();
        assert_eq!(
            queued
                .iter()
                .filter(|item| item.state == "in_round")
                .count(),
            selected
        );
        assert_eq!(
            queued.iter().filter(|item| item.state == "pending").count(),
            count - selected
        );
        let claim = repo.claim();
        let mut samples = [0u128; 9];
        let mut prompt = String::new();
        for elapsed in &mut samples {
            let start = std::time::Instant::now();
            prompt = repo.service.star_repair_context(&claim).unwrap().unwrap();
            *elapsed = start.elapsed().as_nanos();
        }
        samples.sort_unstable();
        let wire = serde_json::to_vec(&prompt).unwrap();
        eprintln!(
            "Q49 stars target={count} selected={selected} bytes={} capacity={} prompt_capacity={} median_ns={} ns_per_star={}",
            wire.len(),
            wire.capacity(),
            prompt.capacity(),
            samples[4],
            samples[4] / selected as u128
        );
        assert_eq!(prompt.matches("### Star ").count(), selected);
        assert_eq!(
            prompt.matches("Shipping belongs in the total.").count(),
            selected
        );
        assert!(prompt.contains("return subtotal + shipping"));
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(prompt.contains(id), i < selected);
        }
    }
}

#[test]
fn q49_star_repair_excerpt_keeps_the_cut_marker_within_the_byte_cap() {
    let dir = tempfile::tempdir().unwrap();
    for bytes in [6143, 6144, 6145] {
        // Two numbered lines, 8 prefix bytes and 1 newline each.
        let source = format!("{}\n{}\n", "a".repeat(6123), "b".repeat(bytes - 6123 - 18));
        std::fs::write(dir.path().join("test.rs"), source).unwrap();
        let excerpt = code_excerpt(dir.path(), "test.rs", None, 6144);
        eprintln!(
            "Q49 code target={bytes} bytes={} capacity={} cut={}",
            excerpt.len(),
            excerpt.capacity(),
            excerpt.contains("(cut)")
        );
        assert!(excerpt.len() <= 6144);
        assert_eq!(excerpt.contains("(cut)"), bytes > 6144);
        if bytes <= 6144 {
            assert_eq!(excerpt.len(), bytes);
        }
    }
}

#[test]
fn q49_only_unresolved_stars_go_back_and_a_conflict_survives_the_next_answer() {
    let repo = setup();
    repo.stale(&[(AGENT, ORDER), (BAD, ORDER)], 1);
    let first = repo.claim();
    let answer = repo.service.star_repair_settle(
        &first,
        format!("{AGENT}: conflict: preserve the carrier rule."),
        None,
    );
    assert_eq!(digest_names(&answer), [BAD]);
    repo.finish(&first, answer);
    let next = repo.claim();
    let prompt = repo.service.node_context(&next).unwrap().user;
    assert!(prompt.contains(BAD) && !prompt.contains(AGENT), "{prompt}");
    let answer =
        repo.service
            .star_repair_settle(&next, format!("{BAD}: conflict: confirm shipping."), None);
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    repo.finish(&next, answer);
    let reopened = PersistenceService::initialize(repo._dir.path()).unwrap();
    let approvals = reopened.star_repair_approvals(&repo.project).unwrap();
    assert_eq!(approvals.len(), 2);
    assert!(approvals.iter().any(|a| {
        a.item["conflict"]
            .as_str()
            .is_some_and(|s| s.contains("carrier rule"))
    }));
    assert_eq!(repo.state_of(AGENT), "parked");
    assert_eq!(repo.state_of(BAD), "parked");
}

#[test]
fn q49_large_repair_batch_bounds_the_digest_before_saving_a_return_round() {
    let repo = setup();
    PersistenceService::upsert_runtime_setting(
        &repo.service.connection().unwrap(),
        MAX_STARS_SETTING,
        "64",
    )
    .unwrap();
    let ids: Vec<_> = (0..64)
        .map(|n| format!("star_01JDXK3M9Q7Z4V8B2N6C5T1R{n:02}"))
        .collect();
    let events: Vec<_> = ids.iter().map(|s| (s.as_str(), ORDER)).collect();
    repo.stale(&events, 1);
    let first = repo.claim();
    assert_eq!(
        repo.items()
            .iter()
            .filter(|i| i.state == "in_round")
            .count(),
        64
    );
    let answer = repo
        .service
        .star_repair_settle(&first, "No proposals.".into(), None);
    repo.finish(&first, answer);
    let next = repo.claim();
    let digest = crate::persistence_service::pipeline_loops::round_of(
        &repo.service.connection().unwrap(),
        &next.node_run_id,
    )
    .unwrap()
    .unwrap();
    assert!(
        digest.truncated && digest.failed_tests.len() <= 20,
        "{} checks",
        digest.failed_tests.len()
    );
    assert!(digest.line_count() <= 80);
    assert!(serde_json::to_vec(&digest).unwrap().len() <= 16 * 1024);
    let prompt = repo.service.node_context(&next).unwrap().user;
    assert!(prompt.contains("Excerpt shortened"));
    assert_eq!(
        prompt.matches("### Star ").count(),
        64,
        "the batch is independent of the excerpt"
    );
}

#[test]
fn q49_star_repair_excerpt_only_reads_bounded_regular_project_code() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    for path in ["../outside.rs", ".env", "large.rs"] {
        let data = if path == "large.rs" {
            format!("private-probe{}", "x".repeat(3 * 1024 * 1024))
        } else {
            "private-probe".into()
        };
        std::fs::write(root.join(path), data).unwrap();
        let text = code_excerpt(&root, path, None, 64);
        assert!(
            !text.contains("private-probe") && text.len() <= 64,
            "{path}: {text}"
        );
    }
}
