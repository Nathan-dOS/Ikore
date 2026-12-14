//! Smoke and consistency tests of the Feature 28 sublayer 0B harnesses: each measurement runs
//! with minimal parameters, writes valid labelled JSON plus a Markdown summary, and proves
//! that the Markdown matches `proposed_default` of its JSON (`--render-only` deterministic).
//! No provider, no network.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

use ikore_test_support::f28_bench::{check_labels, fmt_value};
use serde_json::{Value, json};

const RUNNER: &str = env!("CARGO_BIN_EXE_f28_bench");

fn run_smoke(measurement: &str, file_stem: &str) -> Option<(Value, String)> {
    let temp = tempfile::tempdir().expect("tempdir");
    let output = Command::new(RUNNER)
        .args([measurement, "--smoke", "--date", "2026-01-01", "--out"])
        .arg(temp.path().join("out"))
        .arg("--scratch")
        .arg(temp.path().join("scratch"))
        .output()
        .expect("run f28_bench");
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        assert!(
            stderr.contains("missing") && stderr.contains("build it first"),
            "{measurement} failed: {stderr}"
        );
        return None;
    }
    let stem = format!("f28-0b-{file_stem}-2026-01-01");
    let json_text = std::fs::read_to_string(temp.path().join("out").join(format!("{stem}.json")))
        .expect("json");
    let markdown =
        std::fs::read_to_string(temp.path().join("out").join(format!("{stem}.md"))).expect("md");
    Some((
        serde_json::from_str(&json_text).expect("valid json"),
        markdown,
    ))
}

fn assert_envelope_and_consistency(report: &Value, markdown: &str, measurement: &str) {
    assert_eq!(report["schema"], "f28-0b/1");
    assert_eq!(report["measurement"], measurement);
    assert!(report["seed"].is_u64());
    assert!(report["environment"]["cpu"].is_string());
    assert!(report["environment"]["logical_cpus"].as_u64().unwrap_or(0) >= 1);
    assert!(report["environment"]["build_profile"].is_string());
    assert!(report["parameters"].is_object());
    assert!(report["results"].is_object());
    assert!(report["results"]["criterion_output"].is_object());
    check_labels(report).expect("all proposed_default entries must have valid labels and reasons");
    // Every proposed_default key/value/label in the JSON must appear verbatim in the Markdown.
    for (name, entry) in report["results"]["proposed_default"]
        .as_object()
        .expect("proposed_default object")
    {
        let expected = format!(
            "- `{name}` = **{}** [{}]:",
            fmt_value(&entry["value"]),
            entry["label"].as_str().expect("label")
        );
        assert!(
            markdown.contains(&expected),
            "{measurement} markdown missing `{expected}`"
        );
    }
}

#[test]
fn f28_bench_smoke_m3_resource_cost() {
    let (report, markdown) =
        run_smoke("m3", "m3-resource-cost").expect("m3 needs only cli_fixture");
    assert_envelope_and_consistency(&report, &markdown, "m3-resource-cost");
    let rows = report["results"]["by_processes"].as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    let light_pids = rows[1]["modes"]["light_live_sum"]["pids_seen"]
        .as_u64()
        .expect("light pids_seen");
    let detailed_pids = rows[1]["modes"]["detailed"]["pids_seen"]
        .as_u64()
        .expect("detailed pids_seen");
    assert!(
        light_pids >= 2 && light_pids == detailed_pids,
        "each CREATE_NO_WINDOW console worker puts at least its own PID in the job: light={light_pids}, detailed={detailed_pids}"
    );
    let detailed = rows[1]["modes"]["detailed"]["latency_us"]["p50"]
        .as_f64()
        .expect("p50");
    let light_job = rows[1]["modes"]["light_job_only"]["latency_us"]["p50"]
        .as_f64()
        .expect("p50");
    assert!(
        detailed > light_job,
        "the detailed mode does strictly more work"
    );
    assert!(markdown.contains("Criterion output"));
    assert!(markdown.contains("Proposed defaults"));
}

#[test]
fn f28_bench_smoke_m4_bridge_queues() {
    let (report, markdown) =
        run_smoke("m4", "m4-bridge-queues").expect("m4 needs no sibling binary");
    assert_envelope_and_consistency(&report, &markdown, "m4-bridge-queues");
    let results = &report["results"];
    let search = results["search_real_listener"].as_array().expect("part A");
    assert_eq!(search.len(), 2);
    assert!(
        search[1]["sky_busy"].as_u64().unwrap_or(0) > 0,
        "a window of 8 over a limit of 2 must be refused with sky_busy"
    );
    assert_eq!(
        search[0]["sky_busy"], 0,
        "a window of 1 never exceeds the limit"
    );
    assert!(
        results["family_queue_summary_median_of_rounds"]
            .as_array()
            .expect("part B summary")
            .len()
            >= 4
    );
    assert!(
        !results["criterion_output"]["fair_separate_vs_shared"]
            .as_array()
            .expect("fair comparison")
            .is_empty()
    );
    assert_eq!(
        results["criterion_output"]["invalid_cells"].as_u64(),
        Some(0),
        "smoke M4 must have 0 invalid cells after D2 fix"
    );
    assert!(markdown.contains("Fair separate vs. shared comparison"));
    assert!(markdown.contains("| s fail |"));
    assert!(markdown.contains("| w fail |"));
}

#[test]
fn f28_bench_smoke_m1_database_with_crash_trials() {
    let (report, markdown) = run_smoke("m1", "m1-database").expect("m1 needs no sibling binary");
    assert_envelope_and_consistency(&report, &markdown, "m1-database");
    let results = &report["results"];
    assert_eq!(
        results["load_summary_median_of_rounds"]
            .as_array()
            .expect("summary")
            .len(),
        3
    );
    assert_eq!(results["load_rounds"].as_array().expect("rounds").len(), 3);
    let crash = results["crash"].as_array().expect("crash");
    assert_eq!(crash.len(), 3);
    for entry in crash {
        assert_eq!(entry["trials"], 2);
        assert_eq!(entry["passed"], 2, "{entry}");
    }
    assert!(results["database"]["production_open_journal_mode"].is_string());
    // C3: crash-limit caveat MUST appear inside the Proposed default section (before Load).
    let proposed_section = markdown
        .split("## Load")
        .next()
        .expect("proposed section before Load");
    assert!(
        proposed_section.contains("The crash test does not tell the two WAL modes apart"),
        "C3 crash caveat must be in the recommendation section"
    );
    assert!(proposed_section.contains("f28-0b-m1b-wal-lifecycle-"));
    assert!(markdown.contains("Crash simulation"));
}

#[test]
fn f28_bench_smoke_m1b_wal_lifecycle_measures_real_checkpoint_frames() {
    let (report, markdown) =
        run_smoke("m1b", "m1b-wal-lifecycle").expect("m1b needs no sibling binary");
    assert_envelope_and_consistency(&report, &markdown, "m1b-wal-lifecycle");
    let lc = report["results"]["wal_lifecycle_summary"]
        .as_array()
        .expect("wal_lifecycle_summary");
    assert_eq!(lc.len(), 2);
    for row in lc {
        assert!(
            row["log_frames"].as_f64().unwrap_or(0.0) > 0.0,
            "sentinel must guarantee log_frames > 0: {row}"
        );
        let restart = row["checkpoint_restart_ms"].as_f64().expect("RESTART time");
        let truncate = row["checkpoint_truncate_ms"]
            .as_f64()
            .expect("TRUNCATE time");
        let total = row["checkpoint_duration_ms"]
            .as_f64()
            .expect("combined time");
        assert!(total >= restart + truncate);
    }
    assert_eq!(
        report["results"]["open_per_call_summary"]
            .as_array()
            .expect("opc")
            .len(),
        3
    );
    assert_eq!(
        report["results"]["reused_per_thread_summary"]
            .as_array()
            .expect("reused")
            .len(),
        3
    );
    assert_eq!(
        report["results"]["open_breakdown_summary"]
            .as_array()
            .expect("breakdown")
            .len(),
        6
    );
    assert!(
        report["results"]["database"]["schema_objects_count"]
            .as_i64()
            .unwrap_or(0)
            > 0
    );
    assert_eq!(
        report["results"]["paced_summary"]
            .as_array()
            .expect("paced")
            .len(),
        3
    );
    assert_eq!(
        report["results"]["paced_reused_summary"]
            .as_array()
            .expect("paced_reused")
            .len(),
        3
    );
    assert!(markdown.contains("reused_per_thread"));
    assert!(markdown.contains("Hypothesis:"));
    assert!(markdown.contains("sqlite_master"));
}

#[test]
fn f28_bench_smoke_m5_background_and_star_batch() {
    let (report, markdown) = run_smoke("m5", "m5-background").expect("m5 needs only cli_fixture");
    assert_envelope_and_consistency(&report, &markdown, "m5-background");
    let results = &report["results"];
    assert!(
        results["baseline_no_background"]["event_ms"]["p50"]
            .as_f64()
            .unwrap_or(0.0)
            > 0.0
    );
    // 4 base + 3 variants per cap (normal_cap, below_normal_cap, below_normal_eco_qos_cap).
    let scens = results["scenarios"].as_array().expect("scenarios");
    assert_eq!(scens.len(), 4 + 3);
    assert!(
        scens.iter().any(|s| s["scenario"] == "below_normal_cap_50"),
        "C5 requires below_normal_cap_* without EcoQoS"
    );
    assert!(
        scens.iter().all(|s| {
            matches!(
                s["verdict"].as_str(),
                Some("pass" | "fail" | "inconclusive")
            ) && s["total_reps"].as_u64() == Some(2)
        }),
        "D3 requires per-scenario verdicts across repetitions"
    );
    assert!(results["criterion_output"]["pre_run_system_cpu_pct_max"].is_f64());
    assert!(markdown.contains("GetSystemTimes"));
    assert!(
        results["star_repair_batch"]["status"]
            .as_str()
            .unwrap_or("")
            .starts_with("provisional")
    );
    assert!(markdown.contains("provisional"));
}

#[test]
fn f28_bench_smoke_m2_cli_ceiling_when_the_bridge_binary_is_built() {
    if let Some((report, markdown)) = run_smoke("m2", "m2-cli-ceiling") {
        assert_envelope_and_consistency(&report, &markdown, "m2-cli-ceiling");
        let profiles = report["results"]["profiles"].as_array().expect("profiles");
        assert_eq!(profiles.len(), 1);
        let levels = profiles[0]["levels"].as_array().expect("levels");
        assert!(!levels.is_empty(), "{}", profiles[0]);
        assert!(
            levels
                .iter()
                .all(|level| level["db_write_failures"].as_u64() == Some(0)),
            "database writes must not fail during smoke: {}",
            profiles[0]
        );
        assert!(markdown.contains("F28-Q4"));
    }
}

#[test]
fn f28_bench_render_only_is_deterministic_without_measuring() {
    let temp = tempfile::tempdir().expect("tempdir");
    let json_path = temp.path().join("f28-0b-m3-resource-cost-2026-01-01.json");
    let mode = |cpu: f64, p99: f64| json!({"cpu_us_per_sample": cpu, "latency_us": {"p50": p99 / 2.0, "p95": p99 * 0.9, "p99": p99}, "pids_seen": 4, "by_interval": [{"interval_ms": 250, "cpu_pct_of_one_core": cpu / 2500.0, "p99_share_of_interval": p99 / 250_000.0}]});
    let fixture = json!({
        "schema": "f28-0b/1",
        "measurement": "m3-resource-cost",
        "seed": 28003,
        "environment": {"cpu": "Test", "logical_cpus": 8, "ram_total_mb": 32000, "windows": "Win", "build_profile": "release", "commit": "abc", "working_tree_dirty": false},
        "parameters": {
            "intervals_ms": [250, 500, 1000],
            "light_budget_cpu_pct_of_one_core": 0.05,
            "detailed_budget_cpu_pct_of_one_core": 0.1,
            "max_p99_share_of_interval": 0.05,
            "min_burst_ms": 500
        },
        "results": {
            "by_processes": [{"processes": 2, "modes": {
                "light_job_only": mode(2.0, 3.0),
                "light_live_sum": mode(50.0, 120.0),
                "detailed": mode(55.0, 130.0)
            }}],
            "recommended_interval_ms": {"light_job_only": 250, "light_live_sum": 250, "detailed": 250},
            "paced_confirmation": null
        }
    });
    std::fs::write(
        &json_path,
        serde_json::to_string_pretty(&fixture).expect("json"),
    )
    .expect("write");

    let run = |out_dir: &Path| {
        let out = Command::new(RUNNER)
            .args([
                "--render-only",
                json_path.to_str().expect("utf8"),
                "--light-interval-ms",
                "1000",
                "--detailed-interval-ms",
                "500",
                "--out",
                out_dir.to_str().expect("utf8"),
            ])
            .output()
            .expect("render-only");
        assert!(
            out.status.success(),
            "render-only failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::read_to_string(out_dir.join("f28-0b-m3-resource-cost-2026-01-01.md")).expect("md")
    };

    let md1 = run(&temp.path().join("out1"));
    let md2 = run(&temp.path().join("out2"));
    assert_eq!(
        md1, md2,
        "--render-only must be byte-for-byte deterministic"
    );
    assert!(md1.contains("**1000** [design choice]"));
    assert!(md1.contains("**500** [design choice]"));
}

#[test]
fn f28_bench_boundary_unknown_measurement_and_missing_crash_arguments_fail_cleanly() {
    let unknown = Command::new(RUNNER).arg("m9").output().expect("run");
    assert!(!unknown.status.success());
    let crash = Command::new(RUNNER)
        .arg("crash-child")
        .output()
        .expect("run");
    assert_eq!(crash.status.code(), Some(2));
    let render_missing = Command::new(RUNNER)
        .arg("--render-only")
        .output()
        .expect("run");
    assert_eq!(render_missing.status.code(), Some(2));
    let none = Command::new(RUNNER).output().expect("run");
    assert_eq!(none.status.code(), Some(2));
    assert!(Path::new(RUNNER).exists());
}
