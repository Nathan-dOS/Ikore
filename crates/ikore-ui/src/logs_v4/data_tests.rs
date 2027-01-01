#![allow(
    clippy::unwrap_used,
    reason = "Fixtures written by hand fail at once when one is wrong"
)]

use ikore_core::persistence_service::{LogTokens, LogWait};

use super::*;

const START: Ms = 1_766_232_000_000;

fn run(id: &str, agent: &str, execution: Option<&str>, at: Ms) -> LogRun {
    LogRun {
        id: id.into(),
        api: false,
        execution_id: execution.map(str::to_owned),
        number: execution.map(|_| 38),
        pipeline_id: Some("implementation".into()),
        pipeline: "Implementation".into(),
        branch: Some("feat/canvas-zoom".into()),
        title: None,
        agent_id: agent.to_lowercase(),
        agent: agent.into(),
        role: None,
        backend: Some("codex".into()),
        model: Some("codex".into()),
        provider: None,
        status: LogRunStatus::Done,
        start_ms: at,
        end_ms: Some(at + 4 * MINUTE),
        exit_code: None,
        error: None,
        tokens: Some(LogTokens {
            input: 80_000,
            output: 2_000,
            total: 82_000,
            partial: false,
        }),
        turn_tokens: vec![Some(30_000), Some(52_000)],
        cost_usd: None,
        summary: None,
        waits: Vec::new(),
        agent_run_id: None,
    }
}

fn event(run: &str, order: u64, at: Ms, kind: TimelineEventKind, text: &str) -> LogEvent {
    LogEvent {
        run_id: run.into(),
        at_ms: at,
        order,
        kind,
        text: text.into(),
        step: None,
        excerpt: None,
        source: None,
        data: None,
    }
}

fn call(run: &str, order: u64, at: Ms, tool: ToolKind, name: &str, target: &str) -> LogEvent {
    LogEvent {
        step: Some(LogStep::Call {
            ordinal: order as u32,
            tool,
            name: name.into(),
        }),
        ..event(
            run,
            order,
            at,
            TimelineEventKind::ToolUse,
            &format!("{name} · {target}"),
        )
    }
}

fn result(run: &str, order: u64, ordinal: u32, at: Ms, exit: Option<i32>, text: &str) -> LogEvent {
    let failed = exit.is_some_and(|code| code != 0);
    LogEvent {
        step: Some(LogStep::Result {
            ordinal,
            status: if failed {
                ActionStatus::Error
            } else {
                ActionStatus::Ok
            },
            exit_code: exit,
            lines: Some(text.lines().count() as u32),
            bytes: Some(text.len() as u64),
            duration_ms: Some(2 * MINUTE as u64),
        }),
        excerpt: failed.then(|| text.to_owned()),
        ..event(run, order, at, TimelineEventKind::CommandRun, text)
    }
}

fn nextest_output(passing: usize, failures: &[&str]) -> String {
    let mut lines = vec![
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 38.12s".to_owned(),
        "────────────".to_owned(),
        " Nextest run ID 6b1d with nextest profile: default".to_owned(),
        format!(
            "    Starting {} tests across 9 binaries",
            passing + failures.len()
        ),
    ];
    for index in 0..passing {
        if index == passing / 2 {
            for name in failures {
                lines.push(format!("        FAIL [   0.017s] ikore-ui {name}"));
                lines.push(format!("  thread '{name}' panicked at src/zoom.rs:84:9:"));
                lines.push("  assertion `left == right` failed".into());
                lines.push("    left: 0.25".into());
                lines.push("   right: 0.5".into());
            }
        }
        lines.push(format!("        PASS [   0.02s] ikore-ui test_{index}"));
    }
    lines.push("────────────".into());
    lines.push(format!(
        "     Summary [  41.204s] {} tests run: {} passed, {} failed, 0 skipped",
        passing + failures.len(),
        passing,
        failures.len()
    ));
    lines.push("error: test run failed".into());
    lines.join("\n")
}

fn reading(runs: Vec<LogRun>, events: Vec<LogEvent>) -> LogsReading {
    LogsReading {
        runs,
        events,
        truncated: false,
    }
}

/// The README plays this run back: more than one thing goes wrong in it, and it still delivers.
#[test]
fn a_run_of_the_demonstration_has_several_problems_and_ends_well() {
    let book = Book::new(&crate::logs_v4::demo::reading(START, false));
    let run = book.runs.iter().find(|run| run.data.id == "ferro-38-2");
    let run = run.unwrap();
    let of = |level| {
        let same = |block: &&Block| block.level == level;
        run.blocks.iter().filter(same).count()
    };
    assert_eq!(of(Level::Error), 3);
    assert_eq!(of(Level::Refused), 1);
    assert_eq!(of(Level::Warn), 2);
    assert_eq!(run.data.status, LogRunStatus::Done);
    let end = run.blocks.iter().map(|block| block.at + block.span).max();
    assert!(end <= run.data.end_ms, "its steps fit in it");
}

/// `R41`: the start, the failures and the end; the rest is counted and kept for the panel.
#[test]
fn a_huge_output_keeps_its_start_its_failures_and_its_end() {
    let text = nextest_output(4_808, &["zoom_limits", "wheel_delta", "pinch_center"]);
    let Body::Big(big) = fold(lines_of(&text)) else {
        panic!("a long output is folded");
    };
    assert_eq!(big.all.len(), text.lines().count());
    assert_eq!(big.head.len(), HEAD_LINES);
    assert!(big.head[0].text.contains("Finished"));
    assert!(
        big.failures
            .iter()
            .filter(|line| line.text.contains("FAIL ["))
            .count()
            == 3
    );
    assert!(big.tail.last().unwrap().text.contains("test run failed"));
    let shown = big.shown();
    assert_eq!(
        shown.len(),
        HEAD_LINES + 1 + big.failures.len() + TAIL_LINES
    );
    assert_eq!(
        big.skipped,
        big.all.len() - HEAD_LINES - TAIL_LINES - big.failures.len()
    );
    assert!(shown[HEAD_LINES].text.contains("lines not shown"));
    assert_eq!(failed_tests(&text), Some(3));
    // A short output is shown whole.
    assert!(matches!(fold(lines_of("one\ntwo")), Body::Lines(lines) if lines.len() == 2));
}

#[test]
fn a_call_and_its_result_are_one_block_and_like_failures_one_pattern() {
    let mut runs = Vec::new();
    let mut events = Vec::new();
    for (index, failures) in [3_usize, 2, 4].into_iter().enumerate() {
        let id = format!("run-{index}");
        let at = START + index as Ms * HOUR;
        runs.push(run(&id, "Lince", Some("exec-38"), at));
        let names: Vec<String> = (0..failures).map(|n| format!("case_{n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        events.push(call(
            &id,
            1,
            at + SECOND,
            ToolKind::Shell,
            "Bash",
            "cargo test-ui",
        ));
        events.push(result(
            &id,
            2,
            1,
            at + 2 * MINUTE,
            Some(100),
            &nextest_output(90, &names),
        ));
    }
    let book = Book::new(&reading(runs, events));
    let found = &book.runs[0];
    assert_eq!(found.blocks.len(), 1);
    let block = &found.blocks[0];
    assert_eq!((block.kind, block.level), (Kind::Command, Level::Error));
    assert_eq!(block.title, "cargo test-ui");
    assert_eq!(block.meta, "2 min · exit 100 · 3 failures");
    assert!(block.opens_by_itself(), "an error comes open (`R39`)");

    let filters = Filters::default();
    let problems = filtered(&book, &filters);
    let groups = patterns(&book, &problems);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].events.len(), 3);
    assert_eq!(groups[0].value(0), ("cargo test-ui".into(), false));
    assert_eq!(groups[0].value(1), ("2–4".into(), true));
    assert_eq!(groups[0].plain(), "cargo test-ui: 2–4 tests failed");
    assert_eq!(groups[0].executions, 1);
    // The newest first.
    assert_eq!(groups[0].events[0].run, 2);
}

/// `R33`, `N220`: the runs of the same agent in an execution are counted.
#[test]
fn runs_are_named_by_agent_execution_and_round() {
    let runs = vec![
        run("a", "Lince", Some("exec-38"), START),
        run("b", "Ferro", Some("exec-38"), START + MINUTE),
        run("c", "Lince", Some("exec-38"), START + HOUR),
        run("d", "Lince", None, START + 2 * HOUR),
    ];
    let book = Book::new(&reading(runs, Vec::new()));
    assert_eq!(book.runs[0].label(), "Implementation #38 · run 1 of 2");
    assert_eq!(
        book.runs[2].title(),
        "Lince · Implementation #38 · run 2 of 2"
    );
    assert_eq!(book.runs[1].label(), "Implementation #38");
    assert_eq!(book.of_agent("lince"), vec![0, 2, 3]);
    assert_eq!(
        book.of_execution("exec-38"),
        Some(2),
        "the last that worked"
    );
}

#[test]
fn only_errors_refusals_and_open_waits_come_open() {
    let mut data = run("a", "Ferro", Some("e"), START);
    data.status = LogRunStatus::NeedsYou;
    data.end_ms = None;
    data.waits = vec![
        LogWait {
            start_ms: START + MINUTE,
            end_ms: Some(START + 2 * MINUTE),
            wait: WaitFor::Review,
        },
        LogWait {
            start_ms: START + 3 * MINUTE,
            end_ms: None,
            wait: WaitFor::Review,
        },
        LogWait {
            start_ms: START + 4 * MINUTE,
            end_ms: Some(START + 5 * MINUTE),
            wait: WaitFor::Quota,
        },
    ];
    let events = vec![
        call("a", 1, START + SECOND, ToolKind::Read, "Read", "src/a.rs"),
        result("a", 2, 1, START + 2 * SECOND, None, "x\ny"),
        call(
            "a",
            3,
            START + 3 * SECOND,
            ToolKind::Shell,
            "Bash",
            "cargo check",
        ),
        result("a", 4, 3, START + 3 * MINUTE, Some(0), "ok"),
        LogEvent {
            source: Some("host_permissions".into()),
            data: Some(json!({"action": "cargo clean"})),
            ..event(
                "a",
                5,
                START + 4 * SECOND,
                TimelineEventKind::PermissionRefusal,
                "Permission refused",
            )
        },
    ];
    let book = Book::new(&reading(vec![data], events));
    let blocks = &book.runs[0].blocks;
    let open: Vec<&str> = blocks
        .iter()
        .filter(|block| block.opens_by_itself())
        .map(|block| block.title.as_str())
        .collect();
    assert_eq!(
        open,
        vec![
            "Permission refused: cargo clean",
            "Waiting for your review at the checkpoint"
        ]
    );
    let slow = blocks
        .iter()
        .find(|block| block.title == "cargo check")
        .unwrap();
    assert_eq!(
        slow.level,
        Level::Warn,
        "a two-minute cargo is slow (`R35`)"
    );
    let quota = blocks
        .iter()
        .find(|block| block.kind == Kind::Quota)
        .unwrap();
    assert!(quota.meta.starts_with("the CLI came back by itself at "));
}

#[test]
fn turns_begin_when_the_agent_speaks_after_its_tools() {
    let events = vec![
        event(
            "a",
            1,
            START,
            TimelineEventKind::AssistantMessage,
            "I will read.",
        ),
        call("a", 2, START + SECOND, ToolKind::Read, "Read", "src/a.rs"),
        event(
            "a",
            4,
            START + 2 * SECOND,
            TimelineEventKind::AssistantMessage,
            "Done.",
        ),
    ];
    let book = Book::new(&reading(vec![run("a", "Rio", Some("e"), START)], events));
    let found = &book.runs[0];
    assert_eq!(
        found
            .blocks
            .iter()
            .map(|block| block.turn)
            .collect::<Vec<_>>(),
        vec![1, 1, 2]
    );
    assert_eq!(
        found
            .turns
            .iter()
            .map(|turn| turn.tokens)
            .collect::<Vec<_>>(),
        vec![Some(30_000), Some(52_000)]
    );
    // A message lasts until what comes next.
    assert_eq!(found.blocks[0].span, SECOND);
}

#[test]
fn problems_leave_out_reads_and_waits_and_the_facets_count_the_rest() {
    let mut data = run("a", "Lince", Some("e"), START);
    data.waits = vec![LogWait {
        start_ms: START,
        end_ms: Some(START + MINUTE),
        wait: WaitFor::Review,
    }];
    let events = vec![
        call("a", 1, START + SECOND, ToolKind::Read, "Read", "src/a.rs"),
        call(
            "a",
            3,
            START + 2 * SECOND,
            ToolKind::Shell,
            "Bash",
            "cargo test",
        ),
        result("a", 4, 3, START + MINUTE, Some(1), "boom"),
    ];
    let book = Book::new(&reading(vec![data], events));
    let mut filters = Filters::default();
    assert_eq!(filtered(&book, &filters).len(), 1);
    assert_eq!(book.problems(), 1);
    filters.scope = Scope::Everything;
    assert_eq!(filtered(&book, &filters).len(), 3);
    let kinds = facet_counts(&book, &filters, Facet::Kind);
    assert_eq!(
        kinds,
        vec![
            ("error".into(), 1),
            ("info".into(), 1),
            ("waiting".into(), 1)
        ]
    );
    filters.toggle(Facet::Kind, "info");
    assert_eq!(filtered(&book, &filters).len(), 1);
    // The facet counts its own values as if it were not chosen.
    assert_eq!(facet_counts(&book, &filters, Facet::Kind).len(), 3);
    filters.toggle(Facet::Kind, "info");
    filters.query = "a.rs".into();
    assert_eq!(filtered(&book, &filters).len(), 1);
}

#[test]
fn the_histogram_counts_by_hour_and_level_and_keeps_the_stretch_out() {
    let now = START + HOUR;
    let events = vec![
        call("a", 1, START, ToolKind::Shell, "Bash", "cargo test"),
        result("a", 2, 1, START + SECOND, Some(1), "boom"),
    ];
    let book = Book::new(&reading(vec![run("a", "Lince", Some("e"), START)], events));
    let filters = Filters {
        range: Some((now - SECOND, now)),
        ..Filters::default()
    };
    let (from, buckets) = histogram(&book, &filters, now);
    assert_eq!(from, now - WEEK);
    assert_eq!(buckets.len(), 168);
    let total: u32 = buckets.iter().map(Bucket::total).sum();
    assert_eq!(total, 1);
    assert_eq!(buckets[167].counts[Level::Error.index()], 1);
    assert!(
        filtered(&book, &filters).is_empty(),
        "the stretch filters the list"
    );
}

/// A call to a provider keeps no step of its own: what it says went wrong is still a problem.
#[test]
fn a_run_that_failed_without_a_step_saying_so_is_a_problem() {
    let failed = LogRun {
        api: true,
        status: LogRunStatus::Failed,
        error: Some("missing field".into()),
        ..run("call", "Intake", None, START)
    };
    let cancelled = LogRun {
        status: LogRunStatus::Cancelled,
        error: Some("the developer stopped it".into()),
        ..run("stopped", "Rio", None, START + HOUR)
    };
    let book = Book::new(&reading(vec![failed, cancelled], Vec::new()));
    assert_eq!(book.problems(), 1);
    let block = &book.runs[book.run("call").unwrap()].blocks[0];
    assert_eq!(
        (block.level, block.title.as_str()),
        (Level::Error, "Call failed: missing field")
    );
    let block = &book.runs[book.run("stopped").unwrap()].blocks[0];
    assert_eq!(
        (block.level, block.title.as_str()),
        (Level::Info, "Cancelled: the developer stopped it")
    );
}

/// Two messages of the same run are one line of "Where the time went", with the time of both.
#[test]
fn where_the_time_went_names_each_thing_once() {
    let events = vec![
        event(
            "r",
            0,
            START,
            TimelineEventKind::AssistantMessage,
            "I will run the suite.",
        ),
        event(
            "r",
            1,
            START + 20 * SECOND,
            TimelineEventKind::CommandRun,
            "cargo test-ui",
        ),
        event(
            "r",
            2,
            START + 3 * MINUTE,
            TimelineEventKind::AssistantMessage,
            "Three tests broke.",
        ),
    ];
    let book = Book::new(&reading(vec![run("r", "Lince", None, START)], events));
    let run = &book.runs[book.run("r").unwrap()];
    let now = START + HOUR;
    let steps = run.longest(now);
    let messages: Vec<_> = steps
        .iter()
        .filter(|(words, _, _)| words == "thinking and writing")
        .collect();
    assert_eq!(messages.len(), 1, "{steps:?}");
    let spent: Ms = run
        .blocks
        .iter()
        .filter(|block| block.kind == Kind::Message)
        .map(|block| run.span_of(block, now))
        .sum();
    assert_eq!(messages[0].1, spent);
    assert!(steps.windows(2).all(|pair| pair[0].1 >= pair[1].1));
}

#[test]
fn an_answer_of_the_sky_is_told_in_the_words_of_its_stars() {
    let answer = r#"{"results":[{"stars":[
        {"id":"star_A","constellationId":"con_A","constellation":"Quota retry","text":"A retry waits.",
         "lines":[{"type":"link","target":"con_Z"}]},
        {"id":"star_B","constellationId":"con_B","constellation":"","text":"One writer."}]}]}"#;
    let told = ["Quota retry: A retry waits.", "One writer."];
    assert_eq!(sky_notes(answer), told);
    // Inside the JSON of the CLI, cut by the host, and in plain words.
    let nested = json!([{ "type": "text", "text": answer }]).to_string();
    assert_eq!(sky_notes(&nested), told);
    assert_eq!(sky_notes(&answer[..answer.len() - 30]), ["2 Stars"]);
    assert_eq!(sky_notes("\nNo Star for this.\n"), ["No Star for this."]);
    assert_eq!(sky_words("ikore.search"), "Searched the Sky");
    assert_eq!(sky_words("ikore.read_star"), "Read a Star");
    assert_eq!(sky_words("ikore.propose_stars"), "Sky: propose stars");
}
