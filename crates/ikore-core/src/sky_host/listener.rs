//! The Sky MCP listener of the host (`ST-R10`, `ST-R13`, `E4`, `E5`, `FD4`, `3-Q2`, `4-Q4`, `4-Q5`).
//!
//! One local pipe per app session, created with a DACL that admits only the current user and
//! refusing remote clients. Each `ikore-mcp` bridge connects, sends the execution token as its
//! first line, and then relays MCP frames. The listener reads at most `max_frame_bytes + 1`
//! bytes of a frame, refuses a connection above `max_connections` before the handshake, and
//! keeps one admission queue per tool family on each connection. Every call revalidates the
//! token and runs on the blocking pool through the same core as the other transports.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ikore_sky::search::HostSearchContext;
use ikore_sky::tools::mcp::{
    McpAction, McpSession, ToolFamily, call_result, frame_too_large_reply, is_announced,
    tool_family,
};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, IpcConnectionAdmission, IpcListenerLimits, SkyCapability,
    SkyToolHost, StepRegistration, StepStateSnapshot, ToolErrorCode, ToolErrorEnvelope,
    admit_ipc_connection, dispatch_api_tool_call,
};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::runtime::{ExecutionRegistry, IssuedExecutionToken};

/// The longest first line a bridge may send: a 64-digit token and its line end.
const HANDSHAKE_MAX_BYTES: usize = 128;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The defaults of `E4`: 32 connections, 4 calls in flight, 4 MiB frames, 2,000 ms of wait.
pub fn default_listener_limits() -> IpcListenerLimits {
    IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    }
}

/// What a step's calls run with: the host-built context and the executor policy (`ST-R01`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepBinding {
    pub context: HostSearchContext,
    pub policy: ExecutorSkyPolicy,
}

/// The execution tokens, the tool host, and the context of every open step (`E2`, `E3`).
#[derive(Debug)]
pub struct SkyTransportHost {
    pub toolbox: crate::toolbox::bridge::Bridge,
    registry: Mutex<ExecutionRegistry>,
    tools: Arc<SkyToolHost>,
    bindings: Mutex<HashMap<ExecutionId, StepBinding>>,
    pinned: Mutex<HashMap<ExecutionId, (String, u64)>>,
}

impl SkyTransportHost {
    /// A transport host over `tools`; the registry shares the tools' step states (`E3`).
    pub fn new(tools: Arc<SkyToolHost>) -> Arc<Self> {
        Arc::new(Self {
            toolbox: crate::toolbox::bridge::Bridge::default(),
            registry: Mutex::new(ExecutionRegistry::with_states(tools.states().clone())),
            tools,
            bindings: Mutex::new(HashMap::new()),
            pinned: Mutex::new(HashMap::new()),
        })
    }

    /// A host grant is scoped to an already authenticated execution. Existing
    /// steps have no additional privileges until the caller supplies it.
    pub fn grant_tools(&self, token: &str, grant: crate::toolbox::bridge::Grant) -> bool {
        let Some((id, binding)) = self.authenticate(token) else {
            return false;
        };
        if binding.policy.host_context_only
            || !self
                .toolbox
                .install(&id, &binding.context.project_id, grant)
        {
            return false;
        }
        if !self.still_valid(&id, token) {
            self.toolbox.clear(&id);
            return false;
        }
        true
    }

    pub fn tools(&self) -> &Arc<SkyToolHost> {
        &self.tools
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, ExecutionRegistry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bindings(&self) -> std::sync::MutexGuard<'_, HashMap<ExecutionId, StepBinding>> {
        self.bindings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pinned(&self) -> std::sync::MutexGuard<'_, HashMap<ExecutionId, (String, u64)>> {
        self.pinned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pins `generation_seq` for a live open Sky step of `project_id` so pruning retains it (`4-Q82`).
    pub fn pin_step_generation(
        &self,
        execution: &ExecutionId,
        project_id: &str,
        generation_seq: u64,
    ) {
        self.pinned()
            .insert(execution.clone(), (project_id.to_owned(), generation_seq));
    }

    /// Returns all sorted, deduplicated generation sequences pinned by live steps of `project_id` (`4-Q82`).
    ///
    /// Paused steps are removed by [`Self::pause_step`] and never pin generations.
    pub fn pinned_generations(&self, project_id: &str) -> Vec<u64> {
        let mut seqs: Vec<u64> = self
            .pinned()
            .values()
            .filter(|(proj, _)| proj == project_id)
            .map(|(_, seq)| *seq)
            .collect();
        seqs.sort_unstable();
        seqs.dedup();
        seqs
    }

    /// Revokes live tokens of `project_id` bound to `old_branch` on a branch switch (`E2`, `4-Q76`).
    pub fn revoke_branch_tokens(&self, project_id: &str, old_branch: &str) -> Vec<ExecutionId> {
        let revoked = self
            .registry()
            .revoke_branch_tokens_for_project(project_id, old_branch);
        if !revoked.is_empty() {
            let mut pinned = self.pinned();
            for execution in &revoked {
                self.toolbox.clear(execution);
                pinned.remove(execution);
            }
        }
        revoked
    }

    /// Checks whether `token` is still authorized for `execution` (`E2`).
    pub fn authorize_step_token(
        &self,
        execution: &ExecutionId,
        token: &str,
    ) -> Result<(), ToolErrorEnvelope> {
        self.registry().authorize(execution, token)
    }

    /// Counts open steps of `project_id` whose policy grants only read-only Sky operations (`4-Q76`).
    pub fn active_read_only_steps(&self, project_id: &str) -> usize {
        self.bindings()
            .values()
            .filter(|binding| {
                binding.context.project_id == project_id && !policy_has_writes(&binding.policy)
            })
            .count()
    }

    /// True when the bound open step has any Sky write grant (`4-Q76`).
    pub fn is_writing_step(&self, execution: &ExecutionId) -> bool {
        self.bindings()
            .get(execution)
            .is_some_and(|binding| policy_has_writes(&binding.policy))
    }

    /// Opens a step with its context and policy and issues the token of this invocation.
    pub fn open_step(
        &self,
        registration: StepRegistration,
        binding: StepBinding,
    ) -> Result<IssuedExecutionToken, ToolErrorEnvelope> {
        let execution = registration.execution_id.clone();
        let branch = binding.context.branch_ref.clone();
        let issued = self.registry().issue_step_token(registration, &branch)?;
        self.bindings().insert(execution, binding);
        Ok(issued)
    }

    /// Pauses a step: its token dies and its state comes back for the caller to save (`FD2`, `4-Q82`).
    pub fn pause_step(&self, execution: &ExecutionId) -> Option<StepStateSnapshot> {
        self.toolbox.clear(execution);
        self.pinned().remove(execution);
        self.registry().pause_step(execution)
    }

    /// Resumes a saved step with a new token (`FD2`).
    pub fn resume_step(
        &self,
        snapshot: StepStateSnapshot,
        binding: StepBinding,
    ) -> IssuedExecutionToken {
        let execution = snapshot.execution_id.clone();
        let branch = binding.context.branch_ref.clone();
        let issued = self.registry().resume_step(snapshot, &branch);
        self.bindings().insert(execution, binding);
        issued
    }

    /// Ends a step: token, state, `F8` counts, and path reservations go (`E2`, `E3`).
    pub fn end_step(&self, execution: &ExecutionId) {
        self.toolbox.clear(execution);
        self.pinned().remove(execution);
        self.registry().end_step(execution);
        self.bindings().remove(execution);
        self.tools.release_reservations(execution);
    }

    /// The step behind a token, with its binding; `None` for an unknown or revoked token.
    /// A missing token or transport error gives no evidence about process exit.
    pub fn endpoint_liveness(
        &self,
        execution: &ExecutionId,
        token: &str,
    ) -> crate::mediated_writes::Liveness {
        crate::mediated_writes::Liveness::pipe(self.still_valid(execution, token), false)
    }
    fn authenticate(&self, token: &str) -> Option<(ExecutionId, StepBinding)> {
        let execution = self.registry().authenticate(token).ok()?;
        let binding = self.bindings().get(&execution).cloned()?;
        Some((execution, binding))
    }

    fn still_valid(&self, execution: &ExecutionId, token: &str) -> bool {
        self.registry().authorize(execution, token).is_ok()
    }
}

fn policy_has_writes(policy: &ExecutorSkyPolicy) -> bool {
    policy.proposal_limit > 0
        || policy.capabilities.iter().any(|cap| {
            matches!(
                cap,
                SkyCapability::ProposeStarsUpsert(_)
                    | SkyCapability::ProposeStarsDelete(_)
                    | SkyCapability::ProposeConstellationEnsure(_)
                    | SkyCapability::ProposeConstellationSetProse(_)
            )
        })
}

/// A sanitized listener event: never a token, never a query (`4-Q4`, `E8`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenerEvent {
    ClosedBeforeHandshake,
    HandshakeRefused,
    HandshakeAccepted {
        execution: String,
    },
    Initialize {
        execution: String,
        requested: Option<String>,
        negotiated: String,
    },
    CallRefused {
        execution: String,
        tool: String,
        code: ToolErrorCode,
    },
    FrameTooLarge {
        execution: String,
    },
    /// A call ran through the core; `ok` is false when the tool answered with an error envelope.
    CallServed {
        execution: String,
        tool: String,
        ok: bool,
    },
    ConnectionClosed {
        execution: String,
    },
}

/// A frame passed `max_frame_bytes`; the connection must close (`3-Q2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTooLarge;

/// Reads one LF-terminated frame of at most `limit` bytes. `Ok(None)` at end of stream;
/// [`FrameTooLarge`] as soon as the frame passes the limit, after reading at most `limit + 1` bytes.
pub async fn read_bounded_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> Result<Option<Vec<u8>>, FrameTooLarge> {
    let mut frame = Vec::new();
    loop {
        let available = match reader.fill_buf().await {
            Ok(bytes) => bytes,
            Err(_) => return Ok(None),
        };
        if available.is_empty() {
            return Ok((!frame.is_empty()).then_some(frame));
        }
        let room = limit + 1 - frame.len();
        let (take, done) = match available.iter().position(|byte| *byte == b'\n') {
            Some(end) if end <= room => (end + 1, true),
            _ => (available.len().min(room), false),
        };
        frame.extend_from_slice(&available[..take]);
        reader.consume(take);
        if done {
            frame.pop();
            if frame.last() == Some(&b'\r') {
                frame.pop();
            }
            if frame.len() > limit {
                return Err(FrameTooLarge);
            }
            return Ok(Some(frame));
        }
        if frame.len() > limit {
            return Err(FrameTooLarge);
        }
    }
}

struct Shared {
    host: Arc<SkyTransportHost>,
    limits: IpcListenerLimits,
    events: Mutex<Vec<ListenerEvent>>,
    active: AtomicUsize,
    sequence: AtomicU64,
}

fn record_listener_event(events: &Mutex<Vec<ListenerEvent>>, event: ListenerEvent) {
    const EVENT_LIMIT: usize = 4_096;
    let mut events = events.lock().unwrap_or_else(PoisonError::into_inner);
    if events.len() == EVENT_LIMIT {
        events.drain(..EVENT_LIMIT / 2);
    }
    events.push(event);
}

impl Shared {
    fn log(&self, event: ListenerEvent) {
        record_listener_event(&self.events, event);
    }
}

/// Serves one connected bridge until it closes, the token dies, or a frame is too large.
pub async fn serve_connection<S>(
    stream: S,
    shared_host: Arc<SkyTransportHost>,
    limits: IpcListenerLimits,
    sequence: u64,
    events: Arc<Mutex<Vec<ListenerEvent>>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let log = |event| record_listener_event(&events, event);
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let handshake = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        read_bounded_frame(&mut reader, HANDSHAKE_MAX_BYTES),
    )
    .await;
    let token = match handshake {
        Ok(Ok(Some(bytes))) => String::from_utf8(bytes).unwrap_or_default(),
        _ => {
            log(ListenerEvent::HandshakeRefused);
            return;
        }
    };
    let Some((execution, binding)) = shared_host.authenticate(&token) else {
        log(ListenerEvent::HandshakeRefused);
        return;
    };
    let label = execution.0.clone();
    log(ListenerEvent::HandshakeAccepted {
        execution: label.clone(),
    });

    let (replies, mut outbox) = mpsc::channel::<Value>(64);
    let writer = tokio::spawn(async move {
        while let Some(reply) = outbox.recv().await {
            let mut line = reply.to_string();
            line.push('\n');
            if write_half.write_all(line.as_bytes()).await.is_err()
                || write_half.flush().await.is_err()
            {
                break;
            }
        }
    });

    let family_semaphores: Arc<Mutex<HashMap<ToolFamilyKey, Arc<Semaphore>>>> = Arc::default();
    let mut session = McpSession::default();
    loop {
        let frame = match read_bounded_frame(&mut reader, limits.max_frame_bytes).await {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(FrameTooLarge) => {
                log(ListenerEvent::FrameTooLarge {
                    execution: label.clone(),
                });
                let _ = replies.send(frame_too_large_reply()).await;
                break;
            }
        };
        let frame = String::from_utf8_lossy(&frame).into_owned();
        match session.handle(&frame, &binding.policy) {
            McpAction::Ignore => {}
            McpAction::Reply(mut reply) => {
                if shared_host.still_valid(&execution, &token)
                    && let Some(list) = reply
                        .pointer_mut("/result/tools")
                        .and_then(Value::as_array_mut)
                {
                    list.extend(shared_host.toolbox.list(&execution));
                }
                if let Some(negotiated) = session.negotiated_version
                    && frame.contains("\"initialize\"")
                {
                    log(ListenerEvent::Initialize {
                        execution: label.clone(),
                        requested: session
                            .requested_version
                            .clone()
                            .map(|version| version.chars().take(32).collect()),
                        negotiated: negotiated.to_owned(),
                    });
                }
                if replies.send(reply).await.is_err() {
                    break;
                }
            }
            McpAction::Call {
                id,
                tool,
                arguments,
            } => {
                if crate::toolbox::bridge::Bridge::recognizes(&tool) {
                    let host = Arc::clone(&shared_host);
                    let execution = execution.clone();
                    let token = token.clone();
                    let replies = replies.clone();
                    let events = Arc::clone(&events);
                    tokio::spawn(async move {
                        let live = || host.still_valid(&execution, &token);
                        let result = if live() {
                            host.toolbox
                                .dispatch(&execution, &tool, &arguments, live)
                                .await
                        } else {
                            Err("invalid_execution")
                        };
                        record_listener_event(
                            &events,
                            ListenerEvent::CallServed {
                                execution: execution.0,
                                tool,
                                ok: result.is_ok(),
                            },
                        );
                        let reply = match result {
                            Ok(value) => call_result(id, &Ok(value)),
                            Err(code) => {
                                serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"content":[{"type":"text","text":code}]}})
                            }
                        };
                        let _ = replies.send(reply).await;
                    });
                    continue;
                }
                let refusal = if !shared_host.still_valid(&execution, &token) {
                    Some(ToolErrorCode::InvalidExecution)
                } else if !is_announced(&binding.policy, &tool) {
                    shared_host
                        .toolbox
                        .record_external_refusal(&execution, &tool);
                    Some(ToolErrorCode::ToolNotGranted)
                } else if limits.max_in_flight_per_connection == 0 {
                    Some(ToolErrorCode::SkyBusy)
                } else {
                    None
                };
                if let Some(code) = refusal {
                    log(ListenerEvent::CallRefused {
                        execution: label.clone(),
                        tool: tool.chars().take(64).collect(),
                        code,
                    });
                    let _ = replies
                        .send(call_result(id, &Err(ToolErrorEnvelope::of(code))))
                        .await;
                    continue;
                }
                let family = ToolFamilyKey(tool_family(&tool, &arguments));
                let semaphore = {
                    let mut map = family_semaphores
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    Arc::clone(map.entry(family).or_insert_with(|| {
                        Arc::new(Semaphore::new(limits.max_in_flight_per_connection))
                    }))
                };
                // Per `N148` and `m4_bridge_queues`, `ToolFamily::Search` preserves immediate
                // `sky_busy` refusal when a connection exceeds `max_in_flight_per_connection`.
                // `ToolFamily::Write` queues up to `limits.queue_timeout_ms` before returning `sky_busy`.
                let wait_timeout_ms = match family.0 {
                    ToolFamily::Search => 0,
                    ToolFamily::Write => limits.queue_timeout_ms,
                };
                let host_for_call = Arc::clone(&shared_host);
                let execution_for_call = execution.clone();
                let token_for_call = token.clone();
                let tools = Arc::clone(shared_host.tools());
                let binding = binding.clone();
                let replies = replies.clone();
                let call_key = format!("{sequence}:{id}");
                let served_events = Arc::clone(&events);
                let served_label = label.clone();
                let served_tool: String = tool.chars().take(64).collect();
                tokio::spawn(async move {
                    let _permit = match semaphore.clone().try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_) if wait_timeout_ms == 0 => {
                            record_listener_event(
                                &served_events,
                                ListenerEvent::CallRefused {
                                    execution: served_label,
                                    tool: served_tool,
                                    code: ToolErrorCode::SkyBusy,
                                },
                            );
                            let _ = replies
                                .send(call_result(
                                    id,
                                    &Err(ToolErrorEnvelope::of(ToolErrorCode::SkyBusy)),
                                ))
                                .await;
                            return;
                        }
                        Err(_) => match tokio::time::timeout(
                            Duration::from_millis(wait_timeout_ms),
                            semaphore.acquire_owned(),
                        )
                        .await
                        {
                            Ok(Ok(permit)) => permit,
                            _ => {
                                record_listener_event(
                                    &served_events,
                                    ListenerEvent::CallRefused {
                                        execution: served_label,
                                        tool: served_tool,
                                        code: ToolErrorCode::SkyBusy,
                                    },
                                );
                                let _ = replies
                                    .send(call_result(
                                        id,
                                        &Err(ToolErrorEnvelope::of(ToolErrorCode::SkyBusy)),
                                    ))
                                    .await;
                                return;
                            }
                        },
                    };
                    if !host_for_call.still_valid(&execution_for_call, &token_for_call) {
                        record_listener_event(
                            &served_events,
                            ListenerEvent::CallRefused {
                                execution: served_label,
                                tool: served_tool,
                                code: ToolErrorCode::InvalidExecution,
                            },
                        );
                        let _ = replies
                            .send(call_result(
                                id,
                                &Err(ToolErrorEnvelope::of(ToolErrorCode::InvalidExecution)),
                            ))
                            .await;
                        return;
                    }
                    let result = tokio::task::spawn_blocking(move || {
                        dispatch_api_tool_call(
                            &tools,
                            &binding.context,
                            &binding.policy,
                            &call_key,
                            &tool,
                            &arguments,
                        )
                    })
                    .await
                    .unwrap_or_else(|_| {
                        Err(ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))
                    });
                    record_listener_event(
                        &served_events,
                        ListenerEvent::CallServed {
                            execution: served_label,
                            tool: served_tool,
                            ok: result.is_ok(),
                        },
                    );
                    let _ = replies.send(call_result(id, &result)).await;
                });
            }
        }
    }
    drop(replies);
    let _ = writer.await;
    log(ListenerEvent::ConnectionClosed { execution: label });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ToolFamilyKey(ToolFamily);

/// A running listener; dropping the handle without [`SkyListener::shutdown`] cancels it too.
pub struct SkyListener {
    pipe_name: String,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
    events: Arc<Mutex<Vec<ListenerEvent>>>,
}

impl std::fmt::Debug for SkyListener {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SkyListener")
            .field("pipe_name", &self.pipe_name)
            .finish_non_exhaustive()
    }
}

impl Drop for SkyListener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl SkyListener {
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    #[cfg(windows)]
    pub(crate) fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }

    /// Recent sanitized events.
    pub fn events(&self) -> Vec<ListenerEvent> {
        let mut all = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        all.extend(
            self.shared
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned(),
        );
        all
    }

    /// Connections currently served.
    pub fn active_connections(&self) -> usize {
        self.shared.active.load(Ordering::SeqCst)
    }

    pub async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }

    /// Starts the listener on a new pipe with a random suffix (`E4`).
    #[cfg(windows)]
    pub fn start(host: Arc<SkyTransportHost>, limits: IpcListenerLimits) -> std::io::Result<Self> {
        let pipe_name = format!(r"\\.\pipe\ikore-sky-{}", uuid::Uuid::new_v4());
        let first = pipe::create_instance(&pipe_name, true)?;
        let cancel = CancellationToken::new();
        let events: Arc<Mutex<Vec<ListenerEvent>>> = Arc::default();
        let shared = Arc::new(Shared {
            host,
            limits,
            events: Mutex::new(Vec::new()),
            active: AtomicUsize::new(0),
            sequence: AtomicU64::new(0),
        });
        let task = tokio::spawn(accept_loop(
            first,
            pipe_name.clone(),
            Arc::clone(&shared),
            Arc::clone(&events),
            cancel.clone(),
        ));
        Ok(Self {
            pipe_name,
            cancel,
            task: Some(task),
            shared,
            events,
        })
    }
}

#[cfg(windows)]
async fn accept_loop(
    mut server: tokio::net::windows::named_pipe::NamedPipeServer,
    pipe_name: String,
    shared: Arc<Shared>,
    events: Arc<Mutex<Vec<ListenerEvent>>>,
    cancel: CancellationToken,
) {
    loop {
        let connected = tokio::select! {
            _ = cancel.cancelled() => return,
            connected = server.connect() => connected,
        };
        let next = match pipe::create_instance(&pipe_name, false) {
            Ok(next) => next,
            Err(_) => return,
        };
        let stream = std::mem::replace(&mut server, next);
        if connected.is_err() {
            continue;
        }
        let active = shared.active.load(Ordering::SeqCst);
        if let IpcConnectionAdmission::ClosedBeforeHandshake =
            admit_ipc_connection(active, &shared.limits)
        {
            shared.log(ListenerEvent::ClosedBeforeHandshake);
            drop(stream);
            continue;
        }
        shared.active.fetch_add(1, Ordering::SeqCst);
        let sequence = shared.sequence.fetch_add(1, Ordering::SeqCst);
        let shared = Arc::clone(&shared);
        let events = Arc::clone(&events);
        tokio::spawn(async move {
            serve_connection(
                stream,
                Arc::clone(&shared.host),
                shared.limits.clone(),
                sequence,
                events,
            )
            .await;
            shared.active.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// The named pipe with a DACL that admits only the current user (`E4`, `ADR-043`).
#[cfg(windows)]
pub mod pipe {
    use std::io;
    use std::ptr;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The SID of the user running the host, as `S-1-5-21-…`.
    pub fn current_user_sid() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: the pseudo-handle of the current process and an out-pointer for the token.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0_u32;
        // SAFETY: a size query with a null buffer.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed) };
        let mut buffer = vec![0_u8; needed as usize];
        // SAFETY: a buffer of the size the first call reported.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        // SAFETY: the token handle opened above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation.
        let user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: the SID inside the TOKEN_USER and an out-pointer the system allocates.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut length = 0;
        // SAFETY: a NUL-terminated wide string returned by the system.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units of the same string.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
        // SAFETY: memory allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(text as HLOCAL) };
        Ok(sid)
    }

    fn wide_to_string(text: *const u16) -> String {
        let mut length = 0;
        // SAFETY: a NUL-terminated wide string returned by the system.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units of the same string.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
    }

    /// The DACL of a live kernel object, as SDDL, to observe what a pipe really admits.
    ///
    /// # Safety
    ///
    /// `handle` must be a live handle of a kernel object for the whole call.
    pub unsafe fn dacl_of(handle: HANDLE) -> io::Result<String> {
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: a live handle and out-pointers the system fills.
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        // SAFETY: GetSecurityInfo returned a valid descriptor.
        let sddl = unsafe { dacl_sddl(descriptor) };
        // SAFETY: memory allocated by GetSecurityInfo.
        unsafe { LocalFree(descriptor as HLOCAL) };
        sddl
    }

    // The caller keeps the descriptor alive for the conversion.
    unsafe fn dacl_sddl(descriptor: PSECURITY_DESCRIPTOR) -> io::Result<String> {
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: the descriptor is live and the system fills the out-pointer.
        let converted = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                ptr::null_mut(),
            )
        };
        if converted == 0 {
            return Err(io::Error::last_os_error());
        }
        let sddl = wide_to_string(text);
        // SAFETY: memory allocated by the conversion.
        unsafe { LocalFree(text as HLOCAL) };
        Ok(sddl)
    }

    /// The SDDL of the pipe: a protected DACL with one ACE, full access for the user.
    pub fn user_only_sddl(sid: &str) -> String {
        format!("D:P(A;;GA;;;{sid})")
    }

    // The caller releases the returned descriptor with LocalFree.
    fn descriptor_from_sddl(sddl: &str) -> io::Result<PSECURITY_DESCRIPTOR> {
        let sddl = wide(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: a valid NUL-terminated SDDL and an out-pointer the system allocates.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(descriptor)
    }

    #[cfg(test)]
    pub(crate) fn canonical_test_dacl(sddl: &str) -> io::Result<String> {
        let descriptor = descriptor_from_sddl(sddl)?;
        // SAFETY: the conversion returned a valid descriptor.
        let sddl = unsafe { dacl_sddl(descriptor) };
        // SAFETY: memory allocated by the conversion.
        unsafe { LocalFree(descriptor as HLOCAL) };
        sddl
    }

    /// Creates one pipe instance with the user-only DACL and remote clients refused.
    pub fn create_instance(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let descriptor = descriptor_from_sddl(&user_only_sddl(&current_user_sid()?))?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: `attributes` points to a valid descriptor that lives until after the call.
        let server = unsafe {
            options.create_with_security_attributes_raw(name, (&raw mut attributes).cast())
        };
        // SAFETY: memory allocated by the conversion above.
        unsafe { LocalFree(descriptor as HLOCAL) };
        server
    }
}
