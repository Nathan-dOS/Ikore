//! Private per-launch state. Login profiles are host-owned and never seeded
//! from the user's home. Their keys cannot be paths supplied by a workspace.
use super::sky_mcp::{SkyMcpInjection, apply_sky_mcp};
use super::{CliBackend, CliProcessSpec, Hardening, TerminalError};
use ikore_contracts::pipeline_file::AgentPermissionsV1;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MARKER: &str = ".ikore-cli-run-v1";
#[derive(Debug)]
pub struct RunDirectory {
    // Release the handle before TempDir removes the directory on Windows.
    _lock: File,
    dir: tempfile::TempDir,
    data: PathBuf,
    account: Option<Uuid>,
}
fn private_dir(root: &Path, name: &str) -> io::Result<PathBuf> {
    let path = root.join(name);
    fs::create_dir_all(&path)?;
    if path.canonicalize()?.parent() != Some(root.canonicalize()?.as_path())
        || !path.symlink_metadata()?.is_dir()
    {
        return Err(io::Error::other("Unsafe private CLI directory"));
    }
    Ok(path)
}
impl RunDirectory {
    pub fn new(data: &Path, account: Option<Uuid>) -> io::Result<Self> {
        let root = private_dir(data, "cli-runs")?;
        let dir = tempfile::Builder::new()
            .prefix("run-")
            .rand_bytes(24)
            .tempdir_in(root)?;
        let file = File::create_new(dir.path().join(MARKER))?;
        file.try_lock().map_err(io::Error::other)?;
        Ok(Self {
            dir,
            _lock: file,
            data: data.to_owned(),
            account,
        })
    }
    pub(super) fn account_id(&self) -> String {
        self.account
            .map(|id| id.to_string())
            .unwrap_or_else(|| "primary".into())
    }

    pub(super) fn is_extra_account(&self) -> bool {
        self.account.is_some()
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn recover(data: &Path) -> io::Result<()> {
        let parent = private_dir(data, "cli-runs")?;
        for entry in fs::read_dir(parent)?.flatten() {
            let name = entry.file_name();
            let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix("run-")) else {
                continue;
            };
            if suffix.len() != 24
                || !suffix.bytes().all(|c| c.is_ascii_alphanumeric())
                || !entry.file_type()?.is_dir()
            {
                continue;
            }
            let marker = entry.path().join(MARKER);
            if !marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
            {
                continue;
            }
            let Ok(lock) = File::options().read(true).write(true).open(marker) else {
                continue;
            };
            if lock.try_lock().is_ok() {
                // The directory has a unique, never-reused name. A live host
                // holds this lock until its own TempDir guard is dropped.
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(())
    }
    pub fn profile(&self, backend: CliBackend) -> io::Result<PathBuf> {
        let account = self
            .account
            .ok_or_else(|| io::Error::other("Only extra accounts have a private profile"))?;
        let accounts = private_dir(&self.data, "cli-accounts")?;
        let owner = private_dir(&accounts, &account.to_string())?;
        private_dir(&owner, backend.as_str())
    }
    /// Contract validation uses exactly the default pipeline launch policy.
    pub fn configure_pipeline(
        &self,
        spec: &mut CliProcessSpec,
        backend: CliBackend,
    ) -> Result<(), TerminalError> {
        harden(self, backend, Hardening::Pipeline, spec)
    }
    pub fn configure(&self, spec: &mut CliProcessSpec, backend: CliBackend) -> io::Result<()> {
        // The primary account inherits login locations from the CLI-only
        // allowlist. No profile is read or copied by the host.
        let root = self.path();
        if self.account.is_some() || backend == CliBackend::Custom {
            let home = if self.account.is_some() {
                self.profile(backend)?
            } else {
                root.to_owned()
            };
            for key in [
                "HOME",
                "USERPROFILE",
                "HOMEPATH",
                "APPDATA",
                "LOCALAPPDATA",
                "CLAUDE_CONFIG_DIR",
                "CODEX_HOME",
                "GEMINI_CLI_HOME",
                "XDG_DATA_HOME",
            ] {
                set(spec, key, &home);
            }
        }
        for key in ["TMP", "TEMP", "TMPDIR"] {
            set(spec, key, root);
        }
        if backend == CliBackend::Opencode
            || self.account.is_some()
            || backend == CliBackend::Custom
        {
            for key in [
                "XDG_CONFIG_HOME",
                "XDG_CACHE_HOME",
                "XDG_STATE_HOME",
                "OPENCODE_CONFIG_DIR",
            ] {
                set(spec, key, &private_dir(root, key)?);
            }
        }
        for key in [
            "OPENCODE_DISABLE_DEFAULT_PLUGINS",
            "OPENCODE_DISABLE_PROJECT_CONFIG",
            "OPENCODE_DISABLE_AUTOUPDATE",
            "DISABLE_AUTOUPDATER",
        ] {
            spec.environment.push((key.into(), "1".into()));
        }
        Ok(())
    }
}
fn set(spec: &mut CliProcessSpec, key: &str, value: &Path) {
    spec.environment
        .retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    spec.environment
        .push((key.into(), value.to_string_lossy().into_owned()));
}
pub(super) fn harden(
    dir: &RunDirectory,
    backend: CliBackend,
    mode: Hardening,
    spec: &mut CliProcessSpec,
) -> Result<(), TerminalError> {
    dir.configure(spec, backend)?;
    super::harden_options(dir.path(), backend, mode, spec)?;
    apply_grants(spec, backend, &AgentPermissionsV1::default(), None, false)
}

#[derive(Clone, Default)]
pub struct AgentLaunch {
    pub permissions: AgentPermissionsV1,
    pub allow_subagents: bool,
}
pub(super) fn harden_turn(
    dir: &RunDirectory,
    backend: CliBackend,
    mode: Hardening,
    spec: &mut CliProcessSpec,
    agent: Option<&AgentLaunch>,
    injection: Option<&SkyMcpInjection>,
) -> Result<(), TerminalError> {
    if let Some(agent) = agent {
        if mode.disables_native_tools() && (agent.allow_subagents || injection.is_some()) {
            return Err(TerminalError::Security(
                "Host-context tasks cannot delegate or load tools".into(),
            ));
        }
        dir.configure(spec, backend)?;
        super::harden_options(dir.path(), backend, mode, spec)?;
        apply_grants(
            spec,
            backend,
            &agent.permissions,
            injection,
            agent.allow_subagents,
        )
    } else {
        harden(dir, backend, mode, spec)?;
        if let Some(injection) = injection {
            apply_sky_mcp(spec, backend, injection)
                .map_err(|e| TerminalError::SkyMcpSetup(e.to_string()))?;
        }
        Ok(())
    }
}

/// The host supplies both the step grant and the already filtered bridge
/// capabilities. No tool definition, command text or token comes from argv.
pub fn apply_grants(
    spec: &mut CliProcessSpec,
    backend: CliBackend,
    permissions: &AgentPermissionsV1,
    injection: Option<&SkyMcpInjection>,
    allow_subagents: bool,
) -> Result<(), TerminalError> {
    if let Some(injection) = injection {
        let mut scoped = injection.clone();
        scoped.announced_tools.retain(|name| match name.as_str() {
            "read_file" => !permissions.read_files.folders.is_empty(),
            "write_file" => {
                !permissions.write_files.folders.is_empty()
                    && !permissions.read_files.folders.is_empty()
            }
            "run_command" => !permissions.run_commands.is_empty(),
            "external_mcp_list" | "external_mcp_call" => !permissions.external_mcp.is_empty(),
            "git_status" | "git_diff" => {
                permissions
                    .read_files
                    .folders
                    .iter()
                    .any(|p| p == "." || p == "**")
                    && permissions.read_files.extensions.is_empty()
            }
            "search" | "read_star" | "propose_stars" | "propose_constellation" => {
                permissions.sky.is_some()
            }
            _ => false,
        });
        apply_sky_mcp(spec, backend, &scoped)?;
    }
    match backend {
        CliBackend::Codex => {
            if let Some(pos) = spec.args.iter().position(|s| s == "exec") {
                let index = spec
                    .args
                    .iter()
                    .position(|s| s == "resume" || s == "-")
                    .unwrap_or(spec.args.len())
                    .max(pos + 1);
                spec.args.splice(
                    index..index,
                    [
                        "--disable".into(),
                        "hooks".into(),
                        if allow_subagents {
                            "--enable"
                        } else {
                            "--disable"
                        }
                        .into(),
                        "multi_agent".into(),
                    ],
                );
            }
        }
        CliBackend::Claude if allow_subagents => {
            if let Some(tools) = spec
                .args
                .iter_mut()
                .find(|s| s.as_str() == "Read,Glob,Grep")
            {
                tools.push_str(",Agent");
            }
        }
        CliBackend::Opencode if allow_subagents => {
            if let Some((_, p)) = spec
                .environment
                .iter_mut()
                .find(|(k, _)| k == "OPENCODE_PERMISSION")
            {
                let mut rules: serde_json::Value = serde_json::from_str(p)?;
                rules["task"] = "allow".into();
                *p = rules.to_string();
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec() -> CliProcessSpec {
        CliProcessSpec {
            executable: "fixture".into(),
            args: vec!["exec".into(), "-".into()],
            environment: vec![],
            stdin_payload: vec![],
            resume_session_id: None,
        }
    }
    fn env<'a>(s: &'a CliProcessSpec, key: &str) -> &'a str {
        &s.environment.iter().find(|(k, _)| k == key).unwrap().1
    }
    #[test]
    fn f6_primary_keeps_login_locators_and_per_run_configuration() {
        let data = tempfile::tempdir().unwrap();
        for backend in [
            CliBackend::Claude,
            CliBackend::Codex,
            CliBackend::Gemini,
            CliBackend::Opencode,
        ] {
            let dir = RunDirectory::new(data.path(), None).unwrap();
            let mut s = spec();
            harden(&dir, backend, Hardening::Pipeline, &mut s).unwrap();
            assert_primary(&s);
            match backend {
                CliBackend::Claude => {
                    for flag in [
                        "--strict-mcp-config",
                        "--no-chrome",
                        "--disable-slash-commands",
                        "--no-session-persistence",
                    ] {
                        assert!(s.args.iter().any(|a| a == flag));
                    }
                    assert!(s.args.windows(2).any(|a| a == ["--setting-sources", ""]));
                }
                CliBackend::Codex => {
                    assert!(s.args.iter().any(|a| a == "--ignore-rules"));
                    assert!(s.args.iter().any(|a| a == "--ignore-user-config"));
                    assert!(s.args.windows(2).any(|a| a == ["--disable", "hooks"]));
                }
                CliBackend::Gemini => {
                    assert!(s.args.windows(2).any(|a| a == ["--extensions", "none"]));
                    let config = Path::new(env(&s, "GEMINI_CLI_SYSTEM_SETTINGS_PATH"));
                    assert!(config.is_file() && config.starts_with(dir.path()));
                }
                CliBackend::Opencode => {
                    for key in [
                        "OPENCODE_DISABLE_DEFAULT_PLUGINS",
                        "OPENCODE_DISABLE_PROJECT_CONFIG",
                        "OPENCODE_DISABLE_AUTOUPDATE",
                    ] {
                        assert_eq!(env(&s, key), "1");
                    }
                    for key in ["XDG_CONFIG_HOME", "OPENCODE_CONFIG_DIR"] {
                        assert!(Path::new(env(&s, key)).starts_with(dir.path()));
                    }
                }
                _ => unreachable!(),
            }
            for key in ["TMP", "TEMP"] {
                assert_eq!(Path::new(env(&s, key)), dir.path());
            }
        }
        assert!(!data.path().join("cli-accounts").exists());
    }
    fn assert_primary(s: &CliProcessSpec) {
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GEMINI_CLI_HOME",
            "XDG_DATA_HOME",
        ] {
            assert!(
                !s.environment
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case(key)),
                "redirected {key}"
            );
        }
    }
    #[test]
    fn f8_agy_keeps_login_and_isolates_gemini_dir() {
        let data = tempfile::tempdir().unwrap();
        let dir = RunDirectory::new(data.path(), None).unwrap();
        let mut s = spec();
        harden(&dir, CliBackend::Antigravity, Hardening::Pipeline, &mut s).unwrap();
        assert_primary(&s);
        let config = s
            .args
            .iter()
            .find_map(|a| a.strip_prefix("--gemini_dir="))
            .unwrap();
        assert!(Path::new(config).starts_with(dir.path()));
    }
    #[test]
    fn opencode_is_private() {
        let data = tempfile::tempdir().unwrap();
        let dir = RunDirectory::new(data.path(), None).unwrap();
        let mut s = spec();
        harden(&dir, CliBackend::Opencode, Hardening::Pipeline, &mut s).unwrap();
        assert_primary(&s);
        for k in ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"] {
            assert!(Path::new(env(&s, k)).starts_with(dir.path()));
        }
        assert_eq!(env(&s, "OPENCODE_DISABLE_DEFAULT_PLUGINS"), "1");
    }
    #[test]
    fn codex_hooks_are_isolated() {
        let data = tempfile::tempdir().unwrap();
        let dir = RunDirectory::new(data.path(), None).unwrap();
        let mut s = spec();
        harden(&dir, CliBackend::Codex, Hardening::Pipeline, &mut s).unwrap();
        assert!(s.args.windows(2).any(|w| w == ["--disable", "hooks"]));
        assert!(s.args.contains(&"--ignore-user-config".into()));
        assert_primary(&s);
        let extra = RunDirectory::new(data.path(), Some(Uuid::new_v4())).unwrap();
        let mut other = spec();
        harden(&extra, CliBackend::Codex, Hardening::Pipeline, &mut other).unwrap();
        assert_eq!(
            Path::new(env(&other, "CODEX_HOME")),
            extra.profile(CliBackend::Codex).unwrap()
        );
    }
    #[test]
    fn run_directory_lifecycle() {
        let data = tempfile::tempdir().unwrap();
        let dir = RunDirectory::new(data.path(), None).unwrap();
        let stale = RunDirectory::new(data.path(), None).unwrap().dir.keep();
        let unknown = data.path().join("cli-runs/other");
        fs::create_dir(&unknown).unwrap();
        RunDirectory::recover(data.path()).unwrap();
        assert!(!stale.exists());
        assert!(unknown.exists());
        let path = dir.path().to_owned();
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }
    #[test]
    fn account_homes_do_not_overlap() {
        let data = tempfile::tempdir().unwrap();
        for backend in [CliBackend::Claude, CliBackend::Codex] {
            let a = RunDirectory::new(data.path(), Some(Uuid::new_v4())).unwrap();
            let b = RunDirectory::new(data.path(), Some(Uuid::new_v4())).unwrap();
            assert_ne!(a.profile(backend).unwrap(), b.profile(backend).unwrap());
        }
    }
    #[test]
    fn external_mcp_wrappers_require_the_pipeline_grant_even_when_announced() {
        let injection = SkyMcpInjection {
            bridge_binary: "bridge".into(),
            pipe_name: "private".into(),
            token: "fixture-token".into(),
            announced_tools: vec![
                "external_mcp_list".into(),
                "external_mcp_call".into(),
                "run_command".into(),
            ],
        };
        for permitted in [false, true] {
            let mut p = AgentPermissionsV1::default();
            p.run_commands
                .push(ikore_contracts::pipeline_file::AllowedCommandV1 {
                    executable: "cargo".into(),
                    args: vec!["test".into()],
                });
            if permitted {
                p.external_mcp.push("registered-id".into());
            }
            let mut command = spec();
            apply_grants(
                &mut command,
                CliBackend::Claude,
                &p,
                Some(&injection),
                false,
            )
            .unwrap();
            let tools = command
                .args
                .windows(2)
                .find(|args| args[0] == "--allowedTools")
                .unwrap()[1]
                .split(',')
                .collect::<Vec<_>>();
            let expected = if permitted {
                vec![
                    "mcp__ikore__external_mcp_list",
                    "mcp__ikore__external_mcp_call",
                    "mcp__ikore__run_command",
                ]
            } else {
                vec!["mcp__ikore__run_command"]
            };
            assert_eq!(tools, expected);
            assert!(!command.args.join(" ").contains("registered-id"));
        }
    }

    #[test]
    fn scoped_tool_injection() {
        let mut s = spec();
        s.args.push("Read,Glob,Grep".into());
        let mut p = AgentPermissionsV1::default();
        p.run_commands
            .push(ikore_contracts::pipeline_file::AllowedCommandV1 {
                executable: "cargo".into(),
                args: vec!["test".into()],
            });
        let inject = SkyMcpInjection {
            bridge_binary: "bridge".into(),
            pipe_name: "private".into(),
            token: "fixture-token".into(),
            announced_tools: vec!["run_command".into(), "search".into(), "push".into()],
        };
        apply_grants(&mut s, CliBackend::Claude, &p, Some(&inject), false).unwrap();
        assert!(s.args.contains(&"mcp__ikore__run_command".into()));
        assert!(!s.args.join(" ").contains("fixture-token"));
        assert!(!s.args.join(" ").contains("Agent"));
        apply_grants(&mut s, CliBackend::Claude, &p, None, true).unwrap();
        assert!(s.args.contains(&"Read,Glob,Grep,Agent".into()));
    }
    #[test]
    fn observatory_claims_match_enforcement() {
        use super::super::sky_mcp::{ObservatoryReadBlock::*, apply_observatory_read_block};
        assert_eq!(
            apply_observatory_read_block(&mut spec(), CliBackend::Claude, false),
            RequestedByToolRules
        );
        assert_eq!(
            apply_observatory_read_block(&mut spec(), CliBackend::Codex, false),
            RequestedInPrompt
        );
        assert_eq!(
            apply_observatory_read_block(&mut spec(), CliBackend::Codex, true),
            Guaranteed
        );
    }
}
