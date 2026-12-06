//! External HEAD / branch detection, watcher batching (`I9`), Git commit arrival import,
//! and Star runtime state queries (`BS-R06`, `BS-R08`, `BS-R09`, `BS-R13`, `4-Q77`, `4-Q79`).

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::coordinates::StarState;
use crate::events::{SkyEventCause, SkyEventCauseKind};
use crate::index::{
    GenerationIdentity, GitArrivalAction, PersistedGitImportReport, active_generation_for_branch,
    insert_git_import_report, read_star_state_in_branch, rebuild_index_isolating_invalid_stars,
};
use crate::observatory::{StarId, StarMetadataRecord, parse_star_metadata_file};

use super::context::{CheckoutExecutionActivity, SkyGitHostContext};
use super::git_runner::{
    GitRunner, diff_name_status, git_error, is_object_readable, normalize_repo_path,
    read_revision_file, read_unmerged_paths, resolve_git_directories,
};
use super::pure::{check_manifest_format_version_impl, parse_publication_trailers};
use super::switch::{
    WatcherPauseGuard, map_index_error, read_current_branch_name, read_head_oid,
    synchronize_branch_generation,
};
use super::{
    BranchNotifier, BranchSwitchError, BranchSwitchErrorCode, ExternalHeadChangeInput,
    ExternalHeadChangeOutcome, GitImportReport, PulsationControl, StarRuntimeStatus,
    WatcherControl,
};

/// First batch delay in milliseconds after an idle watcher receives its first event (`4-Q77`, F28 `I9`).
pub const HEAD_WATCHER_FIRST_BATCH_MS: u64 = 75;
/// Subsequent batch interval in milliseconds during a sustained event burst (`4-Q77`, F28 `I9`).
pub const HEAD_WATCHER_NEXT_BATCH_MS: u64 = 100;
/// Event count above which the watcher marks overflow and forces a full HEAD + index re-read (`4-Q77`, F28 `I9`).
pub const HEAD_WATCHER_OVERFLOW_LIMIT: usize = 5_000;

/// Fixed notice attached to quarantined Stars imported from Git (`BS-R09`).
pub const GIT_ARRIVAL_QUARANTINE_NOTICE: &str = "This change came from git.";
/// Reason recorded when a same-branch pull pauses writing executions (`4-Q76`, F28 `N54`/`N151`).
pub const BASE_CHANGED_PAUSE_REASON: &str = "base changed";
/// User-visible notice when a same-branch pull moves HEAD under a writing execution (`4-Q76`).
pub const BASE_CHANGED_PAUSE_MESSAGE: &str =
    "The branch moved under this execution. Review it and resume.";

/// Exact paths to monitor for external HEAD, branch, merge, and rebase transitions (`4-Q77`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadWatchTargets {
    pub git_dir: PathBuf,
    pub git_common_dir: PathBuf,
    pub watch_paths: Vec<PathBuf>,
}

/// Computes the Git administrative paths to watch for `repo_root`, supporting normal repos,
/// `.git` indirection files, and linked worktrees (`4-Q77`).
pub fn compute_head_watch_targets(
    git: &dyn GitRunner,
    repo_root: &Path,
) -> Result<HeadWatchTargets, BranchSwitchError> {
    let dirs = resolve_git_directories(git, repo_root)?;
    let mut watch_paths = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !watch_paths.contains(&path) {
            watch_paths.push(path);
        }
    };
    push_unique(dirs.git_dir.join("HEAD"));
    push_unique(dirs.git_dir.join("MERGE_HEAD"));
    push_unique(dirs.git_dir.join("rebase-merge"));
    push_unique(dirs.git_dir.join("rebase-apply"));
    push_unique(dirs.git_common_dir.join("packed-refs"));
    if let Ok(branch) = read_current_branch_name(git, repo_root)
        && branch != "HEAD"
    {
        push_unique(dirs.git_common_dir.join("refs").join("heads").join(branch));
    }
    Ok(HeadWatchTargets {
        git_dir: dirs.git_dir,
        git_common_dir: dirs.git_common_dir,
        watch_paths,
    })
}

/// Output produced when a [`HeadEventBatcher`] window becomes due (`4-Q77`, F28 `I9`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadEventBatch {
    pub paths: Vec<PathBuf>,
    pub overflow: bool,
    pub event_count: usize,
}

/// Deterministic event batcher enforcing `I9` (`75 ms` first batch, `100 ms` subsequent batches,
/// never resetting the deadline on incoming events, and `> 5_000` overflow re-read, `4-Q77`).
#[derive(Debug, Default)]
pub struct HeadEventBatcher {
    pending_paths: Vec<PathBuf>,
    event_count: usize,
    overflow: bool,
    deadline_ms: Option<u64>,
    burst_active: bool,
}

impl HeadEventBatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a filesystem event at `now_ms`, setting the batch deadline once without resetting it.
    pub fn push(&mut self, now_ms: u64, path: PathBuf) {
        self.event_count = self.event_count.saturating_add(1);
        if self.deadline_ms.is_none() {
            let window = if self.burst_active {
                HEAD_WATCHER_NEXT_BATCH_MS
            } else {
                HEAD_WATCHER_FIRST_BATCH_MS
            };
            self.deadline_ms = Some(now_ms.saturating_add(window));
        }
        if self.event_count > HEAD_WATCHER_OVERFLOW_LIMIT {
            self.overflow = true;
            self.pending_paths.clear();
        } else if !self.overflow && !self.pending_paths.contains(&path) {
            self.pending_paths.push(path);
        }
    }

    /// Returns the timestamp in ms when the current batch becomes flushable, if any.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    /// Flushes the batch once `now_ms >= deadline_ms` (or immediately on overflow).
    pub fn poll_ready(&mut self, now_ms: u64) -> Option<HeadEventBatch> {
        let deadline = self.deadline_ms?;
        if !self.overflow && now_ms < deadline {
            return None;
        }
        let batch = HeadEventBatch {
            paths: std::mem::take(&mut self.pending_paths),
            overflow: self.overflow,
            event_count: self.event_count,
        };
        self.event_count = 0;
        self.overflow = false;
        self.deadline_ms = None;
        self.burst_active = true;
        Some(batch)
    }

    /// Marks the watcher idle so the next event starts again with the 75 ms first-batch delay.
    pub fn mark_idle(&mut self) {
        if self.deadline_ms.is_none() {
            self.burst_active = false;
        }
    }
}

/// Summary of one commit in `old_oid..new_oid` that touched `observatory/` (`4-Q79`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitArrivalCommitMeta {
    pub commit_oid: String,
    pub git_author: String,
    pub declared_publication_ids: Vec<String>,
    pub observatory_paths: Vec<String>,
}

/// Result returned by [`handle_external_head_change_with`] so the host can emit `sky_events`,
/// revoke `E2` tokens only on branch change, and prune with live pinned generations (`4-Q76`, `4-Q82`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalHeadChangeExecutionResult {
    pub outcome: ExternalHeadChangeOutcome,
    pub generation: GenerationIdentity,
    pub import_reports: Vec<PersistedGitImportReport>,
    pub branch_changed: bool,
    pub pause_reason: Option<&'static str>,
}

/// Lists commits in `git rev-list --reverse <old_oid>..<new_oid>` that touch `observatory/`,
/// extracting author and valid final-block `Ikore-Publication` trailers (`4-Q79`).
pub fn collect_git_arrival_commits(
    git: &dyn GitRunner,
    repo_root: &Path,
    old_oid: &str,
    new_oid: &str,
) -> Result<Vec<GitArrivalCommitMeta>, BranchSwitchError> {
    if old_oid.is_empty() || new_oid.is_empty() || old_oid == new_oid {
        return Ok(Vec::new());
    }
    if !is_object_readable(git, repo_root, old_oid) {
        return Ok(Vec::new());
    }
    let range = format!("{old_oid}..{new_oid}");
    let rev_out = git.run(
        repo_root,
        &["rev-list", "--reverse", range.as_str()],
        None,
        true,
    )?;
    if !rev_out.success {
        return Ok(Vec::new());
    }
    let oids: Vec<String> = String::from_utf8_lossy(&rev_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();

    let mut commits = Vec::new();
    for oid in oids {
        let files_out = git.run(
            repo_root,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "-z",
                "--root",
                oid.as_str(),
                "--",
                "observatory",
            ],
            None,
            true,
        )?;
        if !files_out.success || files_out.stdout.is_empty() {
            continue;
        }
        let observatory_paths: Vec<String> = files_out
            .stdout
            .split(|&b| b == 0)
            .filter(|slice| !slice.is_empty())
            .filter_map(|slice| std::str::from_utf8(slice).ok())
            .map(normalize_repo_path)
            .collect();
        if observatory_paths.is_empty() {
            continue;
        }
        let meta_out = git.run(
            repo_root,
            &["show", "-s", "--format=%an%x00%B", oid.as_str()],
            None,
            true,
        )?;
        if !meta_out.success {
            continue;
        }
        let raw = &meta_out.stdout;
        let (author_bytes, msg_bytes) = match raw.iter().position(|&b| b == 0) {
            Some(sep) => (&raw[..sep], &raw[sep + 1..]),
            None => (raw.as_slice(), &[][..]),
        };
        let git_author = String::from_utf8_lossy(author_bytes).trim().to_owned();
        let commit_message = String::from_utf8_lossy(msg_bytes);
        let declared_publication_ids = parse_publication_trailers(&commit_message);
        commits.push(GitArrivalCommitMeta {
            commit_oid: oid,
            git_author,
            declared_publication_ids,
            observatory_paths,
        });
    }
    Ok(commits)
}

/// Reconciles an observed external HEAD or symbolic ref change without ever calling `git switch`
/// (`BS-R06`, `BS-R08`, `BS-R09`, `BS-R13`, `4-Q76`, `4-Q77`, `4-Q79`, `4-Q82`).
pub fn handle_external_head_change_with(
    ctx: &mut SkyGitHostContext<'_>,
    input: &ExternalHeadChangeInput,
    activity: CheckoutExecutionActivity,
    watchers: &mut dyn WatcherControl,
    pulsation: &mut dyn PulsationControl,
    notifier: &mut dyn BranchNotifier,
) -> Result<ExternalHeadChangeExecutionResult, BranchSwitchError> {
    let _watcher_guard = WatcherPauseGuard::pause(watchers);

    let branch_changed = input.old_branch != input.new_branch;
    let oid_changed = input.old_oid != input.new_oid;
    let mut pause_reason = None;

    if activity.writing_running > 0 {
        pulsation.pause_active_pulsation();
        if !branch_changed && oid_changed {
            pause_reason = Some(BASE_CHANGED_PAUSE_REASON);
            notifier.notify(BASE_CHANGED_PAUSE_MESSAGE);
        } else {
            notifier.notify(&format!(
                "Branch changed externally from {} to {}. Active writing executions were paused.",
                input.old_branch, input.new_branch
            ));
        }
    } else if branch_changed {
        notifier.notify(&format!(
            "Branch changed externally from {} to {}.",
            input.old_branch, input.new_branch
        ));
    } else if oid_changed {
        notifier.notify(&format!("Branch {} updated externally.", input.new_branch));
    }

    let diff_base_readable =
        !oid_changed || is_object_readable(ctx.git, ctx.repo_root, &input.old_oid);
    let diff_paths: Vec<String> = if !oid_changed {
        Vec::new()
    } else if diff_base_readable {
        let entries = diff_name_status(ctx.git, ctx.repo_root, &input.old_oid, &input.new_oid)?;
        let mut set = BTreeSet::new();
        for entry in &entries {
            for path in entry.affected_paths() {
                set.insert(normalize_repo_path(path));
            }
        }
        set.into_iter().collect()
    } else {
        Vec::new()
    };

    check_manifest_format_version_impl(ctx.repo_root, 1)?;

    // Same-branch HEAD advance uses `git_arrival` and records commit metadata once on the final tree (`4-Q79`).
    let cause_kind = if branch_changed {
        SkyEventCauseKind::BranchSwitch
    } else {
        SkyEventCauseKind::GitArrival
    };

    let arrival_commits = if !branch_changed && oid_changed && diff_base_readable {
        collect_git_arrival_commits(ctx.git, ctx.repo_root, &input.old_oid, &input.new_oid)?
    } else {
        Vec::new()
    };

    let (generation, import_reports) = if !arrival_commits.is_empty() {
        // Validate once on the final commit tree, separating commit bytes from overlaid local
        // working-tree edits (`BS-R08`, `4-Q79`). Each Star is attributed to the last commit
        // that touched either its Constellation note or its `.sky/stars/<id>.md` file.
        let mut commit_overrides = HashMap::new();
        let mut last_commit_for_path: HashMap<String, usize> = HashMap::new();
        for (idx, commit) in arrival_commits.iter().enumerate() {
            for path in &commit.observatory_paths {
                last_commit_for_path.insert(path.clone(), idx);
                if path.ends_with(".md")
                    && !path.starts_with("observatory/.sky/")
                    && let Ok(Some(bytes)) =
                        read_revision_file(ctx.git, ctx.repo_root, &input.new_oid, path)
                {
                    commit_overrides.insert(path.clone(), bytes);
                }
            }
        }

        let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
        let cause = SkyEventCause {
            kind: SkyEventCauseKind::GitArrival,
            paths: diff_paths.clone(),
        };
        let rebuilt = rebuild_index_isolating_invalid_stars(
            ctx.index,
            ctx.repo_root,
            &input.new_branch,
            &input.new_oid,
            &cause,
            &unmerged,
            &commit_overrides,
            &[],
        )
        .map_err(map_index_error)?;

        let mut accepted_by_commit: Vec<Vec<StarId>> = vec![Vec::new(); arrival_commits.len()];
        let mut quarantined_by_commit: Vec<Vec<StarId>> = vec![Vec::new(); arrival_commits.len()];
        let owner_commit_of = |star_id: &StarId| -> Option<usize> {
            let note_owner = rebuilt
                .star_constellation_paths
                .get(star_id)
                .and_then(|path| last_commit_for_path.get(path))
                .copied();
            let meta_path = format!("observatory/.sky/stars/{}.md", star_id.0);
            let meta_owner = last_commit_for_path.get(&meta_path).copied();
            match (note_owner, meta_owner) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            }
        };
        for star_id in &rebuilt.accepted_stars {
            if let Some(owner) = owner_commit_of(star_id) {
                accepted_by_commit[owner].push(star_id.clone());
            }
        }
        for star_id in &rebuilt.quarantined_stars {
            if let Some(owner) = owner_commit_of(star_id) {
                quarantined_by_commit[owner].push(star_id.clone());
            }
        }

        let mut reports = Vec::with_capacity(arrival_commits.len());
        for (idx, commit) in arrival_commits.iter().enumerate() {
            let accepted_stars = std::mem::take(&mut accepted_by_commit[idx]);
            let quarantined_stars = std::mem::take(&mut quarantined_by_commit[idx]);
            let actions = if quarantined_stars.is_empty() {
                Vec::new()
            } else {
                vec![
                    GitArrivalAction::Open,
                    GitArrivalAction::FixWithCompanion,
                    GitArrivalAction::KeepQuarantined,
                ]
            };
            let notice_message =
                (!quarantined_stars.is_empty()).then(|| GIT_ARRIVAL_QUARANTINE_NOTICE.to_owned());
            let report = PersistedGitImportReport {
                generation_seq: rebuilt.generation.seq,
                commit_oid: Some(commit.commit_oid.clone()),
                git_author: commit.git_author.clone(),
                declared_publication_ids: commit.declared_publication_ids.clone(),
                accepted_stars,
                quarantined_stars,
                actions,
                notice_message,
            };
            insert_git_import_report(ctx.index, &report).map_err(map_index_error)?;
            reports.push(report);
        }
        (rebuilt.generation, reports)
    } else {
        let (gen_id, _) = synchronize_branch_generation(
            ctx,
            Some(&input.old_branch),
            Some(&input.old_oid),
            &input.new_branch,
            &input.new_oid,
            &diff_paths,
            cause_kind,
        )?;
        (gen_id, Vec::new())
    };

    Ok(ExternalHeadChangeExecutionResult {
        outcome: ExternalHeadChangeOutcome {
            new_branch: input.new_branch.clone(),
            new_oid: input.new_oid.clone(),
            diff_paths,
        },
        generation,
        import_reports,
        branch_changed,
        pause_reason,
    })
}

/// Imports a Git commit, parsing final-block `Ikore-Publication` trailers without bypassing
/// validation, quarantining invalid Stars in the Sky index without counting human attempts or
/// modifying files on disk (`BS-R08`, `BS-R09`, `4-Q75`, `4-Q79`).
pub fn import_git_commit_with(
    ctx: &mut SkyGitHostContext<'_>,
    commit_author: &str,
    commit_message: &str,
    changed_paths: &[String],
) -> Result<(GitImportReport, GenerationIdentity), BranchSwitchError> {
    check_manifest_format_version_impl(ctx.repo_root, 1)?;
    let branch = read_current_branch_name(ctx.git, ctx.repo_root)?;
    let head_oid = read_head_oid(ctx.git, ctx.repo_root)?;
    let declared_publication_ids = parse_publication_trailers(commit_message);

    // Separate committed bytes from any overlaid local edits (`BS-R08`, `4-Q79`), reading
    // from `HEAD` when present while never mutating working-tree files on disk.
    let mut commit_overrides = HashMap::new();
    let mut normalized_paths = Vec::with_capacity(changed_paths.len());
    for raw in changed_paths {
        let norm = normalize_repo_path(raw);
        if norm.starts_with("observatory/")
            && !norm.starts_with("observatory/.sky/")
            && norm.ends_with(".md")
            && !head_oid.is_empty()
            && let Ok(Some(bytes)) = read_revision_file(ctx.git, ctx.repo_root, &head_oid, &norm)
        {
            commit_overrides.insert(norm.clone(), bytes);
        }
        normalized_paths.push(norm);
    }

    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    let cause = SkyEventCause {
        kind: SkyEventCauseKind::GitArrival,
        paths: normalized_paths,
    };
    let rebuilt = rebuild_index_isolating_invalid_stars(
        ctx.index,
        ctx.repo_root,
        &branch,
        &head_oid,
        &cause,
        &unmerged,
        &commit_overrides,
        &[],
    )
    .map_err(map_index_error)?;

    let notice_message =
        (!rebuilt.quarantined_stars.is_empty()).then(|| GIT_ARRIVAL_QUARANTINE_NOTICE.to_owned());
    let actions = if rebuilt.quarantined_stars.is_empty() {
        Vec::new()
    } else {
        vec![
            GitArrivalAction::Open,
            GitArrivalAction::FixWithCompanion,
            GitArrivalAction::KeepQuarantined,
        ]
    };

    let persisted = PersistedGitImportReport {
        generation_seq: rebuilt.generation.seq,
        commit_oid: (!head_oid.is_empty()).then_some(head_oid),
        git_author: commit_author.to_owned(),
        declared_publication_ids: declared_publication_ids.clone(),
        accepted_stars: rebuilt.accepted_stars.clone(),
        quarantined_stars: rebuilt.quarantined_stars.clone(),
        actions,
        notice_message: notice_message.clone(),
    };
    insert_git_import_report(ctx.index, &persisted).map_err(map_index_error)?;

    Ok((
        GitImportReport {
            git_author: commit_author.to_owned(),
            declared_publication_ids,
            accepted_stars: rebuilt.accepted_stars,
            quarantined_stars: rebuilt.quarantined_stars,
            notice_message,
        },
        rebuilt.generation,
    ))
}

/// Reads the persisted runtime state of `star_id` from the Sky index and its human-attempt
/// count from `ctx.human_edits` (`BS-R09`, `BS-R11`, `4-Q75`).
pub fn read_star_runtime_state_with(
    ctx: &mut SkyGitHostContext<'_>,
    star_id: &StarId,
) -> Result<StarRuntimeStatus, BranchSwitchError> {
    let branch =
        read_current_branch_name(ctx.git, ctx.repo_root).unwrap_or_else(|_| "HEAD".to_owned());
    let head_oid = read_head_oid(ctx.git, ctx.repo_root).unwrap_or_default();

    // OF-R11: an existing canonical tombstone file on disk always prevails.
    let meta_path = ctx
        .repo_root
        .join("observatory")
        .join(".sky")
        .join("stars")
        .join(format!("{}.md", star_id.0));
    if let Ok(content) = fs::read_to_string(&meta_path)
        && let Ok(StarMetadataRecord::Tombstone { .. }) =
            parse_star_metadata_file(star_id, &content)
    {
        return Ok(StarRuntimeStatus {
            star_id: star_id.clone(),
            state: StarState::Tombstone,
            human_attempt_count: count_human_attempts(ctx, star_id),
        });
    }

    let state =
        match read_star_state_in_branch(ctx.index, &branch, star_id).map_err(map_index_error)? {
            Some(state) => state,
            None => {
                if active_generation_for_branch(ctx.index, &branch)
                    .map_err(map_index_error)?
                    .is_none()
                {
                    let _ = synchronize_branch_generation(
                        ctx,
                        None,
                        None,
                        &branch,
                        &head_oid,
                        &[],
                        SkyEventCauseKind::Reindex,
                    )?;
                }
                read_star_state_in_branch(ctx.index, &branch, star_id)
                    .map_err(map_index_error)?
                    .ok_or_else(|| {
                        git_error(
                            BranchSwitchErrorCode::IndexUnavailable,
                            "The Sky index is not ready.",
                        )
                    })?
            }
        };

    Ok(StarRuntimeStatus {
        star_id: star_id.clone(),
        state,
        human_attempt_count: count_human_attempts(ctx, star_id),
    })
}

fn count_human_attempts(ctx: &SkyGitHostContext<'_>, star_id: &StarId) -> u32 {
    let snapshot = ctx.human_edits.snapshot();
    snapshot
        .constellations
        .iter()
        .filter(|entry| entry.project_id == ctx.project_id)
        .flat_map(|entry| entry.active_incidents.iter())
        .filter(|incident| &incident.star_id == star_id)
        .map(|incident| incident.observed_invalid_hashes.len() as u32)
        .max()
        .unwrap_or(0)
}
