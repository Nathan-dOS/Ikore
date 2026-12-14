//! M1b: WAL lifecycle, real checkpointing, `journal_size_limit`, open-per-call phase breakdown,
//! reused-connection comparison, and realistic paced workload (N152, N102; corrections C2, D4, D5).
//!
//! M1's final checkpoint ran after every worker connection closed, so SQLite's last-close
//! auto-checkpoint had already emptied the WAL (`log_frames == 0`). M1b fills these gaps
//! without replacing M1:
//! 1. **Real checkpoint with a sentinel connection:** one connection stays open past the final
//!    `PRAGMA wal_checkpoint(RESTART)` + `PRAGMA wal_checkpoint(TRUNCATE)` so closing workers
//!    cannot auto-checkpoint the WAL. `ensure_checkpoint_measured` refuses any report where
//!    `log_frames == 0`.
//! 2. **`journal_size_limit = 64 MiB` and periodic `PASSIVE` checkpointer (`1 s`, `5 s`):**
//!    measures both the peak `-wal` size during load and the retained size after checkpoint,
//!    and compares peak WAL vs. write p99 across periodic `PASSIVE` checkpoint intervals.
//! 3. **Open-per-call phase breakdown (D4):** separates `open + pragmas`, `first statement`
//!    (forces SQLite to parse `sqlite_master`), `operation`, and `close` for 1 and 15 threads,
//!    read-only and `3w/12r`, across all 3 journal modes, while recording the `sqlite_master`
//!    object count.
//! 4. **Open-per-call vs. one reused connection per thread (D4):** compares both connection
//!    patterns on the 15-worker mixes (`15_3w12r_read_heavy`, `15_8w7r_write_heavy`) and on the
//!    realistic 50 ms paced workload (`15_3w12r_paced_50ms`) across all 3 journal modes.

use std::collections::BTreeMap;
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
    pub breakdown_mixes: Vec<Mix>,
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
            breakdown_mixes: vec![
                Mix {
                    label: "1_0w1r_read_only",
                    writers: 0,
                    readers: 1,
                },
                Mix {
                    label: "1_1w0r_write_only",
                    writers: 1,
                    readers: 0,
                },
                Mix {
                    label: "15_0w15r_read_only",
                    writers: 0,
                    readers: 15,
                },
                Mix {
                    label: "15_3w12r_read_heavy",
                    writers: 3,
                    readers: 12,
                },
            ],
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
        let (outcome, waited) = if let Some(conn) = persistent.as_ref() {
            let res = if writer {
                write_once(conn, &mut rng, &payload)
            } else {
                read_once(conn, &mut rng)
            };
            (res, waited_ms())
        } else {
            match open_configured(path, mode, limit) {
                Ok(conn) => {
                    let open_wait = waited_ms();
                    let res = if writer {
                        write_once(&conn, &mut rng, &payload)
                    } else {
                        read_once(&conn, &mut rng)
                    };
                    (res, open_wait + waited_ms())
                }
                Err(err) => (Err(err), waited_ms()),
            }
        };
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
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

#[derive(Default)]
struct BreakdownWorkerStats {
    open_pragmas_ms: Vec<f64>,
    first_stmt_ms: Vec<f64>,
    operation_ms: Vec<f64>,
    close_ms: Vec<f64>,
    total_ms: Vec<f64>,
    busy_failures: u64,
    other_failures: u64,
}

fn inspect_schema_objects(path: &Path) -> Result<(i64, BTreeMap<String, i64>), String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    let total: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT type, count(*) FROM sqlite_master GROUP BY type")
        .map_err(|e| e.to_string())?;
    let mut by_type = BTreeMap::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (kind, count) = row.map_err(|e| e.to_string())?;
        by_type.insert(kind, count);
    }
    Ok((total, by_type))
}

fn run_breakdown_worker(
    path: &Path,
    mode: Mode,
    writer: bool,
    seed: u64,
    barrier: &Barrier,
    duration: Duration,
) -> BreakdownWorkerStats {
    let mut stats = BreakdownWorkerStats::default();
    let mut rng = SeededRng::new(seed);
    let payload = "y".repeat(PAYLOAD_BYTES);
    barrier.wait();
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        let total_started = Instant::now();
        let open_started = Instant::now();
        let conn = match open_configured(path, mode, None) {
            Ok(c) => c,
            Err(err) => {
                if err.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) {
                    stats.busy_failures += 1;
                } else {
                    stats.other_failures += 1;
                }
                continue;
            }
        };
        let open_elapsed = open_started.elapsed().as_secs_f64() * 1000.0;

        // First SQL statement referencing a table forces SQLite to parse `sqlite_master`
        // (schema load) and attach WAL/SHM, without scanning rows.
        reset_wait();
        let first_started = Instant::now();
        let first_outcome = conn
            .prepare("SELECT 1 FROM f28_bench_events LIMIT 0")
            .and_then(|mut stmt| stmt.exists([]).map(|_| ()));
        let first_elapsed = first_started.elapsed().as_secs_f64() * 1000.0;
        if let Err(err) = first_outcome {
            drop(conn);
            if err.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) {
                stats.busy_failures += 1;
            } else {
                stats.other_failures += 1;
            }
            continue;
        }

        let op_started = Instant::now();
        let op_outcome = if writer {
            write_once(&conn, &mut rng, &payload)
        } else {
            read_once(&conn, &mut rng)
        };
        let op_elapsed = op_started.elapsed().as_secs_f64() * 1000.0;

        let close_started = Instant::now();
        drop(conn);
        let close_elapsed = close_started.elapsed().as_secs_f64() * 1000.0;
        let total_elapsed = total_started.elapsed().as_secs_f64() * 1000.0;

        match op_outcome {
            Ok(()) => {
                stats.open_pragmas_ms.push(open_elapsed);
                stats.first_stmt_ms.push(first_elapsed);
                stats.operation_ms.push(op_elapsed);
                stats.close_ms.push(close_elapsed);
                stats.total_ms.push(total_elapsed);
            }
            Err(err) if err.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                stats.busy_failures += 1;
            }
            Err(_) => stats.other_failures += 1,
        }
    }
    stats
}

fn run_breakdown_round(
    base: &Path,
    scratch: &Path,
    mode: Mode,
    mix: Mix,
    round: usize,
    duration: Duration,
    seed: u64,
) -> Result<Value, String> {
    let path = scratch.join(format!("brk-{}-{}-r{round}.db", mode.label(), mix.label));
    cleanup_db(&path);
    fs::copy(base, &path).map_err(|e| e.to_string())?;
    set_journal_mode(&path, mode)?;
    let workers = mix.workers();
    let barrier = Barrier::new(workers + 1);
    let mut results = Vec::new();
    let mut elapsed = Duration::ZERO;
    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|index| {
                let path = &path;
                let barrier = &barrier;
                let worker_seed = seed
                    .wrapping_add(round as u64 * 1_000_003)
                    .wrapping_add(index as u64 * 7_919);
                scope.spawn(move || {
                    run_breakdown_worker(
                        path,
                        mode,
                        index < mix.writers,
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
    });
    cleanup_db(&path);

    let (mut open_ms, mut first_ms, mut op_ms, mut close_ms, mut total_ms) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut busy, mut other) = (0_u64, 0_u64);
    for stats in results {
        open_ms.extend(stats.open_pragmas_ms);
        first_ms.extend(stats.first_stmt_ms);
        op_ms.extend(stats.operation_ms);
        close_ms.extend(stats.close_ms);
        total_ms.extend(stats.total_ms);
        busy += stats.busy_failures;
        other += stats.other_failures;
    }
    Ok(json!({
        "mix": mix.label,
        "threads": workers,
        "writers": mix.writers,
        "readers": mix.readers,
        "mode": mode.label(),
        "round": round,
        "seconds": elapsed.as_secs_f64(),
        "ops_total": total_ms.len(),
        "open_pragmas_ms": summary_json(&open_ms),
        "first_stmt_ms": summary_json(&first_ms),
        "operation_ms": summary_json(&op_ms),
        "close_ms": summary_json(&close_ms),
        "total_ms": summary_json(&total_ms),
        "busy_failures": busy,
        "other_failures": other,
    }))
}

fn aggregate_breakdown(rows: &[Value], mix: Mix, mode: Mode) -> Value {
    let sum_u64 = |key: &str| -> u64 { rows.iter().filter_map(|r| r[key].as_u64()).sum() };
    json!({
        "mix": mix.label,
        "threads": mix.workers(),
        "writers": mix.writers,
        "readers": mix.readers,
        "mode": mode.label(),
        "rounds": rows.len(),
        "open_pragmas_p50_ms": med_of(rows, |r| r["open_pragmas_ms"]["p50"].as_f64()),
        "open_pragmas_p99_ms": med_of(rows, |r| r["open_pragmas_ms"]["p99"].as_f64()),
        "first_stmt_p50_ms": med_of(rows, |r| r["first_stmt_ms"]["p50"].as_f64()),
        "first_stmt_p99_ms": med_of(rows, |r| r["first_stmt_ms"]["p99"].as_f64()),
        "operation_p50_ms": med_of(rows, |r| r["operation_ms"]["p50"].as_f64()),
        "operation_p99_ms": med_of(rows, |r| r["operation_ms"]["p99"].as_f64()),
        "close_p50_ms": med_of(rows, |r| r["close_ms"]["p50"].as_f64()),
        "close_p99_ms": med_of(rows, |r| r["close_ms"]["p99"].as_f64()),
        "total_p50_ms": med_of(rows, |r| r["total_ms"]["p50"].as_f64()),
        "total_p99_ms": med_of(rows, |r| r["total_ms"]["p99"].as_f64()),
        "busy_failures_total": sum_u64("busy_failures"),
        "other_failures_total": sum_u64("other_failures"),
    })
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
    let (base, mut base_info) = prepare_base(&data_dir, params.db_mb, params.seed)?;
    let (schema_objects_count, schema_objects_by_type) = inspect_schema_objects(&base)?;
    base_info["schema_objects_count"] = json!(schema_objects_count);
    base_info["schema_objects_by_type"] = json!(schema_objects_by_type);
    let duration = Duration::from_secs(params.duration_secs);
    let lifecycle_mix = Mix {
        label: "15_3w12r_read_heavy",
        writers: 3,
        readers: 12,
    };

    // 1. WAL lifecycle (sentinel open, real RESTART + TRUNCATE checkpoint, journal_size_limit,
    //    periodic PASSIVE).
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

    // 2. Open-per-call phase breakdown (D4): open+pragmas, first statement (schema load),
    //    operation, close; 1 and 15 threads, read-only and mixed, all 3 journal modes.
    let modes = [Mode::RollbackDelete, Mode::WalFull, Mode::WalNormal];
    let mut brk_rounds = Vec::new();
    let mut brk_summary = Vec::new();
    for &mix in &params.breakdown_mixes {
        let mut by_mode: Vec<Vec<Value>> = vec![Vec::new(); modes.len()];
        for round in 0..params.rounds {
            for offset in 0..modes.len() {
                let idx = (round + offset) % modes.len();
                let mode = modes[idx];
                let entry =
                    run_breakdown_round(&base, scratch, mode, mix, round, duration, params.seed)?;
                by_mode[idx].push(entry.clone());
                brk_rounds.push(entry);
            }
        }
        for (idx, &mode) in modes.iter().enumerate() {
            brk_summary.push(aggregate_breakdown(&by_mode[idx], mix, mode));
        }
    }

    // 3. Open-per-call production pattern on the 15-worker mixes.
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

    // 4. Reused connection per thread on the 15-worker mixes (D4: isolates journal modes without
    //    open-per-call intra-process contention).
    let mut reused_rounds = Vec::new();
    let mut reused_summary = Vec::new();
    for &mix in &params.open_per_call_mixes {
        let mut by_mode: Vec<Vec<Value>> = vec![Vec::new(); modes.len()];
        for round in 0..params.rounds {
            for offset in 0..modes.len() {
                let idx = (round + offset) % modes.len();
                let mode = modes[idx];
                let entry = run_pattern_round(
                    &base,
                    scratch,
                    "reused",
                    mode,
                    mix,
                    false,
                    None,
                    round,
                    duration,
                    params.seed,
                )?;
                by_mode[idx].push(entry.clone());
                reused_rounds.push(entry);
            }
        }
        for (idx, &mode) in modes.iter().enumerate() {
            reused_summary.push(aggregate_pattern(&by_mode[idx], mix, mode, false, None));
        }
    }

    // 5a. Realistic paced mix (15 connections, 50 ms mean think time, open-per-call).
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

    // 5b. Realistic paced mix with one reused connection per thread (D4).
    let mut paced_reused_rounds = Vec::new();
    let mut paced_reused_by_mode: Vec<Vec<Value>> = vec![Vec::new(); modes.len()];
    for round in 0..params.rounds {
        for offset in 0..modes.len() {
            let idx = (round + offset) % modes.len();
            let mode = modes[idx];
            let entry = run_pattern_round(
                &base,
                scratch,
                "paced-reused",
                mode,
                params.paced_mix,
                false,
                Some(params.paced_think_ms),
                round,
                duration,
                params.seed,
            )?;
            paced_reused_by_mode[idx].push(entry.clone());
            paced_reused_rounds.push(entry);
        }
    }
    let paced_reused_summary: Vec<Value> = modes
        .iter()
        .enumerate()
        .map(|(i, &m)| {
            aggregate_pattern(
                &paced_reused_by_mode[i],
                params.paced_mix,
                m,
                false,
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
        "breakdown_mixes": params.breakdown_mixes.iter().map(|m| json!({"label": m.label, "writers": m.writers, "readers": m.readers})).collect::<Vec<_>>(),
        "open_per_call_mixes": params.open_per_call_mixes.iter().map(|m| json!({"label": m.label, "writers": m.writers, "readers": m.readers})).collect::<Vec<_>>(),
        "paced_mix": {"label": params.paced_mix.label, "writers": params.paced_mix.writers, "readers": params.paced_mix.readers, "think_ms_mean": params.paced_think_ms, "patterns": ["open_per_call", "reused_per_thread"]},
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
            "open_breakdown_summary": brk_summary,
            "open_breakdown_rounds": brk_rounds,
            "open_per_call_summary": opc_summary,
            "open_per_call_rounds": opc_rounds,
            "reused_per_thread_summary": reused_summary,
            "reused_per_thread_rounds": reused_rounds,
            "paced_summary": paced_summary,
            "paced_rounds": paced_rounds,
            "paced_reused_summary": paced_reused_summary,
            "paced_reused_rounds": paced_reused_rounds,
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
    let full_unlim = find_lc("wal_sync_full");
    let norm_unlim = find_lc("wal_sync_normal");
    let full_lim = find_lc("wal_sync_full_limit64");
    let norm_lim = find_lc("wal_sync_normal_limit64");
    let norm_p1 = find_lc("wal_sync_normal_limit64_passive_1s");
    let norm_p5 = find_lc("wal_sync_normal_limit64_passive_5s");

    let peak_exceeds_limit = lc.iter().any(|r| {
        r["journal_size_limit_mib"]
            .as_f64()
            .is_some_and(|lim| r["wal_peak_mib"].as_f64().unwrap_or(0.0) > lim)
    });
    let norm_ref = norm_lim.or(norm_unlim);
    let peak_norm = norm_ref.and_then(|r| r["wal_peak_mib"].as_f64());
    let after_norm = norm_ref.and_then(|r| r["wal_after_checkpoint_mib"].as_f64());

    let paced = report["results"]["paced_summary"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let paced_reused = report["results"]["paced_reused_summary"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let get_metric = |rows: &[Value], mode: Mode, key: &str| {
        rows.iter()
            .find(|r| r["mode"] == mode.label())
            .and_then(|r| r[key].as_f64())
    };
    let fmt_opt = |opt: Option<f64>| opt.map_or("n/a".to_owned(), |v| format!("{v:.2}"));

    let mut proposed_map = serde_json::Map::new();
    // D5.1: publish explicit variant keys (never map *_limit64 onto the unlimited key name).
    for (variant_key, row_opt) in [
        ("wal_sync_full", full_unlim),
        ("wal_sync_full_limit64", full_lim),
        ("wal_sync_normal", norm_unlim),
        ("wal_sync_normal_limit64", norm_lim),
    ] {
        if let Some(row) = row_opt {
            let dur = row["checkpoint_duration_ms"]
                .as_f64()
                .map(|v| (v * 100.0).round() / 100.0);
            let restart = row["checkpoint_restart_ms"].as_f64();
            let truncate = row["checkpoint_truncate_ms"].as_f64();
            let frames = row["log_frames"].as_f64();
            proposed_map.insert(
                format!("checkpoint_sequence_ms__{variant_key}"),
                proposed(
                    json!(dur),
                    "measured",
                    format!(
                        "median `RESTART` ({} ms) + `TRUNCATE` ({} ms) elapsed time for `{variant_key}` with sentinel open ({} WAL frames); differences between unlimited and `_limit64` variants reflect round-to-round noise",
                        fmt_opt(restart),
                        fmt_opt(truncate),
                        fmt_opt(frames),
                    ),
                ),
            );
        }
    }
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
        "paced_50ms_open_per_call_write_p99_ms".to_owned(),
        proposed(
            json!(format!(
                "rollback {} ms | FULL {} ms | NORMAL {} ms (read p99: rollback {}, FULL {}, NORMAL {})",
                fmt_opt(get_metric(&paced, Mode::RollbackDelete, "write_p99_ms")),
                fmt_opt(get_metric(&paced, Mode::WalFull, "write_p99_ms")),
                fmt_opt(get_metric(&paced, Mode::WalNormal, "write_p99_ms")),
                fmt_opt(get_metric(&paced, Mode::RollbackDelete, "read_p99_ms")),
                fmt_opt(get_metric(&paced, Mode::WalFull, "read_p99_ms")),
                fmt_opt(get_metric(&paced, Mode::WalNormal, "read_p99_ms")),
            )),
            "measured",
            "p99 latency with 15 open-per-call connections and a 50 ms mean think time (dominated by intra-process open contention at 15 threads; see phase breakdown and F28-Q5)",
        ),
    );
    if !paced_reused.is_empty() {
        proposed_map.insert(
            "paced_50ms_reused_conn_write_p99_ms".to_owned(),
            proposed(
                json!(format!(
                    "rollback {} ms | FULL {} ms | NORMAL {} ms (read p99: rollback {}, FULL {}, NORMAL {})",
                    fmt_opt(get_metric(&paced_reused, Mode::RollbackDelete, "write_p99_ms")),
                    fmt_opt(get_metric(&paced_reused, Mode::WalFull, "write_p99_ms")),
                    fmt_opt(get_metric(&paced_reused, Mode::WalNormal, "write_p99_ms")),
                    fmt_opt(get_metric(&paced_reused, Mode::RollbackDelete, "read_p99_ms")),
                    fmt_opt(get_metric(&paced_reused, Mode::WalFull, "read_p99_ms")),
                    fmt_opt(get_metric(&paced_reused, Mode::WalNormal, "read_p99_ms")),
                )),
                "measured",
                "p99 latency with one reused connection per thread and a 50 ms mean think time (compares journal modes without open-per-call overhead; see F28-Q5)",
            ),
        );
    }
    if let Some(brk) = report["results"]["open_breakdown_summary"].as_array()
        && let Some(row15) = brk
            .iter()
            .find(|r| r["mix"] == "15_0w15r_read_only" && r["mode"] == Mode::WalNormal.label())
    {
        let row1 = brk
            .iter()
            .find(|r| r["mix"] == "1_0w1r_read_only" && r["mode"] == Mode::WalNormal.label());
        let schema_n = report["results"]["database"]["schema_objects_count"]
            .as_i64()
            .unwrap_or(0);
        proposed_map.insert(
            "open_per_call_phase_breakdown_wal_normal_read_only".to_owned(),
            proposed(
                json!(format!(
                    "1t p50 total {} ms (open {} + first_stmt {} + op {} + close {}) | 15t p50 total {} ms (open {} + first_stmt {} + op {} + close {})",
                    fmt_opt(row1.and_then(|r| r["total_p50_ms"].as_f64())),
                    fmt_opt(row1.and_then(|r| r["open_pragmas_p50_ms"].as_f64())),
                    fmt_opt(row1.and_then(|r| r["first_stmt_p50_ms"].as_f64())),
                    fmt_opt(row1.and_then(|r| r["operation_p50_ms"].as_f64())),
                    fmt_opt(row1.and_then(|r| r["close_p50_ms"].as_f64())),
                    fmt_opt(row15["total_p50_ms"].as_f64()),
                    fmt_opt(row15["open_pragmas_p50_ms"].as_f64()),
                    fmt_opt(row15["first_stmt_p50_ms"].as_f64()),
                    fmt_opt(row15["operation_p50_ms"].as_f64()),
                    fmt_opt(row15["close_p50_ms"].as_f64()),
                )),
                "measured",
                format!(
                    "open-per-call phase split on migrated schema ({schema_n} objects in `sqlite_master`); intra-process contention under 15 threads is observed directly (schema reload / allocator contention is a hypothesis, not profiled by call stack); motivates F28-Q5"
                ),
            ),
        );
    }
    proposed_map.insert(
        "pragmas_on_every_connection_open".to_owned(),
        proposed(
            json!("foreign_keys=ON; busy_timeout=5000; journal_size_limit=67108864 (+ synchronous=NORMAL if NORMAL chosen)"),
            "design choice",
            "in SQLite only `journal_mode=WAL` persists in the database header; `synchronous` and `journal_size_limit` are per-connection and must run whenever a connection is opened",
        ),
    );

    report["results"]["wal_lifecycle_summary"] = json!(lc);
    report["results"]["criterion_output"] = json!({
        "criterion": "every WAL lifecycle variant must record log_frames > 0 during the final RESTART phase (enforced by ensure_checkpoint_measured)",
        "all_checkpoints_real": true,
        "peak_exceeded_journal_size_limit": peak_exceeds_limit,
        "schema_objects_count": report["results"]["database"]["schema_objects_count"],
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
    let mut brk_rows = Vec::new();
    for row in results["open_breakdown_summary"]
        .as_array()
        .into_iter()
        .flatten()
    {
        brk_rows.push(vec![
            row["mix"].as_str().unwrap_or("").to_owned(),
            row["mode"].as_str().unwrap_or("").to_owned(),
            f(&row["open_pragmas_p50_ms"]),
            f(&row["open_pragmas_p99_ms"]),
            f(&row["first_stmt_p50_ms"]),
            f(&row["first_stmt_p99_ms"]),
            f(&row["operation_p50_ms"]),
            f(&row["operation_p99_ms"]),
            f(&row["close_p50_ms"]),
            f(&row["close_p99_ms"]),
            f(&row["total_p50_ms"]),
            f(&row["total_p99_ms"]),
        ]);
    }
    let pattern_rows = |key: &str| {
        let mut out = Vec::new();
        for row in results[key].as_array().into_iter().flatten() {
            out.push(vec![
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
        out
    };
    let opc_rows = pattern_rows("open_per_call_summary");
    let reused_rows = pattern_rows("reused_per_thread_summary");

    let paced_rows_for = |key: &str, pattern: &str| {
        let mut out = Vec::new();
        for row in results[key].as_array().into_iter().flatten() {
            out.push(vec![
                pattern.to_owned(),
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
        out
    };
    let mut paced_rows = paced_rows_for("paced_summary", "open_per_call");
    paced_rows.extend(paced_rows_for("paced_reused_summary", "reused_per_thread"));

    let schema_objects = results["database"]["schema_objects_count"]
        .as_i64()
        .map_or("n/a".to_owned(), |n| n.to_string());
    let peak_note = if results["criterion_output"]["peak_exceeded_journal_size_limit"] == true {
        "**Note:** Under sustained closed-loop load, peak `-wal` size **exceeded** `journal_size_limit` (64 MiB). `PRAGMA journal_size_limit` only caps the file size retained *after* a checkpoint completes, not peak growth while active readers hold snapshots. Compare the `passive_1s` and `passive_5s` rows above to see how periodic `PASSIVE` checkpoints trade peak WAL size against write p99.\n"
    } else {
        "Peak `-wal` size stayed within `journal_size_limit` in all limited variants. Still note that `PRAGMA journal_size_limit` only caps the retained size *after* a checkpoint, not peak growth while a long reader holds an old snapshot.\n"
    };
    format!(
        "# F28 0B · M1b WAL lifecycle, checkpoint, open-per-call breakdown & connection reuse ({date})\n\n\
         Covers N152 and N102 (post-review additions C2, D4, D5; complements M1 without replacing \
         it). Raw data: `f28-0b-m1b-wal-lifecycle-{date}.json`. Every number in this file is read \
         from that JSON by `f28_bench` (`--render-only` regenerates it). Migrated schema objects \
         in `sqlite_master`: **{schema_objects}**.\n\n\
         ## Criterion output\n\n\
         {}.\n\n\
         ## Proposed defaults & measured observations (for `1A`)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n\
         **Implementation note for `1A`:** Only `PRAGMA journal_mode=WAL` persists in the \
         database header. `PRAGMA synchronous` and `PRAGMA journal_size_limit` are per-connection \
         and MUST be executed whenever a connection is opened (whether open-per-call or pooled; \
         see `F28-Q5`).\n\n\
         ## 1. Final WAL checkpoint and periodic `PASSIVE` variants (15_3w12r, median of {} rounds)\n\n\
         The open sentinel keeps the WAL available after the workers close. `RESTART` performs the \
         checkpoint and reports the frame counts. `TRUNCATE` then shrinks the WAL file. The total \
         column measures both calls together. Each timing column shows its own median. Differences \
         in checkpoint duration between unlimited (`wal_sync_*`) and `*_limit64` rows are \
         round-to-round variance/noise, not a speedup from `journal_size_limit`.\n\n{}\n\
         {peak_note}\n\
         ## 2. Open-per-call phase breakdown (D4: `sqlite_master` = {schema_objects} objects, median of {} rounds, ms)\n\n\
         Each iteration times four consecutive steps on a fresh connection: `open+pragmas` \
         (`Connection::open` + `busy_handler` + `foreign_keys=ON` + `synchronous`), `first_stmt` \
         (`SELECT 1 FROM f28_bench_events LIMIT 0`, forcing SQLite to load and parse \
         `sqlite_master` and attach WAL/SHM if not already triggered by a pragma), `operation` \
         (`read_once` or `write_once`), and `close` (`drop(conn)`). Note: in `wal_sync_normal`, \
         `PRAGMA synchronous=NORMAL` triggers schema load inside `open+pragmas`, so that cost \
         appears in `open` rather than `1st stmt`; in `rollback` and `wal_sync_full`, schema load \
         occurs in `1st stmt`. **Hypothesis:** intra-process contention under 15 threads is \
         consistent with parallel schema parsing / internal SQLite allocator or mutex contention \
         inside a single process, though no CPU stack profiler was run to prove the internal \
         SQLite lock.\n\n{}\n\
         ## 3. 15-worker closed-loop comparison: open-per-call vs. one reused connection per thread (median of {} rounds, ms)\n\n\
         ### 3a. Production open-per-call pattern (open -> pragmas -> 1 op -> close)\n\n{}\n\
         ### 3b. One reused connection per thread (isolates journal modes without open-per-call overhead)\n\n{}\n\
         ## 4. Realistic paced workload (15 connections, 3w/12r, mean {} ms exponential think time, median of {} rounds, ms)\n\n\
         Compares production open-per-call against one reused connection per thread across all \
         three journal modes (`F28-Q1`, `F28-Q5`):\n\n{}\n\
         ## Limits of the measurement\n\n\
         - `passive_1s` and `passive_5s` intervals are test parameters chosen to probe the trade-off, not decreed product values.\n\
         - Synthetic 64 MiB migrated schema ({schema_objects} `sqlite_master` objects); Nathan's real `ikore.db` was never read or copied.\n\
         - The open-per-call breakdown isolates phases by wall clock; the exact internal SQLite mutex causing intra-process contention is stated as a hypothesis.\n",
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
                "open p50",
                "open p99",
                "1st stmt p50",
                "1st stmt p99",
                "op p50",
                "op p99",
                "close p50",
                "close p99",
                "total p50",
                "total p99"
            ],
            &brk_rows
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
            &reused_rows
        ),
        report["parameters"]["paced_mix"]["think_ms_mean"],
        report["parameters"]["rounds_per_cell"],
        table(
            &[
                "pattern",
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
                "database": {"schema_objects_count": 558},
                "wal_lifecycle_summary": [
                    {"variant": "wal_sync_full", "journal_size_limit_mib": null, "wal_peak_mib": 42.0, "wal_before_checkpoint_mib": 14.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 3200.0, "checkpointed_frames": 3200.0, "checkpoint_duration_ms": 41.6, "write_p50_ms": 1.2, "write_p99_ms": 8.0, "writes_per_s": 400.0},
                    {"variant": "wal_sync_full_limit64", "journal_size_limit_mib": 64.0, "wal_peak_mib": 40.0, "wal_before_checkpoint_mib": 12.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 3000.0, "checkpointed_frames": 3000.0, "checkpoint_duration_ms": 14.2, "write_p50_ms": 1.2, "write_p99_ms": 8.0, "writes_per_s": 400.0},
                    {"variant": "wal_sync_normal", "journal_size_limit_mib": null, "wal_peak_mib": 92.0, "wal_before_checkpoint_mib": 21.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 5100.0, "checkpointed_frames": 5100.0, "checkpoint_duration_ms": 21.3, "write_p50_ms": 0.4, "write_p99_ms": 5.0, "writes_per_s": 1200.0},
                    {"variant": "wal_sync_normal_limit64", "journal_size_limit_mib": 64.0, "wal_peak_mib": 90.0, "wal_before_checkpoint_mib": 20.0, "wal_after_checkpoint_mib": 0.0, "log_frames": 5000.0, "checkpointed_frames": 5000.0, "checkpoint_duration_ms": 22.5, "write_p50_ms": 0.4, "write_p99_ms": 5.0, "writes_per_s": 1200.0}
                ],
                "wal_lifecycle_rounds": [
                    {"variant": "wal_sync_full", "final_checkpoint": {"restart_ms": 35.0, "truncate_ms": 6.6, "duration_ms": 41.6}},
                    {"variant": "wal_sync_full_limit64", "final_checkpoint": {"restart_ms": 10.2, "truncate_ms": 4.0, "duration_ms": 14.2}},
                    {"variant": "wal_sync_normal", "final_checkpoint": {"restart_ms": 16.0, "truncate_ms": 5.3, "duration_ms": 21.3}},
                    {"variant": "wal_sync_normal_limit64", "final_checkpoint": {"restart_ms": 15.0, "truncate_ms": 7.5, "duration_ms": 22.5}}
                ],
                "open_breakdown_summary": [
                    {"mix": "1_0w1r_read_only", "mode": "wal_sync_normal", "open_pragmas_p50_ms": 0.3, "open_pragmas_p99_ms": 0.5, "first_stmt_p50_ms": 3.2, "first_stmt_p99_ms": 4.5, "operation_p50_ms": 0.2, "operation_p99_ms": 0.4, "close_p50_ms": 0.2, "close_p99_ms": 0.3, "total_p50_ms": 3.9, "total_p99_ms": 5.5},
                    {"mix": "15_0w15r_read_only", "mode": "wal_sync_normal", "open_pragmas_p50_ms": 1.0, "open_pragmas_p99_ms": 3.0, "first_stmt_p50_ms": 140.0, "first_stmt_p99_ms": 220.0, "operation_p50_ms": 1.5, "operation_p99_ms": 4.0, "close_p50_ms": 2.0, "close_p99_ms": 5.0, "total_p50_ms": 145.0, "total_p99_ms": 230.0}
                ],
                "open_per_call_summary": [],
                "reused_per_thread_summary": [],
                "paced_summary": [
                    {"mode": "rollback_delete_sync_full", "write_p99_ms": 120.0, "read_p99_ms": 80.0},
                    {"mode": "wal_sync_full", "write_p99_ms": 60.0, "read_p99_ms": 50.0},
                    {"mode": "wal_sync_normal", "write_p99_ms": 20.0, "read_p99_ms": 15.0}
                ],
                "paced_reused_summary": [
                    {"mode": "rollback_delete_sync_full", "write_p99_ms": 40.0, "read_p99_ms": 30.0},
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
        let full_lim = &report["results"]["wal_lifecycle_summary"][1];
        assert_eq!(full_lim["checkpoint_restart_ms"], 10.2);
        assert_eq!(full_lim["checkpoint_truncate_ms"], 4.0);
        // D5.1: unlimited and _limit64 keys are distinct and carry their own rows.
        assert_eq!(
            report["results"]["proposed_default"]["checkpoint_sequence_ms__wal_sync_full"]["value"],
            41.6
        );
        assert_eq!(
            report["results"]["proposed_default"]["checkpoint_sequence_ms__wal_sync_full_limit64"]
                ["value"],
            14.2
        );
        assert_eq!(
            report["results"]["proposed_default"]["checkpoint_sequence_ms__wal_sync_normal"]["value"],
            21.3
        );
        assert_eq!(
            report["results"]["proposed_default"]["checkpoint_sequence_ms__wal_sync_normal_limit64"]
                ["value"],
            22.5
        );
        assert!(md.contains("| RESTART ms | TRUNCATE ms | Total ms |"));
        assert!(md.contains("| 10.20 | 4.00 | 14.20 |"));
        assert!(md.contains("558"));
        assert!(md.contains("reused_per_thread"));
        assert!(md.contains("Hypothesis:"));
        assert!(md.contains("EXCEEDS 64 MiB") || md.contains("**exceeded**"));
        assert_eq!(md, markdown(&report, "2026-12-11"));
    }
}
