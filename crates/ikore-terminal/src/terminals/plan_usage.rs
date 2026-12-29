//! The global Connections page model, and the two collectors of the plan-quota meter that ask the
//! CLI itself (ADR-028): Codex's `app-server` and Claude Code's `get_usage`.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::{
    CliAvailability, CliBackend, ProcessTreeJob, copy_safe_environment, secure_probe_spec,
};
use crate::quota::sources::{claude_usage_reading, codex_scope, epoch_seconds};
use crate::quota::{
    BackendQuota, QuotaOverview, QuotaReading, QuotaWindow, UnavailableReason, model::MAX_WINDOWS,
};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const MAX_LIMIT_GROUPS: usize = 16;
const USAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a CLI has to leave by itself once nobody talks to it.
const LEAVE_WITHIN: Duration = Duration::from_secs(15);

/// One CLI on the global Connections page: its discovery state and its plan usage.
#[derive(Debug, Clone)]
pub struct CliConnectionStatus {
    pub availability: CliAvailability,
    /// `None` for CLIs the plan-quota meter does not cover.
    pub quota: Option<BackendQuota>,
}

#[derive(Debug, Clone)]
pub struct CliConnectionsSnapshot {
    pub connections: Vec<CliConnectionStatus>,
    pub overview: QuotaOverview,
    pub checked_at: String,
}

pub(super) fn connections(
    discovery: Vec<CliAvailability>,
    overview: QuotaOverview,
) -> CliConnectionsSnapshot {
    let connections = discovery
        .into_iter()
        // Custom executables belong to individual agent configurations, not a global login.
        .filter(|availability| availability.backend != CliBackend::Custom)
        .map(|availability| CliConnectionStatus {
            quota: overview.backend(availability.backend).cloned(),
            availability,
        })
        .collect();
    CliConnectionsSnapshot {
        connections,
        checked_at: overview.checked_at.to_rfc3339(),
        overview,
    }
}
/// One `account/rateLimits/read` exchange with the CLI's own stdio app-server: no thread, no
/// model turn, no credential read by the host.
pub(crate) async fn read_codex_app_server_usage(
    executable: &Path,
) -> Result<QuotaReading, UnavailableReason> {
    codex_usage(executable)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => UnavailableReason::UnexpectedResponse,
            _ => UnavailableReason::SourceFailed,
        })
}

/// One `get_usage` exchange with the developer's own Claude Code: no message to a model, no tool,
/// no settings of the project, no session kept, no credential read by the host.
pub(crate) async fn read_claude_usage(
    executable: &Path,
) -> Result<QuotaReading, UnavailableReason> {
    claude_usage(executable, USAGE_TIMEOUT)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => UnavailableReason::UnexpectedResponse,
            _ => UnavailableReason::SourceFailed,
        })
}

const CLAUDE_USAGE_ARGUMENTS: [&str; 14] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--no-chrome",
    "--disable-slash-commands",
    "--no-session-persistence",
    "--setting-sources",
    "",
];

async fn claude_usage(executable: &Path, deadline: Duration) -> std::io::Result<QuotaReading> {
    let arguments = CLAUDE_USAGE_ARGUMENTS.map(str::to_owned).to_vec();
    exchange(
        CliBackend::Claude,
        executable,
        arguments,
        deadline,
        |stdin, stdout| Box::pin(read_claude_reply(stdin, stdout)),
    )
    .await
}

async fn codex_usage(executable: &Path) -> std::io::Result<QuotaReading> {
    exchange(
        CliBackend::Codex,
        executable,
        vec!["app-server".into()],
        USAGE_TIMEOUT,
        |stdin, stdout| Box::pin(read_codex_usage(stdin, stdout)),
    )
    .await
}

type Conversation = futures::future::BoxFuture<'static, std::io::Result<QuotaReading>>;

/// Starts the CLI in a folder of its own, holds one conversation and lets it leave.
///
/// A CLI renews its own sign-in when it has to, and the provider takes the old one back at once.
/// Ended before it writes the new one, it would sign the developer out. So it is never ended with
/// the conversation nor with the app: its input closes, and only one that stays is made to go.
async fn exchange(
    backend: CliBackend,
    executable: &Path,
    arguments: Vec<String>,
    deadline: Duration,
    talk: impl FnOnce(ChildStdin, ChildStdout) -> Conversation,
) -> std::io::Result<QuotaReading> {
    let spec = secure_probe_spec(backend, executable, arguments).await?;
    let directory = tempfile::tempdir()?;
    let mut command = Command::new(&spec.executable);
    command
        .args(&spec.args)
        .current_dir(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear();
    copy_safe_environment(&mut command);
    if backend == CliBackend::Claude {
        // It leaves a folder in the temporary one; there it goes away with the exchange.
        command
            .env("TEMP", directory.path())
            .env("TMP", directory.path());
    }
    for (name, value) in &spec.environment {
        command.env(name, value);
    }
    let (mut child, process_tree) =
        ProcessTreeJob::spawn_to_finish(&mut command).map_err(std::io::Error::from)?;
    let stdin = child.stdin.take().ok_or_else(invalid_response)?;
    let stdout = child.stdout.take().ok_or_else(invalid_response)?;
    let result = tokio::time::timeout(deadline, talk(stdin, stdout)).await;
    // The conversation took both ends with it: the CLI sees that its input closed.
    tokio::spawn(async move {
        if tokio::time::timeout(LEAVE_WITHIN, child.wait())
            .await
            .is_err()
        {
            process_tree.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        drop(directory);
    });
    result.map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "Plan usage timed out"))?
}

async fn read_codex_usage(
    mut stdin: impl AsyncWrite + Unpin,
    stdout: impl AsyncRead + Unpin,
) -> std::io::Result<QuotaReading> {
    // One budget across all notifications and replies, including an unterminated line.
    let mut reader = BufReader::new(stdout.take(MAX_RESPONSE_BYTES + 1));
    let mut budget = MAX_RESPONSE_BYTES as usize;
    send(
        &mut stdin,
        json!({"id": 1, "method": "initialize", "params": {
            "clientInfo": {"name": "ikore", "version": env!("CARGO_PKG_VERSION")}
        }}),
    )
    .await?;
    reply(&mut reader, &mut budget, 1).await?;
    send(&mut stdin, json!({"method": "initialized"})).await?;
    send(
        &mut stdin,
        json!({"id": 2, "method": "account/rateLimits/read"}),
    )
    .await?;
    let result = reply(&mut reader, &mut budget, 2).await?;
    parse_codex_usage(result)
}

/// Sends the request and reads until its reply; whatever else the CLI says on the way is skipped.
async fn read_claude_reply(
    mut stdin: impl AsyncWrite + Unpin,
    stdout: impl AsyncRead + Unpin,
) -> std::io::Result<QuotaReading> {
    let id = uuid::Uuid::new_v4().to_string();
    send(
        &mut stdin,
        json!({"type": "control_request", "request_id": id, "request": {
            "subtype": "get_usage", "skip_behaviors": true
        }}),
    )
    .await?;
    let mut reader = BufReader::new(stdout.take(MAX_RESPONSE_BYTES + 1));
    let mut budget = MAX_RESPONSE_BYTES as usize;
    loop {
        let mut line = Vec::new();
        let read = reader.read_until(b'\n', &mut line).await?;
        if read == 0 || read > budget {
            return Err(invalid_response());
        }
        budget -= read;
        let mut frame: Value = serde_json::from_slice(&line).map_err(|_| invalid_response())?;
        if frame["type"] != "control_response" || frame["response"]["request_id"] != id.as_str() {
            continue;
        }
        let response = &mut frame["response"];
        if response["subtype"] != "success" {
            return Err(invalid_response());
        }
        return claude_usage_reading(response["response"].take()).map_err(|_| invalid_response());
    }
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), value: Value) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await
}

async fn reply(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    budget: &mut usize,
    id: u64,
) -> std::io::Result<Value> {
    loop {
        let mut line = Vec::new();
        let read = reader.read_until(b'\n', &mut line).await?;
        if read == 0 || read > *budget {
            return Err(invalid_response());
        }
        *budget -= read;
        let value: Value = serde_json::from_slice(&line).map_err(|_| invalid_response())?;
        if value.get("id").and_then(Value::as_u64) == Some(id) {
            if value.get("error").is_some() {
                return Err(invalid_response());
            }
            return value.get("result").cloned().ok_or_else(invalid_response);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitsResponse {
    rate_limits: RateLimits,
    rate_limits_by_limit_id: Option<BTreeMap<String, RateLimits>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimits {
    limit_id: Option<String>,
    limit_name: Option<String>,
    plan_type: Option<String>,
    primary: Option<RateWindow>,
    secondary: Option<RateWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateWindow {
    used_percent: u8,
    window_duration_mins: Option<u32>,
    resets_at: Option<i64>,
}

fn parse_codex_usage(value: Value) -> std::io::Result<QuotaReading> {
    let response: RateLimitsResponse =
        serde_json::from_value(value).map_err(|_| invalid_response())?;
    let groups = match response.rate_limits_by_limit_id {
        Some(groups) if !groups.is_empty() => groups,
        _ => BTreeMap::from([("codex".to_string(), response.rate_limits)]),
    };
    let mut usage = QuotaReading {
        plan: None,
        windows: Vec::new(),
        model_limits: None,
        observed_at: None,
    };
    for (id, limits) in groups.into_iter().take(MAX_LIMIT_GROUPS) {
        if usage.plan.is_none() {
            usage.plan = limits.plan_type;
        }
        let scope = codex_scope(
            Some(limits.limit_id.as_deref().unwrap_or(&id)),
            limits.limit_name.as_deref(),
        );
        for window in [limits.primary, limits.secondary].into_iter().flatten() {
            let resets_at = window
                .resets_at
                .map(epoch_seconds)
                .transpose()
                .map_err(|_| invalid_response())?;
            usage.windows.push(
                QuotaWindow::new(
                    scope.as_deref(),
                    f64::from(window.used_percent),
                    window.window_duration_mins,
                    resets_at,
                )
                .map_err(|_| invalid_response())?,
            );
        }
    }
    usage.windows.truncate(MAX_WINDOWS);
    Ok(usage)
}

fn invalid_response() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, "Plan usage is unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_plan_usage_prefers_all_metered_groups_and_preserves_zero_and_exhaustion() {
        let usage = parse_codex_usage(json!({
            "rateLimits": {"primary": {"usedPercent": 45}},
            "rateLimitsByLimitId": {
                "codex": {"planType": "plus", "primary": {
                    "usedPercent": 0, "windowDurationMins": 300, "resetsAt": 2000000000
                }, "secondary": {"usedPercent": 100, "windowDurationMins": 10080}},
                "other": {"primary": {"usedPercent": 25, "windowDurationMins": 60}}
            }
        }))
        .unwrap();
        assert_eq!(usage.plan.as_deref(), Some("plus"));
        assert_eq!(usage.windows.len(), 3);
        assert_eq!(usage.windows[0].label(), "5h");
        assert_eq!(usage.windows[0].scope, None);
        assert_eq!(usage.windows[0].used_percent, 0.0);
        assert!(usage.windows[0].resets_at.is_some());
        assert_eq!(usage.windows[1].label(), "Weekly");
        assert!(usage.windows[1].is_exhausted());
        assert_eq!(usage.windows[2].scope.as_deref(), Some("other"));
    }

    #[test]
    fn codex_plan_usage_handles_legacy_and_unavailable_windows_without_guessing() {
        for extra in [json!(null), json!({})] {
            let usage = parse_codex_usage(json!({
                "rateLimits": {"primary": {"usedPercent": 12}},
                "rateLimitsByLimitId": extra
            }))
            .unwrap();
            assert_eq!(usage.windows[0].window_minutes, None);
            assert_eq!(usage.windows[0].label(), "Limit");
            assert_eq!(usage.windows[0].used_percent, 12.0);
        }
        assert!(
            parse_codex_usage(json!({"rateLimits": {}}))
                .unwrap()
                .windows
                .is_empty()
        );
        for invalid in [json!(-1), json!(101), json!(12.5), json!("12")] {
            assert!(
                parse_codex_usage(json!({
                    "rateLimits": {"primary": {"usedPercent": invalid}}
                }))
                .is_err()
            );
        }
        assert!(
            parse_codex_usage(json!({"rateLimits": {"primary": {
                "usedPercent": 1, "resetsAt": i64::MAX
            }}}))
            .is_err()
        );
        assert!(
            parse_codex_usage(json!({"rateLimits": {"primary": {
                "usedPercent": 1, "windowDurationMins": 0
            }}}))
            .is_err()
        );
    }

    #[tokio::test]
    async fn codex_usage_initializes_then_reads_limits_without_creating_a_thread() {
        let (client, server) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(client);
        let server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut reader = BufReader::new(read);
            for method in ["initialize", "initialized", "account/rateLimits/read"] {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["method"], method);
                if method == "initialize" {
                    send(&mut write, json!({"id": 1, "result": {}}))
                        .await
                        .unwrap();
                } else if method == "account/rateLimits/read" {
                    send(
                        &mut write,
                        json!({"method": "account/rateLimits/updated", "params": {}}),
                    )
                    .await
                    .unwrap();
                    send(
                        &mut write,
                        json!({"id": 2, "result": {"rateLimits": {
                            "primary": {"usedPercent": 20, "windowDurationMins": 300}
                        }}}),
                    )
                    .await
                    .unwrap();
                }
            }
        });
        let usage = read_codex_usage(write, read).await.unwrap();
        assert_eq!(usage.windows[0].used_percent, 20.0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn codex_usage_rejects_oversized_and_error_replies() {
        let oversized = vec![b'x'; MAX_RESPONSE_BYTES as usize + 10];
        assert!(
            read_codex_usage(tokio::io::sink(), oversized.as_slice())
                .await
                .is_err()
        );
        let error = b"{\"id\":1,\"error\":{\"message\":\"sensitive account details\"}}\n";
        let error = read_codex_usage(tokio::io::sink(), &error[..])
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("sensitive"));
    }

    async fn claude_replies(reply: impl Fn(&str) -> String) -> std::io::Result<QuotaReading> {
        let (client, server) = tokio::io::duplex(256 * 1024);
        let (read, write) = tokio::io::split(client);
        let answer = async move {
            let (read, mut write) = tokio::io::split(server);
            let mut line = String::new();
            BufReader::new(read).read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["type"], "control_request");
            assert_eq!(request["request"]["subtype"], "get_usage");
            assert_eq!(request["request"]["skip_behaviors"], true);
            let id = request["request_id"].as_str().unwrap();
            let _ = write.write_all(reply(id).as_bytes()).await;
            let _ = write.shutdown().await;
        };
        tokio::join!(read_claude_reply(write, read), answer).0
    }

    fn usage_body() -> Value {
        serde_json::from_str(&crate::quota::fixture("claude/usage-request.json")).unwrap()
    }

    fn control_response(id: &str, subtype: &str) -> String {
        json!({"type": "control_response", "response": {
            "subtype": subtype, "request_id": id, "response": usage_body()
        }})
        .to_string()
    }

    #[tokio::test]
    async fn claude_usage_asks_once_and_skips_what_is_not_the_reply() {
        let usage = claude_replies(|id| {
            format!(
                "{}\n{}\n{}\n",
                r#"{"type":"system","subtype":"init"}"#,
                control_response("another", "error"),
                control_response(id, "success"),
            )
        })
        .await
        .unwrap();
        assert_eq!(usage.plan.as_deref(), Some("Max"));
        assert_eq!(usage.windows[0].used_percent, 40.0);
        assert_eq!(usage.model_limits.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn claude_usage_refuses_cut_oversized_and_failed_replies() {
        type Reply = fn(&str) -> String;
        let replies: [(&str, Reply); 5] = [
            ("nothing", |_| String::new()),
            ("cut", |id| {
                let reply = control_response(id, "success");
                reply[..reply.len() / 2].to_owned()
            }),
            ("too large", |id| {
                format!(
                    "{{\"type\":\"system\",\"text\":\"{}\"}}\n{}\n",
                    "x".repeat(MAX_RESPONSE_BYTES as usize),
                    control_response(id, "success")
                )
            }),
            ("refused", |id| {
                format!("{}\n", control_response(id, "error"))
            }),
            ("prose", |_| "Welcome to the new CLI!\n".into()),
        ];
        for (name, reply) in replies {
            let error = claude_replies(reply).await.unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{name}");
        }
    }

    #[tokio::test]
    #[ignore = "requires an installed Codex CLI and a signed-in subscription account"]
    async fn codex_plan_usage_live_read() {
        let cli = super::super::discover_clis()
            .into_iter()
            .find(|cli| cli.backend == CliBackend::Codex)
            .unwrap();
        let started = std::time::Instant::now();
        let usage = codex_usage(cli.executable_path.as_deref().expect("Codex installed"))
            .await
            .unwrap();
        // Spike S1: latency of one app-server exchange, and the window shapes it returns.
        println!(
            "S1 app-server: elapsed_ms={} plan={:?} windows={:?}",
            started.elapsed().as_millis(),
            usage.plan,
            usage
                .windows
                .iter()
                .map(|window| (
                    window.scope.clone(),
                    window.window_minutes,
                    window.resets_at.is_some()
                ))
                .collect::<Vec<_>>()
        );
        assert!(!usage.windows.is_empty());
    }
}
