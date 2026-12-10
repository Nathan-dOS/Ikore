//! Windows-only qualification of the Sky MCP transport with a real CLI (`ST-R10`, `E1`, `4-Q6`).
//!
//! Not part of any test tier: it spends model quota. It copies the Sky test fixture into a
//! temporary checkout, attaches it, opens one step with a search grant, starts the listener,
//! builds the Claude Code invocation the adapter builds, injects the Sky server with
//! `apply_sky_mcp`, runs one fixed task, and writes a sanitized summary.
//!
//! `cargo run -p ikore-core --example sky_cli_qualification -- <bridge.exe> <out-dir> [model]`

#[cfg(windows)]
use std::fs;
#[cfg(windows)]
use std::io::Write;
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::{Command, Stdio};
#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
use ikore_core::sky_host::listener::{
    ListenerEvent, SkyListener, SkyTransportHost, StepBinding, default_listener_limits,
};
#[cfg(windows)]
use ikore_sky::search::{HostSearchContext, SearchQueryType};
#[cfg(windows)]
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, ProjectSkySetup, SkyCapability, SkyToolHost, StepRegistration,
    announced_sky_tools,
};
#[cfg(windows)]
use ikore_terminal::terminals::sky_mcp::{
    SkyMcpInjection, apply_observatory_read_block, apply_sky_mcp,
};
#[cfg(windows)]
use ikore_terminal::terminals::{CliBackend, CliProcessSpec};
#[cfg(windows)]
use serde_json::json;

#[cfg(windows)]
const TASK: &str = "Use the ikore search tool (a project search) to find what this project's Sky says about how shipping is added to an order total. Reply with only the Star ID you found, nothing else.";
#[cfg(windows)]
const EXPECTED_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

#[cfg(windows)]
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

#[cfg(windows)]
#[path = "../../ikore-sky/tests/support/published_observatory.rs"]
#[allow(dead_code)]
mod published;

#[cfg(windows)]
fn main() {
    let mut args = std::env::args().skip(1);
    let bridge = PathBuf::from(args.next().expect("bridge path"))
        .canonicalize()
        .expect("bridge exists");
    let out = PathBuf::from(args.next().expect("output directory"));
    let model = args.next().unwrap_or_else(|| "haiku".to_owned());
    fs::create_dir_all(&out).expect("out");
    let work = tempfile::tempdir().expect("work");
    let checkout = work.path().join("checkout");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ikore-sky/tests/fixtures");
    copy_tree(&fixtures.join("observatory"), &checkout.join("observatory"));
    copy_tree(&fixtures.join("code"), &checkout);
    for name in ["order.md", "decisions.md"] {
        let note =
            fs::read_to_string(checkout.join("observatory/billing").join(name)).expect("note");
        published::seed_records(&checkout, &note);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let tools = SkyToolHost::new();
    tools
        .attach_project(ProjectSkySetup {
            project_id: "qualification".to_owned(),
            checkout_root: checkout.clone(),
            index_data_dir: work.path().join("index"),
            branch_ref: "main".to_owned(),
            head_oid: "qualification".to_owned(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach");
    let policy = ExecutorSkyPolicy {
        executor_id: "claude-qualification".to_owned(),
        host_context_only: false,
        capabilities: vec![
            SkyCapability::Search(SearchQueryType::Project),
            SkyCapability::ReadStar,
        ],
        query_limit: 3,
        proposal_limit: 0,
    };
    let host = SkyTransportHost::new(Arc::new(tools));
    let token = host
        .open_step(
            StepRegistration::own_project(ExecutionId("q-step".to_owned()), "qualification", 3, 0),
            StepBinding {
                context: HostSearchContext {
                    project_id: "qualification".to_owned(),
                    branch_ref: "main".to_owned(),
                    head_oid: "qualification".to_owned(),
                    execution_id: "q-step".to_owned(),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                },
                policy: policy.clone(),
            },
        )
        .expect("step")
        .plaintext_token;
    let listener = runtime
        .block_on(async { SkyListener::start(Arc::clone(&host), default_listener_limits()) })
        .expect("listener");

    let mut spec = CliProcessSpec {
        executable: PathBuf::from("claude"),
        args: [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-mode",
            "dontAsk",
            "--tools",
            "Read,Glob,Grep",
            "--disallowedTools",
            "mcp__*",
            "--no-session-persistence",
            "--model",
            &model,
        ]
        .map(str::to_owned)
        .to_vec(),
        environment: Vec::new(),
        stdin_payload: TASK.as_bytes().to_vec(),
        resume_session_id: None,
    };
    apply_sky_mcp(
        &mut spec,
        CliBackend::Claude,
        &SkyMcpInjection {
            bridge_binary: bridge,
            pipe_name: listener.pipe_name().to_owned(),
            token: token.clone(),
            announced_tools: announced_sky_tools(&policy),
        },
    )
    .expect("inject");
    let block = apply_observatory_read_block(&mut spec, CliBackend::Claude, false);
    assert!(
        spec.args.iter().all(|arg| !arg.contains(&token)),
        "the token never reaches argv"
    );

    let started = Instant::now();
    let mut command = Command::new(&spec.executable);
    command
        .args(&spec.args)
        .envs(spec.environment.iter().cloned())
        .current_dir(&checkout)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().expect("spawn claude");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&spec.stdin_payload)
        .expect("prompt");
    let output = child.wait_with_output().expect("claude ran");
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let answer = stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == "result")
        .filter_map(|event| event["result"].as_str().map(str::to_owned))
        .next_back()
        .unwrap_or_default();
    let events = listener.events();
    runtime.block_on(listener.shutdown());
    let served: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            ListenerEvent::CallServed { tool, ok, .. } => Some(format!("{tool}:{ok}")),
            _ => None,
        })
        .collect();
    let negotiated = events.iter().find_map(|event| match event {
        ListenerEvent::Initialize {
            requested,
            negotiated,
            ..
        } => Some(json!({"requested": requested, "negotiated": negotiated})),
        _ => None,
    });
    let bridges_left = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq ikore-mcp.exe", "/FO", "CSV", "/NH"])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .matches("ikore-mcp.exe")
                .count()
        })
        .unwrap_or(0);
    let version = Command::new("claude")
        .arg("--version")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    let summary = json!({
        "adapter": "claude",
        "version": version,
        "model": model,
        "transport": "mcp",
        "observatoryReadBlock": format!("{block:?}"),
        "exitCode": output.status.code(),
        "elapsedMs": elapsed.as_millis() as u64,
        "initialize": negotiated,
        "callsServed": served,
        "answer": answer.chars().take(200).collect::<String>(),
        "answerHasExpectedStar": answer.contains(EXPECTED_STAR),
        "bridgeProcessesLeft": bridges_left,
        "tokenInStdout": stdout.contains(&token),
    });
    let text = serde_json::to_string_pretty(&summary).expect("summary");
    fs::write(out.join("summary.json"), &text).expect("write summary");
    println!("{text}");
}

#[cfg(not(windows))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Sky CLI qualification requires the Windows named-pipe listener",
    ))
}

#[cfg(all(test, not(windows)))]
#[test]
fn qualification_requires_the_windows_listener() {
    let error = main().expect_err("qualification without a Windows listener must fail");
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
}
