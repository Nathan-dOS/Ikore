//! Layer `4.0` walking-skeleton CLI runner (`scripts/sky-skeleton-cli.ps1`).
//!
//! Runs the `sky_host::skeleton` IPC listener behind `IKORE_SKY_SKELETON=1`,
//! writes a temporary per-run MCP config pointing to `ikore-mcp`, and drives
//! either the `fake` in-repo MCP client or the hardened `claude` CLI backend.
//! With `--dry-run`, records the exact argv and redacted MCP config shape
//! without launching any CLI process.

#[path = "../tests/support/sky_fake_mcp_client.rs"]
mod sky_fake_mcp_client;

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{self, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use ikore_core::sky_host::skeleton::{
    SKY_SKELETON_SWITCH, SkeletonListenerConfig, SkeletonSessionSummary, sky_skeleton_switch_on,
    start_skeleton_listener,
};
use ikore_terminal::CliBackend;
use ikore_terminal::sky_skeleton::{
    SkeletonMcpEndpoint, build_skeleton_cli_launch, write_skeleton_mcp_config,
};
use serde_json::{Value, json};

use crate::sky_fake_mcp_client::run_fake_mcp_client;

const FAKE_CHILD_ENV: &str = "IKORE_SKY_CLI_FAKE_CHILD";
const FAKE_CONFIG_ENV: &str = "IKORE_SKY_CLI_FAKE_CONFIG";
const FAKE_QUERY_ENV: &str = "IKORE_SKY_CLI_FAKE_QUERY";

struct DriverArgs {
    checkout: PathBuf,
    bridge: PathBuf,
    backend: String,
    cli: Option<PathBuf>,
    prompt_file: PathBuf,
    out: PathBuf,
    timeout_secs: u64,
    query: String,
    query_limit: u32,
    dry_run: bool,
}

fn main() {
    if env::var(FAKE_CHILD_ENV).ok().as_deref() == Some("1") {
        if let Err(err) = run_fake_child() {
            eprintln!("fake-cli child error: {err:#}");
            process::exit(1);
        }
        return;
    }

    if !sky_skeleton_switch_on() {
        eprintln!(
            "Refusing to run sky_skeleton_cli: set {SKY_SKELETON_SWITCH}=1 explicitly to enable the Layer 4.0 skeleton."
        );
        process::exit(3);
    }

    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("argument error: {err:#}");
            process::exit(2);
        }
    };

    match run_driver(args) {
        Ok(true) => process::exit(0),
        Ok(false) => process::exit(1),
        Err(err) => {
            eprintln!("sky_skeleton_cli error: {err:#}");
            process::exit(1);
        }
    }
}

fn run_fake_child() -> anyhow::Result<()> {
    let cfg_path = PathBuf::from(env::var(FAKE_CONFIG_ENV).context("missing fake config env")?);
    let query = env::var(FAKE_QUERY_ENV).context("missing fake query env")?;
    let report = run_fake_mcp_client(&cfg_path, &query)?;
    let answer = report.star_ids.first().cloned().unwrap_or_default();
    let stream_event = json!({
        "type": "result",
        "subtype": "success",
        "is_error": report.is_error,
        "result": answer,
        "bridgePid": report.bridge_pid,
        "tools": report.tools,
        "starIds": report.star_ids
    });
    println!("{}", serde_json::to_string(&stream_event)?);
    Ok(())
}

fn parse_args() -> anyhow::Result<DriverArgs> {
    let mut checkout: Option<PathBuf> = None;
    let mut bridge: Option<PathBuf> = None;
    let mut backend: Option<String> = None;
    let mut cli: Option<PathBuf> = None;
    let mut prompt_file: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut timeout_secs: u64 = 180;
    let mut query = "how shipping is added".to_owned();
    let mut query_limit: u32 = 5;
    let mut dry_run = false;

    let mut iter = env::args().skip(1);
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--checkout" => checkout = Some(PathBuf::from(next_val(&mut iter, "--checkout")?)),
            "--bridge" => bridge = Some(PathBuf::from(next_val(&mut iter, "--bridge")?)),
            "--backend" => backend = Some(next_val(&mut iter, "--backend")?),
            "--cli" => cli = Some(PathBuf::from(next_val(&mut iter, "--cli")?)),
            "--prompt-file" => {
                prompt_file = Some(PathBuf::from(next_val(&mut iter, "--prompt-file")?))
            }
            "--out" => out = Some(PathBuf::from(next_val(&mut iter, "--out")?)),
            "--timeout-secs" => {
                timeout_secs = next_val(&mut iter, "--timeout-secs")?
                    .parse::<u64>()
                    .context("invalid --timeout-secs")?;
            }
            "--query" => query = next_val(&mut iter, "--query")?,
            "--query-limit" => {
                query_limit = next_val(&mut iter, "--query-limit")?
                    .parse::<u32>()
                    .context("invalid --query-limit")?;
            }
            "--dry-run" => dry_run = true,
            other => bail!("unknown argument: {other}"),
        }
    }

    Ok(DriverArgs {
        checkout: checkout.ok_or_else(|| anyhow!("--checkout is required"))?,
        bridge: bridge.ok_or_else(|| anyhow!("--bridge is required"))?,
        backend: backend.ok_or_else(|| anyhow!("--backend is required"))?,
        cli,
        prompt_file: prompt_file.ok_or_else(|| anyhow!("--prompt-file is required"))?,
        out: out.ok_or_else(|| anyhow!("--out is required"))?,
        timeout_secs,
        query,
        query_limit,
        dry_run,
    })
}

fn next_val(iter: &mut impl Iterator<Item = String>, flag: &str) -> anyhow::Result<String> {
    iter.next()
        .ok_or_else(|| anyhow!("missing value for {flag}"))
}

fn run_driver(args: DriverArgs) -> anyhow::Result<bool> {
    fs::create_dir_all(&args.out)
        .with_context(|| format!("create output dir {}", args.out.display()))?;
    let prompt = fs::read_to_string(&args.prompt_file)
        .with_context(|| format!("read prompt file {}", args.prompt_file.display()))?;

    if args.dry_run {
        return run_dry_run(&args, &prompt);
    }

    let listener_log = args.out.join("listener.jsonl");
    let listener = start_skeleton_listener(SkeletonListenerConfig {
        checkout_root: args.checkout.clone(),
        log_path: Some(listener_log.clone()),
        query_limit: args.query_limit,
    })?
    .ok_or_else(|| anyhow!("skeleton listener stayed disabled despite switch check"))?;

    let endpoint = SkeletonMcpEndpoint {
        bridge_executable: args.bridge.clone(),
        token: listener.token().to_owned(),
        pipe_name: listener.pipe_name().to_owned(),
    };

    let (cli_stdout, cli_stderr, cli_exit_code, timed_out) = match args.backend.as_str() {
        "fake" => {
            let mcp_cfg = write_skeleton_mcp_config(&endpoint)?
                .ok_or_else(|| anyhow!("skeleton MCP config returned None"))?;
            let exe = env::current_exe().context("resolve driver executable for fake backend")?;
            let mut cmd = Command::new(exe);
            cmd.current_dir(&args.checkout)
                .env_remove(SKY_SKELETON_SWITCH)
                .env(FAKE_CHILD_ENV, "1")
                .env(FAKE_CONFIG_ENV, mcp_cfg.path())
                .env(FAKE_QUERY_ENV, &args.query);
            let outcome =
                run_process_with_timeout(cmd, None, Duration::from_secs(args.timeout_secs))?;
            drop(mcp_cfg);
            outcome
        }
        "claude" => {
            let cli_path = args.cli.clone().ok_or_else(|| {
                anyhow!("--cli <path-to-claude> is required for --backend claude")
            })?;
            let launch =
                build_skeleton_cli_launch(CliBackend::Claude, cli_path, prompt, &endpoint)?
                    .ok_or_else(|| anyhow!("build_skeleton_cli_launch returned None"))?;
            let mut cmd = Command::new(&launch.spec.executable);
            cmd.args(&launch.spec.args)
                .current_dir(&args.checkout)
                .env_remove(SKY_SKELETON_SWITCH);
            for (k, v) in &launch.spec.environment {
                cmd.env(k, v);
            }
            let outcome = run_process_with_timeout(
                cmd,
                Some(launch.spec.stdin_payload.clone()),
                Duration::from_secs(args.timeout_secs),
            )?;
            drop(launch);
            outcome
        }
        other => bail!("unsupported backend '{other}' (expected 'claude' or 'fake')"),
    };

    fs::write(args.out.join("cli-stdout.txt"), &cli_stdout).context("write cli-stdout.txt")?;
    fs::write(args.out.join("cli-stderr.txt"), &cli_stderr).context("write cli-stderr.txt")?;

    let cli_answer = extract_cli_answer(&cli_stdout);
    fs::write(args.out.join("cli-answer.txt"), &cli_answer).context("write cli-answer.txt")?;

    let summary: SkeletonSessionSummary =
        listener.wait(Duration::from_secs(10)).unwrap_or_default();

    let matched_star_id = summary
        .returned_star_ids
        .iter()
        .find(|id| cli_answer.contains(id.as_str()))
        .cloned();

    let passed = !timed_out
        && cli_exit_code == Some(0)
        && summary.handshake_ok
        && summary.tool_calls >= 1
        && matched_star_id.is_some();

    let result_json = json!({
        "passed": passed,
        "backend": args.backend,
        "checkout": args.checkout.to_string_lossy(),
        "cliExitCode": cli_exit_code,
        "timedOut": timed_out,
        "handshakeOk": summary.handshake_ok,
        "toolCalls": summary.tool_calls,
        "returnedStarIds": summary.returned_star_ids,
        "matchedStarIdInAnswer": matched_star_id,
        "cliAnswer": cli_answer,
        "listenerLog": listener_log.to_string_lossy()
    });
    fs::write(
        args.out.join("result.json"),
        serde_json::to_string_pretty(&result_json)? + "\n",
    )
    .context("write result.json")?;

    Ok(passed)
}

fn run_dry_run(args: &DriverArgs, prompt: &str) -> anyhow::Result<bool> {
    let dummy_endpoint = SkeletonMcpEndpoint {
        bridge_executable: args.bridge.clone(),
        token: "DRY_RUN_PLACEHOLDER_TOKEN".to_owned(),
        pipe_name: r"\\.\pipe\ikore-sky-skeleton-<ephemeral-uuid>".to_owned(),
    };

    let payload = match args.backend.as_str() {
        "claude" => {
            let cli_path = args
                .cli
                .clone()
                .ok_or_else(|| anyhow!("--cli is required for --backend claude --dry-run"))?;
            let launch = build_skeleton_cli_launch(
                CliBackend::Claude,
                cli_path,
                prompt.to_owned(),
                &dummy_endpoint,
            )?
            .ok_or_else(|| anyhow!("build_skeleton_cli_launch returned None"))?;

            let raw_cfg = fs::read_to_string(launch.config.path())?;
            let mut cfg_val: Value = serde_json::from_str(&raw_cfg)?;
            if let Some(env_obj) = cfg_val
                .pointer_mut("/mcpServers/ikore/env")
                .and_then(Value::as_object_mut)
            {
                env_obj.insert(
                    "IKORE_MCP_TOKEN".to_owned(),
                    Value::String("<REDACTED_256_BIT_HEX_TOKEN>".to_owned()),
                );
            }

            let cfg_path_str = launch.config.path().to_string_lossy().into_owned();
            let display_args: Vec<String> = launch
                .spec
                .args
                .iter()
                .map(|a| {
                    if a == &cfg_path_str {
                        "<TEMP_MCP_CONFIG_JSON>".to_owned()
                    } else {
                        a.clone()
                    }
                })
                .collect();

            json!({
                "dryRun": true,
                "backend": "claude",
                "executable": launch.spec.executable.to_string_lossy(),
                "args": display_args,
                "env": launch.spec.environment,
                "cwd": args.checkout.to_string_lossy(),
                "stdinPrompt": prompt,
                "redactedMcpConfig": cfg_val,
                "timeoutSecs": args.timeout_secs
            })
        }
        "fake" => json!({
            "dryRun": true,
            "backend": "fake",
            "cwd": args.checkout.to_string_lossy(),
            "query": args.query,
            "timeoutSecs": args.timeout_secs
        }),
        other => bail!("unsupported backend '{other}'"),
    };

    let out_file = args.out.join("dry-run.json");
    fs::write(&out_file, serde_json::to_string_pretty(&payload)? + "\n")
        .with_context(|| format!("write {}", out_file.display()))?;
    println!("{}", serde_json::to_string_pretty(&payload)?);
    Ok(true)
}

fn run_process_with_timeout(
    mut cmd: Command,
    stdin_payload: Option<Vec<u8>>,
    timeout: Duration,
) -> anyhow::Result<(String, String, Option<i32>, bool)> {
    cmd.stdin(if stdin_payload.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("spawn CLI process")?;

    if let Some(payload) = stdin_payload
        && let Some(mut child_stdin) = child.stdin.take()
    {
        thread::spawn(move || {
            let _ = child_stdin.write_all(&payload);
            let _ = child_stdin.flush();
        });
    }

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().context("poll CLI process")? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(50));
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let exit_code = status.and_then(|s| s.code());

    Ok((stdout, stderr, exit_code, timed_out))
}

fn extract_cli_answer(stdout: &str) -> String {
    let mut last_result: Option<String> = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed)
            && val.get("type").and_then(Value::as_str) == Some("result")
            && let Some(text) = val.get("result").and_then(Value::as_str)
        {
            last_result = Some(text.to_owned());
        }
    }
    last_result.unwrap_or_else(|| stdout.trim().to_owned())
}
