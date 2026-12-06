//! Pure rules for Git origin classification, branch repair scoping, interruption recovery,
//! manifest format version validation, new branch name validation, and `Ikore-Publication` trailers
//! (`BS-R01`, `BS-R07`, `BS-R08`, `BS-R12`, `BS-R13`, `BS-R14`, `4-Q81`, `4-Q86`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::observatory::{
    dir_contains_any_file_or_link, generate_canonical_ulid, is_canonical_ulid,
    is_symlink_or_reparse_point, parse_manifest_version_strict,
};

use super::git_runner::{GitRunner, git_error, normalize_repo_path};
use super::{BranchSwitchError, BranchSwitchErrorCode, ChangeOriginClass, PublicationReceipt};

/// Static Git trailer key for declared host publications (`BS-R14`).
pub const PUBLICATION_TRAILER_KEY: &str = "Ikore-Publication";

/// Deterministic action planned after comparing persisted vs observed `(branch, HEAD)` (`BS-R13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterruptionRecoveryPlan {
    AlreadyConsistent,
    IncrementalDiff,
    FullRebuild,
}

/// Issues a fresh canonical publication receipt identifier (`pub_` + ULID, `BS-R14`).
pub fn issue_publication_id() -> String {
    format!("pub_{}", generate_canonical_ulid())
}

/// Validates that `id` is `pub_` followed by a canonical uppercase 26-character Crockford ULID (`BS-R14`).
pub fn is_valid_publication_id(id: &str) -> bool {
    id.strip_prefix("pub_").is_some_and(is_canonical_ulid)
}

/// Checks whether a pending `stale`/`quarantined` repair is eligible on the active branch (`BS-R07`).
pub fn is_pending_repair_eligible_impl(
    pending_project_id: &str,
    pending_branch: &str,
    active_project_id: &str,
    active_branch: &str,
) -> bool {
    !pending_project_id.is_empty()
        && !pending_branch.is_empty()
        && pending_project_id == active_project_id
        && pending_branch == active_branch
}

/// Classifies a change origin in strict precedence order before counting human attempts (`BS-R08`).
pub fn classify_change_origin_impl(
    has_merge_conflict: bool,
    matches_local_publication_receipt: bool,
    explained_by_head_diff: bool,
) -> ChangeOriginClass {
    if has_merge_conflict {
        ChangeOriginClass::MergeConflict
    } else if matches_local_publication_receipt {
        ChangeOriginClass::LocalHostPublication
    } else if explained_by_head_diff {
        ChangeOriginClass::GitCommitArrival
    } else {
        ChangeOriginClass::LocalHumanEdit
    }
}

/// Chooses whether an index generation matches disk, can reconcile via diff, or must rebuild (`BS-R13`).
pub fn plan_interruption_recovery(
    persisted_branch: &str,
    persisted_head: &str,
    observed_branch: &str,
    observed_head: &str,
    diff_base_readable: bool,
) -> InterruptionRecoveryPlan {
    if persisted_branch == observed_branch && persisted_head == observed_head {
        InterruptionRecoveryPlan::AlreadyConsistent
    } else if diff_base_readable {
        InterruptionRecoveryPlan::IncrementalDiff
    } else {
        InterruptionRecoveryPlan::FullRebuild
    }
}

/// Reconciles persisted index generation against observed branch/HEAD after an interruption (`BS-R13`).
pub fn recover_index_after_interruption_impl(
    persisted_branch: &str,
    persisted_head: &str,
    observed_branch: &str,
    observed_head: &str,
    diff_base_readable: bool,
    rebuild_complete: bool,
) -> Result<(), BranchSwitchError> {
    match plan_interruption_recovery(
        persisted_branch,
        persisted_head,
        observed_branch,
        observed_head,
        diff_base_readable,
    ) {
        InterruptionRecoveryPlan::AlreadyConsistent => Ok(()),
        InterruptionRecoveryPlan::IncrementalDiff | InterruptionRecoveryPlan::FullRebuild => {
            if rebuild_complete {
                Ok(())
            } else {
                Err(git_error(
                    BranchSwitchErrorCode::IndexUnavailable,
                    "The Sky index is not ready.",
                ))
            }
        }
    }
}

/// Formats the exact single-line `"Copy publication trailer"` value for external Git clients (`BS-R14`).
pub fn format_publication_trailer_impl(publication_id: &str) -> String {
    format!("{PUBLICATION_TRAILER_KEY}: {}", publication_id.trim())
}

fn is_trailer_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Parses a single Git trailer line `<key>: <value>`, returning `(key, trimmed_value)`.
fn parse_trailer_line(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once(':')?;
    if !is_trailer_token(key) {
        return None;
    }
    Some((key, rest.trim()))
}

/// Locates the final paragraph line range `[start, end)` in `lines` if and only if it is
/// a valid Git trailer block separated from preceding text by at least one blank line (`BS-R14`).
fn find_final_trailer_block(lines: &[&str]) -> Option<(usize, usize)> {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if end == 0 {
        return None;
    }
    let mut start = end;
    while start > 0 && !lines[start - 1].trim().is_empty() {
        start -= 1;
    }
    // Must be separated from the commit subject/body by at least one blank line.
    if start == 0 {
        return None;
    }
    let has_preceding_content = lines[..start].iter().any(|line| !line.trim().is_empty());
    if !has_preceding_content {
        return None;
    }
    let block = &lines[start..end];
    let mut saw_trailer = false;
    for (idx, line) in block.iter().enumerate() {
        if parse_trailer_line(line).is_some() {
            saw_trailer = true;
        } else if idx > 0 && line.starts_with([' ', '\t']) && !line.trim().is_empty() && saw_trailer
        {
            // Folded trailer continuation line.
        } else {
            return None;
        }
    }
    saw_trailer.then_some((start, end))
}

/// Parses valid `Ikore-Publication` IDs from the final trailer block only, deduplicated
/// in first-appearance order (`BS-R09`, `BS-R14`, `4-Q79`).
pub fn parse_publication_trailers(commit_message: &str) -> Vec<String> {
    let normalized = commit_message.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let Some((start, end)) = find_final_trailer_block(&lines) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for line in &lines[start..end] {
        if let Some((key, value)) = parse_trailer_line(line)
            && key == PUBLICATION_TRAILER_KEY
            && is_valid_publication_id(value)
            && seen.insert(value.to_owned())
        {
            ids.push(value.to_owned());
        }
    }
    ids
}

/// Returns the sorted, deduplicated list of `publication_id`s whose receipts qualify for this
/// commit group (`BS-R14`, `4-Q81`).
pub fn qualifying_publication_ids(
    group_tree_blobs: &[(String, Option<String>)],
    group_changed_paths: &[String],
    candidate_receipts: &[PublicationReceipt],
    already_in_history_ids: &[String],
) -> Vec<String> {
    let tree_map: HashMap<String, Option<&str>> = group_tree_blobs
        .iter()
        .map(|(path, blob)| (normalize_repo_path(path), blob.as_deref()))
        .collect();
    let changed_set: HashSet<String> = group_changed_paths
        .iter()
        .map(|path| normalize_repo_path(path))
        .collect();
    let history_set: HashSet<&str> = already_in_history_ids.iter().map(|id| id.trim()).collect();

    let mut qualified = BTreeSet::new();
    for receipt in candidate_receipts {
        if !is_valid_publication_id(&receipt.publication_id) {
            continue;
        }
        if receipt.path_blobs.is_empty() {
            continue;
        }
        if history_set.contains(receipt.publication_id.as_str()) {
            continue;
        }
        let touches_receipt_path = receipt
            .path_blobs
            .iter()
            .any(|(path, _)| changed_set.contains(&normalize_repo_path(path)));
        if !touches_receipt_path {
            continue;
        }
        let all_revisions_match = receipt.path_blobs.iter().all(|(path, expected)| {
            let norm = normalize_repo_path(path);
            match expected.as_deref() {
                Some(expected_oid) => {
                    matches!(tree_map.get(&norm), Some(Some(actual)) if *actual == expected_oid)
                }
                // Deletion matches either an explicit `None` entry or absence from `ls-tree`.
                None => matches!(tree_map.get(&norm), None | Some(None)),
            }
        });
        if all_revisions_match {
            qualified.insert(receipt.publication_id.clone());
        }
    }
    qualified.into_iter().collect()
}

/// Appends qualified `Ikore-Publication: <id>` trailers to a commit group's message (`BS-R14`).
///
/// Leaves `commit_message` completely unchanged when no receipt qualifies. Preserves body,
/// authorship, existing trailers, and whether the original message ended with a line ending.
pub fn append_publication_trailers_impl(
    commit_message: &str,
    group_tree_blobs: &[(String, Option<String>)],
    group_changed_paths: &[String],
    candidate_receipts: &[PublicationReceipt],
    already_in_history_ids: &[String],
) -> String {
    let qualified = qualifying_publication_ids(
        group_tree_blobs,
        group_changed_paths,
        candidate_receipts,
        already_in_history_ids,
    );
    if qualified.is_empty() {
        return commit_message.to_owned();
    }

    let line_ending = if commit_message.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let had_trailing_newline = commit_message.ends_with('\n');
    let normalized = commit_message.replace("\r\n", "\n");
    let raw_lines: Vec<&str> = normalized.split('\n').collect();

    let mut out_lines: Vec<String> = Vec::new();
    let qualified_set: HashSet<&str> = qualified.iter().map(String::as_str).collect();

    if let Some((block_start, block_end)) = find_final_trailer_block(&raw_lines) {
        for line in &raw_lines[..block_start] {
            out_lines.push((*line).to_owned());
        }
        let mut kept_qualified = HashSet::new();
        for line in &raw_lines[block_start..block_end] {
            if let Some((key, value)) = parse_trailer_line(line)
                && key == PUBLICATION_TRAILER_KEY
                && qualified_set.contains(value)
                && !kept_qualified.insert(value.to_owned())
            {
                // Deduplicate repeated occurrence of the same qualifying ID inside the trailer block.
                continue;
            }
            out_lines.push((*line).to_owned());
        }
        for id in &qualified {
            if !kept_qualified.contains(id.as_str()) {
                out_lines.push(format_publication_trailer_impl(id));
            }
        }
    } else {
        let mut end = raw_lines.len();
        while end > 0 && raw_lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        for line in &raw_lines[..end] {
            out_lines.push((*line).to_owned());
        }
        if !out_lines.is_empty() {
            out_lines.push(String::new());
        }
        for id in &qualified {
            out_lines.push(format_publication_trailer_impl(id));
        }
    }

    let mut result = out_lines.join(line_ending);
    if had_trailing_newline {
        result.push_str(line_ending);
    }
    result
}

/// Validates a proposed new local branch name with `git check-ref-format --branch` and target
/// collision checks (`BS-R01`, `4-Q86`).
pub fn validate_new_branch_name_with(
    git: &dyn GitRunner,
    repo_root: &Path,
    name: &str,
    existing_branches: &[String],
) -> Result<(), BranchSwitchError> {
    let invalid = || git_error(BranchSwitchErrorCode::InvalidBranch, "Invalid branch name.");
    if name.is_empty()
        || name != name.trim()
        || name.starts_with('-')
        || name.contains('\0')
        || name.eq_ignore_ascii_case("HEAD")
    {
        return Err(invalid());
    }
    if existing_branches
        .iter()
        .any(|branch| branch == name || branch.strip_prefix("refs/heads/") == Some(name))
    {
        return Err(invalid());
    }
    let out = git.run(
        repo_root,
        &["check-ref-format", "--branch", name],
        None,
        true,
    )?;
    if !out.success {
        return Err(invalid());
    }
    let canonical = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if canonical != name {
        return Err(invalid());
    }
    let full_ref = format!("refs/heads/{name}");
    if let Ok(check) = git.run(
        repo_root,
        &["show-ref", "--verify", "--quiet", full_ref.as_str()],
        None,
        true,
    ) && check.success
    {
        return Err(invalid());
    }
    Ok(())
}

/// Validates `sky.toml` `format_version` inside an arbitrary `observatory_dir` root,
/// reusable for both project checkouts and Nebula app-data folders (`BS-R12`, `4-Q83`).
pub fn check_observatory_manifest_format_version(
    observatory_dir: &Path,
    supported_version: u32,
) -> Result<Option<u32>, BranchSwitchError> {
    let unsupported = || {
        git_error(
            BranchSwitchErrorCode::UnsupportedObservatoryFormat,
            "This Observatory format is not supported.",
        )
    };
    match fs::symlink_metadata(observatory_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(unsupported());
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unsupported()),
    }

    let manifest_path = observatory_dir.join("sky.toml");
    match fs::symlink_metadata(&manifest_path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(unsupported());
            }
            let bytes = fs::read(&manifest_path).map_err(|_| unsupported())?;
            let text = std::str::from_utf8(&bytes).map_err(|_| unsupported())?;
            let version = parse_manifest_version_strict(text).ok_or_else(unsupported)?;
            if version == 0 || version != supported_version {
                return Err(unsupported());
            }
            Ok(Some(version))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let has_entries =
                dir_contains_any_file_or_link(observatory_dir).map_err(|_| unsupported())?;
            if has_entries {
                Err(unsupported())
            } else {
                Ok(None)
            }
        }
        Err(_) => Err(unsupported()),
    }
}

/// Validates `observatory/sky.toml` `format_version` under `repo_root` (`BS-R12`).
pub fn check_manifest_format_version_impl(
    repo_root: &Path,
    supported_version: u32,
) -> Result<Option<u32>, BranchSwitchError> {
    check_observatory_manifest_format_version(&repo_root.join("observatory"), supported_version)
}
