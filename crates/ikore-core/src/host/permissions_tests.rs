//! Unit tests for Feature 28 Sublayer 2C:
//! - Default stage permissions & local permission overrides (`N9`, `N60`)
//! - Actionable permission refusals, deduplicated alerts, no ghost alerts, no agent-approves-agent (`I33`)
//! - Formatter command classification (`N51` rule 7)
//! - External MCP server registry secret-ref validation & shared process pool (`I30`, `N110`, `N155`, `N159`)
//! - Listener `queue_timeout_ms` admission (`I30`)
//! - Typed 1-line agent summary persistence & status independence (`I34`, `N114`)

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ikore_contracts::pipeline_file::{AgentPermissionsV1, AllowedCommandV1};
use ikore_contracts::stages::PulsationStage;
use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, IpcListenerLimits, SkyCapability, SkyToolHost, StepRegistration,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};

use crate::host::permissions::{
    PermissionGrantActor, PermissionOverrideKind, PermissionRefusalAction,
    REFUSED_OUTSIDE_PERMISSION_REPLY, SuggestedPermissionOverride, default_stage_permissions,
};
use crate::host::summary::SummaryRecordError;
use crate::mcp::pool::{
    ConnectedMcpProcess, ExternalMcpPool, ExternalMcpPoolError, ExternalMcpServerConfig,
};
use crate::mediated_writes::Actor;
use crate::persistence_service::{CreateProjectRequest, PersistenceService};
use crate::sky_host::listener::{
    ListenerEvent, SkyTransportHost, StepBinding, default_listener_limits, serve_connection,
};
use crate::toolbox::approval::Kind;
use crate::toolbox::bridge::{Bridge, Grant, classify_command_kind};

fn setup_service() -> (tempfile::TempDir, PersistenceService, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).expect("create repo");
    let service = PersistenceService::initialize(dir.path()).expect("init service");
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: repo.to_string_lossy().into_owned(),
            name: Some("F28-2C Unit".into()),
        })
        .expect("create project")
        .project
        .id;
    (dir, service, project)
}

#[test]
fn default_stage_permissions_match_stage_roles_and_keep_external_mcp_closed() {
    for stage in [
        PulsationStage::Intake,
        PulsationStage::Specification,
        PulsationStage::Contract,
        PulsationStage::Code,
        PulsationStage::Test,
        PulsationStage::Integrator,
    ] {
        let perms = default_stage_permissions(stage);
        assert_eq!(
            perms.read_files.folders,
            vec!["."],
            "{stage:?} must allow repository reads"
        );
        assert!(
            perms.write_files.folders.is_empty(),
            "G4: default stage {stage:?} must NEVER grant write_files"
        );
        assert!(
            perms.run_commands.is_empty(),
            "G4: default stage {stage:?} must NEVER grant run_commands"
        );
        assert!(
            perms.external_mcp.is_empty(),
            "{stage:?} must keep external MCP closed by default"
        );
    }
}

#[test]
fn permission_refusal_records_history_and_deduplicates_hundred_requests_into_one_alert() {
    let (_dir, service, project) = setup_service();
    let suggested = SuggestedPermissionOverride {
        kind: PermissionOverrideKind::RunCommand,
        value: "npm install".into(),
    };
    for _ in 0..100 {
        let alert = service
            .record_permission_refusal(
                "exec-100",
                &project,
                "code",
                "Code",
                "npm install",
                Some(&suggested),
            )
            .expect("record refusal");
        assert!(alert.message.contains("Code"));
        assert!(alert.message.contains("npm install"));
    }

    let alerts = service.list_permission_refusal_alerts("exec-100");
    assert_eq!(
        alerts.len(),
        1,
        "100 identical requests emit 1 deduplicated alert"
    );
    assert_eq!(alerts[0].count, 100);
    assert!(alerts[0].actions.iter().any(|action| matches!(
        action,
        PermissionRefusalAction::EditPrompt { label, .. } if label == "Edit the prompt"
    )));
    assert!(alerts[0].actions.iter().any(|action| matches!(
        action,
        PermissionRefusalAction::AddPermission {
            action_kind: PermissionOverrideKind::RunCommand,
            action_value,
            label,
            ..
        } if action_value == "npm install" && label == "Add to the agent's permission"
    )));

    let history = service
        .list_permission_refusal_history("exec-100")
        .expect("list history");
    assert_eq!(history.len(), 100);
    assert_eq!(
        history[0].display_text,
        "The app refused npm install for agent Code"
    );

    // Lesson 8: clearing active alerts when execution ends leaves zero ghost alerts while keeping history.
    service.clear_execution_permission_alerts("exec-100");
    assert!(
        service
            .list_permission_refusal_alerts("exec-100")
            .is_empty()
    );
    assert_eq!(
        service
            .list_permission_refusal_history("exec-100")
            .expect("history remains")
            .len(),
        100
    );
}

#[test]
fn agent_cannot_approve_permission_request_for_another_agent() {
    let (_dir, service, project) = setup_service();
    let err = service
        .apply_permission_override(
            &PermissionGrantActor::Agent {
                agent_id: "reviewer".into(),
            },
            &project,
            "code",
            PermissionOverrideKind::WriteFolder,
            "src",
        )
        .expect_err("agent approval must be rejected");
    assert!(
        err.to_string().contains("cannot approve permission"),
        "unexpected error: {err}"
    );
    let resolved = service
        .resolve_effective_agent_permissions(&project, "code", &AgentPermissionsV1::default())
        .expect("resolve");
    assert!(resolved.write_files.folders.is_empty());
}

#[tokio::test]
async fn developer_permission_override_applies_to_next_execution_not_current_grant() {
    let (dir, service, project) = setup_service();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("docs")).expect("create docs");
    std::fs::write(repo.join("docs/guide.md"), "hello").expect("write guide");

    let mut base = AgentPermissionsV1::default();
    base.read_files.folders.push("src".into());

    let bridge = Bridge::default();
    let exec_1 = ExecutionId("exec-1".into());
    let grant_1 = Grant::new(service.clone(), &project, &base, None)
        .with_writer(Actor::agent("exec-1", "code", "Code", "1"));
    assert!(bridge.install(&exec_1, &project, grant_1));

    // Attempt outside permission returns exact refusal string without stopping execution.
    let err = bridge
        .dispatch(
            &exec_1,
            "read_file",
            &json!({"path": "docs/guide.md"}),
            || true,
        )
        .await
        .expect_err("docs/guide.md must be refused in exec-1");
    assert_eq!(err, REFUSED_OUTSIDE_PERMISSION_REPLY);

    // Developer approves the suggested override.
    service
        .apply_permission_override(
            &PermissionGrantActor::Developer,
            &project,
            "code",
            PermissionOverrideKind::ReadFolder,
            "docs",
        )
        .expect("developer override succeeds");

    // Current execution (`exec-1`) keeps its original grant (`N9`).
    let still_refused = bridge
        .dispatch(
            &exec_1,
            "read_file",
            &json!({"path": "docs/guide.md"}),
            || true,
        )
        .await
        .expect_err("override must not mutate running grant");
    assert_eq!(still_refused, REFUSED_OUTSIDE_PERMISSION_REPLY);

    // Next execution (`exec-2`) resolves effective permissions including the override and succeeds.
    let effective = service
        .resolve_effective_agent_permissions(&project, "code", &base)
        .expect("resolve effective permissions");
    let exec_2 = ExecutionId("exec-2".into());
    let grant_2 = Grant::new(service.clone(), &project, &effective, None)
        .with_writer(Actor::agent("exec-2", "code", "Code", "1"));
    assert!(bridge.install(&exec_2, &project, grant_2));
    let ok = bridge
        .dispatch(
            &exec_2,
            "read_file",
            &json!({"path": "docs/guide.md"}),
            || true,
        )
        .await
        .expect("override applies on next execution");
    assert_eq!(ok["result"]["content"], "hello");
}

#[tokio::test]
async fn formatter_commands_classify_as_format_and_require_target_ownership() {
    let (_dir, service, project) = setup_service();
    for (exe, args, expected) in [
        ("rustfmt", vec!["src/lib.rs"], Kind::Format),
        ("cargo", vec!["fmt", "--check"], Kind::Format),
        ("prettier", vec!["--write", "web/app.ts"], Kind::Format),
        ("ruff", vec!["format", "app.py"], Kind::Format),
        ("npx", vec!["biome", "format"], Kind::Format),
        ("cargo", vec!["test"], Kind::Command),
    ] {
        let cmd = AllowedCommandV1 {
            executable: exe.into(),
            args: args.into_iter().map(str::to_owned).collect(),
        };
        assert_eq!(
            classify_command_kind(&cmd),
            expected,
            "unexpected classification for {exe} {:?}",
            cmd.args
        );
    }

    // Even when declared under `run_commands`, a formatter is classified as `Kind::Format` and
    // refused by Bridge unless target file receipts are bound via `bind_rewrites` (`N51` rule 7).
    let mut perms = AgentPermissionsV1::default();
    perms.run_commands.push(AllowedCommandV1 {
        executable: "rustfmt".into(),
        args: vec!["src/lib.rs".into()],
    });
    let grant = Grant::new(service.clone(), &project, &perms, None);
    let bridge = Bridge::default();
    let exec = ExecutionId("fmt-exec".into());
    assert!(bridge.install(&exec, &project, grant));
    let result = bridge
        .dispatch(&exec, "run_command", &json!({"index": 0}), || true)
        .await;
    assert_eq!(
        result,
        Err("command_failed"),
        "formatter without bound target ownership must not execute as Kind::Command"
    );
}

#[test]
fn external_mcp_registry_rejects_plaintext_secrets_and_codex_app_server() {
    let (_dir, service, _project) = setup_service();

    let with_secret = ExternalMcpServerConfig {
        id: "github".into(),
        name: "GitHub".into(),
        command: "npx".into(),
        args: vec!["@modelcontextprotocol/server-github".into()],
        env_var_refs: vec!["GITHUB_TOKEN=ghp_1234567890".into()],
        active_by_default: false,
    };
    assert!(
        service.save_external_mcp_server(&with_secret).is_err(),
        "KEY=VALUE secret must be rejected"
    );

    let codex_app_server = ExternalMcpServerConfig {
        id: "codex-shared".into(),
        name: "Codex Shared".into(),
        command: "codex".into(),
        args: vec!["app-server".into()],
        env_var_refs: vec![],
        active_by_default: false,
    };
    assert!(
        service.save_external_mcp_server(&codex_app_server).is_err(),
        "shared codex app-server must remain disabled (N110)"
    );

    let valid = ExternalMcpServerConfig {
        id: "github".into(),
        name: "GitHub".into(),
        command: "npx".into(),
        args: vec!["@modelcontextprotocol/server-github".into()],
        env_var_refs: vec!["GITHUB_TOKEN".into()],
        active_by_default: true,
    };
    service
        .save_external_mcp_server(&valid)
        .expect("valid env var reference should save");
    let listed = service.list_external_mcp_servers().expect("list");
    assert_eq!(listed, vec![valid.clone()]);
    assert_eq!(
        service.default_external_mcp_servers().expect("defaults"),
        vec![valid]
    );
    assert!(
        service
            .delete_external_mcp_server("github")
            .expect("delete")
    );
    assert!(
        service
            .list_external_mcp_servers()
            .expect("empty")
            .is_empty()
    );
}

/// In-memory duplex stream pair (`Read` + `Write`) for deterministic fake JSON-RPC stdio servers.
struct ChannelPipe {
    tx: std::sync::mpsc::Sender<Vec<u8>>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for ChannelPipe {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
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

impl Write for ChannelPipe {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.tx
            .send(data.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn spawn_fake_jsonrpc_server(tag: String, fail_on_tool: Option<String>) -> ConnectedMcpProcess {
    let (c2s_tx, c2s_rx) = std::sync::mpsc::channel();
    let (s2c_tx, s2c_rx) = std::sync::mpsc::channel();
    let client_reader = ChannelPipe {
        tx: c2s_tx.clone(),
        rx: s2c_rx,
        buf: Vec::new(),
        pos: 0,
    };
    let client_writer = ChannelPipe {
        tx: c2s_tx,
        rx: std::sync::mpsc::channel().1,
        buf: Vec::new(),
        pos: 0,
    };
    let server_reader = ChannelPipe {
        tx: s2c_tx.clone(),
        rx: c2s_rx,
        buf: Vec::new(),
        pos: 0,
    };
    let mut server_writer = ChannelPipe {
        tx: s2c_tx,
        rx: std::sync::mpsc::channel().1,
        buf: Vec::new(),
        pos: 0,
    };
    thread::spawn(move || {
        let mut lines = BufReader::new(server_reader).lines();
        while let Some(Ok(line)) = lines.next() {
            let Ok(req) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(id) = req.get("id").cloned() else {
                continue;
            };
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "tools/call"
                && fail_on_tool.as_deref() == req.pointer("/params/name").and_then(Value::as_str)
            {
                // Simulate sudden server crash on poisoned request.
                break;
            }
            let reply = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"protocolVersion": "2025-06-18", "capabilities": {}}
                }),
                "tools/call" => {
                    let tool = req
                        .pointer("/params/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let arg = req
                        .pointer("/params/arguments/token")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"server": tag, "tool": tool, "token": arg, "wireId": id}
                    })
                }
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": []}}),
            };
            let mut out = reply.to_string();
            out.push('\n');
            if server_writer.write_all(out.as_bytes()).is_err() {
                break;
            }
        }
    });
    ConnectedMcpProcess {
        reader: Box::new(client_reader),
        writer: Box::new(client_writer),
        child: None,
    }
}

#[tokio::test]
async fn external_mcp_pool_isolates_projects_configs_and_multiplexes_jsonrpc_ids() {
    let spawn_count = Arc::new(AtomicUsize::new(0));
    let spawn_counter = Arc::clone(&spawn_count);
    let pool = ExternalMcpPool::with_connector(
        3,
        Duration::from_secs(2),
        Arc::new(move |cfg| {
            let n = spawn_counter.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(spawn_fake_jsonrpc_server(
                format!("{}-proc-{n}", cfg.id),
                Some("crash_now".into()),
            ))
        }),
    );

    let cfg_a = ExternalMcpServerConfig {
        id: "github".into(),
        name: "GitHub".into(),
        command: "fake-github".into(),
        args: vec!["--v1".into()],
        env_var_refs: vec!["GITHUB_TOKEN".into()],
        active_by_default: false,
    };
    let mut cfg_b = cfg_a.clone();
    cfg_b.args = vec!["--v2".into()];

    // Two agents in the SAME project + SAME config share ONE stdio process.
    let s1 = pool.open_session("proj-1", "agent-a", &cfg_a).expect("s1");
    let s2 = pool.open_session("proj-1", "agent-b", &cfg_a).expect("s2");
    assert_eq!(s1.shared_process_id(), s2.shared_process_id());
    assert_ne!(s1.session_id(), s2.session_id());
    assert_eq!(pool.active_process_count(), 1);

    // Multiplexed concurrent JSON-RPC calls receive exact matching replies via remapped IDs.
    let (r1, r2) = tokio::join!(
        s1.call_tool("lookup", json!({"token": "alpha"}), Duration::from_secs(2)),
        s2.call_tool("lookup", json!({"token": "beta"}), Duration::from_secs(2)),
    );
    let r1 = r1.expect("r1");
    let r2 = r2.expect("r2");
    assert_eq!(r1["token"], "alpha");
    assert_eq!(r2["token"], "beta");
    assert_ne!(r1["wireId"], r2["wireId"]);

    // Different project -> separate process.
    let s3 = pool.open_session("proj-2", "agent-c", &cfg_a).expect("s3");
    assert_ne!(s3.shared_process_id(), s1.shared_process_id());
    assert_eq!(pool.active_process_count(), 2);

    // Different config hash in same project -> separate process.
    let s4 = pool.open_session("proj-1", "agent-d", &cfg_b).expect("s4");
    assert_ne!(s4.shared_process_id(), s1.shared_process_id());
    assert_eq!(pool.active_process_count(), 3);

    // 4th distinct process hits `max_processes == 3`.
    let limit_err = pool
        .open_session("proj-3", "agent-e", &cfg_a)
        .err()
        .expect("must hit process limit");
    assert_eq!(
        limit_err,
        ExternalMcpPoolError::ProcessLimitReached { limit: 3 }
    );

    // Lesson 1: crashing proj-1's shared process never affects proj-2's live session.
    let crashed = s1
        .call_tool("crash_now", json!({}), Duration::from_secs(2))
        .await;
    assert_eq!(crashed, Err(ExternalMcpPoolError::Closed));
    let healthy = s3
        .call_tool(
            "lookup",
            json!({"token": "still-alive"}),
            Duration::from_secs(2),
        )
        .await
        .expect("other project unaffected by crash");
    assert_eq!(healthy["token"], "still-alive");

    drop((s1, s2, s3, s4));
    assert_eq!(pool.active_process_count(), 0);
    assert_eq!(spawn_count.load(Ordering::SeqCst), 3);
}

#[test]
fn summary_records_invalid_output_and_keeps_last_valid_summary() {
    let (_dir, service, _project) = setup_service();
    let valid = service
        .record_agent_summary(
            "exec-summary",
            "code",
            "Code",
            r#"{"action":"wrote","where":"login.rs and auth.rs","nextStep":"tests"}"#,
        )
        .expect("valid summary");
    assert_eq!(
        valid.display_line,
        "Code · wrote login.rs and auth.rs; next: tests"
    );

    let invalid = service
        .record_agent_summary("exec-summary", "code", "Code", r#"{"action":"bad"}"#)
        .expect_err("missing fields must be recorded as invalid output");
    assert!(matches!(invalid, SummaryRecordError::InvalidOutput { .. }));

    // `last_summary` still returns the last valid summary while `list_summary_events` keeps both.
    let last = service
        .last_summary("exec-summary")
        .expect("query last summary")
        .expect("valid summary exists");
    assert_eq!(last.display_line, valid.display_line);
    let events = service
        .list_summary_events("exec-summary")
        .expect("list summary events");
    assert_eq!(events.len(), 2);
    assert!(events[0].valid);
    assert!(!events[1].valid);
    assert!(events[1].invalid_reason.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn listener_queue_timeout_waits_for_slot_and_refuses_sky_busy_on_expiry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("observatory")).expect("observatory");
    let index_dir = dir.path().join("index");

    let mut tools = SkyToolHost::new();
    let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    struct ReleaseOnDrop(Arc<(Mutex<bool>, std::sync::Condvar)>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            let (lock, cv) = &*self.0;
            *lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
            cv.notify_all();
        }
    }
    let _release_guard = ReleaseOnDrop(Arc::clone(&release));
    let entered_hook = Arc::clone(&entered);
    let release_hook = Arc::clone(&release);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_hook = Arc::clone(&calls);
    tools.set_pool_observer(Arc::new(move |_| {
        if calls_hook.fetch_add(1, Ordering::SeqCst) == 0 {
            {
                let (lock, cv) = &*entered_hook;
                *lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                cv.notify_all();
            }
            let (lock, cv) = &*release_hook;
            let mut released = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*released {
                released = cv
                    .wait(released)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }));
    tools
        .attach_project(ikore_sky::tools::ProjectSkySetup {
            project_id: "proj-1".into(),
            checkout_root: repo,
            index_data_dir: index_dir,
            branch_ref: "main".into(),
            head_oid: "head-1".into(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach project");

    let host = SkyTransportHost::new(Arc::new(tools));
    let token = host
        .open_step(
            StepRegistration::own_project(ExecutionId("exec-q".into()), "proj-1", 10, 10),
            StepBinding {
                context: HostSearchContext {
                    project_id: "proj-1".into(),
                    branch_ref: "main".into(),
                    head_oid: "head-1".into(),
                    execution_id: "exec-q".into(),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                },
                policy: ExecutorSkyPolicy {
                    executor_id: "cli".into(),
                    host_context_only: false,
                    capabilities: vec![
                        SkyCapability::Search(SearchQueryType::Path),
                        SkyCapability::ProposeConstellationEnsure(
                            ikore_sky::observatory::ConstellationType::Component,
                        ),
                    ],
                    query_limit: 10,
                    proposal_limit: 10,
                },
            },
        )
        .expect("open step")
        .plaintext_token;

    let (client, server) = tokio::io::duplex(1024 * 1024);
    let events: Arc<Mutex<Vec<ListenerEvent>>> = Arc::default();
    let limits = IpcListenerLimits {
        max_in_flight_per_connection: 1,
        queue_timeout_ms: 80,
        ..default_listener_limits()
    };
    let served = tokio::spawn(serve_connection(
        server,
        Arc::clone(&host),
        limits,
        1,
        Arc::clone(&events),
    ));
    let (read_half, mut write_half) = tokio::io::split(client);
    // `propose_constellation(ensure)` uses `ToolFamily::Write`, which queues up to `queue_timeout_ms`.
    let req1 = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"propose_constellation","arguments":{"op":"ensure","key":"k1","path":"components/a.md","type":"component","title":"A"}}});
    let req2 = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"propose_constellation","arguments":{"op":"ensure","key":"k2","path":"components/b.md","type":"component","title":"B"}}});

    // Send handshake + call #1 first and wait until call #1 deterministically holds the only slot.
    write_half
        .write_all(format!("{token}\n{req1}\n").as_bytes())
        .await
        .expect("write req1");
    let entered_wait = Arc::clone(&entered);
    tokio::task::spawn_blocking(move || {
        let (lock, cv) = &*entered_wait;
        let mut ready = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*ready {
            let (guard, timeout) = cv
                .wait_timeout(ready, Duration::from_secs(5))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            ready = guard;
            assert!(!timeout.timed_out(), "call 1 never entered search pool");
        }
    })
    .await
    .expect("wait for call 1");

    // Now send call #2 while call #1 holds the slot; call #2 waits `queue_timeout_ms` (80ms) and expires with `sky_busy`.
    write_half
        .write_all(format!("{req2}\n").as_bytes())
        .await
        .expect("write req2");

    let mut lines = TokioBufReader::new(read_half).lines();
    let first_reply_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .expect("call 2 reply arrives on timeout")
        .expect("io")
        .expect("line");
    let first_reply: Value = serde_json::from_str(&first_reply_line).expect("json");
    assert_eq!(first_reply["id"], 2);
    assert_eq!(first_reply["result"]["isError"], true);
    assert!(first_reply.to_string().contains("sky_busy"));

    // Release call #1 and verify it succeeds cleanly.
    drop(_release_guard);
    let second_reply_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .expect("call 1 completes")
        .expect("io")
        .expect("line");
    let second_reply: Value = serde_json::from_str(&second_reply_line).expect("json");
    assert_eq!(second_reply["id"], 1);
    assert_ne!(second_reply["result"]["isError"], true);

    write_half.shutdown().await.expect("shutdown");
    served.await.expect("served");
}

#[test]
fn external_mcp_startup_counts_towards_the_cap_and_same_key_agents_share_one_launch() {
    use std::sync::Barrier;

    let config = ExternalMcpServerConfig {
        id: "docs".into(),
        name: "Local fixture".into(),
        command: "fixture".into(),
        args: vec![],
        env_var_refs: vec![],
        active_by_default: false,
    };
    let launches = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let pool = ExternalMcpPool::with_connector(1, Duration::from_secs(2), {
        let launches = launches.clone();
        let entered = entered.clone();
        let release = release.clone();
        Arc::new(move |_| {
            if launches.fetch_add(1, Ordering::SeqCst) == 0 {
                entered.wait();
                release.wait();
            }
            Ok(spawn_fake_jsonrpc_server("docs".into(), None))
        })
    });
    thread::scope(|scope| {
        let first = scope.spawn(|| pool.open_session("A", "first", &config));
        entered.wait();
        let at_cap = pool.open_session("B", "other", &config);
        let ready = Barrier::new(5);
        thread::scope(|others| {
            let waiting: Vec<_> = (0..4)
                .map(|_| {
                    others.spawn(|| {
                        ready.wait();
                        pool.open_session("A", "same", &config).unwrap()
                    })
                })
                .collect();
            ready.wait();
            release.wait();
            assert!(
                matches!(
                    at_cap,
                    Err(ExternalMcpPoolError::ProcessLimitReached { limit: 1 })
                ),
                "another project started before the pending handshake released its slot"
            );
            let owner = first.join().unwrap().unwrap();
            for job in waiting {
                let other = job.join().unwrap();
                assert_eq!(other.shared_process_id(), owner.shared_process_id());
                assert_ne!(other.session_id(), owner.session_id());
            }
            assert_eq!(launches.load(Ordering::SeqCst), 1);
        });
    });
    assert_eq!(pool.active_process_count(), 0);
    pool.open_session("B", "now free", &config).unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 2);
}

#[test]
fn a_local_permission_is_listed_and_can_be_taken_back() {
    let (_root, service, project) = setup_service();
    service
        .apply_permission_override(
            &PermissionGrantActor::Developer,
            &project,
            "code",
            PermissionOverrideKind::WriteFolder,
            "src",
        )
        .unwrap();
    let listed = service.list_permission_overrides(&project).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].agent_label, "code");
    assert_eq!(listed[0].value, "src");
    assert!(
        service
            .remove_permission_override(
                &project,
                "code",
                PermissionOverrideKind::WriteFolder,
                "src"
            )
            .unwrap()
    );
    assert!(
        service
            .list_permission_overrides(&project)
            .unwrap()
            .is_empty()
    );
}
