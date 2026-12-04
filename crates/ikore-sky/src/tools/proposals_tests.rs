//! Normal regressions of preparation and publication (`ST-R07`, `ST-R08`, `ST-R14`–`ST-R16`,
//! `CO-R13`, `E11`, `4-Q53`, `4-Q56`). Each case would fail against a constant answer.

use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::coordinates::CoordinateSpec;
use crate::observatory::{ConstellationId, ConstellationType, StarId, StarKind, StarRevisionBase};
use crate::search::tests::published_observatory;
use crate::search::{HostSearchContext, SearchQuery};

const ORDER_NOTE: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const DECISIONS_NOTE: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D";
const TEST_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C";

struct Fixture {
    _dir: tempfile::TempDir,
    checkout: PathBuf,
    index: PathBuf,
    host: SkyToolHost,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let checkout = dir.path().join("checkout");
        published_observatory::seed_checkout(&checkout);
        let index = dir.path().join("index");
        let host = SkyToolHost::new();
        let fixture = Self {
            _dir: dir,
            checkout,
            index,
            host,
        };
        fixture.reattach();
        for step in ["exec-a", "exec-b"] {
            fixture
                .host
                .open_step(StepRegistration {
                    pulse_id: Some(format!("pulse_{step}")),
                    ..StepRegistration::own_project(ExecutionId(step.to_owned()), "proj-1", 3, 6)
                })
                .expect("open step");
        }
        fixture
    }

    /// Rebuilds the index from the Markdown on disk, as the host does after a publication.
    fn reattach(&self) {
        self.host
            .attach_project(ProjectSkySetup {
                project_id: "proj-1".to_owned(),
                checkout_root: self.checkout.clone(),
                index_data_dir: self.index.clone(),
                branch_ref: "main".to_owned(),
                head_oid: "head-1".to_owned(),
                recent_pulsations: vec!["pulse_exec-a".to_owned(), "pulse_initial".to_owned()],
            })
            .expect("attach");
    }

    fn note(&self, path: &str) -> String {
        fs::read_to_string(self.checkout.join("observatory").join(path)).expect("note")
    }

    fn publish(&self, step: &str) -> StagePublicationReport {
        publish_prepared_stage(&self.host, &ExecutionId(step.to_owned()), &mut NoProbe)
            .expect("publish")
    }
}

struct NoProbe;

impl PublicationProbe for NoProbe {
    fn record(&mut self, _event: PublicationPhaseEvent) {}
}

fn ctx(step: &str) -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-1".to_owned(),
        execution_id: step.to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

fn writer(capabilities: Vec<SkyCapability>) -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "writer".to_owned(),
        host_context_only: false,
        capabilities,
        query_limit: 3,
        proposal_limit: 6,
    }
}

fn full_writer() -> ExecutorSkyPolicy {
    use ConstellationType::{Component, Decision};
    use StarKind::{Behavior, Test};
    writer(vec![
        SkyCapability::ProposeStarsUpsert(StarKind::Decision),
        SkyCapability::ProposeStarsUpsert(Behavior),
        SkyCapability::ProposeStarsDelete(Test),
        SkyCapability::ProposeConstellationEnsure(Component),
        SkyCapability::ProposeConstellationEnsure(Decision),
        SkyCapability::ProposeConstellationInspect(Component),
        SkyCapability::ProposeConstellationInspect(Decision),
        SkyCapability::ProposeConstellationSetProse(Component),
        SkyCapability::Search(SearchQueryType::Kind),
    ])
}

fn decision(key: &str, text: &str) -> ProposeStarItem {
    ProposeStarItem::Upsert {
        key: key.to_owned(),
        constellation: ConstellationId(DECISIONS_NOTE.to_owned()),
        heading: "Decision".to_owned(),
        kind: StarKind::Decision,
        text: text.to_owned(),
        coordinates: None,
        also: Vec::new(),
        lines: Vec::new(),
        id: None,
        base: None,
    }
}

fn stars(
    fixture: &Fixture,
    step: &str,
    items: Vec<ProposeStarItem>,
    call: &str,
) -> Result<ProposeStarsResponse, ToolErrorEnvelope> {
    sky_propose_stars(
        &fixture.host,
        &ctx(step),
        &full_writer(),
        &ProposeStarsRequest { items },
        call,
    )
}

fn constellation(
    fixture: &Fixture,
    step: &str,
    request: ProposeConstellationRequest,
    call: &str,
) -> Result<ProposeConstellationResponse, ToolErrorEnvelope> {
    sky_propose_constellation(&fixture.host, &ctx(step), &full_writer(), &request, call)
}

fn decision_ids(fixture: &Fixture, step: &str, call: &str) -> Vec<String> {
    sky_search(
        &fixture.host,
        &ctx(step),
        &full_writer(),
        &crate::search::SearchRequest {
            queries: vec![SearchQuery::Kind {
                kinds: vec![StarKind::Decision],
                query: "integer cents billing".to_owned(),
            }],
        },
        call,
    )
    .expect("search")
    .results[0]
        .stars
        .iter()
        .map(|star| star.id.0.clone())
        .collect()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read")
}

#[test]
fn a_new_star_gets_its_id_now_stays_invisible_and_publishes_with_that_id() {
    let fixture = Fixture::new();
    let receipt = stars(
        &fixture,
        "exec-a",
        vec![decision(
            "rounding",
            "Totals round half up to the nearest cent.",
        )],
        "call-1",
    )
    .expect("prepare");
    assert!(receipt.rejected.is_empty(), "{:?}", receipt.rejected);
    let id = receipt.accepted[0].id.0.clone();
    assert!(id.starts_with("star_"));
    assert!(
        !decision_ids(&fixture, "exec-a", "s1").contains(&id),
        "invisible before publish"
    );
    assert!(!fixture.note("billing/decisions.md").contains(&id));

    let report = fixture.publish("exec-a");
    assert_eq!(report.published, ["rounding"]);
    assert_eq!(report.notes, ["billing/decisions.md"]);
    assert!(
        fixture
            .note("billing/decisions.md")
            .contains(&format!("> [!star] {id} · decision"))
    );
    let metadata = read(
        &fixture
            .checkout
            .join(format!("observatory/.sky/stars/{id}.md")),
    );
    assert!(
        metadata.starts_with(&format!("live {id} {DECISIONS_NOTE} ")),
        "{metadata}"
    );
    assert!(
        metadata.contains("pulse_exec-a"),
        "the step's pulsation is recorded"
    );
    fixture.reattach();
    assert!(decision_ids(&fixture, "exec-b", "s2").contains(&id));
}

#[test]
fn replays_return_the_same_receipt_and_corrections_keep_the_reserved_id() {
    let fixture = Fixture::new();
    let first = stars(
        &fixture,
        "exec-a",
        vec![decision("k", "Totals use cents.")],
        "c1",
    )
    .expect("first");
    let replay = stars(
        &fixture,
        "exec-a",
        vec![decision("k", "Totals use cents.")],
        "c1",
    )
    .expect("replay");
    assert_eq!(first, replay);
    let mismatch = stars(&fixture, "exec-a", vec![decision("k", "Other text.")], "c1")
        .expect_err("same call key, other arguments");
    assert_eq!(mismatch.error.code, ToolErrorCode::InvalidProposal);
    let corrected = stars(
        &fixture,
        "exec-a",
        vec![decision("k", "Totals use integer cents.")],
        "c2",
    )
    .expect("correction");
    assert_eq!(corrected.accepted[0].id, first.accepted[0].id);

    let ProposeStarItem::Upsert {
        key,
        constellation,
        heading,
        text,
        coordinates,
        also,
        lines,
        id,
        base,
        ..
    } = decision("k", "Totals use integer cents.")
    else {
        unreachable!()
    };
    let other_kind = ProposeStarItem::Upsert {
        key,
        constellation,
        heading,
        kind: StarKind::Behavior,
        text,
        coordinates,
        also,
        lines,
        id,
        base,
    };
    let changed = stars(&fixture, "exec-a", vec![other_kind], "c3").expect("admitted call");
    assert_eq!(changed.rejected[0].errors[0].code, "invalid_proposal");
}

#[test]
fn coordinate_failures_reject_the_item_and_quarantine_sticks_until_the_step_ends() {
    let fixture = Fixture::new();
    let behavior = |fp: &str| ProposeStarItem::Upsert {
        key: "fp-item".to_owned(),
        constellation: ConstellationId(ORDER_NOTE.to_owned()),
        heading: "Stars".to_owned(),
        kind: StarKind::Behavior,
        text: "Shipping is never negative.".to_owned(),
        coordinates: Some(CoordinateSpec::Concrete {
            path: "src/billing/order.py".to_owned(),
            symbol: Some("billing.order.Order.total".to_owned()),
            fp: fp.to_owned(),
        }),
        also: Vec::new(),
        lines: Vec::new(),
        id: None,
        base: None,
    };
    let first = stars(
        &fixture,
        "exec-a",
        vec![behavior("return missing_literal + 1")],
        "f1",
    )
    .expect("call");
    assert!(first.accepted.is_empty());
    assert_eq!(first.rejected[0].errors[0].code, "fp_not_found");
    assert_eq!(first.rejected[0].state, "unverified");
    let second = stars(
        &fixture,
        "exec-a",
        vec![behavior("return missing_literal + 2")],
        "f2",
    )
    .expect("call");
    assert_eq!(second.rejected[0].state, "quarantined");
    let valid = stars(
        &fixture,
        "exec-a",
        vec![behavior("return subtotal + shipping")],
        "f3",
    )
    .expect("call");
    assert!(valid.accepted.is_empty(), "quarantine sticks (4-Q56)");
    assert_eq!(valid.rejected[0].state, "quarantined");
    let other_step = stars(
        &fixture,
        "exec-b",
        vec![behavior("return subtotal + shipping")],
        "f4",
    )
    .expect("call");
    assert_eq!(other_step.accepted.len(), 1, "another step starts clean");
}

#[test]
fn structure_publishes_before_its_stars_and_reservations_are_shared_or_refused() {
    let fixture = Fixture::new();
    let ensure = |ty: ConstellationType| ProposeConstellationRequest::Ensure {
        key: "shipping-note".to_owned(),
        path: "billing/shipping.md".to_owned(),
        constellation_type: ty,
        title: "Shipping".to_owned(),
        region: Some("src/billing".to_owned()),
    };
    let a = constellation(
        &fixture,
        "exec-a",
        ensure(ConstellationType::Component),
        "e1",
    )
    .expect("ensure a");
    let b = constellation(
        &fixture,
        "exec-b",
        ensure(ConstellationType::Component),
        "e2",
    )
    .expect("ensure b");
    assert_eq!(a.status.as_deref(), Some("prepared"));
    assert_eq!(
        a.constellation, b.constellation,
        "compatible creations share the ID"
    );

    let star = ProposeStarItem::Upsert {
        key: "carrier".to_owned(),
        constellation: a.constellation.clone(),
        heading: "Stars".to_owned(),
        kind: StarKind::Behavior,
        text: "Carrier fees are added to shipping.".to_owned(),
        coordinates: Some(CoordinateSpec::Pending),
        also: Vec::new(),
        lines: Vec::new(),
        id: None,
        base: None,
    };
    let receipt = stars(&fixture, "exec-a", vec![star], "s1").expect("star in prepared note");
    assert!(receipt.rejected.is_empty(), "{:?}", receipt.rejected);
    let inspect = constellation(
        &fixture,
        "exec-b",
        ProposeConstellationRequest::Inspect {
            path: "billing/shipping.md".to_owned(),
            heading: None,
        },
        "i1",
    )
    .expect("a prepared note is readable only by steps that prepared it");
    assert_eq!(inspect.constellation, a.constellation);

    let report = fixture.publish("exec-a");
    assert_eq!(report.published, ["shipping-note", "carrier"]);
    let note = fixture.note("billing/shipping.md");
    assert!(note.contains(&format!("id: {}", a.constellation.0)));
    assert!(note.contains(&format!("{} · behavior", receipt.accepted[0].id.0)));
    let reused_key = constellation(
        &fixture,
        "exec-b",
        ensure(ConstellationType::Decision),
        "e3",
    )
    .expect_err("a known key for another destination");
    assert_eq!(reused_key.error.code, ToolErrorCode::InvalidProposal);
    let conflict = constellation(
        &fixture,
        "exec-b",
        ProposeConstellationRequest::Ensure {
            key: "shipping-decision".to_owned(),
            path: "billing/shipping.md".to_owned(),
            constellation_type: ConstellationType::Decision,
            title: "Shipping".to_owned(),
            region: Some("src/billing".to_owned()),
        },
        "e4",
    )
    .expect_err("another type at a published path");
    assert_eq!(conflict.error.code, ToolErrorCode::ConstellationConflict);
}

#[test]
fn an_inspection_debits_one_query_and_prose_with_a_stale_base_conflicts() {
    let fixture = Fixture::new();
    let inspected = constellation(
        &fixture,
        "exec-a",
        ProposeConstellationRequest::Inspect {
            path: "billing/order.md".to_owned(),
            heading: Some("Purpose".to_owned()),
        },
        "i1",
    )
    .expect("inspect");
    assert_eq!(
        inspected.text.as_deref(),
        Some("Order billing calculates the final amount due including shipping.")
    );
    assert_eq!(
        fixture
            .host
            .states()
            .budget(&ExecutionId("exec-a".to_owned()), 3)
            .expect("budget")
            .used,
        1
    );
    let prose =
        |base: crate::observatory::SectionRevisionBase| ProposeConstellationRequest::SetProse {
            key: "purpose".to_owned(),
            constellation: ConstellationId(ORDER_NOTE.to_owned()),
            heading: "Purpose".to_owned(),
            section_base: base,
            text: "Order billing calculates the final amount due including shipping and taxes."
                .to_owned(),
        };
    let stale = constellation(
        &fixture,
        "exec-a",
        prose(crate::observatory::SectionRevisionBase("d".repeat(64))),
        "p0",
    )
    .expect_err("stale base");
    assert_eq!(stale.error.code, ToolErrorCode::SectionConflict);
    let section_base = inspected.section_base.expect("base");
    constellation(&fixture, "exec-a", prose(section_base), "p1").expect("prepared");
    assert!(!fixture.note("billing/order.md").contains("and taxes"));
    fixture.publish("exec-a");
    assert!(
        fixture
            .note("billing/order.md")
            .contains("including shipping and taxes.")
    );
}

#[test]
fn a_delete_needs_the_stored_kind_grant_and_leaves_a_tombstone() {
    let fixture = Fixture::new();
    let view =
        crate::observatory::agent_stage::ObservatoryView::read(&fixture.checkout).expect("view");
    let crate::observatory::agent_stage::StarLookup::Live(star) = view
        .locate_star(&StarId(TEST_STAR.to_owned()))
        .expect("locate")
    else {
        panic!("the test Star is live");
    };
    let delete = |base: StarRevisionBase| ProposeStarItem::Delete {
        key: "remove-test".to_owned(),
        constellation: ConstellationId(ORDER_NOTE.to_owned()),
        id: StarId(TEST_STAR.to_owned()),
        base,
    };
    let stale = stars(
        &fixture,
        "exec-a",
        vec![delete(StarRevisionBase("d".repeat(64)))],
        "d0",
    )
    .expect("admitted");
    assert_eq!(stale.rejected[0].errors[0].code, "star_conflict");
    let receipt = stars(&fixture, "exec-a", vec![delete(star.base.clone())], "d1").expect("delete");
    assert_eq!(receipt.accepted[0].id.0, TEST_STAR);
    assert!(
        fixture.note("billing/order.md").contains(TEST_STAR),
        "searchable until publication"
    );
    fixture.publish("exec-a");
    assert!(!fixture.note("billing/order.md").contains(TEST_STAR));
    let tombstone = read(
        &fixture
            .checkout
            .join(format!("observatory/.sky/stars/{TEST_STAR}.md")),
    );
    assert!(tombstone.starts_with("tombstone "), "{tombstone}");
    let retired = stars(&fixture, "exec-b", vec![delete(star.base)], "d2").expect_err("retired");
    assert_eq!(retired.error.code, ToolErrorCode::RetiredStar);
}

#[test]
fn a_note_changed_after_preparation_rejects_only_the_conflicting_star() {
    let fixture = Fixture::new();
    let view =
        crate::observatory::agent_stage::ObservatoryView::read(&fixture.checkout).expect("view");
    let crate::observatory::agent_stage::StarLookup::Live(star) = view
        .locate_star(&StarId(TEST_STAR.to_owned()))
        .expect("locate")
    else {
        panic!("live");
    };
    stars(
        &fixture,
        "exec-a",
        vec![
            ProposeStarItem::Delete {
                key: "remove-test".to_owned(),
                constellation: ConstellationId(ORDER_NOTE.to_owned()),
                id: StarId(TEST_STAR.to_owned()),
                base: star.base,
            },
            decision("independent", "Discounts never exceed the subtotal."),
        ],
        "c1",
    )
    .expect("prepare");
    let path = fixture.checkout.join("observatory/billing/order.md");
    let edited = read(&path).replace(
        "Verifies that an order total combines item prices and shipping charges.",
        "Verifies that an order total adds item prices and shipping charges.",
    );
    fs::write(&path, edited).expect("human edit after preparation");
    let report = fixture.publish("exec-a");
    assert_eq!(report.published, ["independent"]);
    assert_eq!(
        report.rejected,
        [("remove-test".to_owned(), ToolErrorCode::StarConflict)]
    );
    assert!(fixture.note("billing/order.md").contains(TEST_STAR));
}

#[test]
fn the_proposal_limit_counts_distinct_keys_across_both_tools_and_cancel_drops_everything() {
    let fixture = Fixture::new();
    let items: Vec<ProposeStarItem> = (0..6)
        .map(|index| decision(&format!("k{index}"), "Totals use integer cents."))
        .collect();
    stars(&fixture, "exec-a", items, "l1").expect("six keys fit a limit of six");
    let over = constellation(
        &fixture,
        "exec-a",
        ProposeConstellationRequest::Ensure {
            key: "seventh".to_owned(),
            path: "billing/limits.md".to_owned(),
            constellation_type: ConstellationType::Component,
            title: "Limits".to_owned(),
            region: None,
        },
        "l2",
    )
    .expect_err("a seventh key");
    assert_eq!(over.error.code, ToolErrorCode::ProposalLimitExceeded);
    cancel_prepared_stage(&fixture.host, &ExecutionId("exec-a".to_owned()));
    let report = fixture.publish("exec-a");
    assert!(report.published.is_empty() && report.notes.is_empty());
}
