#![allow(
    clippy::unwrap_used,
    reason = "A fixture that is wrong fails the test at once"
)]

use ikore_contracts::architecture::{
    CHARGE_ESTIMATE_SCHEMA_VERSION, ChargeExclusionV1, ChargeSampleV1,
};
use ikore_core::persistence_service::ChargeBatchView;

use super::*;

pub(crate) fn estimate(sampled: bool, spent: Option<u64>) -> ChargeEstimateV1 {
    let counts = ChargeCountsV1 {
        eligible_files: 2_430,
        public_symbols: 1_900,
        symbols_without_star: 1_240,
        regions: 38,
        batches: 104,
        passes: 2,
        symbols_per_batch: 12,
        excluded: vec![ChargeExclusionV1 {
            reason: ExclusionReason::Binary,
            files: 9,
            examples: vec!["assets/logo.png".into()],
        }],
    };
    let sample = ChargeSampleV1 {
        batches: 2,
        symbols: 24,
        duration_ms: 360_000,
        tokens: spent,
    };
    let mut left = counts.clone();
    left.symbols_without_star -= sample.symbols;
    ChargeEstimateV1 {
        schema_version: CHARGE_ESTIMATE_SCHEMA_VERSION,
        estimate: sampled.then(|| ChargeEstimateV1::project(&left, &sample)),
        sample: sampled.then_some(sample),
        counts,
    }
}

pub(crate) fn charge(state: ChargeState) -> ProjectChargeView {
    ProjectChargeView {
        id: "charge".into(),
        branch_ref: "main".into(),
        head_oid: "head".into(),
        state,
        paused: false,
        pause_reason: None,
        may_exceed_quota: false,
        token_ceiling: None,
        estimate: estimate(!matches!(state, ChargeState::Sampling), Some(48_000)),
        note: None,
        batches: Vec::new(),
        commits: Vec::new(),
    }
}

fn batch(seq: u32, phase: &str, state: &str) -> ChargeBatchView {
    ChargeBatchView {
        seq,
        phase: phase.into(),
        execution_id: format!("exec-{seq}"),
        symbols: 12,
        state: state.into(),
        tokens: None,
        duration_ms: None,
    }
}

fn desk(reading: ChargeReading) -> ChargeDesk {
    ChargeDesk {
        reading: Some(reading),
        ..Default::default()
    }
}

fn with(charge: ProjectChargeView) -> ChargeDesk {
    desk(ChargeReading {
        consent: BrownfieldConsentState::Granted,
        count: None,
        charge: Some(charge),
    })
}

const NOBODY: fn(&str) -> Option<Option<String>> = |_| None;

#[test]
fn nothing_is_asked_before_the_consent_nor_spent_before_the_count() {
    assert_eq!(ChargeDesk::default().stage(NOBODY), Stage::Unknown);
    let mut desk = desk(ChargeReading {
        consent: BrownfieldConsentState::NotDecided,
        count: None,
        charge: None,
    });
    assert_eq!(desk.stage(NOBODY), Stage::Consent);
    desk.reading = Some(ChargeReading {
        consent: BrownfieldConsentState::Granted,
        count: Some(estimate(false, None)),
        charge: None,
    });
    assert_eq!(desk.stage(NOBODY), Stage::Ready);
    desk.open = true;
    assert_eq!(
        desk.stage(NOBODY),
        Stage::Count(Box::new(estimate(false, None)))
    );
    // Without an index there is no count, and the button that asks for it still says something.
    desk.reading.as_mut().unwrap().count = None;
    assert_eq!(desk.stage(NOBODY), Stage::Uncounted { reading: false });
    // The branch is asked about before anything else.
    let crossing = Crossing {
        branch: "feat/x".into(),
        main: "main".into(),
        from_consent: false,
        here: Some("feat/x".into()),
    };
    desk.crossing = Some(crossing.clone());
    assert_eq!(desk.stage(NOBODY), Stage::Branch(crossing));
}

#[test]
fn a_charge_goes_from_the_sample_to_a_yes_and_through_its_layers() {
    let mut sampling = charge(ChargeState::Sampling);
    sampling.batches = vec![
        batch(1, "sample", "completed"),
        batch(2, "sample", "running"),
    ];
    assert_eq!(
        with(sampling).stage(NOBODY),
        Stage::Sample { done: 1, of: 2 }
    );
    assert!(matches!(
        with(charge(ChargeState::AwaitingConfirmation)).stage(NOBODY),
        Stage::Confirm(_)
    ));
    let mut stars = charge(ChargeState::Layer2);
    stars.batches = vec![
        batch(1, "sample", "completed"),
        batch(3, "layer_2", "completed"),
        batch(4, "layer_2", "failed"),
        batch(5, "layer_2", "running"),
    ];
    let Stage::Layer(layer) = with(stars).stage(NOBODY) else {
        panic!("the Stars are a layer");
    };
    // Only what this layer finished counts, over what the sample left.
    assert_eq!((layer.number, layer.done, layer.of), (2, 12, 1_216));
    assert!(layer.part.is_some_and(|part| part > 0.0 && part < 0.02));
    // Over or stopped, the button is there again.
    for state in [ChargeState::Done, ChargeState::Stopped] {
        assert_eq!(with(charge(state)).stage(NOBODY), Stage::Ready);
    }
}

#[test]
fn a_charge_held_by_the_quota_says_so_and_a_paused_one_says_why() {
    let mut held = charge(ChargeState::Layer2);
    held.batches = vec![batch(7, "layer_2", "running")];
    let desk = with(held.clone());
    let waits = |id: &str| (id == "exec-7").then(|| Some("15:00".to_owned()));
    let Stage::Quota { until, layer } = desk.stage(waits) else {
        panic!("it waits for the quota");
    };
    assert_eq!(until.as_deref(), Some("15:00"));
    assert_eq!(layer.unwrap().number, 2);
    // A pause of the developer wins: it does not go on by itself.
    held.paused = true;
    held.pause_reason = Some("Paused by the developer.".into());
    let Stage::Paused { reason, .. } = with(held).stage(waits) else {
        panic!("it is paused");
    };
    assert_eq!(reason, "Paused by the developer.");
}

#[test]
fn the_words_say_the_count_the_measure_and_what_nobody_measured() {
    let measured = estimate(true, Some(48_000));
    assert_eq!(
        count_words(&measured.counts),
        "1,240 public symbols in 38 folders have no Star yet. Counting them cost nothing."
    );
    let (sample, rest) = measure_words(&measured);
    assert!(sample.contains("24 symbols in 6 min"), "{sample}");
    assert!(
        rest.contains("1,216 symbols") && rest.contains("tokens"),
        "{rest}"
    );
    // A CLI that says nothing about its use leaves the cost unknown: it is never made up.
    let (sample, rest) = measure_words(&estimate(true, None));
    assert!(
        sample.ends_with("did not say how many tokens it used."),
        "{sample}"
    );
    assert!(rest.contains("at a cost nobody can say"), "{rest}");
}

#[test]
fn numbers_have_their_thousands_apart_and_the_right_plural() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(12_312), "12,312");
    assert_eq!(thousands(1_000_000), "1,000,000");
    assert_eq!(counted(1, "note", "notes"), "1 note");
    assert_eq!(counted(2_003, "note", "notes"), "2,003 notes");
}
