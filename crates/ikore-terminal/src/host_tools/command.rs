//! A checked, one-time resolution of an N60 command. Only the executable is
//! looked up, and only in absolute directories outside the project.
use super::{breaker, decode, environment, path};
use crate::terminals::{
    ProcessTreeJob, TerminalError, hash_launch_files_uncached as hash_launch_files,
    sanitize_terminal_text_bounded,
};
use ikore_contracts::pipeline_file::AllowedCommandV1;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Direct,
    DeclaredShell,
}
#[derive(Debug)]
pub struct Resolved {
    exe: PathBuf,
    #[cfg(unix)]
    cargo_proxy: bool,
    args: Vec<String>,
    root: PathBuf,
    entry: Option<PathBuf>,
    digest: String,
    mode: Mode,
}
#[derive(Debug, serde::Serialize)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}
fn deny() -> TerminalError {
    TerminalError::Security("Select a trusted executable outside the project, with literal arguments. Shell commands require a declared shell.".into())
}
fn outside(candidate: &Path, root: &Path) -> Option<PathBuf> {
    let file = candidate.canonicalize().ok()?;
    if !file.is_file() || file.starts_with(root) {
        return None;
    }
    #[cfg(windows)]
    if file
        .to_string_lossy()
        .to_lowercase()
        .starts_with(&format!("{}\\", root.to_string_lossy().to_lowercase()))
    {
        return None;
    }
    Some(file)
}
fn find(exe: &str, root: &Path, dirs: &[PathBuf]) -> Result<PathBuf, TerminalError> {
    let p = Path::new(exe);
    if p.is_absolute() {
        return outside(p, root).ok_or_else(deny);
    }
    if exe.is_empty() || exe.contains(['\\', '/', ':']) || exe.trim() != exe {
        return Err(deny());
    }
    for dir in dirs.iter().filter(|p| p.is_absolute()) {
        let names = if cfg!(windows) && p.extension().is_none() {
            vec![format!("{exe}.exe"), format!("{exe}.cmd")]
        } else {
            vec![exe.into()]
        };
        for name in names {
            if let Some(file) = outside(&dir.join(name), root) {
                return Ok(file);
            }
        }
    }
    Err(deny())
}
// Parse only an npm launcher pointing at an installed package. Never execute
// the wrapper. The package's own bin declaration must match the command.
fn npm(shim: &Path, root: &Path, dirs: &[PathBuf]) -> Result<(PathBuf, PathBuf), TerminalError> {
    if shim.metadata()?.len() > 65536 {
        return Err(deny());
    }
    let source = fs::read_to_string(shim)?.replace('\\', "/");
    let dir = shim.parent().ok_or_else(deny)?;
    let name = shim.file_stem().and_then(|n| n.to_str()).ok_or_else(deny)?;
    let path = if matches!(name, "npm" | "npx")
        && source.contains("%*")
        && source.contains(&format!("%~dp0/node_modules/npm/bin/{name}-cli.js"))
    {
        if name == "npm" {
            "npm/bin/npm-cli.js"
        } else {
            "npm/bin/npx-cli.js"
        }
    } else {
        let line = source
            .lines()
            .find(|line| line.contains("%*") && line.contains("%dp0%/node_modules/"))
            .ok_or_else(deny)?;
        line.split_once("%dp0%/node_modules/")
            .ok_or_else(deny)?
            .1
            .split('"')
            .next()
            .ok_or_else(deny)?
    };
    if path
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == ".." || s.contains(':'))
    {
        return Err(deny());
    }
    let package = path
        .split('/')
        .take(if path.starts_with('@') { 2 } else { 1 })
        .collect::<Vec<_>>()
        .join("/");
    let pkg = dir.join("node_modules").join(&package);
    let manifest = outside(&pkg.join("package.json"), root).ok_or_else(deny)?;
    if manifest.metadata()?.len() > 1024 * 1024 {
        return Err(deny());
    }
    let data: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
    let bin = data["bin"][name]
        .as_str()
        .or_else(|| {
            data["bin"]
                .as_str()
                .filter(|_| package.rsplit('/').next() == Some(name))
        })
        .ok_or_else(deny)?;
    let expected = format!("{package}/{}", bin.trim_start_matches("./"));
    if expected != path || ![".js", ".cjs", ".mjs"].iter().any(|e| path.ends_with(e)) {
        return Err(deny());
    }
    let entry = outside(&dir.join("node_modules").join(path), root).ok_or_else(deny)?;
    let node = outside(&dir.join("node.exe"), root)
        .or_else(|| find("node", root, dirs).ok())
        .ok_or_else(deny)?;
    if cfg!(windows)
        && !node
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err(deny());
    }
    Ok((node, entry))
}
fn identity(exe: &Path, entry: Option<&Path>) -> Result<String, TerminalError> {
    if let Some(entry) = entry {
        hash_launch_files(&[exe, entry])
    } else {
        hash_launch_files(&[exe])
    }
}
impl Resolved {
    pub fn new(root: &Path, cmd: &AllowedCommandV1, mode: Mode) -> Result<Self, TerminalError> {
        Self::resolve(root, cmd, mode, &path::search())
    }
    fn resolve(
        root: &Path,
        cmd: &AllowedCommandV1,
        mode: Mode,
        dirs: &[PathBuf],
    ) -> Result<Self, TerminalError> {
        let root = root.canonicalize()?;
        let mut exe = find(&cmd.executable, &root, dirs)?;
        let mut args = cmd.args.clone();
        let stem = exe
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let ext = exe
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let shell = matches!(
            stem.as_str(),
            "cmd" | "powershell" | "pwsh" | "sh" | "bash" | "zsh" | "dash" | "fish"
        );
        if shell != (mode == Mode::DeclaredShell)
            || matches!(ext.as_str(), "ps1" | "bat" | "lnk" | "vbs" | "sh")
            || (cfg!(windows) && !matches!(ext.as_str(), "exe" | "cmd"))
        {
            return Err(deny());
        }
        if args.iter().any(|a| {
            a.contains(['\0', '\n', '\r'])
                || (!shell && a.contains(['|', '>', '<']))
                || a.to_ascii_lowercase().starts_with("-encodedcommand")
        }) {
            return Err(deny());
        }
        if shell {
            let conventional = match (stem.as_str(), args.as_slice()) {
                ("pwsh" | "powershell", [profile, action, script]) => {
                    profile.eq_ignore_ascii_case("-NoProfile")
                        && action.eq_ignore_ascii_case("-Command")
                        && !script.to_lowercase().contains("add-type")
                }
                ("sh" | "bash" | "dash" | "zsh" | "fish", [flag, _]) => flag == "-c",
                _ => false,
            };
            if !conventional {
                return Err(deny());
            }
        }
        if matches!(stem.as_str(), "git" | "git-lfs")
            && !matches!(args.as_slice(),[action] if action=="status"|| action=="diff")
        {
            return Err(deny());
        }
        // rustup also ships Cargo as a symlink on Unix. Keep the resolved
        // binary pinned and preserve the selected tool name for dispatch.
        let cargo_proxy = stem == "rustup"
            && Path::new(&cmd.executable)
                .file_stem()
                .is_some_and(|s| s == "cargo");
        if (stem == "cargo" || cargo_proxy)
            && args.iter().any(|a| {
                a == "--target-dir"
                    || a.starts_with("--target-dir=")
                    || a.starts_with("--config")
                    || a == "rustc"
            })
        {
            return Err(deny());
        }
        let mut entry = None;
        if ext == "cmd" {
            let (node, js) = npm(&exe, &root, dirs)?;
            args.insert(0, js.to_string_lossy().into_owned());
            exe = node;
            entry = Some(js);
        }
        let digest = identity(&exe, entry.as_deref())?;
        Ok(Self {
            #[cfg(unix)]
            cargo_proxy,
            exe,
            args,
            entry,
            root,
            digest,
            mode,
        })
    }
    pub fn executable(&self) -> &Path {
        &self.exe
    }
    pub fn requested_only(&self) -> bool {
        self.mode == Mode::DeclaredShell
    }
    pub async fn run(
        &self,
        stop: &CancellationToken,
        limit: u32,
        config: &environment::Network,
    ) -> Result<Output, TerminalError> {
        if stop.is_cancelled() {
            return Err(TerminalError::Cancelled);
        }
        if identity(&self.exe, self.entry.as_deref())? != self.digest {
            return Err(deny());
        }
        let mut cmd = tokio::process::Command::new(&self.exe);
        #[cfg(unix)]
        if self.cargo_proxy {
            cmd.arg0("cargo");
        }
        cmd.args(&self.args)
            .current_dir(&self.root)
            .env_clear()
            .envs(environment::build_environment(&self.root))
            .envs(environment::inherited_network(config, false))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, tree) =
            ProcessTreeJob::spawn_with_limit(&mut cmd, limit).map_err(io::Error::from)?;
        let stdout = child.stdout.take().ok_or_else(deny)?;
        let stderr = child.stderr.take().ok_or_else(deny)?;
        let execute = async {
            let (out, err, status) =
                tokio::try_join!(capture(stdout), capture(stderr), child.wait())?;
            if !status.success()
                && (environment::certificate_error(&err) || environment::certificate_error(&out))
            {
                return Err(TerminalError::Certificate);
            }
            Ok(Output {
                success: status.success(),
                stdout: out,
                stderr: err,
            })
        };
        let result = tokio::select! {
            biased;
            _=stop.cancelled()=>Err(TerminalError::Cancelled),
            reason=breaker::watch(&tree)=>Err(reason),
            result=execute=>result,
        };
        if result.is_err() {
            tree.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result
    }
}
async fn capture(mut stream: impl AsyncRead + Unpin) -> io::Result<String> {
    const LIMIT: usize = 256 * 1024;
    let mut decoder = decode::Lines::default();
    let mut text = String::new();
    let mut bytes = 0;
    let mut chunk = [0; 8192];
    loop {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        let keep = count.min(LIMIT - bytes);
        if keep > 0 {
            text.push_str(&decoder.feed(&chunk[..keep]));
            bytes += keep;
        }
    }
    text.push_str(&decoder.finish());
    if bytes == LIMIT {
        text.push_str("\n[output truncated]");
    }
    Ok(sanitize_terminal_text_bounded(text.as_bytes(), LIMIT))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(name: &str, args: &[&str]) -> AllowedCommandV1 {
        AllowedCommandV1 {
            executable: name.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }
    #[test]
    fn resolved_literal_argv() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        fs::create_dir(&root).unwrap();
        let tool = d.path().join("build.exe");
        fs::write(&tool, b"test").unwrap();
        let cmd = command("build.exe", &["--file", "a b", "$literal"]);
        let resolved = Resolved::resolve(&root, &cmd, Mode::Direct, &[d.path().into()]).unwrap();
        assert_eq!(resolved.exe, tool.canonicalize().unwrap());
        assert_eq!(resolved.args, cmd.args);
    }
    #[test]
    fn npm_shim_targets_the_entrypoint() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        let pkg = d.path().join("node_modules/npm");
        fs::create_dir_all(&pkg).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(pkg.join("package.json"), r#"{"bin":{"npm":"cli.js"}}"#).unwrap();
        fs::write(pkg.join("cli.js"), "entry").unwrap();
        fs::write(d.path().join("node.exe"), "node").unwrap();
        fs::write(
            d.path().join("npm.cmd"),
            r#""%_prog%" "%dp0%\node_modules\npm\cli.js" %*"#,
        )
        .unwrap();
        let resolved = Resolved::resolve(
            &root,
            &command("npm.cmd", &["test"]),
            Mode::Direct,
            &[d.path().into()],
        )
        .unwrap();
        assert_eq!(
            resolved.exe,
            d.path().join("node.exe").canonicalize().unwrap()
        );
        assert_eq!(
            resolved.args[0],
            pkg.join("cli.js").canonicalize().unwrap().to_string_lossy()
        );
    }
    #[test]
    fn reject_untrusted_wrappers() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        fs::create_dir(&root).unwrap();
        for file in ["evil.bat", "evil.ps1", "evil.cmd", "cmd.exe"] {
            fs::write(d.path().join(file), "unexpected").unwrap();
            assert!(
                Resolved::resolve(&root, &command(file, &[]), Mode::Direct, &[d.path().into()])
                    .is_err()
            );
        }
    }
    #[test]
    fn declared_shell_is_requested() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        fs::create_dir(&root).unwrap();
        let dirs = [d.path().into()];
        fs::write(d.path().join("pwsh.exe"), "test").unwrap();
        fs::write(d.path().join("cmd.exe"), "test").unwrap();
        fs::write(d.path().join("tool.exe"), "test").unwrap();
        assert!(
            Resolved::resolve(&root, &command("tool.exe", &["a|b"]), Mode::Direct, &dirs).is_err()
        );
        assert!(
            Resolved::resolve(
                &root,
                &command("cmd.exe", &["/d", "/c", "a|b"]),
                Mode::DeclaredShell,
                &dirs
            )
            .is_err()
        );
        assert!(
            Resolved::resolve(
                &root,
                &command("pwsh.exe", &["-NoProfile", "-Command", "a|b"]),
                Mode::DeclaredShell,
                &dirs
            )
            .unwrap()
            .requested_only()
        );
    }
}
