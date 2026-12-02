//! Provisional Layer `4.0` MCP config injection and hardened CLI launch spec
//! for a single CLI backend (`Claude`), gated behind `IKORE_SKY_SKELETON=1`.
//!
//! Replaced by the full multi-backend `supports_mcp` + Path C transport layer
//! in slice `4e` and removed at the end of `4e`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::json;
use tempfile::NamedTempFile;

use super::{
    CliBackend, CliInvocationRequest, CliProcessSpec, Hardening, HardeningGuard, TerminalError,
    ThinkingLevel, adapters, harden_spec,
};

/// Environment switch gating all Layer `4.0` skeleton wiring (off by default).
pub const SKY_SKELETON_SWITCH: &str = "IKORE_SKY_SKELETON";

/// Returns `true` only when `IKORE_SKY_SKELETON` is set to exactly `"1"`.
pub fn sky_skeleton_switch_on() -> bool {
    std::env::var(SKY_SKELETON_SWITCH).ok().as_deref() == Some("1")
}

/// Host endpoint details handed to the temporary MCP config file.
#[derive(Debug, Clone)]
pub struct SkeletonMcpEndpoint {
    pub bridge_executable: PathBuf,
    pub token: String,
    pub pipe_name: String,
}

/// Guard holding the temporary per-run MCP JSON config file (deleted on drop).
#[derive(Debug)]
pub struct SkeletonMcpConfig {
    file: NamedTempFile,
}

impl SkeletonMcpConfig {
    /// Returns the absolute path to the temporary MCP config JSON file.
    pub fn path(&self) -> &Path {
        self.file.path()
    }
}

/// Hardened CLI launch specification plus lifetime guards for temporary files.
#[derive(Debug)]
pub struct SkeletonCliLaunch {
    pub spec: CliProcessSpec,
    pub config: SkeletonMcpConfig,
    _hardening_guard: Option<HardeningGuard>,
}

/// Writes the per-run temporary MCP config pointing to `ikore-mcp` by absolute
/// path when `IKORE_SKY_SKELETON=1`. Returns `Ok(None)` when the switch is off.
pub fn write_skeleton_mcp_config(
    endpoint: &SkeletonMcpEndpoint,
) -> Result<Option<SkeletonMcpConfig>, TerminalError> {
    write_skeleton_mcp_config_with_switch(endpoint, sky_skeleton_switch_on())
}

fn write_skeleton_mcp_config_with_switch(
    endpoint: &SkeletonMcpEndpoint,
    switch_on: bool,
) -> Result<Option<SkeletonMcpConfig>, TerminalError> {
    if !switch_on {
        return Ok(None);
    }

    if !endpoint.bridge_executable.is_absolute() {
        return Err(TerminalError::Validation(
            "ikore-mcp bridge executable path must be absolute".into(),
        ));
    }
    let meta = fs::metadata(&endpoint.bridge_executable).map_err(|_| {
        TerminalError::Validation("ikore-mcp bridge executable path does not exist".into())
    })?;
    if !meta.is_file() {
        return Err(TerminalError::Validation(
            "ikore-mcp bridge executable path must point to a regular file".into(),
        ));
    }
    if endpoint.token.trim().is_empty()
        || endpoint.token.contains('\r')
        || endpoint.token.contains('\n')
    {
        return Err(TerminalError::Validation(
            "skeleton MCP token must be non-empty and single-line".into(),
        ));
    }
    if endpoint.pipe_name.trim().is_empty() {
        return Err(TerminalError::Validation(
            "skeleton MCP pipe name must not be empty".into(),
        ));
    }

    let mut file = tempfile::Builder::new()
        .prefix("ikore-sky-mcp-")
        .suffix(".json")
        .tempfile()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file.path(), fs::Permissions::from_mode(0o600))?;
    }

    let payload = json!({
        "mcpServers": {
            "ikore": {
                "type": "stdio",
                "command": endpoint.bridge_executable.to_string_lossy(),
                "args": [],
                "env": {
                    "IKORE_MCP_TOKEN": endpoint.token,
                    "IKORE_MCP_PIPE": endpoint.pipe_name
                }
            }
        }
    });
    serde_json::to_writer_pretty(file.as_file_mut(), &payload)?;
    file.as_file_mut().write_all(b"\n")?;
    file.as_file_mut().flush()?;

    Ok(Some(SkeletonMcpConfig { file }))
}

/// Builds a hardened read-only CLI invocation for the Layer `4.0` skeleton
/// backend (`CliBackend::Claude`) with strict MCP config pointing to `ikore-mcp`.
/// Returns `Ok(None)` when `IKORE_SKY_SKELETON` is off.
pub fn build_skeleton_cli_launch(
    backend: CliBackend,
    executable: PathBuf,
    prompt: String,
    endpoint: &SkeletonMcpEndpoint,
) -> Result<Option<SkeletonCliLaunch>, TerminalError> {
    build_skeleton_cli_launch_with_switch(
        backend,
        executable,
        prompt,
        endpoint,
        sky_skeleton_switch_on(),
    )
}

fn build_skeleton_cli_launch_with_switch(
    backend: CliBackend,
    executable: PathBuf,
    prompt: String,
    endpoint: &SkeletonMcpEndpoint,
    switch_on: bool,
) -> Result<Option<SkeletonCliLaunch>, TerminalError> {
    if !switch_on {
        return Ok(None);
    }

    if backend != CliBackend::Claude {
        return Err(TerminalError::Validation(format!(
            "Layer 4.0 skeleton MCP launch supports only Claude; got {backend:?}"
        )));
    }

    let config = write_skeleton_mcp_config_with_switch(endpoint, true)?.ok_or_else(|| {
        TerminalError::Validation("failed to create skeleton MCP config while switch is on".into())
    })?;

    let mut spec = adapters::build_process_spec(CliInvocationRequest {
        executable,
        backend: CliBackend::Claude,
        model: None,
        model_profile: None,
        thinking_level: ThinkingLevel::Default,
        prompt,
        schema_file: None,
        schema: None,
        custom_args: Vec::new(),
        resume_session_id: None,
    })?;

    let hardening_guard = harden_spec(CliBackend::Claude, Hardening::HostContextOnly, &mut spec)?;

    // Remove the default `--disallowedTools mcp__*` pair so Claude can invoke only
    // our explicitly allow-listed `mcp__ikore__search` tool under `--strict-mcp-config`.
    let mut i = 0;
    while i < spec.args.len() {
        if spec.args[i] == "--disallowedTools"
            && spec.args.get(i + 1).is_some_and(|val| val == "mcp__*")
        {
            spec.args.drain(i..=i + 1);
            continue;
        }
        i += 1;
    }

    spec.args
        .extend(["--allowedTools".into(), "mcp__ikore__search".into()]);
    spec.args.extend([
        "--mcp-config".into(),
        config.path().to_string_lossy().into_owned(),
    ]);

    Ok(Some(SkeletonCliLaunch {
        spec,
        config,
        _hardening_guard: hardening_guard,
    }))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::Value;
    use tempfile::tempdir;

    use super::{
        CliBackend, SkeletonMcpEndpoint, build_skeleton_cli_launch_with_switch,
        write_skeleton_mcp_config_with_switch,
    };

    fn fake_bridge_file(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("ikore-mcp.exe");
        fs::write(&path, b"placeholder").expect("create bridge placeholder");
        path
    }

    #[test]
    fn skeleton_mcp_config_returns_none_when_switch_is_off() {
        let dir = tempdir().expect("tempdir");
        let endpoint = SkeletonMcpEndpoint {
            bridge_executable: fake_bridge_file(&dir),
            token: "tok_switch_off".to_owned(),
            pipe_name: r"\\.\pipe\test-off".to_owned(),
        };
        let cfg = write_skeleton_mcp_config_with_switch(&endpoint, false).expect("switch off ok");
        assert!(cfg.is_none());

        let launch = build_skeleton_cli_launch_with_switch(
            CliBackend::Claude,
            dir.path().join("claude.exe"),
            "hello".to_owned(),
            &endpoint,
            false,
        )
        .expect("launch switch off ok");
        assert!(launch.is_none());
    }

    #[test]
    fn skeleton_mcp_config_rejects_relative_or_missing_bridge_path() {
        let dir = tempdir().expect("tempdir");
        let rel_endpoint = SkeletonMcpEndpoint {
            bridge_executable: PathBuf::from("relative/ikore-mcp.exe"),
            token: "tok_rel".to_owned(),
            pipe_name: r"\\.\pipe\test-rel".to_owned(),
        };
        assert!(write_skeleton_mcp_config_with_switch(&rel_endpoint, true).is_err());

        let missing_endpoint = SkeletonMcpEndpoint {
            bridge_executable: dir.path().join("does-not-exist.exe"),
            token: "tok_missing".to_owned(),
            pipe_name: r"\\.\pipe\test-missing".to_owned(),
        };
        assert!(write_skeleton_mcp_config_with_switch(&missing_endpoint, true).is_err());
    }

    #[test]
    fn skeleton_mcp_config_writes_valid_json_and_deletes_file_on_drop() {
        let dir = tempdir().expect("tempdir");
        let bridge = fake_bridge_file(&dir);
        let endpoint = SkeletonMcpEndpoint {
            bridge_executable: bridge.clone(),
            token: "tok_drop_check_abc123".to_owned(),
            pipe_name: r"\\.\pipe\ikore-sky-drop".to_owned(),
        };
        let cfg = write_skeleton_mcp_config_with_switch(&endpoint, true)
            .expect("write config")
            .expect("config present");
        let cfg_path = cfg.path().to_path_buf();
        assert!(cfg_path.is_file());

        let raw = fs::read_to_string(&cfg_path).expect("read config json");
        let parsed: Value = serde_json::from_str(&raw).expect("parse config json");
        let server = &parsed["mcpServers"]["ikore"];
        assert_eq!(server["type"], "stdio");
        assert_eq!(server["command"], bridge.to_string_lossy().as_ref());
        assert_eq!(server["args"], serde_json::json!([]));
        assert_eq!(server["env"]["IKORE_MCP_TOKEN"], "tok_drop_check_abc123");
        assert_eq!(server["env"]["IKORE_MCP_PIPE"], r"\\.\pipe\ikore-sky-drop");

        drop(cfg);
        assert!(
            !cfg_path.exists(),
            "temporary MCP config must be deleted on drop"
        );
    }

    #[test]
    fn skeleton_cli_launch_builds_hardened_claude_spec_without_token_in_argv() {
        let dir = tempdir().expect("tempdir");
        let bridge = fake_bridge_file(&dir);
        let secret_token = "SECRET_CLAUDE_LAUNCH_TOKEN_XYZ";
        let endpoint = SkeletonMcpEndpoint {
            bridge_executable: bridge,
            token: secret_token.to_owned(),
            pipe_name: r"\\.\pipe\ikore-sky-claude".to_owned(),
        };
        let launch = build_skeleton_cli_launch_with_switch(
            CliBackend::Claude,
            dir.path().join("claude.exe"),
            "Use ikore search.".to_owned(),
            &endpoint,
            true,
        )
        .expect("build claude launch")
        .expect("launch present");

        let args = &launch.spec.args;
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(args.iter().any(|a| a == "--no-session-persistence"));
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--permission-mode" && w[1] == "dontAsk")
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--tools" && w[1].is_empty())
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--allowedTools" && w[1] == "mcp__ikore__search")
        );
        assert!(
            !args
                .windows(2)
                .any(|w| w[0] == "--disallowedTools" && w[1] == "mcp__*")
        );
        let cfg_path_str = launch.config.path().to_string_lossy().into_owned();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--mcp-config" && w[1] == cfg_path_str)
        );
        assert!(
            args.iter().all(|a| !a.contains(secret_token)),
            "token must never appear in CLI argv"
        );
        assert!(
            launch
                .spec
                .environment
                .iter()
                .all(|(_, v)| !v.contains(secret_token)),
            "token must live in MCP config file env, not parent CLI env"
        );

        let cfg_path = launch.config.path().to_path_buf();
        drop(launch);
        assert!(!cfg_path.exists());
    }

    #[test]
    fn skeleton_cli_launch_rejects_unsupported_backends() {
        let dir = tempdir().expect("tempdir");
        let endpoint = SkeletonMcpEndpoint {
            bridge_executable: fake_bridge_file(&dir),
            token: "tok_other".to_owned(),
            pipe_name: r"\\.\pipe\test-other".to_owned(),
        };
        for backend in [
            CliBackend::Codex,
            CliBackend::Gemini,
            CliBackend::Opencode,
            CliBackend::Antigravity,
        ] {
            assert!(
                build_skeleton_cli_launch_with_switch(
                    backend,
                    dir.path().join("cli.exe"),
                    "prompt".to_owned(),
                    &endpoint,
                    true,
                )
                .is_err()
            );
        }
    }
}
