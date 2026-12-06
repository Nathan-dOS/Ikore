//! Host [`GitRunner`] backed by `git_tool::process` (`ProcessTreeJob`, executable hashing,
//! wrapper rejection, hidden window, and prompt suppression, `4-Q78`).

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::Arc;

use ikore_sky::git_branch::{
    BranchSwitchError, BranchSwitchErrorCode, GitCommandOutput, GitRunner,
};

use crate::git_tool::process::{
    COMMIT_TIMEOUT_SECS, HostBinary, ResolvedHostBinary, STATUS_TIMEOUT_SECS, os_args_owned,
    resolve_host_binary, run_host_command_raw_stdout, validate_executable_path,
};
use crate::secret_redactor::SecretRedactor;

/// Production [`GitRunner`] using `git_tool`'s `ProcessTreeJob` launcher (`4-Q78`).
#[derive(Clone)]
pub struct CoreGitRunner {
    git_bin: ResolvedHostBinary,
    redactor: Arc<SecretRedactor>,
}

impl std::fmt::Debug for CoreGitRunner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CoreGitRunner")
            .field("git_path", &self.git_bin.path)
            .finish_non_exhaustive()
    }
}

impl CoreGitRunner {
    /// Resolves `git` from `PATH` with `git_tool`'s wrapper rejection and binary hashing (`4-Q78`).
    pub fn from_system_path() -> Result<Self, BranchSwitchError> {
        let git_bin = resolve_host_binary(HostBinary::Git).map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: error.to_string(),
        })?;
        let redactor = SecretRedactor::new().map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: format!("Secret redactor unavailable: {error}"),
        })?;
        Ok(Self {
            git_bin,
            redactor: Arc::new(redactor),
        })
    }

    /// Validates and uses an explicit `git` executable path (rejecting scripts and wrappers).
    pub fn with_executable(path: &Path) -> Result<Self, BranchSwitchError> {
        let git_bin = validate_executable_path(path).map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: error.to_string(),
        })?;
        let redactor = SecretRedactor::new().map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: format!("Secret redactor unavailable: {error}"),
        })?;
        Ok(Self {
            git_bin,
            redactor: Arc::new(redactor),
        })
    }

    pub fn resolved_binary(&self) -> &ResolvedHostBinary {
        &self.git_bin
    }
}

impl GitRunner for CoreGitRunner {
    fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin: Option<&[u8]>,
        read_only: bool,
    ) -> Result<GitCommandOutput, BranchSwitchError> {
        if let Ok(canonical_cwd) = std::fs::canonicalize(cwd)
            && self.git_bin.path.starts_with(&canonical_cwd)
        {
            return Err(BranchSwitchError {
                code: BranchSwitchErrorCode::SwitchFailed,
                message: "Refusing to run a git binary located inside the repository directory."
                    .to_owned(),
            });
        }

        let mut owned_args: Vec<OsString> = Vec::with_capacity(args.len() + 2);
        owned_args.push(OsString::from("-c"));
        owned_args.push(OsString::from("core.quotepath=false"));
        for arg in args {
            owned_args.push(OsString::from(arg));
        }

        let git_bin = self.git_bin.clone();
        let cwd_buf = cwd.to_path_buf();
        let stdin_owned = stdin.map(ToOwned::to_owned);
        let redactor = Arc::clone(&self.redactor);
        let timeout_secs = if read_only {
            STATUS_TIMEOUT_SECS
        } else {
            COMMIT_TIMEOUT_SECS
        };

        let execute = move || -> Result<GitCommandOutput, BranchSwitchError> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| BranchSwitchError {
                    code: BranchSwitchErrorCode::SwitchFailed,
                    message: format!("Failed to initialize git runner runtime: {error}"),
                })?;
            let refs: Vec<&OsStr> = os_args_owned(&owned_args);
            let raw = runtime
                .block_on(run_host_command_raw_stdout(
                    &git_bin,
                    &cwd_buf,
                    &refs,
                    read_only,
                    timeout_secs,
                    stdin_owned.as_deref(),
                    &[],
                    &redactor,
                ))
                .map_err(|error| BranchSwitchError {
                    code: BranchSwitchErrorCode::SwitchFailed,
                    message: error.to_string(),
                })?;
            Ok(GitCommandOutput {
                status_code: raw.status_code,
                success: raw.success,
                stdout: raw.stdout,
                stderr: raw.stderr.into_bytes(),
            })
        };

        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::spawn(execute)
                .join()
                .map_err(|_| BranchSwitchError {
                    code: BranchSwitchErrorCode::SwitchFailed,
                    message: "Git runner worker thread panicked.".to_owned(),
                })?
        } else {
            execute()
        }
    }
}
