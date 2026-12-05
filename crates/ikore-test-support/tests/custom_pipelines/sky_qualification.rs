//! Opt-in product qualification using the desktop automation lane and real CLIs.

use super::{Harness, PipelineRunStatus, PipelineStep, StepOutput, agent};
use ikore_core::custom_pipelines::{AgentSkyGrantV1, AgentSkySearchType};
use ikore_sky::observatory::{ConstellationId, compute_star_base};
use std::time::{Duration, Instant};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

const SHIPPING_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

fn seed_shipping_observatory(root: &Path) {
    let observatory = root.join("observatory");
    fs::create_dir_all(observatory.join(".sky/stars")).unwrap();
    fs::create_dir_all(observatory.join("billing")).unwrap();
    fs::write(observatory.join("sky.toml"), "format_version = 1\n").unwrap();
    for (path, note, id, heading) in [
        (
            "billing/order.md",
            include_str!("../../../ikore-sky/tests/fixtures/observatory/billing/order.md"),
            "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
            "Stars",
        ),
        (
            "billing/decisions.md",
            include_str!("../../../ikore-sky/tests/fixtures/observatory/billing/decisions.md"),
            "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D",
            "Decision",
        ),
    ] {
        let note = note.replace("\r\n", "\n");
        fs::write(observatory.join(path), &note).unwrap();
        for star in note
            .split("\n\n")
            .filter(|block| block.starts_with("> [!star] "))
        {
            let star_id = star.split_whitespace().nth(2).unwrap();
            let base = compute_star_base(star, &ConstellationId(id.to_owned()), heading);
            fs::write(
                observatory.join(format!(".sky/stars/{star_id}.md")),
                format!(
                    "live {star_id} {id} {} agent pulse_initial pulse_initial\n",
                    base.0
                ),
            )
            .unwrap();
        }
    }
    let billing = root.join("src/billing");
    fs::create_dir_all(&billing).unwrap();
    fs::write(
        billing.join("order.py"),
        include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.py"),
    )
    .unwrap();
    fs::write(
        billing.join("order.rs"),
        include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.rs"),
    )
    .unwrap();
}

fn bridge_pids() -> BTreeSet<u32> {
    let processes = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq ikore-mcp.exe", "/FO", "CSV", "/NH"])
        .output()
        .unwrap();
    assert!(
        processes.status.success(),
        "could not inspect bridge processes"
    );
    String::from_utf8_lossy(&processes.stdout)
        .lines()
        .filter_map(|line| {
            let row = line.trim_matches('"').split("\",\"").collect::<Vec<_>>();
            (row.first() == Some(&"ikore-mcp.exe"))
                .then(|| row.get(1)?.parse().ok())
                .flatten()
        })
        .collect()
}

fn exercise(backend: &str, transport: &str) {
    let before = bridge_pids();
    let mut harness = Harness::start();
    seed_shipping_observatory(harness.workspace.path());
    let mut step = agent("shipping", backend, "real", StepOutput::Text);
    let PipelineStep::Agent(agent) = &mut step else {
        unreachable!()
    };
    agent.instructions = "Using exactly one Sky project search, find the Star that says shipping is added to the item subtotal when calculating an order total. Reply with only its Star ID.".to_owned();
    agent.sky = Some(Box::new(AgentSkyGrantV1 {
        search_types: vec![AgentSkySearchType::Project],
        query_limit: Some(1),
        ..Default::default()
    }));
    let pipeline = harness.create("Shipping Star qualification", vec![step]);
    let started = Instant::now();
    let run = harness.run(&pipeline);
    let view = loop {
        let view = harness.view(&run);
        if matches!(
            view.status,
            PipelineRunStatus::Done | PipelineRunStatus::Failed | PipelineRunStatus::Cancelled
        ) || started.elapsed() >= Duration::from_secs(180)
        {
            break view;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let elapsed = started.elapsed();
    harness.shut_down();

    let db = harness.db();
    let launches: Vec<(String, Option<String>, String, Option<String>)> = db
        .prepare(
            "SELECT backend, detected_cli_version, status, continuation_reason FROM terminal_runs
         WHERE project_id=?1 AND origin='automation' ORDER BY created_at,rowid",
        )
        .unwrap()
        .query_map([&harness.project], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let refused: Vec<String> = db.prepare(
        "SELECT reason FROM capability_uses WHERE project_id=?1 AND outcome='refused' ORDER BY used_at,id"
    ).unwrap().query_map([&harness.project], |row| row.get(0))
        .unwrap().collect::<Result<_, _>>().unwrap();
    let admitted: u32 = db
        .query_row(
            "SELECT count(*) FROM sky_search_traces WHERE project_id=?1",
            [&harness.project],
            |row| row.get(0),
        )
        .unwrap();
    let terminal_checks: Vec<String> = db
        .prepare(
            "SELECT e.content FROM terminal_events e JOIN terminal_runs r ON r.id = e.run_id
             WHERE r.project_id = ?1 AND r.origin = 'automation'
             AND (e.content LIKE 'Sky MCP token check:%'
                 OR e.content LIKE 'Observatory files are excluded%')
             ORDER BY r.created_at, e.sequence",
        )
        .unwrap()
        .query_map([&harness.project], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let residual: Vec<u32> = bridge_pids().difference(&before).copied().collect();
    let answer = view
        .step(0)
        .and_then(|step| step.output_text.as_deref())
        .map(str::trim);
    let exact = answer == Some(SHIPPING_STAR);
    eprintln!(
        "{}",
        serde_json::json!({
            "adapter": backend, "transport": transport, "launches": launches,
            "status": view.status.as_str(), "admittedSearches": admitted,
            "refusedCalls": refused, "residualBridgePids": residual, "exactStarId": exact,
            "terminalChecks": terminal_checks, "elapsedMs": elapsed.as_millis(),
            "error": view.error,
        })
    );
    assert_eq!(view.status, PipelineRunStatus::Done, "{:?}", view.error);
    assert!(exact, "the answer differed from the expected Star ID");
    assert_eq!(admitted, 1, "the step must actually call Sky");
    assert!(residual.is_empty());
    if transport == "mcp" {
        assert!(
            terminal_checks
                .iter()
                .any(|check| check == "Sky MCP token check: argv=false; process_output=false.")
        );
    }
    assert_eq!(
        launches
            .iter()
            .filter(|launch| launch.3.as_deref() == Some("explicit_resume"))
            .count(),
        usize::from(transport == "path_c")
    );
}

#[test]
#[ignore = "uses an authenticated Claude Code session and consumes quota"]
fn qualify_sky_claude_custom_step_with_mcp() {
    exercise("claude", "mcp");
}

#[test]
#[ignore = "uses an authenticated Codex CLI session and consumes quota"]
fn qualify_sky_codex_custom_step_with_path_c() {
    exercise("codex", "path_c");
}
