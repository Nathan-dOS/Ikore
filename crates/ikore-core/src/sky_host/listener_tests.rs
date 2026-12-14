//! Normal regressions of the Sky MCP listener (`ST-R10`, `ST-R13`, `E4`, `FD4`, `3-Q2`, `4-Q4`).

use std::sync::{Arc, Mutex};

use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, IpcListenerLimits, SkyCapability, SkyToolHost, StepRegistration,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::listener::{
    FrameTooLarge, ListenerEvent, SkyTransportHost, StepBinding, default_listener_limits,
    read_bounded_frame, serve_connection,
};

fn context(step: &str) -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-1".to_owned(),
        execution_id: step.to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

fn policy() -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "cli".to_owned(),
        host_context_only: false,
        capabilities: vec![SkyCapability::Search(SearchQueryType::Path)],
        query_limit: 3,
        proposal_limit: 3,
    }
}

fn transport() -> (Arc<SkyTransportHost>, String) {
    let host = SkyTransportHost::new(Arc::new(SkyToolHost::new()));
    let token = host
        .open_step(
            StepRegistration::own_project(ExecutionId("exec-1".to_owned()), "proj-1", 3, 3),
            StepBinding {
                context: context("exec-1"),
                policy: policy(),
            },
        )
        .expect("open step")
        .plaintext_token;
    (host, token)
}

/// Runs `frames` (after the handshake line) through an in-memory connection and returns the
/// replies, one JSON value per line, and the listener events.
async fn exchange(
    host: Arc<SkyTransportHost>,
    limits: IpcListenerLimits,
    handshake: &str,
    frames: &[String],
) -> (Vec<Value>, Vec<ListenerEvent>) {
    let (client, server) = tokio::io::duplex(16 * 1024 * 1024);
    let events: Arc<Mutex<Vec<ListenerEvent>>> = Arc::default();
    let served = tokio::spawn(serve_connection(
        server,
        host,
        limits,
        7,
        Arc::clone(&events),
    ));
    let (read_half, mut write_half) = tokio::io::split(client);
    let mut payload = format!("{handshake}\n");
    for frame in frames {
        payload.push_str(frame);
        payload.push('\n');
    }
    write_half
        .write_all(payload.as_bytes())
        .await
        .expect("write");
    write_half.shutdown().await.expect("close the client side");
    let mut lines = BufReader::new(read_half).lines();
    let mut replies = Vec::new();
    while let Ok(Some(line)) = lines.next_line().await {
        replies.push(serde_json::from_str(&line).expect("reply json"));
    }
    served.await.expect("served");
    let events = events.lock().expect("events").clone();
    (replies, events)
}

fn request(id: u32, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

#[tokio::test]
async fn frames_are_read_up_to_the_limit_and_refused_one_byte_past_it() {
    let mut exact = BufReader::new(&b"12345\nrest"[..]);
    assert_eq!(
        read_bounded_frame(&mut exact, 5).await,
        Ok(Some(b"12345".to_vec()))
    );
    let mut crlf = BufReader::new(&b"abc\r\n"[..]);
    assert_eq!(
        read_bounded_frame(&mut crlf, 5).await,
        Ok(Some(b"abc".to_vec()))
    );
    let mut over = BufReader::new(&b"123456\n"[..]);
    assert_eq!(read_bounded_frame(&mut over, 5).await, Err(FrameTooLarge));
    let mut endless = BufReader::new(&b"1234567890"[..]);
    assert_eq!(
        read_bounded_frame(&mut endless, 5).await,
        Err(FrameTooLarge)
    );
    let mut eof = BufReader::new(&b""[..]);
    assert_eq!(read_bounded_frame(&mut eof, 5).await, Ok(None));
}

#[tokio::test]
async fn a_wrong_token_closes_the_connection_without_any_reply() {
    let (host, _token) = transport();
    let (replies, events) = exchange(
        host,
        default_listener_limits(),
        &"0".repeat(64),
        &[request(1, "initialize", json!({}))],
    )
    .await;
    assert!(replies.is_empty());
    assert_eq!(events, [ListenerEvent::HandshakeRefused]);
}

#[tokio::test]
async fn initialize_echoes_supported_versions_and_answers_the_newest_otherwise() {
    let (host, token) = transport();
    let (replies, events) = exchange(
        host,
        default_listener_limits(),
        &token,
        &[
            request(1, "initialize", json!({"protocolVersion": "2025-03-26"})),
            request(2, "initialize", json!({"protocolVersion": "2099-01-01"})),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            request(3, "tools/list", json!({})),
            request(4, "no/such/method", json!({})),
        ],
    )
    .await;
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(replies[1]["result"]["protocolVersion"], "2025-11-25");
    let tools: Vec<&str> = replies[2]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .collect();
    assert_eq!(tools, ["search"], "only granted families are announced");
    assert_eq!(replies[3]["error"]["code"], -32601);
    assert!(events.contains(&ListenerEvent::Initialize {
        execution: "exec-1".to_owned(),
        requested: Some("2099-01-01".to_owned()),
        negotiated: "2025-11-25".to_owned(),
    }));
    assert!(
        !format!("{events:?}").contains(&token),
        "the log never holds the token"
    );
}

#[tokio::test]
async fn an_unannounced_tool_is_refused_by_the_core_even_when_called_by_hand() {
    let (host, token) = transport();
    let (replies, _events) = exchange(
        host,
        default_listener_limits(),
        &token,
        &[request(
            1,
            "tools/call",
            json!({"name": "read_star", "arguments": {"id": "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"}}),
        )],
    )
    .await;
    assert_eq!(replies[0]["result"]["isError"], true);
    let envelope: Value = serde_json::from_str(
        replies[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("envelope");
    assert_eq!(envelope["error"]["code"], "tool_not_granted");
}

#[tokio::test]
async fn a_full_family_queue_answers_sky_busy_and_spends_nothing() {
    let (host, token) = transport();
    let limits = IpcListenerLimits {
        max_in_flight_per_connection: 0,
        ..default_listener_limits()
    };
    let (replies, events) = exchange(
        Arc::clone(&host),
        limits,
        &token,
        &[request(
            1,
            "tools/call",
            json!({"name": "search", "arguments": {"queries": [{"type": "path", "path": "src"}]}}),
        )],
    )
    .await;
    let envelope: Value = serde_json::from_str(
        replies[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("envelope");
    assert_eq!(envelope["error"]["code"], "sky_busy");
    assert!(events.iter().any(|event| matches!(
        event,
        ListenerEvent::CallRefused {
            code: ikore_sky::tools::ToolErrorCode::SkyBusy,
            ..
        }
    )));
    assert_eq!(
        host.tools()
            .states()
            .remaining_queries(&ExecutionId("exec-1".to_owned()))
            .expect("budget"),
        3
    );
}

#[tokio::test]
async fn an_oversized_frame_gets_frame_too_large_with_a_null_id_and_the_connection_closes() {
    let (host, token) = transport();
    let limits = IpcListenerLimits {
        max_frame_bytes: 64,
        ..default_listener_limits()
    };
    let (replies, events) = exchange(
        host,
        limits,
        &token,
        &["x".repeat(65), request(2, "ping", json!({}))],
    )
    .await;
    assert_eq!(
        replies.len(),
        1,
        "nothing is read after the oversized frame"
    );
    assert_eq!(replies[0]["id"], Value::Null);
    assert_eq!(replies[0]["error"]["data"]["code"], "frame_too_large");
    assert!(events.contains(&ListenerEvent::FrameTooLarge {
        execution: "exec-1".to_owned()
    }));
}

#[tokio::test]
async fn a_token_revoked_during_the_session_stops_the_next_call() {
    let (host, token) = transport();
    host.end_step(&ExecutionId("exec-1".to_owned()));
    let (replies, events) = exchange(
        host,
        default_listener_limits(),
        &token,
        &[request(1, "ping", json!({}))],
    )
    .await;
    assert!(
        replies.is_empty(),
        "a revoked token never completes the handshake"
    );
    assert_eq!(events, [ListenerEvent::HandshakeRefused]);
}

#[cfg(windows)]
mod pipe_tests {
    use std::time::Duration;

    use tokio::net::windows::named_pipe::ClientOptions;

    use super::*;
    use crate::sky_host::listener::{SkyListener, pipe};

    async fn connect(name: &str) -> tokio::net::windows::named_pipe::NamedPipeClient {
        for _ in 0..100 {
            if let Ok(client) = ClientOptions::new().open(name) {
                return client;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("pipe {name} never accepted a client");
    }

    #[tokio::test]
    async fn the_live_pipe_dacl_admits_only_the_current_user() {
        use std::os::windows::io::AsRawHandle;
        let sid = pipe::current_user_sid().expect("sid");
        assert!(sid.starts_with("S-1-"), "{sid}");
        let name = format!(r"\\.\pipe\ikore-sky-acl-{}", uuid::Uuid::new_v4());
        let server = pipe::create_instance(&name, true).expect("pipe");
        // SAFETY: the server handle lives until the end of the test.
        let dacl = unsafe { pipe::dacl_of(server.as_raw_handle().cast()) }.expect("dacl");
        // The kernel maps generic access to file access. Windows may render the
        // numeric SID as an alias such as LA for the local Administrator.
        let expected = pipe::canonical_test_dacl(&format!("D:P(A;;FA;;;{sid})")).unwrap();
        assert_eq!(
            dacl, expected,
            "one protected allow ACE for the current user"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_listener_serves_a_bridge_and_closes_a_connection_past_the_limit() {
        let (host, token) = transport();
        let limits = IpcListenerLimits {
            max_connections: 1,
            ..default_listener_limits()
        };
        let listener = SkyListener::start(host, limits).expect("start");
        let mut first = connect(listener.pipe_name()).await;
        first
            .write_all(format!("{token}\n{}\n", request(1, "ping", json!({}))).as_bytes())
            .await
            .expect("write");
        let mut reader = BufReader::new(&mut first);
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("reply");
        assert_eq!(serde_json::from_str::<Value>(&line).expect("json")["id"], 1);
        assert_eq!(listener.active_connections(), 1);

        let mut second = connect(listener.pipe_name()).await;
        let mut buffer = String::new();
        let closed = tokio::time::timeout(
            Duration::from_secs(5),
            BufReader::new(&mut second).read_line(&mut buffer),
        )
        .await
        .expect("the second connection closes");
        assert!(
            matches!(closed, Ok(0) | Err(_)),
            "closed before any handshake"
        );
        assert!(
            listener
                .events()
                .contains(&ListenerEvent::ClosedBeforeHandshake)
        );
        listener.shutdown().await;
    }
}

#[tokio::test]
async fn toolbox_has_its_own_admission_and_dies_with_the_step() {
    use crate::{
        persistence_service::{CreateProjectRequest, PersistenceService},
        toolbox::bridge::Grant,
    };
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    assert!(
        std::process::Command::new(
            crate::git_tool::resolve_host_binary(crate::git_tool::HostBinary::Git)
                .unwrap()
                .path
        )
        .args(["init", "--quiet"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success()
    );
    std::fs::write(repo.join("visible.txt"), b"fixture").unwrap();
    std::fs::create_dir(repo.join("observatory")).unwrap();
    std::fs::write(repo.join("observatory/hidden.txt"), b"private").unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let project = s
        .create_project(CreateProjectRequest {
            workspace_path: repo.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let host = SkyTransportHost::new(Arc::new(SkyToolHost::new()));
    let mut ctx = context("one");
    ctx.project_id = project.clone();
    let id = ExecutionId("one".into());
    let issued = host
        .open_step(
            StepRegistration::own_project(id.clone(), &project, 3, 3),
            StepBinding {
                context: ctx,
                policy: policy(),
            },
        )
        .unwrap();
    let mut p = ikore_contracts::pipeline_file::AgentPermissionsV1::default();
    p.read_files.folders.push(".".into());
    assert!(!host.grant_tools("invalid", Grant::new(s.clone(), &project, &p, None)));
    assert!(host.grant_tools(&issued.plaintext_token, Grant::new(s, &project, &p, None)));
    let (results, _) = exchange(
        host.clone(),
        IpcListenerLimits {
            max_in_flight_per_connection: 0,
            ..default_listener_limits()
        },
        &issued.plaintext_token,
        &[
            request(1, "initialize", json!({})),
            request(2, "tools/list", json!({})),
            request(3, "tools/call", json!({"name":"git_status","arguments":{}})),
            request(
                4,
                "tools/call",
                json!({"name":"git_diff","arguments":{"argv":["push"]}}),
            ),
        ],
    )
    .await;
    let by_id = |n: u64| results.iter().find(|v| v["id"] == n).unwrap()["result"].clone();
    assert!(by_id(2).to_string().contains("git_diff"));
    assert!(by_id(3).to_string().contains("visible.txt"), "{results:?}");
    assert!(!by_id(3).to_string().contains("observatory"));
    assert_eq!(by_id(4)["isError"], true);
    host.pause_step(&id);
    assert!(host.toolbox.list(&id).is_empty());
}
