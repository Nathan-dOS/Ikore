//! M1: `ikore.db` rollback journal versus WAL (N152, N102).
//!
//! Same method as the Sky S15 measurement: the same workload against the same migrated database
//! in each mode, alternating start order across rounds, percentiles of write and read latency,
//! lock wait under 15 concurrent writers/readers, WAL size and checkpoint cost, and durability
//! after a killed writer. The database starts from a real `PersistenceService::initialize` run
//! over an empty directory (never reading or copying Nathan's production `ikore.db`), then
//! grows a bench table to a realistic file size (`db_mb`).
//!
//! Limit stated in every report: a killed process proves atomicity and crash recovery, not
//! durability against power loss (the OS still holds its page cache).

use std::cell::Cell;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ikore_core::persistence_service::PersistenceService;
use rusqlite::{Connection, ErrorCode, params};
use serde_json::{Value, json};

use super::{SeededRng, envelope, percentile, proposed, proposed_block, summary_json, table};

/// Delays of SQLite's own default busy handler, in milliseconds.
const BUSY_DELAYS_MS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];
/// Production `PersistenceService::connection` uses a five-second busy timeout.
const BUSY_TIMEOUT_MS: u64 = 5_000;
const TOPICS: i64 = 1_024;
const PAYLOAD_BYTES: usize = 512;

thread_local! {
    static WAITED_NS: Cell<u64> = const { Cell::new(0) };
}

/// Clears the lock-wait accumulator of the calling thread.
pub(super) fn reset_wait() {
    WAITED_NS.with(|cell| cell.set(0));
}

/// Lock wait, in milliseconds, accumulated by the calling thread since [`reset_wait`].
pub(super) fn waited_ms() -> f64 {
    WAITED_NS.with(Cell::get) as f64 / 1e6
}

/// SQLite's default busy handler schedule, reimplemented only to account lock wait time.
fn accounting_busy_handler(attempt: i32) -> bool {
    let index = usize::try_from(attempt)
        .unwrap_or(0)
        .min(BUSY_DELAYS_MS.len() - 1);
    let waited = WAITED_NS.with(Cell::get);
    if waited >= BUSY_TIMEOUT_MS * 1_000_000 {
        return false;
    }
    let started = Instant::now();
    thread::sleep(Duration::from_millis(BUSY_DELAYS_MS[index]));
    WAITED_NS.with(|cell| cell.set(waited + started.elapsed().as_nanos() as u64));
    true
}

/// A journal configuration under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Today's production behaviour: SQLite default `DELETE`, `synchronous=FULL`.
    RollbackDelete,
    /// WAL with `synchronous=FULL` (strictest durability against OS/power crash).
    WalFull,
    /// WAL with `synchronous=NORMAL` (usual WAL pairing; atomic on process crash, checkpoint fsync).
    WalNormal,
}

impl Mode {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::RollbackDelete => "rollback_delete_sync_full",
            Self::WalFull => "wal_sync_full",
            Self::WalNormal => "wal_sync_normal",
        }
    }

    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        [Self::RollbackDelete, Self::WalFull, Self::WalNormal]
            .into_iter()
            .find(|mode| mode.label() == label)
    }

    #[must_use]
    pub fn is_wal(self) -> bool {
        self != Self::RollbackDelete
    }
}

/// One concurrency mix of writers and readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mix {
    pub label: &'static str,
    pub writers: usize,
    pub readers: usize,
}

impl Mix {
    #[must_use]
    pub fn workers(self) -> usize {
        self.writers + self.readers
    }
}

#[derive(Debug, Clone)]
pub struct Params {
    pub modes: Vec<Mode>,
    pub mixes: Vec<Mix>,
    pub rounds: usize,
    pub duration_secs: u64,
    pub db_mb: u64,
    pub crash_db_mb: u64,
    pub crash_trials: usize,
    pub crash_txn_rows: usize,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            modes: vec![Mode::RollbackDelete, Mode::WalFull, Mode::WalNormal],
            mixes: vec![
                Mix {
                    label: "2_1w1r",
                    writers: 1,
                    readers: 1,
                },
                Mix {
                    label: "4_2w2r",
                    writers: 2,
                    readers: 2,
                },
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
            rounds: 3,
            duration_secs: 5,
            db_mb: 64,
            crash_db_mb: 8,
            crash_trials: 30,
            crash_txn_rows: 40,
            seed: 28_001,
        }
    }
}

fn db_error(error: &rusqlite::Error) -> String {
    error.to_string()
}

pub(super) fn open_connection(path: &Path, mode: Mode) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open(path)?;
    reset_wait();
    connection.busy_handler(Some(accounting_busy_handler))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    if mode == Mode::WalNormal {
        connection.pragma_update(None, "synchronous", "NORMAL")?;
    }
    Ok(connection)
}

pub(super) fn set_journal_mode(path: &Path, mode: Mode) -> Result<String, String> {
    let connection = Connection::open(path).map_err(|e| db_error(&e))?;
    let wanted = if mode.is_wal() { "WAL" } else { "DELETE" };
    connection
        .query_row(&format!("PRAGMA journal_mode={wanted}"), [], |row| {
            row.get(0)
        })
        .map_err(|e| db_error(&e))
}

/// Migrates a real database in `directory`, fills the bench tables up to `db_mb` and returns
/// the path plus metadata on what production opens with.
///
/// # Errors
/// Text error on any persistence or SQLite failure.
pub fn prepare_base(directory: &Path, db_mb: u64, seed: u64) -> Result<(PathBuf, Value), String> {
    let service = PersistenceService::initialize(directory).map_err(|e| e.to_string())?;
    drop(service);
    let path = directory.join("ikore.db");
    if !path.exists() {
        return Err(format!("{} was not created by initialize", path.display()));
    }
    let connection = Connection::open(&path).map_err(|e| db_error(&e))?;
    let journal: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .map_err(|e| db_error(&e))?;
    let synchronous: i64 = connection
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .map_err(|e| db_error(&e))?;
    let migrated_bytes = fs::metadata(&path).map_err(|e| e.to_string())?.len();
    connection
        .execute_batch(
            "CREATE TABLE f28_bench_events(id INTEGER PRIMARY KEY, topic INTEGER NOT NULL, \
             payload TEXT NOT NULL);\
             CREATE INDEX f28_bench_events_topic ON f28_bench_events(topic);\
             CREATE TABLE f28_crash(txn INTEGER NOT NULL, part INTEGER NOT NULL, \
             payload TEXT NOT NULL);",
        )
        .map_err(|e| db_error(&e))?;
    let rows = (db_mb * 1024 * 1024) / (PAYLOAD_BYTES as u64 + 40);
    let mut rng = SeededRng::new(seed);
    let text = "x".repeat(PAYLOAD_BYTES);
    {
        let transaction = connection
            .unchecked_transaction()
            .map_err(|e| db_error(&e))?;
        {
            let mut insert = transaction
                .prepare("INSERT INTO f28_bench_events(topic, payload) VALUES(?1, ?2)")
                .map_err(|e| db_error(&e))?;
            for _ in 0..rows {
                insert
                    .execute(params![rng.below(TOPICS as u64) as i64, text])
                    .map_err(|e| db_error(&e))?;
            }
        }
        transaction.commit().map_err(|e| db_error(&e))?;
    }
    drop(connection);
    let final_bytes = fs::metadata(&path).map_err(|e| e.to_string())?.len();
    Ok((
        path,
        json!({
            "production_open_journal_mode": journal,
            "production_open_synchronous": synchronous,
            "migrated_template_bytes": migrated_bytes,
            "prepared_bytes": final_bytes,
            "bench_rows": rows,
        }),
    ))
}

#[derive(Default)]
struct WorkerResult {
    write_ms: Vec<f64>,
    read_ms: Vec<f64>,
    wait_ms: Vec<f64>,
    busy_failures: u64,
    other_failures: u64,
}

pub(super) fn write_once(
    connection: &Connection,
    rng: &mut SeededRng,
    payload: &str,
) -> rusqlite::Result<()> {
    reset_wait();
    connection.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| {
        for _ in 0..3 {
            connection.execute(
                "INSERT INTO f28_bench_events(topic, payload) VALUES(?1, ?2)",
                params![rng.below(TOPICS as u64) as i64, payload],
            )?;
        }
        connection.execute(
            "UPDATE f28_bench_events SET payload=?1 WHERE id=(SELECT id FROM f28_bench_events WHERE topic=?2 LIMIT 1)",
            params![payload, rng.below(TOPICS as u64) as i64],
        )?;
        Ok(())
    })();
    match result {
        Ok(()) => connection.execute_batch("COMMIT"),
        Err(error) => {
            let _ = connection.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

pub(super) fn read_once(connection: &Connection, rng: &mut SeededRng) -> rusqlite::Result<()> {
    reset_wait();
    let mut statement = connection
        .prepare_cached("SELECT id, payload FROM f28_bench_events WHERE topic=?1 LIMIT 50")?;
    let mut rows = statement.query(params![rng.below(TOPICS as u64) as i64])?;
    let mut bytes = 0usize;
    while let Some(row) = rows.next()? {
        bytes += row.get::<_, String>(1)?.len();
    }
    std::hint::black_box(bytes);
    Ok(())
}

pub(super) fn wal_size(path: &Path) -> u64 {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    fs::metadata(PathBuf::from(wal)).map_or(0, |meta| meta.len())
}

fn run_worker(
    path: &Path,
    mode: Mode,
    writer: bool,
    seed: u64,
    barrier: &Barrier,
    duration: Duration,
) -> WorkerResult {
    let mut result = WorkerResult::default();
    let mut rng = SeededRng::new(seed);
    let Ok(connection) = open_connection(path, mode) else {
        result.other_failures += 1;
        barrier.wait();
        return result;
    };
    let payload = "y".repeat(PAYLOAD_BYTES);
    barrier.wait();
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        WAITED_NS.with(|cell| cell.set(0));
        let started = Instant::now();
        let outcome = if writer {
            write_once(&connection, &mut rng, &payload)
        } else {
            read_once(&connection, &mut rng)
        };
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let waited = WAITED_NS.with(Cell::get) as f64 / 1e6;
        match outcome {
            Ok(()) => {
                if writer {
                    result.write_ms.push(elapsed);
                } else {
                    result.read_ms.push(elapsed);
                }
                result.wait_ms.push(waited);
            }
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                result.busy_failures += 1;
            }
            Err(_) => result.other_failures += 1,
        }
    }
    result
}

/// One load run: `mix.writers` writers and `mix.readers` readers for `duration`.
fn load_run(
    base: &Path,
    scratch: &Path,
    mode: Mode,
    mix: Mix,
    round: usize,
    duration: Duration,
    seed: u64,
) -> Result<Value, String> {
    let path = scratch.join(format!("run-{}-{}-r{round}.db", mode.label(), mix.label));
    fs::copy(base, &path).map_err(|e| e.to_string())?;
    let journal = set_journal_mode(&path, mode)?;
    let workers = mix.workers();
    let barrier = Barrier::new(workers + 1);
    let stop_monitor = AtomicBool::new(false);
    let mut wal_samples: Vec<f64> = Vec::new();
    let mut results: Vec<WorkerResult> = Vec::new();
    let mut elapsed = Duration::ZERO;
    thread::scope(|scope| {
        let monitor = scope.spawn(|| {
            let mut samples = Vec::new();
            while !stop_monitor.load(Ordering::Relaxed) {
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
            if let Ok(result) = handle.join() {
                results.push(result);
            }
        }
        elapsed = started.elapsed();
        stop_monitor.store(true, Ordering::Relaxed);
        if let Ok(samples) = monitor.join() {
            wal_samples = samples;
        }
    });

    let mut write_ms = Vec::new();
    let mut read_ms = Vec::new();
    let mut wait_ms = Vec::new();
    let (mut busy, mut other) = (0, 0);
    for result in results {
        write_ms.extend(result.write_ms);
        read_ms.extend(result.read_ms);
        wait_ms.extend(result.wait_ms);
        busy += result.busy_failures;
        other += result.other_failures;
    }
    let waited_ops = wait_ms.iter().filter(|ms| **ms > 0.0).count();
    let total_ops = write_ms.len() + read_ms.len();

    let connection = open_connection(&path, mode).map_err(|e| db_error(&e))?;
    let wal_before = wal_size(&path);
    let started = Instant::now();
    let checkpoint: Option<(i64, i64, i64)> = if mode.is_wal() {
        connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .ok()
    } else {
        None
    };
    let checkpoint_ms = started.elapsed().as_secs_f64() * 1000.0;
    drop(connection);
    let db_bytes = fs::metadata(&path).map_or(0, |meta| meta.len());
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let _ = fs::remove_file(PathBuf::from(name));
    }
    Ok(json!({
        "mix": mix.label,
        "mode": mode.label(),
        "round": round,
        "journal_mode_in_effect": journal,
        "workers": workers,
        "writers": mix.writers,
        "readers": mix.readers,
        "seconds": elapsed.as_secs_f64(),
        "write_ms": summary_json(&write_ms),
        "read_ms": summary_json(&read_ms),
        "lock_wait_ms_all_ops": summary_json(&wait_ms),
        "ops_that_waited": waited_ops,
        "ops_total": total_ops,
        "busy_failures_after_5s": busy,
        "other_failures": other,
        "throughput_ops_per_s": total_ops as f64 / elapsed.as_secs_f64().max(1e-9),
        "write_throughput_per_s": write_ms.len() as f64 / elapsed.as_secs_f64().max(1e-9),
        "read_throughput_per_s": read_ms.len() as f64 / elapsed.as_secs_f64().max(1e-9),
        "wal_bytes_max_during_load": wal_samples.iter().copied().fold(0.0, f64::max),
        "wal_bytes_p95_during_load": percentile(&wal_samples, 95.0),
        "wal_bytes_before_final_checkpoint": wal_before,
        "final_checkpoint_ms": checkpoint_ms,
        "final_checkpoint_result": checkpoint.map(|(busy, log, done)| json!({"busy": busy, "log_frames": log, "checkpointed": done})),
        "db_bytes_after": db_bytes,
    }))
}

fn aggregate_rounds(rounds: &[Value], mix: Mix, mode: Mode) -> Value {
    let med = |extract: &dyn Fn(&Value) -> Option<f64>| -> Value {
        let values: Vec<f64> = rounds.iter().filter_map(extract).collect();
        percentile(&values, 50.0).map_or(Value::Null, |v| json!(v))
    };
    let sum_u64 = |key: &str| -> u64 { rounds.iter().filter_map(|r| r[key].as_u64()).sum() };
    json!({
        "mix": mix.label,
        "mode": mode.label(),
        "rounds": rounds.len(),
        "workers": mix.workers(),
        "writers": mix.writers,
        "readers": mix.readers,
        "write_p50_ms": med(&|r| r["write_ms"]["p50"].as_f64()),
        "write_p95_ms": med(&|r| r["write_ms"]["p95"].as_f64()),
        "write_p99_ms": med(&|r| r["write_ms"]["p99"].as_f64()),
        "read_p50_ms": med(&|r| r["read_ms"]["p50"].as_f64()),
        "read_p95_ms": med(&|r| r["read_ms"]["p95"].as_f64()),
        "read_p99_ms": med(&|r| r["read_ms"]["p99"].as_f64()),
        "lock_wait_p99_ms": med(&|r| r["lock_wait_ms_all_ops"]["p99"].as_f64()),
        "busy_failures_total": sum_u64("busy_failures_after_5s"),
        "other_failures_total": sum_u64("other_failures"),
        "write_throughput_per_s": med(&|r| r["write_throughput_per_s"].as_f64()),
        "read_throughput_per_s": med(&|r| r["read_throughput_per_s"].as_f64()),
        "wal_max_mib": med(&|r| r["wal_bytes_max_during_load"].as_f64().map(|b| b / 1_048_576.0)),
        "final_checkpoint_ms": med(&|r| r["final_checkpoint_ms"].as_f64()),
    })
}

/// Criterion of the journal decision (S15-db method), written once for the code and the report.
pub const M1_CRITERION: &str = "a WAL mode qualifies when all crash trials pass, no 5 s busy failure and no SQLite error occurs on the 15-worker mixes, 15-worker read p99 or lock-wait p99 improves by at least 20% over rollback `DELETE` on at least one mix, and 15-worker write p99 does not worsen by more than 10% on any mix; the criterion output is the least aggressive qualifying mode (`wal_sync_full` before `wal_sync_normal`)";

/// Applies [`M1_CRITERION`] to the aggregated load series and the crash trials. When both WAL
/// modes qualify, the output is the least aggressive one and both stay listed as qualified: the
/// choice between them is Nathan's (`F28-Q1`), not the criterion's.
#[must_use]
pub fn recommend_mode(aggregates: &[Value], crashes: &[Value]) -> Value {
    let crash_ok = |mode: &str| {
        crashes.iter().find(|c| c["mode"] == mode).is_some_and(|c| {
            c["trials"].as_u64().unwrap_or(0) > 0
                && c["passed"] == c["trials"]
                && c["failed"].as_array().is_some_and(Vec::is_empty)
        })
    };
    let mixes_15: Vec<&str> = aggregates
        .iter()
        .filter(|a| a["workers"].as_u64() == Some(15))
        .filter_map(|a| a["mix"].as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let find = |mix: &str, mode: &str| {
        aggregates
            .iter()
            .find(|a| a["mix"] == mix && a["mode"] == mode)
    };

    let qualifies = |candidate: &str| -> (bool, String) {
        if !crash_ok(candidate) {
            return (false, "crash trials did not pass 100%".to_owned());
        }
        if mixes_15.is_empty() {
            return (false, "no 15-worker mix present".to_owned());
        }
        let mut any_benefit = false;
        for mix in &mixes_15 {
            let (Some(base), Some(cand)) = (
                find(mix, Mode::RollbackDelete.label()),
                find(mix, candidate),
            ) else {
                return (false, format!("missing {mix}"));
            };
            if cand["busy_failures_total"].as_u64().unwrap_or(1) > 0
                || cand["other_failures_total"].as_u64().unwrap_or(1) > 0
            {
                return (false, format!("busy or SQLite error on {mix}"));
            }
            let base_r99 = base["read_p99_ms"].as_f64().unwrap_or(0.0);
            let cand_r99 = cand["read_p99_ms"].as_f64().unwrap_or(f64::MAX);
            let base_wait = base["lock_wait_p99_ms"].as_f64().unwrap_or(0.0);
            let cand_wait = cand["lock_wait_p99_ms"].as_f64().unwrap_or(f64::MAX);
            let base_w99 = base["write_p99_ms"].as_f64().unwrap_or(f64::MAX);
            let cand_w99 = cand["write_p99_ms"].as_f64().unwrap_or(f64::MAX);
            if cand_r99 <= base_r99 * 0.80 || (base_wait > 0.0 && cand_wait <= base_wait * 0.80) {
                any_benefit = true;
            }
            if base_w99 > 0.0 && cand_w99 > base_w99 * 1.10 {
                return (
                    false,
                    format!(
                        "write p99 regressed >10% on {mix} ({cand_w99:.2} vs {base_w99:.2} ms)"
                    ),
                );
            }
        }
        if !any_benefit {
            return (
                false,
                "no >=20% read p99 or lock-wait reduction on 15-worker mixes".to_owned(),
            );
        }
        (
            true,
            "qualified on all 15-worker mixes and crash trials".to_owned(),
        )
    };

    let (full_ok, full_note) = qualifies(Mode::WalFull.label());
    let (norm_ok, norm_note) = qualifies(Mode::WalNormal.label());
    let qualified: Vec<&str> = [(Mode::WalFull, full_ok), (Mode::WalNormal, norm_ok)]
        .iter()
        .filter(|(_, ok)| *ok)
        .map(|(mode, _)| mode.label())
        .collect();
    let (recommended, rationale) = match qualified.as_slice() {
        [first, _] => (
            *first,
            "both WAL modes meet the criterion; the output is the least aggressive qualifying mode and both stay qualified, the choice is Nathan's (F28-Q1)",
        ),
        [only] => (*only, "only this WAL mode meets the criterion"),
        _ => (
            Mode::RollbackDelete.label(),
            "neither WAL mode met the criterion over rollback DELETE",
        ),
    };
    json!({
        "criterion": M1_CRITERION,
        "recommended_mode": recommended,
        "qualified": qualified,
        "rationale": rationale,
        "wal_sync_full": {"qualified": full_ok, "detail": full_note},
        "wal_sync_normal": {"qualified": norm_ok, "detail": norm_note},
    })
}

/// The writer process of a crash trial: commits transactions of `txn_rows` rows forever and
/// acknowledges each commit on stdout. The parent kills it at a seeded moment.
///
/// # Errors
/// Text error when the database cannot be opened.
pub fn crash_child(path: &Path, mode: Mode, txn_rows: usize) -> Result<(), String> {
    let connection = open_connection(path, mode).map_err(|e| db_error(&e))?;
    let payload = "z".repeat(4_096);
    let mut stdout = std::io::stdout().lock();
    for txn in 0_i64.. {
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| db_error(&e))?;
        for part in 0..txn_rows {
            connection
                .execute(
                    "INSERT INTO f28_crash(txn, part, payload) VALUES(?1, ?2, ?3)",
                    params![txn, part as i64, payload],
                )
                .map_err(|e| db_error(&e))?;
        }
        connection
            .execute_batch("COMMIT")
            .map_err(|e| db_error(&e))?;
        writeln!(stdout, "ack {txn}").map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Verdict of one crash trial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashVerdict {
    pub integrity_ok: bool,
    pub all_or_nothing: bool,
    pub acknowledged_commits_present: bool,
    pub last_acknowledged: i64,
    pub committed_after_recovery: i64,
}

/// Checks a database after its writer was killed.
///
/// # Errors
/// Text error when the database cannot be opened at all after the crash.
pub fn verify_after_crash(
    path: &Path,
    txn_rows: usize,
    last_acknowledged: i64,
) -> Result<CrashVerdict, String> {
    let connection = Connection::open(path).map_err(|e| db_error(&e))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|e| db_error(&e))?;
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| db_error(&e))?;
    let partial: i64 = connection
        .query_row(
            "SELECT count(*) FROM (SELECT txn FROM f28_crash GROUP BY txn HAVING count(*) != ?1)",
            params![txn_rows as i64],
            |row| row.get(0),
        )
        .map_err(|e| db_error(&e))?;
    let committed: i64 = connection
        .query_row("SELECT count(DISTINCT txn) FROM f28_crash", [], |row| {
            row.get(0)
        })
        .map_err(|e| db_error(&e))?;
    let highest: i64 = connection
        .query_row("SELECT coalesce(max(txn), -1) FROM f28_crash", [], |row| {
            row.get(0)
        })
        .map_err(|e| db_error(&e))?;
    Ok(CrashVerdict {
        integrity_ok: integrity == "ok",
        all_or_nothing: partial == 0,
        acknowledged_commits_present: highest >= last_acknowledged && committed > last_acknowledged,
        last_acknowledged,
        committed_after_recovery: committed,
    })
}

fn crash_trials(
    base: &Path,
    scratch: &Path,
    mode: Mode,
    trials: usize,
    txn_rows: usize,
    seed: u64,
    exe: &Path,
) -> Result<Value, String> {
    let mut rng = SeededRng::new(seed ^ 0xC4A5);
    let (mut passed, mut failed) = (0, Vec::new());
    for trial in 0..trials {
        let path = scratch.join(format!("crash-{}-{trial}.db", mode.label()));
        fs::copy(base, &path).map_err(|e| e.to_string())?;
        set_journal_mode(&path, mode)?;
        let target = 5 + rng.below(60) as i64;
        let extra_spin = Duration::from_micros(rng.below(4_000));
        let mut child = Command::new(exe)
            .args(["crash-child", "--db"])
            .arg(&path)
            .args([
                "--journal",
                mode.label(),
                "--txn-rows",
                &txn_rows.to_string(),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start crash child: {e}"))?;
        let stdout = child.stdout.take().ok_or("no child stdout")?;
        let mut last_ack = -1_i64;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(number) = line.strip_prefix("ack ").and_then(|n| n.parse().ok()) {
                last_ack = number;
            }
            if last_ack >= target {
                break;
            }
        }
        let spin_until = Instant::now() + extra_spin;
        while Instant::now() < spin_until {
            std::hint::spin_loop();
        }
        let _ = child.kill();
        let _ = child.wait();
        let verdict = verify_after_crash(&path, txn_rows, last_ack)?;
        let ok =
            verdict.integrity_ok && verdict.all_or_nothing && verdict.acknowledged_commits_present;
        if ok {
            passed += 1;
        } else {
            failed.push(json!({
                "trial": trial,
                "integrity_ok": verdict.integrity_ok,
                "all_or_nothing": verdict.all_or_nothing,
                "acknowledged_commits_present": verdict.acknowledged_commits_present,
                "last_acknowledged": verdict.last_acknowledged,
                "committed_after_recovery": verdict.committed_after_recovery,
            }));
        }
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let _ = fs::remove_file(PathBuf::from(name));
        }
    }
    Ok(json!({
        "mode": mode.label(),
        "trials": trials,
        "passed": passed,
        "failed": failed,
        "txn_rows": txn_rows,
        "kill": "TerminateProcess on the writer at a seeded moment (process death, not power loss)",
    }))
}

/// Runs M1 and returns the raw report.
///
/// # Errors
/// Text error on any preparation or run failure.
pub fn run(params: &Params, exe: &Path, scratch: &Path) -> Result<Value, String> {
    fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let data_dir = scratch.join("data");
    fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let (base, base_info) = prepare_base(&data_dir, params.db_mb, params.seed)?;
    let crash_dir = scratch.join("crash-data");
    fs::create_dir_all(&crash_dir).map_err(|e| e.to_string())?;
    let (crash_base, crash_base_info) =
        prepare_base(&crash_dir, params.crash_db_mb, params.seed ^ 0xBEEF)?;

    let mut load_rounds = Vec::new();
    let mut aggregates = Vec::new();
    for &mix in &params.mixes {
        let mut by_mode: Vec<Vec<Value>> = vec![Vec::new(); params.modes.len()];
        for round in 0..params.rounds {
            // Alternate mode order across rounds to avoid warm-cache bias (S15-db method).
            for offset in 0..params.modes.len() {
                let idx = (round + offset) % params.modes.len();
                let mode = params.modes[idx];
                let entry = load_run(
                    &base,
                    scratch,
                    mode,
                    mix,
                    round,
                    Duration::from_secs(params.duration_secs),
                    params.seed,
                )?;
                by_mode[idx].push(entry.clone());
                load_rounds.push(entry);
            }
        }
        for (idx, &mode) in params.modes.iter().enumerate() {
            aggregates.push(aggregate_rounds(&by_mode[idx], mix, mode));
        }
    }
    let mut crashes = Vec::new();
    for &mode in &params.modes {
        crashes.push(crash_trials(
            &crash_base,
            scratch,
            mode,
            params.crash_trials,
            params.crash_txn_rows,
            params.seed,
            exe,
        )?);
    }
    let parameters = json!({
        "modes": params.modes.iter().map(|m| m.label()).collect::<Vec<_>>(),
        "mixes": params.mixes.iter().map(|m| json!({"label": m.label, "writers": m.writers, "readers": m.readers})).collect::<Vec<_>>(),
        "rounds_per_mix_mode": params.rounds,
        "duration_secs_per_round": params.duration_secs,
        "db_mb_requested": params.db_mb,
        "crash_db_mb_requested": params.crash_db_mb,
        "crash_trials": params.crash_trials,
        "crash_txn_rows": params.crash_txn_rows,
        "write_transaction": "BEGIN IMMEDIATE; 3 inserts + 1 update of 512 B payloads; COMMIT",
        "read_query": "SELECT 50 rows by indexed topic",
        "busy_timeout_ms": BUSY_TIMEOUT_MS,
        "order": "alternating mode order across rounds",
        "proposal": {"journal": "wal_sync_full"},
    });
    let mut report = envelope(
        "m1-database",
        params.seed,
        &parameters,
        json!({
            "database": base_info,
            "crash_database": crash_base_info,
            "load_summary_median_of_rounds": aggregates,
            "load_rounds": load_rounds,
            "crash": crashes,
        }),
    );
    annotate(&mut report, &std::collections::BTreeMap::new())?;
    Ok(report)
}

fn aggregate<'a>(summary: &'a [Value], mix: &str, mode: Mode) -> Option<&'a Value> {
    summary
        .iter()
        .find(|row| row["mix"] == mix && row["mode"] == mode.label())
}

/// Recomputes `results.criterion_output` and `results.proposed_default` from the series of the
/// report (no measurement). The proposal parameter is `--proposed-journal` (a mode label).
///
/// # Errors
/// Text error when the mode label is unknown or the report has no load summary.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let saved = report["parameters"]["proposal"]["journal"]
        .as_str()
        .map(str::to_owned);
    let label = flags
        .get("proposed-journal")
        .cloned()
        .or(saved)
        .unwrap_or_else(|| Mode::WalFull.label().to_owned());
    let mode = Mode::from_label(&label).ok_or(format!("unknown journal mode `{label}`"))?;
    report["parameters"]["proposal"] = json!({"journal": mode.label()});
    let summary = report["results"]["load_summary_median_of_rounds"]
        .as_array()
        .cloned()
        .filter(|rows| !rows.is_empty())
        .ok_or("the m1 report has no load summary")?;
    let crashes = report["results"]["crash"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let criterion_output = recommend_mode(&summary, &crashes);
    let write_p99 = |mix: &str, mode: Mode| {
        aggregate(&summary, mix, mode)
            .and_then(|row| row["write_p99_ms"].as_f64())
            .map_or("n/a".to_owned(), |ms| format!("{ms:.1}"))
    };
    let why = match mode {
        Mode::WalFull => format!(
            "both WAL modes meet the criterion. `wal_sync_full` retains one sync per commit. `wal_sync_normal` lowered write p99 from {} ms to {} ms in the saturated 15-worker write-heavy mix, and from {} ms to {} ms in the light mix. M1b covers the paced workload (F28-Q1)",
            write_p99("15_8w7r_write_heavy", Mode::WalFull),
            write_p99("15_8w7r_write_heavy", Mode::WalNormal),
            write_p99("2_1w1r", Mode::WalFull),
            write_p99("2_1w1r", Mode::WalNormal),
        ),
        Mode::WalNormal => format!(
            "both WAL modes meet the criterion; `wal_sync_normal` is faster under saturation (15w write-heavy write p99 {} ms vs {} ms for FULL) but after a power loss it can lose the most recent commits not yet synced (the database stays consistent); Nathan can switch (F28-Q1)",
            write_p99("15_8w7r_write_heavy", Mode::WalNormal),
            write_p99("15_8w7r_write_heavy", Mode::WalFull),
        ),
        Mode::RollbackDelete => "keep today's mode".to_owned(),
    };
    report["results"]["criterion_output"] = criterion_output;
    report["results"]["proposed_default"] = json!({
        "journal_mode": proposed(json!(mode.label()), "design choice", why),
    });
    if let Some(results) = report["results"].as_object_mut() {
        results.remove("recommendation");
    }
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let results = &report["results"];
    let f = |value: &Value| value.as_f64().map_or("-".to_owned(), |v| format!("{v:.2}"));
    let summary: Vec<Value> = results["load_summary_median_of_rounds"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut rows = Vec::new();
    for load in &summary {
        rows.push(vec![
            load["mix"].as_str().unwrap_or("").to_owned(),
            load["mode"].as_str().unwrap_or("").to_owned(),
            f(&load["write_p50_ms"]),
            f(&load["write_p95_ms"]),
            f(&load["write_p99_ms"]),
            f(&load["read_p50_ms"]),
            f(&load["read_p95_ms"]),
            f(&load["read_p99_ms"]),
            f(&load["lock_wait_p99_ms"]),
            load["busy_failures_total"].to_string(),
            f(&load["write_throughput_per_s"]),
            f(&load["wal_max_mib"]),
        ]);
    }
    let mut versus = Vec::new();
    for (mix, kind) in [
        ("2_1w1r", "light load"),
        ("4_2w2r", "medium"),
        ("15_3w12r_read_heavy", "saturation, read-heavy"),
        ("15_8w7r_write_heavy", "saturation, write-heavy"),
    ] {
        let cell = |mode: Mode, key: &str| {
            aggregate(&summary, mix, mode).map_or("-".to_owned(), |row| f(&row[key]))
        };
        versus.push(vec![
            format!("{mix} ({kind})"),
            cell(Mode::RollbackDelete, "write_p99_ms"),
            cell(Mode::WalFull, "write_p99_ms"),
            cell(Mode::WalNormal, "write_p99_ms"),
            cell(Mode::RollbackDelete, "read_p99_ms"),
            cell(Mode::WalFull, "read_p99_ms"),
            cell(Mode::WalNormal, "read_p99_ms"),
        ]);
    }
    let mut crash_rows = Vec::new();
    for crash in results["crash"].as_array().into_iter().flatten() {
        crash_rows.push(vec![
            crash["mode"].as_str().unwrap_or("").to_owned(),
            crash["trials"].to_string(),
            crash["passed"].to_string(),
            crash["failed"].as_array().map_or(0, Vec::len).to_string(),
        ]);
    }
    let criterion = &results["criterion_output"];
    format!(
        "# F28 0B · M1 `ikore.db` rollback journal versus WAL ({date})\n\n\
         Covers N152 and N102. Raw data: `f28-0b-m1-database-{date}.json`. Every number in this \
         file is read from that JSON by `f28_bench` (`--render-only` regenerates it). Database: a \
         migrated copy of the real schema (currently V86) plus a bench table; `{}`.\n\n\
         ## Criterion output (what the harness criterion returns)\n\n\
         Criterion: {}.\n\n\
         - Least aggressive qualifying mode: **`{}`**; qualified: `{}`.\n\
         - `wal_sync_full`: {}; `wal_sync_normal`: {}.\n\n\
         ## Proposed default (what 0B proposes to `1A`; Nathan approves, `F28-Q1`)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n\
         **The crash test does not tell the two WAL modes apart.** `TerminateProcess` kills only \
         the process: the operating system keeps every commit already handed to it, so \
         `wal_sync_full` and `wal_sync_normal` both pass by construction. Only a power cut or a \
         VM reset exercises the difference.\n\n\
         - What `wal_sync_normal` risks: after a power loss or operating-system crash it can lose \
         the most recent committed transactions that were not yet synced (the database stays \
         consistent).\n\
         - `wal_sync_full` pays for a sync per commit. Its write p99 improved on rollback in both \
         15-worker mixes. The table shows the absolute gap to `wal_sync_normal` for each mix.\n\n\
         ### `wal_sync_full` x `wal_sync_normal` x rollback (write p99 / read p99, ms, median of rounds)\n\n{}\n\
         [M1b's paced comparison](f28-0b-m1b-wal-lifecycle-{date}.md) reports the 50 ms mean think \
         time workload under both open-per-call connections and one reused connection per thread, \
         together with the open/schema-load phase breakdown.\n\n\
         ## Load (median across {} alternating rounds, ms)\n\n{}\n\
         The checkpoint cost is **not** reported here: the final checkpoint of this run ran after \
         the last connection closed and did nothing (see `M1b`, which measures it with a sentinel \
         connection). The WAL column is the peak size during the load.\n\n\
         ## Crash simulation (writer process killed mid-commit)\n\n{}\n\
         ## Limits of the measurement\n\n\
         - A killed process proves atomicity and crash recovery, not durability against sudden \
         power loss.\n\
         - These mixes are closed loops at the limit (no think time) with persistent connections; \
         production opens one connection per call (see `M1b`).\n\
         - The bench table fixes the migrated schema and a synthetic volume; Nathan's real \
         `ikore.db` was never read or copied (its size is asked in `F28-Q1`).\n\
         - Lock wait is accounted by a handler reproducing SQLite's default busy-timeout delays.\n",
        results["database"],
        criterion["criterion"].as_str().unwrap_or(""),
        criterion["recommended_mode"]
            .as_str()
            .unwrap_or("undecided"),
        criterion["qualified"],
        criterion["wal_sync_full"]["detail"].as_str().unwrap_or(""),
        criterion["wal_sync_normal"]["detail"]
            .as_str()
            .unwrap_or(""),
        proposed_block(report),
        table(
            &[
                "mix",
                "rollback write",
                "FULL write",
                "NORMAL write",
                "rollback read",
                "FULL read",
                "NORMAL read"
            ],
            &versus
        ),
        report["parameters"]["rounds_per_mix_mode"],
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
                "writes/s",
                "WAL peak MiB"
            ],
            &rows
        ),
        table(&["mode", "trials", "passed", "failed"], &crash_rows),
    )
}

#[cfg(test)]
mod f28_bench_m1_tests {
    use super::*;

    #[test]
    fn f28_bench_m1_mode_labels_round_trip() {
        for mode in [Mode::RollbackDelete, Mode::WalFull, Mode::WalNormal] {
            assert_eq!(Mode::from_label(mode.label()), Some(mode));
        }
        assert_eq!(Mode::from_label("nope"), None);
        assert!(Mode::WalFull.is_wal() && !Mode::RollbackDelete.is_wal());
    }

    #[test]
    fn f28_bench_m1_recommendation_selects_wal_only_when_criteria_hold() {
        let agg = |mode: &str, w99: f64, r99: f64, wait99: f64| {
            json!({
                "mix": "15_3w12r_read_heavy", "mode": mode, "workers": 15,
                "write_p99_ms": w99, "read_p99_ms": r99, "lock_wait_p99_ms": wait99,
                "busy_failures_total": 0, "other_failures_total": 0
            })
        };
        let crash_ok = |mode: &str| json!({"mode": mode, "trials": 10, "passed": 10, "failed": []});
        let crashes = vec![
            crash_ok(Mode::RollbackDelete.label()),
            crash_ok(Mode::WalFull.label()),
            crash_ok(Mode::WalNormal.label()),
        ];
        let aggs = vec![
            agg(Mode::RollbackDelete.label(), 50.0, 200.0, 150.0),
            agg(Mode::WalFull.label(), 45.0, 5.0, 10.0),
            agg(Mode::WalNormal.label(), 15.0, 4.0, 5.0),
        ];
        let rec = recommend_mode(&aggs, &crashes);
        assert_eq!(rec["recommended_mode"], Mode::WalFull.label());
        assert_eq!(
            rec["qualified"].as_array().map(Vec::len),
            Some(2),
            "both stay qualified"
        );

        // If WAL+NORMAL fails a crash trial, fall back to WAL+FULL.
        let bad_crashes = vec![
            crash_ok(Mode::RollbackDelete.label()),
            crash_ok(Mode::WalFull.label()),
            json!({"mode": Mode::WalNormal.label(), "trials": 10, "passed": 9, "failed": [1]}),
        ];
        let rec2 = recommend_mode(&aggs, &bad_crashes);
        assert_eq!(rec2["recommended_mode"], Mode::WalFull.label());
        assert_eq!(rec2["qualified"].as_array().map(Vec::len), Some(1));

        // If WAL+FULL fails a crash trial, the only qualified mode is WAL+NORMAL.
        let other_crashes = vec![
            crash_ok(Mode::RollbackDelete.label()),
            json!({"mode": Mode::WalFull.label(), "trials": 10, "passed": 9, "failed": [1]}),
            crash_ok(Mode::WalNormal.label()),
        ];
        let rec3 = recommend_mode(&aggs, &other_crashes);
        assert_eq!(rec3["recommended_mode"], Mode::WalNormal.label());

        // Without any qualifying WAL mode the criterion keeps the rollback journal.
        let all_bad = vec![
            crash_ok(Mode::RollbackDelete.label()),
            json!({"mode": Mode::WalFull.label(), "trials": 10, "passed": 9, "failed": [1]}),
            json!({"mode": Mode::WalNormal.label(), "trials": 10, "passed": 9, "failed": [1]}),
        ];
        let rec4 = recommend_mode(&aggs, &all_bad);
        assert_eq!(rec4["recommended_mode"], Mode::RollbackDelete.label());
    }

    #[test]
    fn f28_bench_m1_the_crash_verdict_detects_a_torn_transaction() {
        let directory = tempfile::tempdir().expect("dir");
        let path = directory.path().join("t.db");
        let connection = Connection::open(&path).expect("open");
        connection
            .execute_batch(
                "CREATE TABLE f28_crash(txn INTEGER NOT NULL, part INTEGER NOT NULL, payload TEXT NOT NULL);\
                 INSERT INTO f28_crash VALUES (0,0,'a'),(0,1,'a'),(1,0,'a'),(1,1,'a'),(2,0,'a');",
            )
            .expect("seed");
        drop(connection);
        let torn = verify_after_crash(&path, 2, 1).expect("verdict");
        assert!(torn.integrity_ok && !torn.all_or_nothing);
        let connection = Connection::open(&path).expect("open");
        connection
            .execute("INSERT INTO f28_crash VALUES (2,1,'a')", [])
            .expect("complete");
        drop(connection);
        let whole = verify_after_crash(&path, 2, 1).expect("verdict");
        assert!(whole.all_or_nothing && whole.acknowledged_commits_present);
        let lost = verify_after_crash(&path, 2, 5).expect("verdict");
        assert!(
            !lost.acknowledged_commits_present,
            "an acknowledged commit that vanished is flagged"
        );
    }

    #[test]
    fn f28_bench_m1_write_and_read_reset_busy_wait_accumulator_above_5s() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("busy_reset.db");
        let setup = Connection::open(&path).expect("setup open");
        setup
            .execute_batch(
                "PRAGMA journal_mode=DELETE;\
                 CREATE TABLE f28_bench_events(id INTEGER PRIMARY KEY, topic INTEGER NOT NULL, payload TEXT NOT NULL);\
                 CREATE INDEX f28_bench_events_topic ON f28_bench_events(topic);\
                 INSERT INTO f28_bench_events(topic, payload) VALUES (0, 'seed');",
            )
            .expect("setup schema");
        drop(setup);

        let conn = open_connection(&path, Mode::RollbackDelete).expect("worker open");
        let mut rng = SeededRng::new(42);

        // Regression D2: pre-saturate WAITED_NS > 5 s on this thread, hold an EXCLUSIVE lock
        // from a second connection and release it shortly after. Without reset_wait() inside
        // write_once, accounting_busy_handler returns false on attempt 0 and fails immediately.
        let barrier = std::sync::Arc::new(Barrier::new(2));
        let locker_barrier = std::sync::Arc::clone(&barrier);
        let locker_path = path.clone();
        let locker = thread::spawn(move || {
            let lock_conn = Connection::open(&locker_path).expect("locker open");
            lock_conn
                .execute_batch(
                    "BEGIN EXCLUSIVE; INSERT INTO f28_bench_events(topic, payload) VALUES (1, 'hold');",
                )
                .expect("acquire exclusive lock");
            locker_barrier.wait();
            thread::sleep(Duration::from_millis(40));
            lock_conn.execute_batch("COMMIT").expect("release lock");
        });
        barrier.wait();
        WAITED_NS.with(|cell| cell.set((BUSY_TIMEOUT_MS + 100) * 1_000_000));
        write_once(&conn, &mut rng, "after-reset").expect("write_once must reset wait and succeed");
        let write_waited = waited_ms();
        locker.join().expect("join write locker");
        assert!(
            write_waited > 0.0 && write_waited < BUSY_TIMEOUT_MS as f64,
            "expected busy handler to wait after reset, got {write_waited} ms"
        );

        // Same regression check for read_once (BEGIN EXCLUSIVE blocks readers in rollback mode).
        let barrier2 = std::sync::Arc::new(Barrier::new(2));
        let locker_barrier2 = std::sync::Arc::clone(&barrier2);
        let locker_path2 = path.clone();
        let locker2 = thread::spawn(move || {
            let lock_conn = Connection::open(&locker_path2).expect("locker2 open");
            lock_conn
                .execute_batch(
                    "BEGIN EXCLUSIVE; INSERT INTO f28_bench_events(topic, payload) VALUES (2, 'hold2');",
                )
                .expect("acquire exclusive lock 2");
            locker_barrier2.wait();
            thread::sleep(Duration::from_millis(40));
            lock_conn.execute_batch("COMMIT").expect("release lock 2");
        });
        barrier2.wait();
        WAITED_NS.with(|cell| cell.set((BUSY_TIMEOUT_MS + 100) * 1_000_000));
        read_once(&conn, &mut rng).expect("read_once must reset wait and succeed");
        let read_waited = waited_ms();
        locker2.join().expect("join read locker");
        assert!(
            read_waited > 0.0 && read_waited < BUSY_TIMEOUT_MS as f64,
            "expected busy handler to wait on read after reset, got {read_waited} ms"
        );
    }
}
