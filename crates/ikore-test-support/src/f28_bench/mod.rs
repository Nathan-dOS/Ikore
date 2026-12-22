//! Feature 28 sublayer 0B: formal measurements (database mode, CLI ceiling, cost of
//! measuring, bridge queues, background priority).
//!
//! Every measurement is a pure function of its parameters (seeded), returns one JSON value
//! (`serde_json::Value`) and never touches a provider, the network or the keyring. The
//! `f28_bench` binary runs them and writes `quality/f28-0b-<name>-<date>.{json,md}`. This
//! module holds the shared pieces: percentile aggregation, the seeded generator, the
//! environment record and the report writer. The clock is the object of the measurement, so
//! the measured code reads `std::time::Instant` directly; the pure logic below does not.

pub mod baseline;
pub mod bb1;
pub mod claude_shim;
pub mod consumption;
pub mod forge;
pub mod limits;
pub mod live_claude;
pub mod live_codex;
pub mod live_forge;
pub mod m1_database;
pub mod m1b_wal_lifecycle;
pub mod m2_cli_ceiling;
pub mod m3_resource_cost;
pub mod m4_bridge_queues;
pub mod m5_background;
pub mod probe;
pub mod telemetry;
pub mod win;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use serde_json::{Value, json};

/// Percentile summary of a series, in the unit of the samples.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub n: usize,
    pub min: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub mean: f64,
}

/// Nearest-rank percentile: the smallest sample such that at least `p` percent of the series
/// is at or below it (`rank = ceil(p / 100 * n)`, clamped to `1..=n`). One sample answers
/// every percentile; with two samples `p50` is the first and `p95`/`p99` the second.
/// `None` for an empty series or a non-finite `p`.
#[must_use]
pub fn percentile(samples: &[f64], p: f64) -> Option<f64> {
    if samples.is_empty() || !p.is_finite() {
        return None;
    }
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| !v.is_nan()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    Some(rank_of(&sorted, p))
}

fn rank_of(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let rank = ((p.clamp(0.0, 100.0) / 100.0) * n as f64).ceil() as usize;
    sorted[rank.clamp(1, n) - 1]
}

/// Summarizes a series; `None` when it is empty.
#[must_use]
pub fn summarize(samples: &[f64]) -> Option<Summary> {
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| !v.is_nan()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    Some(Summary {
        n,
        min: sorted[0],
        p50: rank_of(&sorted, 50.0),
        p95: rank_of(&sorted, 95.0),
        p99: rank_of(&sorted, 99.0),
        max: sorted[n - 1],
        mean: sorted.iter().sum::<f64>() / n as f64,
    })
}

/// Summary as JSON (`null` for an empty series).
#[must_use]
pub fn summary_json(samples: &[f64]) -> Value {
    summarize(samples).map_or(Value::Null, |summary| json!(summary))
}

/// Deterministic `SplitMix64` generator: the same seed always gives the same series.
#[derive(Debug, Clone)]
pub struct SeededRng {
    state: u64,
}

impl SeededRng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..bound` (`0` when `bound` is `0`).
    pub fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next_u64() % bound
        }
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Exponential with the given mean (inverse transform).
    pub fn exponential(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.unit()).ln()
    }
}

/// Machine and build facts recorded in every raw report.
#[derive(Debug, Clone, Serialize)]
pub struct Environment {
    pub cpu: String,
    pub logical_cpus: usize,
    pub ram_total_mb: u64,
    pub windows: String,
    pub build_profile: &'static str,
    pub commit: String,
    pub working_tree_dirty: bool,
}

fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl Environment {
    #[must_use]
    pub fn capture() -> Self {
        let cpu = run_text(
            "powershell.exe",
            &[
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_Processor | Select-Object -First 1).Name",
            ],
        )
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("PROCESSOR_IDENTIFIER").ok())
        .unwrap_or_else(|| "unknown".to_owned());
        Self {
            cpu,
            logical_cpus: std::thread::available_parallelism().map_or(1, usize::from),
            ram_total_mb: win::memory_status().map_or(0, |status| status.total_bytes >> 20),
            windows: run_text("cmd.exe", &["/C", "ver"]).unwrap_or_else(|| "unknown".to_owned()),
            build_profile: if cfg!(debug_assertions) {
                "dev (debug assertions on)"
            } else {
                "release"
            },
            commit: run_text("git", &["rev-parse", "--short", "HEAD"])
                .unwrap_or_else(|| "unknown".to_owned()),
            working_tree_dirty: run_text("git", &["status", "--porcelain"])
                .is_none_or(|status| !status.is_empty()),
        }
    }
}

/// Today's local date as `YYYY-MM-DD`.
#[must_use]
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Writes `f28-0b-<name>-<date>.json` and `.md` into `directory`, after checking that the
/// JSON text parses back to the same value. Returns the two paths.
///
/// # Errors
/// Returns the I/O or serialization error as text.
pub fn write_report(
    directory: &Path,
    name: &str,
    date: &str,
    report: &Value,
    markdown: &str,
) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(report).map_err(|error| error.to_string())?;
    let reparsed: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    if &reparsed != report {
        return Err("the report does not survive a JSON round trip".to_owned());
    }
    let stem = format!("f28-0b-{name}-{date}");
    let json_path = directory.join(format!("{stem}.json"));
    let md_path = directory.join(format!("{stem}.md"));
    fs::write(&json_path, text + "\n").map_err(|error| error.to_string())?;
    fs::write(&md_path, markdown).map_err(|error| error.to_string())?;
    Ok((json_path, md_path))
}

/// Wraps a measurement body with the fields every raw report carries.
#[must_use]
pub fn envelope(measurement: &str, seed: u64, parameters: &Value, results: Value) -> Value {
    json!({
        "schema": "f28-0b/1",
        "measurement": measurement,
        "seed": seed,
        "parameters": parameters,
        "environment": Environment::capture(),
        "results": results,
    })
}

/// Markdown table from a header and rows.
#[must_use]
pub fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = format!(
        "| {} |\n|{}\n",
        header.join(" | "),
        "---|".repeat(header.len())
    );
    for row in rows {
        out.push_str(&format!("| {} |\n", row.join(" | ")));
    }
    out
}

/// Parses `--key value` pairs; a bare `--flag` maps to `"true"`.
#[must_use]
pub fn parse_flags(args: &[String]) -> std::collections::BTreeMap<String, String> {
    let mut flags = std::collections::BTreeMap::new();
    let mut index = 0;
    while index < args.len() {
        if let Some(key) = args[index].strip_prefix("--") {
            let value = match args.get(index + 1) {
                Some(next) if !next.starts_with("--") => {
                    index += 1;
                    next.clone()
                }
                _ => "true".to_owned(),
            };
            flags.insert(key.to_owned(), value);
        }
        index += 1;
    }
    flags
}

/// The three origins a recommended number can have (N102): nothing else is allowed.
pub const LABELS: [&str; 3] = ["measured", "criterion", "design choice"];

/// One proposed number with its origin and a one-sentence reason.
///
/// `label` is `measured` (read from a series of the raw JSON), `criterion` (the harness applied a
/// criterion written in the report) or `design choice` (a project decision with no series behind
/// it; Nathan can change it).
#[must_use]
pub fn proposed(value: Value, label: &str, why: impl Into<String>) -> Value {
    json!({"value": value, "label": label, "why": why.into()})
}

/// Compact text of a JSON value (strings without quotes).
#[must_use]
pub fn fmt_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `- `name` = **value** [label]: why` for one `proposed` entry.
#[must_use]
pub fn proposed_line(name: &str, entry: &Value) -> String {
    format!(
        "- `{name}` = **{}** [{}]: {}",
        fmt_value(&entry["value"]),
        entry["label"].as_str().unwrap_or("?"),
        entry["why"].as_str().unwrap_or("")
    )
}

/// Every entry of `results.proposed_default`, one line each, in key order.
#[must_use]
pub fn proposed_block(report: &Value) -> String {
    let mut out = String::new();
    if let Some(map) = report["results"]["proposed_default"].as_object() {
        for (name, entry) in map {
            if entry.get("label").is_some() {
                out.push_str(&proposed_line(name, entry));
                out.push('\n');
            }
        }
    }
    out
}

/// Checks that every `proposed_default` entry has an allowed label and a reason (N102).
///
/// # Errors
/// Text error naming the first offending entry.
pub fn check_labels(report: &Value) -> Result<(), String> {
    let map = report["results"]["proposed_default"]
        .as_object()
        .ok_or("results.proposed_default is missing")?;
    for (name, entry) in map {
        let label = entry["label"].as_str().unwrap_or("");
        if !LABELS.contains(&label) {
            return Err(format!("proposed_default.{name} has label `{label}`"));
        }
        if entry["why"]
            .as_str()
            .is_none_or(|why| why.trim().is_empty())
        {
            return Err(format!("proposed_default.{name} has no reason"));
        }
    }
    Ok(())
}

/// A flag as a number, falling back to `default`.
#[must_use]
pub fn flag_or<T: std::str::FromStr>(
    flags: &std::collections::BTreeMap<String, String>,
    key: &str,
    default: T,
) -> T {
    flags
        .get(key)
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Recomputes `results.criterion_output` and `results.proposed_default` of a raw report from
/// its own series (no measurement). Idempotent. `flags` carry the proposal parameters
/// (`--light-interval-ms`, `--bg-cap-pct`, ...); they are recorded in `parameters.proposal`.
///
/// # Errors
/// Text error when the report is not a known measurement.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    match report["measurement"].as_str() {
        Some("m1-database") => m1_database::annotate(report, flags),
        Some("m1b-wal-lifecycle") => m1b_wal_lifecycle::annotate(report, flags),
        Some("m2-cli-ceiling") => m2_cli_ceiling::annotate(report, flags),
        Some("m3-resource-cost") => m3_resource_cost::annotate(report, flags),
        Some("m4-bridge-queues") => m4_bridge_queues::annotate(report, flags),
        Some("m5-background") => m5_background::annotate(report, flags),
        other => Err(format!("unknown measurement {other:?}")),
    }
}

/// Markdown of a raw report; the only source of every `.md` (no hand edits).
///
/// # Errors
/// Text error when the report is not a known measurement.
pub fn render(report: &Value, date: &str) -> Result<String, String> {
    match report["measurement"].as_str() {
        Some("m1-database") => Ok(m1_database::markdown(report, date)),
        Some("m1b-wal-lifecycle") => Ok(m1b_wal_lifecycle::markdown(report, date)),
        Some("m2-cli-ceiling") => Ok(m2_cli_ceiling::markdown(report, date)),
        Some("m3-resource-cost") => Ok(m3_resource_cost::markdown(report, date)),
        Some("m4-bridge-queues") => Ok(m4_bridge_queues::markdown(report, date)),
        Some("m5-background") => Ok(m5_background::markdown(report, date)),
        other => Err(format!("unknown measurement {other:?}")),
    }
}

/// File stem (`m3-resource-cost`) of each measurement in `quality/f28-0b-<stem>-<date>.*`.
#[must_use]
pub fn report_stem(measurement: &str) -> Option<&'static str> {
    match measurement {
        "m1" | "m1-database" => Some("m1-database"),
        "m1b" | "m1b-wal-lifecycle" => Some("m1b-wal-lifecycle"),
        "m2" | "m2-cli-ceiling" => Some("m2-cli-ceiling"),
        "m3" | "m3-resource-cost" => Some("m3-resource-cost"),
        "m4" | "m4-bridge-queues" => Some("m4-bridge-queues"),
        "m5" | "m5-background" => Some("m5-background"),
        _ => None,
    }
}

/// Median of a series (`None` when empty); used to aggregate repeated rounds.
#[must_use]
pub fn median(values: &[f64]) -> Option<f64> {
    percentile(values, 50.0)
}

/// Parses a comma-separated list of numbers (`"1,5,10"`).
#[must_use]
pub fn parse_list<T: std::str::FromStr>(text: &str) -> Vec<T> {
    text.split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect()
}

#[cfg(test)]
mod f28_bench_tests {
    use super::*;

    #[test]
    fn f28_bench_percentiles_on_a_known_series() {
        let series: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&series, 50.0), Some(50.0));
        assert_eq!(percentile(&series, 95.0), Some(95.0));
        assert_eq!(percentile(&series, 99.0), Some(99.0));
        assert_eq!(percentile(&series, 100.0), Some(100.0));
        assert_eq!(percentile(&series, 0.0), Some(1.0));
        let shuffled = [5.0, 1.0, 4.0, 2.0, 3.0];
        assert_eq!(percentile(&shuffled, 50.0), Some(3.0));
    }

    #[test]
    fn f28_bench_percentiles_on_one_and_two_samples_and_empty() {
        let one = summarize(&[7.0]).expect("one sample");
        assert_eq!(
            (one.p50, one.p95, one.p99, one.min, one.max),
            (7.0, 7.0, 7.0, 7.0, 7.0)
        );
        let two = summarize(&[9.0, 3.0]).expect("two samples");
        assert_eq!((two.p50, two.p95, two.p99), (3.0, 9.0, 9.0));
        assert!((two.mean - 6.0).abs() < 1e-12);
        assert!(summarize(&[]).is_none());
        assert_eq!(percentile(&[], 50.0), None);
        assert_eq!(percentile(&[1.0], f64::NAN), None);
        assert_eq!(summary_json(&[]), Value::Null);
    }

    #[test]
    fn f28_bench_nan_samples_are_ignored_not_propagated() {
        let summary = summarize(&[f64::NAN, 2.0, 4.0]).expect("summary");
        assert_eq!(summary.n, 2);
        assert_eq!(summary.p99, 4.0);
    }

    #[test]
    fn f28_bench_the_seed_is_deterministic() {
        let mut a = SeededRng::new(42);
        let mut b = SeededRng::new(42);
        let mut c = SeededRng::new(43);
        let first: Vec<u64> = (0..8).map(|_| a.next_u64()).collect();
        let second: Vec<u64> = (0..8).map(|_| b.next_u64()).collect();
        let other: Vec<u64> = (0..8).map(|_| c.next_u64()).collect();
        assert_eq!(first, second);
        assert_ne!(first, other);
        assert_eq!(SeededRng::new(0).below(0), 0);
        let mut rng = SeededRng::new(9);
        assert!((0..1000).all(|_| rng.unit() < 1.0 && rng.below(10) < 10));
        assert!(rng.exponential(5.0) >= 0.0);
    }

    #[test]
    fn f28_bench_report_files_round_trip_and_carry_the_envelope() {
        let directory = tempfile::tempdir().expect("tempdir");
        let report = envelope("unit", 7, &json!({"k": 1}), json!({"p50": 1.5}));
        assert_eq!(report["schema"], "f28-0b/1");
        assert_eq!(report["seed"], 7);
        assert!(report["environment"]["logical_cpus"].as_u64().unwrap_or(0) >= 1);
        let (json_path, md_path) =
            write_report(directory.path(), "unit", "2026-12-11", &report, "# unit\n")
                .expect("write");
        assert!(json_path.ends_with("f28-0b-unit-2026-12-11.json"));
        let back: Value =
            serde_json::from_str(&fs::read_to_string(json_path).expect("read")).expect("json");
        assert_eq!(back, report);
        assert_eq!(fs::read_to_string(md_path).expect("md"), "# unit\n");
    }

    #[test]
    fn f28_bench_flags_and_lists_parse() {
        let args: Vec<String> = ["--a", "1", "--flag", "--list", "1, 5,x,10"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let flags = parse_flags(&args);
        assert_eq!(flags["a"], "1");
        assert_eq!(flags["flag"], "true");
        assert_eq!(parse_list::<usize>(&flags["list"]), vec![1, 5, 10]);
        assert_eq!(
            table(&["a", "b"], &[vec!["1".into(), "2".into()]]),
            "| a | b |\n|---|---|\n| 1 | 2 |\n"
        );
    }
}
