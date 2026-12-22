use super::*;

fn reading(five: f64, week: f64, resets: i64) -> Value {
    json!({"info":{"unifiedWindows":{
        "five_hour":{"utilization":five,"resetsAt":resets},
        "seven_day":{"utilization":week,"resetsAt":resets}}}})
}

#[test]
fn a_full_window_blocks_a_new_cell_until_it_resets() {
    assert_eq!(quota_block(&Value::Null, 100), None);
    assert_eq!(quota_block(&reading(0.79, 0.89, 200), 100), None);
    let five = quota_block(&reading(0.80, 0.10, 200), 100).unwrap();
    assert!(five.contains("five_hour") && five.contains("200"), "{five}");
    assert!(
        quota_block(&reading(0.10, 0.90, 200), 100)
            .unwrap()
            .contains("seven_day")
    );
    // A window that has already reset is an old reading.
    assert_eq!(quota_block(&reading(0.99, 0.99, 200), 201), None);
    assert!(
        quota_block(&json!({"info":{"isUsingOverage":true}}), 100)
            .unwrap()
            .contains("extra usage")
    );
}

fn run(state: &Path) -> ClaudeRun {
    ClaudeRun {
        repo_root: state.to_path_buf(),
        state_dir: state.to_path_buf(),
        candidate: "a".repeat(40),
        wrapper: PathBuf::new(),
        claude: PathBuf::new(),
        mode: Mode::Rehearsal,
        explicit_candidate: false,
    }
}

#[test]
fn a_lost_attempt_keeps_its_reservation_and_a_finished_one_its_use() {
    let state = tempfile::tempdir().unwrap();
    let run = run(state.path());
    let mut allowance = Allowance::open(&run, "cli 1").unwrap();
    allowance.reserve("cell", 400_000).unwrap();
    allowance.save(&run).unwrap();
    // Interrupted here: the next process still sees the reservation.
    let mut allowance = Allowance::open(&run, "cli 1").unwrap();
    assert_eq!(allowance.total_committed(), 400_000);
    allowance.reserve("cell", 400_000).unwrap();
    allowance.settle("cell", 400_000, 50_000, true);
    assert_eq!(allowance.total_committed(), 450_000);
    assert_eq!(allowance.total_observed(), 50_000);
    allowance.reserve("other", 400_000).unwrap();
    allowance.settle("other", 400_000, 10_000, false);
    assert_eq!(allowance.total_committed(), 850_000);
    // A lost attempt that went past its reservation is charged in full.
    allowance.reserve("runaway", 400_000).unwrap();
    allowance.settle("runaway", 400_000, 520_000, false);
    assert_eq!(allowance.total_committed(), 1_370_000);
    assert!(
        allowance
            .reserve("too-big", AUTHORIZED_TOTAL_TOKENS)
            .is_err()
    );
    allowance.save(&run).unwrap();
    // A corrected candidate keeps the spending and gets its own diaries.
    let unnamed = ClaudeRun {
        candidate: "b".repeat(40),
        ..run.clone()
    };
    assert!(Allowance::open(&unnamed, "cli 1").is_err());
    let corrected = ClaudeRun {
        explicit_candidate: true,
        ..unnamed
    };
    assert_eq!(
        Allowance::open(&corrected, "cli 1")
            .unwrap()
            .total_committed(),
        1_370_000
    );
    assert_ne!(run.ledger_path("forge"), corrected.ledger_path("forge"));
    let measured = ClaudeRun {
        mode: Mode::Measured,
        ..run
    };
    assert!(Allowance::open(&measured, "cli 1").is_err());
}

#[test]
fn an_interrupted_attempt_gets_its_receipt_at_the_next_start() {
    let state = tempfile::tempdir().unwrap();
    let run = run(state.path());
    let telemetry = state.path().join("lost.jsonl");
    std::fs::write(
        &telemetry,
        r#"{"kind":"result","invocation":"a","usage":{"input_tokens":7,"output_tokens":3}}"#,
    )
    .unwrap();
    let mut allowance = Allowance::open(&run, "cli 1").unwrap();
    allowance.reserve("cell", 400_000).unwrap();
    allowance.pending = Some(Pending {
        cell: "cell".into(),
        ceiling: 400_000,
        telemetry,
    });
    allowance.save(&run).unwrap();

    let mut allowance = Allowance::open(&run, "cli 1").unwrap();
    recover(&run, &mut allowance).unwrap();
    assert!(allowance.pending.is_none());
    assert_eq!(allowance.total_committed(), 400_000);
    assert_eq!(allowance.total_observed(), 10);
    let receipt = std::fs::read_to_string(state.path().join("claude-attempts.jsonl")).unwrap();
    assert!(
        receipt.contains("interrupted before it settled"),
        "{receipt}"
    );
}

#[test]
fn a_second_runner_cannot_share_the_state_folder() {
    let state = tempfile::tempdir().unwrap();
    let held = lock_series(state.path()).unwrap();
    assert!(lock_series(state.path()).is_err());
    drop(held);
    assert!(lock_series(state.path()).is_ok());
}

#[test]
fn a_changed_path_belongs_to_its_crate_or_folder() {
    assert_eq!(
        owning_unit("crates/ikore-contracts/src/lib.rs"),
        "ikore-contracts"
    );
    assert_eq!(owning_unit("source/types/options.ts"), "source/types");
    assert_eq!(owning_unit("Cargo.toml"), ".");
}

#[test]
fn the_medium_plan_has_the_51_cells_of_the_series_with_one_profile() {
    let settings = medium_settings(&"c".repeat(40), Mode::Rehearsal);
    let trials = forge::medium_plan(&settings).unwrap();
    let count = |prefix: &str| trials.iter().filter(|t| t.id.starts_with(prefix)).count();
    assert_eq!(
        (count("medium-forge/R4/"), count("medium-forge/I0/")),
        (9, 9)
    );
    assert_eq!((count("medium-bb2/"), count("medium-bb3/")), (27, 6));
    assert_eq!(trials.len() + bb1_cells().len(), 54);
    assert!(trials.iter().all(|t| t.model == CLAUDE_PROFILE));
    // Each attempt fits its group as many times as the group has cells.
    for (group, cells) in [("forge", 18), ("bb2", 27), ("bb3", 6)] {
        assert_eq!(
            settings.budget.per_group_tokens[group],
            cells * settings.per_attempt
        );
    }
}
