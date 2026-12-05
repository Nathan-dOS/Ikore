//! Revision-oriented Git subprocess trait, std-only `SystemGit`, and object/diff/stage readers (`4-Q77`, `4-Q78`).

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use super::{BranchSwitchError, BranchSwitchErrorCode};

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

/// Raw output from a single direct-argv Git subprocess invocation (`4-Q78`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommandOutput {
    pub status_code: Option<i32>,
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Host-injectable Git subprocess runner (`4-Q78`).
///
/// Implementations must execute `git` directly via argv (never a shell), disable
/// interactive terminal/credential prompts, and keep raw stdout bytes intact for
/// `cat-file --batch` and NUL-delimited plumbing output.
pub trait GitRunner: Send + Sync {
    fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin: Option<&[u8]>,
        read_only: bool,
    ) -> Result<GitCommandOutput, BranchSwitchError>;
}

/// Std-only default [`GitRunner`] (`4-Q78`, Feature 28 `I7`).
///
/// Resolves `git` once from absolute entries in `PATH` (never from relative entries
/// or the repository working directory), rejects wrapper extensions, spawns without
/// a shell or visible console window, forces non-interactive prompt env vars, and
/// prepends `-c core.quotepath=false`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemGit;

static RESOLVED_SYSTEM_GIT: OnceLock<Result<PathBuf, String>> = OnceLock::new();

impl SystemGit {
    /// Returns the cached absolute path to the resolved system `git` executable.
    pub fn resolved_executable() -> Result<&'static Path, BranchSwitchError> {
        let resolved = RESOLVED_SYSTEM_GIT.get_or_init(|| {
            let path_env = std::env::var_os("PATH").unwrap_or_default();
            resolve_git_binary_in_path(&path_env, None)
        });
        match resolved {
            Ok(path) => Ok(path.as_path()),
            Err(message) => Err(git_error(BranchSwitchErrorCode::SwitchFailed, message)),
        }
    }

    fn execute_with_binary(
        git_path: &Path,
        cwd: &Path,
        args: &[&str],
        stdin_bytes: Option<&[u8]>,
        read_only: bool,
    ) -> Result<GitCommandOutput, BranchSwitchError> {
        let mut command = Command::new(git_path);
        command
            .arg("-c")
            .arg("core.quotepath=false")
            .args(args)
            .current_dir(cwd)
            .stdin(if stdin_bytes.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never");
        if read_only {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW_FLAG);
        }

        let mut child = command.spawn().map_err(|error| {
            git_error(
                BranchSwitchErrorCode::SwitchFailed,
                format!("Failed to launch git: {error}"),
            )
        })?;

        let stdin_writer = if let Some(bytes) = stdin_bytes {
            let mut pipe = child.stdin.take().ok_or_else(|| {
                git_error(
                    BranchSwitchErrorCode::SwitchFailed,
                    "Git stdin pipe unavailable.",
                )
            })?;
            let owned = bytes.to_vec();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&owned);
            }))
        } else {
            None
        };

        let mut stdout_pipe = child.stdout.take().ok_or_else(|| {
            git_error(
                BranchSwitchErrorCode::SwitchFailed,
                "Git stdout pipe unavailable.",
            )
        })?;
        let mut stderr_pipe = child.stderr.take().ok_or_else(|| {
            git_error(
                BranchSwitchErrorCode::SwitchFailed,
                "Git stderr pipe unavailable.",
            )
        })?;

        let stderr_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf);
            buf
        });

        let mut stdout = Vec::new();
        let read_result = stdout_pipe.read_to_end(&mut stdout);
        if let Some(writer) = stdin_writer {
            let _ = writer.join();
        }
        let stderr = stderr_reader.join().unwrap_or_default();
        let status = child.wait().map_err(|error| {
            git_error(
                BranchSwitchErrorCode::SwitchFailed,
                format!("Failed while waiting for git: {error}"),
            )
        })?;
        read_result.map_err(|error| {
            git_error(
                BranchSwitchErrorCode::SwitchFailed,
                format!("Failed reading git stdout: {error}"),
            )
        })?;

        Ok(GitCommandOutput {
            status_code: status.code(),
            success: status.success(),
            stdout,
            stderr,
        })
    }
}

impl GitRunner for SystemGit {
    fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin: Option<&[u8]>,
        read_only: bool,
    ) -> Result<GitCommandOutput, BranchSwitchError> {
        let git_path = Self::resolved_executable()?;
        if let Ok(canonical_cwd) = std::fs::canonicalize(cwd)
            && git_path.starts_with(&canonical_cwd)
        {
            return Err(git_error(
                BranchSwitchErrorCode::SwitchFailed,
                "Refusing to run a git binary located inside the repository directory.",
            ));
        }
        Self::execute_with_binary(git_path, cwd, args, stdin, read_only)
    }
}

/// Resolves `git` from absolute directories in `path_env`, skipping relative entries,
/// rejecting wrapper scripts/shortcuts, and optionally refusing binaries under `forbidden_root`.
pub fn resolve_git_binary_in_path(
    path_env: &OsStr,
    forbidden_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let canonical_forbidden = forbidden_root.and_then(|root| std::fs::canonicalize(root).ok());
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        for candidate in git_candidate_paths(&dir) {
            if !candidate.is_file() {
                continue;
            }
            if is_disallowed_wrapper(&candidate) {
                return Err(format!(
                    "Refusing git wrapper executable: {}",
                    candidate.display()
                ));
            }
            let canonical = std::fs::canonicalize(&candidate).map_err(|error| {
                format!(
                    "Failed to canonicalize git executable {}: {error}",
                    candidate.display()
                )
            })?;
            if is_disallowed_wrapper(&canonical) {
                return Err(format!(
                    "Refusing git wrapper executable: {}",
                    canonical.display()
                ));
            }
            if let Some(ref forbidden) = canonical_forbidden
                && canonical.starts_with(forbidden)
            {
                return Err(format!(
                    "Refusing git executable inside repository root: {}",
                    canonical.display()
                ));
            }
            return Ok(canonical);
        }
    }
    Err("Could not find git on PATH.".to_owned())
}

fn git_candidate_paths(dir: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        vec![
            dir.join("git.exe"),
            dir.join("git.cmd"),
            dir.join("git.bat"),
            dir.join("git.ps1"),
            dir.join("git.lnk"),
            dir.join("git.vbs"),
            dir.join("git.js"),
            dir.join("git.com"),
            dir.join("git"),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![dir.join("git"), dir.join("git.sh"), dir.join("git.cmd")]
    }
}

fn is_disallowed_wrapper(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "cmd" | "bat" | "ps1" | "lnk" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "sh" | "com"
    )
}

/// Resolved Git administrative directories supporting normal repos, `.git` files, and linked worktrees (`4-Q77`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDirectories {
    pub git_dir: PathBuf,
    pub git_common_dir: PathBuf,
}

/// Resolves `--git-dir` and `--git-common-dir` against `repo_root` (`4-Q77`).
pub fn resolve_git_directories(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<GitDirectories, BranchSwitchError> {
    let out = git.run(
        repo_root,
        &["rev-parse", "--git-dir", "--git-common-dir"],
        None,
        true,
    )?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Could not resolve Git directory.",
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let raw_dir = lines.next().ok_or_else(|| {
        git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Git did not return --git-dir.",
        )
    })?;
    let raw_common = lines.next().unwrap_or(raw_dir);
    Ok(GitDirectories {
        git_dir: absolutize_git_dir(repo_root, raw_dir),
        git_common_dir: absolutize_git_dir(repo_root, raw_common),
    })
}

fn absolutize_git_dir(repo_root: &Path, raw: &str) -> PathBuf {
    let candidate = PathBuf::from(raw);
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        repo_root.join(candidate)
    };
    std::fs::canonicalize(&joined).unwrap_or(joined)
}

/// One Git object read via `git cat-file --batch` (`4-Q78`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRevisionObject {
    pub oid: String,
    pub kind: String,
    pub bytes: Vec<u8>,
}

/// Reads a batch of Git object specs (`<oid>` or `<rev>:<path>`) using `git cat-file --batch` (`4-Q78`).
///
/// Missing entries return `None` in the corresponding position without failing the batch.
/// Reusable by slice `4g`, Feature 28's read-only branch view, and Feature 30's Nebula main-branch reader.
pub fn read_git_objects_batch(
    git: &dyn GitRunner,
    repo_root: &Path,
    specs: &[&str],
) -> Result<Vec<Option<GitRevisionObject>>, BranchSwitchError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for spec in specs {
        if spec.contains('\n') || spec.contains('\r') || spec.contains('\0') {
            return Err(git_error(
                BranchSwitchErrorCode::InvalidBranch,
                "Invalid Git object specification.",
            ));
        }
        input.extend_from_slice(spec.as_bytes());
        input.push(b'\n');
    }
    let out = git.run(
        repo_root,
        &["cat-file", "--batch"],
        Some(input.as_slice()),
        true,
    )?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        ));
    }
    parse_cat_file_batch_output(&out.stdout, specs.len())
}

fn parse_cat_file_batch_output(
    raw: &[u8],
    expected_count: usize,
) -> Result<Vec<Option<GitRevisionObject>>, BranchSwitchError> {
    let mut results = Vec::with_capacity(expected_count);
    let mut pos = 0usize;
    for _ in 0..expected_count {
        let Some(rel_nl) = raw[pos..].iter().position(|&b| b == b'\n') else {
            return Err(git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Truncated git cat-file --batch response.",
            ));
        };
        let header_bytes = &raw[pos..pos + rel_nl];
        let header_bytes = header_bytes.strip_suffix(b"\r").unwrap_or(header_bytes);
        let header = std::str::from_utf8(header_bytes).map_err(|_| {
            git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Invalid UTF-8 header in git cat-file --batch response.",
            )
        })?;
        pos += rel_nl + 1;

        if header.ends_with(" missing")
            || header.ends_with(" ambiguous")
            || header.ends_with(" submodule")
        {
            results.push(None);
            continue;
        }
        let mut parts = header.split(' ');
        let oid = parts.next().unwrap_or_default();
        let kind = parts.next().unwrap_or_default();
        let size_str = parts.next().unwrap_or_default();
        let size = size_str.parse::<usize>().map_err(|_| {
            git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Malformed object size in git cat-file --batch response.",
            )
        })?;
        if parts.next().is_some() || oid.is_empty() || kind.is_empty() {
            return Err(git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Malformed header in git cat-file --batch response.",
            ));
        }
        if raw.len().saturating_sub(pos) < size {
            return Err(git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Truncated object body in git cat-file --batch response.",
            ));
        }
        let bytes = raw[pos..pos + size].to_vec();
        pos += size;
        if raw.get(pos) == Some(&b'\n') {
            pos += 1;
        } else if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else {
            return Err(git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Missing trailing delimiter in git cat-file --batch response.",
            ));
        }
        results.push(Some(GitRevisionObject {
            oid: oid.to_owned(),
            kind: kind.to_owned(),
            bytes,
        }));
    }
    Ok(results)
}

/// Reads the blob bytes of `repo_path` at `revision` (OID or ref) without touching the working tree (`4-Q78`).
pub fn read_revision_file(
    git: &dyn GitRunner,
    repo_root: &Path,
    revision: &str,
    repo_path: &str,
) -> Result<Option<Vec<u8>>, BranchSwitchError> {
    let norm = normalize_repo_path(repo_path);
    let spec = format!("{revision}:{norm}");
    let mut batch = read_git_objects_batch(git, repo_root, &[spec.as_str()])?;
    Ok(batch.pop().flatten().and_then(|obj| {
        if obj.kind == "blob" {
            Some(obj.bytes)
        } else {
            None
        }
    }))
}

/// Single entry from `git diff --name-status -z -M <old> <new>` (`4-Q78`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameStatusEntry {
    Added(String),
    Modified(String),
    Deleted(String),
    Renamed { old_path: String, new_path: String },
    Copied { old_path: String, new_path: String },
    TypeChanged(String),
    Unmerged(String),
}

impl NameStatusEntry {
    /// Returns every repository-relative path referenced by this diff entry (both ends for renames).
    pub fn affected_paths(&self) -> Vec<&str> {
        match self {
            Self::Added(p)
            | Self::Modified(p)
            | Self::Deleted(p)
            | Self::TypeChanged(p)
            | Self::Unmerged(p) => vec![p.as_str()],
            Self::Renamed { old_path, new_path } | Self::Copied { old_path, new_path } => {
                vec![old_path.as_str(), new_path.as_str()]
            }
        }
    }
}

/// Computes `git diff --name-status -z -M <old_rev> <new_rev>` (`4-Q78`, `BS-R04`).
pub fn diff_name_status(
    git: &dyn GitRunner,
    repo_root: &Path,
    old_rev: &str,
    new_rev: &str,
) -> Result<Vec<NameStatusEntry>, BranchSwitchError> {
    let out = git.run(
        repo_root,
        &["diff", "--name-status", "-z", "-M", old_rev, new_rev],
        None,
        true,
    )?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        ));
    }
    parse_diff_name_status_z(&out.stdout)
}

/// Parses NUL-delimited output of `git diff --name-status -z -M`.
pub(crate) fn parse_diff_name_status_z(
    raw: &[u8],
) -> Result<Vec<NameStatusEntry>, BranchSwitchError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut tokens = raw.split(|&b| b == 0).peekable();
    let mut entries = Vec::new();
    while let Some(status_bytes) = tokens.next() {
        if status_bytes.is_empty() {
            continue;
        }
        let status = std::str::from_utf8(status_bytes).map_err(|_| {
            git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "Invalid UTF-8 status in git diff output.",
            )
        })?;
        let code = status.as_bytes().first().copied().unwrap_or_default();
        let next_path = |iter: &mut std::iter::Peekable<std::slice::Split<'_, u8, _>>| -> Result<String, BranchSwitchError> {
            let bytes = iter.next().ok_or_else(|| {
                git_error(
                    BranchSwitchErrorCode::IndexUnavailable,
                    "Truncated path in git diff --name-status -z output.",
                )
            })?;
            let path = std::str::from_utf8(bytes).map_err(|_| {
                git_error(
                    BranchSwitchErrorCode::IndexUnavailable,
                    "Non-UTF-8 path in git diff output.",
                )
            })?;
            Ok(normalize_repo_path(path))
        };
        match code {
            b'A' => entries.push(NameStatusEntry::Added(next_path(&mut tokens)?)),
            b'M' => entries.push(NameStatusEntry::Modified(next_path(&mut tokens)?)),
            b'D' => entries.push(NameStatusEntry::Deleted(next_path(&mut tokens)?)),
            b'T' => entries.push(NameStatusEntry::TypeChanged(next_path(&mut tokens)?)),
            b'U' => entries.push(NameStatusEntry::Unmerged(next_path(&mut tokens)?)),
            b'R' => {
                let old_path = next_path(&mut tokens)?;
                let new_path = next_path(&mut tokens)?;
                entries.push(NameStatusEntry::Renamed { old_path, new_path });
            }
            b'C' => {
                let old_path = next_path(&mut tokens)?;
                let new_path = next_path(&mut tokens)?;
                entries.push(NameStatusEntry::Copied { old_path, new_path });
            }
            _ => {
                // Unknown one-path status token (e.g. X): preserve path as modified for safety.
                entries.push(NameStatusEntry::Modified(next_path(&mut tokens)?));
            }
        }
    }
    Ok(entries)
}

/// Stage 1 (base), stage 2 (ours), and stage 3 (theirs) contents of an unmerged Git index entry (`4-Q78`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictStages {
    pub path: String,
    pub base: Option<Vec<u8>>,
    pub ours: Option<Vec<u8>>,
    pub theirs: Option<Vec<u8>>,
}

/// Lists all distinct unmerged repository-relative paths in the Git index (`git ls-files -u -z`).
pub fn read_unmerged_paths(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<Vec<String>, BranchSwitchError> {
    let out = git.run(repo_root, &["ls-files", "-u", "-z"], None, true)?;
    if !out.success {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        if let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) {
            let norm = normalize_repo_path(path);
            if !paths.contains(&norm) {
                paths.push(norm);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

/// Reads stage 1 (`base`), stage 2 (`ours`), and stage 3 (`theirs`) blobs for `repo_path` (`4-Q78`).
///
/// Returns `Ok(None)` when `repo_path` has no unmerged entries in the Git index.
pub fn read_conflict_stages(
    git: &dyn GitRunner,
    repo_root: &Path,
    repo_path: &str,
) -> Result<Option<ConflictStages>, BranchSwitchError> {
    let norm = normalize_repo_path(repo_path);
    let out = git.run(
        repo_root,
        &["ls-files", "-u", "-z", "--", norm.as_str()],
        None,
        true,
    )?;
    if !out.success {
        return Ok(None);
    }
    let mut base_oid: Option<String> = None;
    let mut ours_oid: Option<String> = None;
    let mut theirs_oid: Option<String> = None;
    for entry in out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let meta = std::str::from_utf8(&entry[..tab]).unwrap_or_default();
        let entry_path = std::str::from_utf8(&entry[tab + 1..]).unwrap_or_default();
        if normalize_repo_path(entry_path) != norm {
            continue;
        }
        let mut fields = meta.split_whitespace();
        let _mode = fields.next();
        let Some(oid) = fields.next() else { continue };
        let Some(stage) = fields.next() else { continue };
        match stage {
            "1" => base_oid = Some(oid.to_owned()),
            "2" => ours_oid = Some(oid.to_owned()),
            "3" => theirs_oid = Some(oid.to_owned()),
            _ => {}
        }
    }
    if base_oid.is_none() && ours_oid.is_none() && theirs_oid.is_none() {
        return Ok(None);
    }
    let mut specs: Vec<String> = Vec::new();
    let base_idx = base_oid.map(|oid| {
        let idx = specs.len();
        specs.push(oid);
        idx
    });
    let ours_idx = ours_oid.map(|oid| {
        let idx = specs.len();
        specs.push(oid);
        idx
    });
    let theirs_idx = theirs_oid.map(|oid| {
        let idx = specs.len();
        specs.push(oid);
        idx
    });
    let spec_refs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let mut objects = read_git_objects_batch(git, repo_root, &spec_refs)?;
    let take_blob = |idx: Option<usize>, list: &mut Vec<Option<GitRevisionObject>>| {
        idx.and_then(|i| list.get_mut(i).and_then(Option::take))
            .map(|obj| obj.bytes)
    };
    Ok(Some(ConflictStages {
        path: norm,
        base: take_blob(base_idx, &mut objects),
        ours: take_blob(ours_idx, &mut objects),
        theirs: take_blob(theirs_idx, &mut objects),
    }))
}

/// Computes the Git blob OID for `bytes` at `repo_path` with repository commit filters (`4-Q80`).
pub fn hash_object_with_filters(
    git: &dyn GitRunner,
    repo_root: &Path,
    repo_path: &str,
    bytes: &[u8],
) -> Result<String, BranchSwitchError> {
    let norm = normalize_repo_path(repo_path);
    let path_arg = format!("--path={norm}");
    let out = git.run(
        repo_root,
        &["hash-object", path_arg.as_str(), "--stdin"],
        Some(bytes),
        true,
    )?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Failed to hash object with Git filters.",
        ));
    }
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if oid.is_empty() {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Git hash-object returned an empty OID.",
        ));
    }
    Ok(oid)
}

/// Checks whether `ancestor_oid` is an ancestor of `descendant_oid` (`4-Q81`).
pub fn is_commit_ancestor(
    git: &dyn GitRunner,
    repo_root: &Path,
    ancestor_oid: &str,
    descendant_oid: &str,
) -> Result<bool, BranchSwitchError> {
    if ancestor_oid.is_empty() {
        return Ok(true);
    }
    if descendant_oid.is_empty() {
        return Ok(false);
    }
    let out = git.run(
        repo_root,
        &["merge-base", "--is-ancestor", ancestor_oid, descendant_oid],
        None,
        true,
    )?;
    match out.status_code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Ok(false),
    }
}

/// Resolves blob OIDs for `paths` inside `tree_oid` using `git ls-tree -r -z` (`4-Q81`).
///
/// Absent paths are returned as `(normalized_path, None)` so deletion receipts can match explicitly.
pub fn list_tree_blobs(
    git: &dyn GitRunner,
    repo_root: &Path,
    tree_oid: &str,
    paths: &[String],
) -> Result<Vec<(String, Option<String>)>, BranchSwitchError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let normalized: Vec<String> = paths.iter().map(|p| normalize_repo_path(p)).collect();
    let mut args = vec!["ls-tree", "-r", "-z", tree_oid, "--"];
    for path in &normalized {
        args.push(path.as_str());
    }
    let out = git.run(repo_root, &args, None, true)?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Failed to inspect candidate Git tree.",
        ));
    }
    let mut found = std::collections::HashMap::<String, String>::new();
    for entry in out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let meta = std::str::from_utf8(&entry[..tab]).unwrap_or_default();
        let path = std::str::from_utf8(&entry[tab + 1..]).unwrap_or_default();
        let mut fields = meta.split_whitespace();
        let _mode = fields.next();
        let kind = fields.next();
        let oid = fields.next();
        if kind == Some("blob")
            && let Some(oid) = oid
        {
            found.insert(normalize_repo_path(path), oid.to_owned());
        }
    }
    Ok(normalized
        .into_iter()
        .map(|path| {
            let oid = found.get(&path).cloned();
            (path, oid)
        })
        .collect())
}

/// Lists valid `Ikore-Publication` trailer values present in the history ending at `tip_oid`
/// (starting after `since_base`, or from root commits when `since_base` is `None` or empty) (`4-Q81`).
pub fn list_publication_trailers_in_history(
    git: &dyn GitRunner,
    repo_root: &Path,
    since_base: Option<&str>,
    tip_oid: &str,
) -> Result<Vec<String>, BranchSwitchError> {
    if tip_oid.is_empty() {
        return Ok(Vec::new());
    }
    let range = match since_base.map(str::trim).filter(|s| !s.is_empty()) {
        Some(base) => format!("{base}..{tip_oid}"),
        None => tip_oid.to_owned(),
    };
    let out = git.run(
        repo_root,
        &[
            "log",
            "--format=%(trailers:key=Ikore-Publication,valueonly)",
            range.as_str(),
        ],
        None,
        true,
    )?;
    if !out.success {
        return Ok(Vec::new());
    }
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let candidate = line.trim();
        if super::pure::is_valid_publication_id(candidate) && seen.insert(candidate.to_owned()) {
            ids.push(candidate.to_owned());
        }
    }
    Ok(ids)
}

/// Checks whether a Git commit/object OID is currently readable in `repo_root` (`BS-R13`, `4-Q79`).
pub fn is_object_readable(git: &dyn GitRunner, repo_root: &Path, rev: &str) -> bool {
    if rev.trim().is_empty() {
        return false;
    }
    let spec = format!("{rev}^{{commit}}");
    git.run(repo_root, &["cat-file", "-e", spec.as_str()], None, true)
        .is_ok_and(|out| out.success)
}

pub(crate) fn normalize_repo_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    replaced.trim_start_matches("./").to_owned()
}

pub(crate) fn git_error(
    code: BranchSwitchErrorCode,
    message: impl Into<String>,
) -> BranchSwitchError {
    BranchSwitchError {
        code,
        message: message.into(),
    }
}
