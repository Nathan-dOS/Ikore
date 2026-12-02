//! Shared fake MCP CLI client helper used by the Layer `4.0` integration test
//! and the `sky_skeleton_cli` example driver (`-Backend fake`).
//!
//! Reads a generated `--mcp-config` JSON file, spawns the configured `ikore-mcp`
//! binary with its `env`, runs `initialize` -> `notifications/initialized` ->
//! `tools/list` -> `tools/call search`, and closes stdio without killing the
//! bridge so callers can verify the bridge exits cleanly on parent EOF.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, anyhow, bail};
use ikore_sky::search::SearchResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeMcpClientReport {
    pub bridge_pid: u32,
    pub tools: Vec<String>,
    pub star_ids: Vec<String>,
    pub is_error: bool,
    pub raw_search_text: String,
}

pub fn run_fake_mcp_client(
    mcp_config_path: &Path,
    query: &str,
) -> anyhow::Result<FakeMcpClientReport> {
    let raw_cfg = fs::read_to_string(mcp_config_path)
        .with_context(|| format!("read MCP config {}", mcp_config_path.display()))?;
    let cfg: Value = serde_json::from_str(&raw_cfg).context("parse MCP config JSON")?;
    let server = cfg
        .pointer("/mcpServers/ikore")
        .ok_or_else(|| anyhow!("missing mcpServers.ikore in MCP config"))?;

    let command_path = server
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing mcpServers.ikore.command"))?;
    let args: Vec<String> = server
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let mut cmd = Command::new(command_path);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(env_obj) = server.get("env").and_then(Value::as_object) {
        for (k, v) in env_obj {
            if let Some(val) = v.as_str() {
                cmd.env(k, val);
            }
        }
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawn ikore-mcp bridge at {command_path}"))?;
    let bridge_pid = child.id();

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("missing bridge stdin pipe"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("missing bridge stdout pipe"))?;
    let mut reader = BufReader::new(stdout);

    // 1. initialize
    send_frame(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {
                    "name": "ikore-fake-mcp-cli",
                    "version": "0.1.0"
                }
            }
        }),
    )?;
    let init_resp = read_frame(&mut reader, "initialize")?;
    if init_resp.get("id") != Some(&json!(1)) {
        bail!("unexpected initialize id: {init_resp}");
    }
    if init_resp
        .pointer("/result/serverInfo/name")
        .and_then(Value::as_str)
        != Some("ikore")
    {
        bail!("unexpected initialize serverInfo: {init_resp}");
    }

    // 2. notifications/initialized
    send_frame(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )?;

    // 3. tools/list
    send_frame(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    )?;
    let list_resp = read_frame(&mut reader, "tools/list")?;
    if list_resp.get("id") != Some(&json!(2)) {
        bail!("unexpected tools/list id: {list_resp}");
    }
    let tools: Vec<String> = list_resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing result.tools in tools/list: {list_resp}"))?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();

    // 4. tools/call search (project scope)
    send_frame(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "search",
                "arguments": {
                    "queries": [
                        {
                            "type": "project",
                            "query": query
                        }
                    ]
                }
            }
        }),
    )?;
    let call_resp = read_frame(&mut reader, "tools/call")?;
    if call_resp.get("id") != Some(&json!(3)) {
        bail!("unexpected tools/call id: {call_resp}");
    }
    let is_error = call_resp
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let raw_search_text = call_resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing result.content[0].text in tools/call: {call_resp}"))?
        .to_owned();

    let star_ids = if is_error {
        Vec::new()
    } else {
        let parsed: SearchResponse =
            serde_json::from_str(&raw_search_text).context("parse SearchResponse JSON")?;
        let mut ids = Vec::new();
        for group in &parsed.results {
            for star in &group.stars {
                ids.push(star.id.0.clone());
            }
        }
        ids
    };

    // Intentionally drop stdio handles and `child` WITHOUT killing `ikore-mcp`:
    // when this fake-CLI process exits, the OS closes stdin and `ikore-mcp` must exit on its own.
    drop(stdin);
    drop(reader);
    drop(child);

    Ok(FakeMcpClientReport {
        bridge_pid,
        tools,
        star_ids,
        is_error,
        raw_search_text,
    })
}

fn send_frame(stdin: &mut impl Write, frame: &Value) -> anyhow::Result<()> {
    let encoded = serde_json::to_string(frame).context("serialize JSON-RPC frame")?;
    stdin
        .write_all(encoded.as_bytes())
        .context("write frame to ikore-mcp stdin")?;
    stdin
        .write_all(b"\n")
        .context("write LF terminator to ikore-mcp stdin")?;
    stdin.flush().context("flush ikore-mcp stdin")?;
    Ok(())
}

fn read_frame(reader: &mut impl BufRead, label: &str) -> anyhow::Result<Value> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .with_context(|| format!("read {label} response line from ikore-mcp"))?;
    if n == 0 {
        bail!("unexpected EOF from ikore-mcp while awaiting {label} response");
    }
    serde_json::from_str(line.trim())
        .with_context(|| format!("parse {label} JSON-RPC response: {line}"))
}
