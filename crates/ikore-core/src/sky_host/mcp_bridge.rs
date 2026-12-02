//! Dedicated `ikore-mcp` bridge process specification and `ProcessTreeJob` launcher interface (`1b-Q1`, `E1`, `E12`, `4e`).

use std::path::{Path, PathBuf};
use std::process::Child;

use ikore_sky::tools::ToolErrorEnvelope;

/// Single authoritative spawn specification consumed by [`launch_cli_with_mcp_bridge`]
/// for `CreateProcess` / process creation flags and environment injection (`1b-Q1`, `E1`, `E12`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBridgeSpawnSpec {
    pub executable: PathBuf,
    pub argv: Vec<String>,
    pub env_token_key: String,
    pub env_token_value: String,
    pub env_pipe_key: String,
    pub env_pipe_value: String,
    pub windows_creation_flags: u32,
}

/// Spawn specification for the parent CLI process launched alongside the `ikore-mcp` bridge (`E1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSpawnSpec {
    pub executable: PathBuf,
    pub argv: Vec<String>,
}

/// Live OS handles returned by [`launch_cli_with_mcp_bridge`] so callers and tests observe
/// real process lifetimes by PID (`E1`, `E12`).
#[derive(Debug)]
pub struct LaunchedCliWithBridge {
    pub cli_child: Child,
    pub bridge_pid: u32,
}

/// Builds the sole authoritative spawn spec for `ikore-mcp` with `IKORE_MCP_TOKEN` and
/// `IKORE_MCP_PIPE` in environment variables (never `argv`) and `CREATE_NO_WINDOW` on Windows (`1b-Q1`, `E1`, `E12`).
pub fn build_mcp_bridge_command(
    _bridge_binary: &Path,
    _token: &str,
    _pipe_name: &str,
) -> McpBridgeSpawnSpec {
    todo!("sky:4e")
}

/// Spawns a CLI process and its `ikore-mcp` bridge attached to the same `ProcessTreeJob`,
/// consuming `bridge_spec` as the sole source of `CreateProcess` flags and env (`E1`, `E12`).
pub fn launch_cli_with_mcp_bridge(
    _cli_spec: &CliSpawnSpec,
    _bridge_spec: &McpBridgeSpawnSpec,
) -> Result<LaunchedCliWithBridge, ToolErrorEnvelope> {
    todo!("sky:4e")
}
