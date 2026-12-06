//! App-initiated branch listing, impact preview, dirty-tree fingerprinting, stash-on-click,
//! controlled `git switch`, watcher pause/resume, and selective generation updates
//! (`BS-R01`–`BS-R05`, `4-Q76`, `4-Q82`, `4-Q85`, `4-Q86`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use ikore_text_policy::lower_hex;
use sha2::{Digest, Sha256};

use crate::coordinates::StarState;
use crate::events::{SkyEventCause, SkyEventCauseKind};
use crate::index::{
    ConstellationDelta, GenerationIdentity, IndexError, IndexErrorCode,
    active_generation_for_branch, affected_stars_in_generation, anchored_code_paths_in_generation,
    clone_generation_to_branch_same_tree, live_constellation_paths,
    publish_generation_delta_with_paths_and_cause, read_star_state_in_branch,
    rebuild_index_isolating_invalid_stars, rebuild_index_with_cause, relabel_generation_same_tree,
};
use crate::observatory::{
    ConstellationId, StarId, checkout_guard, parse_constellation_frontmatter,
};

use super::context::{CheckoutExecutionActivity, SkyGitHostContext};
use super::git_runner::{
    GitRunner, NameStatusEntry, diff_name_status, git_error, is_object_readable,
    normalize_repo_path, read_unmerged_paths,
};
use super::pure::check_manifest_format_version_impl;
use super::{
    BranchInventory, BranchSwitchError, BranchSwitchErrorCode, BranchSwitchOutcome,
    BranchSwitchPreview, DirtyWorktreeAction, WatcherControl,
};

const RECOVERY_DIR_PREFIX: &str = "observatory/.sky/recovery/";
const RECOVERY_DIR_EXACT: &str = "observatory/.sky/recovery";
const SUPPORTED_FORMAT_VERSION: u32 = 1;

/// Fixed message returned when a running writing execution blocks a branch switch (`BS-R02`, `4-Q76`).
pub const PULSATION_RUNNING_MESSAGE: &str =
    "Pause the running pulsation before switching branches.";
/// Fixed message returned when a paused execution holds files and `StashAndSwitch` is requested (`4-Q76`).
pub const EXECUTION_HOLDS_FILES_MESSAGE: &str =
    "A paused execution holds files in this checkout. Commit them or cancel the switch.";
/// Fixed message returned when checkout state diverges between preview and execution (`BS-R03`, `4-Q85`).
pub const SWITCH_CONTEXT_CHANGED_MESSAGE: &str = "The checkout changed. Review the switch again.";
/// Fixed message returned when `git switch` fails (`BS-R04`).
pub const SWITCH_FAILED_MESSAGE: &str = "Could not switch branches.";

/// Snapshot of HEAD identity, eligible dirty worktree paths, and cryptographic fingerprint (`4-Q85`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutStatusSnapshot {
    pub branch: String,
    pub symbolic_ref: String,
    pub head_oid: String,
    pub dirty_paths: Vec<String>,
    pub dirty_worktree: bool,
    pub checkout_fingerprint: String,
}

/// Resolved destination of a branch switch request (`4-Q86`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum TargetBranchResolution {
    Local {
        name: String,
        oid: String,
    },
    RemoteTrack {
        remote_ref: String,
        local_name: String,
        oid: String,
    },
}

impl TargetBranchResolution {
    fn oid(&self) -> &str {
        match self {
            Self::Local { oid, .. } | Self::RemoteTrack { oid, .. } => oid,
        }
    }

    fn local_name(&self) -> &str {
        match self {
            Self::Local { name, .. }
            | Self::RemoteTrack {
                local_name: name, ..
            } => name,
        }
    }
}

/// Full outcome returned by [`execute_branch_switch_with`] so the host can emit `sky_events`
/// before calling `prune_retired_generations` and revoke `E2` tokens on branch change (`4-Q82`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSwitchExecutionResult {
    pub outcome: BranchSwitchOutcome,
    pub generation: GenerationIdentity,
    pub branch_changed: bool,
    pub tree_changed: bool,
}

/// RAII guard guaranteeing `resume_watchers()` runs on every exit path, including errors (`BS-R04`).
pub(crate) struct WatcherPauseGuard<'a> {
    watchers: &'a mut dyn WatcherControl,
}

impl<'a> WatcherPauseGuard<'a> {
    pub(crate) fn pause(watchers: &'a mut dyn WatcherControl) -> Self {
        watchers.pause_watchers();
        Self { watchers }
    }
}

impl Drop for WatcherPauseGuard<'_> {
    fn drop(&mut self) {
        self.watchers.resume_watchers();
    }
}

/// Lists local and remote branches in separate sorted groups (`BS-R01`, `4-Q78`).
pub fn list_branches_grouped_with(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<BranchInventory, BranchSwitchError> {
    let current_branch = read_current_branch_name(git, repo_root)?;

    let local_out = git.run(
        repo_root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname:short)",
            "refs/heads",
        ],
        None,
        true,
    )?;
    if !local_out.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Could not list local branches.",
        ));
    }
    let mut local_branches: Vec<String> = String::from_utf8_lossy(&local_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    local_branches.sort();
    local_branches.dedup();

    let remote_out = git.run(
        repo_root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname:short)\t%(symref)",
            "refs/remotes",
        ],
        None,
        true,
    )?;
    if !remote_out.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Could not list remote branches.",
        ));
    }
    let mut remote_branches: Vec<String> = String::from_utf8_lossy(&remote_out.stdout)
        .lines()
        .filter_map(|line| {
            let (name, symref) = line.split_once('\t').unwrap_or((line, ""));
            let name = name.trim();
            if name.is_empty() || !symref.trim().is_empty() || name.ends_with("/HEAD") {
                None
            } else {
                Some(name.to_owned())
            }
        })
        .collect();
    remote_branches.sort();
    remote_branches.dedup();

    Ok(BranchInventory {
        current_branch,
        local_branches,
        remote_branches,
        offers_new_branch: true,
    })
}

/// Reads the short symbolic branch name or `"HEAD"` when detached.
pub fn read_current_branch_name(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<String, BranchSwitchError> {
    let sym = git.run(
        repo_root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        None,
        true,
    )?;
    if sym.success {
        let name = String::from_utf8_lossy(&sym.stdout).trim().to_owned();
        if !name.is_empty() {
            return Ok(name);
        }
    }
    let abbrev = git.run(
        repo_root,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        None,
        true,
    )?;
    if abbrev.success {
        let name = String::from_utf8_lossy(&abbrev.stdout).trim().to_owned();
        if !name.is_empty() {
            return Ok(name);
        }
    }
    Err(git_error(
        BranchSwitchErrorCode::SwitchFailed,
        "Could not resolve current Git branch.",
    ))
}

/// Reads the full symbolic ref (`refs/heads/...`) or `"HEAD"` when detached.
pub(crate) fn read_symbolic_ref(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<String, BranchSwitchError> {
    let sym = git.run(repo_root, &["symbolic-ref", "--quiet", "HEAD"], None, true)?;
    if sym.success {
        let name = String::from_utf8_lossy(&sym.stdout).trim().to_owned();
        if !name.is_empty() {
            return Ok(name);
        }
    }
    Ok("HEAD".to_owned())
}

/// Reads the full commit OID of `HEAD` (or empty string on an unborn branch).
pub fn read_head_oid(git: &dyn GitRunner, repo_root: &Path) -> Result<String, BranchSwitchError> {
    let out = git.run(repo_root, &["rev-parse", "--verify", "HEAD"], None, true)?;
    if out.success {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Ok(String::new())
    }
}

/// Reads the tree OID of `rev`, returning `None` if unreadable.
pub(crate) fn read_tree_oid(git: &dyn GitRunner, repo_root: &Path, rev: &str) -> Option<String> {
    if rev.trim().is_empty() {
        return None;
    }
    let spec = format!("{rev}^{{tree}}");
    let out = git
        .run(
            repo_root,
            &["rev-parse", "--verify", spec.as_str()],
            None,
            true,
        )
        .ok()?;
    out.success
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn is_excluded_recovery_path(path: &str) -> bool {
    let norm = normalize_repo_path(path);
    norm == RECOVERY_DIR_EXACT || norm.starts_with(RECOVERY_DIR_PREFIX)
}

/// Computes dirty paths and the SHA-256 `checkout_fingerprint` (`4-Q85`, Feature 28 `I11`).
///
/// Includes staged, unstaged, and untracked files outside `.gitignore` and outside
/// `observatory/.sky/recovery/`. Hashes HEAD OID, symbolic ref, filtered `porcelain=v2 -z`
/// status records, and the current content digest of every dirty file.
pub fn compute_checkout_status_snapshot(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<CheckoutStatusSnapshot, BranchSwitchError> {
    let branch = read_current_branch_name(git, repo_root)?;
    let symbolic_ref = read_symbolic_ref(git, repo_root)?;
    let head_oid = read_head_oid(git, repo_root)?;
    let status = git.run(
        repo_root,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        None,
        true,
    )?;
    if !status.success {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            "Could not inspect Git worktree status.",
        ));
    }

    let mut filtered_status = Vec::new();
    let mut dirty_set = BTreeSet::new();
    let mut iter = status.stdout.split(|&b| b == 0);
    while let Some(record) = iter.next() {
        if record.is_empty() {
            continue;
        }
        let kind = record[0];
        match kind {
            b'!' => {
                // Ignored file: never part of dirty worktree (`4-Q85`).
            }
            b'?' => {
                if let Some(raw_path) = record.get(2..)
                    && let Ok(path) = std::str::from_utf8(raw_path)
                {
                    let norm = normalize_repo_path(path);
                    if !is_excluded_recovery_path(&norm) {
                        filtered_status.extend_from_slice(record);
                        filtered_status.push(0);
                        dirty_set.insert(norm);
                    }
                }
            }
            b'1' => {
                // `1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>` (8 space-delimited tokens before path).
                if let Some(path) = nth_space_tail(record, 8) {
                    let norm = normalize_repo_path(path);
                    if !is_excluded_recovery_path(&norm) {
                        filtered_status.extend_from_slice(record);
                        filtered_status.push(0);
                        dirty_set.insert(norm);
                    }
                }
            }
            b'2' => {
                // `2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>\0`
                let orig = iter.next().unwrap_or_default();
                let path_opt = nth_space_tail(record, 9).map(normalize_repo_path);
                let orig_opt = std::str::from_utf8(orig).ok().map(normalize_repo_path);
                let excluded = path_opt.as_deref().is_some_and(is_excluded_recovery_path)
                    && orig_opt.as_deref().is_none_or(is_excluded_recovery_path);
                if !excluded {
                    filtered_status.extend_from_slice(record);
                    filtered_status.push(0);
                    filtered_status.extend_from_slice(orig);
                    filtered_status.push(0);
                    if let Some(p) = path_opt
                        && !is_excluded_recovery_path(&p)
                    {
                        dirty_set.insert(p);
                    }
                    if let Some(o) = orig_opt
                        && !o.is_empty()
                        && !is_excluded_recovery_path(&o)
                    {
                        dirty_set.insert(o);
                    }
                }
            }
            b'u' => {
                // `u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>` (10 tokens before path).
                if let Some(path) = nth_space_tail(record, 10) {
                    let norm = normalize_repo_path(path);
                    if !is_excluded_recovery_path(&norm) {
                        filtered_status.extend_from_slice(record);
                        filtered_status.push(0);
                        dirty_set.insert(norm);
                    }
                }
            }
            _ => {
                filtered_status.extend_from_slice(record);
                filtered_status.push(0);
            }
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(head_oid.as_bytes());
    hasher.update([0]);
    hasher.update(symbolic_ref.as_bytes());
    hasher.update([0]);
    hasher.update(&filtered_status);
    hasher.update([0]);

    let dirty_paths: Vec<String> = dirty_set.into_iter().collect();
    for rel in &dirty_paths {
        hasher.update(rel.as_bytes());
        hasher.update([0]);
        let full = repo_root.join(rel);
        match fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hasher.update(b"symlink\0");
                if let Ok(target) = fs::read_link(&full) {
                    let digest = Sha256::digest(target.to_string_lossy().as_bytes());
                    hasher.update(lower_hex(&digest).as_bytes());
                }
            }
            Ok(meta) if meta.is_file() => {
                hasher.update(b"file\0");
                let bytes = fs::read(&full).map_err(|_| {
                    git_error(
                        BranchSwitchErrorCode::SwitchFailed,
                        "Could not hash dirty worktree file.",
                    )
                })?;
                let digest = Sha256::digest(&bytes);
                hasher.update(lower_hex(&digest).as_bytes());
            }
            Ok(meta) if meta.is_dir() => {
                hasher.update(b"dir\0");
            }
            _ => {
                hasher.update(b"missing\0");
            }
        }
        hasher.update([0]);
    }
    let fingerprint = lower_hex(&hasher.finalize());

    Ok(CheckoutStatusSnapshot {
        branch,
        symbolic_ref,
        head_oid,
        dirty_worktree: !dirty_paths.is_empty(),
        dirty_paths,
        checkout_fingerprint: fingerprint,
    })
}

fn nth_space_tail(record: &[u8], spaces_before_tail: usize) -> Option<&str> {
    let mut seen = 0usize;
    for (idx, &byte) in record.iter().enumerate() {
        if byte == b' ' {
            seen += 1;
            if seen == spaces_before_tail {
                return std::str::from_utf8(record.get(idx + 1..)?).ok();
            }
        }
    }
    None
}

fn resolve_target_branch(
    git: &dyn GitRunner,
    repo_root: &Path,
    target_branch: &str,
) -> Result<TargetBranchResolution, BranchSwitchError> {
    let invalid = || git_error(BranchSwitchErrorCode::InvalidBranch, "Invalid branch name.");
    if target_branch.is_empty()
        || target_branch != target_branch.trim()
        || target_branch.starts_with('-')
        || target_branch.contains('\0')
    {
        return Err(invalid());
    }
    let local_ref = format!("refs/heads/{target_branch}");
    if let Some(oid) = resolve_ref_oid(git, repo_root, &local_ref) {
        return Ok(TargetBranchResolution::Local {
            name: target_branch.to_owned(),
            oid,
        });
    }
    let remote_ref = format!("refs/remotes/{target_branch}");
    if let Some(remote_oid) = resolve_ref_oid(git, repo_root, &remote_ref) {
        let local_name = strip_remote_prefix(git, repo_root, target_branch).ok_or_else(invalid)?;
        let existing_local = format!("refs/heads/{local_name}");
        if let Some(local_oid) = resolve_ref_oid(git, repo_root, &existing_local) {
            // `4-Q86`: reuse existing local branch `x` when selecting `origin/x`.
            return Ok(TargetBranchResolution::Local {
                name: local_name,
                oid: local_oid,
            });
        }
        return Ok(TargetBranchResolution::RemoteTrack {
            remote_ref: target_branch.to_owned(),
            local_name,
            oid: remote_oid,
        });
    }
    Err(invalid())
}

fn resolve_ref_oid(git: &dyn GitRunner, repo_root: &Path, full_ref: &str) -> Option<String> {
    let out = git
        .run(
            repo_root,
            &["rev-parse", "--verify", "--quiet", full_ref],
            None,
            true,
        )
        .ok()?;
    out.success
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|oid| !oid.is_empty())
}

fn strip_remote_prefix(
    git: &dyn GitRunner,
    repo_root: &Path,
    remote_branch: &str,
) -> Option<String> {
    if let Ok(out) = git.run(repo_root, &["remote"], None, true)
        && out.success
    {
        let mut remotes: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        // Longest remote name first avoids ambiguity when one remote name prefixes another.
        remotes.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        for remote in remotes {
            if let Some(rest) = remote_branch.strip_prefix(&format!("{remote}/"))
                && !rest.is_empty()
                && rest != "HEAD"
            {
                return Some(rest.to_owned());
            }
        }
    }
    let (_, rest) = remote_branch.split_once('/')?;
    (!rest.is_empty() && rest != "HEAD").then(|| rest.to_owned())
}

/// Ensures the index has a consistent active generation for `(branch, head_oid)` using
/// same-tree relabeling, selective delta updates (`publish_generation_delta_with_paths_and_cause`),
/// or full rebuild (`BS-R04`, `BS-R05`, `BS-R13`, `4-Q82`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn synchronize_branch_generation(
    ctx: &mut SkyGitHostContext<'_>,
    previous_branch_hint: Option<&str>,
    previous_oid_hint: Option<&str>,
    target_branch: &str,
    target_head_oid: &str,
    diff_paths: &[String],
    cause_kind: SkyEventCauseKind,
) -> Result<(GenerationIdentity, bool), BranchSwitchError> {
    let cause = SkyEventCause {
        kind: cause_kind,
        paths: diff_paths.to_vec(),
    };
    let target_tree = read_tree_oid(ctx.git, ctx.repo_root, target_head_oid);
    let existing_target =
        active_generation_for_branch(ctx.index, target_branch).map_err(map_index_error)?;

    // 1. Existing active generation on `target_branch` with identical HEAD or identical tree OID.
    if let Some(prev) = existing_target.as_ref() {
        let prev_tree = read_tree_oid(ctx.git, ctx.repo_root, &prev.head_oid);
        let same_tree =
            prev.head_oid == target_head_oid || (target_tree.is_some() && prev_tree == target_tree);
        if same_tree && diff_paths.is_empty() {
            if prev.head_oid == target_head_oid {
                return Ok((prev.clone(), false));
            }
            let (relabeled, _) = relabel_generation_same_tree(ctx.index, prev, target_head_oid)
                .map_err(map_index_error)?;
            return Ok((relabeled, false));
        }
        // Incremental delta when prior target generation's base commit is readable and `sky.toml`
        // did not change (`4-Q82`, `BS-R05`).
        if is_object_readable(ctx.git, ctx.repo_root, &prev.head_oid) {
            let delta_diff_paths: Vec<String> = if previous_branch_hint == Some(target_branch)
                && previous_oid_hint == Some(prev.head_oid.as_str())
            {
                diff_paths.to_vec()
            } else if let Ok(entries) =
                diff_name_status(ctx.git, ctx.repo_root, &prev.head_oid, target_head_oid)
            {
                let mut combined: BTreeSet<String> = entries
                    .iter()
                    .flat_map(|e| e.affected_paths().into_iter().map(str::to_owned))
                    .collect();
                for path in diff_paths {
                    combined.insert(normalize_repo_path(path));
                }
                combined.into_iter().collect()
            } else {
                Vec::new()
            };
            let manifest_touched = delta_diff_paths
                .iter()
                .any(|p| normalize_repo_path(p) == "observatory/sky.toml");
            if !manifest_touched
                && let Some(deltas) =
                    build_constellation_deltas(ctx.index, ctx.repo_root, prev, &delta_diff_paths)
            {
                let delta_cause = SkyEventCause {
                    kind: cause_kind,
                    paths: delta_diff_paths,
                };
                match publish_generation_delta_with_paths_and_cause(
                    ctx.index,
                    ctx.repo_root,
                    prev,
                    target_head_oid,
                    &deltas,
                    &delta_cause,
                ) {
                    Ok(gen_id) => return Ok((gen_id, true)),
                    Err(err) if err.code == IndexErrorCode::UnsupportedObservatoryFormat => {
                        return Err(map_index_error(err));
                    }
                    Err(_) => {
                        // Fall through to full/isolating rebuild when a changed note holds an
                        // invalid/quarantined Star or a structural conflict.
                    }
                }
            }
        }
    }

    // 2. First visit to `target_branch` sharing the exact same tree OID as `previous_branch_hint`.
    if let Some(prev_branch) = previous_branch_hint
        && prev_branch != target_branch
        && let Some(prev_source) =
            active_generation_for_branch(ctx.index, prev_branch).map_err(map_index_error)?
    {
        let source_tree = read_tree_oid(ctx.git, ctx.repo_root, &prev_source.head_oid);
        if target_tree.is_some() && source_tree == target_tree && diff_paths.is_empty() {
            let cloned = clone_generation_to_branch_same_tree(
                ctx.index,
                &prev_source,
                target_branch,
                target_head_oid,
                &cause,
            )
            .map_err(map_index_error)?;
            return Ok((cloned, false));
        }
    }

    // 3. Strict full rebuild first; if any note contains a Star-level failure or conflict, isolate
    // invalid Stars as `quarantined` and conflicted Constellations out of search (`BS-R09`, `BS-R10`).
    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    if unmerged.is_empty() {
        match rebuild_index_with_cause(
            ctx.index,
            ctx.repo_root,
            target_branch,
            target_head_oid,
            &cause,
        ) {
            Ok(gen_id) => return Ok((gen_id, true)),
            Err(err) if err.code == IndexErrorCode::UnsupportedObservatoryFormat => {
                return Err(map_index_error(err));
            }
            Err(_) => {}
        }
    }
    let isolated = rebuild_index_isolating_invalid_stars(
        ctx.index,
        ctx.repo_root,
        target_branch,
        target_head_oid,
        &cause,
        &unmerged,
        &HashMap::new(),
        &[],
    )
    .map_err(map_index_error)?;
    Ok((isolated.generation, true))
}

/// Builds the exact [`ConstellationDelta`] list from `diff_paths` against `previous`.
/// Returns `None` if an addition/move has an unreadable frontmatter and needs a full rebuild.
fn build_constellation_deltas(
    index: &crate::index::SkyIndexHandle,
    repo_root: &Path,
    previous: &GenerationIdentity,
    diff_paths: &[String],
) -> Option<Vec<ConstellationDelta>> {
    let existing = live_constellation_paths(index, previous).ok()?;
    let id_by_path: HashMap<String, ConstellationId> = existing
        .iter()
        .map(|(id, path)| (path.clone(), id.clone()))
        .collect();
    let path_by_id: HashMap<ConstellationId, String> = existing.into_iter().collect();

    let mut target_paths_by_id: HashMap<ConstellationId, Option<String>> = HashMap::new();

    // Constellations affected by code-file diffs or `.sky/stars/<id>.md` diffs (`BS-R05`).
    let affected = affected_stars_in_generation(index, previous, diff_paths).ok()?;
    for (_, con_id, _) in affected {
        if let Some(rel) = path_by_id.get(&con_id) {
            let abs = repo_root.join("observatory").join(rel);
            if abs.is_file() {
                target_paths_by_id.insert(con_id, Some(rel.clone()));
            } else {
                target_paths_by_id.insert(con_id, None);
            }
        }
    }

    // Constellations directly added, modified, renamed, or deleted under `observatory/`.
    for raw in diff_paths {
        let norm = normalize_repo_path(raw);
        let Some(rel) = norm.strip_prefix("observatory/") else {
            continue;
        };
        if rel == "sky.toml" || rel.starts_with(".sky/") || !rel.ends_with(".md") {
            continue;
        }
        let abs = repo_root.join("observatory").join(rel);
        if abs.is_file() {
            let content = fs::read_to_string(&abs).ok()?;
            let (frontmatter, _) = parse_constellation_frontmatter(&content).ok()?;
            // If another ID previously lived at `rel`, mark it removed unless re-mapped elsewhere.
            if let Some(old_id) = id_by_path.get(rel)
                && old_id != &frontmatter.id
            {
                target_paths_by_id.entry(old_id.clone()).or_insert(None);
            }
            target_paths_by_id.insert(frontmatter.id, Some(rel.to_owned()));
        } else if let Some(old_id) = id_by_path.get(rel) {
            target_paths_by_id.entry(old_id.clone()).or_insert(None);
        }
    }

    let mut deltas: Vec<ConstellationDelta> = target_paths_by_id
        .into_iter()
        .map(|(id, path_opt)| match path_opt {
            Some(relative_path) => ConstellationDelta::Upsert { id, relative_path },
            None => ConstellationDelta::Remove { id },
        })
        .collect();
    deltas.sort_by(|a, b| {
        let id_a = match a {
            ConstellationDelta::Upsert { id, .. } | ConstellationDelta::Remove { id } => &id.0,
        };
        let id_b = match b {
            ConstellationDelta::Upsert { id, .. } | ConstellationDelta::Remove { id } => &id.0,
        };
        id_a.cmp(id_b)
    });
    Some(deltas)
}

/// Checks switch preconditions and counts distinct affected files and live Stars (`BS-R02`, `4-Q76`, `4-Q85`, `4-Q86`).
pub fn prepare_branch_switch_with(
    ctx: &mut SkyGitHostContext<'_>,
    target_branch: &str,
    activity: CheckoutExecutionActivity,
) -> Result<BranchSwitchPreview, BranchSwitchError> {
    if activity.blocks_switch() {
        return Err(git_error(
            BranchSwitchErrorCode::PulsationRunning,
            PULSATION_RUNNING_MESSAGE,
        ));
    }
    check_manifest_format_version_impl(ctx.repo_root, SUPPORTED_FORMAT_VERSION)?;
    let status = compute_checkout_status_snapshot(ctx.git, ctx.repo_root)?;
    let target = resolve_target_branch(ctx.git, ctx.repo_root, target_branch)?;

    let diff_entries = if status.head_oid.is_empty() || status.head_oid == target.oid() {
        Vec::new()
    } else {
        diff_name_status(ctx.git, ctx.repo_root, &status.head_oid, target.oid())?
    };
    let mut distinct_paths = BTreeSet::new();
    for entry in &diff_entries {
        for path in entry.affected_paths() {
            distinct_paths.insert(normalize_repo_path(path));
        }
    }
    let diff_paths: Vec<String> = distinct_paths.into_iter().collect();

    let (source_gen, _) = synchronize_branch_generation(
        ctx,
        None,
        None,
        &status.branch,
        &status.head_oid,
        &[],
        SkyEventCauseKind::Reindex,
    )?;
    let affected_stars: HashSet<StarId> =
        affected_stars_in_generation(ctx.index, &source_gen, &diff_paths)
            .map_err(map_index_error)?
            .into_iter()
            .filter(|(_, _, state)| {
                matches!(
                    state,
                    StarState::Verified
                        | StarState::Unverified
                        | StarState::Pending
                        | StarState::Stale
                )
            })
            .map(|(id, _, _)| id)
            .collect();

    let distinct_changed_files = diff_paths.len();
    let distinct_affected_stars = affected_stars.len();
    let summary_message = format!(
        "Changes {distinct_changed_files} files; {distinct_affected_stars} Stars will be re-verified"
    );

    Ok(BranchSwitchPreview {
        source_branch: status.branch,
        source_oid: status.head_oid,
        target_branch: target_branch.to_owned(),
        target_oid: target.oid().to_owned(),
        dirty_worktree: status.dirty_worktree,
        checkout_fingerprint: status.checkout_fingerprint,
        stash_allowed: activity.stash_allowed(),
        distinct_changed_files,
        distinct_affected_stars,
        summary_message,
    })
}

/// Executes a confirmed branch switch under the exclusive checkout guard (`BS-R03`–`BS-R05`, `4-Q76`, `4-Q82`, `4-Q85`, `4-Q86`).
///
/// Does **not** prune retired generations automatically so the caller (`SkyApp`) can emit
/// `sky_events` before calling `prune_retired_generations(pinned)` (`4-Q82`).
pub fn execute_branch_switch_with(
    ctx: &mut SkyGitHostContext<'_>,
    preview: &BranchSwitchPreview,
    dirty_action: Option<DirtyWorktreeAction>,
    activity: CheckoutExecutionActivity,
    watchers: &mut dyn WatcherControl,
    mut drain_paused_watcher_paths: impl FnMut() -> Vec<String>,
) -> Result<BranchSwitchExecutionResult, BranchSwitchError> {
    if activity.blocks_switch() {
        return Err(git_error(
            BranchSwitchErrorCode::PulsationRunning,
            PULSATION_RUNNING_MESSAGE,
        ));
    }

    let lock = checkout_guard(ctx.repo_root);
    let _checkout_lock = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // Revalidate checkout identity and target ref before touching Git or creating any stash (`BS-R03`, `4-Q85`).
    let live_status = compute_checkout_status_snapshot(ctx.git, ctx.repo_root)?;
    let target =
        resolve_target_branch(ctx.git, ctx.repo_root, &preview.target_branch).map_err(|_| {
            git_error(
                BranchSwitchErrorCode::SwitchContextChanged,
                SWITCH_CONTEXT_CHANGED_MESSAGE,
            )
        })?;
    if live_status.branch != preview.source_branch
        || live_status.head_oid != preview.source_oid
        || live_status.dirty_worktree != preview.dirty_worktree
        || live_status.checkout_fingerprint != preview.checkout_fingerprint
        || target.oid() != preview.target_oid
    {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchContextChanged,
            SWITCH_CONTEXT_CHANGED_MESSAGE,
        ));
    }

    let stash_ref = if preview.dirty_worktree {
        match dirty_action {
            Some(DirtyWorktreeAction::StashAndSwitch) => {
                if !preview.stash_allowed || !activity.stash_allowed() {
                    return Err(git_error(
                        BranchSwitchErrorCode::ExecutionHoldsFiles,
                        EXECUTION_HOLDS_FILES_MESSAGE,
                    ));
                }
                let before_top = resolve_ref_oid(ctx.git, ctx.repo_root, "refs/stash");
                let stash_msg = format!("Ikore: switch to {}", target.local_name());
                let stash_out = ctx.git.run(
                    ctx.repo_root,
                    &[
                        "stash",
                        "push",
                        "--include-untracked",
                        "-m",
                        stash_msg.as_str(),
                    ],
                    None,
                    false,
                )?;
                if !stash_out.success {
                    return Err(git_error(
                        BranchSwitchErrorCode::SwitchFailed,
                        SWITCH_FAILED_MESSAGE,
                    ));
                }
                let after_top = resolve_ref_oid(ctx.git, ctx.repo_root, "refs/stash");
                if after_top.is_none() || after_top == before_top {
                    return Err(git_error(
                        BranchSwitchErrorCode::SwitchFailed,
                        SWITCH_FAILED_MESSAGE,
                    ));
                }
                after_top
            }
            Some(DirtyWorktreeAction::Commit) | Some(DirtyWorktreeAction::Cancel) | None => {
                return Err(git_error(
                    BranchSwitchErrorCode::SwitchContextChanged,
                    SWITCH_CONTEXT_CHANGED_MESSAGE,
                ));
            }
        }
    } else if dirty_action == Some(DirtyWorktreeAction::Cancel) {
        return Err(git_error(
            BranchSwitchErrorCode::SwitchContextChanged,
            SWITCH_CONTEXT_CHANGED_MESSAGE,
        ));
    } else {
        None
    };

    // Release the crate checkout lock before indexing helpers re-acquire `checkout_guard` internally,
    // while keeping host-level serialization in `SkyApp` / wrapper mutex.
    drop(_checkout_lock);

    let pre_affected_stars: HashSet<StarId> = if let Ok(Some(prev_gen)) =
        active_generation_for_branch(ctx.index, &preview.source_branch)
    {
        let pre_diff = if preview.source_oid.is_empty() || preview.source_oid == preview.target_oid
        {
            Vec::new()
        } else {
            diff_name_status(
                ctx.git,
                ctx.repo_root,
                &preview.source_oid,
                &preview.target_oid,
            )
            .unwrap_or_default()
            .into_iter()
            .flat_map(|e| {
                e.affected_paths()
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
        };
        affected_stars_in_generation(ctx.index, &prev_gen, &pre_diff)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _, _)| id)
            .collect()
    } else {
        HashSet::new()
    };

    // Pause watchers via RAII guard so watchers ALWAYS resume even on error (`BS-R04`).
    let _watcher_guard = WatcherPauseGuard::pause(watchers);

    let switch_out = match &target {
        TargetBranchResolution::Local { name, .. } => {
            ctx.git
                .run(ctx.repo_root, &["switch", name.as_str()], None, false)?
        }
        TargetBranchResolution::RemoteTrack { remote_ref, .. } => ctx.git.run(
            ctx.repo_root,
            &["switch", "--track", remote_ref.as_str()],
            None,
            false,
        )?,
    };

    if !switch_out.success {
        // `BS-R04`: if HEAD did not change, reactivate origin; if it changed, reconcile observed HEAD.
        let observed_branch = read_current_branch_name(ctx.git, ctx.repo_root)
            .unwrap_or_else(|_| preview.source_branch.clone());
        let observed_oid =
            read_head_oid(ctx.git, ctx.repo_root).unwrap_or_else(|_| preview.source_oid.clone());
        if observed_branch != preview.source_branch || observed_oid != preview.source_oid {
            let diff_paths =
                diff_name_status(ctx.git, ctx.repo_root, &preview.source_oid, &observed_oid)
                    .unwrap_or_default()
                    .into_iter()
                    .flat_map(|e| {
                        e.affected_paths()
                            .into_iter()
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
            let _ = synchronize_branch_generation(
                ctx,
                Some(&preview.source_branch),
                Some(&preview.source_oid),
                &observed_branch,
                &observed_oid,
                &diff_paths,
                SkyEventCauseKind::BranchSwitch,
            );
        }
        return Err(git_error(
            BranchSwitchErrorCode::SwitchFailed,
            SWITCH_FAILED_MESSAGE,
        ));
    }

    let observed_branch = read_current_branch_name(ctx.git, ctx.repo_root)?;
    let observed_oid = read_head_oid(ctx.git, ctx.repo_root)?;
    let diff_entries = if preview.source_oid.is_empty() || preview.source_oid == observed_oid {
        Vec::new()
    } else {
        diff_name_status(ctx.git, ctx.repo_root, &preview.source_oid, &observed_oid)?
    };

    let mut renamed_paths = Vec::new();
    let mut diff_path_set = BTreeSet::new();
    for entry in &diff_entries {
        if let NameStatusEntry::Renamed { old_path, new_path } = entry {
            renamed_paths.push((old_path.clone(), new_path.clone()));
        }
        for path in entry.affected_paths() {
            diff_path_set.insert(normalize_repo_path(path));
        }
    }
    // Reconcile watcher paths observed while paused before serving the new generation (`BS-R04`, `4-Q82`).
    for paused_path in drain_paused_watcher_paths() {
        let norm = normalize_repo_path(&paused_path);
        if !norm.is_empty() && !is_excluded_recovery_path(&norm) {
            diff_path_set.insert(norm);
        }
    }
    let diff_paths: Vec<String> = diff_path_set.into_iter().collect();

    check_manifest_format_version_impl(ctx.repo_root, SUPPORTED_FORMAT_VERSION)?;
    let (generation, tree_changed) = synchronize_branch_generation(
        ctx,
        Some(&preview.source_branch),
        Some(&preview.source_oid),
        &observed_branch,
        &observed_oid,
        &diff_paths,
        SkyEventCauseKind::BranchSwitch,
    )?;

    let invalidated_set: BTreeSet<String> = diff_paths
        .iter()
        .filter(|path| !path.starts_with("observatory/"))
        .cloned()
        .collect();
    let anchored_after =
        anchored_code_paths_in_generation(ctx.index, &generation).map_err(map_index_error)?;
    let preserved_paths: Vec<String> = anchored_after
        .into_iter()
        .filter(|path| !invalidated_set.contains(path))
        .collect();
    let invalidated_paths: Vec<String> = invalidated_set.into_iter().collect();

    let mut affected_after_ids: BTreeSet<StarId> = pre_affected_stars.into_iter().collect();
    for (id, _, _) in affected_stars_in_generation(ctx.index, &generation, &diff_paths)
        .map_err(map_index_error)?
    {
        affected_after_ids.insert(id);
    }
    let mut reanchored_stars = 0usize;
    let mut needs_repair_stars = 0usize;
    for star_id in &affected_after_ids {
        match read_star_state_in_branch(ctx.index, &observed_branch, star_id)
            .map_err(map_index_error)?
        {
            Some(StarState::Verified | StarState::Pending) => reanchored_stars += 1,
            Some(StarState::Stale | StarState::Unverified | StarState::Quarantined) => {
                needs_repair_stars += 1;
            }
            Some(StarState::Tombstone) | None => {}
        }
    }

    let notice_message = format!(
        "Switched to {observed_branch}. {reanchored_stars} re-anchored, {needs_repair_stars} needs repair."
    );
    let branch_changed = observed_branch != preview.source_branch;

    Ok(BranchSwitchExecutionResult {
        outcome: BranchSwitchOutcome {
            target_branch: observed_branch,
            head_oid: observed_oid,
            invalidated_paths,
            preserved_paths,
            renamed_paths,
            reanchored_stars,
            needs_repair_stars,
            stash_ref,
            notice_message,
        },
        generation,
        branch_changed,
        tree_changed,
    })
}

pub(crate) fn map_index_error(error: IndexError) -> BranchSwitchError {
    match error.code {
        IndexErrorCode::UnsupportedObservatoryFormat => git_error(
            BranchSwitchErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        ),
        _ => git_error(
            BranchSwitchErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        ),
    }
}
