//! Explicit host context (`*_with`) and process-local wrapper registry for thin `repo_root`-only
//! contract entry points (`4-Q75`, `4-Q76`).
//!
//! Production code in `ikore-core` always passes an explicit [`SkyGitHostContext`] and never uses
//! the process-local registry. Thin wrappers delegate directly to the same `*_with` functions so
//! tests and product execute identical code without touching the app data directory.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::human_edits::HumanEditStore;
use crate::index::{SkyIndexHandle, open_sky_index};
use crate::observatory::canonical_path_sha256;

use super::git_runner::{GitRunner, SystemGit, git_error};
use super::{BranchSwitchError, BranchSwitchErrorCode};

/// Default number of generations retained per branch (`E9`).
pub const DEFAULT_KEEP_GENERATIONS_PER_BRANCH: usize = 2;

/// Summary of active and paused executions affecting a checkout (`FD6`, `4-Q76`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutExecutionActivity {
    /// Running executions that write to the checkout (blocks branch switch with `pulsation_running`).
    pub writing_running: usize,
    /// Paused executions holding files (checkpoint, quota wait): disables `stash_allowed`.
    pub paused_holding_files: usize,
    /// Running read-only executions (Companion, read-only pipeline steps): does not block switch;
    /// the host revokes their Sky token on branch change per `E2`.
    pub read_only_running: usize,
}

impl CheckoutExecutionActivity {
    /// Convenience constructor matching the frozen `pulsation_active: bool` parameter (`4-Q76`).
    pub fn from_pulsation_active(pulsation_active: bool) -> Self {
        Self {
            writing_running: usize::from(pulsation_active),
            paused_holding_files: 0,
            read_only_running: 0,
        }
    }

    /// True when at least one writing execution is currently running (`BS-R02`, `4-Q76`).
    pub fn blocks_switch(self) -> bool {
        self.writing_running > 0
    }

    /// True when `StashAndSwitch` may be offered and executed (`BS-R03`, `4-Q76`).
    pub fn stash_allowed(self) -> bool {
        self.paused_holding_files == 0
    }
}

/// Explicit host-owned collaborators passed to every `*_with` Git branch operation (`4-Q75`).
pub struct SkyGitHostContext<'a> {
    pub project_id: &'a str,
    pub repo_root: &'a Path,
    pub index: &'a mut SkyIndexHandle,
    pub human_edits: &'a mut HumanEditStore,
    pub git: &'a dyn GitRunner,
    pub pinned_generations: &'a [u64],
    pub keep_generations_per_branch: usize,
}

impl<'a> SkyGitHostContext<'a> {
    pub fn new(
        project_id: &'a str,
        repo_root: &'a Path,
        index: &'a mut SkyIndexHandle,
        human_edits: &'a mut HumanEditStore,
        git: &'a dyn GitRunner,
    ) -> Self {
        Self {
            project_id,
            repo_root,
            index,
            human_edits,
            git,
            pinned_generations: &[],
            keep_generations_per_branch: DEFAULT_KEEP_GENERATIONS_PER_BRANCH,
        }
    }
}

struct WrapperEntry {
    project_id: String,
    index: SkyIndexHandle,
    human_edits: HumanEditStore,
}

fn wrapper_registry() -> &'static Mutex<HashMap<PathBuf, WrapperEntry>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, WrapperEntry>>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

fn wrapper_base_dir() -> PathBuf {
    std::env::temp_dir().join(format!("ikore-sky-git-wrapper-{}", std::process::id()))
}

/// Executes `operation` with the process-local [`SkyGitHostContext`] keyed by canonical `repo_root` (`4-Q75`).
///
/// Never reads or writes the desktop app data directory (`%APPDATA%` / `IKORE_DATA_DIR`).
pub(crate) fn with_wrapper_context<T>(
    repo_root: &Path,
    operation: impl FnOnce(&mut SkyGitHostContext<'_>) -> Result<T, BranchSwitchError>,
) -> Result<T, BranchSwitchError> {
    let canonical = fs::canonicalize(repo_root).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::IndexUnavailable,
            "The Sky index is not ready.",
        )
    })?;
    let mut registry = wrapper_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !registry.contains_key(&canonical) {
        let hash = canonical_path_sha256(&canonical).map_err(|_| {
            git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "The Sky index is not ready.",
            )
        })?;
        let project_id = format!("checkout-{}", &hash[..24]);
        let data_dir = wrapper_base_dir().join(&project_id);
        let index = open_sky_index(&data_dir, &project_id).map_err(|_| {
            git_error(
                BranchSwitchErrorCode::IndexUnavailable,
                "The Sky index is not ready.",
            )
        })?;
        registry.insert(
            canonical.clone(),
            WrapperEntry {
                project_id,
                index,
                human_edits: HumanEditStore::new(),
            },
        );
    }
    let entry = registry.get_mut(&canonical).expect("inserted entry");
    let git = SystemGit;
    let mut ctx = SkyGitHostContext::new(
        &entry.project_id,
        &canonical,
        &mut entry.index,
        &mut entry.human_edits,
        &git,
    );
    operation(&mut ctx)
}
