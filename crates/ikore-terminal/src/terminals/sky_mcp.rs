//! Per-execution injection of the Sky MCP server into a CLI, and the Observatory read block
//! (`ST-R10`–`ST-R12`, `FD3`, `4-Q6`, `ADR-010`).
//!
//! The injection runs after the adapter built its process spec. It never writes the token to
//! `argv` or to a file: the config names `${IKORE_MCP_TOKEN}` and the value lives only in the
//! environment of the CLI, which the bridge inherits (`4-Q6`, a requested rule, not a
//! guaranteed one). Only adapters whose per-execution injection was demonstrated report
//! `supports_mcp`; the others run Path C or without the Sky.

use std::fmt;
use std::path::PathBuf;

use serde_json::json;

use super::adapters::parse_semantic_version;
use super::{CliBackend, CliProcessSpec, TerminalError};

/// Name of the Sky server inside the CLI's MCP configuration; tools become `mcp__ikore__<tool>`.
pub const SKY_MCP_SERVER: &str = "ikore";
pub const OBSERVATORY_READ_RULE: &str = "Do not open, search, or read any file under observatory/.";
/// Warning emitted in the execution console when a step runs Sky search via Path C (`4-Q102`).
/// Must match `ikore_sky::tools::PATH_C_WARNING` verbatim (checked in `ikore-core` tests).
pub const PATH_C_WARNING: &str = "Host-mediated search: each search costs an extra turn.";
pub(super) const TOKEN_ENV: &str = "IKORE_MCP_TOKEN";
const PIPE_ENV: &str = "IKORE_MCP_PIPE";

/// What the host hands the runtime to give one CLI invocation the Sky tools.
#[derive(Clone, PartialEq, Eq)]
pub struct SkyMcpInjection {
    /// Canonical absolute path of the verified `ikore-mcp` bridge (`ADR-010`).
    pub bridge_binary: PathBuf,
    pub pipe_name: String,
    pub token: String,
    /// Tool names granted to the execution, as `search`, `read_star`, ...
    pub announced_tools: Vec<String>,
}

impl fmt::Debug for SkyMcpInjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SkyMcpInjection")
            .field("bridge_binary", &self.bridge_binary)
            .field("pipe_name", &self.pipe_name)
            .field("token", &"[REDACTED]")
            .field("announced_tools", &self.announced_tools)
            .finish()
    }
}

/// How strongly a run keeps the CLI away from `observatory/` (`FD3`, `C25`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservatoryReadBlock {
    /// The run works on a copy that holds no `observatory/` at all.
    Guaranteed,
    /// The CLI was asked to deny reads by its own permission rules; it may not enforce them.
    RequestedByToolRules,
    /// The CLI has no rule for it; only the prompt asks it not to read the Observatory.
    RequestedInPrompt,
}

/// `supports_mcp` of an adapter at a version: whether per-execution injection was demonstrated
/// (`ST-R10`). Claude Code takes `--mcp-config` and `--strict-mcp-config` from 2.0.0 on.
pub fn sky_mcp_support(backend: CliBackend, version: Option<&str>) -> bool {
    match backend {
        CliBackend::Claude => version
            .and_then(parse_semantic_version)
            .is_some_and(|version| version >= (2, 0, 0)),
        CliBackend::Codex
        | CliBackend::Gemini
        | CliBackend::Opencode
        | CliBackend::Antigravity
        | CliBackend::Custom => false,
    }
}

/// Controls a single host-managed CLI invocation in a Sky-enabled step.
#[derive(Clone, Default)]
pub struct SkyCliTurn {
    /// Optional host grant for a specific agent. Existing Sky-only turns
    /// retain their existing policy. No subagents are implied by a grant.
    pub agent: Option<super::isolation::AgentLaunch>,
    pub injection: Option<SkyMcpInjection>,
    pub resume_session_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub path_c: bool,
    /// A host-labeled Sky tool output appended only to the actual model input.
    pub context: Option<String>,
}

fn remove_flag_with_value(args: &mut Vec<String>, flag: &str, value: &str) {
    if let Some(position) = args
        .windows(2)
        .position(|pair| pair[0] == flag && pair[1] == value)
    {
        args.drain(position..position + 2);
    }
}

/// Adds the Sky server to the spec of a CLI that supports it; the developer's own MCP servers
/// stay out (`--strict-mcp-config`). Other adapters get an error, and the host falls back to
/// Path C with the setup warning (`ST-R11`).
pub fn apply_sky_mcp(
    spec: &mut CliProcessSpec,
    backend: CliBackend,
    injection: &SkyMcpInjection,
) -> Result<(), TerminalError> {
    if backend != CliBackend::Claude {
        return Err(TerminalError::Validation(
            "This CLI cannot load the Sky MCP server.".into(),
        ));
    }
    if injection.token.contains(['\r', '\n']) || injection.announced_tools.is_empty() {
        return Err(TerminalError::Validation(
            "The Sky MCP setup is incomplete.".into(),
        ));
    }
    remove_flag_with_value(&mut spec.args, "--disallowedTools", "mcp__*");
    let config = json!({
        "mcpServers": {
            SKY_MCP_SERVER: {
                "type": "stdio",
                "command": injection.bridge_binary,
                "args": [],
                "env": {
                    TOKEN_ENV: format!("${{{TOKEN_ENV}}}"),
                    PIPE_ENV: format!("${{{PIPE_ENV}}}"),
                }
            }
        }
    });
    spec.args.extend([
        "--mcp-config".to_owned(),
        config.to_string(),
        "--strict-mcp-config".to_owned(),
        "--allowedTools".to_owned(),
        injection
            .announced_tools
            .iter()
            .map(|tool| format!("mcp__{SKY_MCP_SERVER}__{tool}"))
            .collect::<Vec<_>>()
            .join(","),
    ]);
    spec.environment
        .retain(|(key, _)| key != TOKEN_ENV && key != PIPE_ENV);
    spec.environment
        .push((TOKEN_ENV.to_owned(), injection.token.clone()));
    spec.environment
        .push((PIPE_ENV.to_owned(), injection.pipe_name.clone()));
    Ok(())
}

/// Asks the CLI to keep away from `observatory/` and reports how strong that is (`FD3`).
pub fn apply_observatory_read_block(
    spec: &mut CliProcessSpec,
    backend: CliBackend,
    works_on_copy: bool,
) -> ObservatoryReadBlock {
    if backend == CliBackend::Claude {
        spec.args.extend([
            "--disallowedTools".to_owned(),
            "Read(./observatory/**)".to_owned(),
            "Edit(./observatory/**)".to_owned(),
        ]);
    }
    if works_on_copy {
        ObservatoryReadBlock::Guaranteed
    } else if backend == CliBackend::Claude {
        ObservatoryReadBlock::RequestedByToolRules
    } else {
        ObservatoryReadBlock::RequestedInPrompt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_spec() -> CliProcessSpec {
        CliProcessSpec {
            executable: PathBuf::from("claude"),
            args: [
                "-p",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "Read,Glob,Grep",
                "--disallowedTools",
                "mcp__*",
            ]
            .map(str::to_owned)
            .to_vec(),
            environment: Vec::new(),
            stdin_payload: Vec::new(),
            resume_session_id: None,
        }
    }

    fn injection() -> SkyMcpInjection {
        SkyMcpInjection {
            bridge_binary: PathBuf::from("C:/Ikore/ikore-mcp.exe"),
            pipe_name: r"\\.\pipe\ikore-sky-test".to_owned(),
            token: "a".repeat(64),
            announced_tools: vec!["search".to_owned(), "read_star".to_owned()],
        }
    }

    #[test]
    fn claude_gets_only_the_sky_server_and_the_token_stays_in_the_environment() {
        let mut spec = claude_spec();
        apply_sky_mcp(&mut spec, CliBackend::Claude, &injection()).expect("inject");
        assert!(
            !spec
                .args
                .windows(2)
                .any(|pair| pair == ["--disallowedTools", "mcp__*"]),
            "the blanket MCP deny would block the Sky tools"
        );
        let config_at = spec
            .args
            .iter()
            .position(|arg| arg == "--mcp-config")
            .expect("config flag");
        let config: serde_json::Value =
            serde_json::from_str(&spec.args[config_at + 1]).expect("inline json");
        assert_eq!(
            config["mcpServers"]["ikore"]["env"]["IKORE_MCP_TOKEN"],
            "${IKORE_MCP_TOKEN}"
        );
        assert_eq!(
            config["mcpServers"]["ikore"]["command"],
            "C:/Ikore/ikore-mcp.exe"
        );
        assert!(spec.args.contains(&"--strict-mcp-config".to_owned()));
        assert!(
            spec.args
                .contains(&"mcp__ikore__search,mcp__ikore__read_star".to_owned())
        );
        assert!(spec.args.iter().all(|arg| !arg.contains(&"a".repeat(64))));
        assert!(
            spec.environment
                .contains(&("IKORE_MCP_TOKEN".to_owned(), "a".repeat(64)))
        );
        assert!(!format!("{:?}", injection()).contains(&"a".repeat(64)));
    }

    #[test]
    fn adapters_without_a_demonstrated_injection_refuse_it() {
        for backend in [
            CliBackend::Codex,
            CliBackend::Gemini,
            CliBackend::Opencode,
            CliBackend::Antigravity,
            CliBackend::Custom,
        ] {
            assert!(!sky_mcp_support(backend, Some("99.0.0")));
            let mut spec = claude_spec();
            assert!(apply_sky_mcp(&mut spec, backend, &injection()).is_err());
            assert!(spec.environment.is_empty(), "nothing leaks on refusal");
        }
        assert!(sky_mcp_support(CliBackend::Claude, Some("2.1.325")));
        assert!(!sky_mcp_support(CliBackend::Claude, Some("1.0.99")));
        assert!(!sky_mcp_support(CliBackend::Claude, None));
    }

    #[test]
    fn the_read_block_is_guaranteed_only_on_a_copy() {
        let mut spec = claude_spec();
        assert_eq!(
            apply_observatory_read_block(&mut spec, CliBackend::Claude, false),
            ObservatoryReadBlock::RequestedByToolRules
        );
        assert!(spec.args.contains(&"Read(./observatory/**)".to_owned()));
        let mut other = claude_spec();
        assert_eq!(
            apply_observatory_read_block(&mut other, CliBackend::Codex, false),
            ObservatoryReadBlock::RequestedInPrompt
        );
        assert_eq!(
            apply_observatory_read_block(&mut other, CliBackend::Codex, true),
            ObservatoryReadBlock::Guaranteed
        );
    }
}
