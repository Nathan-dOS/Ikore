//! Dedicated `ikore-mcp` bridge process specification and `ProcessTreeJob` launcher (`1b-Q1`, `E1`, `E12`, `4e`).
//!
//! The token travels only in the environment of the bridge, never in `argv`, and the spec's
//! `Debug` output hides it (`4-Q6`). On Windows the CLI and the bridge share one job object with
//! `KILL_ON_JOB_CLOSE`; a watcher closes the job as soon as the CLI process ends, so a bridge
//! never outlives its CLI (`E1`).

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Child;

use ikore_sky::tools::{MCP_PIPE_ENV, MCP_TOKEN_ENV, ToolErrorCode, ToolErrorEnvelope};

/// `CREATE_NO_WINDOW`: the bridge is a console process that must never open a window (`E12`).
pub const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

/// Single authoritative spawn specification consumed by [`launch_cli_with_mcp_bridge`]
/// for `CreateProcess` / process creation flags and environment injection (`1b-Q1`, `E1`, `E12`).
#[derive(Clone, PartialEq, Eq)]
pub struct McpBridgeSpawnSpec {
    pub executable: PathBuf,
    pub argv: Vec<String>,
    pub env_token_key: String,
    pub env_token_value: String,
    pub env_pipe_key: String,
    pub env_pipe_value: String,
    pub windows_creation_flags: u32,
}

impl fmt::Debug for McpBridgeSpawnSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpBridgeSpawnSpec")
            .field("executable", &self.executable)
            .field("argv", &self.argv)
            .field("env_token_key", &self.env_token_key)
            .field("env_token_value", &"[REDACTED]")
            .field("env_pipe_key", &self.env_pipe_key)
            .field("env_pipe_value", &self.env_pipe_value)
            .field("windows_creation_flags", &self.windows_creation_flags)
            .finish()
    }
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
    bridge_binary: &Path,
    token: &str,
    pipe_name: &str,
) -> McpBridgeSpawnSpec {
    McpBridgeSpawnSpec {
        executable: bridge_binary.to_path_buf(),
        argv: Vec::new(),
        env_token_key: MCP_TOKEN_ENV.to_owned(),
        env_token_value: token.to_owned(),
        env_pipe_key: MCP_PIPE_ENV.to_owned(),
        env_pipe_value: pipe_name.to_owned(),
        windows_creation_flags: CREATE_NO_WINDOW_FLAG,
    }
}

fn transport_unavailable() -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::TransportUnavailable)
}

/// Spawns a CLI process and its `ikore-mcp` bridge attached to the same `ProcessTreeJob`,
/// consuming `bridge_spec` as the sole source of `CreateProcess` flags and env (`E1`, `E12`).
pub fn launch_cli_with_mcp_bridge(
    cli_spec: &CliSpawnSpec,
    bridge_spec: &McpBridgeSpawnSpec,
) -> Result<LaunchedCliWithBridge, ToolErrorEnvelope> {
    launch::launch(cli_spec, bridge_spec)
}

#[cfg(windows)]
mod launch {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    use super::{
        CREATE_NO_WINDOW_FLAG, CliSpawnSpec, LaunchedCliWithBridge, McpBridgeSpawnSpec,
        ToolErrorEnvelope, transport_unavailable,
    };

    fn raw(handle: &OwnedHandle) -> HANDLE {
        handle.as_raw_handle().cast()
    }

    fn kill_on_close_job() -> Option<OwnedHandle> {
        // SAFETY: unnamed job with default security; the handle is checked before ownership.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: CreateJobObjectW returned a fresh handle owned only here.
        let job = unsafe { OwnedHandle::from_raw_handle(handle.cast()) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: initialized structure of the exact size, owned valid job handle.
        let configured = unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        (configured != 0).then_some(job)
    }

    fn assign(job: &OwnedHandle, child: &Child) -> bool {
        // SAFETY: owned job and a live child handle owned by `Child`.
        unsafe { AssignProcessToJobObject(raw(job), child.as_raw_handle().cast()) != 0 }
    }

    fn kill(child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    pub(super) fn launch(
        cli_spec: &CliSpawnSpec,
        bridge_spec: &McpBridgeSpawnSpec,
    ) -> Result<LaunchedCliWithBridge, ToolErrorEnvelope> {
        let job = kill_on_close_job().ok_or_else(transport_unavailable)?;

        let mut bridge = Command::new(&bridge_spec.executable)
            .args(&bridge_spec.argv)
            .env(&bridge_spec.env_token_key, &bridge_spec.env_token_value)
            .env(&bridge_spec.env_pipe_key, &bridge_spec.env_pipe_value)
            .creation_flags(bridge_spec.windows_creation_flags)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| transport_unavailable())?;
        if !assign(&job, &bridge) {
            kill(&mut bridge);
            return Err(transport_unavailable());
        }

        let mut cli = match Command::new(&cli_spec.executable)
            .args(&cli_spec.argv)
            .env_remove(&bridge_spec.env_token_key)
            .creation_flags(CREATE_NO_WINDOW_FLAG)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(cli) => cli,
            Err(_) => {
                kill(&mut bridge);
                return Err(transport_unavailable());
            }
        };
        if !assign(&job, &cli) {
            kill(&mut cli);
            kill(&mut bridge);
            return Err(transport_unavailable());
        }

        // SAFETY: SYNCHRONIZE-only handle to the CLI just spawned; checked before ownership.
        let watched = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, cli.id()) };
        if watched.is_null() {
            kill(&mut cli);
            kill(&mut bridge);
            return Err(transport_unavailable());
        }
        // SAFETY: OpenProcess returned a fresh handle owned only by the watcher.
        let watched = unsafe { OwnedHandle::from_raw_handle(watched.cast()) };
        let bridge_pid = bridge.id();
        std::thread::Builder::new()
            .name("ikore-mcp-bridge-watcher".to_owned())
            .spawn(move || {
                // SAFETY: owned process handle with SYNCHRONIZE access.
                unsafe { WaitForSingleObject(raw(&watched), INFINITE) };
                // Closing the last job handle kills every process left in it (the bridge).
                drop(job);
                let _ = bridge.wait();
            })
            .map_err(|_| transport_unavailable())?;
        Ok(LaunchedCliWithBridge {
            cli_child: cli,
            bridge_pid,
        })
    }
}

#[cfg(not(windows))]
mod launch {
    use super::{
        CliSpawnSpec, LaunchedCliWithBridge, McpBridgeSpawnSpec, ToolErrorEnvelope,
        transport_unavailable,
    };

    /// Ikore ships for Windows; elsewhere the launcher reports the transport as unavailable.
    pub(super) fn launch(
        _cli_spec: &CliSpawnSpec,
        _bridge_spec: &McpBridgeSpawnSpec,
    ) -> Result<LaunchedCliWithBridge, ToolErrorEnvelope> {
        Err(transport_unavailable())
    }
}
