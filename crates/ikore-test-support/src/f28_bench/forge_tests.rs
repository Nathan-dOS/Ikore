//! Full offline plan, including interruptions. No provider or user workspace.
#![allow(
    clippy::unwrap_used,
    reason = "Fixture identities and expected outcomes are asserted here."
)]
use super::*;
use tempfile::tempdir;

fn run_settings() -> Settings {
    Settings {
        candidate: "0123456789abcdef0123456789abcdef01234567".into(),
        driver: "fixture-v1".into(),
        strong: "offline-large".into(),
        light: "offline-small".into(),
        mode: Mode::Rehearsal,
        per_attempt: 1000,
        budget: Budget {
            total_tokens: 200_000,
            per_group_tokens: groups().map(|s| (s.to_owned(), 90_000)).collect(),
        },
    }
}

fn fixture(c: &Trial) -> Observation {
    let mut o = Observation {
        base: c.base,
        isolated: true,
        first_questions: 2,
        questions: 3,
        ready_ms: 25,
        active_ms: 22,
        covered: 4,
        criteria: 4,
        approval_count: 1,
        roles: BTreeMap::from([(
            "planner".into(),
            Usage {
                input: Some(90),
                output: Some(10),
                cached: Some(0),
            },
        )]),
        ..Default::default()
    };
    if let Some(case) = c.case {
        o.mark = Some(match (case, c.base) {
            (Case::Fits, _) => Mark::Fits,
            (Case::Breaks, Some(Base::A)) => {
                o.rule = c.rule.clone();
                Mark::Breaks
            }
            _ => Mark::Extends,
        });
        o.not_checked = c.base != Some(Base::A);
        o.destination = Some(c.path.clone());
        o.source_unit = c.from.clone();
        o.target_unit = c.to.clone();
    }
    if let Some(route) = c.route {
        o.dated = route == Route::Fast;
        o.has_alternative = route == Route::Full;
        o.risk_compared = o.has_alternative;
        o.avoids_break = o.has_alternative;
        o.decision_recorded = true;
        o.forecast = Reach {
            files: BTreeSet::from(["source".into(), "target".into()]),
            modules: BTreeSet::from(["caller".into(), "callee".into()]),
            features: BTreeSet::from(["other".into()]),
        };
        o.delivery = Some(Reach {
            files: BTreeSet::from(["source".into(), "tests".into()]),
            modules: BTreeSet::from(["caller".into()]),
            features: BTreeSet::from(["other".into(), "downstream".into()]),
        });
    }
    o
}

fn deliver(c: &Trial, _limit: u64) -> Result<Measured, FailureKind> {
    Ok(Measured {
        tokens: Some(100),
        observation: Some(fixture(c)),
    })
}

#[test]
fn all_pairs_rehearse_once_and_report_omissions_and_excess_against_delivery() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("run.json");
    let settings = run_settings();
    let mut seen = BTreeSet::new();
    let result = execute(&path, &settings, |c, limit| {
        assert_eq!(limit, 1000);
        assert!(seen.insert(c.id.clone()));
        deliver(c, limit)
    })
    .unwrap();
    assert_eq!(seen.len(), 111);
    assert_eq!(
        result.cells.iter().filter(|c| c.group == "forge").count(),
        45
    );
    assert_eq!(result.cells.iter().filter(|c| c.group == "bb2").count(), 54);
    assert_eq!(result.cells.iter().filter(|c| c.group == "bb3").count(), 12);
    assert!(result.missing().is_empty());
    for c in &result.cells {
        let CellStatus::Done { result, .. } = &c.status else {
            panic!("unexpected failure in {}", c.id);
        };
        assert_eq!(result["mode"], "rehearsal");
        assert_eq!(result["correct"], true, "{}", c.id);
        if c.group == "bb3" {
            assert_eq!(
                result["reach"]["files"],
                json!({"hit":1,"missed":1,"extra":1})
            );
            assert_eq!(result["reach"]["modules"]["extra"], 1);
            assert_eq!(result["reach"]["features"]["missed"], 1);
        }
    }
    let repeated = execute(&path, &settings, |_, _| panic!("replayed a finished cell")).unwrap();
    assert_eq!(repeated, result);
    let mut other = settings.clone();
    other.mode = Mode::Measured;
    assert!(
        execute(&path, &other, |_, _| panic!(
            "mixed simulated and measured data"
        ))
        .is_err()
    );
}

#[test]
fn false_clearance_wrong_rules_carryover_and_missing_delivery_are_not_success() {
    let plan = plan(&run_settings()).unwrap();
    for c in &plan {
        let mut o = fixture(c);
        if c.to.is_some() {
            let mut reversed = fixture(c);
            std::mem::swap(&mut reversed.source_unit, &mut reversed.target_unit);
            assert_eq!(score(c, &reversed, Mode::Rehearsal)["correct"], false);
        }
        if c.route.is_some() {
            o.delivery = None;
        } else if c.base == Some(Base::A) && c.case == Some(Case::Breaks) {
            o.rule = Some("wrong".into());
        } else if matches!(c.base, Some(Base::B | Base::C)) {
            o.not_checked = false;
        } else {
            o.isolated = false;
        }
        assert_eq!(score(c, &o, Mode::Rehearsal)["correct"], false, "{}", c.id);
    }
}

#[test]
fn missing_cell_is_repaired_interruption_repeats_once_and_a_malformed_resume_never_calls() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("run.json");
    let settings = run_settings();
    let mut l = open(&path, &settings, &plan(&settings).unwrap()).unwrap();
    let absent = l.cells.pop().unwrap().id;
    let Next::Run(first) = l.next_cell() else {
        panic!("no trial")
    };
    l.save(&path).unwrap();
    let mut order = vec![];
    let l = execute(&path, &settings, |c, n| {
        order.push(c.id.clone());
        deliver(c, n)
    })
    .unwrap();
    assert_eq!(order.first(), Some(&first));
    assert_eq!(order.last(), Some(&absent));
    assert_eq!(l.cells[0].attempts, 2);
    let mut twice = l.clone();
    twice.cells[0].status = CellStatus::Running;
    twice.save(&path).unwrap();
    let done = execute(&path, &settings, |_, _| panic!("third attempt")).unwrap();
    assert_eq!(done.missing()["forge"], 1);
    std::fs::write(&path, "{").unwrap();
    assert!(execute(&path, &settings, |_, _| panic!("corrupt journal")).is_err());
    let mut wrong = l.clone();
    wrong.budget.total_tokens += 1;
    wrong.save(&path).unwrap();
    assert!(execute(&path, &settings, |_, _| panic!("broader budget")).is_err());
    wrong = l.clone();
    wrong.cells.push(l.cells[0].clone());
    wrong.save(&path).unwrap();
    assert!(execute(&path, &settings, |_, _| panic!("duplicate")).is_err());
}

#[test]
fn quota_empty_output_cli_outage_and_caps_have_distinct_durable_results() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("run.json");
    let mut settings = run_settings();
    let mut calls = 0;
    let l = execute(&path, &settings, |c, limit| {
        calls += 1;
        match calls {
            1 => Ok(Measured {
                tokens: None,
                observation: None,
            }),
            2 => Err(FailureKind::CliDown),
            4 => Err(FailureKind::Quota),
            _ => deliver(c, limit),
        }
    })
    .unwrap();
    assert_eq!(calls, 4);
    assert!(matches!(
        l.cells[0].status,
        CellStatus::Failed {
            kind: FailureKind::EmptyOutput,
            ..
        }
    ));
    assert!(matches!(
        l.cells[1].status,
        CellStatus::Failed {
            kind: FailureKind::CliDown,
            ..
        }
    ));
    assert!(l.stopped.is_some());
    assert_eq!(l.missing().values().sum::<usize>(), 110);
    execute(&path, &settings, |_, _| panic!("called after quota")).unwrap();
    settings.budget.total_tokens = 1100;
    let cap = temp.path().join("cap.json");
    let stopped = execute(&cap, &settings, deliver).unwrap();
    assert!(stopped.stopped.is_some());
    assert_eq!(stopped.missing().values().sum::<usize>(), 109);
    settings.budget.total_tokens = 3000;
    settings.budget.per_group_tokens.insert("forge".into(), 999);
    let below = execute(&temp.path().join("group.json"), &settings, |_, _| {
        panic!("over sub-cap")
    })
    .unwrap();
    assert!(below.stopped.is_some());
    assert_eq!(below.missing().values().sum::<usize>(), 111);
    let mut l = open(&cap, &run_settings(), &plan(&run_settings()).unwrap());
    assert!(l.is_err());
    settings.budget.total_tokens = 1000;
    settings
        .budget
        .per_group_tokens
        .insert("forge".into(), 2000);
    let crash = temp.path().join("crash.json");
    l = open(&crash, &settings, &plan(&settings).unwrap());
    let mut next = l.unwrap();
    assert!(matches!(next.next_cell(), Next::Run(_)));
    next.save(&crash).unwrap();
    let stopped = execute(&crash, &settings, |_, _| {
        panic!("interruption spent its reservation")
    })
    .unwrap();
    assert!(stopped.stopped.is_some());
}

#[test]
fn a_live_attempt_cannot_be_replayed_by_a_second_executor() {
    use std::sync::Barrier;
    let dir = tempdir().unwrap();
    let path = dir.path().join("paired.json");
    let settings = run_settings();
    let entered = Barrier::new(2);
    let release = Barrier::new(2);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            execute(&path, &settings, |_, _| {
                entered.wait();
                release.wait();
                Err(FailureKind::Quota)
            })
        });
        entered.wait();
        let running = std::fs::read(&path).unwrap();
        let mut calls = 0;
        let second = execute(&path, &settings, |_, _| {
            calls += 1;
            Err(FailureKind::Quota)
        });
        let after = std::fs::read(&path).unwrap();
        release.wait();
        let ledger = first.join().unwrap().unwrap();
        assert_eq!(calls, 0);
        assert!(second.is_err());
        assert_eq!(running, after);
        assert_eq!(ledger.cells[0].attempts, 1);
        assert!(ledger.stopped.is_some());
        let resumed = execute(&path, &settings, |_, _| panic!("quota")).unwrap();
        assert_eq!(resumed.cells, ledger.cells);
    });
}

#[test]
fn q49_measured_recovery_cannot_recreate_a_missing_reservation() {
    // No measured result is produced. Simulate a truncated journal before dispatch.
    let dir = tempdir().unwrap();
    let p = dir.path().join("unsafe.json");
    let mut s = run_settings();
    s.mode = Mode::Measured;
    let mut l = open(&p, &s, &plan(&s).unwrap()).unwrap();
    assert!(matches!(l.next_cell(), Next::Run(_)));
    l.cells.remove(0);
    l.save(&p).unwrap();
    let bytes = std::fs::read(&p).unwrap();
    assert!(
        execute(&p, &s, |_, _| panic!(
            "lost reservation was treated as available"
        ))
        .is_err()
    );
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
}

#[test]
fn q49_forge_refuses_the_receipt_of_a_different_repetition() {
    let dir = tempdir().unwrap();
    let p = dir.path().join("paired.json");
    let s = run_settings();
    let mut l = execute(&p, &s, deliver).unwrap();
    let receipt = l.cells[1].status.clone();
    assert_ne!(l.cells[0].id, l.cells[1].id);
    l.cells[0].status = receipt;
    l.save(&p).unwrap();
    assert!(execute(&p, &s, |_, _| panic!("misattributed receipt")).is_err());
}
