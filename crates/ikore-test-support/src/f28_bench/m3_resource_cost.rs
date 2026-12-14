//! M3: the cost of measuring resources (N119, I39).
//!
//! Three polling modes are timed against real Job Objects holding idle `f28-load` workers:
//! * `light_job_only`: `GlobalMemoryStatusEx` plus `QueryInformationJobObject`
//!   (`BasicAccounting` + `ExtendedLimit`) for every job (matches `process_tree.rs` today; peak
//!   job memory, no per-process calls);
//! * `light_live_sum`: `GlobalMemoryStatusEx` plus `QueryInformationJobObject`
//!   (`BasicAccounting` + `BasicProcessIdList`) and `GetProcessMemoryInfo` per PID in each job
//!   (gives the live current memory sum per Job Object required by N119);
//! * `detailed` (only with the resource manager open): `light_live_sum` plus `ExtendedLimit`
//!   per job and `GetProcessTimes` per PID.
//!
//! Per `(mode, processes)` a burst runs for at least `burst_samples` calls AND at least
//! `min_burst_ms` wall time so `GetProcessTimes` (15.6 ms tick) resolves CPU time cleanly.
//! The CPU cost at an interval is `cpu_per_sample / interval`, cross-checked by a paced run.

use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::probe::{spawn_load, stop_all, wait_ready};
use super::win::{self, Job, ProcessQuery};
use super::{
    envelope, flag_or, fmt_value, proposed, proposed_block, summarize, summary_json, table,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollMode {
    LightJobOnly,
    LightLiveSum,
    Detailed,
}

impl PollMode {
    const ALL: [Self; 3] = [Self::LightJobOnly, Self::LightLiveSum, Self::Detailed];

    fn name(self) -> &'static str {
        match self {
            Self::LightJobOnly => "light_job_only",
            Self::LightLiveSum => "light_live_sum",
            Self::Detailed => "detailed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Params {
    pub processes: Vec<usize>,
    pub intervals_ms: Vec<u64>,
    pub burst_samples: usize,
    pub min_burst_ms: u64,
    pub paced_seconds: u64,
    /// CPU budget of continuous light sampling, in percent of one core.
    pub light_budget_cpu_pct: f64,
    /// CPU budget of detailed sampling (resource manager open), in percent of one core.
    pub detailed_budget_cpu_pct: f64,
    /// A sample must finish within this share of its interval at p99.
    pub max_latency_share: f64,
    pub rss_mb: u64,
    /// Proposed light continuous interval (a design choice, recorded in the report).
    pub light_interval_ms: u64,
    /// Proposed detailed interval (a design choice, recorded in the report).
    pub detailed_interval_ms: u64,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            processes: vec![1, 5, 10, 15],
            intervals_ms: vec![250, 500, 1_000, 2_000, 5_000],
            burst_samples: 2_000,
            min_burst_ms: 500,
            paced_seconds: 6,
            light_budget_cpu_pct: 0.05,
            detailed_budget_cpu_pct: 0.10,
            max_latency_share: 0.05,
            rss_mb: 32,
            light_interval_ms: 1_000,
            detailed_interval_ms: 500,
            seed: 28_003,
        }
    }
}

struct Rig {
    jobs: Vec<Job>,
    children: Vec<Child>,
}

impl Rig {
    fn start(fixture: &Path, count: usize, rss_mb: u64) -> Result<Self, String> {
        let mut children = Vec::new();
        let mut jobs = Vec::new();
        for _ in 0..count {
            let child = spawn_load(fixture, rss_mb, 0)?;
            let job = Job::create().map_err(|error| error.to_string())?;
            job.assign(child.as_raw_handle())
                .map_err(|error| format!("assign to job: {error}"))?;
            children.push(child);
            jobs.push(job);
        }
        for child in &children {
            wait_ready(child, rss_mb, Duration::from_secs(20))?;
        }
        Ok(Self { jobs, children })
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        stop_all(&mut self.children);
    }
}

fn light_job_only_sample(rig: &Rig) -> u64 {
    let mut sink = u64::from(win::memory_status().is_some());
    for job in &rig.jobs {
        if let Ok(accounting) = job.accounting() {
            sink += u64::from(accounting.active_processes);
        }
        if let Ok((peak_proc, peak_job)) = job.extended_limits() {
            sink += ((peak_proc ^ peak_job) as u64) & 1;
        }
    }
    sink
}

fn light_live_sum_sample(rig: &Rig) -> (u64, usize) {
    let mut sink = u64::from(win::memory_status().is_some());
    let mut pids_seen = 0_usize;
    for job in &rig.jobs {
        if let Ok(accounting) = job.accounting() {
            sink += u64::from(accounting.active_processes);
        }
        for pid in job.process_ids().unwrap_or_default() {
            pids_seen += 1;
            if let Ok(query) = ProcessQuery::open(pid)
                && let Ok(memory) = query.memory()
            {
                sink += memory.private_bytes as u64 & 1;
            }
        }
    }
    (sink, pids_seen)
}

fn detailed_sample(rig: &Rig) -> (u64, usize) {
    let mut sink = u64::from(win::memory_status().is_some());
    let mut pids_seen = 0_usize;
    for job in &rig.jobs {
        if let Ok(accounting) = job.accounting() {
            sink += u64::from(accounting.active_processes);
        }
        if let Ok((peak_proc, peak_job)) = job.extended_limits() {
            sink += ((peak_proc ^ peak_job) as u64) & 1;
        }
        for pid in job.process_ids().unwrap_or_default() {
            pids_seen += 1;
            if let Ok(query) = ProcessQuery::open(pid) {
                if let Ok(memory) = query.memory() {
                    sink += memory.private_bytes as u64 & 1;
                }
                sink += query
                    .cpu_time()
                    .map_or(0, |time| time.as_nanos() as u64 & 1);
            }
        }
    }
    (sink, pids_seen)
}

fn run_one(rig: &Rig, mode: PollMode) -> (u64, usize) {
    match mode {
        PollMode::LightJobOnly => (light_job_only_sample(rig), 0),
        PollMode::LightLiveSum => light_live_sum_sample(rig),
        PollMode::Detailed => detailed_sample(rig),
    }
}

struct Burst {
    latency_us: Vec<f64>,
    total_calls: usize,
    cpu_us_per_sample: f64,
    pids_seen_last: usize,
}

fn burst(
    rig: &Rig,
    mode: PollMode,
    min_samples: usize,
    min_burst_ms: u64,
) -> Result<Burst, String> {
    for _ in 0..(min_samples / 20).max(5) {
        std::hint::black_box(run_one(rig, mode));
    }
    let cpu_before = win::own_cpu_time().map_err(|error| error.to_string())?;
    let burst_started = Instant::now();
    let min_wall = Duration::from_millis(min_burst_ms);
    let mut latency_us = Vec::with_capacity(min_samples.min(10_000));
    let mut total_calls = 0_usize;
    let mut pids_seen_last = 0_usize;
    let max_recorded = min_samples.max(5_000);
    while total_calls < min_samples || burst_started.elapsed() < min_wall {
        let started = Instant::now();
        let (sink, pids) = run_one(rig, mode);
        std::hint::black_box(sink);
        pids_seen_last = pids;
        if latency_us.len() < max_recorded {
            latency_us.push(started.elapsed().as_secs_f64() * 1e6);
        }
        total_calls += 1;
    }
    let cpu = win::own_cpu_time()
        .map_err(|error| error.to_string())?
        .saturating_sub(cpu_before);
    Ok(Burst {
        latency_us,
        total_calls,
        cpu_us_per_sample: cpu.as_secs_f64() * 1e6 / total_calls as f64,
        pids_seen_last,
    })
}

/// Paced confirmation: samples at `interval` for `seconds` and reports measured CPU share.
fn paced(rig: &Rig, mode: PollMode, interval: Duration, seconds: u64) -> Result<f64, String> {
    let cpu_before = win::own_cpu_time().map_err(|error| error.to_string())?;
    let started = Instant::now();
    let mut next = started;
    while started.elapsed() < Duration::from_secs(seconds) {
        std::hint::black_box(run_one(rig, mode));
        next += interval;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
    }
    let cpu = win::own_cpu_time()
        .map_err(|error| error.to_string())?
        .saturating_sub(cpu_before);
    Ok(cpu.as_secs_f64() / started.elapsed().as_secs_f64() * 100.0)
}

/// Shortest interval meeting both criteria at the largest measured process count, per mode.
#[must_use]
pub fn recommend_interval(
    intervals_ms: &[u64],
    cpu_us_per_sample: f64,
    p99_us: f64,
    budget_cpu_pct: f64,
    max_latency_share: f64,
) -> Option<u64> {
    let mut sorted = intervals_ms.to_vec();
    sorted.sort_unstable();
    sorted.into_iter().find(|interval| {
        let interval_us = *interval as f64 * 1000.0;
        cpu_us_per_sample / interval_us * 100.0 <= budget_cpu_pct
            && p99_us <= interval_us * max_latency_share
    })
}

/// Runs M3 and returns the raw report.
///
/// # Errors
/// Text error when a worker cannot start or a Windows call fails.
pub fn run(params: &Params, fixture: &Path) -> Result<Value, String> {
    let mut rows = Vec::new();
    let mut largest: Option<(usize, Value)> = None;
    for &count in &params.processes {
        let rig = Rig::start(fixture, count, params.rss_mb)?;
        let mut per_mode = serde_json::Map::new();
        for mode in PollMode::ALL {
            let result = burst(&rig, mode, params.burst_samples, params.min_burst_ms)?;
            let summary = summarize(&result.latency_us).ok_or("no samples")?;
            let by_interval: Vec<Value> = params
                .intervals_ms
                .iter()
                .map(|interval| {
                    json!({
                        "interval_ms": interval,
                        "cpu_pct_of_one_core":
                            result.cpu_us_per_sample / (*interval as f64 * 1000.0) * 100.0,
                        "p99_share_of_interval": summary.p99 / (*interval as f64 * 1000.0),
                    })
                })
                .collect();
            per_mode.insert(
                mode.name().to_owned(),
                json!({
                    "latency_us": summary_json(&result.latency_us),
                    "burst_calls": result.total_calls,
                    "pids_seen": result.pids_seen_last,
                    "cpu_us_per_sample": result.cpu_us_per_sample,
                    "by_interval": by_interval,
                }),
            );
        }
        let memory: Vec<usize> = rig
            .children
            .iter()
            .filter_map(|child| win::memory_of_handle(child.as_raw_handle()).ok())
            .map(|memory| memory.private_bytes)
            .collect();
        let entry = json!({
            "processes": count,
            "worker_private_bytes_each": memory.first(),
            "modes": Value::Object(per_mode),
        });
        largest = Some((count, entry.clone()));
        rows.push(entry);
    }

    let mut recommendation = serde_json::Map::new();
    let mut paced_check = Value::Null;
    if let Some((count, entry)) = largest {
        let rig = Rig::start(fixture, count, params.rss_mb)?;
        for mode in PollMode::ALL {
            let m = &entry["modes"][mode.name()];
            let cpu = m["cpu_us_per_sample"].as_f64().unwrap_or(0.0);
            let p99 = m["latency_us"]["p99"].as_f64().unwrap_or(0.0);
            let budget = match mode {
                PollMode::LightJobOnly | PollMode::LightLiveSum => params.light_budget_cpu_pct,
                PollMode::Detailed => params.detailed_budget_cpu_pct,
            };
            recommendation.insert(
                mode.name().to_owned(),
                json!(recommend_interval(
                    &params.intervals_ms,
                    cpu,
                    p99,
                    budget,
                    params.max_latency_share
                )),
            );
        }
        let shortest = Duration::from_millis(*params.intervals_ms.iter().min().unwrap_or(&250));
        let light_job = paced(&rig, PollMode::LightJobOnly, shortest, params.paced_seconds)?;
        let light_live = paced(&rig, PollMode::LightLiveSum, shortest, params.paced_seconds)?;
        let detailed = paced(&rig, PollMode::Detailed, shortest, params.paced_seconds)?;
        paced_check = json!({
            "processes": count,
            "interval_ms": shortest.as_millis() as u64,
            "seconds": params.paced_seconds,
            "measured_cpu_pct_of_one_core": {
                "light_job_only": light_job,
                "light_live_sum": light_live,
                "detailed": detailed,
            },
        });
    }

    let parameters = json!({
        "processes": params.processes,
        "intervals_ms": params.intervals_ms,
        "burst_samples_min": params.burst_samples,
        "min_burst_ms": params.min_burst_ms,
        "paced_seconds": params.paced_seconds,
        "light_budget_cpu_pct_of_one_core": params.light_budget_cpu_pct,
        "detailed_budget_cpu_pct_of_one_core": params.detailed_budget_cpu_pct,
        "max_p99_share_of_interval": params.max_latency_share,
        "worker_rss_mb": params.rss_mb,
        "proposal": {"light_interval_ms": params.light_interval_ms, "detailed_interval_ms": params.detailed_interval_ms},
    });
    let mut report = envelope(
        "m3-resource-cost",
        params.seed,
        &parameters,
        json!({
            "by_processes": rows,
            "recommended_interval_ms": Value::Object(recommendation),
            "paced_confirmation": paced_check,
        }),
    );
    annotate(&mut report, &std::collections::BTreeMap::new())?;
    Ok(report)
}

fn mode_cost_pct(entry: &Value, mode: &str, interval_ms: u64) -> Option<f64> {
    Some(
        entry["modes"][mode]["cpu_us_per_sample"].as_f64()? / (interval_ms as f64 * 1000.0) * 100.0,
    )
}

/// Recomputes `results.criterion_output` and `results.proposed_default` from the series of the
/// report (no measurement). The proposal parameters come from the flags, then from
/// `parameters.proposal`, then from the defaults, and are recorded in `parameters.proposal`.
///
/// # Errors
/// Text error when the report has no rows.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let saved = report["parameters"]["proposal"].clone();
    let light: u64 = flag_or(
        flags,
        "light-interval-ms",
        saved["light_interval_ms"].as_u64().unwrap_or(1_000),
    );
    let detailed: u64 = flag_or(
        flags,
        "detailed-interval-ms",
        saved["detailed_interval_ms"].as_u64().unwrap_or(500),
    );
    report["parameters"]["proposal"] =
        json!({"light_interval_ms": light, "detailed_interval_ms": detailed});
    let parameters = report["parameters"].clone();
    let results = &report["results"];
    let last = results["by_processes"]
        .as_array()
        .and_then(|rows| rows.last())
        .cloned()
        .ok_or("the m3 report has no rows")?;
    let max_procs = last["processes"].as_u64().unwrap_or(0);
    let pids = last["modes"]["light_live_sum"]["pids_seen"]
        .as_u64()
        .unwrap_or(0);
    let recommended = results["recommended_interval_ms"].clone();
    let differs_light = recommended["light_live_sum"].as_u64() != Some(light);
    let differs_detailed = recommended["detailed"].as_u64() != Some(detailed);
    let criterion_output = json!({
        "criterion": format!(
            "shortest interval of {} ms whose CPU share is within the budget (light modes {}% of one core, detailed {}%) and whose p99 sample latency is within {}% of the interval, at the largest measured count ({max_procs} Job Objects)",
            parameters["intervals_ms"],
            parameters["light_budget_cpu_pct_of_one_core"],
            parameters["detailed_budget_cpu_pct_of_one_core"],
            parameters["max_p99_share_of_interval"].as_f64().unwrap_or(0.0) * 100.0,
        ),
        "recommended_interval_ms": recommended,
        "differs_from_proposed": {"light": differs_light, "detailed": differs_detailed},
    });
    let cost = |mode: &str, interval: u64| {
        mode_cost_pct(&last, mode, interval).map_or("n/a".to_owned(), |pct| format!("{pct:.4}%"))
    };
    let light_why = format!(
        "the criterion would allow {} ms; {light} ms is a project choice (do not wake the host more often than admission decisions need); measured cost of `light_live_sum` at {light} ms with {max_procs} Job Objects ({pids} PIDs) is {} of one core, p99 {:.0} µs; any interval from the criterion output upward fits the budget",
        fmt_value(&recommended["light_live_sum"]),
        cost("light_live_sum", light),
        last["modes"]["light_live_sum"]["latency_us"]["p99"]
            .as_f64()
            .unwrap_or(0.0),
    );
    let detailed_why = format!(
        "the criterion would allow {} ms; {detailed} ms is a project choice for the panel that is open and visible; measured cost of `detailed` at {detailed} ms with {max_procs} Job Objects ({pids} PIDs) is {} of one core, p99 {:.0} µs",
        fmt_value(&recommended["detailed"]),
        cost("detailed", detailed),
        last["modes"]["detailed"]["latency_us"]["p99"]
            .as_f64()
            .unwrap_or(0.0),
    );
    let proposed_default = json!({
        "light_continuous_interval_ms": proposed(json!(light), "design choice", light_why),
        "detailed_interval_ms": proposed(json!(detailed), "design choice", detailed_why),
        "ram_free_red_below_pct": proposed(
            json!(10),
            "criterion",
            "the free-RAM reserve (percent of TOTAL RAM) used as the stability criterion in M2",
        ),
        "ram_free_amber_below_pct": proposed(
            json!(25),
            "design choice",
            "no series selects this edge; 2A can edit it",
        ),
        "load_amber_from_pct_of_ceiling": proposed(
            json!(60),
            "design choice",
            "no series selects this edge; M2 reports the measured foreground knee of the CPU-active profile separately; 2A can edit it",
        ),
        "load_red_from_pct_of_ceiling": proposed(
            json!(90),
            "design choice",
            "no series selects this edge; 2A can edit it",
        ),
    });
    report["results"]["criterion_output"] = criterion_output;
    report["results"]["proposed_default"] = proposed_default;
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let results = &report["results"];
    let mut rows = Vec::new();
    let mut interval_rows = Vec::new();
    let last_entry = results["by_processes"]
        .as_array()
        .and_then(|arr| arr.last());
    for entry in results["by_processes"].as_array().into_iter().flatten() {
        for mode in PollMode::ALL {
            let m = &entry["modes"][mode.name()];
            rows.push(vec![
                mode.name().to_owned(),
                entry["processes"].to_string(),
                m["pids_seen"].to_string(),
                format!("{:.1}", m["latency_us"]["p50"].as_f64().unwrap_or(0.0)),
                format!("{:.1}", m["latency_us"]["p95"].as_f64().unwrap_or(0.0)),
                format!("{:.1}", m["latency_us"]["p99"].as_f64().unwrap_or(0.0)),
                format!("{:.2}", m["cpu_us_per_sample"].as_f64().unwrap_or(0.0)),
            ]);
        }
    }
    if let Some(entry) = last_entry {
        for mode in PollMode::ALL {
            let m = &entry["modes"][mode.name()];
            for cell in m["by_interval"].as_array().into_iter().flatten() {
                interval_rows.push(vec![
                    mode.name().to_owned(),
                    cell["interval_ms"].to_string(),
                    format!(
                        "{:.4}%",
                        cell["cpu_pct_of_one_core"].as_f64().unwrap_or(0.0)
                    ),
                    format!(
                        "{:.4}%",
                        cell["p99_share_of_interval"].as_f64().unwrap_or(0.0) * 100.0
                    ),
                ]);
            }
        }
    }
    let max_procs = last_entry.map_or(0, |e| e["processes"].as_u64().unwrap_or(0));
    let criterion = &results["criterion_output"];
    let rec = &criterion["recommended_interval_ms"];
    let differs = &criterion["differs_from_proposed"];
    let difference_note = if differs["light"] == true || differs["detailed"] == true {
        "The criterion output and the proposed defaults **differ**: the criterion only says \
         which intervals fit the CPU and latency budget (the shortest one fits); the proposed \
         defaults are project choices inside that budget, with the reason on each line.\n"
    } else {
        "The criterion output and the proposed defaults coincide.\n"
    };
    format!(
        "# F28 0B · M3 cost of measuring resources ({date})\n\n\
         Covers N119 and I39. Raw data: `f28-0b-m3-resource-cost-{date}.json`. Every number in \
         this file is read from that JSON by `f28_bench` (`--render-only` regenerates it).\n\n\
         ## Criterion output (what the harness criterion returns)\n\n\
         Criterion: {}.\n\n\
         - `light_job_only` (`BasicAccounting` + `ExtendedLimit`, peak job memory): **{} ms**\n\
         - `light_live_sum` (adds `BasicProcessIdList` + `GetProcessMemoryInfo`, live memory per owner): **{} ms**\n\
         - `detailed` (adds `GetProcessTimes` per process, resource manager open): **{} ms**\n\n\
         ## Proposed defaults (what 0B proposes to `2A`; Nathan approves)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it (Nathan or \
         `2A` can change it).\n\n{}\n{difference_note}\n\
         ## Latency and CPU per sample\n\n{}\n\
         ## Cost by sampling interval at {max_procs} processes\n\n{}\n\
         ## Paced confirmation\n\n`{}`\n\n\
         ## Limits of the measurement\n\n\
         - Workers are idle `cli_fixture` processes, one Job Object each; on Windows, spawning a \
         console binary with `CREATE_NO_WINDOW` also attaches a headless `conhost.exe` to the Job \
         Object (`pids seen` is the exact PID count queried, typically 2 per worker).\n\
         - `light_job_only` reads `PeakJobMemoryUsed` (what `process_tree.rs` reads today); \
         `light_live_sum` adds `BasicProcessIdList` + `GetProcessMemoryInfo` to report live \
         current memory per owner as N119 requires.\n\
         - CPU per sample comes from `GetProcessTimes` (15.6 ms resolution) accumulated over a \
         >= {} ms burst so timer quantization stays small; the paced run at the shortest \
         interval reads `0.0` because it stays under one 15.6 ms tick.\n\
         - The free-RAM edge of 10% is the reserve of the M2 stability criterion; the other color \
         edges have no series behind them (labelled above).\n",
        criterion["criterion"].as_str().unwrap_or(""),
        fmt_value(&rec["light_job_only"]),
        fmt_value(&rec["light_live_sum"]),
        fmt_value(&rec["detailed"]),
        proposed_block(report),
        table(
            &[
                "mode",
                "processes",
                "pids seen",
                "p50 µs",
                "p95 µs",
                "p99 µs",
                "CPU µs/sample"
            ],
            &rows
        ),
        table(
            &[
                "mode",
                "interval ms",
                "CPU % of 1 core",
                "p99 % of interval"
            ],
            &interval_rows
        ),
        results["paced_confirmation"],
        report["parameters"]["min_burst_ms"],
    )
}
#[cfg(test)]
mod f28_bench_m3_tests {
    use super::*;

    #[test]
    fn f28_bench_m3_recommendation_picks_the_shortest_interval_inside_the_budget() {
        let intervals = [250, 500, 1_000, 2_000, 5_000];
        assert_eq!(
            recommend_interval(&intervals, 100.0, 200.0, 0.05, 0.05),
            Some(250)
        );
        assert_eq!(
            recommend_interval(&intervals, 200.0, 300.0, 0.05, 0.05),
            Some(500)
        );
        assert_eq!(
            recommend_interval(&intervals, 1_000.0, 2_000.0, 0.05, 0.05),
            Some(2_000)
        );
        assert_eq!(
            recommend_interval(&intervals, 10.0, 600_000.0, 0.5, 0.1),
            None
        );
        assert_eq!(recommend_interval(&[], 1.0, 1.0, 1.0, 1.0), None);
    }

    fn fixture_report() -> Value {
        let mode = |cpu: f64, p99: f64| json!({"cpu_us_per_sample": cpu, "latency_us": {"p99": p99}, "pids_seen": 4});
        json!({
            "schema": "f28-0b/1", "measurement": "m3-resource-cost", "seed": 1,
            "parameters": {
                "intervals_ms": [250, 1000],
                "light_budget_cpu_pct_of_one_core": 0.05,
                "detailed_budget_cpu_pct_of_one_core": 0.1,
                "max_p99_share_of_interval": 0.05,
                "min_burst_ms": 500
            },
            "results": {
                "by_processes": [{"processes": 2, "modes": {
                    "light_job_only": mode(2.0, 3.0),
                    "light_live_sum": mode(100.0, 300.0),
                    "detailed": mode(100.0, 300.0)}}],
                "recommended_interval_ms": {
                    "light_job_only": 250, "light_live_sum": 250, "detailed": 250},
                "paced_confirmation": null
            }
        })
    }

    #[test]
    fn f28_bench_m3_annotate_keeps_criterion_and_proposal_apart_and_labelled() {
        let mut report = fixture_report();
        annotate(&mut report, &std::collections::BTreeMap::new()).expect("annotate");
        crate::f28_bench::check_labels(&report).expect("labels");
        let results = &report["results"];
        assert_eq!(
            results["criterion_output"]["recommended_interval_ms"]["light_live_sum"],
            250
        );
        assert_eq!(
            results["proposed_default"]["light_continuous_interval_ms"]["value"],
            1000
        );
        assert_eq!(
            results["criterion_output"]["differs_from_proposed"]["light"],
            true
        );
        let markdown_text = markdown(&report, "2026-01-01");
        assert!(markdown_text.contains("**1000** [design choice]"));
        assert!(markdown_text.contains("**differ**"));
        assert_eq!(
            markdown_text,
            markdown(&report, "2026-01-01"),
            "render is deterministic"
        );
        let flags = crate::f28_bench::parse_flags(&[
            "--light-interval-ms".to_owned(),
            "250".to_owned(),
            "--detailed-interval-ms".to_owned(),
            "250".to_owned(),
        ]);
        annotate(&mut report, &flags).expect("annotate again");
        assert_eq!(
            report["results"]["criterion_output"]["differs_from_proposed"]["light"],
            false
        );
        assert_eq!(report["parameters"]["proposal"]["light_interval_ms"], 250);
    }
}
