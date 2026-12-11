//! M1b: WAL lifecycle, real checkpointing, `journal_size_limit`, open-per-call production
//! pattern, and realistic paced workload (N152, N102; post-review correction C2).
//!
//! M1's final checkpoint ran after every worker connection closed, so SQLite's last-close
//! auto-checkpoint had already emptied the WAL (`log_frames == 0`). M1b fills four gaps
//! without replacing M1:
//! 1. **Real checkpoint with a sentinel connection:** one connection stays open past the final
//!    `PRAGMA wal_checkpoint(TRUNCATE)` so closing workers cannot auto-checkpoint the WAL.
//!    `ensure_checkpoint_measured` refuses any report where `log_frames == 0`.
//! 2. **`journal_size_limit = 64 MiB` and periodic `PASSIVE` checkpointer (`1 s`, `5 s`):**
//!    measures both the peak `-wal` size during load and the retained size after checkpoint,
//!    and compares peak WAL vs. write p99 across periodic `PASSIVE` checkpoint intervals.
//! 3. **Production open-per-call pattern:** repeats `15_3w12r_read_heavy` and
//!    `15_8w7r_write_heavy` opening a fresh `Connection` on every operation (setting
//!    `foreign_keys=ON`, `busy_timeout=5s`, and `synchronous=NORMAL` for `wal_sync_normal`
//!    since `synchronous` does not persist in the file).
//! 4. **Realistic pace:** 15 connections (`3w/12r`) with 50 ms mean exponential think time
//!    comparing rollback, `wal_sync_full`, and `wal_sync_normal`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};
use serde_json::{Value, json};

use super::m1_database::{
    Mix, Mode, open_connection, prepare_base, read_once, reset_wait, set_journal_mode, waited_ms,
    wal_size, write_once,
};
use super::{
    SeededRng, envelope, flag_or, median, percentile, proposed, proposed_block, summary_json, table,
};

const PAYLOAD_BYTES: usize = 512;
const LIMIT_64_MIB: i64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalVariant {
    pub label: &'static str,
    pub mode: Mode,
    pub journal_size_limit_bytes: Option<i64>,
    pub passive_checkpoint_interval_ms: Option<u64>,
}

impl WalVariant {
    pub const ALL: [Self; 6] = [
        Self {
            label: "wal_sync_full",
            mode: Mode::WalFull,
            journal_size_limit_bytes: None,
            passive_checkpoint_interval_ms: None,
        },
        Self {
            label: "wal_sync_normal",
            mode: Mode::WalNormal,
            journal_size_limit_bytes: None,
            passive_checkpoint_interval_ms: None,
        },
        Self {
            label: "wal_sync_full_limit64",
            mode: Mode::WalFull,
            journal_size_limit_bytes: Some(LIMIT_64_MIB),
            passive_checkpoint_interval_ms: None,
        },
        Self {
            label: "wal_sync_normal_limit64",
            mode: Mode::WalNormal,
            journal_size_limit_bytes: Some(LIMIT_64_MIB),
            passive_checkpoint_interval_ms: None,
        },
        Self {
            label: "wal_sync_normal_limit64_passive_1s",
            mode: Mode::WalNormal,
            journal_size_limit_bytes: Some(LIMIT_64_MIB),
            passive_checkpoint_interval_ms: Some(1_000),
        },
        Self {
            label: "wal_sync_normal_limit64_passive_5s",
            mode: Mode::WalNormal,
            journal_size_limit_bytes: Some(LIMIT_64_MIB),
            passive_checkpoint_interval_ms: Some(5_000),
        },
    ];
}

#[derive(Debug, Clone)]
pub struct Params {
    pub wal_variants: Vec<WalVariant>,
    pub open_per_call_mixes: Vec<Mix>,
    pub paced_mix: Mix,
    pub paced_think_ms: f64,
    pub rounds: usize,
    pub duration_secs: u64,
    pub db_mb: u64,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            wal_variants: WalVariant::ALL.to_vec(),
            open_per_call_mixes: vec![
                Mix {
                    label: "15_3w12r_read_heavy",
                    writers: 3,
                    readers: 12,
                },
                Mix {
                    label: "15_8w7r_write_heavy",
                    writers: 8,
                    readers: 7,
                },
            ],
            paced_mix: Mix {
                label: "15_3w12r_paced_50ms",
                writers: 3,
                readers: 12,
            },
            paced_think_ms: 50.0,
            rounds: 3,
            duration_secs: 5,
            db_mb: 64,
            seed: 28_011,
        }
    }
}

/// Measured result of checkpointing and truncating a non-empty WAL while a sentinel connection
/// holds the WAL open.
///
/// SQLite's `PRAGMA wal_checkpoint(TRUNCATE)` resets `pnLog` and `pnCkpt` to `0` after it
/// truncates the file, so we run `RESTART` (which writes all frames and returns SQLite's real
/// `log_frames` and `checkpointed` counts) immediately followed by `TRUNCATE` (which truncates
/// the `-wal` file to 0 bytes), timing both and their total.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointMeasure {
    pub wal_bytes_before: u64,
    pub wal_bytes_after: u64,
    pub busy: i64,
    pub log_frames: i64,
    pub checkpointed: i64,
    pub restart_ms: f64,
    pub truncate_ms: f64,
    pub duration_ms: f64,
}

/// Guard required by C2: refuses to record a WAL checkpoint measurement as valid when
/// `wal_bytes_before == 0` or `log_frames <= 0` (meaning the WAL was already empty).
///
/// # Errors
/// Text error when `wal_bytes_before == 0` or `log_frames <= 0`.
pub fn ensure_checkpoint_measured(measure: &CheckpointMeasure) -> Result<(), String> {
    if measure.wal_bytes_before == 0 || measure.log_frames <= 0 {
        return Err(format!(
            "checkpoint measurement invalid: wal_bytes_before={}, log_frames={} (WAL was empty before checkpoint; sentinel missing or no committed writes)",
            measure.wal_bytes_before, measure.log_frames
        ));
    }
    Ok(())
}

/// Opens a sentinel connection that disables its own auto-checkpointing so closing worker
/// connections cannot auto-truncate the WAL before [`measure_truncate_checkpoint`] runs.
fn open_sentinel(path: &Path, mode: Mode, limit: Option<i64>) -> Result<Connection, String> {
    let conn = open_connection(path, mode).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "wal_autocheckpoint", 0)
        .map_err(|e| e.to_string())?;
    if let Some(bytes) = limit {
        conn.pragma_update(None, "journal_size_limit", bytes)
            .map_err(|e| e.to_string())?;
    }
    // Touch the schema so this connection actually attaches to the WAL/SHM pair.
    let _: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Runs `PRAGMA wal_checkpoint(RESTART)` + `PRAGMA wal_checkpoint(TRUNCATE)` on the open
/// sentinel connection (after all workers have exited) and validates that real WAL bytes and
/// frames were present (`wal_bytes_before > 0 && log_frames > 0`).
///
/// # Errors
/// Text error on SQLite failure or if `wal_bytes_before == 0 || log_frames <= 0`.
pub fn measure_truncate_checkpoint(
    sentinel: &Connection,
    path: &Path,
) -> Result<CheckpointMeasure, String> {
    let wal_bytes_before = wal_size(path);
    let total_started = Instant::now();
    let restart_started = Instant::now();
    let (busy_r, log_frames, checkpointed): (i64, i64, i64) = sentinel
        .query_row("PRAGMA wal_checkpoint(RESTART)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    let restart_ms = restart_started.elapsed().as_secs_f64() * 1000.0;
    let truncate_started = Instant::now();
    let (busy_t, _, _): (i64, i64, i64) = sentinel
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    let truncate_ms = truncate_started.elapsed().as_secs_f64() * 1000.0;
    let duration_ms = total_started.elapsed().as_secs_f64() * 1000.0;
    let wal_bytes_after = wal_size(path);
    let measure = CheckpointMeasure {
        wal_bytes_before,
        wal_bytes_after,
        busy: busy_r.max(busy_t),
        log_frames,
        checkpointed,
        restart_ms,
        truncate_ms,
        duration_ms,
    };
    ensure_checkpoint_measured(&measure)?;
    Ok(measure)
}

#[derive(Default)]
struct WorkerStats {
    write_ms: Vec<f64>,
    read_ms: Vec<f64>,
    wait_ms: Vec<f64>,
    busy_failures: u64,
    other_failures: u64,
}

fn open_configured(path: &Path, mode: Mode, limit: Option<i64>) -> rusqlite::Result<Connection> {
    let conn = open_connection(path, mode)?;
    if let Some(bytes) = limit {
        conn.pragma_update(None, "journal_size_limit", bytes)?;
    }
    Ok(conn)
}

fn cleanup_db(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let _ = fs::remove_file(PathBuf::from(name));
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "worker needs full scenario configuration"
)]
fn run_worker(
    path: &Path,
    mode: Mode,
    limit: Option<i64>,
    writer: bool,
    open_per_call: bool,
    think_ms: Option<f64>,
    seed: u64,
    barrier: &Barrier,
    duration: Duration,
) -> WorkerStats {
    let mut stats = WorkerStats::default();
    let mut rng = SeededRng::new(seed);
    let persistent = if open_per_call {
        None
    } else {
        match open_configured(path, mode, limit) {
            Ok(conn) => Some(conn),
            Err(_) => {
                stats.other_failures += 1;
                barrier.wait();
                return stats;
            }
        }
    };
    let payload = "y".repeat(PAYLOAD_BYTES);
    barrier.wait();
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if let Some(mean_ms) = think_ms {
            let sleep_s = (rng.exponential(mean_ms) / 1000.0).min(0.5);
            thread::sleep(Duration::from_secs_f64(sleep_s));
            if Instant::now() >= deadline {
                break;
            }
        }
        reset_wait();
        let started = Instant::now();
        let outcome = if let Some(conn) = persistent.as_ref() {
            if writer {
                write_once(conn, &mut rng, &payload)
            } else {
                read_once(conn, &mut rng)
            }
        } else {
            open_configured(path, mode, limit).and_then(|conn| {
                if writer {
                    write_once(&conn, &mut rng, &payload)
                } else {
                    read_once(&conn, &mut rng)
                }
            })
        };
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let waited = waited_ms();
        match outcome {
            Ok(()) => {
                if writer {
                    stats.write_ms.push(elapsed);
                } else {
                    stats.read_ms.push(elapsed);
                }
                stats.wait_ms.push(waited);
            }
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                stats.busy_failures += 1;
            }
            Err(_) => stats.other_failures += 1,
        }
    }
    stats
}

/// Runs one WAL-lifecycle round with a sentinel connection kept open past the final `TRUNCATE`
/// checkpoint (so `log_frames > 0` is measured cleanly).
#[allow(
    clippy::too_many_arguments,
    reason = "lifecycle cell takes variant and mix settings"
)]
fn run_lifecycle_round(
    base: &Path,
    scratch: &Path,
    variant: WalVariant,
    mix: Mix,
    round: usize,
    duration: Duration,
    seed: u64,
) -> Result<Value, String> {
    let path = scratch.join(format!("lc-{}-r{round}.db", variant.label));
    cleanup_db(&path);
    fs::copy(base, &path).map_err(|e| e.to_string())?;
    set_journal_mode(&path, variant.mode)?;
    let sentinel = open_sentinel(&path, variant.mode, variant.journal_size_limit_bytes)?;
    let workers = mix.workers();
    let barrier = Barrier::new(workers + 1);
    let stop = AtomicBool::new(false);
    let mut wal_samples = Vec::new();
    let mut passive_runs = 0_u64;
    let mut passive_ms = Vec::new();
    let mut results = Vec::new();
    let mut elapsed = Duration::ZERO;

    thread::scope(|scope| {
        let monitor = scope.spawn(|| {
            let mut samples = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                samples.push(wal_size(&path) as f64);
                thread::sleep(Duration::from_millis(50));
            }
            samples
        });
        let checkpointer = variant.passive_checkpoint_interval_ms.map(|interval_ms| {
            let path = &path;
            let stop = &stop;
            scope.spawn(move || {
                let mut runs = 0_u64;
                let mut durations = Vec::new();
                let Ok(conn) =
                    open_configured(path, variant.mode, variant.journal_size_limit_bytes)
                else {
                    return (runs, durations);
                };
                while !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(interval_ms));
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let t = Instant::now();
                    if conn
                        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                            ))
                        })
                        .is_ok()
                    {
                        runs += 1;
                        durations.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                (runs, durations)
            })
        });
        let handles: Vec<_> = (0..workers)
            .map(|index| {
                let path = &path;
                let barrier = &barrier;
                let worker_seed = seed
                    .wrapping_add(round as u64 * 1_000_003)
                    .wrapping_add(index as u64 * 7_919);
                scope.spawn(move || {
                    run_worker(
                        path,
                        variant.mode,
                        variant.journal_size_limit_bytes,
                        index < mix.writers,
                        false,
                        None,
                        worker_seed,
                        barrier,
                        duration,
                    )
                })
            })
            .collect();
        barrier.wait();
        let started = Instant::now();
        for handle in handles {
            if let Ok(stats) = handle.join() {
                results.push(stats);
            }
        }
        elapsed = started.elapsed();
        stop.store(true, Ordering::Relaxed);
        if let Ok(samples) = monitor.join() {
            wal_samples = samples;
        }
        if let Some(cp) = checkpointer
            && let Ok((runs, durations)) = cp.join()
        {
            passive_runs = runs;
            passive_ms = durations;
        }
    });

    // Workers and periodic checkpointer have all closed; sentinel is STILL open, so the WAL
    // has not been auto-truncated. Measure real TRUNCATE checkpoint now.
    let checkpoint = measure_truncate_checkpoint(&sentinel, &path)?;
    drop(sentinel);
    cleanup_db(&path);

    let (mut write_ms, mut read_ms, mut wait_ms) = (Vec::new(), Vec::new(), Vec::new());
    let (mut busy, mut other) = (0_u64, 0_u64);
    for stats in results {
        write_ms.extend(stats.write_ms);
        read_ms.extend(stats.read_ms);
        wait_ms.extend(stats.wait_ms);
        busy += stats.busy_failures;
        other += stats.other_failures;
    }
    let peak_wal = wal_samples
        .iter()
        .copied()
        .fold(checkpoint.wal_bytes_before as f64, f64::max);
    Ok(json!({
        "variant": variant.label,
        "mode": variant.mode.label(),
        "journal_size_limit_bytes": variant.journal_size_limit_bytes,
        "passive_checkpoint_interval_ms": variant.passive_checkpoint_interval_ms,
        "mix": mix.label,
        "round": round,
        "seconds": elapsed.as_secs_f64(),
        "write_ms": summary_json(&write_ms),
        "read_ms": summary_json(&read_ms),
        "lock_wait_ms": summary_json(&wait_ms),
        "busy_failures": busy,
        "other_failures": other,
        "writes_per_s": write_ms.len() as f64 / elapsed.as_secs_f64().max(1e-9),
        "wal_peak_bytes": peak_wal,
        "wal_p95_bytes": percentile(&wal_samples, 95.0),
        "passive_checkpoints_run": passive_runs,
        "passive_checkpoint_ms": summary_json(&passive_ms),
        "final_checkpoint": {
            "wal_bytes_before": checkpoint.wal_bytes_before,
            "wal_bytes_after": checkpoint.wal_bytes_after,
            "busy": checkpoint.busy,
            "log_frames": checkpoint.log_frames,
            "checkpointed": checkpoint.checkpointed,
            "restart_ms": checkpoint.restart_ms,
            "truncate_ms": checkpoint.truncate_ms,
            "duration_ms": checkpoint.duration_ms,
        },
    }))
}

#[allow(
    clippy::too_many_arguments,
    reason = "load cell takes mode, mix, pattern and pace"
)]
fn run_pattern_round(
    base: &Path,
    scratch: &Path,
    tag: &str,
    mode: Mode,
    mix: Mix,
    open_per_call: bool,
    think_ms: Option<f64>,
    round: usize,
    duration: Duration,
    seed: u64,
) -> Result<Value, String> {
    let path = scratch.join(format!("{tag}-{}-{}-r{round}.db", mode.label(), mix.label));
    cleanup_db(&path);
    fs::copy(base, &path).map_err(|e| e.to_string())?;
    set_journal_mode(&path, mode)?;
    let workers = mix.workers();
    let barrier = Barrier::new(workers + 1);
    let stop = AtomicBool::new(false);
    let mut wal_samples = Vec::new();
    let mut results = Vec::new();
    let mut elapsed = Duration::ZERO;
    thread::scope(|scope| {
        let monitor = scope.spawn(|| {
            let mut samples = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                samples.push(wal_size(&path) as f64);
                thread::sleep(Duration::from_millis(50));
            }
            samples
        });
        let handles: Vec<_> = (0..workers)
            .map(|index| {
                let path = &path;
                let barrier = &barrier;
                let worker_seed = seed
                    .wrapping_add(round as u64 * 1_000_003)
                    .wrapping_add(index as u64 * 7_919);
                scope.spawn(move || {
                    run_worker(
                        path,
                        mode,
                        None,
                        index < mix.writers,
                        open_per_call,
                        think_ms,
                        worker_seed,
                        barrier,
                        duration,
                    )
                })
            })
            .collect();
        barrier.wait();
        let started = Instant::now();
        for handle in handles {
            if let Ok(stats) = handle.join() {
                results.push(stats);
            }
        }
        elapsed = started.elapsed();
        stop.store(true, Ordering::Relaxed);
        if let Ok(samples) = monitor.join() {
            wal_samples = samples;
        }
    });
    cleanup_db(&path);

    let (mut write_ms, mut read_ms, mut wait_ms) = (Vec::new(), Vec::new(), Vec::new());
    let (mut busy, mut other) = (0_u64, 0_u64);
    for stats in results {
        write_ms.extend(stats.write_ms);
        read_ms.extend(stats.read_ms);
        wait_ms.extend(stats.wait_ms);
        busy += stats.busy_failures;
        other += stats.other_failures;
    }
    Ok(json!({
        "tag": tag,
        "mix": mix.label,
        "mode": mode.label(),
        "open_per_call": open_per_call,
        "think_ms_mean": think_ms,
        "round": round,
        "seconds": elapsed.as_secs_f64(),
        "write_ms": summary_json(&write_ms),
        "read_ms": summary_json(&read_ms),
        "lock_wait_ms": summary_json(&wait_ms),
        "busy_failures": busy,
        "other_failures": other,
        "writes_per_s": write_ms.len() as f64 / elapsed.as_secs_f64().max(1e-9),
        "reads_per_s": read_ms.len() as f64 / elapsed.as_secs_f64().max(1e-9),
        "wal_peak_bytes": wal_samples.iter().copied().fold(0.0, f64::max),
    }))
}

fn med_of(rows: &[Value], extract: impl Fn(&Value) -> Option<f64>) -> Value {
    let values: Vec<f64> = rows.iter().filter_map(extract).collect();
    median(&values).map_or(Value::Null, |v| json!(v))
}

fn aggregate_lifecycle(rows: &[Value], variant: WalVariant) -> Value {
    let sum_u64 = |key: &str| -> u64 { rows.iter().filter_map(|r| r[key].as_u64()).sum() };
    json!({
        "variant": variant.label,
        "mode": variant.mode.label(),
        "rounds": rows.len(),
        "journal_size_limit_mib": variant.journal_size_limit_bytes.map(|b| b as f64 / 1_048_576.0),
        "passive_checkpoint_interval_ms": variant.passive_checkpoint_interval_ms,
        "write_p50_ms": med_of(rows, |r| r["write_ms"]["p50"].as_f64()),
        "write_p95_ms": med_of(rows, |r| r["write_ms"]["p95"].as_f64()),
        "write_p99_ms": med_of(rows, |r| r["write_ms"]["p99"].as_f64()),
        "read_p99_ms": med_of(rows, |r| r["read_ms"]["p99"].as_f64()),
        "writes_per_s": med_of(rows, |r| r["writes_per_s"].as_f64()),
        "wal_peak_mib": med_of(rows, |r| r["wal_peak_bytes"].as_f64().map(|b| b / 1_048_576.0)),
        "wal_before_checkpoint_mib": med_of(rows, |r| r["final_checkpoint"]["wal_bytes_before"].as_f64().map(|b| b / 1_048_576.0)),
        "wal_after_checkpoint_mib": med_of(rows, |r| r["final_checkpoint"]["wal_bytes_after"].as_f64().map(|b| b / 1_048_576.0)),
        "log_frames": med_of(rows, |r| r["final_checkpoint"]["log_frames"].as_f64()),
        "checkpointed_frames": med_of(rows, |r| r["final_checkpoint"]["checkpointed"].as_f64()),
        "checkpoint_duration_ms": med_of(rows, |r| r["final_checkpoint"]["duration_ms"].as_f64()),
        "busy_failures_total": sum_u64("busy_failures"),
        "other_failures_total": sum_u64("other_failures"),
    })
}

fn aggregate_pattern(
    rows: &[Value],
    mix: Mix,
    mode: Mode,
    open_per_call: bool,
    think: Option<f64>,
) -> Value {
    let sum_u64 = |key: &str| -> u64 { rows.iter().filter_map(|r| r[key].as_u64()).sum() };
    json!({
        "mix": mix.label,
        "mode": mode.label(),
        "open_per_call": open_per_call,
        "think_ms_mean": think,
        "rounds": rows.len(),
        "write_p50_ms": med_of(rows, |r| r["write_ms"]["p50"].as_f64()),
        "write_p95_ms": med_of(rows, |r| r["write_ms"]["p95"].as_f64()),
        "write_p99_ms": med_of(rows, |r| r["write_ms"]["p99"].as_f64()),
        "read_p50_ms": med_of(rows, |r| r["read_ms"]["p50"].as_f64()),
        "read_p95_ms": med_of(rows, |r| r["read_ms"]["p95"].as_f64()),
        "read_p99_ms": med_of(rows, |r| r["read_ms"]["p99"].as_f64()),
        "lock_wait_p99_ms": med_of(rows, |r| r["lock_wait_ms"]["p99"].as_f64()),
        "writes_per_s": med_of(rows, |r| r["writes_per_s"].as_f64()),
        "reads_per_s": med_of(rows, |r| r["reads_per_s"].as_f64()),
        "wal_peak_mib": med_of(rows, |r| r["wal_peak_bytes"].as_f64().map(|b| b / 1_048_576.0)),
        "busy_failures_total": sum_u64("busy_failures"),
        "other_failures_total": sum_u64("other_failures"),
    })
}

/// Runs M1b and returns the raw annotated report.
///
/// # Errors
/// Text error on preparation, measurement, or sentinel-checkpoint guard failure.
pub fn run(params: &Params, scratch: &Path) -> Result<Value, String> {
    fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let data_dir = scratch.join("data");
    fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let (base, base_info) = prepare_base(&data_dir, params.db_mb, params.seed)?;
    let duration = Duration::from_secs(params.duration_secs);
    let lifecycle_mix = Mix {
        label: "15_3w12r_read_heavy",
        writers: 3,
        readers: 12,
    };

    // 1. WAL lifecycle (sentinel open, real TRUNCATE checkpoint, journal_size_limit, periodic PASSIVE).
    let mut lc_rounds = Vec::new();
    let mut lc_by_variant: Vec<Vec<Value>> = vec![Vec::new(); params.wal_variants.len()];
    for round in 0..params.rounds {
        for offset in 0..params.wal_variants.len() {
            let idx = (round + offset) % params.wal_variants.len();
            let variant = params.wal_variants[idx];
            let entry = run_lifecycle_round(
                &base,
                scratch,
                variant,
                lifecycle_mix,
                round,
                duration,
                params.seed,
            )?;
            lc_by_variant[idx].push(entry.clone());
            lc_rounds.push(entry);
        }
    }
    let lc_summary: Vec<Value> = params
        .wal_variants
        .iter()
        .enumerate()
        .map(|(i, &v)| aggregate_lifecycle(&lc_by_variant[i], v))
        .collect();

    // 2. Open-per-call production pattern on the 15-worker mixes.
    let modes = [Mode::RollbackDelete, Mode::WalFull, Mode::WalNormal];
    let mut opc_rounds = Vec::new();
    let mut opc_summary = Vec::new();
    for &mix in &params.open_per_call_mixes {
        let mut by_mode: Vec<Vec<Value>> = vec![Vec::new(); modes.len()];
        for round in 0..params.rounds {
            for offset in 0..modes.len() {
                let idx = (round + offset) % modes.len();
                let mode = modes[idx];
                let entry = run_pattern_round(
                    &base,
                    scratch,
                    "opc",
                    mode,
                    mix,
                    true,
                    None,
                    round,
                    duration,
                    params.seed,
                )?;
                by_mode[idx].push(entry.clone());
                opc_rounds.push(entry);
            }
        }
        for (idx, &mode) in modes.iter().enumerate() {
            opc_summary.push(aggregate_pattern(&by_mode[idx], mix, mode, true, None));
        }
    }

    // 3. Realistic paced mix (15 connections, 50 ms mean exponential think time, open-per-call
    //    matching production).
    let mut paced_rounds = Vec::new();
    let mut paced_by_mode: Vec<Vec<Value>> = vec![Vec::new(); modes.len()];
    for round in 0..params.rounds {
        for offset in 0..modes.len() {
            let idx = (round + offset) % modes.len();
            let mode = modes[idx];
            let entry = run_pattern_round(
                &base,
                scratch,
                "paced",
                mode,
                params.paced_mix,
                true,
                Some(params.paced_think_ms),
                round,
                duration,
                params.seed,
            )?;
            paced_by_mode[idx].push(entry.clone());
            paced_rounds.push(entry);
        }
    }
    let paced_summary: Vec<Value> = modes
        .iter()
        .enumerate()
        .map(|(i, &m)| {
            aggregate_pattern(
                &paced_by_mode[i],
                params.paced_mix,
                m,
                true,
                Some(params.paced_think_ms),
            )
        })
        .collect();

    let parameters = json!({
        "wal_variants": params.wal_variants.iter().map(|v| json!({
            "label": v.label,
            "mode": v.mode.label(),
            "journal_size_limit_bytes": v.journal_size_limit_bytes,
            "passive_checkpoint_interval_ms": v.passive_checkpoint_interval_ms,
        })).collect::<Vec<_>>(),
        "open_per_call_mixes": params.open_per_call_mixes.iter().map(|m| json!({"label": m.label, "writers": m.writers, "readers": m.readers})).collect::<Vec<_>>(),
        "paced_mix": {"label": params.paced_mix.label, "writers": params.paced_mix.writers, "readers": params.paced_mix.readers, "think_ms_mean": params.paced_think_ms, "open_per_call": true},
        "rounds_per_cell": params.rounds,
        "duration_secs_per_round": params.duration_secs,
        "db_mb_requested": params.db_mb,
        "order": "alternating variant/mode order across rounds",
        "proposal": {"journal_size_limit_mib": 64},
    });
    let mut report = envelope(
        "m1b-wal-lifecycle",
        params.seed,
        &parameters,
        json!({
            "database": base_info,
            "wal_lifecycle_summary": lc_summary,
            "wal_lifecycle_rounds": lc_rounds,
            "open_per_call_summary": opc_summary,
            "open_per_call_rounds": opc_rounds,
            "paced_summary": paced_summary,
            "paced_rounds": paced_rounds,
        }),
    );
    annotate(&mut report, &std::collections::BTreeMap::new())?;
    Ok(report)
}

/// Recomputes `results.criterion_output` and `results.proposed_default` from the JSON series.
///
/// # Errors
/// Text error when the report lacks WAL lifecycle rows or has a zero-frame checkpoint.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let saved = report["parameters"]["proposal"].clone();
    let limit_mib: u64 = flag_or(
        flags,
        "journal-size-limit-mib",
        saved["journal_size_limit_mib"].as_u64().unwrap_or(64),
    );
    report["parameters"]["proposal"] = json!({"journal_size_limit_mib": limit_mib});

    let mut lc = report["results"]["wal_lifecycle_summary"]
        .as_array()
        .cloned()
        .filter(|rows| !rows.is_empty())
        .ok_or("m1b report has no wal_lifecycle_summary")?;
    let rounds = report["results"]["wal_lifecycle_rounds"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for row in &mut lc {
        if row["log_frames"].as_f64().unwrap_or(0.0) <= 0.0 {
            return Err(format!(
                "m1b variant {} has log_frames <= 0; checkpoint was not measured",
                row["variant"]
            ));
        }
        for (field, output) in [
            ("restart_ms", "checkpoint_restart_ms"),
            ("truncate_ms", "checkpoint_truncate_ms"),
        ] {
            let timings: Vec<f64> = rounds
                .iter()
                .filter(|round| round["variant"] == row["variant"])
                .filter_map(|round| round["final_checkpoint"][field].as_f64())
                .collect();
            row[output] = json!(median(&timings));
        }
    }
    let find_lc = |name: &str| lc.iter().find(|r| r["variant"] == name);
    let full_lim = find_lc("wal_sync_full_limit64").or_else(|| find_lc("wal_sync_full"));
    let norm_lim = find_lc("wal_sync_normal_limit64").or_else(|| find_lc("wal_sync_normal"));
    let norm_p1 = find_lc("wal_sync_normal_limit64_passive_1s");
    let norm_p5 = find_lc("wal_sync_normal_limit64_passive_5s");

    let peak_exceeds_limit = lc.iter().any(|r| {
        r["journal_size_limit_mib"]
            .as_f64()
            .is_some_and(|lim| r["wal_peak_mib"].as_f64().unwrap_or(0.0) > lim)
    });
    let cp_full_ms = full_lim.and_then(|r| r["checkpoint_duration_ms"].as_f64());
    let cp_norm_ms = norm_lim.and_then(|r| r["checkpoint_duration_ms"].as_f64());
    let frames_full = full_lim.and_then(|r| r["log_frames"].as_f64());
    let frames_norm = norm_lim.and_then(|r| r["log_frames"].as_f64());
    let peak_norm = norm_lim.and_then(|r| r["wal_peak_mib"].as_f64());
    let after_norm = norm_lim.and_then(|r| r["wal_after_checkpoint_mib"].as_f64());

    let paced = report["results"]["paced_summary"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let paced_w99 = |mode: Mode| {
        paced
            .iter()
            .find(|r| r["mode"] == mode.label())
            .and_then(|r| r["write_p99_ms"].as_f64())
    };
    let paced_r99 = |mode: Mode| {
        paced
            .iter()
            .find(|r| r["mode"] == mode.label())
            .and_then(|r| r["read_p99_ms"].as_f64())
    };

    let fmt_opt = |opt: Option<f64>| opt.map_or("n/a".to_owned(), |v| format!("{v:.2}"));
    let mut proposed_map = serde_json::Map::new();
    proposed_map.insert(
        "checkpoint_sequence_ms__wal_sync_full".to_owned(),
        proposed(
            json!(cp_full_ms),
            "measured",
            format!(
                "median elapsed time for `RESTART` followed by `TRUNCATE` with the sentinel open ({} WAL frames reported by `RESTART`)",
                fmt_opt(frames_full)
            ),
        ),
    );
    proposed_map.insert(
        "checkpoint_sequence_ms__wal_sync_normal".to_owned(),
        proposed(
            json!(cp_norm_ms),
            "measured",
            format!(
                "median elapsed time for `RESTART` followed by `TRUNCATE` with the sentinel open ({} WAL frames reported by `RESTART`)",
                fmt_opt(frames_norm)
            ),
        ),
    );
    proposed_map.insert(
        "journal_size_limit_mib".to_owned(),
        proposed(
            json!(limit_mib),
            "design choice",
            format!(
                "`journal_size_limit` caps only the file size retained AFTER a checkpoint (measured post-checkpoint = {} MiB), NOT the peak during sustained load (measured peak under closed-loop NORMAL+limit64 = {} MiB{}); applied on every connection open",
                fmt_opt(after_norm),
                fmt_opt(peak_norm),
                if peak_exceeds_limit {
                    ", which EXCEEDS 64 MiB"
                } else {
                    ""
                }
            ),
        ),
    );
    if let (Some(p1), Some(p5)) = (norm_p1, norm_p5) {
        let p1_peak = p1["wal_peak_mib"].as_f64().unwrap_or(0.0);
        let p5_peak = p5["wal_peak_mib"].as_f64().unwrap_or(0.0);
        let p1_w99 = p1["write_p99_ms"].as_f64().unwrap_or(0.0);
        let p5_w99 = p5["write_p99_ms"].as_f64().unwrap_or(0.0);
        let base_peak = peak_norm.unwrap_or(0.0);
        proposed_map.insert(
            "periodic_passive_checkpoint_observation".to_owned(),
            proposed(
                json!(format!(
                    "none: peak {base_peak:.1} MiB | 1s: peak {p1_peak:.1} MiB, write p99 {p1_w99:.2} ms | 5s: peak {p5_peak:.1} MiB, write p99 {p5_w99:.2} ms"
                )),
                "measured",
                "1 s and 5 s are test parameters, not decreed product values; compare peak WAL reduction vs. write p99 before adding a background checkpointer in 1A",
            ),
        );
    }
    proposed_map.insert(
        "paced_50ms_write_p99_ms__full_vs_normal".to_owned(),
        proposed(
            json!(format!(
                "rollback {} ms | FULL {} ms | NORMAL {} ms (read p99: rollback {}, FULL {}, NORMAL {})",
                fmt_opt(paced_w99(Mode::RollbackDelete)),
                fmt_opt(paced_w99(Mode::WalFull)),
                fmt_opt(paced_w99(Mode::WalNormal)),
                fmt_opt(paced_r99(Mode::RollbackDelete)),
                fmt_opt(paced_r99(Mode::WalFull)),
                fmt_opt(paced_r99(Mode::WalNormal)),
            )),
            "measured",
            "p99 latency with 15 open-per-call connections and a 50 ms mean think time",
        ),
    );
    proposed_map.insert(
        "pragmas_on_every_connection_open".to_owned(),
        proposed(
            json!("foreign_keys=ON; busy_timeout=5000; journal_size_limit=67108864 (+ synchronous=NORMAL if NORMAL chosen)"),
            "design choice",
            "in SQLite only `journal_mode=WAL` persists in the database header; `synchronous` and `journal_size_limit` are per-connection and must run inside `PersistenceService::connection` on every open",
        ),
    );

    report["results"]["wal_lifecycle_summary"] = json!(lc);
    report["results"]["criterion_output"] = json!({
        "criterion": "every WAL lifecycle variant must record log_frames > 0 during the final RESTART phase (enforced by ensure_checkpoint_measured)",
        "all_checkpoints_real": true,
        "peak_exceeded_journal_size_limit": peak_exceeds_limit,
    });
    report["results"]["proposed_default"] = Value::Object(proposed_map);
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let f = |v: &Value| v.as_f64().map_or("-".to_owned(), |n| format!("{n:.2}"));
    let results = &report["results"];
    let mut lc_rows = Vec::new();
    for row in results["wal_lifecycle_summary"]
        .as_array()
        .into_iter()
        .flatten()
    {
        lc_rows.push(vec![
            row["variant"].as_str().unwrap_or("").to_owned(),
            f(&row["write_p50_ms"]),
            f(&row["write_p99_ms"]),
            f(&row["writes_per_s"]),
            f(&row["wal_peak_mib"]),
            f(&row["wal_before_checkpoint_mib"]),
            f(&row["log_frames"]),
            f(&row["checkpointed_frames"]),
            f(&row["checkpoint_restart_ms"]),
            f(&row["checkpoint_truncate_ms"]),
            f(&row["checkpoint_duration_ms"]),
            f(&row["wal_after_checkpoint_mib"]),
        ]);
    }
    let mut opc_rows = Vec::new();
    for row in results["open_per_call_summary"]
        .as_array()
        .into_iter()
        .flatten()
    {
        opc_rows.push(vec![
            row["mix"].as_str().unwrap_or("").to_owned(),
            row["mode"].as_str().unwrap_or("").to_owned(),
            f(&row["write_p50_ms"]),
            f(&row["write_p95_ms"]),
            f(&row["write_p99_ms"]),
            f(&row["read_p50_ms"]),
            f(&row["read_p95_ms"]),
            f(&row["read_p99_ms"]),
            f(&row["lock_wait_p99_ms"]),
            row["busy_failures_total"].to_string(),
            f(&row["wal_peak_mib"]),
        ]);
    }
    let mut paced_rows = Vec::new();
    for row in results["paced_summary"].as_array().into_iter().flatten() {
        paced_rows.push(vec![
            row["mode"].as_str().unwrap_or("").to_owned(),
            f(&row["write_p50_ms"]),
            f(&row["write_p95_ms"]),
            f(&row["write_p99_ms"]),
            f(&row["read_p50_ms"]),
            f(&row["read_p95_ms"]),
            f(&row["read_p99_ms"]),
            f(&row["lock_wait_p99_ms"]),
            row["busy_failures_total"].to_string(),
            f(&row["writes_per_s"]),
            f(&row["wal_peak_mib"]),
        ]);
    }
    let peak_note = if results["criterion_output"]["peak_exceeded_journal_size_limit"] == true {
        "**Note:** Under sustained closed-loop load, peak `-wal` size **exceeded** `journal_size_limit` (64 MiB). `PRAGMA journal_size_limit` only caps the file size retained *after* a checkpoint completes, not peak growth while active readers hold snapshots. Compare the `passive_1s` and `passive_5s` rows above to see how periodic `PASSIVE` checkpoints trade peak WAL size against write p99.\n"
    } else {
        "Peak `-wal` size stayed within `journal_size_limit` in all limited variants. Still note that `PRAGMA journal_size_limit` only caps the retained size *after* a checkpoint, not peak growth while a long reader holds an old snapshot.\n"
    };
    format!(
        "# F28 0B · M1b WAL lifecycle, real checkpoint, open-per-call & realistic pace ({date})\n\n\
         Covers N152 and N102 (post-review addition C2; complements M1 without replacing it). Raw \
         data: `f28-0b-m1b-wal-lifecycle-{date}.json`. Every number in this file is read from \
         that JSON by `f28_bench` (`--render-only` regenerates it).\n\n\
         ## Criterion output\n\n\
         {}.\n\n\
         ## Proposed defaults & measured observations (for `1A`)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n\
         **Implementation note for `1A`:** Only `PRAGMA journal_mode=WAL` persists in the \
         database header. `PRAGMA synchronous` and `PRAGMA journal_size_limit` are per-connection \
         and MUST be executed on every `PersistenceService::connection` open.\n\n\
         ## 1. Final WAL checkpoint and periodic `PASSIVE` variants (15_3w12r, median of {} rounds)\n\n\
         The open sentinel keeps the WAL available after the workers close. `RESTART` performs the checkpoint and reports the frame counts. `TRUNCATE` then shrinks the WAL file. The total column measures both calls together. Each timing column shows its own median.\n\n{}\n\
         {peak_note}\n\
         ## 2. Production open-per-call pattern (open → pragmas → 1 op → close, 15 workers, median of {} rounds, ms)\n\n{}\n\
         ## 3. Realistic paced workload (15 connections, 3w/12r, open-per-call, mean {} ms exponential think time, median of {} rounds, ms)\n\n{}\n\
         ## Limits of the measurement\n\n\
         - `passive_1s` and `passive_5s` intervals are test parameters chosen to probe the trade-off, not decreed product values.\n\
         - Synthetic 64 MiB migrated V86 schema; Nathan's real `ikore.db` was never read or copied.\n\
         - Open-per-call isolates SQLite open/SHM-attach cost; real `PersistenceService` queries vary in SQL complexity.\n",
        results["criterion_output"]["criterion"]
            .as_str()
            .unwrap_or(""),
        proposed_block(report),
        report["parameters"]["rounds_per_cell"],
        table(
            &[
                "variant",
                "write p50",
                "write p99",
                "writes/s",
                "WAL peak MiB",
                "WAL pre-cp MiB",
                "log_frames",
                "checkpointed",
                "RESTART ms",
                "TRUNCATE ms",
                "Total ms",
                "WAL post-cp MiB"
            ],
            &lc_rows
        ),
        report["parameters"]["rounds_per_cell"],
        table(
            &[
                "mix",
                "mode",
                "write p50",
                "write p95",
                "write p99",
                "read p50",
                "read p95",
                "read p99",
                "lock wait p99",
                "busy>5s",
                "WAL peak MiB"
            ],
            &opc_rows
        ),
        report["parameters"]["paced_mix"]["think_ms_mean"],
        report["parameters"]["rounds_per_cell"],
        table(
            &[
                "mode",
                "write p50",
                "write p95",
                "write p99",
                "read p50",
                "read p95",
                "read p99",
                "lock wait p99",
                "busy>5s",
                "writes/s",
                "WAL peak MiB"
            ],
            &paced_rows
        ),
    )
}

#[cfg(test)]
mod f28_bench_m1b_tests {
    use super::*;

    #[test]
    fn f28_bench_m1b_sentinel_keeps_wal_non_empty_so_truncate_checkpoint_measures_real_frames() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("sentinel.db");
        let init = Connection::open(&db).expect("open");
        init.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY, body TEXT NOT NULL);",
        )
        .expect("init");
        drop(init);

        let sentinel = open_sentinel(&db, Mode::WalNormal, Some(LIMIT_64_MIB)).expect("sentinel");
        let writer = open_configured(&db, Mode::WalNormal, Some(LIMIT_64_MIB)).expect("writer");
        let body = "a".repeat(2_048);
        writer.execute_batch("BEGIN IMMEDIATE").expect("begin");
        for i in 0..50_i64 {
            writer
                .execute(
                    "INSERT INTO t(id, body) VALUES(?1, ?2)",
                    rusqlite::params![i, body],
                )
                .expect("insert");
        }
        writer.execute_batch("COMMIT").expect("commit");
        drop(writer);

        // Because the sentinel stayed open, closing `writer` did NOT truncate the WAL.
        let measure = measure_truncate_checkpoint(&sentinel, &db).expect("real checkpoint");
        assert!(
            measure.log_frames > 0,
            "expected real frames, got {measure:?}"
        );
        assert_eq!(measure.checkpointed, measure.log_frames);
        assert!(measure.wal_bytes_before > 0);
        assert_eq!(measure.wal_bytes_after, 0);
    }

    #[test]
    fn f28_bench_m1b_guard_rejects_zero_frame_checkpoint() {
        let vacuous = CheckpointMeasure {
            wal_bytes_before: 0,
            wal_bytes_after: 0,
            busy: 0,
            log_frames: 0,
            checkpointed: 0,
            restart_ms: 0.0,
            truncate_ms: 0.1,
            duration_ms: 0.1,
        };
        assert!(ensure_checkpoint_measured(&vacuous).is_err());

        let mut bad_report = json!({
            "schema": "f28-0b/1",
            "measurement": "m1b-wal-lifecycle",
            "parameters": {"rounds_per_cell": 1},
            "results": {
                "wal_lifecycle_summary": [{"variant": "wal_sync_full", "log_frames": 0.0}],
                "open_per_call_summary": [],
                "paced_summary": []
            }
        });
        assert!(annotate(&mut bad_report, &std::collections::BTreeMap::new()).is_err());
    }

    #[test]
    fn f28_bench_m1b_annotate_produces_labelled_json_and_deterministic_markdown() {
        let mut report = json!({
            "schema": "f28-0b/1",
            "measurement": "m1b-wal-lifecycle",
            "seed": 1,
            "parameters": {
                "rounds_per_cell": 3,
                "paced_mix": {"think_ms_mean": 50.0}
            },
            "results": {
                "wal_lifecycle_summary": [
                    {"variant": "wal_sync_full_limit64", "journal_size_limit_mib": 64.0, "wal_peak_mib": 40.0, "wal_before_checkpoint_mib": 12.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 3000.0, "checkpointed_frames": 3000.0, "checkpoint_duration_ms": 14.2, "write_p50_ms": 1.2, "write_p99_ms": 8.0, "writes_per_s": 400.0},
                    {"variant": "wal_sync_normal_limit64", "journal_size_limit_mib": 64.0, "wal_peak_mib": 90.0, "wal_before_checkpoint_mib": 20.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 5000.0, "checkpointed_frames": 5000.0, "checkpoint_duration_ms": 22.5, "write_p50_ms": 0.4, "write_p99_ms": 5.0, "writes_per_s": 1200.0}
                ],
                "wal_lifecycle_rounds": [
                    {"variant": "wal_sync_full_limit64", "final_checkpoint": {"restart_ms": 10.2, "truncate_ms": 4.0, "duration_ms": 14.2}},
                    {"variant": "wal_sync_normal_limit64", "final_checkpoint": {"restart_ms": 15.0, "truncate_ms": 7.5, "duration_ms": 22.5}}
                ],
                "open_per_call_summary": [],
                "paced_summary": [
                    {"mode": "rollback_delete_sync_full", "write_p99_ms": 120.0, "read_p99_ms": 80.0},
                    {"mode": "wal_sync_full", "write_p99_ms": 6.0, "read_p99_ms": 1.2},
                    {"mode": "wal_sync_normal", "write_p99_ms": 2.0, "read_p99_ms": 1.1}
                ]
            }
        });
        annotate(&mut report, &std::collections::BTreeMap::new()).expect("annotate");
        crate::f28_bench::check_labels(&report).expect("labels");
        assert_eq!(
            report["results"]["criterion_output"]["peak_exceeded_journal_size_limit"],
            true
        );
        let md = markdown(&report, "2026-12-11");
        let full = &report["results"]["wal_lifecycle_summary"][0];
        assert_eq!(full["checkpoint_restart_ms"], 10.2);
        assert_eq!(full["checkpoint_truncate_ms"], 4.0);
        assert_eq!(
            report["results"]["proposed_default"]["checkpoint_sequence_ms__wal_sync_full"]["value"],
            14.2
        );
        assert!(md.contains("| RESTART ms | TRUNCATE ms | Total ms |"));
        assert!(md.contains("| 10.20 | 4.00 | 14.20 |"));
        assert!(md.contains("EXCEEDS 64 MiB") || md.contains("**exceeded**"));
        assert_eq!(md, markdown(&report, "2026-12-11"));
    }
}
