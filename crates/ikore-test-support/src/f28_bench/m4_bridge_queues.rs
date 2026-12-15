//! M4: queues of the `ikore-mcp` bridge with writes (N148; post-review correction C4).
//!
//! Two parts:
//! * **A, the real search listener.** `serve_connection` of the Sky host is driven through
//!   in-memory pipes by many connections with overlapping windows. Part A from the initial run
//!   can be reused unchanged (`--reuse-part-a <json>`).
//! * **B, a fair per-connection search + host-wide write queue model.**
//!   - Each client connection has its **own** per-connection in-flight counter (limit `4`,
//!     matching `default_listener_limits().max_in_flight_per_connection`) and maintains an
//!     overlapping call window (`client_window >= 4`, default `6`) so head-of-line blocking is
//!     possible.
//!   - **Both topologies (`separate_queues` and `shared_queue`) apply the exact same immediate
//!     refusal function ([`admit_search_immediate`]) to searches (`depth = 0`, like `sky_busy`).**
//!     The only difference is whether writes share that connection's 4-slot counter
//!     (`shared_queue`) or bypass it into the separate host-wide write queue (`separate_queues`).
//!   - Every cell runs `>= 3` rounds of `>= 5 s` (median across rounds) across three pacing
//!     profiles (`closed_loop_2ms`, `paced_50ms`, `paced_500ms`) and both `rollback_delete_sync_full`
//!     and `wal_sync_normal`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ikore_core::sky_host::listener::{
    SkyTransportHost, StepBinding, default_listener_limits, serve_connection,
};
use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, IpcListenerLimits, SkyCapability, SkyToolHost, StepRegistration,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::m1_database::{self, Mode};
use super::{
    SeededRng, envelope, flag_or, fmt_value, median, proposed, proposed_block, summary_json, table,
};

/// One pacing profile for Part B.
#[derive(Debug, Clone)]
pub struct PaceProfile {
    pub label: String,
    pub think_ms: f64,
    /// `(write_limit, write_depth)` pairs tested in `separate_queues`.
    pub separate_configs: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub struct Params {
    pub clients: Vec<usize>,
    pub windows: Vec<usize>,
    pub search_limits: Vec<usize>,
    pub per_conn_search_limit: usize,
    pub client_window: usize,
    pub paces: Vec<PaceProfile>,
    pub journal_modes: Vec<Mode>,
    pub rounds: usize,
    pub cell_secs: u64,
    pub timeout_ms: u64,
    pub write_share: f64,
    pub db_mb: u64,
    /// A write `(limit, depth)` qualifies when refusal rate <= this percent and failed == 0.
    pub max_refusal_pct: f64,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            clients: vec![4, 15, 30],
            windows: vec![1, 4, 8, 16],
            search_limits: vec![2, 4, 8],
            per_conn_search_limit: default_listener_limits().max_in_flight_per_connection,
            client_window: 6,
            paces: vec![
                PaceProfile {
                    label: "closed_loop_2ms".to_owned(),
                    think_ms: 2.0,
                    separate_configs: vec![(1, 0), (1, 4), (1, 16), (1, 64), (2, 16), (4, 0)],
                },
                PaceProfile {
                    label: "paced_50ms".to_owned(),
                    think_ms: 50.0,
                    separate_configs: vec![(1, 0), (1, 4), (1, 16), (1, 64)],
                },
                PaceProfile {
                    label: "paced_500ms".to_owned(),
                    think_ms: 500.0,
                    separate_configs: vec![(1, 0), (1, 4), (1, 16)],
                },
            ],
            journal_modes: vec![Mode::RollbackDelete, Mode::WalNormal],
            rounds: 3,
            cell_secs: 5,
            timeout_ms: default_listener_limits().queue_timeout_ms,
            write_share: 0.3,
            db_mb: 32,
            max_refusal_pct: 0.1,
            seed: 28_004,
        }
    }
}

// ---------------------------------------------------------------- part A (real listener)

fn sky_policy() -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "f28-bench".to_owned(),
        host_context_only: false,
        capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
        query_limit: u32::MAX / 2,
        proposal_limit: 1,
    }
}

fn sky_context(execution: &str) -> HostSearchContext {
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

#[derive(Default)]
struct ClientStats {
    latency_ms: Vec<f64>,
    busy: u64,
    other: u64,
}

async fn search_client(
    stream: tokio::io::DuplexStream,
    token: String,
    window: usize,
    duration: Duration,
) -> ClientStats {
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut lines = BufReader::new(read_half).lines();
    let mut stats = ClientStats::default();
    let mut sent: HashMap<u64, Instant> = HashMap::new();
    let mut next_id = 1_u64;
    let deadline = Instant::now() + duration;
    if write_half
        .write_all(format!("{token}\n").as_bytes())
        .await
        .is_err()
    {
        return stats;
    }
    let frame = |id: u64| {
        format!(
            "{}\n",
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "search", "arguments": {"queries": [{"type": "path", "path": "src"}]}}})
        )
    };
    for _ in 0..window {
        sent.insert(next_id, Instant::now());
        if write_half
            .write_all(frame(next_id).as_bytes())
            .await
            .is_err()
        {
            return stats;
        }
        next_id += 1;
    }
    while !sent.is_empty() {
        let line = match tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await {
            Ok(Ok(Some(line))) => line,
            _ => break,
        };
        let Some(id) = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|value| value["id"].as_u64())
        else {
            continue;
        };
        if let Some(started) = sent.remove(&id) {
            if line.contains("sky_busy") {
                stats.busy += 1;
            } else {
                stats.other += 1;
                stats
                    .latency_ms
                    .push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if Instant::now() < deadline {
            sent.insert(next_id, Instant::now());
            if write_half
                .write_all(frame(next_id).as_bytes())
                .await
                .is_err()
            {
                break;
            }
            next_id += 1;
        }
    }
    let _ = write_half.shutdown().await;
    stats
}

async fn search_cell(connections: usize, window: usize, limit: usize, secs: u64) -> Value {
    let host = SkyTransportHost::new(Arc::new(SkyToolHost::new()));
    let limits = IpcListenerLimits {
        max_in_flight_per_connection: limit,
        ..default_listener_limits()
    };
    let events = Arc::default();
    let mut tasks = Vec::new();
    for index in 0..connections {
        let execution = format!("exec-bench-{index}");
        let Ok(opened) = host.open_step(
            StepRegistration::own_project(
                ExecutionId(execution.clone()),
                "proj-bench",
                u32::MAX / 2,
                1,
            ),
            StepBinding {
                context: sky_context(&execution),
                policy: sky_policy(),
            },
        ) else {
            continue;
        };
        let (client, server) = tokio::io::duplex(1024 * 1024);
        tokio::spawn(serve_connection(
            server,
            Arc::clone(&host),
            limits.clone(),
            index as u64,
            Arc::clone(&events),
        ));
        tasks.push(tokio::spawn(search_client(
            client,
            opened.plaintext_token,
            window,
            Duration::from_secs(secs),
        )));
    }
    let mut latency = Vec::new();
    let (mut busy, mut other) = (0_u64, 0_u64);
    for task in tasks {
        if let Ok(stats) = task.await {
            latency.extend(stats.latency_ms);
            busy += stats.busy;
            other += stats.other;
        }
    }
    let attempts = busy + other;
    json!({
        "connections": connections,
        "window_per_connection": window,
        "max_in_flight_per_connection": limit,
        "calls": attempts,
        "calls_per_s": attempts as f64 / secs.max(1) as f64,
        "sky_busy": busy,
        "sky_busy_pct": if attempts == 0 { 0.0 } else { busy as f64 * 100.0 / attempts as f64 },
        "served_latency_ms": summary_json(&latency),
        "note": "the index is empty: this measures the bridge, the admission counter and the pipe, not search cost (see S15)",
    })
}

// ---------------------------------------------------------------- pure queue model (injected clock)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admitted {
    Yes,
    QueueFull,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueResult {
    AdmittedNow,
    Queued { ticket: u64, deadline: Duration },
    QueueFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStatus {
    Waiting,
    Admitted,
    TimedOut,
}

/// Pure FIFO bounded queue with timeout, driven by an injected monotonic timestamp (`Duration`).
/// Unit-tested directly without `thread::sleep`, and wrapped by [`Admission`] in benchmarks.
#[derive(Debug)]
pub struct QueueState {
    limit: usize,
    depth: usize,
    timeout: Duration,
    in_flight: usize,
    next_ticket: u64,
    waiters: VecDeque<(u64, Duration)>,
    granted: VecDeque<u64>,
}

impl QueueState {
    #[must_use]
    pub fn new(limit: usize, depth: usize, timeout: Duration) -> Self {
        Self {
            limit,
            depth,
            timeout,
            in_flight: 0,
            next_ticket: 1,
            waiters: VecDeque::new(),
            granted: VecDeque::new(),
        }
    }

    /// Drops waiters whose deadline has passed at `now` so they cannot occupy queue slots.
    pub fn expire(&mut self, now: Duration) {
        self.waiters.retain(|&(_, deadline)| now < deadline);
    }

    pub fn enqueue(&mut self, now: Duration) -> EnqueueResult {
        self.expire(now);
        if self.in_flight < self.limit && self.waiters.is_empty() {
            self.in_flight += 1;
            return EnqueueResult::AdmittedNow;
        }
        if self.waiters.len() >= self.depth {
            return EnqueueResult::QueueFull;
        }
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let deadline = now + self.timeout;
        self.waiters.push_back((ticket, deadline));
        EnqueueResult::Queued { ticket, deadline }
    }

    pub fn poll_waiter(&mut self, ticket: u64, now: Duration) -> WaitStatus {
        if let Some(pos) = self.granted.iter().position(|&id| id == ticket) {
            self.granted.remove(pos);
            return WaitStatus::Admitted;
        }
        if let Some(pos) = self.waiters.iter().position(|&(id, _)| id == ticket) {
            if now >= self.waiters[pos].1 {
                self.waiters.remove(pos);
                return WaitStatus::TimedOut;
            }
            return WaitStatus::Waiting;
        }
        WaitStatus::TimedOut
    }

    /// Releases one in-flight slot and promotes the oldest non-expired waiter in FIFO order.
    pub fn release(&mut self, now: Duration) -> Option<u64> {
        self.expire(now);
        if let Some((ticket, _)) = self.waiters.pop_front() {
            // Slot stays accounted in `in_flight` and transfers directly to `ticket`.
            self.granted.push_back(ticket);
            Some(ticket)
        } else {
            self.in_flight = self.in_flight.saturating_sub(1);
            None
        }
    }

    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    #[must_use]
    pub fn queued(&self) -> usize {
        self.waiters.len()
    }
}

/// Blocking wrapper around [`QueueState`] for the real-time benchmark.
pub struct Admission {
    origin: Instant,
    state: Mutex<QueueState>,
    wake: Condvar,
}

impl Admission {
    #[must_use]
    pub fn new(limit: usize, depth: usize, timeout: Duration) -> Self {
        Self {
            origin: Instant::now(),
            state: Mutex::new(QueueState::new(limit, depth, timeout)),
            wake: Condvar::new(),
        }
    }

    pub fn admit(&self) -> Admitted {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.origin.elapsed();
        let (ticket, deadline) = match state.enqueue(now) {
            EnqueueResult::AdmittedNow => return Admitted::Yes,
            EnqueueResult::QueueFull => return Admitted::QueueFull,
            EnqueueResult::Queued { ticket, deadline } => (ticket, deadline),
        };
        loop {
            let now = self.origin.elapsed();
            match state.poll_waiter(ticket, now) {
                WaitStatus::Admitted => return Admitted::Yes,
                WaitStatus::TimedOut => return Admitted::TimedOut,
                WaitStatus::Waiting => {
                    let wait = deadline.saturating_sub(now);
                    state = self
                        .wake
                        .wait_timeout(state, wait)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
    }

    pub fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.origin.elapsed();
        state.release(now);
        drop(state);
        self.wake.notify_all();
    }
}

// ---------------------------------------------------------------- fair per-connection admission

/// The SINGLE search admission function used by BOTH topologies (`separate_queues` and
/// `shared_queue`): immediate refusal (like `sky_busy`, zero wait queue) at `per_conn_limit`.
pub fn admit_search_immediate(counter: &Mutex<usize>, per_conn_limit: usize) -> Admitted {
    let mut count = counter.lock().unwrap_or_else(PoisonError::into_inner);
    if *count >= per_conn_limit {
        Admitted::QueueFull
    } else {
        *count += 1;
        Admitted::Yes
    }
}

pub fn release_conn_slot(counter: &Mutex<usize>) {
    let mut count = counter.lock().unwrap_or_else(PoisonError::into_inner);
    *count = count.saturating_sub(1);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopologyKind {
    Separate,
    Shared,
}

impl TopologyKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Separate => "separate_queues",
            Self::Shared => "shared_queue",
        }
    }
}

/// Per-connection admission state. Both topologies route searches through
/// [`admit_search_immediate`] with the exact same `per_conn_limit`.
pub struct ConnectionAdmission {
    kind: TopologyKind,
    per_conn_limit: usize,
    counter: Mutex<usize>,
}

impl ConnectionAdmission {
    #[must_use]
    pub fn new(kind: TopologyKind, per_conn_limit: usize) -> Self {
        Self {
            kind,
            per_conn_limit,
            counter: Mutex::new(0),
        }
    }

    /// Always delegates to [`admit_search_immediate`] regardless of topology.
    pub fn admit_search(&self) -> Admitted {
        admit_search_immediate(&self.counter, self.per_conn_limit)
    }

    pub fn release_search(&self) {
        release_conn_slot(&self.counter);
    }

    /// In `Separate`, writes have their own host-wide queue and do not occupy the connection's
    /// search counter. In `Shared`, writes share the connection's same `per_conn_limit` counter.
    pub fn admit_write_on_connection(&self) -> Admitted {
        match self.kind {
            TopologyKind::Separate => Admitted::Yes,
            TopologyKind::Shared => admit_search_immediate(&self.counter, self.per_conn_limit),
        }
    }

    pub fn release_write_on_connection(&self) {
        if self.kind == TopologyKind::Shared {
            release_conn_slot(&self.counter);
        }
    }
}

// ---------------------------------------------------------------- part B benchmark cells

#[derive(Debug, Clone)]
struct OpError {
    code: String,
    message: String,
}

fn sqlite_error_info(err: &rusqlite::Error) -> OpError {
    let code = match err {
        rusqlite::Error::SqliteFailure(ffi, _) => format!(
            "{:?} (code={}, ext={})",
            ffi.code,
            ffi.extended_code & 0xff,
            ffi.extended_code
        ),
        _ => "NonSqlite".to_owned(),
    };
    OpError {
        code,
        message: err.to_string(),
    }
}

struct ConnPool {
    pool: Mutex<Vec<Connection>>,
    wake: Condvar,
}

impl ConnPool {
    fn new(db: &Path, mode: Mode, size: usize) -> Result<Self, String> {
        let mut conns = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = m1_database::open_connection(db, mode).map_err(|e| e.to_string())?;
            if mode == Mode::WalFull {
                conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_size_limit=67108864; PRAGMA busy_timeout=5000;").map_err(|e|e.to_string())?;
                let actual:(String,i64)=conn.query_row("SELECT journal_mode,synchronous FROM pragma_journal_mode,pragma_synchronous",[],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|e|e.to_string())?;
                if actual != ("wal".into(), 2) {
                    return Err("Expected WAL and FULL on every M4 host connection".into());
                }
            }
            conns.push(conn);
        }
        Ok(Self {
            pool: Mutex::new(conns),
            wake: Condvar::new(),
        })
    }

    fn run_read(&self, rng: &mut SeededRng) -> Result<(), OpError> {
        let conn = self.take();
        let res = m1_database::read_once(&conn, rng).map_err(|e| sqlite_error_info(&e));
        self.put(conn);
        res
    }

    fn run_write(&self, rng: &mut SeededRng, payload: &str) -> Result<(), OpError> {
        let conn = self.take();
        let res = m1_database::write_once(&conn, rng, payload).map_err(|e| sqlite_error_info(&e));
        self.put(conn);
        res
    }

    fn take(&self) -> Connection {
        let mut guard = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(conn) = guard.pop() {
                return conn;
            }
            guard = self
                .wake
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn put(&self, conn: Connection) {
        let mut guard = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push(conn);
        drop(guard);
        self.wake.notify_one();
    }
}

#[derive(Default)]
struct FamilyStats {
    total_ms: Vec<f64>,
    wait_ms: Vec<f64>,
    queue_full: u64,
    timed_out: u64,
    failed: u64,
    error_codes: BTreeMap<String, u64>,
    error_messages: BTreeMap<String, u64>,
}

impl FamilyStats {
    fn record_failure(&mut self, err: OpError) {
        self.failed += 1;
        *self.error_codes.entry(err.code).or_insert(0) += 1;
        *self.error_messages.entry(err.message).or_insert(0) += 1;
    }

    fn json(&self) -> Value {
        let attempts = self.total_ms.len() as u64 + self.queue_full + self.timed_out + self.failed;
        json!({
            "attempts": attempts,
            "served": self.total_ms.len(),
            "refused_queue_full": self.queue_full,
            "refused_timeout": self.timed_out,
            "failed": self.failed,
            "error_codes": self.error_codes,
            "error_messages": self.error_messages,
            "refusal_pct": if attempts == 0 { 0.0 } else {
                (self.queue_full + self.timed_out) as f64 * 100.0 / attempts as f64
            },
            "total_ms": summary_json(&self.total_ms),
            "queue_wait_ms": summary_json(&self.wait_ms),
        })
    }

    fn merge(&mut self, other: Self) {
        self.total_ms.extend(other.total_ms);
        self.wait_ms.extend(other.wait_ms);
        self.queue_full += other.queue_full;
        self.timed_out += other.timed_out;
        self.failed += other.failed;
        for (k, v) in other.error_codes {
            *self.error_codes.entry(k).or_insert(0) += v;
        }
        for (k, v) in other.error_messages {
            *self.error_messages.entry(k).or_insert(0) += v;
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "cell takes full topology, pace and DB config"
)]
async fn queue_round(
    db: &Path,
    mode: Mode,
    pace: &PaceProfile,
    clients: usize,
    kind: TopologyKind,
    write_limit: usize,
    write_depth: usize,
    round: usize,
    params: &Params,
) -> Result<Value, String> {
    let read_pool = Arc::new(ConnPool::new(db, mode, (clients * 2).clamp(8, 32))?);
    let write_pool = Arc::new(ConnPool::new(db, mode, write_limit.max(1))?);
    let write_queue = Arc::new(Admission::new(
        write_limit,
        write_depth,
        Duration::from_millis(params.timeout_ms),
    ));
    let real = host_queue(mode, write_limit, write_depth, params.timeout_ms);
    let payload: Arc<str> = Arc::from("w".repeat(512));
    let deadline = Instant::now() + Duration::from_secs(params.cell_secs);
    let mut tasks = Vec::with_capacity(clients * params.client_window);
    for client_idx in 0..clients {
        let conn_adm = Arc::new(ConnectionAdmission::new(kind, params.per_conn_search_limit));
        for slot_idx in 0..params.client_window {
            let conn_adm = Arc::clone(&conn_adm);
            let read_pool = Arc::clone(&read_pool);
            let write_pool = Arc::clone(&write_pool);
            let write_queue = Arc::clone(&write_queue);
            let real = real.clone();
            let payload = Arc::clone(&payload);
            let seed = params
                .seed
                .wrapping_add(round as u64 * 1_000_003)
                .wrapping_add((client_idx * 31 + slot_idx) as u64 * 104_729);
            let think = pace.think_ms;
            let share = params.write_share;
            tasks.push(tokio::spawn(async move {
                let mut rng = SeededRng::new(seed);
                let (mut search, mut write) = (FamilyStats::default(), FamilyStats::default());
                while Instant::now() < deadline {
                    let sleep_s = (rng.exponential(think) / 1000.0).min(2.0);
                    tokio::time::sleep(Duration::from_secs_f64(sleep_s)).await;
                    if Instant::now() >= deadline {
                        break;
                    }
                    let is_write = rng.unit() < share;
                    let op_seed = rng.next_u64();
                    if !is_write {
                        let started = Instant::now();
                        match conn_adm.admit_search() {
                            Admitted::QueueFull => search.queue_full += 1,
                            Admitted::TimedOut => search.timed_out += 1,
                            Admitted::Yes => {
                                let rp = Arc::clone(&read_pool);
                                let outcome = tokio::task::spawn_blocking(move || {
                                    let mut r = SeededRng::new(op_seed);
                                    rp.run_read(&mut r)
                                })
                                .await;
                                conn_adm.release_search();
                                match outcome {
                                    Ok(Ok(())) => {
                                        search.wait_ms.push(0.0);
                                        search
                                            .total_ms
                                            .push(started.elapsed().as_secs_f64() * 1000.0);
                                    }
                                    Ok(Err(err)) => search.record_failure(err),
                                    Err(join_err) => search.record_failure(OpError {
                                        code: "JoinError".to_owned(),
                                        message: join_err.to_string(),
                                    }),
                                }
                            }
                        }
                    } else {
                        let started = Instant::now();
                        match conn_adm.admit_write_on_connection() {
                            Admitted::QueueFull => {
                                write.queue_full += 1;
                                continue;
                            }
                            Admitted::TimedOut => {
                                write.timed_out += 1;
                                continue;
                            }
                            Admitted::Yes => {}
                        }
                        let wq = Arc::clone(&write_queue);
                        let wp = Arc::clone(&write_pool);
                        let pay = Arc::clone(&payload);
                        let permit = if let Some(queue) = &real {
                            match queue.enter().await {
                                Ok(permit) => Some(permit),
                                Err(refusal) => {
                                    conn_adm.release_write_on_connection();
                                    match refusal {
                                        ikore_core::toolbox::queues::Busy::Full => {
                                            write.queue_full += 1
                                        }
                                        ikore_core::toolbox::queues::Busy::Timeout => {
                                            write.timed_out += 1
                                        }
                                    }
                                    continue;
                                }
                            }
                        } else {
                            None
                        };
                        let outcome = tokio::task::spawn_blocking(move || {
                            let adm = if permit.is_some() {
                                Admitted::Yes
                            } else {
                                wq.admit()
                            };
                            if adm != Admitted::Yes {
                                return (adm, 0.0, Ok(()));
                            }
                            let waited = started.elapsed().as_secs_f64() * 1000.0;
                            let mut r = SeededRng::new(op_seed);
                            let res = wp.run_write(&mut r, &pay);
                            if permit.is_none() {
                                wq.release();
                            }
                            drop(permit);
                            (Admitted::Yes, waited, res)
                        })
                        .await;
                        conn_adm.release_write_on_connection();
                        match outcome {
                            Ok((Admitted::QueueFull, _, _)) => write.queue_full += 1,
                            Ok((Admitted::TimedOut, _, _)) => write.timed_out += 1,
                            Ok((Admitted::Yes, waited, Ok(()))) => {
                                write.wait_ms.push(waited);
                                write
                                    .total_ms
                                    .push(started.elapsed().as_secs_f64() * 1000.0);
                            }
                            Ok((Admitted::Yes, _, Err(err))) => write.record_failure(err),
                            Err(join_err) => write.record_failure(OpError {
                                code: "JoinError".to_owned(),
                                message: join_err.to_string(),
                            }),
                        }
                    }
                }
                (search, write)
            }));
        }
    }
    let (mut search, mut write) = (FamilyStats::default(), FamilyStats::default());
    for task in tasks {
        if let Ok((s, w)) = task.await {
            search.merge(s);
            write.merge(w);
        }
    }
    Ok(json!({
        "journal_mode": mode.label(),
        "pace": pace.label,
        "think_ms_mean": pace.think_ms,
        "clients": clients,
        "client_window": params.client_window,
        "per_conn_search_limit": params.per_conn_search_limit,
        "topology": kind.as_str(),
        "write_limit": write_limit,
        "write_depth": write_depth,
        "round": round,
        "search": search.json(),
        "write": write.json(),
    }))
}

fn merge_counts(rounds: &[Value], fam: &str, field: &str) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for round in rounds {
        if let Some(map) = round[fam][field].as_object() {
            for (k, v) in map {
                *out.entry(k.clone()).or_insert(0) += v.as_u64().unwrap_or(0);
            }
        }
    }
    out
}

/// True when a Part B cell recorded any SQLite or worker failure (search or write).
/// Invalid cells are excluded from criterion selection, `proposed_default`, and
/// `fair_separate_vs_shared`.
#[must_use]
pub fn cell_is_invalid(cell: &Value) -> bool {
    cell["invalid"].as_bool().unwrap_or(false)
        || cell["search"]["failed_total"].as_u64().unwrap_or(0) > 0
        || cell["write"]["failed_total"].as_u64().unwrap_or(0) > 0
}

fn aggregate_cell(rounds: &[Value]) -> Value {
    let first = &rounds[0];
    let med = |extract: &dyn Fn(&Value) -> Option<f64>| -> Value {
        let vals: Vec<f64> = rounds.iter().filter_map(extract).collect();
        median(&vals).map_or(Value::Null, |v| json!(v))
    };
    let sum_u64 =
        |fam: &str, key: &str| -> u64 { rounds.iter().filter_map(|r| r[fam][key].as_u64()).sum() };
    let search_failed = sum_u64("search", "failed");
    let write_failed = sum_u64("write", "failed");
    let invalid = search_failed > 0 || write_failed > 0;
    json!({
        "journal_mode": first["journal_mode"],
        "pace": first["pace"],
        "think_ms_mean": first["think_ms_mean"],
        "clients": first["clients"],
        "client_window": first["client_window"],
        "per_conn_search_limit": first["per_conn_search_limit"],
        "topology": first["topology"],
        "write_limit": first["write_limit"],
        "write_depth": first["write_depth"],
        "rounds": rounds.len(),
        "invalid": invalid,
        "search": {
            "refusal_pct": med(&|r| r["search"]["refusal_pct"].as_f64()),
            "p50_ms": med(&|r| r["search"]["total_ms"]["p50"].as_f64()),
            "p95_ms": med(&|r| r["search"]["total_ms"]["p95"].as_f64()),
            "p99_ms": med(&|r| r["search"]["total_ms"]["p99"].as_f64()),
            "failed_total": search_failed,
            "error_codes": merge_counts(rounds, "search", "error_codes"),
            "error_messages": merge_counts(rounds, "search", "error_messages"),
        },
        "write": {
            "refusal_pct": med(&|r| r["write"]["refusal_pct"].as_f64()),
            "p50_ms": med(&|r| r["write"]["total_ms"]["p50"].as_f64()),
            "p95_ms": med(&|r| r["write"]["total_ms"]["p95"].as_f64()),
            "p99_ms": med(&|r| r["write"]["total_ms"]["p99"].as_f64()),
            "wait_p99_ms": med(&|r| r["write"]["queue_wait_ms"]["p99"].as_f64()),
            "failed_total": write_failed,
            "error_codes": merge_counts(rounds, "write", "error_codes"),
            "error_messages": merge_counts(rounds, "write", "error_messages"),
        },
    })
}

/// Smallest `(limit, depth)` in `separate_queues` whose median write refusal rate for
/// `(journal_mode, pace, clients)` is `<= max_refusal_pct` with 0 SQLite errors (valid cell),
/// ordered by total capacity (`limit + depth`) and then smaller `limit`.
#[must_use]
pub fn recommend_write_queue(
    cells: &[Value],
    journal_mode: &str,
    pace: &str,
    clients: u64,
    max_refusal_pct: f64,
) -> Option<(u64, u64)> {
    cells
        .iter()
        .filter(|cell| {
            !cell_is_invalid(cell)
                && cell["journal_mode"] == journal_mode
                && cell["pace"] == pace
                && cell["topology"] == "separate_queues"
                && cell["clients"] == clients
                && cell["write"]["refusal_pct"].as_f64().unwrap_or(100.0) <= max_refusal_pct
        })
        .filter_map(|cell| Some((cell["write_limit"].as_u64()?, cell["write_depth"].as_u64()?)))
        .min_by_key(|(limit, depth)| (limit + depth, *limit))
}

/// Runs M4 (reusing Part A if `reuse_part_a` is given) and returns the annotated raw report.
///
/// # Errors
/// Text error on any setup or run failure.
pub fn run(
    params: &Params,
    scratch: &Path,
    reuse_part_a: Option<Vec<Value>>,
) -> Result<Value, String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let part_a = if let Some(existing) = reuse_part_a {
        existing
    } else {
        let mut cells = Vec::new();
        for &connections in &params.clients {
            for &limit in &params.search_limits {
                for &window in &params.windows {
                    cells.push(runtime.block_on(search_cell(
                        connections,
                        window,
                        limit,
                        params.cell_secs.min(2),
                    )));
                }
            }
        }
        cells
    };

    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let data_dir = scratch.join("data");
    std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let (base_db, base_info) = m1_database::prepare_base(&data_dir, params.db_mb, params.seed)?;

    let mut part_b_rounds = Vec::new();
    let mut part_b_summary = Vec::new();
    for &mode in &params.journal_modes {
        let mode_db = scratch.join(format!("m4-{}.db", mode.label()));
        let _ = std::fs::remove_file(&mode_db);
        std::fs::copy(&base_db, &mode_db).map_err(|e| e.to_string())?;
        m1_database::set_journal_mode(&mode_db, mode)?;
        for pace in &params.paces {
            for &clients in &params.clients {
                // Separate queue configs
                for &(wl, wd) in &pace.separate_configs {
                    let mut rounds = Vec::with_capacity(params.rounds);
                    for round in 0..params.rounds {
                        let r = runtime.block_on(queue_round(
                            &mode_db,
                            mode,
                            pace,
                            clients,
                            TopologyKind::Separate,
                            wl,
                            wd,
                            round,
                            params,
                        ))?;
                        part_b_rounds.push(r.clone());
                        rounds.push(r);
                    }
                    part_b_summary.push(aggregate_cell(&rounds));
                }
                // Fair shared comparison: exact same search policy (immediate refusal at 4 per
                // connection) and matching write queue depth (16 up to 15 clients, 64 at 30 when
                // available).
                let shared_depth =
                    if clients >= 30 && pace.separate_configs.iter().any(|&(_, d)| d == 64) {
                        64
                    } else {
                        pace.separate_configs
                            .iter()
                            .map(|&(_, d)| d)
                            .find(|&d| d == 16)
                            .unwrap_or_else(|| {
                                pace.separate_configs
                                    .iter()
                                    .map(|&(_, d)| d)
                                    .max()
                                    .unwrap_or(4)
                            })
                    };
                let mut rounds = Vec::with_capacity(params.rounds);
                for round in 0..params.rounds {
                    let r = runtime.block_on(queue_round(
                        &mode_db,
                        mode,
                        pace,
                        clients,
                        TopologyKind::Shared,
                        1,
                        shared_depth,
                        round,
                        params,
                    ))?;
                    part_b_rounds.push(r.clone());
                    rounds.push(r);
                }
                part_b_summary.push(aggregate_cell(&rounds));
            }
        }
    }
    drop(runtime);

    let parameters = json!({
        "clients": params.clients,
        "windows": params.windows,
        "search_limits": params.search_limits,
        "per_conn_search_limit": params.per_conn_search_limit,
        "client_window": params.client_window,
        "paces": params.paces.iter().map(|p| json!({"label": p.label, "think_ms": p.think_ms, "separate_configs": p.separate_configs})).collect::<Vec<_>>(),
        "journal_modes": params.journal_modes.iter().map(|m| m.label()).collect::<Vec<_>>(),
        "rounds_per_cell": params.rounds,
        "cell_secs": params.cell_secs,
        "queue_timeout_ms": params.timeout_ms,
        "write_share": params.write_share,
        "max_refusal_pct_criterion": params.max_refusal_pct,
        "search_proxy_in_part_b": "indexed SELECT of 50 rows; real search cost is the S15 series",
        "production_open_journal_mode": base_info["production_open_journal_mode"],
        "proposal": {"queue_timeout_ms": params.timeout_ms},
    });
    let mut report = envelope(
        "m4-bridge-queues",
        params.seed,
        &parameters,
        json!({
            "search_real_listener": part_a,
            "family_queue_summary_median_of_rounds": part_b_summary,
            "family_queue_rounds": part_b_rounds,
            "listener_finding": "serve_connection refuses immediately with sky_busy when the per-connection family counter is full; queue_timeout_ms exists in IpcListenerLimits (2000 ms) but listener.rs does not read it",
        }),
    );
    if params.journal_modes == [Mode::WalFull] {
        report["measurement"] = json!("m4-host");
        report["parameters"]["queue"] = json!("ikore_core::toolbox::queues::Queue");
        report["results"]["listener_finding"] = json!(
            "Part B only. Live host admission, pooled WAL FULL connections and an indexed SELECT as the search proxy."
        );
        let mut criterion = Vec::new();
        for p in &params.paces {
            for &n in &params.clients {
                criterion.push(json!({"pace":p.label,"clients":n,"minimum":recommend_write_queue(&part_b_summary,Mode::WalFull.label(),&p.label,n as u64,params.max_refusal_pct)}));
            }
        }
        report["results"]["criterion_output"] = json!(criterion);
    } else {
        annotate(&mut report, &std::collections::BTreeMap::new())?;
    }
    Ok(report)
}

/// Recomputes `results.criterion_output` and `results.proposed_default` from the JSON series.
///
/// # Errors
/// Text error when the report lacks Part B summary rows.
pub fn annotate(
    report: &mut Value,
    flags: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let cells = report["results"]["family_queue_summary_median_of_rounds"]
        .as_array()
        .cloned()
        .filter(|rows| !rows.is_empty())
        .ok_or("m4 report has no family_queue_summary_median_of_rounds")?;
    let max_ref = report["parameters"]["max_refusal_pct_criterion"]
        .as_f64()
        .unwrap_or(0.1);
    let journals: Vec<String> = report["parameters"]["journal_modes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let paces: Vec<String> = report["parameters"]["paces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["label"].as_str().map(str::to_owned))
        .collect();
    let clients: Vec<u64> = report["parameters"]["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();

    // Validity audit: any cell with search or write failures is invalid and excluded from
    // criterion recommendations, proposed defaults, and fair separate-vs-shared comparisons.
    let total_cells = cells.len();
    let mut invalid_cells = 0_usize;
    let mut all_error_codes: BTreeMap<String, u64> = BTreeMap::new();
    let mut all_error_messages: BTreeMap<String, u64> = BTreeMap::new();
    for cell in &cells {
        if cell_is_invalid(cell) {
            invalid_cells += 1;
            for fam in ["search", "write"] {
                if let Some(map) = cell[fam]["error_codes"].as_object() {
                    for (k, v) in map {
                        *all_error_codes.entry(k.clone()).or_insert(0) += v.as_u64().unwrap_or(0);
                    }
                }
                if let Some(map) = cell[fam]["error_messages"].as_object() {
                    for (k, v) in map {
                        *all_error_messages.entry(k.clone()).or_insert(0) +=
                            v.as_u64().unwrap_or(0);
                    }
                }
            }
        }
    }
    let valid_cells = total_cells - invalid_cells;

    let mut rec_matrix = serde_json::Map::new();
    for j in &journals {
        let mut by_pace = serde_json::Map::new();
        for p in &paces {
            let mut by_clients = serde_json::Map::new();
            for &c in &clients {
                by_clients.insert(
                    c.to_string(),
                    json!(recommend_write_queue(&cells, j, p, c, max_ref)),
                );
            }
            by_pace.insert(p.clone(), Value::Object(by_clients));
        }
        rec_matrix.insert(j.clone(), Value::Object(by_pace));
    }

    let wal_mode = Mode::WalNormal.label();
    let wal_qualifying_limits: BTreeSet<u64> = cells
        .iter()
        .filter(|cell| {
            !cell_is_invalid(cell)
                && cell["journal_mode"] == wal_mode
                && cell["topology"] == "separate_queues"
                && cell["write"]["refusal_pct"].as_f64().unwrap_or(100.0) <= max_ref
        })
        .filter_map(|cell| cell["write_limit"].as_u64())
        .collect();

    let wal_pair = |pace: &str, c: u64| recommend_write_queue(&cells, wal_mode, pace, c, max_ref);
    let wal_15_500 = wal_pair("paced_500ms", 15);
    let wal_15_50 = wal_pair("paced_50ms", 15);
    let wal_15_2 = wal_pair("closed_loop_2ms", 15);
    let wal_30_500 = wal_pair("paced_500ms", 30);
    let wal_30_50 = wal_pair("paced_50ms", 30);
    let wal_30_2 = wal_pair("closed_loop_2ms", 30);
    let wal_4_2 = wal_pair("closed_loop_2ms", 4);

    // Derive defaults directly from valid WAL criterion outputs unless explicitly overridden.
    let derived_in_flight = wal_15_50
        .or(wal_15_500)
        .or(wal_30_50)
        .or(wal_30_500)
        .or(wal_4_2)
        .map_or(1, |(l, _)| l);
    let derived_depth_15 = wal_15_50.or(wal_15_500).or(wal_15_2).map_or(16, |(_, d)| d);
    // Keep depth monotonic with client count (30 CLIs must never be smaller than 15 CLIs).
    let derived_depth_30 = wal_30_50
        .or(wal_30_500)
        .or(wal_30_2)
        .map_or(64, |(_, d)| d)
        .max(derived_depth_15);

    let saved = report["parameters"]["proposal"].clone();
    let in_flight: u64 = flag_or(
        flags,
        "write-in-flight",
        saved["write_in_flight"]
            .as_u64()
            .unwrap_or(derived_in_flight),
    );
    let depth_15: u64 = flag_or(
        flags,
        "write-depth-15",
        saved["write_depth_15"].as_u64().unwrap_or(derived_depth_15),
    );
    let depth_30: u64 = flag_or(
        flags,
        "write-depth-30",
        saved["write_depth_30"].as_u64().unwrap_or(derived_depth_30),
    );
    let timeout_ms: u64 = flag_or(
        flags,
        "queue-timeout-ms",
        saved["queue_timeout_ms"]
            .as_u64()
            .unwrap_or_else(|| default_listener_limits().queue_timeout_ms),
    );
    report["parameters"]["proposal"] = json!({
        "write_in_flight": in_flight,
        "write_depth_15": depth_15,
        "write_depth_30": depth_30,
        "queue_timeout_ms": timeout_ms,
    });

    // Measure max observed write queue wait p99 across all valid qualifying cells.
    let max_qualifying_wait_ms = cells
        .iter()
        .filter(|cell| {
            !cell_is_invalid(cell)
                && cell["topology"] == "separate_queues"
                && cell["write"]["refusal_pct"].as_f64().unwrap_or(100.0) <= max_ref
        })
        .filter_map(|cell| cell["write"]["wait_p99_ms"].as_f64())
        .fold(0.0_f64, f64::max);
    let max_wal_wait_ms = cells
        .iter()
        .filter(|cell| {
            !cell_is_invalid(cell)
                && cell["journal_mode"] == wal_mode
                && cell["topology"] == "separate_queues"
                && cell["write"]["refusal_pct"].as_f64().unwrap_or(100.0) <= max_ref
        })
        .filter_map(|cell| cell["write"]["wait_p99_ms"].as_f64())
        .fold(0.0_f64, f64::max);

    let wal_rec = |pace: &str, c: u64| {
        fmt_value(
            &rec_matrix
                .get(wal_mode)
                .map_or(Value::Null, |j| j[pace][c.to_string()].clone()),
        )
    };

    // Fair separate vs. shared comparison rows (valid pairs only).
    let mut comparisons = Vec::new();
    let mut excluded_invalid_pairs = 0_usize;
    for shared in cells.iter().filter(|c| c["topology"] == "shared_queue") {
        if let Some(sep) = cells.iter().find(|c| {
            c["topology"] == "separate_queues"
                && c["journal_mode"] == shared["journal_mode"]
                && c["pace"] == shared["pace"]
                && c["clients"] == shared["clients"]
                && c["write_limit"] == shared["write_limit"]
                && c["write_depth"] == shared["write_depth"]
        }) {
            if cell_is_invalid(sep) || cell_is_invalid(shared) {
                excluded_invalid_pairs += 1;
                continue;
            }
            comparisons.push(json!({
                "journal_mode": shared["journal_mode"],
                "pace": shared["pace"],
                "clients": shared["clients"],
                "write_limit": shared["write_limit"],
                "write_depth": shared["write_depth"],
                "separate_search_p99_ms": sep["search"]["p99_ms"],
                "shared_search_p99_ms": shared["search"]["p99_ms"],
                "separate_search_refusal_pct": sep["search"]["refusal_pct"],
                "shared_search_refusal_pct": shared["search"]["refusal_pct"],
                "separate_search_failed": sep["search"]["failed_total"],
                "shared_search_failed": shared["search"]["failed_total"],
                "separate_write_p99_ms": sep["write"]["p99_ms"],
                "shared_write_p99_ms": shared["write"]["p99_ms"],
                "separate_write_refusal_pct": sep["write"]["refusal_pct"],
                "shared_write_refusal_pct": shared["write"]["refusal_pct"],
                "separate_write_failed": sep["write"]["failed_total"],
                "shared_write_failed": shared["write"]["failed_total"],
            }));
        }
    }

    let qualifying_limits_vec: Vec<u64> = wal_qualifying_limits.iter().copied().collect();
    let in_flight_why = if qualifying_limits_vec.is_empty() {
        "SQLite allows only one writer at a time; no valid WAL cell qualified under the refusal criterion, so `1` is a fallback design choice".to_owned()
    } else if qualifying_limits_vec.as_slice() == [in_flight] {
        format!(
            "SQLite allows only one writer at a time; across all valid WAL cells ({valid_cells}/{total_cells} total cells valid), every qualifying `separate_queues` cell used `write_limit = {in_flight}`"
        )
    } else {
        format!(
            "SQLite allows only one writer at a time; across valid WAL cells, `write_limit` values {qualifying_limits_vec:?} qualified (4-client `closed_loop_2ms` criterion = {}), so serializing at `{in_flight}` in the bridge instead of SQLite's busy handler is a project design choice",
            wal_rec("closed_loop_2ms", 4)
        )
    };

    let depth_15_label = if wal_15_50.is_some_and(|(_, d)| d == depth_15)
        || (wal_15_50.is_none() && wal_15_500.is_some_and(|(_, d)| d == depth_15))
    {
        "criterion"
    } else {
        "design choice"
    };
    let depth_30_label = if wal_30_50.is_some_and(|(_, d)| d == depth_30)
        || (wal_30_50.is_none() && wal_30_500.is_some_and(|(_, d)| d == depth_30))
    {
        "criterion"
    } else {
        "design choice"
    };
    let wal_30_50_ref_at_64 = cells
        .iter()
        .find(|c| {
            !cell_is_invalid(c)
                && c["journal_mode"] == wal_mode
                && c["pace"] == "paced_50ms"
                && c["clients"] == 30
                && c["topology"] == "separate_queues"
                && c["write_limit"] == 1
                && c["write_depth"] == 64
        })
        .and_then(|c| c["write"]["refusal_pct"].as_f64());
    let depth_30_extra = wal_30_50_ref_at_64.map_or(String::new(), |ref_pct| {
        format!(
            "; monotonic with 15-CLI depth ({depth_15}) and brings `paced_50ms` 30-CLI write refusal to {ref_pct:.2}% at 1/64"
        )
    });

    let criterion_output = json!({
        "criterion": format!("smallest (write_limit, write_depth) in separate_queues with median write refusal <= {max_ref}% and 0 SQLite errors (valid cell), ordered by (limit + depth, limit), per (journal_mode, pace, clients)"),
        "total_cells": total_cells,
        "valid_cells": valid_cells,
        "invalid_cells": invalid_cells,
        "excluded_invalid_comparison_pairs": excluded_invalid_pairs,
        "sqlite_error_codes": all_error_codes,
        "sqlite_error_messages": all_error_messages,
        "qualifying_wal_write_limits": qualifying_limits_vec,
        "recommended_by_journal_pace_clients": Value::Object(rec_matrix.clone()),
        "max_qualifying_write_wait_p99_ms": max_qualifying_wait_ms,
        "max_qualifying_wal_write_wait_p99_ms": max_wal_wait_ms,
        "fair_separate_vs_shared": comparisons,
    });

    let proposed_default = json!({
        "search_max_in_flight_per_connection": proposed(
            json!(default_listener_limits().max_in_flight_per_connection),
            "design choice",
            "keeps today's Sky per-connection search limit and immediate `sky_busy` refusal intact in its own family per N148",
        ),
        "write_max_in_flight_host_wide": proposed(
            json!(in_flight),
            "design choice",
            in_flight_why,
        ),
        "write_queue_depth_up_to_15_clis": proposed(
            json!(depth_15),
            depth_15_label,
            format!(
                "from valid WAL cells (`{valid_cells}/{total_cells}` total valid): criterion returns {} at `paced_500ms`, {} at `paced_50ms`, and {} at `closed_loop_2ms` (6 overlapping calls/CLI)",
                wal_rec("paced_500ms", 15),
                wal_rec("paced_50ms", 15),
                wal_rec("closed_loop_2ms", 15),
            ),
        ),
        "write_queue_depth_up_to_30_clis": proposed(
            json!(depth_30),
            depth_30_label,
            format!(
                "from valid WAL cells (`{valid_cells}/{total_cells}` total valid): criterion returns {} at `paced_500ms`, {} at `paced_50ms`, and {} at `closed_loop_2ms` (6 overlapping calls/CLI){depth_30_extra}",
                wal_rec("paced_500ms", 30),
                wal_rec("paced_50ms", 30),
                wal_rec("closed_loop_2ms", 30),
            ),
        ),
        "write_queue_timeout_ms": proposed(
            json!(timeout_ms),
            "design choice",
            format!(
                "keeps the existing unused `IpcListenerLimits::queue_timeout_ms` value ({} ms); measured max write wait p99 across valid qualifying WAL cells is {max_wal_wait_ms:.1} ms (overall valid qualifying: {max_qualifying_wait_ms:.1} ms)",
                default_listener_limits().queue_timeout_ms
            ),
        ),
    });

    report["results"]["criterion_output"] = criterion_output;
    report["results"]["proposed_default"] = proposed_default;
    Ok(())
}

/// Markdown summary of a report; every number comes from the JSON.
#[must_use]
pub fn markdown(report: &Value, date: &str) -> String {
    let f = |v: &Value| v.as_f64().map_or("-".to_owned(), |n| format!("{n:.2}"));
    let results = &report["results"];
    let mut a_rows = Vec::new();
    for cell in results["search_real_listener"]
        .as_array()
        .into_iter()
        .flatten()
    {
        a_rows.push(vec![
            cell["connections"].to_string(),
            cell["max_in_flight_per_connection"].to_string(),
            cell["window_per_connection"].to_string(),
            f(&cell["calls_per_s"]),
            f(&cell["sky_busy_pct"]),
            f(&cell["served_latency_ms"]["p50"]),
            f(&cell["served_latency_ms"]["p99"]),
        ]);
    }
    let mut cmp_rows = Vec::new();
    for row in results["criterion_output"]["fair_separate_vs_shared"]
        .as_array()
        .into_iter()
        .flatten()
    {
        cmp_rows.push(vec![
            row["journal_mode"].as_str().unwrap_or("").to_owned(),
            row["pace"].as_str().unwrap_or("").to_owned(),
            row["clients"].to_string(),
            format!("{}/{}", row["write_limit"], row["write_depth"]),
            f(&row["separate_search_p99_ms"]),
            f(&row["shared_search_p99_ms"]),
            f(&row["separate_search_refusal_pct"]),
            f(&row["shared_search_refusal_pct"]),
            row["separate_search_failed"].to_string(),
            row["shared_search_failed"].to_string(),
            f(&row["separate_write_p99_ms"]),
            f(&row["shared_write_p99_ms"]),
            f(&row["separate_write_refusal_pct"]),
            f(&row["shared_write_refusal_pct"]),
            row["separate_write_failed"].to_string(),
            row["shared_write_failed"].to_string(),
        ]);
    }
    let mut b_rows = Vec::new();
    for cell in results["family_queue_summary_median_of_rounds"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let status = if cell_is_invalid(cell) {
            "INVALID"
        } else {
            "valid"
        };
        b_rows.push(vec![
            cell["journal_mode"].as_str().unwrap_or("").to_owned(),
            cell["pace"].as_str().unwrap_or("").to_owned(),
            cell["clients"].to_string(),
            cell["topology"].as_str().unwrap_or("").to_owned(),
            format!("{}/{}", cell["write_limit"], cell["write_depth"]),
            status.to_owned(),
            f(&cell["search"]["p50_ms"]),
            f(&cell["search"]["p95_ms"]),
            f(&cell["search"]["p99_ms"]),
            f(&cell["search"]["refusal_pct"]),
            cell["search"]["failed_total"].to_string(),
            f(&cell["write"]["p50_ms"]),
            f(&cell["write"]["p95_ms"]),
            f(&cell["write"]["p99_ms"]),
            f(&cell["write"]["wait_p99_ms"]),
            f(&cell["write"]["refusal_pct"]),
            cell["write"]["failed_total"].to_string(),
        ]);
    }
    let crit = &results["criterion_output"];
    let total_cells = crit["total_cells"].as_u64().unwrap_or(0);
    let valid_cells = crit["valid_cells"].as_u64().unwrap_or(0);
    let invalid_cells = crit["invalid_cells"].as_u64().unwrap_or(0);
    let excluded_pairs = crit["excluded_invalid_comparison_pairs"]
        .as_u64()
        .unwrap_or(0);
    let error_summary = if invalid_cells == 0 {
        format!(
            "Cell validity: **{valid_cells}/{total_cells}** valid cells (**0** invalid; 0 SQLite errors)."
        )
    } else {
        let codes = crit["sqlite_error_codes"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| format!("`{k}` x{v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let msgs = crit["sqlite_error_messages"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| format!("`{k}` x{v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        format!(
            "Cell validity: **{valid_cells}/{total_cells}** valid cells (**{invalid_cells}** invalid excluded from criterion, `proposed_default`, and `fair_separate_vs_shared`; {excluded_pairs} comparison pairs excluded). SQLite error codes: {codes}. SQLite error messages: {msgs}."
        )
    };
    let mut matrix_rows = Vec::new();
    if let Some(journals) =
        results["criterion_output"]["recommended_by_journal_pace_clients"].as_object()
    {
        for (j, paces) in journals {
            if let Some(pmap) = paces.as_object() {
                for (p, clients) in pmap {
                    matrix_rows.push(vec![
                        j.clone(),
                        p.clone(),
                        fmt_value(&clients["4"]),
                        fmt_value(&clients["15"]),
                        fmt_value(&clients["30"]),
                    ]);
                }
            }
        }
    }
    format!(
        "# F28 0B · M4 bridge queues with writes ({date})\n\n\
         Covers N148 (queue split is already Nathan's decision; M4 calibrates limits). Raw data: \
         `f28-0b-m4-bridge-queues-{date}.json`. Every number in this file is read from that JSON \
         by `f28_bench` (`--render-only` regenerates it).\n\n\
         ## Criterion output (minimum qualifying `(write_limit, write_depth)` per journal, pace, and clients)\n\n\
         Criterion: {}.\n\n{error_summary}\n\n{}\n\
         ## Proposed defaults (what 0B proposes to `1B`; Nathan approves)\n\n\
         Labels: `measured` = read from a series of the JSON; `criterion` = a criterion written \
         in the report; `design choice` = project decision with no series behind it.\n\n{}\n\
         ## Fair separate vs. shared comparison (same per-connection immediate search refusal at limit {})\n\n\
         Both topologies call the exact same search admission function (`depth = 0`, immediate \
         refusal at `{}` per connection) with overlapping client window `{}`. Only writes change \
         (sharing vs. not sharing the connection's 4-slot counter). Invalid pairs excluded: \
         {excluded_pairs}. Median of {} rounds x {} s:\n\n{}\n\
         ## A. Real search listener (empty index: bridge cost only, reused unchanged)\n\n{}\n\
         ## B. Full write/search queue sweep (median of {} rounds x {} s, ms)\n\n{}\n\
         ## Limits of the measurement\n\n\
         - Part B models admission for a write family that does not exist yet in `listener.rs`; \
         re-check after `1B` lands.\n\
         - `closed_loop_2ms` (30% writes, 6 overlapping slots per CLI) is an extreme upper bound; \
         `paced_50ms` and `paced_500ms` show how depth drops under realistic tool-call cadence.\n\
         - Part B uses an indexed 50-row `SELECT` as search proxy; real Sky search latency is in S15.\n",
        results["criterion_output"]["criterion"]
            .as_str()
            .unwrap_or(""),
        table(
            &["journal", "pace", "4 clients", "15 clients", "30 clients"],
            &matrix_rows
        ),
        proposed_block(report),
        report["parameters"]["per_conn_search_limit"],
        report["parameters"]["per_conn_search_limit"],
        report["parameters"]["client_window"],
        report["parameters"]["rounds_per_cell"],
        report["parameters"]["cell_secs"],
        table(
            &[
                "journal",
                "pace",
                "clients",
                "write l/d",
                "sep s p99",
                "shr s p99",
                "sep s ref%",
                "shr s ref%",
                "sep s fail",
                "shr s fail",
                "sep w p99",
                "shr w p99",
                "sep w ref%",
                "shr w ref%",
                "sep w fail",
                "shr w fail"
            ],
            &cmp_rows
        ),
        table(
            &[
                "connections",
                "limit",
                "window",
                "calls/s",
                "sky_busy %",
                "p50 ms",
                "p99 ms"
            ],
            &a_rows
        ),
        report["parameters"]["rounds_per_cell"],
        report["parameters"]["cell_secs"],
        table(
            &[
                "journal",
                "pace",
                "clients",
                "topology",
                "write l/d",
                "status",
                "s p50",
                "s p95",
                "s p99",
                "s ref%",
                "s fail",
                "w p50",
                "w p95",
                "w p99",
                "w wait p99",
                "w ref%",
                "w fail"
            ],
            &b_rows
        ),
    )
}

fn host_queue(
    mode: Mode,
    limit: usize,
    depth: usize,
    ms: u64,
) -> Option<ikore_core::toolbox::queues::Queue> {
    (mode == Mode::WalFull)
        .then(|| ikore_core::toolbox::queues::Queue::new(limit, depth, Duration::from_millis(ms)))
}

/// Repeat the original 48 Part B cells for one journal mode. Extra depths
/// test whether a larger bounded queue helps at 30 overlapping clients.
pub fn measure_host(path: &Path) -> Result<(), String> {
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut p = Params {
        journal_modes: vec![Mode::WalFull],
        ..Params::default()
    };
    for pace in &mut p.paces {
        if pace.think_ms <= 50.0 {
            pace.separate_configs.extend([(1, 128), (1, 180)]);
        } else {
            pace.separate_configs.push((1, 64));
        }
    }
    let report = run(&p, scratch.path(), Some(Vec::new()))?;
    let raw = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    std::fs::write(path, raw + "\n").map_err(|e| e.to_string())
}

#[tokio::test]
async fn full_mode_uses_the_host_queue() {
    assert!(host_queue(Mode::WalNormal, 1, 0, 2000).is_none());
    let queue = host_queue(Mode::WalFull, 1, 0, 2000).unwrap();
    let first = queue.enter().await.unwrap();
    assert_eq!(
        queue.enter().await.unwrap_err(),
        ikore_core::toolbox::queues::Busy::Full
    );
    drop(first);
    let _next = queue.enter().await.unwrap();
}

#[cfg(test)]
mod f28_bench_m4_tests {
    use super::*;

    #[test]
    fn f28_bench_m4_queue_model_refuses_at_limit_waits_until_timeout_and_releases_fifo_with_injected_clock()
     {
        // Depth 0: immediate refusal at limit.
        let mut no_wait = QueueState::new(1, 0, Duration::from_millis(100));
        assert_eq!(no_wait.enqueue(Duration::ZERO), EnqueueResult::AdmittedNow);
        assert_eq!(
            no_wait.enqueue(Duration::from_millis(1)),
            EnqueueResult::QueueFull
        );
        assert_eq!(no_wait.release(Duration::from_millis(2)), None);
        assert_eq!(
            no_wait.enqueue(Duration::from_millis(3)),
            EnqueueResult::AdmittedNow
        );

        // Depth 2, timeout 100 ms: FIFO release + exact deadline timeout using injected timestamps.
        let mut q = QueueState::new(1, 2, Duration::from_millis(100));
        assert_eq!(q.enqueue(Duration::ZERO), EnqueueResult::AdmittedNow);
        let EnqueueResult::Queued {
            ticket: t1,
            deadline: d1,
        } = q.enqueue(Duration::from_millis(10))
        else {
            panic!("first waiter should queue");
        };
        assert_eq!(d1, Duration::from_millis(110));
        let EnqueueResult::Queued {
            ticket: t2,
            deadline: d2,
        } = q.enqueue(Duration::from_millis(20))
        else {
            panic!("second waiter should queue");
        };
        assert_eq!(d2, Duration::from_millis(120));
        // Third waiter sees QueueFull because depth == 2.
        assert_eq!(
            q.enqueue(Duration::from_millis(25)),
            EnqueueResult::QueueFull
        );
        // Before deadline both are waiting.
        assert_eq!(
            q.poll_waiter(t1, Duration::from_millis(50)),
            WaitStatus::Waiting
        );
        assert_eq!(
            q.poll_waiter(t2, Duration::from_millis(50)),
            WaitStatus::Waiting
        );
        // Release at 60 ms promotes t1 (FIFO), NOT t2.
        assert_eq!(q.release(Duration::from_millis(60)), Some(t1));
        assert_eq!(
            q.poll_waiter(t1, Duration::from_millis(60)),
            WaitStatus::Admitted
        );
        assert_eq!(
            q.poll_waiter(t2, Duration::from_millis(60)),
            WaitStatus::Waiting
        );
        // Advance clock to t2's deadline (120 ms): t2 times out and frees its queue slot.
        assert_eq!(
            q.poll_waiter(t2, Duration::from_millis(120)),
            WaitStatus::TimedOut
        );
        assert_eq!(q.queued(), 0);
        // Slot is free again for a new waiter.
        assert!(matches!(
            q.enqueue(Duration::from_millis(121)),
            EnqueueResult::Queued { .. }
        ));
    }

    #[test]
    fn f28_bench_m4_both_topologies_apply_the_exact_same_immediate_search_admission() {
        for kind in [TopologyKind::Separate, TopologyKind::Shared] {
            let adm = ConnectionAdmission::new(kind, 2);
            assert_eq!(adm.admit_search(), Admitted::Yes);
            assert_eq!(adm.admit_search(), Admitted::Yes);
            assert_eq!(
                adm.admit_search(),
                Admitted::QueueFull,
                "both topologies must immediately refuse search past per_conn_limit"
            );
            adm.release_search();
            assert_eq!(adm.admit_search(), Admitted::Yes);
        }
        // Only Shared lets writes occupy the same per-connection counter as searches.
        let sep = ConnectionAdmission::new(TopologyKind::Separate, 2);
        assert_eq!(sep.admit_write_on_connection(), Admitted::Yes);
        assert_eq!(sep.admit_write_on_connection(), Admitted::Yes);
        assert_eq!(
            sep.admit_search(),
            Admitted::Yes,
            "separate search counter unaffected"
        );

        let shr = ConnectionAdmission::new(TopologyKind::Shared, 2);
        assert_eq!(shr.admit_write_on_connection(), Admitted::Yes);
        assert_eq!(shr.admit_write_on_connection(), Admitted::Yes);
        assert_eq!(
            shr.admit_search(),
            Admitted::QueueFull,
            "shared writes consume search slots"
        );
    }

    #[test]
    fn f28_bench_m4_recommendation_takes_the_smallest_capacity_within_the_refusal_budget() {
        let cell = |mode: &str, pace: &str, limit: u64, depth: u64, refusal: f64| {
            json!({"journal_mode": mode, "pace": pace, "topology": "separate_queues",
                "clients": 15, "write_limit": limit, "write_depth": depth, "invalid": false,
                "search": {"failed_total": 0},
                "write": {"refusal_pct": refusal, "failed_total": 0}})
        };
        let m = Mode::WalNormal.label();
        let cells = vec![
            cell(m, "closed_loop_2ms", 1, 0, 40.0),
            cell(m, "closed_loop_2ms", 1, 16, 0.05),
            cell(m, "closed_loop_2ms", 2, 4, 0.0),
            cell(m, "closed_loop_2ms", 4, 64, 0.0),
            // A cell with search failure is invalid and MUST be excluded even with 0% write refusal.
            json!({"journal_mode": m, "pace": "closed_loop_2ms", "topology": "separate_queues",
                "clients": 15, "write_limit": 1, "write_depth": 1, "invalid": true,
                "search": {"failed_total": 3},
                "write": {"refusal_pct": 0.0, "failed_total": 0}}),
        ];
        assert_eq!(
            recommend_write_queue(&cells, m, "closed_loop_2ms", 15, 0.1),
            Some((2, 4))
        );
        assert_eq!(
            recommend_write_queue(&cells, m, "closed_loop_2ms", 15, 0.0),
            Some((2, 4))
        );
        assert_eq!(
            recommend_write_queue(&cells, m, "paced_50ms", 15, 0.1),
            None
        );
        assert_eq!(
            recommend_write_queue(&cells, m, "closed_loop_2ms", 30, 0.1),
            None
        );
    }

    #[test]
    fn f28_bench_m4_invalid_cells_are_excluded_from_criterion_and_fair_comparison_and_errors_reported()
     {
        let m = Mode::WalNormal.label();
        let mut report = json!({
            "schema": "f28-0b/1",
            "measurement": "m4-bridge-queues",
            "seed": 1,
            "parameters": {
                "clients": [15],
                "per_conn_search_limit": 4,
                "client_window": 6,
                "journal_modes": [m],
                "paces": [{"label": "paced_50ms", "think_ms": 50.0}],
                "rounds_per_cell": 3,
                "cell_secs": 5,
                "max_refusal_pct_criterion": 0.1,
                "proposal": {}
            },
            "results": {
                "search_real_listener": [],
                "family_queue_summary_median_of_rounds": [
                    {
                        "journal_mode": m, "pace": "paced_50ms", "clients": 15,
                        "topology": "separate_queues", "write_limit": 1, "write_depth": 4,
                        "invalid": true,
                        "search": {"refusal_pct": 0.0, "p50_ms": 1.0, "p95_ms": 2.0, "p99_ms": 3.0, "failed_total": 0, "error_codes": {}, "error_messages": {}},
                        "write": {"refusal_pct": 0.0, "p50_ms": 1.0, "p95_ms": 2.0, "p99_ms": 3.0, "wait_p99_ms": 1.0, "failed_total": 5, "error_codes": {"DatabaseBusy (code=5, ext=5)": 5}, "error_messages": {"database is locked": 5}}
                    },
                    {
                        "journal_mode": m, "pace": "paced_50ms", "clients": 15,
                        "topology": "separate_queues", "write_limit": 1, "write_depth": 16,
                        "invalid": false,
                        "search": {"refusal_pct": 0.0, "p50_ms": 1.0, "p95_ms": 2.0, "p99_ms": 3.0, "failed_total": 0, "error_codes": {}, "error_messages": {}},
                        "write": {"refusal_pct": 0.0, "p50_ms": 2.0, "p95_ms": 4.0, "p99_ms": 5.0, "wait_p99_ms": 2.0, "failed_total": 0, "error_codes": {}, "error_messages": {}}
                    },
                    {
                        "journal_mode": m, "pace": "paced_50ms", "clients": 15,
                        "topology": "shared_queue", "write_limit": 1, "write_depth": 4,
                        "invalid": false,
                        "search": {"refusal_pct": 0.0, "p50_ms": 1.0, "p95_ms": 2.0, "p99_ms": 3.0, "failed_total": 0, "error_codes": {}, "error_messages": {}},
                        "write": {"refusal_pct": 0.0, "p50_ms": 2.0, "p95_ms": 4.0, "p99_ms": 5.0, "wait_p99_ms": 2.0, "failed_total": 0, "error_codes": {}, "error_messages": {}}
                    }
                ]
            }
        });
        annotate(&mut report, &std::collections::BTreeMap::new()).expect("annotate");
        let crit = &report["results"]["criterion_output"];
        assert_eq!(crit["invalid_cells"], 1);
        assert_eq!(crit["valid_cells"], 2);
        assert_eq!(crit["excluded_invalid_comparison_pairs"], 1);
        assert!(
            crit["fair_separate_vs_shared"]
                .as_array()
                .expect("cmp")
                .is_empty(),
            "pair with invalid separate cell must be excluded"
        );
        // Depth 4 was invalid, so criterion must pick valid depth 16!
        assert_eq!(
            crit["recommended_by_journal_pace_clients"][m]["paced_50ms"]["15"],
            json!([1, 16])
        );
        assert_eq!(
            report["results"]["proposed_default"]["write_queue_depth_up_to_15_clis"]["value"],
            json!(16)
        );
        let md = markdown(&report, "2026-12-13");
        assert!(md.contains("DatabaseBusy (code=5, ext=5)"));
        assert!(md.contains("database is locked"));
        assert!(md.contains("| sep s fail | shr s fail |"));
        assert!(md.contains("| s fail |"));
        assert!(md.contains("| w fail |"));
        assert!(md.contains("INVALID"));
    }
}
