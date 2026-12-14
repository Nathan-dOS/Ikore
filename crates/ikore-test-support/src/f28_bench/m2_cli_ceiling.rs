//! M2: ceiling of simultaneous CLIs (N150, R12).
//!
//! One "CLI unit" is a synthetic worker (`cli_fixture --mode f28-load`, memory and CPU duty
//! from a profile) plus a real `ikore-mcp` bridge connected to a real Sky listener
//! (`SkyListener`) through a named pipe. The number of units grows level by level. At every
//! level the harness measures, for a fixed window:
//! * minimum free RAM (sampled continuously during the window) and memory of workers and
//!   bridges, per process;
//! * CPU of workers and bridges;
//! * the round trip of a tool call through bridge and listener (host response latency);
//! * a synthetic foreground event (responsiveness);
//! * a stream of real `ikore.db` write transactions (the database must not lock up).
//!
//! A level is *stable* when free RAM stays above a reserve, the foreground event p99 stays
//! within a frame budget (`max(baseline * 1.5, 16.67 ms)`), the bridge round-trip p99 stays
//! bounded (`max(baseline * 5.0, 15.0 ms)` with 0 failures), and database writes succeed with
//! 0 failures and `p99 <= 500 ms`. After the first unstable level, one more level is run (when
//! RAM reserve permits) to demonstrate controlled degradation above the ceiling without locking
//! the database. A level is never started when its projected memory would eat into the reserve.
//! The profiles are synthetic and named as such; real CLI memory needs optional step 7
//! (idle real CLIs, zero tokens) which only Nathan can authorize.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ikore_core::sky_host::listener::{
    SkyListener, SkyTransportHost, StepBinding, default_listener_limits,
};
use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, IpcListenerLimits, MCP_PIPE_ENV, MCP_TOKEN_ENV, SkyCapability,
    SkyToolHost, StepRegistration,
};
use rusqlite::Connection;
use serde_json::{Value, json};

use super::m1_database;
use super::probe::{calibrate_work, run_probe, sibling_binary, spawn_load, wait_ready};
use super::win::{self, ProcessQuery};
use super::{
    SeededRng, envelope, flag_or, fmt_value, proposed, proposed_block, summarize, summary_json,
    table,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct Profile {
    pub label: String,
    pub rss_mb: u64,
    pub duty_pct: u64,
}

#[derive(Debug, Clone)]
pub struct Params {
    pub levels: Vec<usize>,
    pub profiles: Vec<Profile>,
    pub level_secs: u64,
    pub ram_reserve_pct: f64,
    pub fg_tolerance: f64,
    /// Minimum foreground p99 allowance in ms (one 60 Hz frame).
    pub fg_floor_ms: f64,
    pub bridge_factor: f64,
    /// Minimum bridge round-trip p99 allowance in ms (absorbs Windows scheduler ticks).
    pub bridge_floor_ms: f64,
    pub db_max_p99_ms: f64,
    pub extra_levels_after_unstable: usize,
    pub db_mb: u64,
    pub max_connections: usize,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        let profile = |label: &str, rss_mb, duty_pct| Profile {
            label: label.to_owned(),
            rss_mb,
            duty_pct,
        };
        Self {
            levels: vec![4, 8, 10, 15, 20, 25, 30, 35, 40, 50, 60],
            profiles: vec![
                profile("light_64mb_idle", 64, 0),
                profile("medium_192mb_duty5", 192, 5),
                profile("heavy_384mb_duty20", 384, 20),
                profile("cpu_active_128mb_duty60", 128, 60),
            ],
            level_secs: 8,
            ram_reserve_pct: 10.0,
            fg_tolerance: 0.50,
            fg_floor_ms: 16.67,
            bridge_factor: 5.0,
            bridge_floor_ms: 15.0,
            db_max_p99_ms: 500.0,
            extra_levels_after_unstable: 1,
            db_mb: 16,
            max_connections: 128,
            seed: 28_002,
        }
    }
}

/// The four conditions of a stable level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stability {
    pub ram: bool,
    pub foreground: bool,
    pub bridge: bool,
    pub database: bool,
}

impl Stability {
    #[must_use]
    pub fn stable(self) -> bool {
        self.ram && self.foreground && self.bridge && self.database
    }
}

/// Largest level such that it and all smaller levels (in the given order) are stable.
#[must_use]
pub fn max_stable_level(levels: &[(usize, bool)]) -> Option<usize> {
    let mut best = None;
    for &(level, stable) in levels {
        if !stable {
            break;
        }
        best = Some(level);
    }
    best
}

struct Unit {
    execution: ExecutionId,
    worker: Child,
    bridge: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
}

struct Rig {
    host: Arc<SkyTransportHost>,
    units: Vec<Unit>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        for unit in &mut self.units {
            let _ = unit.bridge.kill();
            let _ = unit.worker.kill();
        }
        for unit in &mut self.units {
            let _ = unit.bridge.wait();
            let _ = unit.worker.wait();
            self.host.end_step(&unit.execution);
        }
    }
}

fn policy() -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "f28-bench".to_owned(),
        host_context_only: false,
        capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
        query_limit: u32::MAX / 2,
        proposal_limit: 1,
    }
}

fn context(execution: &str) -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-bench".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-bench".to_owned(),
        execution_id: execution.to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

const SEARCH_FRAME: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"search\",\"arguments\":{\"queries\":[{\"type\":\"path\",\"path\":\"src\"}]}}}\n";

fn round_trip(unit: &mut Unit) -> Option<f64> {
    let started = Instant::now();
    unit.stdin.write_all(SEARCH_FRAME.as_bytes()).ok()?;
    unit.stdin.flush().ok()?;
    let mut line = String::new();
    let read = unit.reader.read_line(&mut line).ok()?;
    (read > 0).then(|| started.elapsed().as_secs_f64() * 1000.0)
}

fn start_units(
    count: usize,
    profile: &Profile,
    fixture: &Path,
    bridge_exe: &Path,
    host: &Arc<SkyTransportHost>,
    pipe_name: &str,
    first_index: usize,
) -> Result<Vec<Unit>, String> {
    let mut units = Vec::new();
    for offset in 0..count {
        let execution_str = format!("exec-m2-{}-{}", profile.label, first_index + offset);
        let execution = ExecutionId(execution_str.clone());
        let opened = host
            .open_step(
                StepRegistration::own_project(execution.clone(), "proj-bench", u32::MAX / 2, 1),
                StepBinding {
                    context: context(&execution_str),
                    policy: policy(),
                },
            )
            .map_err(|error| format!("open step: {error:?}"))?;
        let worker = spawn_load(fixture, profile.rss_mb, profile.duty_pct)?;
        let mut bridge = Command::new(bridge_exe)
            .env(MCP_TOKEN_ENV, &opened.plaintext_token)
            .env(MCP_PIPE_ENV, pipe_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| format!("cannot start {}: {error}", bridge_exe.display()))?;
        let stdin = bridge.stdin.take().ok_or("no bridge stdin")?;
        let stdout = bridge.stdout.take().ok_or("no bridge stdout")?;
        units.push(Unit {
            execution,
            worker,
            bridge,
            stdin,
            reader: BufReader::new(stdout),
        });
    }
    Ok(units)
}

fn private_bytes(child: &Child) -> Option<usize> {
    win::memory_of_handle(child.as_raw_handle())
        .ok()
        .map(|m| m.private_bytes)
}

fn cpu_of(children: impl Iterator<Item = u32>) -> Duration {
    children
        .filter_map(|pid| ProcessQuery::open(pid).ok())
        .filter_map(|query| query.cpu_time().ok())
        .sum()
}

#[derive(Default)]
struct Baseline {
    fg_p99: f64,
    bridge_p99: f64,
    db_p99: f64,
}

struct LevelMeasure {
    json: Value,
    stability: Stability,
}

#[allow(
    clippy::too_many_arguments,
    reason = "one level needs the whole rig description"
)]
fn measure_level(
    rig: &mut Rig,
    db: &Path,
    params: &Params,
    iterations: u64,
    baseline: &Baseline,
    total_bytes: u64,
) -> Result<LevelMeasure, String> {
    let window = Duration::from_secs(params.level_secs);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_pids: Vec<u32> = rig.units.iter().map(|u| u.worker.id()).collect();
    let bridge_pids: Vec<u32> = rig.units.iter().map(|u| u.bridge.id()).collect();
    let before_workers = cpu_of(worker_pids.iter().copied());
    let before_bridges = cpu_of(bridge_pids.iter().copied());
    let initial_avail = win::memory_status().map_or(0, |s| s.available_bytes);
    let min_avail_atomic = Arc::new(AtomicU64::new(initial_avail));
    let started = Instant::now();

    let ram_stop = Arc::clone(&stop);
    let ram_min = Arc::clone(&min_avail_atomic);
    let ram_thread = thread::spawn(move || {
        while !ram_stop.load(Ordering::Relaxed) {
            if let Some(status) = win::memory_status() {
                ram_min.fetch_min(status.available_bytes, Ordering::Relaxed);
            }
            thread::sleep(Duration::from_millis(100));
        }
    });

    let db_stop = Arc::clone(&stop);
    let db_path = db.to_path_buf();
    let seed = params.seed;
    let db_thread = thread::spawn(move || {
        let mut latencies = Vec::new();
        let mut failures = 0_u64;
        let Ok(connection) = Connection::open(&db_path) else {
            return (latencies, 1);
        };
        let _ = connection.busy_timeout(Duration::from_secs(5));
        let mut rng = SeededRng::new(seed);
        let payload = "d".repeat(512);
        while !db_stop.load(Ordering::Relaxed) {
            let t = Instant::now();
            if m1_database::write_once(&connection, &mut rng, &payload).is_ok() {
                latencies.push(t.elapsed().as_secs_f64() * 1000.0);
            } else {
                failures += 1;
            }
            thread::sleep(Duration::from_millis(20));
        }
        (latencies, failures)
    });

    let units = std::mem::take(&mut rig.units);
    let rtt_stop = Arc::clone(&stop);
    let rtt_thread = thread::spawn(move || {
        let mut units = units;
        let mut samples = Vec::new();
        let mut failures = 0_u64;
        let mut index = 0_usize;
        let mut first_round = true;
        while !rtt_stop.load(Ordering::Relaxed) {
            if units.is_empty() {
                break;
            }
            let slot = index % units.len();
            let unit = &mut units[slot];
            match round_trip(unit) {
                Some(ms) if !first_round => samples.push(ms),
                Some(_) => {}
                None => failures += 1,
            }
            index += 1;
            if index == units.len() {
                first_round = false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        (units, samples, failures)
    });

    let probe = run_probe(window, Duration::from_millis(20), iterations);
    stop.store(true, Ordering::Relaxed);
    let hard_deadline = Instant::now() + Duration::from_secs(60);
    while !rtt_thread.is_finished() && Instant::now() < hard_deadline {
        thread::sleep(Duration::from_millis(50));
    }
    if !rtt_thread.is_finished() {
        return Err("a bridge round trip hung for more than 60 s".to_owned());
    }
    let (units, rtt, rtt_failures) = rtt_thread.join().map_err(|_| "rtt thread panicked")?;
    rig.units = units;
    let (db_ms, db_failures) = db_thread.join().map_err(|_| "db thread panicked")?;
    let _ = ram_thread.join();
    let wall = started.elapsed().as_secs_f64();
    let min_available = min_avail_atomic.load(Ordering::Relaxed);

    let workers_cpu = cpu_of(worker_pids.iter().copied()).saturating_sub(before_workers);
    let bridges_cpu = cpu_of(bridge_pids.iter().copied()).saturating_sub(before_bridges);
    let worker_private: Vec<f64> = rig
        .units
        .iter()
        .filter_map(|u| private_bytes(&u.worker))
        .map(|b| b as f64 / 1_048_576.0)
        .collect();
    let bridge_private: Vec<f64> = rig
        .units
        .iter()
        .filter_map(|u| private_bytes(&u.bridge))
        .map(|b| b as f64 / 1_048_576.0)
        .collect();

    let fg_p99 = summarize(&probe.event_ms).map_or(f64::MAX, |s| s.p99);
    let rtt_p99 = summarize(&rtt).map_or(f64::MAX, |s| s.p99);
    let db_p99 = summarize(&db_ms).map_or(f64::MAX, |s| s.p99);
    let fg_limit = (baseline.fg_p99 * (1.0 + params.fg_tolerance)).max(params.fg_floor_ms);
    let bridge_limit = (baseline.bridge_p99 * params.bridge_factor).max(params.bridge_floor_ms);
    let stability = Stability {
        ram: (min_available as f64) >= total_bytes as f64 * params.ram_reserve_pct / 100.0,
        foreground: fg_p99 <= fg_limit,
        bridge: rtt_failures == 0 && rtt_p99 <= bridge_limit,
        database: db_failures == 0 && db_p99 <= params.db_max_p99_ms,
    };
    Ok(LevelMeasure {
        json: json!({
            "units": rig.units.len(),
            "stable": stability.stable(),
            "conditions": {
                "ram": stability.ram, "foreground": stability.foreground,
                "bridge": stability.bridge, "database": stability.database,
            },
            "thresholds_applied": {
                "fg_p99_max_ms": fg_limit,
                "bridge_p99_max_ms": bridge_limit,
                "db_p99_max_ms": params.db_max_p99_ms,
            },
            "min_available_ram_mb": min_available as f64 / 1_048_576.0,
            "worker_private_mb_each": summary_json(&worker_private),
            "bridge_private_mb_each": summary_json(&bridge_private),
            "workers_cpu_cores": workers_cpu.as_secs_f64() / wall,
            "bridges_cpu_cores": bridges_cpu.as_secs_f64() / wall,
            "bridge_round_trip_ms": summary_json(&rtt),
            "bridge_round_trip_failures": rtt_failures,
            "foreground_event_ms": summary_json(&probe.event_ms),
            "foreground_wake_lateness_ms": summary_json(&probe.lateness_ms),
            "db_write_ms": summary_json(&db_ms),
            "db_write_failures": db_failures,
        }),
        stability,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the idle rig needs the whole rig description"
)]
fn idle_baseline(
    fixture: &Path,
    bridge_exe: &Path,
    host: &Arc<SkyTransportHost>,
    pipe_name: &str,
    db: &Path,
    params: &Params,
    iterations: u64,
    total_bytes: u64,
) -> Result<(Baseline, Value), String> {
    let profile = Profile {
        label: "baseline".to_owned(),
        rss_mb: 0,
        duty_pct: 0,
    };
    let units = start_units(1, &profile, fixture, bridge_exe, host, pipe_name, 9_000)?;
    let mut rig = Rig {
        host: Arc::clone(host),
        units,
    };
    thread::sleep(Duration::from_millis(500));
    let measure = measure_level(
        &mut rig,
        db,
        params,
        iterations,
        &Baseline {
            fg_p99: f64::MAX,
            bridge_p99: f64::MAX,
            db_p99: f64::MAX,
        },
        total_bytes,
    )?;
    let value = |path: &str| measure.json[path]["p99"].as_f64().unwrap_or(f64::MAX);
    let baseline = Baseline {
        fg_p99: value("foreground_event_ms"),
        bridge_p99: value("bridge_round_trip_ms"),
        db_p99: value("db_write_ms"),
    };
    Ok((baseline, measure.json))
}

/// Runs M2 and returns the raw report.
///
/// # Errors
/// Text error when the rig cannot be built; a level that fails to start ends that profile.
pub fn run(params: &Params, fixture: &Path, scratch: &Path) -> Result<Value, String> {
    let bridge_exe = sibling_binary("ikore-mcp")?;
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let data_dir = scratch.join("data");
    std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let (db, db_info) = m1_database::prepare_base(&data_dir, params.db_mb, params.seed)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let _guard = runtime.enter();
    let host = SkyTransportHost::new(Arc::new(SkyToolHost::new()));
    let limits = IpcListenerLimits {
        max_connections: params.max_connections,
        ..default_listener_limits()
    };
    let listener = SkyListener::start(Arc::clone(&host), limits).map_err(|e| e.to_string())?;
    let pipe_name = listener.pipe_name().to_owned();
    let total_bytes = win::memory_status()
        .ok_or("memory status unavailable")?
        .total_bytes;
    let iterations = calibrate_work(2.0);

    let (baseline, baseline_json) = idle_baseline(
        fixture,
        &bridge_exe,
        &host,
        &pipe_name,
        &db,
        params,
        iterations,
        total_bytes,
    )?;

    let mut profiles_json = Vec::new();
    for profile in &params.profiles {
        let mut levels_json = Vec::new();
        let mut verdicts = Vec::new();
        let mut halted = Value::Null;
        let mut previous = 0_usize;
        let mut unstable_seen = 0_usize;
        let mut rig = Rig {
            host: Arc::clone(&host),
            units: Vec::new(),
        };
        for &level in &params.levels {
            let available = win::memory_status().map_or(0, |s| s.available_bytes);
            let projected = (level - previous) as u64 * (profile.rss_mb + 12) * 1_048_576;
            let reserve = (total_bytes as f64 * params.ram_reserve_pct / 100.0) as u64;
            if available < projected + reserve {
                halted = json!({
                    "level": level,
                    "reason": "projected memory would eat into the RAM reserve; level not started",
                    "available_mb": available / 1_048_576,
                    "projected_mb": projected / 1_048_576,
                });
                break;
            }
            let added = start_units(
                level - previous,
                profile,
                fixture,
                &bridge_exe,
                &host,
                &pipe_name,
                previous,
            );
            match added {
                Ok(mut more) => {
                    rig.units.append(&mut more);
                }
                Err(error) => {
                    halted = json!({"level": level, "reason": error});
                    break;
                }
            }
            previous = level;
            for unit in &rig.units {
                wait_ready(&unit.worker, profile.rss_mb, Duration::from_secs(60))?;
            }
            thread::sleep(Duration::from_millis(800));
            let measure = measure_level(&mut rig, &db, params, iterations, &baseline, total_bytes)?;
            let mut json = measure.json;
            json["level"] = json!(level);
            verdicts.push((level, measure.stability.stable()));
            levels_json.push(json);
            if !measure.stability.stable() {
                unstable_seen += 1;
                if unstable_seen > params.extra_levels_after_unstable {
                    break;
                }
            }
        }
        drop(rig);
        // Pause briefly between profiles so Windows reclaims committed pages cleanly.
        thread::sleep(Duration::from_millis(500));
        profiles_json.push(json!({
            "profile": profile.label,
            "rss_mb": profile.rss_mb,
            "duty_pct": profile.duty_pct,
            "levels": levels_json,
            "max_stable_level": max_stable_level(&verdicts),
            "stopped": halted,
        }));
    }
    drop(listener);
    drop(runtime);

    let parameters = json!({
        "levels": params.levels,
        "profiles": params.profiles.iter().map(|p| json!({"label": p.label, "rss_mb": p.rss_mb, "duty_pct": p.duty_pct})).collect::<Vec<_>>(),
        "level_secs": params.level_secs,
        "ram_reserve_pct": params.ram_reserve_pct,
        "foreground_p99_tolerance": params.fg_tolerance,
        "foreground_p99_floor_ms": params.fg_floor_ms,
        "bridge_p99_factor": params.bridge_factor,
        "bridge_p99_floor_ms": params.bridge_floor_ms,
        "db_write_p99_max_ms": params.db_max_p99_ms,
        "extra_levels_after_unstable": params.extra_levels_after_unstable,
        "listener_max_connections": params.max_connections,
        "listener_default_max_connections": default_listener_limits().max_connections,
        "unit": "cli_fixture f28-load worker + one ikore-mcp bridge on the real SkyListener",
        "proposal": {"cpu_amber_factor": 1.5, "listener_max_connections": 64, "app_ceiling_cap": 30},
    });
    let mut report = envelope(
        "m2-cli-ceiling",
        params.seed,
        &parameters,
        json!({
            "database": db_info,
            "idle_baseline": baseline_json,
            "baseline_p99": {
                "foreground_ms": baseline.fg_p99,
                "bridge_ms": baseline.bridge_p99,
                "db_write_ms": baseline.db_p99,
            },
            "profiles": profiles_json,
        }),
    );
    annotate(&mut report, &std::collections::BTreeMap::new())?;
    Ok(report)
}

/// Why a profile's sweep ended, read from its series.
fn stop_reason(profile: &Value) -> String {
    let stopped = &profile["stopped"];
    if stopped.is_object() {
        return format!(
            "RAM reserve: level {} not started (available {} MB, projected {} MB); no degradation seen",
            stopped["level"], stopped["available_mb"], stopped["projected_mb"]
        );
    }
    let levels = profile["levels"].as_array().cloned().unwrap_or_default();
    if let Some(first_bad) = levels.iter().find(|level| level["stable"] == false) {
        let failed: Vec<&str> = first_bad["conditions"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, ok)| **ok == false)
            .map(|(name, _)| name.as_str())
            .collect();
        return format!(
            "saturated: first unstable level {} units (failed: {})",
            first_bad["level"],
            failed.join(", ")
        );
    }
    levels.last().map_or_else(
        || "no level ran".to_owned(),
        |last| {
            format!(
                "end of the sweep at {} units; never saturated",
                last["level"]
            )
        },
    )
}

/// Recomputes `results.criterion_output` and `results.proposed_default` (no measurement).
///
/// # Errors
/// Text error when the report has no profiles.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let saved = report["parameters"]["proposal"].clone();
    let amber_factor: f64 = flag_or(
        flags,
        "cpu-amber-factor",
        saved["cpu_amber_factor"].as_f64().unwrap_or(1.5),
    );
    let listener_max: u64 = flag_or(
        flags,
        "listener-max-connections",
        saved["listener_max_connections"].as_u64().unwrap_or(64),
    );
    let fixed_cap: u64 = flag_or(
        flags,
        "app-ceiling-cap",
        saved["app_ceiling_cap"].as_u64().unwrap_or(30),
    );
    report["parameters"]["proposal"] = json!({
        "cpu_amber_factor": amber_factor,
        "listener_max_connections": listener_max,
        "app_ceiling_cap": fixed_cap,
    });
    let results = report["results"].clone();
    let profiles = results["profiles"]
        .as_array()
        .cloned()
        .filter(|profiles| !profiles.is_empty())
        .ok_or("the m2 report has no profiles")?;
    let total_mb = report["environment"]["ram_total_mb"]
        .as_f64()
        .unwrap_or(0.0);
    let start_free_mb = results["idle_baseline"]["min_available_ram_mb"]
        .as_f64()
        .unwrap_or(0.0);
    let reserve_pct = report["parameters"]["ram_reserve_pct"]
        .as_f64()
        .unwrap_or(10.0);
    let idle_fg = results["baseline_p99"]["foreground_ms"]
        .as_f64()
        .unwrap_or(0.0);

    let mut proposed_default = serde_json::Map::new();
    let mut ceilings = serde_json::Map::new();
    let mut reasons = serde_json::Map::new();
    for profile in &profiles {
        let label = profile["profile"].as_str().unwrap_or("?");
        let reason = stop_reason(profile);
        ceilings.insert(label.to_owned(), profile["max_stable_level"].clone());
        reasons.insert(label.to_owned(), json!(reason));
        proposed_default.insert(
            format!("max_stable_units__{label}"),
            proposed(profile["max_stable_level"].clone(), "measured", reason),
        );
    }
    // The CPU-heavy profile is the one with the highest duty cycle.
    let cpu_profile = profiles
        .iter()
        .max_by_key(|profile| profile["duty_pct"].as_u64().unwrap_or(0))
        .cloned()
        .unwrap_or(Value::Null);
    let cpu_ceiling = cpu_profile["max_stable_level"].as_u64().unwrap_or(0);
    let amber_level = cpu_profile["levels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|level| {
            level["foreground_event_ms"]["p99"].as_f64().unwrap_or(0.0) > idle_fg * amber_factor
        })
        .and_then(|level| level["level"].as_u64());
    proposed_default.insert(
        "cpu_foreground_knee_units".to_owned(),
        proposed(
            json!(amber_level),
            "criterion",
            format!(
                "first level of `{}` where the foreground p99 exceeds {amber_factor}x the idle p99 ({idle_fg:.1} ms){}",
                cpu_profile["profile"].as_str().unwrap_or("?"),
                amber_level.filter(|_| cpu_ceiling > 0).map_or_else(String::new, |level| {
                    format!(": {level} units = {:.0}% of the stable ceiling of {cpu_ceiling}", level as f64 * 100.0 / cpu_ceiling as f64)
                })
            ),
        ),
    );
    proposed_default.insert(
        "ram_reserve_pct_of_total_ram".to_owned(),
        proposed(
            json!(reserve_pct),
            "criterion",
            format!(
                "reserve of the stability criterion, percent of TOTAL RAM = {:.0} MiB of {total_mb:.0} MiB; the sweep started with about {start_free_mb:.0} MiB free (the rest of the RAM was already in use)",
                total_mb * reserve_pct / 100.0
            ),
        ),
    );
    let heavy_ceiling = ceilings
        .get("heavy_384mb_duty20")
        .cloned()
        .unwrap_or(Value::Null);
    let cpu_warn_text = match amber_level {
        Some(knee) => format!(
            "{knee} active CPU-heavy units as the early CPU warning (measured {amber_factor}x foreground knee; max stable CPU-heavy ceiling = {cpu_ceiling})"
        ),
        None => format!("{cpu_ceiling} active CPU-heavy units as the CPU warning"),
    };
    proposed_default.insert(
        "cli_ceiling_options".to_owned(),
        proposed(
            json!(format!(
                "A: dynamic RAM admission only, with {cpu_warn_text} | B: dynamic RAM admission plus an editable fixed cap of {fixed_cap}"
            )),
            "design choice",
            format!(
                "the cap of {fixed_cap} is the measured ceiling of ONE synthetic profile (`heavy_384mb_duty20` = {}) picked because its weights resemble a Node CLI, which is an assumption (real CLIs not measured, F28-Q2); the largest stable count of the other profiles is higher (see the measured lines), so a fixed cap is not the machine limit (N150 asks for the largest number the machine sustains)",
                fmt_value(&heavy_ceiling)
            ),
        ),
    );
    proposed_default.insert(
        "cli_ceiling_suggestion".to_owned(),
        proposed(
            json!("B"),
            "design choice",
            "without measured weights per real CLI the RAM admission cannot predict a new CLI's footprint, so an editable cap is a safety net until F28-Q2 is answered; A is equally valid and closer to N150 once weights exist",
        ),
    );
    let mut bridge_min = f64::MAX;
    let mut bridge_max = 0.0_f64;
    let mut max_units = 0;
    for profile in &profiles {
        for level in profile["levels"].as_array().into_iter().flatten() {
            if level["stable"] == true {
                if let Some(p99) = level["bridge_round_trip_ms"]["p99"].as_f64() {
                    bridge_min = bridge_min.min(p99);
                    bridge_max = bridge_max.max(p99);
                }
                max_units = max_units.max(level["level"].as_u64().unwrap_or(0));
            }
        }
    }
    proposed_default.insert(
        "listener_max_connections".to_owned(),
        proposed(
            json!(listener_max),
            "design choice",
            format!(
                "the default of {} is below the {max_units} bridges measured stable (bridge p99 {bridge_min:.1}-{bridge_max:.1} ms, 1 MiB each); the value itself is a project choice with headroom over the measured counts",
                report["parameters"]["listener_default_max_connections"]
            ),
        ),
    );
    report["results"]["criterion_output"] = json!({
        "criterion": format!(
            "a level is stable when free RAM stays >= {reserve_pct}% of total RAM, foreground p99 <= max({}x idle, {} ms), bridge round-trip p99 <= max({}x idle, {} ms) with 0 failures, and database write p99 <= {} ms with 0 failures; the ceiling is the largest level whose smaller levels are all stable",
            1.0 + report["parameters"]["foreground_p99_tolerance"].as_f64().unwrap_or(0.0),
            report["parameters"]["foreground_p99_floor_ms"],
            report["parameters"]["bridge_p99_factor"],
            report["parameters"]["bridge_p99_floor_ms"],
            report["parameters"]["db_write_p99_max_ms"],
        ),
        "max_stable_units_by_profile": Value::Object(ceilings),
        "stop_reason_by_profile": Value::Object(reasons),
    });
    report["results"]["proposed_default"] = Value::Object(proposed_default);
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let f = |value: &Value| value.as_f64().map_or("-".to_owned(), |v| format!("{v:.1}"));
    let results = &report["results"];
    let mut summary_rows = Vec::new();
    let mut level_rows = Vec::new();
    for profile in results["profiles"].as_array().into_iter().flatten() {
        let label = profile["profile"].as_str().unwrap_or("").to_owned();
        summary_rows.push(vec![
            label.clone(),
            profile["rss_mb"].to_string(),
            profile["duty_pct"].to_string(),
            profile["max_stable_level"].to_string(),
            stop_reason(profile),
        ]);
        for level in profile["levels"].as_array().into_iter().flatten() {
            level_rows.push(vec![
                label.clone(),
                level["level"].to_string(),
                level["stable"].to_string(),
                f(&level["min_available_ram_mb"]),
                f(&level["worker_private_mb_each"]["p50"]),
                f(&level["bridge_private_mb_each"]["p50"]),
                f(&level["workers_cpu_cores"]),
                f(&level["bridge_round_trip_ms"]["p99"]),
                f(&level["foreground_event_ms"]["p99"]),
                f(&level["db_write_ms"]["p99"]),
                level["db_write_failures"].to_string(),
            ]);
        }
    }
    let total_mb = report["environment"]["ram_total_mb"]
        .as_f64()
        .unwrap_or(0.0);
    let reserve_pct = report["parameters"]["ram_reserve_pct"]
        .as_f64()
        .unwrap_or(10.0);
    format!(
        "# F28 0B · M2 ceiling of simultaneous CLIs ({date})\n\n\
         Covers N150 and R12. Raw data: `f28-0b-m2-cli-ceiling-{date}.json`. No provider, no \
         quota: `cli_fixture` workers and real `ikore-mcp` bridges only. Every number in this \
         file is read from that JSON by `f28_bench` (`--render-only` regenerates it); the sweep \
         was measured once and is not repeated by the review correction.\n\n\
         ## Measured: largest stable number of units per synthetic profile\n\n{}\n\
         Baseline (idle machine) p99: foreground {} ms, bridge {} ms, database write {} ms.\n\n\
         ## Criterion output\n\n{}.\n\n\
         ## Proposed defaults (what 0B proposes to `2A`/`1B`; Nathan approves)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n\
         The listener default `max_connections` is {}; the harness raised it to {} so the \
         listener itself did not cap the sweep.\n\n\
         ### Two forms of the ceiling for `2A` (`F28-Q4`, Nathan chooses)\n\n\
         - **A:** dynamic admission by free RAM only, with the measured CPU knee as a warning (no fixed number).\n\
         - **B:** dynamic admission by free RAM **and** a fixed editable cap.\n\n\
         ## Per level\n\n{}\n\
         ## Limits of the measurement\n\n\
         - The four profiles are synthetic; `cli_fixture` cannot tell Node from Rust. Only the \
         CPU-active profile saturated on CPU; the others ended at the end of the sweep or at the \
         RAM-reserve projection, not by degradation (see the stop reasons).\n\
         - The free-RAM reserve is {reserve_pct}% of the TOTAL RAM ({:.0} MiB of {total_mb:.0} MiB); \
         the sweep started with about {:.0} MiB free, so about half of the RAM was already in use \
         by other programs (the ceiling depends on what is open).\n\
         - The database writer of the stability criterion ran against the rollback journal (the \
         mode M1 proposes to replace), and its idle-baseline p99 ({} ms) is higher than most \
         levels (noise), so the `<= {} ms` limit barely discriminates between levels.\n\
         - Synthetic workers hold constant RSS and CPU duty; real model sessions spike during \
         local build/test commands and sit near 0% CPU while waiting on the model.\n\
         - The search index is empty: the bridge round trip measures pipe, framing and dispatch.\n\
         - Free RAM is sampled every 100 ms across the whole window.\n",
        table(
            &[
                "profile",
                "RSS MB",
                "duty %",
                "max stable units",
                "why the sweep ended"
            ],
            &summary_rows
        ),
        f(&results["baseline_p99"]["foreground_ms"]),
        f(&results["baseline_p99"]["bridge_ms"]),
        f(&results["baseline_p99"]["db_write_ms"]),
        results["criterion_output"]["criterion"]
            .as_str()
            .unwrap_or(""),
        proposed_block(report),
        report["parameters"]["listener_default_max_connections"],
        report["parameters"]["listener_max_connections"],
        table(
            &[
                "profile",
                "units",
                "stable",
                "min free RAM MB",
                "worker MB",
                "bridge MB",
                "workers cores",
                "bridge p99 ms",
                "fg p99 ms",
                "db write p99 ms",
                "db failures"
            ],
            &level_rows
        ),
        total_mb * reserve_pct / 100.0,
        results["idle_baseline"]["min_available_ram_mb"]
            .as_f64()
            .unwrap_or(0.0),
        f(&results["baseline_p99"]["db_write_ms"]),
        report["parameters"]["db_write_p99_max_ms"],
    )
}

#[cfg(test)]
mod f28_bench_m2_tests {
    use super::*;

    #[test]
    fn f28_bench_m2_the_ceiling_is_the_last_level_before_the_first_unstable_one() {
        let levels = [(4, true), (8, true), (10, false), (15, true)];
        assert_eq!(max_stable_level(&levels), Some(8));
        assert_eq!(max_stable_level(&[(4, false)]), None);
        assert_eq!(max_stable_level(&[]), None);
        assert_eq!(max_stable_level(&[(4, true), (8, true)]), Some(8));
    }

    #[test]
    fn f28_bench_m2_a_level_is_stable_only_when_every_condition_holds() {
        let ok = Stability {
            ram: true,
            foreground: true,
            bridge: true,
            database: true,
        };
        assert!(ok.stable());
        assert!(
            !Stability {
                database: false,
                ..ok
            }
            .stable()
        );
        assert!(!Stability { ram: false, ..ok }.stable());
    }
}
