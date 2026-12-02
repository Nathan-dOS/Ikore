//! Provisional Layer `4.0` host-side IPC listener for the walking skeleton.
//!
//! Active only when `IKORE_SKY_SKELETON=1`. Accepts a single local IPC
//! connection, authenticates one ephemeral 256-bit token by SHA-256 hash,
//! exposes only the `search` (`project` scope) MCP tool backed by
//! `ikore_sky::skeleton`, and writes sanitized JSONL telemetry.
//!
//! Deliberately leaves all slice `4e` host stubs (per-execution tokens, `E4`
//! connection/frame limits, `sky_busy`, SID ACLs) untouched; this module is
//! removed by slice `4e`.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, anyhow};
use chrono::Utc;
use ikore_sky::search::{SearchBudget, SearchRequest, SearchResponse};
use ikore_sky::skeleton::{
    skeleton_project_search, skeleton_search_tool_descriptor, skeleton_tool_result,
    skeleton_validate_request,
};
use ikore_sky::tools::{ToolErrorBody, ToolErrorCode, ToolErrorEnvelope};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// Environment switch gating all Layer `4.0` skeleton wiring (off by default).
pub const SKY_SKELETON_SWITCH: &str = "IKORE_SKY_SKELETON";

/// Default MCP protocol version used when the client omits `protocolVersion` (`4-Q4`).
const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// Returns `true` only when `IKORE_SKY_SKELETON` is set to exactly `"1"`.
pub fn sky_skeleton_switch_on() -> bool {
    std::env::var(SKY_SKELETON_SWITCH).ok().as_deref() == Some("1")
}

/// Configuration for the provisional Layer `4.0` skeleton IPC listener.
#[derive(Debug, Clone)]
pub struct SkeletonListenerConfig {
    pub checkout_root: PathBuf,
    pub log_path: Option<PathBuf>,
    pub query_limit: u32,
}

/// Summary of the single MCP session handled by [`SkeletonListener`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkeletonSessionSummary {
    pub handshake_ok: bool,
    pub tool_calls: usize,
    pub returned_star_ids: Vec<String>,
}

/// Running single-connection Layer `4.0` IPC listener.
pub struct SkeletonListener {
    pipe_name: String,
    token: Zeroizing<String>,
    cancel: CancellationToken,
    summary_rx: Option<mpsc::Receiver<SkeletonSessionSummary>>,
    thread: Option<JoinHandle<()>>,
}

impl SkeletonListener {
    /// Returns the local named pipe (Windows) or Unix socket path.
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Returns the ephemeral 256-bit hex authentication token for env injection.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Waits up to `timeout` for the single client session to finish.
    pub fn wait(mut self, timeout: Duration) -> anyhow::Result<SkeletonSessionSummary> {
        let rx = self
            .summary_rx
            .take()
            .ok_or_else(|| anyhow!("skeleton listener already waited or shut down"))?;
        match rx.recv_timeout(timeout) {
            Ok(summary) => {
                self.join_thread();
                Ok(summary)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.cancel.cancel();
                self.join_thread();
                Err(anyhow!(
                    "skeleton IPC listener timed out after {}s waiting for session completion",
                    timeout.as_secs()
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.join_thread();
                Err(anyhow!(
                    "skeleton IPC listener thread terminated without reporting a summary"
                ))
            }
        }
    }

    /// Signals the listener to stop accepting/reading and returns the session summary.
    pub fn shutdown(mut self) -> anyhow::Result<SkeletonSessionSummary> {
        self.cancel.cancel();
        let summary = self
            .summary_rx
            .take()
            .and_then(|rx| rx.recv_timeout(Duration::from_secs(5)).ok())
            .unwrap_or_default();
        self.join_thread();
        Ok(summary)
    }

    fn join_thread(&mut self) {
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SkeletonListener {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.join_thread();
    }
}

/// Starts the provisional Layer `4.0` IPC listener when `IKORE_SKY_SKELETON=1`.
/// Returns `Ok(None)` when the switch is off so product behavior stays unchanged.
pub fn start_skeleton_listener(
    cfg: SkeletonListenerConfig,
) -> anyhow::Result<Option<SkeletonListener>> {
    start_skeleton_listener_with_switch(cfg, sky_skeleton_switch_on())
}

fn start_skeleton_listener_with_switch(
    cfg: SkeletonListenerConfig,
    switch_on: bool,
) -> anyhow::Result<Option<SkeletonListener>> {
    if !switch_on {
        return Ok(None);
    }

    let token = generate_256bit_hex_token()?;
    let expected_token_sha256: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    let cancel = CancellationToken::new();
    let cancel_worker = cancel.clone();

    let (ready_tx, ready_rx) = mpsc::sync_channel::<anyhow::Result<String>>(1);
    let (summary_tx, summary_rx) = mpsc::sync_channel::<SkeletonSessionSummary>(1);

    let thread = thread::Builder::new()
        .name("sky-skeleton-ipc".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(anyhow!("failed to build tokio runtime: {err}")));
                    return;
                }
            };

            let summary = rt.block_on(async move {
                run_listener_session(cfg, expected_token_sha256, cancel_worker, ready_tx).await
            });
            let _ = summary_tx.send(summary);
        })
        .context("failed to spawn sky-skeleton-ipc thread")?;

    let pipe_name = match ready_rx.recv() {
        Ok(Ok(name)) => name,
        Ok(Err(err)) => {
            let _ = thread.join();
            return Err(err);
        }
        Err(_) => {
            let _ = thread.join();
            return Err(anyhow!(
                "sky-skeleton-ipc thread exited before signaling readiness"
            ));
        }
    };

    Ok(Some(SkeletonListener {
        pipe_name,
        token,
        cancel,
        summary_rx: Some(summary_rx),
        thread: Some(thread),
    }))
}

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

fn generate_256bit_hex_token() -> anyhow::Result<Zeroizing<String>> {
    let mut raw = Zeroizing::new([0_u8; 32]);
    SystemRandom::new()
        .fill(&mut *raw)
        .map_err(|_| anyhow!("SystemRandom failed to generate skeleton MCP token"))?;
    let mut hex = Zeroizing::new(String::with_capacity(64));
    for byte in raw.iter() {
        let _ = write!(&mut *hex, "{byte:02x}");
    }
    Ok(hex)
}

struct JsonlLogger {
    file: Option<File>,
}

impl JsonlLogger {
    fn open(path: Option<&PathBuf>) -> anyhow::Result<Self> {
        let Some(path) = path else {
            return Ok(Self { file: None });
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create log directory {}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("failed to open skeleton listener log {}", path.display()))?;
        Ok(Self { file: Some(file) })
    }

    fn log(&mut self, event: &str, mut payload: serde_json::Map<String, Value>) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let mut record = serde_json::Map::new();
        record.insert("ts".to_owned(), Value::String(Utc::now().to_rfc3339()));
        record.insert("event".to_owned(), Value::String(event.to_owned()));
        record.append(&mut payload);
        if let Ok(line) = serde_json::to_string(&Value::Object(record)) {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

#[cfg(windows)]
async fn run_listener_session(
    cfg: SkeletonListenerConfig,
    expected_token_sha256: [u8; 32],
    cancel: CancellationToken,
    ready_tx: mpsc::SyncSender<anyhow::Result<String>>,
) -> SkeletonSessionSummary {
    use tokio::net::windows::named_pipe::ServerOptions;

    let mut logger = match JsonlLogger::open(cfg.log_path.as_ref()) {
        Ok(logger) => logger,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return SkeletonSessionSummary::default();
        }
    };

    let pipe_name = format!(r"\\.\pipe\ikore-sky-skeleton-{}", uuid::Uuid::new_v4());
    let server = match ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1)
        .create(&pipe_name)
    {
        Ok(server) => server,
        Err(err) => {
            let _ = ready_tx.send(Err(anyhow!(
                "failed to create skeleton named pipe {pipe_name}: {err}"
            )));
            return SkeletonSessionSummary::default();
        }
    };

    let mut listen_fields = serde_json::Map::new();
    listen_fields.insert("pipe".to_owned(), Value::String(pipe_name.clone()));
    logger.log("listening", listen_fields);
    let _ = ready_tx.send(Ok(pipe_name));

    let connected = tokio::select! {
        _ = cancel.cancelled() => return close_summary(&mut logger, SkeletonSessionSummary::default()),
        res = server.connect() => res,
    };
    if connected.is_err() {
        return close_summary(&mut logger, SkeletonSessionSummary::default());
    }

    logger.log("connected", serde_json::Map::new());
    let summary = handle_stream(server, &cfg, &expected_token_sha256, &cancel, &mut logger).await;
    close_summary(&mut logger, summary)
}

#[cfg(unix)]
async fn run_listener_session(
    cfg: SkeletonListenerConfig,
    expected_token_sha256: [u8; 32],
    cancel: CancellationToken,
    ready_tx: mpsc::SyncSender<anyhow::Result<String>>,
) -> SkeletonSessionSummary {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    let mut logger = match JsonlLogger::open(cfg.log_path.as_ref()) {
        Ok(logger) => logger,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return SkeletonSessionSummary::default();
        }
    };

    let dir = match tempfile::Builder::new()
        .prefix("ikore-sky-skeleton-")
        .tempdir()
    {
        Ok(dir) => dir,
        Err(err) => {
            let _ = ready_tx.send(Err(anyhow!("failed to create socket tempdir: {err}")));
            return SkeletonSessionSummary::default();
        }
    };
    if let Err(err) = fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)) {
        let _ = ready_tx.send(Err(anyhow!("failed to chmod socket tempdir 0700: {err}")));
        return SkeletonSessionSummary::default();
    }
    let sock_path = dir.path().join("ipc.sock");
    let sock_str = sock_path.to_string_lossy().into_owned();
    let listener = match UnixListener::bind(&sock_path) {
        Ok(listener) => listener,
        Err(err) => {
            let _ = ready_tx.send(Err(anyhow!(
                "failed to bind skeleton unix socket {sock_str}: {err}"
            )));
            return SkeletonSessionSummary::default();
        }
    };

    let mut listen_fields = serde_json::Map::new();
    listen_fields.insert("pipe".to_owned(), Value::String(sock_str.clone()));
    logger.log("listening", listen_fields);
    let _ = ready_tx.send(Ok(sock_str));

    let accepted = tokio::select! {
        _ = cancel.cancelled() => return close_summary(&mut logger, SkeletonSessionSummary::default()),
        res = listener.accept() => res,
    };
    let Ok((stream, _)) = accepted else {
        return close_summary(&mut logger, SkeletonSessionSummary::default());
    };

    logger.log("connected", serde_json::Map::new());
    let summary = handle_stream(stream, &cfg, &expected_token_sha256, &cancel, &mut logger).await;
    drop(listener);
    drop(dir);
    close_summary(&mut logger, summary)
}

fn close_summary(
    logger: &mut JsonlLogger,
    summary: SkeletonSessionSummary,
) -> SkeletonSessionSummary {
    let mut fields = serde_json::Map::new();
    fields.insert("handshakeOk".to_owned(), Value::Bool(summary.handshake_ok));
    fields.insert(
        "toolCalls".to_owned(),
        Value::Number(serde_json::Number::from(summary.tool_calls)),
    );
    logger.log("closed", fields);
    summary
}

async fn handle_stream<S>(
    stream: S,
    cfg: &SkeletonListenerConfig,
    expected_token_sha256: &[u8; 32],
    cancel: &CancellationToken,
    logger: &mut JsonlLogger,
) -> SkeletonSessionSummary
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (read_half, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let mut summary = SkeletonSessionSummary::default();

    // 1. First LF-delimited line must match the ephemeral 256-bit token by SHA-256 hash.
    let mut first_line = String::new();
    let first_read = tokio::select! {
        _ = cancel.cancelled() => return summary,
        res = reader.read_line(&mut first_line) => res,
    };
    let Ok(bytes_read) = first_read else {
        logger.log("handshake_rejected", serde_json::Map::new());
        return summary;
    };
    if bytes_read == 0 {
        logger.log("handshake_rejected", serde_json::Map::new());
        return summary;
    }

    let candidate = first_line.trim_end_matches(['\r', '\n']);
    let candidate_digest: [u8; 32] = Sha256::digest(candidate.as_bytes()).into();
    if !constant_time_eq_32(expected_token_sha256, &candidate_digest) {
        logger.log("handshake_rejected", serde_json::Map::new());
        return summary;
    }

    summary.handshake_ok = true;
    logger.log("handshake_ok", serde_json::Map::new());

    // 2. Serve JSON-RPC 2.0 MCP frames until EOF or cancellation.
    let mut queries_used: u32 = 0;
    let mut line = String::new();
    loop {
        line.clear();
        let read_res = tokio::select! {
            _ = cancel.cancelled() => break,
            res = reader.read_line(&mut line) => res,
        };
        let Ok(n) = read_res else { break };
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Value>(trimmed) {
            Err(_) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": "Parse error"
                }
            })),
            Ok(msg) => dispatch_jsonrpc(msg, cfg, &mut queries_used, &mut summary, logger),
        };

        if let Some(reply) = response {
            let Ok(mut encoded) = serde_json::to_string(&reply) else {
                break;
            };
            encoded.push('\n');
            if writer.write_all(encoded.as_bytes()).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    }

    summary
}

fn dispatch_jsonrpc(
    msg: Value,
    cfg: &SkeletonListenerConfig,
    queries_used: &mut u32,
    summary: &mut SkeletonSessionSummary,
    logger: &mut JsonlLogger,
) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str);

    let mut req_fields = serde_json::Map::new();
    req_fields.insert(
        "method".to_owned(),
        Value::String(method.unwrap_or("<missing>").to_owned()),
    );
    req_fields.insert("id".to_owned(), id.clone().unwrap_or(Value::Null));
    logger.log("request", req_fields);

    // JSON-RPC notifications omit `id` and receive no response.
    let id = id?;

    let Some(method) = method else {
        return Some(jsonrpc_error(id, -32600, "Invalid Request"));
    };

    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let protocol_version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(DEFAULT_MCP_PROTOCOL_VERSION);
            Some(jsonrpc_result(
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "ikore",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_result(id, json!({}))),
        "tools/list" => Some(jsonrpc_result(
            id,
            json!({
                "tools": [skeleton_search_tool_descriptor()]
            }),
        )),
        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if tool_name != "search" {
                return Some(jsonrpc_error(id, -32602, "Unknown tool"));
            }
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let tool_outcome =
                execute_skeleton_search_call(&arguments, cfg, queries_used, summary, logger);
            Some(jsonrpc_result(id, skeleton_tool_result(&tool_outcome)))
        }
        _ => Some(jsonrpc_error(id, -32601, "Method not found")),
    }
}

fn execute_skeleton_search_call(
    arguments: &Value,
    cfg: &SkeletonListenerConfig,
    queries_used: &mut u32,
    summary: &mut SkeletonSessionSummary,
    logger: &mut JsonlLogger,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    let request: SearchRequest = match serde_json::from_value(arguments.clone()) {
        Ok(req) => req,
        Err(_) => {
            let err = tool_err(ToolErrorCode::InvalidQuery, "Invalid search query.");
            log_tools_call(logger, 0, &[], Some("invalid_query"));
            return Err(err);
        }
    };

    let query_count = request.queries.len();
    if let Err(err) = skeleton_validate_request(&request) {
        log_tools_call(
            logger,
            query_count,
            &[],
            Some(error_code_label(err.error.code)),
        );
        return Err(err);
    }

    let requested = u32::try_from(query_count).unwrap_or(u32::MAX);
    if queries_used.saturating_add(requested) > cfg.query_limit {
        let err = tool_err(ToolErrorCode::BudgetExhausted, "Search budget exhausted.");
        log_tools_call(logger, query_count, &[], Some("budget_exhausted"));
        return Err(err);
    }

    let groups = match skeleton_project_search(&cfg.checkout_root, &request) {
        Ok(groups) => groups,
        Err(err) => {
            log_tools_call(
                logger,
                query_count,
                &[],
                Some(error_code_label(err.error.code)),
            );
            return Err(err);
        }
    };

    *queries_used = queries_used.saturating_add(requested);
    summary.tool_calls += 1;

    let mut call_star_ids = Vec::new();
    for group in &groups {
        for star in &group.stars {
            call_star_ids.push(star.id.0.clone());
            summary.returned_star_ids.push(star.id.0.clone());
        }
    }
    log_tools_call(logger, query_count, &call_star_ids, None);

    Ok(SearchResponse {
        results: groups,
        budget: SearchBudget {
            used: *queries_used,
            limit: cfg.query_limit,
        },
        degraded: None,
        warning: None,
    })
}

fn log_tools_call(
    logger: &mut JsonlLogger,
    queries: usize,
    star_ids: &[String],
    error: Option<&str>,
) {
    let mut fields = serde_json::Map::new();
    fields.insert(
        "queries".to_owned(),
        Value::Number(serde_json::Number::from(queries)),
    );
    fields.insert(
        "starIds".to_owned(),
        Value::Array(star_ids.iter().cloned().map(Value::String).collect()),
    );
    if let Some(code) = error {
        fields.insert("error".to_owned(), Value::String(code.to_owned()));
    }
    logger.log("tools_call", fields);
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_err(code: ToolErrorCode, message: &str) -> ToolErrorEnvelope {
    ToolErrorEnvelope {
        error: ToolErrorBody {
            code,
            message: message.to_owned(),
        },
    }
}

fn error_code_label(code: ToolErrorCode) -> &'static str {
    match code {
        ToolErrorCode::InvalidQuery => "invalid_query",
        ToolErrorCode::ContextUnavailable => "context_unavailable",
        ToolErrorCode::TypeNotGranted => "type_not_granted",
        ToolErrorCode::ToolNotGranted => "tool_not_granted",
        ToolErrorCode::KindNotGranted => "kind_not_granted",
        ToolErrorCode::BudgetExhausted => "budget_exhausted",
        ToolErrorCode::SkyBusy => "sky_busy",
        ToolErrorCode::UnknownStar => "unknown_star",
        ToolErrorCode::RetiredStar => "retired_star",
        ToolErrorCode::StarConflict => "star_conflict",
        ToolErrorCode::UnknownConstellation => "unknown_constellation",
        ToolErrorCode::ConstellationConflict => "constellation_conflict",
        ToolErrorCode::SectionConflict => "section_conflict",
        ToolErrorCode::InvalidProposal => "invalid_proposal",
        ToolErrorCode::ProposalLimitExceeded => "proposal_limit_exceeded",
        ToolErrorCode::InvalidExecution => "invalid_execution",
        ToolErrorCode::TransportUnavailable => "transport_unavailable",
        ToolErrorCode::UnsupportedObservatoryFormat => "unsupported_observatory_format",
        ToolErrorCode::IndexUnavailable => "index_unavailable",
        ToolErrorCode::FrameTooLarge => "frame_too_large",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use ikore_sky::search::SearchResponse;
    use ikore_sky::tools::{ToolErrorCode, ToolErrorEnvelope};
    use serde_json::{Value, json};
    use tempfile::tempdir;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::{SkeletonListenerConfig, start_skeleton_listener_with_switch};

    fn seed_fixture_checkout(root: &Path) {
        let obs = root.join("observatory/billing");
        fs::create_dir_all(&obs).expect("create observatory dir");
        fs::write(root.join("observatory/sky.toml"), "format_version = 1\n")
            .expect("write manifest");
        fs::write(
            obs.join("order.md"),
            "---\n\
             type: component\n\
             id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n\
             title: Order billing\n\
             region: src/billing\n\
             ---\n\
             ## Purpose\n\n\
             Order billing calculates totals.\n\n\
             ## Stars\n\n\
             > [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B \u{00b7} behavior\n\
             > Shipping is added to the item subtotal when calculating an order total.\n\
             > coordinates: `src/billing/order.py` \u{00b7} symbol: `billing.order.Order.total` \u{00b7} fp: `return subtotal + shipping`\n",
        )
        .expect("write constellation");
    }

    #[cfg(windows)]
    async fn connect_client(pipe: &str) -> tokio::net::windows::named_pipe::NamedPipeClient {
        use tokio::net::windows::named_pipe::ClientOptions;
        ClientOptions::new()
            .open(pipe)
            .expect("connect to skeleton named pipe")
    }

    #[cfg(unix)]
    async fn connect_client(pipe: &str) -> tokio::net::UnixStream {
        tokio::net::UnixStream::connect(pipe)
            .await
            .expect("connect to skeleton unix socket")
    }

    #[test]
    fn skeleton_listener_returns_none_when_switch_is_off() {
        let dir = tempdir().expect("tempdir");
        let cfg = SkeletonListenerConfig {
            checkout_root: dir.path().to_path_buf(),
            log_path: None,
            query_limit: 5,
        };
        let started = start_skeleton_listener_with_switch(cfg, false).expect("switch off ok");
        assert!(started.is_none());
    }

    #[test]
    fn skeleton_listener_rejects_wrong_handshake_token_without_logging_secret() {
        let dir = tempdir().expect("tempdir");
        seed_fixture_checkout(dir.path());
        let log_path = dir.path().join("listener.jsonl");

        let listener = start_skeleton_listener_with_switch(
            SkeletonListenerConfig {
                checkout_root: dir.path().to_path_buf(),
                log_path: Some(log_path.clone()),
                query_limit: 5,
            },
            true,
        )
        .expect("start listener")
        .expect("listener active");

        let pipe = listener.pipe_name().to_owned();
        let real_token = listener.token().to_owned();
        let wrong_token = "WRONG_SECRET_HANDSHAKE_TOKEN_9999";

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("client runtime");
        rt.block_on(async move {
            let mut client = connect_client(&pipe).await;
            client
                .write_all(format!("{wrong_token}\n").as_bytes())
                .await
                .expect("write wrong token");
            client.flush().await.expect("flush");
            let mut reader = BufReader::new(client);
            let mut buf = String::new();
            let n = reader.read_line(&mut buf).await.unwrap_or(0);
            assert_eq!(n, 0, "rejected handshake must close connection");
        });
        drop(rt);

        let summary = listener.wait(Duration::from_secs(5)).expect("wait summary");
        assert!(!summary.handshake_ok);
        assert_eq!(summary.tool_calls, 0);
        assert!(summary.returned_star_ids.is_empty());

        let log_text = fs::read_to_string(&log_path).expect("read listener log");
        assert!(log_text.contains("\"handshake_rejected\""));
        assert!(!log_text.contains(&real_token));
        assert!(!log_text.contains(wrong_token));
    }

    #[test]
    fn skeleton_listener_handles_initialize_list_and_search_with_budget_and_sanitized_log() {
        let dir = tempdir().expect("tempdir");
        seed_fixture_checkout(dir.path());
        let log_path = dir.path().join("listener.jsonl");

        let listener = start_skeleton_listener_with_switch(
            SkeletonListenerConfig {
                checkout_root: dir.path().to_path_buf(),
                log_path: Some(log_path.clone()),
                query_limit: 1,
            },
            true,
        )
        .expect("start listener")
        .expect("listener active");

        let pipe = listener.pipe_name().to_owned();
        let token = listener.token().to_owned();
        let client_token = token.clone();
        let secret_query = "how shipping is added SECRET_QUERY_PHRASE";

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("client runtime");
        rt.block_on(async move {
            let stream = connect_client(&pipe).await;
            let (read_half, mut writer) = tokio::io::split(stream);
            let mut reader = BufReader::new(read_half);

            writer
                .write_all(format!("{client_token}\n").as_bytes())
                .await
                .expect("send handshake");
            writer.flush().await.expect("flush handshake");

            // 1. initialize
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "initialize",
                            "params": { "protocolVersion": "2025-03-26" }
                        })
                    )
                    .as_bytes(),
                )
                .await
                .expect("write initialize");
            writer.flush().await.expect("flush");
            let mut resp_line = String::new();
            reader.read_line(&mut resp_line).await.expect("read init");
            let init_resp: Value = serde_json::from_str(&resp_line).expect("parse init");
            assert_eq!(init_resp["id"], 1);
            assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
            assert_eq!(init_resp["result"]["serverInfo"]["name"], "ikore");

            // 2. notification (must not elicit a reply)
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/initialized"
                        })
                    )
                    .as_bytes(),
                )
                .await
                .expect("write notification");

            // 3. tools/list
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "tools/list",
                            "params": {}
                        })
                    )
                    .as_bytes(),
                )
                .await
                .expect("write tools/list");
            writer.flush().await.expect("flush");
            resp_line.clear();
            reader.read_line(&mut resp_line).await.expect("read list");
            let list_resp: Value = serde_json::from_str(&resp_line).expect("parse list");
            assert_eq!(list_resp["id"], 2);
            let tools = list_resp["result"]["tools"]
                .as_array()
                .expect("tools array");
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["name"], "search");

            // 4. tools/call search (within budget 1/1)
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "tools/call",
                            "params": {
                                "name": "search",
                                "arguments": {
                                    "queries": [{ "type": "project", "query": secret_query }]
                                }
                            }
                        })
                    )
                    .as_bytes(),
                )
                .await
                .expect("write tools/call");
            writer.flush().await.expect("flush");
            resp_line.clear();
            reader.read_line(&mut resp_line).await.expect("read call");
            let call_resp: Value = serde_json::from_str(&resp_line).expect("parse call");
            assert_eq!(call_resp["id"], 3);
            assert_eq!(call_resp["result"]["isError"], false);
            let payload_text = call_resp["result"]["content"][0]["text"]
                .as_str()
                .expect("text content");
            let search_resp: SearchResponse =
                serde_json::from_str(payload_text).expect("decode SearchResponse");
            assert_eq!(search_resp.budget.used, 1);
            assert_eq!(search_resp.budget.limit, 1);
            assert_eq!(
                search_resp.results[0].stars[0].id.0,
                "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"
            );

            // 5. second search call exceeds budget=1 -> budget_exhausted
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 4,
                            "method": "tools/call",
                            "params": {
                                "name": "search",
                                "arguments": {
                                    "queries": [{ "type": "project", "query": "shipping" }]
                                }
                            }
                        })
                    )
                    .as_bytes(),
                )
                .await
                .expect("write second call");
            writer.flush().await.expect("flush");
            resp_line.clear();
            reader.read_line(&mut resp_line).await.expect("read budget");
            let budget_resp: Value = serde_json::from_str(&resp_line).expect("parse budget");
            assert_eq!(budget_resp["result"]["isError"], true);
            let err_env: ToolErrorEnvelope = serde_json::from_str(
                budget_resp["result"]["content"][0]["text"]
                    .as_str()
                    .expect("error text"),
            )
            .expect("decode ToolErrorEnvelope");
            assert_eq!(err_env.error.code, ToolErrorCode::BudgetExhausted);
        });
        drop(rt);

        let summary = listener.wait(Duration::from_secs(5)).expect("wait summary");
        assert!(summary.handshake_ok);
        assert_eq!(summary.tool_calls, 1);
        assert_eq!(
            summary.returned_star_ids,
            vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()]
        );

        let log_text = fs::read_to_string(&log_path).expect("read listener log");
        assert!(log_text.contains("\"handshake_ok\""));
        assert!(log_text.contains("\"tools_call\""));
        assert!(log_text.contains("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"));
        assert!(!log_text.contains(&token));
        assert!(!log_text.contains(secret_query));
        assert!(!log_text.contains("SECRET_QUERY_PHRASE"));
    }
}
