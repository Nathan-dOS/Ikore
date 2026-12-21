//! Offline byte and validation probes. Times are evidence only, never pass/fail thresholds.
#![allow(
    clippy::unwrap_used,
    reason = "Every probe constructs a known local wire value."
)]

use ikore_contracts::{
    app_actions::{InboundMessageV1, OriginEnvelopeV1},
    component_tree::{ComponentTreeV1, ComponentV1, Tone, TreeProfile, TreeProvenance},
    identity::{AgentId, PipelineExecutionId, PipelineId},
};
use ikore_core::pipeline_files::digest::*;
use serde_json::json;
use std::time::Instant;

fn sample(label: &str, target: usize, wire: Vec<u8>, validate: impl Fn() -> bool, want: bool) {
    let mut ns = [0u128; 9];
    for elapsed in &mut ns {
        let start = Instant::now();
        let ok = std::hint::black_box(validate());
        *elapsed = start.elapsed().as_nanos();
        assert_eq!(
            ok,
            want,
            "{label} target {target} serialized {}",
            wire.len()
        );
    }
    ns.sort_unstable();
    eprintln!(
        "Q49 {label} target={target} bytes={} capacity={} median_ns={} accepted={want}",
        wire.len(),
        wire.capacity(),
        ns[4]
    );
}

#[test]
fn q49_aggregate_cards_and_trees_count_json_bytes_across_valid_fields() {
    for cards in [1, 4] {
        for target in [262_143, 262_144, 262_145] {
            let make = |bytes: usize| {
                let mut root = vec![];
                let parts = 8 / cards;
                for n in 0..cards {
                    let children = (0..parts)
                        .map(|i| {
                            let size = bytes / 8 + usize::from(n * parts + i < bytes % 8);
                            ComponentV1::Callout {
                                tone: Tone::Info,
                                text: "a".repeat(size),
                            }
                        })
                        .collect();
                    root.push(ComponentV1::CheckpointCard {
                        title: "Review".into(),
                        summary: None,
                        tone: Tone::Info,
                        children,
                    });
                }
                ComponentTreeV1 {
                    schema_version: 1,
                    provenance: TreeProvenance::AgentWritten,
                    root,
                }
            };
            let tree = make(target - serde_json::to_vec(&make(0)).unwrap().len());
            let wire = serde_json::to_vec(&tree).unwrap();
            assert_eq!(wire.len(), target);
            sample(
                if cards == 1 { "card" } else { "tree" },
                target,
                wire,
                || tree.validate(TreeProfile::CheckpointReview).is_empty(),
                target <= 262_144,
            );
        }
    }
}

#[test]
fn q49_aggregate_messages_include_host_origin_and_escaped_payloads() {
    for target in [65_535, 65_536, 65_537] {
        let make = |bytes: usize| {
            InboundMessageV1::new(
                OriginEnvelopeV1::new(
                    PipelineId::try_new("producer").unwrap(),
                    PipelineExecutionId::try_new("run-1").unwrap(),
                    AgentId::try_new("sender").unwrap(),
                    1_700_000_000_123,
                ),
                [
                    ("note".into(), json!("ação\n")),
                    ("nested".into(), json!({"body":"x".repeat(bytes)})),
                ]
                .into(),
            )
        };
        let message = make(target - serde_json::to_vec(&make(0)).unwrap().len());
        let wire = serde_json::to_vec(&message).unwrap();
        assert_eq!(wire.len(), target);
        sample(
            "message",
            target,
            wire,
            || message.validate().is_empty(),
            target <= 65_536,
        );
    }
}

#[test]
fn q49_digest_limits_apply_to_the_serialized_excerpt_and_its_cut_marker() {
    for target in [MAX_DIGEST_BYTES - 1, MAX_DIGEST_BYTES, MAX_DIGEST_BYTES + 1] {
        let make = |n: usize| {
            (0..48)
                .map(|i| "x".repeat(1 + n / 48 + usize::from(i < n % 48)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let base = serde_json::to_vec(&from_reviewer(&make(0))).unwrap().len();
        let input = make(target - base);
        let excerpt = from_reviewer(&input);
        let wire = serde_json::to_vec(&excerpt).unwrap();
        assert!(wire.len() <= MAX_DIGEST_BYTES);
        assert_eq!(excerpt.truncated, target > MAX_DIGEST_BYTES);
        if !excerpt.truncated {
            assert_eq!(wire.len(), target);
        }
        sample(
            "digest",
            target,
            wire,
            || excerpt.validate(MAX_DIGEST_LINES).is_empty(),
            true,
        );
    }
    for count in [79, 80, 81] {
        let input = "line\n".repeat(count);
        let digest = from_reviewer(&input);
        assert_eq!(digest.line_count(), count.min(80));
        assert_eq!(digest.truncated, count > 80);
        sample(
            "lines",
            count,
            serde_json::to_vec(&digest).unwrap(),
            || digest.validate(80).is_empty(),
            true,
        );
    }
    for bytes in [399, 400, 401] {
        let input = format!("🛠{}", "a".repeat(bytes - 4));
        let digest = from_reviewer(&input);
        let line = digest.reviewer_opinion.as_ref().unwrap();
        assert!(
            line.len() <= 400,
            "the marker must fit in the same line budget"
        );
        assert_eq!(digest.truncated, bytes > 400);
        sample(
            "line",
            bytes,
            serde_json::to_vec(&digest).unwrap(),
            || digest.validate(80).is_empty(),
            true,
        );
    }
    let escaped = from_invalid_artifact(
        "object",
        &"\u{1}"
            .repeat(400)
            .lines()
            .cycle()
            .take(20)
            .collect::<Vec<_>>()
            .join("\n"),
    );
    assert!(escaped.truncated && serde_json::to_vec(&escaped).unwrap().len() <= MAX_DIGEST_BYTES);
}

#[test]
fn q49_command_excerpts_report_line_loss_and_bound_the_formatted_heading() {
    for output in [
        "test x ... FAILED\n---- x stdout ----\n1\n2\n3\n4\n5\n6\n7",
        "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13",
    ] {
        assert!(from_check_output("check", output).truncated, "{output}");
    }
    let command = from_check_output(&"x".repeat(400), "error: x");
    assert!(command.truncated);
    assert!(
        command
            .build_error
            .unwrap()
            .lines()
            .all(|line| line.len() <= 400)
    );
    let digest = from_reviewer(&"a\n".repeat(50_000));
    assert_eq!(digest.line_count(), 80);
    assert!(digest.truncated);
}

#[cfg(windows)]
#[test]
fn q49_calibration_is_offline_capped_and_resumable_with_no_synthetic_quality_credit() {
    use ikore_test_support::f28_bench::{
        consumption::{CellStatus, FailureKind, Ledger},
        limits::*,
    };
    let temp = tempfile::tempdir().unwrap();
    let run = |name: &str| temp.path().join(name);
    let mut settings = Settings::rehearsal("c".repeat(40));
    let trials = plan(&settings).unwrap();
    assert_eq!(trials.len(), 24);
    let mut seen = std::collections::BTreeSet::new();
    let ledger = execute(&run("full"), &settings, |trial, cap| {
        assert!(seen.insert(trial.id.clone()));
        assert_eq!(cap, 100_000);
        assert_eq!(trial.digest.len(), 64);
        let input = fixture(trial).unwrap();
        assert!(input.contains("shipping"));
        Ok(Observation {
            tokens: Some(123),
            elapsed_ms: 5,
            answers: trial.reference(),
            rejected: vec![],
        })
    })
    .unwrap();
    assert_eq!(seen.len(), 24);
    assert!(
        ledger
            .cells
            .iter()
            .all(|cell| matches!(&cell.status,CellStatus::Done{result,..}
        if result["mode"]=="rehearsal" && result["lost"]==0 && result["correct"]==result["items"]))
    );
    let mut cut = ledger.clone();
    cut.cells.remove(2);
    cut.cells[3].status = CellStatus::Running;
    cut.save(&run("recover")).unwrap();
    let mut attempts = 0;
    let recovered = execute(&run("recover"), &settings, |trial, _| {
        attempts += 1;
        Ok(Observation {
            tokens: None,
            elapsed_ms: 8,
            answers: vec![],
            rejected: trial.reference(),
        })
    })
    .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(recovered.cells.len(), 24);
    assert_eq!(recovered.cells[4].attempts, 2);
    for i in [2, 4] {
        assert!(
            matches!(&recovered.cells[i].status,CellStatus::Done{result,..}
        if result["rejected"]==result["items"] && result["correct"]==0)
        );
    }
    let stopped = execute(&run("quota"), &settings, |_, _| Err(FailureKind::Quota)).unwrap();
    assert!(stopped.stopped.is_some());
    assert_eq!(stopped.cells.iter().map(|c| c.attempts).sum::<u32>(), 1);
    let empty = execute(&run("empty"), &settings, |_, _| {
        Ok(Observation {
            tokens: None,
            elapsed_ms: 1,
            answers: vec![],
            rejected: vec![],
        })
    })
    .unwrap();
    assert!(empty.cells.iter().all(|c| matches!(
        c.status,
        CellStatus::Failed {
            kind: FailureKind::EmptyOutput,
            ..
        }
    )));
    let mut bad = ledger;
    bad.cells[0].group = "wrong".into();
    bad.save(&run("bad")).unwrap();
    let never = |_: &Trial, _: u64| -> Result<Observation, FailureKind> {
        panic!("driver must remain closed")
    };
    assert!(execute(&run("bad"), &settings, never).is_err());
    std::fs::write(run("invalid"), "{").unwrap();
    assert!(execute(&run("invalid"), &settings, never).is_err());
    settings.budget.total_tokens = 99_999;
    let over: Ledger = execute(&run("stop"), &settings, never).unwrap();
    assert!(over.stopped.is_some());
    assert!(execute(&run("full"), &settings, never).is_err());
    settings.budget.total_tokens = 150_000;
    let remaining = execute(&run("unknown"), &settings, |t, _| {
        Ok(Observation {
            tokens: None,
            elapsed_ms: 3,
            answers: t.reference(),
            rejected: vec![],
        })
    })
    .unwrap();
    assert_eq!(remaining.cells.iter().map(|c| c.attempts).sum::<u32>(), 1);
    assert!(remaining.stopped.is_some());
}

#[cfg(windows)]
#[test]
fn q49_same_input_digest_does_not_make_a_receipt_transferable_across_models() {
    use ikore_test_support::f28_bench::limits::*;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("paired.json");
    let s = Settings::rehearsal("c".repeat(40));
    let trials = plan(&s).unwrap();
    assert_eq!(trials[0].digest, trials[1].digest);
    assert_ne!(trials[0].model, trials[1].model);
    let mut l = execute(&p, &s, |t, _| {
        Ok(Observation {
            tokens: Some(1),
            elapsed_ms: 1,
            answers: t.reference(),
            rejected: vec![],
        })
    })
    .unwrap();
    l.cells[0].status = l.cells[1].status.clone();
    l.save(&p).unwrap();
    assert!(execute(&p, &s, |_, _| panic!("misattributed receipt")).is_err());
}
