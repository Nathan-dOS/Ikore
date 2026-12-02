//! Normal end-to-end integration test for the Layer `4.0` walking skeleton
//! using a fake MCP client process (the test binary re-executed under an env role),
//! the real `ikore-mcp` std-only bridge, the `ikore-terminal` MCP config injector,
//! and the `ikore-core` `sky_host::skeleton` IPC listener.

#[path = "support/sky_fake_mcp_client.rs"]
mod sky_fake_mcp_client;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use ikore_core::sky_host::skeleton::{
    SKY_SKELETON_SWITCH, SkeletonListenerConfig, start_skeleton_listener,
};
use ikore_terminal::sky_skeleton::{SkeletonMcpEndpoint, write_skeleton_mcp_config};
use tempfile::tempdir;

use crate::sky_fake_mcp_client::{FakeMcpClientReport, run_fake_mcp_client};

const ROLE_ENV: &str = "IKORE_SKY_E2E_ROLE";
const CONFIG_ENV: &str = "IKORE_SKY_E2E_MCP_CONFIG";
const QUERY_ENV: &str = "IKORE_SKY_E2E_QUERY";
const REPORT_PREFIX: &str = "FAKE_MCP_REPORT_JSON:";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve workspace root")
}

fn build_ikore_mcp_bridge() -> PathBuf {
    static BRIDGE_PATH: OnceLock<PathBuf> = OnceLock::new();
    BRIDGE_PATH
        .get_or_init(|| {
            let ws = workspace_root();
            let target_dir = ws.join("target/sky-skeleton-bridge");
            let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let output = Command::new(&cargo)
                .current_dir(&ws)
                .args([
                    "build",
                    "--locked",
                    "--offline",
                    "-p",
                    "ikore-mcp",
                    "--target-dir",
                ])
                .arg(&target_dir)
                .output()
                .expect("build ikore-mcp bridge binary");
            assert!(
                output.status.success(),
                "cargo build -p ikore-mcp failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let bin_name = if cfg!(windows) {
                "ikore-mcp.exe"
            } else {
                "ikore-mcp"
            };
            let bin_path = target_dir.join("debug").join(bin_name);
            assert!(
                bin_path.is_file(),
                "expected built bridge at {}",
                bin_path.display()
            );
            bin_path
        })
        .clone()
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dst dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from).expect("symlink_metadata");
        if meta.file_type().is_dir() {
            copy_dir_recursive(&from, &to);
        } else if meta.file_type().is_file() {
            fs::copy(&from, &to).expect("copy fixture file");
        }
    }
}

/// Extracts Star IDs from `observatory/**/*.md` (excluding `.sky/`) and finds the ID
/// of the Star whose prose contains `needle`, so assertions never hardcode fixture IDs.
fn scan_observatory_stars(checkout_root: &Path, needle: &str) -> (HashSet<String>, Option<String>) {
    let mut all_ids = HashSet::new();
    let mut matching_id = None;
    let obs = checkout_root.join("observatory");
    let mut stack = vec![obs];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read observatory dir") {
            let entry = entry.expect("obs entry");
            let path = entry.path();
            if path.is_dir() {
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'))
                {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .expect("read md")
                .replace("\r\n", "\n");
            let lines: Vec<&str> = raw.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                if let Some(rest) = lines[i].strip_prefix("> [!star] ")
                    && let Some((id_part, _)) = rest.split_once(" \u{00b7} ")
                {
                    let id = id_part.trim().to_owned();
                    all_ids.insert(id.clone());
                    let mut prose = String::new();
                    i += 1;
                    while i < lines.len() && lines[i].starts_with('>') {
                        prose.push_str(lines[i]);
                        prose.push(' ');
                        i += 1;
                    }
                    if prose.contains(needle) {
                        matching_id = Some(id);
                    }
                    continue;
                }
                i += 1;
            }
        }
    }
    (all_ids, matching_id)
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    let filter = format!("PID eq {pid}");
    let output = Command::new("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .output()
        .expect("query Windows process table via tasklist");
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.contains(&format!("\"{pid}\""))
}

#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_pid_alive(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("ikore-mcp bridge process PID {pid} did not exit within {timeout:?}");
}

fn run_one_fake_cli_session(
    bridge_path: &Path,
    checkout_root: &Path,
    log_path: &Path,
    query: &str,
) -> (
    FakeMcpClientReport,
    ikore_core::sky_host::skeleton::SkeletonSessionSummary,
    String,
) {
    let listener = start_skeleton_listener(SkeletonListenerConfig {
        checkout_root: checkout_root.to_path_buf(),
        log_path: Some(log_path.to_path_buf()),
        query_limit: 5,
    })
    .expect("start skeleton listener")
    .expect("listener must be active when IKORE_SKY_SKELETON=1");

    let token = listener.token().to_owned();
    let mcp_config = write_skeleton_mcp_config(&SkeletonMcpEndpoint {
        bridge_executable: bridge_path.to_path_buf(),
        token: token.clone(),
        pipe_name: listener.pipe_name().to_owned(),
    })
    .expect("write skeleton MCP config")
    .expect("config must be written when IKORE_SKY_SKELETON=1");

    let config_path = mcp_config.path().to_path_buf();
    let exe = env::current_exe().expect("current test exe");
    let output = Command::new(exe)
        .args([
            "--exact",
            "skeleton_end_to_end_with_fake_mcp_client",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_remove(SKY_SKELETON_SWITCH)
        .env(ROLE_ENV, "fake-cli")
        .env(CONFIG_ENV, &config_path)
        .env(QUERY_ENV, query)
        .output()
        .expect("spawn fake-cli child process");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fake-cli child failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );

    let json_line = stdout
        .lines()
        .find_map(|line| line.split_once(REPORT_PREFIX).map(|(_, rest)| rest))
        .unwrap_or_else(|| panic!("missing {REPORT_PREFIX} line in fake-cli stdout:\n{stdout}"));
    let report: FakeMcpClientReport =
        serde_json::from_str(json_line).expect("parse FakeMcpClientReport");

    // Verify by PID that ikore-mcp terminated after the fake-cli process exited.
    wait_for_pid_exit(report.bridge_pid, Duration::from_secs(5));

    let summary = listener
        .wait(Duration::from_secs(10))
        .expect("wait for skeleton listener summary");

    drop(mcp_config);
    assert!(
        !config_path.exists(),
        "temporary MCP config must be deleted on drop"
    );

    (report, summary, token)
}

#[test]
fn skeleton_end_to_end_with_fake_mcp_client() {
    match env::var(ROLE_ENV).ok().as_deref() {
        Some("fake-cli") => {
            let cfg_path = PathBuf::from(env::var(CONFIG_ENV).expect("missing MCP config env"));
            let query = env::var(QUERY_ENV).expect("missing query env");
            let report =
                run_fake_mcp_client(&cfg_path, &query).expect("fake MCP client conversation");
            println!(
                "\n{REPORT_PREFIX}{}",
                serde_json::to_string(&report).expect("serialize report")
            );
            return;
        }
        Some("host") => {}
        _ => {
            let exe = env::current_exe().expect("current test exe");
            let mut child = Command::new(exe)
                .args([
                    "--exact",
                    "skeleton_end_to_end_with_fake_mcp_client",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(SKY_SKELETON_SWITCH, "1")
                .env(ROLE_ENV, "host")
                .spawn()
                .expect("spawn host role subprocess");

            let deadline = Instant::now() + Duration::from_secs(120);
            let status = loop {
                if let Some(status) = child.try_wait().expect("poll host child") {
                    break status;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("skeleton_end_to_end_with_fake_mcp_client host child timed out (120s)");
                }
                thread::sleep(Duration::from_millis(50));
            };
            assert!(status.success(), "host role subprocess failed: {status:?}");
            return;
        }
    }

    // Host role (running with IKORE_SKY_SKELETON=1):
    let bridge_path = build_ikore_mcp_bridge();
    let checkout_dir = tempdir().expect("temp checkout dir");
    let log_dir = tempdir().expect("temp log dir");

    let fixtures_src = workspace_root().join("crates/ikore-sky/tests/fixtures");
    copy_dir_recursive(
        &fixtures_src.join("observatory"),
        &checkout_dir.path().join("observatory"),
    );
    copy_dir_recursive(
        &fixtures_src.join("code"),
        &checkout_dir.path().join("code"),
    );

    let (all_star_ids, shipping_star_id) =
        scan_observatory_stars(checkout_dir.path(), "Shipping is added");
    let expected_first_id = shipping_star_id
        .expect("copied fixture must contain a Star mentioning 'Shipping is added'");

    let log_path_1 = log_dir.path().join("session-1.jsonl");
    let (report_1, summary_1, token_1) = run_one_fake_cli_session(
        &bridge_path,
        checkout_dir.path(),
        &log_path_1,
        "how shipping is added",
    );

    assert_eq!(report_1.tools, vec!["search".to_owned()]);
    assert!(!report_1.is_error);
    assert_eq!(
        report_1.star_ids.first().map(String::as_str),
        Some(expected_first_id.as_str())
    );
    assert!(
        report_1.star_ids.iter().all(|id| all_star_ids.contains(id)),
        "every returned Star ID must exist in the copied fixtures"
    );
    assert!(summary_1.handshake_ok);
    assert_eq!(summary_1.tool_calls, 1);
    assert_eq!(summary_1.returned_star_ids, report_1.star_ids);

    let log_text_1 = fs::read_to_string(&log_path_1).expect("read session-1 log");
    assert!(log_text_1.contains("\"tools_call\""));
    assert!(!log_text_1.contains(&token_1));
    assert!(!log_text_1.contains("how shipping is added"));

    // Session 2: mutate Star ID and prose on disk and verify the MCP response changes with it.
    let order_md = checkout_dir.path().join("observatory/billing/order.md");
    let original_md = fs::read_to_string(&order_md).expect("read copied order.md");
    let new_star_id = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0W";
    let new_prose = "Shipping is added after customs duties.";
    let mutated_md = original_md
        .replace(&expected_first_id, new_star_id)
        .replace(
            "Shipping is added to the item subtotal when calculating an order total.",
            new_prose,
        );
    assert_ne!(original_md, mutated_md);
    fs::write(&order_md, mutated_md).expect("write mutated order.md");

    let log_path_2 = log_dir.path().join("session-2.jsonl");
    let (report_2, summary_2, token_2) = run_one_fake_cli_session(
        &bridge_path,
        checkout_dir.path(),
        &log_path_2,
        "how shipping is added",
    );

    assert!(!report_2.is_error);
    assert_eq!(
        report_2.star_ids.first().map(String::as_str),
        Some(new_star_id)
    );
    assert!(report_2.raw_search_text.contains(new_prose));
    assert!(!report_2.star_ids.contains(&expected_first_id));
    assert!(summary_2.handshake_ok);
    assert_eq!(summary_2.tool_calls, 1);
    assert_eq!(summary_2.returned_star_ids, report_2.star_ids);

    let log_text_2 = fs::read_to_string(&log_path_2).expect("read session-2 log");
    assert!(log_text_2.contains("\"tools_call\""));
    assert!(!log_text_2.contains(&token_2));
}

#[test]
fn skeleton_stays_disabled_when_env_switch_is_unset() {
    if env::var(ROLE_ENV).ok().as_deref() == Some("off-check") {
        let dir = tempdir().expect("tempdir");
        let listener = start_skeleton_listener(SkeletonListenerConfig {
            checkout_root: dir.path().to_path_buf(),
            log_path: None,
            query_limit: 5,
        })
        .expect("switch off listener");
        assert!(listener.is_none());

        let dummy_bridge = dir.path().join("ikore-mcp.exe");
        fs::write(&dummy_bridge, b"x").expect("dummy bridge");
        let cfg = write_skeleton_mcp_config(&SkeletonMcpEndpoint {
            bridge_executable: dummy_bridge,
            token: "tok_off".to_owned(),
            pipe_name: r"\\.\pipe\off".to_owned(),
        })
        .expect("switch off config");
        assert!(cfg.is_none());
        return;
    }

    let exe = env::current_exe().expect("current test exe");
    let output = Command::new(exe)
        .args([
            "--exact",
            "skeleton_stays_disabled_when_env_switch_is_unset",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_remove(SKY_SKELETON_SWITCH)
        .env(ROLE_ENV, "off-check")
        .output()
        .expect("spawn off-check child");
    assert!(
        output.status.success(),
        "off-check child failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
