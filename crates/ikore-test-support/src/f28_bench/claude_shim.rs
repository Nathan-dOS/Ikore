//! The wrapper around the `claude` CLI of a live measurement (`F28-Q117`).
//!
//! `f28_bench` copies itself as `claude` in front of `PATH`. The product finds it like
//! any install, and the copy forwards each call to the real CLI. It refuses any other
//! model, records the arguments and the names of the session variables it received, and
//! reads the observed model, the usage and the plan windows from the CLI's own stream.
//! It records no prompt, answer or variable value.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The only model of the series.
pub const CLAUDE_MODEL: &str = "claude-haiku-5-5";
/// The only effort of the series, for every role.
pub const CLAUDE_EFFORT: &str = "medium";
const CONFIG_FILE: &str = "claude-shim.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ShimConfig {
    real_claude: PathBuf,
    telemetry: PathBuf,
    quota: PathBuf,
    quota_flag: PathBuf,
}

/// The model the CLI reports, when it is the authorized one (a dated snapshot counts).
pub fn is_authorized_model(model: &str) -> bool {
    model == CLAUDE_MODEL
        || model.strip_prefix(CLAUDE_MODEL).is_some_and(|rest| {
            rest.starts_with('-') && rest[1..].bytes().all(|b| b.is_ascii_digit())
        })
}

fn is_quota_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "hit your limit",
        "usage limit",
        "rate limit",
        "rate_limit_error",
        "limit reached",
        "out of extra usage",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn append(path: &Path, record: &Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        // One write per record: concurrent calls append to the same file.
        let _ = file.write_all(format!("{record}\n").as_bytes());
    }
}

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// The arguments as recorded: a schema or a settings document is replaced by its size.
fn recorded_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut bulky = false;
    for arg in args {
        if bulky || arg.len() > 160 {
            out.push(format!("<{} bytes>", arg.len()));
        } else {
            out.push(arg.clone());
        }
        bulky = matches!(
            arg.as_str(),
            "--json-schema" | "--settings" | "--mcp-config"
        );
    }
    out
}

/// What one stream line says, without its text.
fn observe(line: &str, invocation: &str) -> Vec<Value> {
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
    let mut out = Vec::new();
    match kind {
        "system" if value.get("subtype").and_then(Value::as_str) == Some("init") => {
            out.push(json!({"kind":"init","invocation":invocation,"model":value.get("model"),
                "cliVersion":value.get("claude_code_version"),"apiKeySource":value.get("apiKeySource"),
                "mcpServers":value.get("mcp_servers").and_then(Value::as_array).map(|servers|
                    servers.iter().map(|s| json!({"name":s.get("name"),"status":s.get("status")})).collect::<Vec<_>>())}));
        }
        "rate_limit_event" => {
            out.push(
                json!({"kind":"quota","invocation":invocation,"info":value.get("rate_limit_info")}),
            );
        }
        "assistant" => {
            if let Some(message) = value.get("message") {
                out.push(
                    json!({"kind":"message","invocation":invocation,"id":message.get("id"),
                    "model":message.get("model"),"usage":message.get("usage")}),
                );
            }
        }
        "stream_event" => {
            let event = value.pointer("/event/type").and_then(Value::as_str);
            if event == Some("message_start") {
                if let Some(message) = value.pointer("/event/message") {
                    out.push(
                        json!({"kind":"message","invocation":invocation,"id":message.get("id"),
                        "model":message.get("model"),"usage":message.get("usage")}),
                    );
                }
            } else if event == Some("message_delta") {
                // The delta names no message: it closes the latest one of the call.
                out.push(json!({"kind":"delta","invocation":invocation,
                    "usage":value.pointer("/event/usage")}));
            }
        }
        "result" => {
            out.push(json!({"kind":"result","invocation":invocation,
                "subtype":value.get("subtype"),"isError":value.get("is_error"),
                "numTurns":value.get("num_turns"),"usage":value.get("usage"),
                "modelUsage":value.get("modelUsage")}));
        }
        _ => {}
    }
    out
}

/// Entry point when `f28_bench` runs as `claude`.
pub fn run_claude_shim() -> ExitCode {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return ExitCode::FAILURE;
    };
    let Ok(cfg) = std::fs::read_to_string(dir.join(CONFIG_FILE))
        .map_err(|e| e.to_string())
        .and_then(|raw| serde_json::from_str::<ShimConfig>(&raw).map_err(|e| e.to_string()))
    else {
        eprintln!("claude-shim: missing or invalid {CONFIG_FILE}");
        return ExitCode::FAILURE;
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = |status: std::io::Result<std::process::ExitStatus>| match status {
        Ok(status) => ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
        Err(_) => ExitCode::FAILURE,
    };
    // `claude -p /usage` is a local plan reading, not a model call.
    if !args.iter().any(|a| a == "-p" || a == "--print")
        || value_after(&args, "-p") == Some("/usage")
    {
        return code(Command::new(&cfg.real_claude).args(&args).status());
    }

    let invocation = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let env_names: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| {
            let upper = name.to_ascii_uppercase();
            upper.starts_with("ANTHROPIC")
                || upper.starts_with("CLAUDE")
                || upper == "MAX_THINKING_TOKENS"
        })
        .collect();
    let model = value_after(&args, "--model");
    let effort = value_after(&args, "--effort");
    append(
        &cfg.telemetry,
        &json!({"kind":"invocation","invocation":invocation,"args":recorded_args(&args),
            "model":model,"effort":effort,
            "maxThinkingTokens":std::env::var("MAX_THINKING_TOKENS").ok(),
            "envNames":env_names,"sky":args.iter().any(|a| a == "--mcp-config")}),
    );
    if model != Some(CLAUDE_MODEL) || effort != Some(CLAUDE_EFFORT) {
        append(
            &cfg.telemetry,
            &json!({"kind":"refused","invocation":invocation,"model":model,"effort":effort}),
        );
        eprintln!("claude-shim: refused model {model:?} at effort {effort:?}");
        return ExitCode::from(2);
    }

    let Ok(mut child) = Command::new(&cfg.real_claude)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        eprintln!("claude-shim: the CLI did not start");
        return ExitCode::FAILURE;
    };
    let mut stdin = child.stdin.take();
    let input = std::thread::spawn(move || {
        if let Some(writer) = stdin.as_mut() {
            let _ = std::io::copy(&mut std::io::stdin().lock(), writer);
        }
    });
    let stderr = child.stderr.take();
    let flag = cfg.quota_flag.clone();
    let errors = std::thread::spawn(move || {
        let Some(pipe) = stderr else { return };
        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if is_quota_text(&line) {
                let _ = std::fs::write(&flag, "stderr");
            }
            let _ = std::io::stderr().write_all(line.as_bytes());
            line.clear();
        }
    });
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut out = std::io::stdout();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            for record in observe(&line, &invocation) {
                if record["kind"] == "quota" {
                    let observed = json!({"observedAt":chrono::Utc::now().to_rfc3339(),
                        "source":"claude rate_limit_event","info":record["info"]});
                    let _ = std::fs::write(&cfg.quota, observed.to_string());
                    if record["info"]["status"] == "rejected" {
                        let _ = std::fs::write(&cfg.quota_flag, "rejected");
                    }
                }
                // Only an error result can carry the provider's refusal.
                if record["kind"] == "result" && record["isError"] == true && is_quota_text(&line) {
                    let _ = std::fs::write(&cfg.quota_flag, "result");
                }
                append(&cfg.telemetry, &record);
            }
            let _ = out.write_all(line.as_bytes());
            let _ = out.flush();
            line.clear();
        }
    }
    let _ = input.join();
    let _ = errors.join();
    code(child.wait())
}

/// Token counts by type. The CLI reports thinking inside `output`; `reasoning` is that part.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    /// Every token the plan meters; `reasoning` is already inside `output`.
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
            .saturating_add(self.output)
    }

    fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }

    fn max(&mut self, other: Self) {
        self.input = self.input.max(other.input);
        self.cache_read = self.cache_read.max(other.cache_read);
        self.cache_write = self.cache_write.max(other.cache_write);
        self.output = self.output.max(other.output);
        self.reasoning = self.reasoning.max(other.reasoning);
    }

    /// From a `usage` object (snake case) or a `modelUsage` entry (camel case).
    fn read(usage: &Value) -> Self {
        let n = |names: [&str; 2]| {
            names
                .iter()
                .find_map(|name| usage.get(name).and_then(Value::as_u64))
                .unwrap_or(0)
        };
        let reasoning = usage
            .pointer("/output_tokens_details/thinking_tokens")
            .and_then(Value::as_u64)
            .or_else(|| usage.get("thinkingTokens").and_then(Value::as_u64))
            .unwrap_or(0);
        Self {
            input: n(["input_tokens", "inputTokens"]),
            cache_read: n(["cache_read_input_tokens", "cacheReadInputTokens"]),
            cache_write: n(["cache_creation_input_tokens", "cacheCreationInputTokens"]),
            output: n(["output_tokens", "outputTokens"]),
            reasoning,
        }
    }
}

/// What the telemetry of one cell adds up to.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub calls: usize,
    /// Calls that ended with the CLI's `result` record.
    pub completed_calls: usize,
    pub tokens: Tokens,
    /// Every model name the CLI reported, `<synthetic>` notices excluded.
    pub models: BTreeSet<String>,
    pub refused_models: BTreeSet<String>,
    pub efforts: BTreeSet<String>,
    pub thinking_budgets: BTreeSet<String>,
    pub session_variables: BTreeSet<String>,
    pub sky_calls: usize,
}

impl Summary {
    /// A model outside the series, asked for or reported, or a refused call.
    pub fn divergence(&self) -> Option<String> {
        self.refused_models
            .iter()
            .chain(self.models.iter().filter(|m| !is_authorized_model(m)))
            .next()
            .cloned()
    }
}

/// Folds the records of the shim. A finished call counts its `result`; an unfinished one
/// the highest usage each message reported.
pub fn summarize(records: &str) -> Summary {
    let mut summary = Summary::default();
    let mut messages: BTreeMap<String, BTreeMap<String, Tokens>> = BTreeMap::new();
    let mut latest: BTreeMap<String, String> = BTreeMap::new();
    let mut finished: BTreeMap<String, Tokens> = BTreeMap::new();
    let mut calls = BTreeSet::new();
    for record in records
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let invocation = record["invocation"].as_str().unwrap_or_default().to_owned();
        let model = record["model"].as_str().filter(|m| *m != "<synthetic>");
        match record["kind"].as_str().unwrap_or_default() {
            "invocation" => {
                calls.insert(invocation);
                if let Some(effort) = record["effort"].as_str() {
                    summary.efforts.insert(effort.to_owned());
                } else {
                    summary.efforts.insert("none".to_owned());
                }
                if let Some(budget) = record["maxThinkingTokens"].as_str() {
                    summary.thinking_budgets.insert(budget.to_owned());
                }
                for name in record["envNames"].as_array().into_iter().flatten() {
                    if let Some(name) = name.as_str() {
                        summary.session_variables.insert(name.to_owned());
                    }
                }
                summary.sky_calls += usize::from(record["sky"] == true);
            }
            "refused" => {
                summary.refused_models.insert(format!(
                    "{} at {}",
                    record["model"].as_str().unwrap_or("none"),
                    record["effort"].as_str().unwrap_or("none")
                ));
            }
            "init" => {
                summary.models.extend(model.map(str::to_owned));
            }
            "message" => {
                summary.models.extend(model.map(str::to_owned));
                let id = record["id"].as_str().unwrap_or_default().to_owned();
                latest.insert(invocation.clone(), id.clone());
                messages
                    .entry(invocation)
                    .or_default()
                    .entry(id)
                    .or_default()
                    .max(Tokens::read(&record["usage"]));
            }
            "delta" => {
                if let Some(id) = latest.get(&invocation) {
                    messages
                        .entry(invocation.clone())
                        .or_default()
                        .entry(id.clone())
                        .or_default()
                        .max(Tokens::read(&record["usage"]));
                }
            }
            "result" => {
                let mut tokens = Tokens::default();
                match record["modelUsage"].as_object().filter(|m| !m.is_empty()) {
                    Some(by_model) => {
                        for (name, usage) in by_model {
                            summary.models.insert(name.clone());
                            tokens.add(Tokens::read(usage));
                        }
                    }
                    None => tokens = Tokens::read(&record["usage"]),
                }
                tokens.reasoning = tokens
                    .reasoning
                    .max(Tokens::read(&record["usage"]).reasoning);
                finished.insert(invocation, tokens);
            }
            _ => {}
        }
    }
    summary.calls = calls.len();
    summary.completed_calls = finished.len();
    for (invocation, by_message) in &messages {
        if !finished.contains_key(invocation) {
            for tokens in by_message.values() {
                summary.tokens.add(*tokens);
            }
        }
    }
    for tokens in finished.values() {
        summary.tokens.add(*tokens);
    }
    summary
}

/// The copy of this binary in front of `PATH` for one cell.
pub struct ClaudeShim {
    original_path: Option<std::ffi::OsString>,
    pub telemetry: PathBuf,
    pub quota_flag: PathBuf,
    dir: tempfile::TempDir,
}

impl ClaudeShim {
    /// `wrapper` is the `f28_bench` binary. `telemetry` and `quota` outlive the cell, so
    /// an interrupted attempt is still accounted for.
    pub fn install(
        parent: &Path,
        wrapper: &Path,
        real_claude: &Path,
        quota: &Path,
        telemetry: &Path,
    ) -> Result<Self, String> {
        let dir = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
        std::fs::copy(
            wrapper,
            dir.path()
                .join(format!("claude{}", std::env::consts::EXE_SUFFIX)),
        )
        .map_err(|e| e.to_string())?;
        let telemetry = telemetry.to_path_buf();
        let quota_flag = dir.path().join("quota-hit.txt");
        let config = ShimConfig {
            real_claude: real_claude.to_path_buf(),
            telemetry: telemetry.clone(),
            quota: quota.to_path_buf(),
            quota_flag: quota_flag.clone(),
        };
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            serde_json::to_string(&config).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let original_path = std::env::var_os("PATH");
        let paths = std::iter::once(dir.path().to_path_buf()).chain(
            original_path
                .iter()
                .flat_map(|path| std::env::split_paths(path)),
        );
        let joined = std::env::join_paths(paths).map_err(|e| e.to_string())?;
        // SAFETY: the measurement runner executes one cell at a time on one thread,
        // and no runtime exists while the path changes.
        unsafe { std::env::set_var("PATH", joined) };
        Ok(Self {
            dir,
            original_path,
            telemetry,
            quota_flag,
        })
    }

    /// The copy the product runs as `claude`.
    pub fn executable(&self) -> PathBuf {
        self.dir
            .path()
            .join(format!("claude{}", std::env::consts::EXE_SUFFIX))
    }

    pub fn summary(&self) -> Summary {
        summarize(&std::fs::read_to_string(&self.telemetry).unwrap_or_default())
    }

    pub fn quota_hit(&self) -> bool {
        self.quota_flag.exists()
    }
}

impl Drop for ClaudeShim {
    fn drop(&mut self) {
        // SAFETY: as in `install`.
        unsafe {
            match &self.original_path {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

#[cfg(test)]
#[path = "claude_shim_tests.rs"]
mod tests;
