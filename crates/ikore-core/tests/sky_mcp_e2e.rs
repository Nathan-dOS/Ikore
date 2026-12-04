//! End-to-end proof of the definitive Sky transport (`ST-R10`, `E1`, `E4`, `4-Q49`): the host
//! listener with its user-only pipe, the real std-only `ikore-mcp` bridge, MCP framing, and a
//! `search` over an index rebuilt from the Observatory. The bridge is driven the way a CLI
//! drives it: spawned with the token and pipe in its environment, MCP frames on stdio.
//! A second session over a changed Observatory proves the answer comes from the data.

#![cfg(windows)]

#[allow(dead_code)]
#[path = "../../ikore-sky/tests/support/published_observatory.rs"]
mod published;

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ikore_core::sky_host::listener::{
    SkyListener, SkyTransportHost, StepBinding, default_listener_limits,
};
use ikore_sky::search::{HostSearchContext, SearchQueryType, SearchResponse};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, ProjectSkySetup, SkyCapability, SkyToolHost, StepRegistration,
};
use serde_json::{Value, json};

const SHIPPING_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
const RENAMED_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R9Z";

fn bridge_binary() -> PathBuf {
    static BRIDGE: OnceLock<PathBuf> = OnceLock::new();
    BRIDGE
        .get_or_init(|| {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .canonicalize()
                .expect("workspace root");
            let target = workspace.join("target/sky-mcp-bridge");
            let output = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                .current_dir(&workspace)
                .args([
                    "build",
                    "--locked",
                    "--offline",
                    "-p",
                    "ikore-mcp",
                    "--target-dir",
                ])
                .arg(&target)
                .output()
                .expect("build the bridge");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            target.join("debug/ikore-mcp.exe")
        })
        .clone()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read fixture") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// The published fixture of the Sky tests, copied into `checkout` with its Star records.
fn seed_checkout(checkout: &Path) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ikore-sky/tests/fixtures");
    copy_tree(&fixtures.join("observatory"), &checkout.join("observatory"));
    copy_tree(&fixtures.join("code"), checkout);
    for name in ["order.md", "decisions.md"] {
        let note =
            fs::read_to_string(checkout.join("observatory/billing").join(name)).expect("note");
        published::seed_records(checkout, &note);
    }
}

fn pid_alive(pid: u32) -> bool {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

fn context() -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-1".to_owned(),
        execution_id: "exec-e2e".to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

/// Starts a listener over `checkout`, runs one bridge session, and returns the Star IDs of a
/// project search plus the announced tools.
fn session(checkout: &Path, index: &Path, query: &str) -> (Vec<String>, Vec<String>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let tools = SkyToolHost::new();
    tools
        .attach_project(ProjectSkySetup {
            project_id: "proj-1".to_owned(),
            checkout_root: checkout.to_path_buf(),
            index_data_dir: index.to_path_buf(),
            branch_ref: "main".to_owned(),
            head_oid: "head-1".to_owned(),
            recent_pulsations: Vec::new(),
        })
        .expect("attach");
    let host = SkyTransportHost::new(Arc::new(tools));
    let token = host
        .open_step(
            StepRegistration::own_project(ExecutionId("exec-e2e".to_owned()), "proj-1", 3, 3),
            StepBinding {
                context: context(),
                policy: ExecutorSkyPolicy {
                    executor_id: "fake-cli".to_owned(),
                    host_context_only: false,
                    capabilities: vec![SkyCapability::Search(SearchQueryType::Project)],
                    query_limit: 3,
                    proposal_limit: 3,
                },
            },
        )
        .expect("step")
        .plaintext_token;
    let listener = runtime
        .block_on(async { SkyListener::start(Arc::clone(&host), default_listener_limits()) })
        .expect("listener");

    let mut bridge = Command::new(bridge_binary())
        .env("IKORE_MCP_TOKEN", &token)
        .env("IKORE_MCP_PIPE", listener.pipe_name())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the bridge");
    let pid = bridge.id();
    let mut stdin = bridge.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(bridge.stdout.take().expect("stdout"));
    let mut call = |frame: Value| -> Value {
        writeln!(stdin, "{frame}").expect("send");
        stdin.flush().expect("flush");
        let mut line = String::new();
        stdout.read_line(&mut line).expect("reply");
        serde_json::from_str(&line).expect("json reply")
    };
    let init = call(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let listed = call(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tools: Vec<String> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_owned())
        .collect();
    let answer = call(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
        "name":"search","arguments":{"queries":[{"type":"project","query":query}]}}}),
    );
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let response: SearchResponse = serde_json::from_str(
        answer["result"]["content"][0]["text"]
            .as_str()
            .expect("tool output"),
    )
    .expect("search response");
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!pid_alive(pid), "the bridge exits when its CLI side closes");
    let _ = bridge.wait();
    runtime.block_on(listener.shutdown());
    (
        response.results[0]
            .stars
            .iter()
            .map(|star| star.id.0.clone())
            .collect(),
        tools,
    )
}

#[test]
fn a_bridge_session_searches_the_index_and_follows_the_data() {
    let dir = tempfile::tempdir().expect("dir");
    let checkout = dir.path().join("checkout");
    seed_checkout(&checkout);
    let (ids, tools) = session(
        &checkout,
        &dir.path().join("index"),
        "how shipping is added",
    );
    assert_eq!(tools, ["search"]);
    assert!(ids.contains(&SHIPPING_STAR.to_owned()), "{ids:?}");

    // Contraprova: the Star changes identity and text; the old one is gone from the answer.
    let changed = dir.path().join("changed");
    seed_checkout(&changed);
    let note = changed.join("observatory/billing/order.md");
    let text = fs::read_to_string(&note).expect("note").replace(
        &format!("{SHIPPING_STAR} · behavior\n> Shipping is added to the item subtotal when calculating an order total."),
        &format!("{RENAMED_STAR} · behavior\n> Invoices reconcile shipping charges against carrier receipts."),
    );
    let text = text.replace(
        &format!("{SHIPPING_STAR} · behavior\r\n> Shipping is added to the item subtotal when calculating an order total."),
        &format!("{RENAMED_STAR} · behavior\r\n> Invoices reconcile shipping charges against carrier receipts."),
    );
    fs::write(&note, &text).expect("rewrite");
    fs::remove_file(changed.join(format!("observatory/.sky/stars/{SHIPPING_STAR}.md")))
        .expect("drop the old record");
    published::seed_records(&changed, &text);
    let (changed_ids, _) = session(
        &changed,
        &dir.path().join("index-changed"),
        "carrier receipts invoices",
    );
    assert!(
        changed_ids.contains(&RENAMED_STAR.to_owned()),
        "{changed_ids:?}"
    );
    assert!(
        !changed_ids.contains(&SHIPPING_STAR.to_owned()),
        "{changed_ids:?}"
    );
}
