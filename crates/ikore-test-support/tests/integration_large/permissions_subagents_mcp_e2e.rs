//! Integration & boundary E2E tests for Feature 28 Sublayer 2C (`I30`, `I33`, `I34`, `I35`):
//! - 15 simultaneous Sky MCP searches overlapping in parallel up to `SearchPool::max_concurrent()` (zero wall-clock assertions)
//! - Hung external MCP servers hitting the external process ceiling without affecting Sky searches
//! - Versioned `claude/2.1.325/subagent.jsonl` fixture running through real `cli_fixture` + `ClaudeAdapter` + `TerminalService`:
//!   stops with `SUBAGENT_FORBIDDEN_MESSAGE` by default, continues and persists `(name, task, started_at, finished_at)` when enabled
//! - Real MCP bridge permission refusal returning `"refused: outside permission"`, continuing execution,
//!   recording history, deduplicating 100 alerts, and applying `"Add to the agent's permission"` on the next run
//! - `"done"` 1-line summary artifact never altering a `running` pulsation's status

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use ikore_contracts::pipeline_file::AgentPermissionsV1;
use ikore_contracts::stages::PulsationStage;
use ikore_contracts::{AgentExecutionTarget, AgentRole};
use ikore_core::host::permissions::{
    PermissionGrantActor, PermissionOverrideKind, REFUSED_OUTSIDE_PERMISSION_REPLY,
};
use ikore_core::llm::{
    Clock, CredentialStore, DispatchPolicy, ExecutionId as LlmExecutionId, GenerationId,
    JitterSource, LlmError, LlmEventEnvelope, LlmEventSink, LlmRequest, ResponseFormat,
};
use ikore_core::mcp::pool::{
    ConnectedMcpProcess, ExternalMcpPool, ExternalMcpPoolError, ExternalMcpServerConfig,
};
use ikore_core::mediated_writes::Actor;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::sky_host::listener::{
    ListenerEvent, SkyTransportHost, StepBinding, default_listener_limits, serve_connection,
};
use ikore_core::terminals::{
    AgentExecutionMode, CliBackend, CliModelSelectionSource, SUBAGENT_FORBIDDEN_MESSAGE,
    TerminalError, TerminalEventEnvelope, TerminalEventKind, TerminalEventSink, TerminalService,
    ThinkingLevel, UpdateCliAgentConfigRequest,
};
use ikore_core::toolbox::bridge::Grant;
use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, ProjectSkySetup, SearchPool, SkyCapability, SkyToolHost,
    StepRegistration,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}

struct NullSink;
impl LlmEventSink for NullSink {
    fn emit(&self, _envelope: &LlmEventEnvelope) {}
}

struct NullEmbed;
impl ikore_core::embedding_service::EmbeddingGateway for NullEmbed {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> ikore_core::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}

struct NullCreds;
impl CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, LlmError> {
        Ok(false)
    }
}

fn setup_service(root: &Path) -> (PersistenceService, String, PathBuf) {
    let repo = root.join("repo");
    fs::create_dir_all(repo.join("observatory")).expect("create repo + observatory");
    let service = PersistenceService::initialize_with_dependencies(
        root,
        Arc::new(NullSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbed),
        Arc::new(FixedClock),
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .expect("initialize service");
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: repo.to_string_lossy().into_owned(),
            name: Some("F28-2C E2E".into()),
        })
        .expect("create project")
        .project
        .id;
    (service, project, repo)
}

#[derive(Default)]
struct CollectTerminalSink(Mutex<Vec<TerminalEventEnvelope>>);

impl TerminalEventSink for CollectTerminalSink {
    fn emit(&self, envelope: &TerminalEventEnvelope) {
        self.0.lock().expect("sink lock").push(envelope.clone());
    }
}

fn cli_fixture_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cli_fixture"))
}

fn fixture_file(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("cli")
        .join(rel)
}

async fn send_mcp_frames(host: Arc<SkyTransportHost>, token: &str, frames: &[Value]) -> Vec<Value> {
    let (client, server) = tokio::io::duplex(4 * 1024 * 1024);
    let events: Arc<Mutex<Vec<ListenerEvent>>> = Arc::default();
    let served = tokio::spawn(serve_connection(
        server,
        host,
        default_listener_limits(),
        1,
        events,
    ));
    let (read_half, mut write_half) = tokio::io::split(client);
    let mut payload = format!("{token}\n");
    for frame in frames {
        payload.push_str(&frame.to_string());
        payload.push('\n');
    }
    write_half
        .write_all(payload.as_bytes())
        .await
        .expect("write frames");
    write_half.shutdown().await.expect("shutdown write half");
    let mut lines = BufReader::new(read_half).lines();
    let mut replies = Vec::new();
    while let Ok(Some(line)) = lines.next_line().await {
        replies.push(serde_json::from_str(&line).expect("json reply"));
    }
    served.await.expect("serve_connection finished");
    replies
}

/// Proves `I30`: 15 simultaneous Sky MCP searches run in parallel across the real `SearchPool`
/// without serialization, verified deterministically via barrier overlap (zero wall-clock assertions).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn fifteen_simultaneous_sky_mcp_searches_run_in_parallel_without_serialization() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("observatory")).expect("observatory");
    let index_dir = dir.path().join("sky-index");

    let mut tools = SkyToolHost::new();
    let pool_size = tools.pool().max_concurrent();
    assert!(
        pool_size >= 2,
        "SearchPool::for_this_machine() must allow at least 2 concurrent searches, got {pool_size}"
    );

    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_observed = Arc::new(AtomicUsize::new(0));
    let first_wave_counter = Arc::new(AtomicUsize::new(0));
    let overlap_barrier = Arc::new(Barrier::new(pool_size));

    let in_flight_cb = Arc::clone(&in_flight);
    let max_observed_cb = Arc::clone(&max_observed);
    let wave_cb = Arc::clone(&first_wave_counter);
    let barrier_cb = Arc::clone(&overlap_barrier);
    tools.set_pool_observer(Arc::new(move |_| {
        let now_active = in_flight_cb.fetch_add(1, Ordering::SeqCst) + 1;
        let mut prev = max_observed_cb.load(Ordering::SeqCst);
        while now_active > prev {
            match max_observed_cb.compare_exchange_weak(
                prev,
                now_active,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
        // First `pool_size` searches synchronize on the barrier: this can only pass if all
        // `pool_size` searches truly hold pool slots simultaneously (no global serialization lock).
        if wave_cb.fetch_add(1, Ordering::SeqCst) < pool_size {
            barrier_cb.wait();
        }
        in_flight_cb.fetch_sub(1, Ordering::SeqCst);
    }));

    tools
        .attach_project(ProjectSkySetup {
            project_id: "proj-par".into(),
            checkout_root: repo,
            index_data_dir: index_dir,
            branch_ref: "main".into(),
            head_oid: "head-par".into(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach project");

    let host = SkyTransportHost::new(Arc::new(tools));
    let mut handles = Vec::with_capacity(15);
    for idx in 0..15 {
        let exec_id = format!("exec-search-{idx}");
        let issued = host
            .open_step(
                StepRegistration::own_project(ExecutionId(exec_id.clone()), "proj-par", 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: "proj-par".into(),
                        branch_ref: "main".into(),
                        head_oid: "head-par".into(),
                        execution_id: exec_id,
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "cli".into(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .expect("open step");
        let host_clone = Arc::clone(&host);
        let token = issued.plaintext_token;
        handles.push(tokio::spawn(async move {
            let replies = send_mcp_frames(
                host_clone,
                &token,
                &[json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "search",
                        "arguments": {"queries": [{"type": "path", "path": format!("src/mod_{idx}")}]}
                    }
                })],
            )
            .await;
            assert_eq!(replies.len(), 1);
            assert_ne!(
                replies[0]["result"]["isError"], true,
                "search {idx} must succeed: {:?}",
                replies[0]
            );
        }));
    }

    for handle in handles {
        handle.await.expect("search task finished");
    }
    let observed = max_observed.load(Ordering::SeqCst);
    assert!(
        observed > 1 && observed >= pool_size,
        "expected true parallel overlap reaching pool size ({pool_size}), observed {observed}"
    );
}

/// Boundary proof (`I30`): a hung external MCP server exhausts the external MCP process limit
/// without blocking or failing Sky MCP searches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hung_external_mcp_server_hits_process_cap_without_affecting_sky_searches() {
    struct HungReader {
        rx: std::sync::mpsc::Receiver<Vec<u8>>,
        buf: Vec<u8>,
        pos: usize,
    }
    impl Read for HungReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            while self.pos >= self.buf.len() {
                match self.rx.recv() {
                    Ok(bytes) => {
                        self.buf = bytes;
                        self.pos = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let n = (self.buf.len() - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    struct InitOnlyWriter {
        tx: std::sync::mpsc::Sender<Vec<u8>>,
        replied_init: bool,
    }
    impl Write for InitOnlyWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            // Answer ONLY `initialize`, then hang silently on every `tools/call`.
            if !self.replied_init
                && let Ok(text) = std::str::from_utf8(data)
                && text.contains("\"initialize\"")
            {
                self.replied_init = true;
                let _ = self.tx.send(
                    b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{}}}\n"
                        .to_vec(),
                );
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let pool = ExternalMcpPool::with_connector(
        2,
        Duration::from_secs(2),
        Arc::new(|_| {
            let (tx, rx) = std::sync::mpsc::channel();
            Ok(ConnectedMcpProcess {
                reader: Box::new(HungReader {
                    rx,
                    buf: Vec::new(),
                    pos: 0,
                }),
                writer: Box::new(InitOnlyWriter {
                    tx,
                    replied_init: false,
                }),
                child: None,
            })
        }),
    );

    let cfg = ExternalMcpServerConfig {
        id: "hung-ext".into(),
        name: "Hung External".into(),
        command: "fake-hung".into(),
        args: vec![],
        env_var_refs: vec![],
        active_by_default: false,
    };

    // Exhaust the external MCP cap (`max_processes = 2`) with hung servers.
    let s1 = pool.open_session("proj-a", "agent-1", &cfg).expect("s1");
    let s2 = pool.open_session("proj-b", "agent-2", &cfg).expect("s2");
    assert_eq!(
        pool.open_session("proj-c", "agent-3", &cfg).err(),
        Some(ExternalMcpPoolError::ProcessLimitReached { limit: 2 })
    );

    // Start a hung tool call on `s1` (short timeout) while running a Sky search simultaneously.
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("observatory")).expect("observatory");
    let mut tools = SkyToolHost::new();
    tools.set_search_pool(SearchPool::new(2, Duration::from_secs(2)));
    tools
        .attach_project(ProjectSkySetup {
            project_id: "proj-a".into(),
            checkout_root: repo,
            index_data_dir: dir.path().join("sky-index"),
            branch_ref: "main".into(),
            head_oid: "head-a".into(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach project");
    let host = SkyTransportHost::new(Arc::new(tools));
    let token = host
        .open_step(
            StepRegistration::own_project(ExecutionId("exec-sky".into()), "proj-a", 5, 0),
            StepBinding {
                context: HostSearchContext {
                    project_id: "proj-a".into(),
                    branch_ref: "main".into(),
                    head_oid: "head-a".into(),
                    execution_id: "exec-sky".into(),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                },
                policy: ExecutorSkyPolicy {
                    executor_id: "cli".into(),
                    host_context_only: false,
                    capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
                    query_limit: 5,
                    proposal_limit: 0,
                },
            },
        )
        .expect("open step")
        .plaintext_token;

    let sky_frames = [json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "search", "arguments": {"queries": [{"type": "path", "path": "src"}]}}
    })];
    let (ext_res, sky_replies) = tokio::join!(
        s1.call_tool("hang_forever", json!({}), Duration::from_millis(60)),
        send_mcp_frames(Arc::clone(&host), &token, &sky_frames)
    );
    assert_eq!(ext_res, Err(ExternalMcpPoolError::Timeout));
    assert_eq!(sky_replies.len(), 1);
    assert_ne!(
        sky_replies[0]["result"]["isError"], true,
        "Sky search must succeed unaffected by hung external MCP servers"
    );

    drop((s1, s2));
}

/// Proves `I35` end-to-end (Lesson 5): real versioned `claude/2.1.325/subagent.jsonl` fixture
/// executed through `cli_fixture` + `ClaudeAdapter` + `TerminalService` + real SQLite DB.
/// - Default (`allow_cli_subagents == false`): stops execution with `SUBAGENT_FORBIDDEN_MESSAGE`.
/// - Opt-in (`allow_cli_subagents == true`): continues, emits warning, records `(name, task, started_at, finished_at)`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_subagent_fixture_stops_by_default_and_records_subagent_when_allowed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (service, project, _repo) = setup_service(dir.path());
    let bin_dir = dir.path().join("fake-bin");
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    let claude_bin = bin_dir.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    fs::copy(cli_fixture_binary(), &claude_bin).expect("copy cli_fixture as claude");
    fs::write(bin_dir.join("claude.fixture-state"), "stream_replay").expect("write fixture state");
    fs::copy(
        fixture_file("claude/2.1.325/subagent.jsonl"),
        bin_dir.join("claude.fixture-stream.jsonl"),
    )
    .expect("copy subagent.jsonl fixture");

    // Isolate PATH strictly to our fixture directory so discovery never probes real CLIs.
    // SAFETY: Each nextest integration test runs in an isolated OS process before spawning CLIs.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths([&bin_dir]).expect("join PATH"));
    }

    let sink = Arc::new(CollectTerminalSink::default());
    let terminals = Arc::new(
        TerminalService::new(
            service.database_path(),
            tokio::runtime::Handle::current(),
            Arc::clone(&sink) as Arc<dyn TerminalEventSink>,
        )
        .expect("init TerminalService"),
    );
    let _ = terminals.refresh_discovery().await;
    terminals
        .repository()
        .ensure_project_configs(&project, false)
        .expect("ensure project configs");
    let current = terminals
        .repository()
        .get_config(&project, AgentRole::BackendAgent)
        .expect("get backend agent config");
    terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: project.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Claude,
            model: Some("claude-sonnet-4-6".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .expect("configure claude fixture");

    let make_request = |exec_id: &str, allow_cli_subagents: bool| LlmRequest {
        execution_id: LlmExecutionId(exec_id.into()),
        generation_id: GenerationId(format!("gen-{exec_id}")),
        project_id: project.clone(),
        pulsation_id: None,
        job_id: None,
        agent_run_id: None,
        job_chain: "f28-2c".into(),
        target: AgentExecutionTarget::canonical(AgentRole::BackendAgent),
        stage: "Code".into(),
        system_prompt: "You are Code.".into(),
        user_prompt: "Implement feature.".into(),
        response_format: ResponseFormat::Text,
        max_output_tokens: 1024,
        temperature: 0.0,
        deadline: Instant::now() + Duration::from_secs(30),
        stream: true,
        legacy_provider: "claude".into(),
        legacy_model: "claude-sonnet-4-6".into(),
        dispatch: DispatchPolicy {
            allow_cli_subagents,
            ..Default::default()
        },
    };

    // 1. Default (`allow_cli_subagents == false`): must stop with exact forbidden message.
    let cancel = CancellationToken::new();
    let denied = terminals
        .execute_llm_request(&make_request("exec-subagent-deny", false), &cancel)
        .await
        .expect_err("subagent creation must stop execution when forbidden");
    assert!(
        matches!(denied, TerminalError::SubagentForbidden { .. }),
        "expected SubagentForbidden, got {denied:?}"
    );
    assert_eq!(denied.code(), "cli_subagent_forbidden");
    assert!(
        denied.to_string().contains(SUBAGENT_FORBIDDEN_MESSAGE),
        "error message must match I35 alarm: {denied}"
    );

    // 2. Opt-in (`allow_cli_subagents == true`): must succeed and record subagent metadata.
    let completion = terminals
        .execute_llm_request(&make_request("exec-subagent-allow", true), &cancel)
        .await
        .expect("allowed subagent must succeed")
        .expect("CLI completion present");
    assert!(
        !completion.subagent_runs.is_empty(),
        "subagent runs must be captured on CliCompletion"
    );
    assert_eq!(completion.subagent_runs[0].name, "Explore");
    assert!(
        completion.subagent_runs[0].task.contains("auth"),
        "expected task summary from fixture, got {:?}",
        completion.subagent_runs[0]
    );
    assert!(!completion.subagent_runs[0].started_at.is_empty());
    assert!(
        completion.subagent_runs[0].finished_at.is_some(),
        "finished_at must be populated when subagent finishes"
    );
    let emitted = sink.0.lock().expect("sink").clone();
    assert!(
        emitted.iter().any(|ev| {
            ev.event.kind == TerminalEventKind::Error
                && ev.event.content.contains(SUBAGENT_FORBIDDEN_MESSAGE)
        }),
        "forbidden run must emit SUBAGENT_FORBIDDEN_MESSAGE error event"
    );
    assert!(
        emitted.iter().any(|ev| {
            ev.event.kind == TerminalEventKind::Warning
                && ev.event.content.contains("requested, not guaranteed")
        }),
        "allowed run must emit requested-not-guaranteed warning event"
    );

    // Persist into `cli_subagent_events` and verify round-trip query.
    let saved = service
        .record_completion_subagent_runs(
            "exec-subagent-allow",
            Some(&completion.terminal_run_id),
            completion.backend,
            "code",
            true,
            &completion.subagent_runs,
        )
        .expect("persist subagent runs");
    assert_eq!(saved.len(), completion.subagent_runs.len());
    let queried = service
        .list_cli_subagent_events("exec-subagent-allow")
        .expect("list subagent events");
    assert_eq!(queried.len(), 1);
    assert_eq!(queried[0].subagent_name, "Explore");
    assert!(queried[0].allowed);
    assert!(queried[0].finished_at.is_some());
}

/// Proves `I33` over the real MCP bridge (`serve_connection` + `Bridge::dispatch` + `PersistenceService`):
/// out-of-permission call returns `"refused: outside permission"`, execution continues and serves
/// permitted calls, history records `"The app refused <action> for agent <agent>"`, 100 repeats
/// produce 1 alert (`count == 100`), and adding the permission takes effect on the next execution.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_refusal_continues_execution_deduplicates_alerts_and_applies_override_next_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (service, project, repo) = setup_service(dir.path());
    fs::create_dir_all(repo.join("src")).expect("src");
    fs::create_dir_all(repo.join("secrets_dir")).expect("secrets_dir");
    fs::write(repo.join("src/app.rs"), "fn main() {}").expect("write app.rs");
    fs::write(repo.join("secrets_dir/notes.txt"), "internal").expect("write notes.txt");

    let host = SkyTransportHost::new(Arc::new(SkyToolHost::new()));
    let open = |exec_id: &str, perms: &AgentPermissionsV1| {
        let issued = host
            .open_step(
                StepRegistration::own_project(ExecutionId(exec_id.into()), &project, 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project.clone(),
                        branch_ref: "main".into(),
                        head_oid: "head-1".into(),
                        execution_id: exec_id.into(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "cli".into(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .expect("open step");
        let grant = Grant::new(service.clone(), &project, perms, None)
            .with_writer(Actor::agent(exec_id, "code", "Code", "1"));
        assert!(host.grant_tools(&issued.plaintext_token, grant));
        issued.plaintext_token
    };

    let mut base = AgentPermissionsV1::default();
    base.read_files.folders.push("src".into());
    let token_1 = open("exec-refusal-1", &base);

    // Send 100 refused calls + 1 permitted call in the SAME MCP session -> execution stays alive!
    let mut frames = Vec::with_capacity(101);
    for idx in 1..=100 {
        frames.push(json!({
            "jsonrpc": "2.0",
            "id": idx,
            "method": "tools/call",
            "params": {"name": "read_file", "arguments": {"path": "secrets_dir/notes.txt"}}
        }));
    }
    frames.push(json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "tools/call",
        "params": {"name": "read_file", "arguments": {"path": "src/app.rs"}}
    }));

    let replies = send_mcp_frames(Arc::clone(&host), &token_1, &frames).await;
    assert_eq!(replies.len(), 101);
    let refused_reply = replies.iter().find(|r| r["id"] == 1).expect("reply 1");
    assert_eq!(refused_reply["result"]["isError"], true);
    assert_eq!(
        refused_reply["result"]["content"][0]["text"],
        REFUSED_OUTSIDE_PERMISSION_REPLY
    );
    let permitted_reply = replies.iter().find(|r| r["id"] == 101).expect("reply 101");
    assert_ne!(
        permitted_reply["result"]["isError"], true,
        "permitted call after 100 refusals must still succeed"
    );
    assert!(permitted_reply.to_string().contains("fn main() {}"));

    let alerts = service.list_permission_refusal_alerts("exec-refusal-1");
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].count, 100);
    let history = service
        .list_permission_refusal_history("exec-refusal-1")
        .expect("history");
    assert_eq!(history.len(), 100);
    assert_eq!(
        history[0].display_text,
        "The app refused read_file(secrets_dir/notes.txt) for agent Code"
    );

    // Ending step clears active alerts (no ghost alerts, Lesson 8).
    host.end_step(&ExecutionId("exec-refusal-1".into()));
    assert!(
        service
            .list_permission_refusal_alerts("exec-refusal-1")
            .is_empty()
    );

    // Developer adds the folder permission -> next execution succeeds!
    service
        .apply_permission_override(
            &PermissionGrantActor::Developer,
            &project,
            "code",
            PermissionOverrideKind::ReadFolder,
            "secrets_dir",
        )
        .expect("developer override");
    let effective = service
        .resolve_effective_agent_permissions(&project, "code", &base)
        .expect("resolve");
    let token_2 = open("exec-refusal-2", &effective);
    let replies_2 = send_mcp_frames(
        Arc::clone(&host),
        &token_2,
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "read_file", "arguments": {"path": "secrets_dir/notes.txt"}}
        })],
    )
    .await;
    assert_eq!(replies_2.len(), 1);
    assert_ne!(replies_2[0]["result"]["isError"], true);
    assert!(replies_2[0].to_string().contains("internal"));
}

/// Proves `I34`: an agent summary claiming `"done"` while the execution is `running`
/// updates `last_summary` and NEVER alters the execution's host-owned status.
#[test]
fn agent_summary_done_never_mutates_running_pulsation_status() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (service, project, _repo) = setup_service(dir.path());
    let now = Utc::now().to_rfc3339();
    let conn = rusqlite::Connection::open(service.database_path()).expect("open db");
    conn.execute(
        "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at)
         VALUES ('pulse-running-1', ?1, 'Login feature', ?2, 'running', ?3, ?3)",
        rusqlite::params![project, PulsationStage::Code.as_db_value(), now],
    )
    .expect("seed running pulsation");

    let record = service
        .record_agent_summary(
            "pulse-running-1",
            "code",
            "Code",
            r#"{"action":"done","where":"login.rs","nextStep":"done"}"#,
        )
        .expect("valid summary recorded");
    assert_eq!(record.display_line, "Code · done login.rs; next: done");

    let last = service
        .last_summary("pulse-running-1")
        .expect("read last_summary")
        .expect("summary present");
    assert_eq!(last.display_line, "Code · done login.rs; next: done");

    let status: String = conn
        .query_row(
            "SELECT status FROM pulsations WHERE id = 'pulse-running-1'",
            [],
            |row| row.get(0),
        )
        .expect("query pulsation status");
    assert_eq!(
        status, "running",
        "a summary saying 'done' must never alter host-owned execution status"
    );
}
