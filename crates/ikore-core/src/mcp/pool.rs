//! External MCP server registry (`N155`, `N159`) and shared process pool (`I30`, `N110`).
//!
//! Design boundaries:
//! - Registry stores ONLY environment variable reference names (`env_var_refs`), never plaintext
//!   secrets or `KEY=VALUE` assignments.
//! - Pool keys strictly isolate processes by `(project_id, server_id, config_hash)`: agents in
//!   the same project sharing the exact same server config multiplex over one stdio process via
//!   JSON-RPC 2.0 request ID remapping, each holding its own logical [`ExternalMcpSession`].
//! - A global `max_processes` cap bounds spawned external MCP processes independently of the
//!   host's Sky `SearchPool` (`I30` boundary: hung external MCP servers never starve Sky).
//! - Shared `codex app-server` is intentionally NOT enabled (`N110`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::oneshot;

use super::client::{BASE_ENVIRONMENT, PROTOCOL_VERSION};
use super::{sha256, valid_env_name, valid_name};
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Default global ceiling for simultaneously alive external MCP child processes.
pub const DEFAULT_EXTERNAL_MCP_MAX_PROCESSES: usize = 8;

/// Maximum incoming JSON-RPC line length accepted from an external MCP server.
const MAX_EXTERNAL_MCP_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Registered external MCP server configuration (`N155`, `N159`).
///
/// `env_var_refs` holds environment variable **names** only (never secret values).
/// Per-agent activation remains disabled by default unless listed in `AgentPermissionsV1::external_mcp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerConfig {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variable reference names (resolved from host process env at launch).
    #[serde(default)]
    pub env_var_refs: Vec<String>,
    /// Whether newly configured agents suggest this server as active by default (`N159`).
    #[serde(default)]
    pub active_by_default: bool,
}

impl ExternalMcpServerConfig {
    /// Validates identifier, name, command, forbidden `codex app-server` mode, and strict
    /// env-var-name-only references (never plaintext secrets).
    pub fn validate(&self) -> Result<(), Error> {
        let id = self.id.trim();
        if !valid_name(id) {
            return Err(Error::Validation(
                "External MCP server id must be 1 to 64 letters, digits, '-', '_' or '.'.".into(),
            ));
        }
        let name = self.name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err(Error::Validation(
                "External MCP server name must be between 1 and 128 characters.".into(),
            ));
        }
        let command = self.command.trim();
        if command.is_empty() {
            return Err(Error::Validation(
                "External MCP server command cannot be empty.".into(),
            ));
        }
        if is_codex_app_server_launch(command, &self.args) {
            return Err(Error::Validation(
                "Shared `codex app-server` is not enabled in this release (N110).".into(),
            ));
        }
        for env_ref in &self.env_var_refs {
            if !valid_env_name(env_ref) {
                return Err(Error::Validation(format!(
                    "External MCP env reference `{env_ref}` must be an environment variable name only, never a secret value or KEY=VALUE pair."
                )));
            }
        }
        Ok(())
    }

    /// Deterministic SHA-256 hash of `(command, args, sorted env_var_refs)` for pool isolation.
    #[must_use]
    pub fn config_hash(&self) -> String {
        let mut sorted_env = self.env_var_refs.clone();
        sorted_env.sort();
        sorted_env.dedup();
        let canonical = json!({
            "command": self.command.trim(),
            "args": self.args,
            "envVarRefs": sorted_env,
        });
        sha256(&canonical.to_string())
    }
}

fn is_codex_app_server_launch(command: &str, args: &[String]) -> bool {
    let base = std::path::Path::new(command)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(command)
        .to_ascii_lowercase();
    base == "codex" && args.iter().any(|arg| arg == "app-server")
}

/// Strict isolation key for a pooled external MCP process (`I30`, `N110`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalMcpPoolKey {
    pub project_id: String,
    pub server_id: String,
    pub config_hash: String,
}

impl ExternalMcpPoolKey {
    #[must_use]
    pub fn from_config(project_id: &str, config: &ExternalMcpServerConfig) -> Self {
        Self {
            project_id: project_id.to_owned(),
            server_id: config.id.clone(),
            config_hash: config.config_hash(),
        }
    }
}

/// Errors returned by [`ExternalMcpPool`] and [`ExternalMcpSession`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExternalMcpPoolError {
    #[error("external MCP server configuration is invalid: {0}")]
    InvalidConfig(String),
    #[error("external MCP process limit reached ({limit} active processes)")]
    ProcessLimitReached { limit: usize },
    #[error("failed to start external MCP server: {0}")]
    SpawnFailed(String),
    #[error("external MCP request timed out")]
    Timeout,
    #[error("external MCP server connection closed")]
    Closed,
    #[error("external MCP server returned RPC error {code}: {message}")]
    RpcError { code: i64, message: String },
    #[error("external MCP protocol error: {0}")]
    Protocol(String),
}

/// Transport pair returned by a [`ExternalMcpConnector`]: stdio streams plus optional child guard.
pub struct ConnectedMcpProcess {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub child: Option<Child>,
}

/// Factory that spawns (or mocks in tests) a stdio external MCP server process.
pub type ExternalMcpConnector = Arc<
    dyn Fn(&ExternalMcpServerConfig) -> Result<ConnectedMcpProcess, ExternalMcpPoolError>
        + Send
        + Sync,
>;

fn spawn_real_stdio_process(
    config: &ExternalMcpServerConfig,
) -> Result<ConnectedMcpProcess, ExternalMcpPoolError> {
    let mut cmd = Command::new(config.command.trim());
    cmd.args(&config.args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for base_name in BASE_ENVIRONMENT {
        if let Some(value) = std::env::var_os(base_name) {
            cmd.env(base_name, value);
        }
    }
    for env_ref in &config.env_var_refs {
        if let Some(value) = std::env::var_os(env_ref) {
            cmd.env(env_ref, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .spawn()
        .map_err(|error| ExternalMcpPoolError::SpawnFailed(error.to_string()))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err(ExternalMcpPoolError::SpawnFailed(
            "missing stdio pipes".into(),
        ));
    };
    Ok(ConnectedMcpProcess {
        reader: Box::new(stdout),
        writer: Box::new(stdin),
        child: Some(child),
    })
}

type Reply = Result<Value, ExternalMcpPoolError>;
enum Waiter {
    Handshake(mpsc::Sender<Reply>),
    Request(oneshot::Sender<Reply>),
}
impl Waiter {
    fn deliver(self, result: Reply) {
        match self {
            Self::Handshake(tx) => {
                let _ = tx.send(result);
            }
            Self::Request(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}
type PendingMap = Arc<Mutex<HashMap<u64, Waiter>>>;

struct SharedProcess {
    process_id: u64,
    writer: Mutex<Option<mpsc::SyncSender<String>>>,
    pending: PendingMap,
    next_wire_id: AtomicU64,
    closed: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
    #[cfg(test)]
    closing: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl SharedProcess {
    fn start(
        process_id: u64,
        connected: ConnectedMcpProcess,
        init_timeout: Duration,
    ) -> Result<Arc<Self>, ExternalMcpPoolError> {
        let pending: PendingMap = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<String>(16);
        let process = Arc::new(Self {
            process_id,
            writer: Mutex::new(Some(tx)),
            pending: Arc::clone(&pending),
            next_wire_id: AtomicU64::new(1),
            closed: Arc::clone(&closed),
            child: Mutex::new(connected.child),
            #[cfg(test)]
            closing: Mutex::default(),
        });

        // A child that stops reading stdin must not block a Tokio worker or its own kill.
        let mut writer = connected.writer;
        let writer_closed = Arc::clone(&closed);
        thread::Builder::new()
            .name(format!("ext-mcp-writer-{process_id}"))
            .spawn(move || {
                for line in rx {
                    if writer_closed.load(Ordering::Acquire) {
                        break;
                    }
                    if writer
                        .write_all(line.as_bytes())
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        writer_closed.store(true, Ordering::Release);
                        break;
                    }
                }
            })
            .map_err(|error| ExternalMcpPoolError::SpawnFailed(error.to_string()))?;
        let reader = connected.reader;
        thread::Builder::new()
            .name(format!("ext-mcp-reader-{process_id}"))
            .spawn(move || {
                reader_loop(reader, pending, closed);
            })
            .map_err(|error| ExternalMcpPoolError::SpawnFailed(error.to_string()))?;

        // Run a single JSON-RPC `initialize` handshake once for the shared stdio process.
        let init_result = process.request_blocking(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "ikore", "version": env!("CARGO_PKG_VERSION")}
            }),
            init_timeout,
        );
        if let Err(error) = init_result {
            process.terminate();
            return Err(error);
        }
        process.send_notification("notifications/initialized", json!({}))?;
        Ok(process)
    }

    fn is_alive(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), ExternalMcpPoolError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        self.write_frame(&payload)
    }

    fn write_frame(&self, frame: &Value) -> Result<(), ExternalMcpPoolError> {
        let mut line = frame.to_string();
        line.push('\n');
        let guard = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .as_ref()
            .ok_or(ExternalMcpPoolError::Closed)?
            .try_send(line)
            .map_err(|_| ExternalMcpPoolError::Closed)
    }

    fn request_blocking(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ExternalMcpPoolError> {
        if !self.is_alive() {
            return Err(ExternalMcpPoolError::Closed);
        }
        let wire_id = self.next_wire_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(wire_id, Waiter::Handshake(tx));
        let frame = json!({
            "jsonrpc": "2.0",
            "id": wire_id,
            "method": method,
            "params": params
        });
        if let Err(error) = self.write_frame(&frame) {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&wire_id);
            return Err(error);
        }
        rx.recv_timeout(timeout).unwrap_or_else(|error| {
            Err(match error {
                mpsc::RecvTimeoutError::Timeout => ExternalMcpPoolError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => ExternalMcpPoolError::Closed,
            })
        })
    }

    async fn request_async(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ExternalMcpPoolError> {
        if !self.is_alive() {
            return Err(ExternalMcpPoolError::Closed);
        }
        let wire_id = self.next_wire_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(wire_id, Waiter::Request(tx));
        let frame = json!({
            "jsonrpc": "2.0",
            "id": wire_id,
            "method": method,
            "params": params
        });
        if let Err(error) = self.write_frame(&frame) {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&wire_id);
            return Err(error);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ExternalMcpPoolError::Closed),
            Err(_) => {
                self.closed.store(true, Ordering::Release);
                let process = Arc::clone(self);
                tokio::task::spawn_blocking(move || process.terminate());
                Err(ExternalMcpPoolError::Timeout)
            }
        }
    }

    fn terminate(&self) {
        self.closed.store(true, Ordering::Release);
        // Drop the writer channel first so the writer thread exits and closes child stdin.
        let _ = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        #[cfg(test)]
        if let Some((started, release)) = self
            .closing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = started.send(());
            let _ = release.recv_timeout(Duration::from_secs(10));
        }
        if let Some(mut child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        let waiters: Vec<_> = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .collect();
        for (_, sender) in waiters {
            sender.deliver(Err(ExternalMcpPoolError::Closed));
        }
    }
}

impl Drop for SharedProcess {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn reader_loop(reader: Box<dyn Read + Send>, pending: PendingMap, closed: Arc<AtomicBool>) {
    let mut buffered = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        let read = buffered
            .by_ref()
            .take((MAX_EXTERNAL_MCP_FRAME_BYTES + 1) as u64)
            .read_line(&mut line);
        match read {
            Ok(0) | Err(_) => break,
            Ok(bytes) if bytes > MAX_EXTERNAL_MCP_FRAME_BYTES => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let Some(id) = value.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let sender = pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                if let Some(sender) = sender {
                    let outcome = if let Some(error) = value.get("error") {
                        Err(ExternalMcpPoolError::RpcError {
                            code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                            message: error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown RPC error")
                                .to_owned(),
                        })
                    } else if let Some(result) = value.get("result") {
                        Ok(result.clone())
                    } else {
                        Err(ExternalMcpPoolError::Protocol(
                            "response missing both result and error".into(),
                        ))
                    };
                    sender.deliver(outcome);
                }
            }
        }
    }
    closed.store(true, Ordering::Release);
    let waiters: Vec<_> = pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain()
        .collect();
    for (_, sender) in waiters {
        sender.deliver(Err(ExternalMcpPoolError::Closed));
    }
}

struct PoolEntry {
    process: Arc<SharedProcess>,
    active_sessions: usize,
}

enum Slot {
    // Count startup and termination towards the same hard limit. The ticket also
    // prevents a stale initializer publishing into a slot reused after shutdown.
    Reserved(u64),
    Stopping(u64),
    Live(PoolEntry),
}

struct PoolInner {
    max_processes: usize,
    init_timeout: Duration,
    connector: ExternalMcpConnector,
    next_process_id: AtomicU64,
    next_session_id: AtomicU64,
    entries: Mutex<HashMap<ExternalMcpPoolKey, Slot>>,
    changed: Condvar,
}

/// Process pool for external MCP servers shared strictly within `(project_id, server_id, config_hash)`.
#[derive(Clone)]
pub struct ExternalMcpPool {
    inner: Arc<PoolInner>,
}

impl std::fmt::Debug for ExternalMcpPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalMcpPool")
            .field("max_processes", &self.inner.max_processes)
            .field("active_processes", &self.active_process_count())
            .finish()
    }
}

impl Default for ExternalMcpPool {
    fn default() -> Self {
        Self::new(DEFAULT_EXTERNAL_MCP_MAX_PROCESSES, Duration::from_secs(5))
    }
}

impl ExternalMcpPool {
    pub fn new(max_processes: usize, init_timeout: Duration) -> Self {
        Self::with_connector(
            max_processes,
            init_timeout,
            Arc::new(spawn_real_stdio_process),
        )
    }

    pub fn with_connector(
        max_processes: usize,
        init_timeout: Duration,
        connector: ExternalMcpConnector,
    ) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                max_processes: max_processes.max(1),
                init_timeout,
                connector,
                next_process_id: AtomicU64::new(1),
                next_session_id: AtomicU64::new(1),
                entries: Mutex::new(HashMap::new()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Maximum number of simultaneously alive external MCP processes allowed by this pool.
    #[must_use]
    pub fn max_processes(&self) -> usize {
        self.inner.max_processes
    }

    /// Number of currently live external MCP processes in the pool.
    #[must_use]
    pub fn active_process_count(&self) -> usize {
        self.inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|slot| matches!(slot,Slot::Live(entry) if entry.process.is_alive()))
            .count()
    }

    /// Opens an isolated per-agent session on the shared process keyed by
    /// `(project_id, server_id, config_hash)` (`I30`, `N110`).
    ///
    /// Agents in the same project with the same server configuration share one multiplexed process;
    /// different projects or different configs never share a process.
    pub fn open_session(
        &self,
        project_id: &str,
        agent_id: &str,
        config: &ExternalMcpServerConfig,
    ) -> Result<ExternalMcpSession, ExternalMcpPoolError> {
        config
            .validate()
            .map_err(|error| ExternalMcpPoolError::InvalidConfig(error.to_string()))?;
        let key = ExternalMcpPoolKey::from_config(project_id, config);

        let mut entries = self
            .inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let started = std::time::Instant::now();
        let process = loop {
            match entries.get_mut(&key) {
                Some(Slot::Live(entry)) if entry.process.is_alive() => {
                    entry.active_sessions += 1;
                    break Arc::clone(&entry.process);
                }
                Some(Slot::Live(entry)) => {
                    // Reap this key's own dead child while holding its slot so no duplicate starts.
                    let process = Arc::clone(&entry.process);
                    entries.insert(key.clone(), Slot::Stopping(process.process_id));
                    drop(entries);
                    self.finish_stop(key.clone(), process);
                    entries = self
                        .inner
                        .entries
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Some(Slot::Reserved(_) | Slot::Stopping(_)) => {
                    let remaining = self
                        .inner
                        .init_timeout
                        .checked_sub(started.elapsed())
                        .ok_or(ExternalMcpPoolError::Timeout)?;
                    (entries, _) = self
                        .inner
                        .changed
                        .wait_timeout(entries, remaining)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                None => {
                    if entries.len() >= self.inner.max_processes {
                        // Only reap an unrelated key's dead child when capacity is needed, and
                        // offload termination so unrelated projects never block synchronously.
                        if let Some((dead, process)) =
                            entries.iter().find_map(|(k, slot)| match slot {
                                Slot::Live(entry) if !entry.process.is_alive() => {
                                    Some((k.clone(), Arc::clone(&entry.process)))
                                }
                                _ => None,
                            })
                        {
                            entries.insert(dead.clone(), Slot::Stopping(process.process_id));
                            drop(entries);
                            self.spawn_stop(dead, process);
                            entries = self
                                .inner
                                .entries
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            let remaining = self
                                .inner
                                .init_timeout
                                .checked_sub(started.elapsed())
                                .ok_or(ExternalMcpPoolError::Timeout)?;
                            (entries, _) = self
                                .inner
                                .changed
                                .wait_timeout(entries, remaining)
                                .unwrap_or_else(PoisonError::into_inner);
                            continue;
                        }
                        return Err(ExternalMcpPoolError::ProcessLimitReached {
                            limit: self.inner.max_processes,
                        });
                    }
                    let ticket = self.inner.next_process_id.fetch_add(1, Ordering::Relaxed);
                    entries.insert(key.clone(), Slot::Reserved(ticket));
                    drop(entries);
                    // Guard the reserved slot against panics in connector/handshake.
                    struct ReservationGuard<'a> {
                        pool: &'a ExternalMcpPool,
                        key: &'a ExternalMcpPoolKey,
                        ticket: u64,
                        armed: bool,
                    }
                    impl Drop for ReservationGuard<'_> {
                        fn drop(&mut self) {
                            if self.armed {
                                let mut entries = self
                                    .pool
                                    .inner
                                    .entries
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner);
                                if matches!(
                                    entries.get(self.key),
                                    Some(Slot::Reserved(id) | Slot::Stopping(id)) if *id == self.ticket
                                ) {
                                    entries.remove(self.key);
                                    self.pool.inner.changed.notify_all();
                                }
                            }
                        }
                    }
                    let mut guard = ReservationGuard {
                        pool: self,
                        key: &key,
                        ticket,
                        armed: true,
                    };
                    // Never hold the pool lock over process launch or the handshake.
                    let result = (self.inner.connector)(config)
                        .and_then(|io| SharedProcess::start(ticket, io, self.inner.init_timeout));
                    entries = self
                        .inner
                        .entries
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    guard.armed = false;
                    if !matches!(entries.get(&key),Some(Slot::Reserved(id)) if *id==ticket) {
                        drop(entries);
                        if let Ok(process) = result {
                            process.terminate();
                        }
                        self.clear_stop(&key, ticket);
                        return Err(ExternalMcpPoolError::Closed);
                    }
                    self.inner.changed.notify_all();
                    match result {
                        Err(error) => {
                            entries.remove(&key);
                            return Err(error);
                        }
                        Ok(process) => {
                            entries.insert(
                                key.clone(),
                                Slot::Live(PoolEntry {
                                    process: Arc::clone(&process),
                                    active_sessions: 1,
                                }),
                            );
                            break process;
                        }
                    }
                }
            }
        };
        Ok(ExternalMcpSession {
            pool: self.clone(),
            key,
            agent_id: agent_id.to_owned(),
            session_id: self.inner.next_session_id.fetch_add(1, Ordering::Relaxed),
            process,
        })
    }

    fn release_session(&self, key: &ExternalMcpPoolKey, process_id: u64) {
        let mut entries = self
            .inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(Slot::Live(entry)) = entries.get_mut(key)
            && entry.process.process_id == process_id
        {
            entry.active_sessions = entry.active_sessions.saturating_sub(1);
            if entry.active_sessions == 0 {
                let process = Arc::clone(&entry.process);
                entries.insert(key.clone(), Slot::Stopping(process_id));
                drop(entries);
                let key = key.clone();
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let pool = self.clone();
                    runtime.spawn_blocking(move || pool.finish_stop(key, process));
                } else {
                    self.finish_stop(key, process);
                }
            }
        }
    }

    fn clear_stop(&self, key: &ExternalMcpPoolKey, id: u64) {
        let mut entries = self
            .inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if matches!(entries.get(key),Some(Slot::Stopping(ticket)) if *ticket==id) {
            entries.remove(key);
            self.inner.changed.notify_all();
        }
    }

    fn spawn_stop(&self, key: ExternalMcpPoolKey, process: Arc<SharedProcess>) {
        let pool = self.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || pool.finish_stop(key, process));
        } else {
            let thread_key = key.clone();
            let thread_process = Arc::clone(&process);
            if thread::Builder::new()
                .name(format!("ext-mcp-reaper-{}", process.process_id))
                .spawn(move || pool.finish_stop(thread_key, thread_process))
                .is_err()
            {
                self.finish_stop(key, process);
            }
        }
    }

    fn finish_stop(&self, key: ExternalMcpPoolKey, process: Arc<SharedProcess>) {
        process.terminate();
        self.clear_stop(&key, process.process_id);
    }

    /// Terminate live children and revoke any handshake still in flight.
    pub fn shutdown_all(&self) {
        let drained: Vec<_> = {
            let mut entries = self
                .inner
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            entries
                .iter_mut()
                .filter_map(|(key, slot)| match slot {
                    Slot::Live(entry) => {
                        let process = Arc::clone(&entry.process);
                        *slot = Slot::Stopping(process.process_id);
                        Some((key.clone(), process))
                    }
                    Slot::Reserved(id) => {
                        *slot = Slot::Stopping(*id);
                        None
                    }
                    Slot::Stopping(_) => None,
                })
                .collect()
        };
        for (key, process) in drained {
            self.finish_stop(key, process);
        }
    }
}

/// One agent's isolated handle to a pooled external MCP server process (`I30`, `N110`).
pub struct ExternalMcpSession {
    pool: ExternalMcpPool,
    key: ExternalMcpPoolKey,
    agent_id: String,
    session_id: u64,
    process: Arc<SharedProcess>,
}

impl ExternalMcpSession {
    #[must_use]
    pub fn pool_key(&self) -> &ExternalMcpPoolKey {
        &self.key
    }

    #[must_use]
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    #[must_use]
    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    /// Internal process identifier proving whether two sessions share one underlying process.
    #[must_use]
    pub fn shared_process_id(&self) -> u64 {
        self.process.process_id
    }

    /// Lists tools via the multiplexed shared process using a freshly allocated wire JSON-RPC ID.
    pub async fn list_tools(&self, timeout: Duration) -> Result<Value, ExternalMcpPoolError> {
        self.process
            .request_async("tools/list", json!({}), timeout)
            .await
    }

    /// Invokes a tool via the multiplexed shared process using a freshly allocated wire JSON-RPC ID.
    pub async fn call_tool(
        &self,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, ExternalMcpPoolError> {
        self.process
            .request_async(
                "tools/call",
                json!({
                    "name": tool,
                    "arguments": arguments,
                }),
                timeout,
            )
            .await
    }
}

impl Drop for ExternalMcpSession {
    fn drop(&mut self) {
        self.pool
            .release_session(&self.key, self.process.process_id);
    }
}

impl PersistenceService {
    /// Registers or updates an external MCP server definition in `external_mcp_servers` (`V93`, `N159`).
    ///
    /// Strictly validates that `env_var_refs` contains environment variable names only.
    pub fn save_external_mcp_server(
        &self,
        config: &ExternalMcpServerConfig,
    ) -> Result<ExternalMcpServerConfig, Error> {
        config.validate()?;
        let now = Utc::now().to_rfc3339();
        let args_json = serde_json::to_string(&config.args)
            .map_err(|error| Error::Validation(error.to_string()))?;
        let env_refs_json = serde_json::to_string(&config.env_var_refs)
            .map_err(|error| Error::Validation(error.to_string()))?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO external_mcp_servers(
                id, name, command, args_json, env_var_refs_json, active_by_default,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                command = excluded.command,
                args_json = excluded.args_json,
                env_var_refs_json = excluded.env_var_refs_json,
                active_by_default = excluded.active_by_default,
                updated_at = excluded.updated_at",
            params![
                config.id.trim(),
                config.name.trim(),
                config.command.trim(),
                args_json,
                env_refs_json,
                i32::from(config.active_by_default),
                now
            ],
        )?;
        tx.commit()?;
        Ok(ExternalMcpServerConfig {
            id: config.id.trim().to_owned(),
            name: config.name.trim().to_owned(),
            command: config.command.trim().to_owned(),
            args: config.args.clone(),
            env_var_refs: config.env_var_refs.clone(),
            active_by_default: config.active_by_default,
        })
    }

    /// Lists all registered external MCP servers ordered by name (`N159`).
    pub fn list_external_mcp_servers(&self) -> Result<Vec<ExternalMcpServerConfig>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, name, command, args_json, env_var_refs_json, active_by_default
             FROM external_mcp_servers
             ORDER BY name ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], row_to_external_mcp_config)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Looks up one registered external MCP server by `id`.
    pub fn get_external_mcp_server(
        &self,
        id: &str,
    ) -> Result<Option<ExternalMcpServerConfig>, Error> {
        let db = self.connection()?;
        external_server_in(&db, id)
    }

    /// Deletes a registered external MCP server by `id`.
    pub fn delete_external_mcp_server(&self, id: &str) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute("DELETE FROM external_mcp_servers WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Lists external MCP servers marked `active_by_default = true` (`N159`).
    pub fn default_external_mcp_servers(&self) -> Result<Vec<ExternalMcpServerConfig>, Error> {
        let all = self.list_external_mcp_servers()?;
        Ok(all
            .into_iter()
            .filter(|server| server.active_by_default)
            .collect())
    }
}

pub(crate) fn external_server_in(
    db: &rusqlite::Connection,
    id: &str,
) -> Result<Option<ExternalMcpServerConfig>, Error> {
    let row = db
        .query_row(
            "SELECT id, name, command, args_json, env_var_refs_json, active_by_default
                 FROM external_mcp_servers
                 WHERE id = ?1",
            [id],
            row_to_external_mcp_config,
        )
        .optional()?;
    Ok(row)
}

fn row_to_external_mcp_config(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ExternalMcpServerConfig> {
    let args_raw: String = row.get(3)?;
    let env_raw: String = row.get(4)?;
    let strings = |raw: &str, i| {
        serde_json::from_str::<Vec<String>>(raw).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
        })
    };
    Ok(ExternalMcpServerConfig {
        id: row.get(0)?,
        name: row.get(1)?,
        command: row.get(2)?,
        args: strings(&args_raw, 3)?,
        env_var_refs: strings(&env_raw, 4)?,
        active_by_default: row.get::<_, i32>(5)? != 0,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "A deterministic blocked process reaper is released before joining each thread."
)]
mod termination_tests {
    use super::*;

    fn fake_pool() -> (ExternalMcpPool, ExternalMcpServerConfig) {
        let config = ExternalMcpServerConfig {
            id: "test".into(),
            name: "Test".into(),
            command: "stub".into(),
            args: vec![],
            env_var_refs: vec![],
            active_by_default: false,
        };
        let pool = ExternalMcpPool::with_connector(
            2,
            Duration::from_secs(5),
            Arc::new(|_| Err(ExternalMcpPoolError::Closed)),
        );
        let mut entries = pool.inner.entries.lock().unwrap();
        for (id, project) in [(80, "A"), (81, "B")] {
            let process = Arc::new(SharedProcess {
                process_id: id,
                writer: Mutex::new(Some(mpsc::sync_channel(1).0)),
                pending: Arc::default(),
                next_wire_id: AtomicU64::new(1),
                closed: Arc::new(AtomicBool::new(false)),
                child: Mutex::default(),
                closing: Mutex::default(),
            });
            entries.insert(
                ExternalMcpPoolKey::from_config(project, &config),
                Slot::Live(PoolEntry {
                    process,
                    active_sessions: 1,
                }),
            );
        }
        drop(entries);
        (pool, config)
    }

    #[test]
    fn external_mcp_reaping_a_dead_process_keeps_its_slot_without_holding_other_keys() {
        let (pool, config) = fake_pool();
        let session = pool.open_session("A", "a", &config).unwrap();
        let (start, started) = mpsc::channel();
        let (release, finish) = mpsc::channel();
        *session.process.closing.lock().unwrap() = Some((start, finish));
        session.process.closed.store(true, Ordering::Release);
        thread::scope(|scope| {
            let reaper = scope.spawn(|| pool.open_session("A", "retry", &config).is_err());
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let (tx, rx) = mpsc::channel();
            let pool = &pool;
            let config = &config;
            scope.spawn(move || {
                let shared = pool.open_session("B", "b", config).unwrap();
                let limited = matches!(
                    pool.open_session("C", "c", config),
                    Err(ExternalMcpPoolError::ProcessLimitReached { limit: 2 })
                );
                let _ = tx.send((shared.shared_process_id(), limited));
            });
            let progress = rx.recv_timeout(Duration::from_secs(2));
            release.send(()).unwrap();
            assert!(reaper.join().unwrap());
            assert_eq!(progress.unwrap(), (81, true));
        });
        assert_eq!(pool.inner.entries.lock().unwrap().len(), 1);
    }

    #[test]
    fn external_mcp_dead_project_a_does_not_block_live_project_b_and_panic_releases_reserved_slot()
    {
        let (pool, config) = fake_pool();
        let (start, started) = mpsc::channel();
        let (release, finish) = mpsc::channel();
        {
            let entries = pool.inner.entries.lock().unwrap();
            let key_a = ExternalMcpPoolKey::from_config("A", &config);
            let Slot::Live(entry_a) = entries.get(&key_a).unwrap() else {
                panic!("expected live entry for A");
            };
            *entry_a.process.closing.lock().unwrap() = Some((start, finish));
            entry_a.process.closed.store(true, Ordering::Release);
        }
        // Project B reuses its live session immediately without triggering or blocking on A's reaper.
        let shared = pool.open_session("B", "b", &config).unwrap();
        assert_eq!(shared.shared_process_id(), 81);
        assert!(
            started.try_recv().is_err(),
            "opening B must not synchronously reap unrelated dead project A"
        );
        // Clean up the test hook on A so pool drop never blocks.
        {
            let entries = pool.inner.entries.lock().unwrap();
            let key_a = ExternalMcpPoolKey::from_config("A", &config);
            if let Some(Slot::Live(entry_a)) = entries.get(&key_a) {
                entry_a.process.closing.lock().unwrap().take();
            }
        }
        drop(release);
        drop(shared);

        // A panicking connector must unwind its Slot::Reserved instead of leaking capacity.
        let panic_pool = ExternalMcpPool::with_connector(
            1,
            Duration::from_secs(2),
            Arc::new(|_| panic!("simulated connector panic")),
        );
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = panic_pool.open_session("P", "agent", &config);
        }));
        assert!(caught.is_err());
        assert!(
            panic_pool.inner.entries.lock().unwrap().is_empty(),
            "reserved slot must be cleaned up on unwind"
        );

        // If shutdown_all converts Slot::Reserved -> Slot::Stopping while connector panics,
        // ReservationGuard must still clear Slot::Stopping instead of leaking capacity forever.
        let (entered_tx, entered_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let go_rx = Arc::new(Mutex::new(go_rx));
        let shutdown_panic_pool = ExternalMcpPool::with_connector(
            1,
            Duration::from_secs(2),
            Arc::new(move |_| {
                let _ = entered_tx.send(());
                let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
                panic!("simulated panic after shutdown_all");
            }),
        );
        thread::scope(|scope| {
            let p = &shutdown_panic_pool;
            let cfg = &config;
            let worker = scope.spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = p.open_session("P", "agent", cfg);
                }))
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            shutdown_panic_pool.shutdown_all();
            go_tx.send(()).unwrap();
            assert!(worker.join().unwrap().is_err());
        });
        assert!(
            shutdown_panic_pool.inner.entries.lock().unwrap().is_empty(),
            "Slot::Stopping left by shutdown_all must be cleared on connector panic"
        );
    }
}
