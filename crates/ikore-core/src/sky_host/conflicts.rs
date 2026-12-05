//! Host integration for Constellation & per-Star metadata conflict resolution (`BS-R10`, `BS-R15`,
//! `4-Q84`) and approved duplicate Star ID re-issuance (`BS-R11`, `4-Q86`).

use std::path::Path;

use ikore_sky::git_branch::{
    BranchSwitchError, BranchSwitchErrorCode, ConflictResolutionExecutionResult, ConflictSide,
    ConstellationRuntimeStatus, DuplicateIdOutcome, GitRunner, SkyGitHostContext,
    StarConflictSides, StarMetadataConflictView, apply_approved_duplicate_star_id_with,
    read_constellation_conflict_sides_with, read_constellation_runtime_state_with,
    read_current_branch_name, read_head_oid, read_star_metadata_conflict_sides_with,
    resolve_constellation_merge_conflict_with, resolve_duplicate_star_id_with,
    resolve_star_metadata_conflict_with,
};
use ikore_sky::human_edits::HumanEditStore;
use ikore_sky::index::{GenerationIdentity, open_sky_index, prune_retired_generations};
use ikore_sky::observatory::{StarAuthor, StarId};

use super::app::SkyApp;
use super::git_runner::CoreGitRunner;

impl SkyApp {
    /// Reads dynamic Constellation isolation status from Git index / conflict markers (`BS-R10`, `4-Q84`).
    pub fn read_constellation_runtime_state(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
    ) -> Result<ConstellationRuntimeStatus, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.read_constellation_runtime_state_with_runner(
            project_id,
            workspace_root,
            constellation_path,
            &git,
        )
    }

    pub fn read_constellation_runtime_state_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        git: &dyn GitRunner,
    ) -> Result<ConstellationRuntimeStatus, BranchSwitchError> {
        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = HumanEditStore::new();
        let ctx = SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        read_constellation_runtime_state_with(&ctx, constellation_path)
    }

    /// Reads per-Star conflict sides of a Constellation note for the `4h` conflict panel (`BS-R10`).
    pub fn read_constellation_conflict_sides(
        &self,
        workspace_root: &Path,
        constellation_path: &str,
    ) -> Result<Vec<StarConflictSides>, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        read_constellation_conflict_sides_with(&git, workspace_root, constellation_path)
    }

    /// Reads `ours` / `theirs` metadata sides of a conflicted `.sky/stars/<id>.md` file (`BS-R15`).
    pub fn read_star_metadata_conflict_sides(
        &self,
        workspace_root: &Path,
        star_id: &StarId,
    ) -> Result<StarMetadataConflictView, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        read_star_metadata_conflict_sides_with(&git, workspace_root, star_id)
    }

    /// Resolves a Constellation merge conflict, stages ONLY resolved paths, emits `sky_events`,
    /// prunes with live pinned generations, and attaches the rebuilt generation (`BS-R10`, `4-Q84`).
    pub fn resolve_constellation_merge_conflict(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        choices: &[(StarId, ConflictSide)],
    ) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.resolve_constellation_merge_conflict_with_runner(
            project_id,
            workspace_root,
            constellation_path,
            choices,
            &git,
        )
    }

    pub fn resolve_constellation_merge_conflict_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        choices: &[(StarId, ConflictSide)],
        git: &dyn GitRunner,
    ) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self.current_human_edits(project_id, workspace_root, git);
        let pinned = self.transport().pinned_generations(project_id);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        ctx.pinned_generations = &pinned;

        let result =
            resolve_constellation_merge_conflict_with(&mut ctx, constellation_path, choices)?;
        self.finalize_conflict_generation(project_id, workspace_root, handle, &result.generation)?;
        Ok(result)
    }

    /// Resolves a conflict isolated to `observatory/.sky/stars/<id>.md` (`BS-R15`, `4-Q84`).
    pub fn resolve_star_metadata_conflict(
        &self,
        project_id: &str,
        workspace_root: &Path,
        star_id: &StarId,
        chosen_side: ConflictSide,
    ) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.resolve_star_metadata_conflict_with_runner(
            project_id,
            workspace_root,
            star_id,
            chosen_side,
            &git,
        )
    }

    pub fn resolve_star_metadata_conflict_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        star_id: &StarId,
        chosen_side: ConflictSide,
        git: &dyn GitRunner,
    ) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self.current_human_edits(project_id, workspace_root, git);
        let pinned = self.transport().pinned_generations(project_id);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        ctx.pinned_generations = &pinned;

        let result = resolve_star_metadata_conflict_with(&mut ctx, star_id, chosen_side)?;
        self.finalize_conflict_generation(project_id, workspace_root, handle, &result.generation)?;
        Ok(result)
    }

    /// Detects and isolates a duplicate Star ID while proposing a fresh ULID (`BS-R11`, `4-Q86`).
    pub fn resolve_duplicate_star_id(
        &self,
        project_id: &str,
        workspace_root: &Path,
        star_id: &StarId,
        occurrences: &[(String, usize)],
        previously_accepted_path: Option<&str>,
    ) -> Result<DuplicateIdOutcome, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.resolve_duplicate_star_id_with_runner(
            project_id,
            workspace_root,
            star_id,
            occurrences,
            previously_accepted_path,
            &git,
        )
    }

    pub fn resolve_duplicate_star_id_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        star_id: &StarId,
        occurrences: &[(String, usize)],
        previously_accepted_path: Option<&str>,
        git: &dyn GitRunner,
    ) -> Result<DuplicateIdOutcome, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self.current_human_edits(project_id, workspace_root, git);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        let (outcome, generation) = resolve_duplicate_star_id_with(
            &mut ctx,
            star_id,
            occurrences,
            previously_accepted_path,
        )?;
        self.finalize_conflict_generation(project_id, workspace_root, handle, &generation)?;
        Ok(outcome)
    }

    /// Core-approved application of a newly proposed ULID to a duplicate Star occurrence (`BS-R11`, `4-Q86`).
    pub fn apply_approved_duplicate_star_id(
        &self,
        project_id: &str,
        workspace_root: &Path,
        duplicate_note_path: &str,
        duplicate_star_id: &StarId,
        occurrence_index: usize,
        approved_new_id: &StarId,
        author: StarAuthor,
    ) -> Result<GenerationIdentity, BranchSwitchError> {
        let git = CoreGitRunner::from_system_path()?;
        self.apply_approved_duplicate_star_id_with_runner(
            project_id,
            workspace_root,
            duplicate_note_path,
            duplicate_star_id,
            occurrence_index,
            approved_new_id,
            author,
            &git,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_approved_duplicate_star_id_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        duplicate_note_path: &str,
        duplicate_star_id: &StarId,
        occurrence_index: usize,
        approved_new_id: &StarId,
        author: StarAuthor,
        git: &dyn GitRunner,
    ) -> Result<GenerationIdentity, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self.current_human_edits(project_id, workspace_root, git);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        let generation = apply_approved_duplicate_star_id_with(
            &mut ctx,
            duplicate_note_path,
            duplicate_star_id,
            occurrence_index,
            approved_new_id,
            author,
        )?;
        self.finalize_conflict_generation(project_id, workspace_root, handle, &generation)?;
        Ok(generation)
    }

    fn current_human_edits(
        &self,
        project_id: &str,
        workspace_root: &Path,
        git: &dyn GitRunner,
    ) -> HumanEditStore {
        let branch =
            read_current_branch_name(git, workspace_root).unwrap_or_else(|_| "HEAD".to_owned());
        let head = read_head_oid(git, workspace_root).unwrap_or_default();
        self.human_edits_map()
            .get(&(project_id.to_owned(), branch, head))
            .cloned()
            .unwrap_or_else(HumanEditStore::new)
    }

    fn finalize_conflict_generation(
        &self,
        project_id: &str,
        workspace_root: &Path,
        mut handle: ikore_sky::index::SkyIndexHandle,
        generation: &GenerationIdentity,
    ) -> Result<(), BranchSwitchError> {
        self.emit_generation_events(&handle, generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        self.writer().flush();
        let pinned = self.transport().pinned_generations(project_id);
        let _ = prune_retired_generations(&mut handle, &generation.branch_ref, 2, &pinned);
        let canonical = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        self.attach_synced_generation(project_id, canonical, handle, generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use ikore_sky::coordinates::StarState;
    use ikore_sky::git_branch::{
        BranchSwitchErrorCode, ConflictSide, ConstellationIsolationStatus, MetadataConflictSide,
        SystemGit, read_star_runtime_state,
    };
    use ikore_sky::observatory::{ConstellationId, StarAuthor, StarId, compute_star_base};

    use crate::persistence_service::{CreateProjectRequest, PersistenceService};
    use crate::sky_host::app::SkyApp;

    const CON_ORDER: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
    const CON_DECISIONS: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0C";
    const CON_COPY: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0E";
    const STAR_A: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
    const STAR_B: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D";

    fn git_cmd(repo: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .args([
                "-c",
                "user.name=Sky Test",
                "-c",
                "user.email=sky-test@example.test",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .output()
            .expect("spawn git")
    }

    fn git_ok(repo: &Path, args: &[&str]) -> String {
        let out = git_cmd(repo, args);
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn valid_order_note(prose_a: Option<&str>, prose_b: Option<&str>) -> String {
        let mut out = format!(
            "\
---
type: component
id: {CON_ORDER}
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals including shipping.

## Stars
"
        );
        if let Some(text) = prose_a {
            out.push_str(&format!(
                "\n> [!star] {STAR_A} · behavior\n> {text}\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`\n"
            ));
        }
        if let Some(text) = prose_b {
            out.push_str(&format!(
                "\n> [!star] {STAR_B} · behavior\n> {text}\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::discount` · fp: `subtotal - credit`\n"
            ));
        }
        out
    }

    fn star_a_callout(prose: &str) -> String {
        format!(
            "> [!star] {STAR_A} · behavior\n> {prose}\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`"
        )
    }

    fn star_b_callout(prose: &str) -> String {
        format!(
            "> [!star] {STAR_B} · behavior\n> {prose}\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::discount` · fp: `subtotal - credit`"
        )
    }

    fn live_meta(star_id: &str, con_id: &str, callout: &str, author: &str, pulse: &str) -> String {
        let base = compute_star_base(callout, &ConstellationId(con_id.to_owned()), "Stars");
        format!(
            "live {star_id} {con_id} {} {author} {pulse} {pulse}\n",
            base.0
        )
    }

    fn seed_repo() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        git_ok(repo_dir.path(), &["init", "-b", "main"]);
        let p_a = "Shipping is added to the subtotal when calculating an order total.";
        let p_b = "Loyalty credit reduces the subtotal before checkout completes.";
        write_file(
            repo_dir.path(),
            "observatory/sky.toml",
            "format_version = 1\n",
        );
        write_file(
            repo_dir.path(),
            "observatory/billing/order.md",
            &valid_order_note(Some(p_a), Some(p_b)),
        );
        write_file(
            repo_dir.path(),
            "observatory/billing/decisions.md",
            &format!(
                "\
---
type: decision
id: {CON_DECISIONS}
title: Billing decisions
region: src/billing
---
## Context

Order totals follow explicit rounding rules.

## Decision

Keep integer cents everywhere.

## Consequences

Avoids floating point drift.
"
            ),
        );
        write_file(
            repo_dir.path(),
            &format!("observatory/.sky/stars/{STAR_A}.md"),
            &live_meta(STAR_A, CON_ORDER, &star_a_callout(p_a), "agent", "p1"),
        );
        write_file(
            repo_dir.path(),
            &format!("observatory/.sky/stars/{STAR_B}.md"),
            &live_meta(STAR_B, CON_ORDER, &star_b_callout(p_b), "agent", "p1"),
        );
        write_file(
            repo_dir.path(),
            "src/billing/order.rs",
            "pub fn total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping\n}\n\npub fn discount(subtotal: i64, credit: i64) -> i64 {\n    subtotal - credit\n}\n",
        );
        git_ok(repo_dir.path(), &["add", "."]);
        git_ok(repo_dir.path(), &["commit", "-m", "Init billing"]);

        let service = PersistenceService::initialize(data_dir.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: repo_dir.path().to_string_lossy().into_owned(),
                name: Some("Conflicts Test".to_owned()),
            })
            .unwrap()
            .project;
        (data_dir, repo_dir, service, project.id)
    }

    #[test]
    fn constellation_conflict_resolves_ours_theirs_and_deletion_stages_only_without_commit_or_touching_merge_head()
     {
        let (_data, repo, service, project_id) = seed_repo();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        let p_a_ours =
            "Shipping plus tax is added to the subtotal when calculating an order total.";
        let p_b_base = "Loyalty credit reduces the subtotal before checkout completes.";

        // Branch `feat/conflict` deletes STAR_A while editing STAR_B.
        let p_b_theirs = "Loyalty credit reduces the subtotal only for verified accounts.";
        git_ok(repo.path(), &["checkout", "-b", "feat/conflict"]);
        write_file(
            repo.path(),
            "observatory/billing/order.md",
            &valid_order_note(None, Some(p_b_theirs)),
        );
        write_file(
            repo.path(),
            &format!("observatory/.sky/stars/{STAR_A}.md"),
            &format!("tombstone {STAR_A} {CON_ORDER}\n"),
        );
        git_ok(repo.path(), &["add", "."]);
        git_ok(
            repo.path(),
            &["commit", "-m", "Theirs deletes A and updates B"],
        );

        // Branch `main` updates STAR_A and updates STAR_B differently.
        let p_b_ours = "Loyalty credit reduces the subtotal before tax and shipping apply.";
        git_ok(repo.path(), &["checkout", "main"]);
        write_file(
            repo.path(),
            "observatory/billing/order.md",
            &valid_order_note(Some(p_a_ours), Some(p_b_ours)),
        );
        write_file(
            repo.path(),
            &format!("observatory/.sky/stars/{STAR_A}.md"),
            &live_meta(STAR_A, CON_ORDER, &star_a_callout(p_a_ours), "human", "p2"),
        );
        git_ok(repo.path(), &["add", "."]);
        git_ok(repo.path(), &["commit", "-m", "Ours edits A and B"]);

        let merge_out = git_cmd(repo.path(), &["merge", "feat/conflict"]);
        assert!(
            !merge_out.status.success(),
            "must produce real merge conflict"
        );
        let merge_head_before = fs::read_to_string(repo.path().join(".git/MERGE_HEAD")).unwrap();
        let head_before = git_ok(repo.path(), &["rev-parse", "HEAD"]);
        let count_before = git_ok(repo.path(), &["rev-list", "--count", "HEAD"]);

        // Before resolution: order.md is isolated, decisions.md is searchable.
        assert_eq!(
            app.read_constellation_runtime_state_with_runner(
                &project_id,
                repo.path(),
                "observatory/billing/order.md",
                &SystemGit,
            )
            .unwrap()
            .status,
            ConstellationIsolationStatus::IsolatedConflict
        );
        assert_eq!(
            app.read_constellation_runtime_state_with_runner(
                &project_id,
                repo.path(),
                "observatory/billing/decisions.md",
                &SystemGit,
            )
            .unwrap()
            .status,
            ConstellationIsolationStatus::Searchable
        );

        // Partial choice leaving STAR_B unresolved fails with `merge_conflict` (`BS-R10`).
        let partial_err = app
            .resolve_constellation_merge_conflict_with_runner(
                &project_id,
                repo.path(),
                "observatory/billing/order.md",
                &[(StarId(STAR_A.to_owned()), ConflictSide::Theirs)],
                &SystemGit,
            )
            .expect_err("incomplete conflict resolution must fail with merge_conflict");
        assert_eq!(partial_err.code, BranchSwitchErrorCode::MergeConflict);

        // Resolve both: STAR_A -> Theirs (deleted -> tombstone), STAR_B -> Ours.
        let resolved = app
            .resolve_constellation_merge_conflict_with_runner(
                &project_id,
                repo.path(),
                "observatory/billing/order.md",
                &[
                    (StarId(STAR_A.to_owned()), ConflictSide::Theirs),
                    (StarId(STAR_B.to_owned()), ConflictSide::Ours),
                ],
                &SystemGit,
            )
            .expect("full valid resolution succeeds");

        // No commit created, HEAD unchanged, MERGE_HEAD intact, no unmerged entries left (`4-Q84`).
        assert_eq!(git_ok(repo.path(), &["rev-parse", "HEAD"]), head_before);
        assert_eq!(
            git_ok(repo.path(), &["rev-list", "--count", "HEAD"]),
            count_before
        );
        assert_eq!(
            fs::read_to_string(repo.path().join(".git/MERGE_HEAD")).unwrap(),
            merge_head_before
        );
        assert!(git_ok(repo.path(), &["ls-files", "-u"]).is_empty());
        assert_eq!(
            app.read_constellation_runtime_state_with_runner(
                &project_id,
                repo.path(),
                "observatory/billing/order.md",
                &SystemGit,
            )
            .unwrap()
            .status,
            ConstellationIsolationStatus::Searchable
        );

        let disk = fs::read_to_string(repo.path().join("observatory/billing/order.md")).unwrap();
        assert!(!disk.contains(STAR_A));
        assert!(disk.contains(p_b_ours));
        assert!(!disk.contains(p_b_base));
        assert!(
            fs::read_to_string(
                repo.path()
                    .join(format!("observatory/.sky/stars/{STAR_A}.md"))
            )
            .unwrap()
            .starts_with("tombstone ")
        );
        assert!(
            resolved
                .outcome
                .remaining_searchable_stars
                .contains(&StarId(STAR_B.to_owned()))
        );
    }

    #[test]
    fn star_metadata_conflict_rejects_incoherent_live_and_accepts_coherent_live_without_commit() {
        let (_data, repo, service, project_id) = seed_repo();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        let p_a = "Shipping is added to the subtotal when calculating an order total.";
        let meta_rel = format!("observatory/.sky/stars/{STAR_A}.md");

        // Branch `feat/divergent`: live metadata with wrong base for disk callout.
        git_ok(repo.path(), &["checkout", "-b", "feat/divergent"]);
        let wrong_callout = star_a_callout("Different prose not on disk.");
        write_file(
            repo.path(),
            &meta_rel,
            &live_meta(STAR_A, CON_ORDER, &wrong_callout, "agent", "p9"),
        );
        git_ok(repo.path(), &["add", &meta_rel]);
        git_ok(repo.path(), &["commit", "-m", "Divergent base"]);

        // Branch `main`: coherent live metadata matching disk callout with updated author.
        git_ok(repo.path(), &["checkout", "main"]);
        write_file(
            repo.path(),
            &meta_rel,
            &live_meta(STAR_A, CON_ORDER, &star_a_callout(p_a), "human", "p2"),
        );
        git_ok(repo.path(), &["add", &meta_rel]);
        git_ok(repo.path(), &["commit", "-m", "Coherent human edit"]);

        let merge_out = git_cmd(repo.path(), &["merge", "feat/divergent"]);
        assert!(!merge_out.status.success());

        let view = ikore_sky::git_branch::read_star_metadata_conflict_sides_with(
            &SystemGit,
            repo.path(),
            &StarId(STAR_A.to_owned()),
        )
        .unwrap();
        assert!(matches!(view.ours, MetadataConflictSide::Record(_)));
        assert!(matches!(view.theirs, MetadataConflictSide::Record(_)));

        // Choosing incoherent `theirs` fails with `star_metadata_conflict` and leaves file unmerged.
        let err = app
            .resolve_star_metadata_conflict_with_runner(
                &project_id,
                repo.path(),
                &StarId(STAR_A.to_owned()),
                ConflictSide::Theirs,
                &SystemGit,
            )
            .expect_err("divergent base must fail with star_metadata_conflict");
        assert_eq!(err.code, BranchSwitchErrorCode::StarMetadataConflict);
        assert!(!git_ok(repo.path(), &["ls-files", "-u"]).is_empty());

        // Choosing coherent `ours` resolves, stages metadata only, preserves MERGE_HEAD.
        let head_before = git_ok(repo.path(), &["rev-parse", "HEAD"]);
        let resolved = app
            .resolve_star_metadata_conflict_with_runner(
                &project_id,
                repo.path(),
                &StarId(STAR_A.to_owned()),
                ConflictSide::Ours,
                &SystemGit,
            )
            .expect("coherent live metadata resolves");
        assert_eq!(git_ok(repo.path(), &["rev-parse", "HEAD"]), head_before);
        assert!(repo.path().join(".git/MERGE_HEAD").is_file());
        assert!(git_ok(repo.path(), &["ls-files", "-u"]).is_empty());
        assert!(
            resolved
                .outcome
                .remaining_searchable_stars
                .contains(&StarId(STAR_A.to_owned()))
        );
    }

    #[test]
    fn duplicate_star_id_proposes_ulid_applies_only_on_approval_and_tombstone_prevails() {
        let (_data, repo, service, project_id) = seed_repo();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        let dup_note = format!(
            "\
---
type: component
id: {CON_COPY}
title: Copy billing
region: src/billing
---
## Purpose

Secondary billing component.

## Stars

> [!star] {STAR_A} · behavior
> Shipping is added to the subtotal when calculating an order total.
> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`
"
        );
        write_file(repo.path(), "observatory/billing/copy.md", &dup_note);

        let dup = app
            .resolve_duplicate_star_id_with_runner(
                &project_id,
                repo.path(),
                &StarId(STAR_A.to_owned()),
                &[
                    ("observatory/billing/order.md".to_owned(), 1),
                    ("observatory/billing/copy.md".to_owned(), 1),
                ],
                Some("observatory/billing/order.md"),
                &SystemGit,
            )
            .unwrap();
        assert_eq!(dup.kept_path, "observatory/billing/order.md");
        assert_eq!(dup.quarantined_path, "observatory/billing/copy.md");
        let proposed = dup.proposed_new_id.expect("fresh ULID proposed");
        assert_ne!(proposed.0, STAR_A);
        // Before approval, disk file still holds duplicate ID (`4-Q86`).
        assert!(
            fs::read_to_string(repo.path().join("observatory/billing/copy.md"))
                .unwrap()
                .contains(STAR_A)
        );

        // Explicit approval rewrites duplicate callout and creates its `.sky/stars/<new_id>.md`.
        app.apply_approved_duplicate_star_id_with_runner(
            &project_id,
            repo.path(),
            "observatory/billing/copy.md",
            &StarId(STAR_A.to_owned()),
            0,
            &proposed,
            StarAuthor::Human,
            &SystemGit,
        )
        .expect("approved new ID applies cleanly");
        let updated_copy =
            fs::read_to_string(repo.path().join("observatory/billing/copy.md")).unwrap();
        assert!(updated_copy.contains(&proposed.0));
        assert!(!updated_copy.contains(STAR_A));
        assert!(
            repo.path()
                .join(format!("observatory/.sky/stars/{}.md", proposed.0))
                .is_file()
        );

        // Tombstone on disk always prevails (`OF-R11`, `BS-R11`).
        write_file(
            repo.path(),
            &format!("observatory/.sky/stars/{STAR_B}.md"),
            &format!("tombstone {STAR_B} {CON_ORDER}\n"),
        );
        let tomb = app
            .resolve_duplicate_star_id_with_runner(
                &project_id,
                repo.path(),
                &StarId(STAR_B.to_owned()),
                &[
                    ("observatory/billing/order.md".to_owned(), 2),
                    ("observatory/billing/copy.md".to_owned(), 2),
                ],
                None,
                &SystemGit,
            )
            .unwrap();
        assert!(tomb.proposed_new_id.is_none());
        let status = read_star_runtime_state(repo.path(), &StarId(STAR_B.to_owned())).unwrap();
        assert_eq!(status.state, StarState::Tombstone);
    }
}
