//! Project-level CLI account selection (`I27`, `N107`, `F28-Q18`).
//!
//! Rules enforced here:
//! - The **primary** account uses the developer's existing real login with ZERO redirection of
//!   `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`,
//!   `GEMINI_CLI_HOME`, or `XDG_DATA_HOME` (`F28-Q18`).
//! - **Extra** accounts (`N107`) live under `<data_dir>/cli-accounts/<account-id>/<cli>` and are
//!   selected explicitly per project (never embedded in shared pipeline files).
//! - Ikore **never** rotates between accounts automatically. Switching accounts is strictly a
//!   human-triggered action (`"Switch to account X"`).

use std::path::PathBuf;

use ikore_terminal::CliBackend;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Sentinel identifier for the developer's primary real CLI login (`F28-Q18`).
pub const PRIMARY_ACCOUNT_ID: &str = "primary";

/// Mandatory terms-of-service warning shown whenever extra accounts are configured (`I27`, `N107`).
pub const EXTRA_ACCOUNTS_TOS_NOTICE: &str = "Some providers prohibit rotating between multiple accounts to bypass plan quota limits. Review each provider's terms before configuring extra accounts.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAccountRecord {
    pub id: String,
    pub backend: CliBackend,
    pub label: String,
    pub is_primary: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedProjectAccount {
    pub account_id: String,
    pub label: String,
    pub is_primary: bool,
    /// `None` for the primary account (`F28-Q18`: real login, zero redirected env vars).
    /// `Some(<data_dir>/cli-accounts/<id>/<cli>)` for extra accounts (`N107`).
    pub config_dir: Option<PathBuf>,
    /// Copy-pasteable login command for Nathan to authenticate an extra account manually.
    pub login_command: Option<String>,
}

/// Human-only action option offered in a quota alert (`I27`, `N107`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchAccountOption {
    pub account_id: String,
    pub label: String,
    pub display_text: String,
}

/// Generates the copy-pasteable manual login command for an extra CLI account.
/// Ikore never executes login flows automatically.
#[must_use]
pub fn format_extra_account_login_command(
    backend: CliBackend,
    config_dir: &std::path::Path,
) -> String {
    let dir = config_dir.display();
    match backend {
        CliBackend::Claude => format!(r#"$env:CLAUDE_CONFIG_DIR = "{dir}"; claude login"#),
        CliBackend::Codex => format!(r#"$env:CODEX_HOME = "{dir}"; codex login"#),
        CliBackend::Gemini => format!(r#"$env:GEMINI_CLI_HOME = "{dir}"; gemini"#),
        CliBackend::Opencode => format!(r#"$env:XDG_DATA_HOME = "{dir}"; opencode auth login"#),
        CliBackend::Antigravity => format!(r#"agy --gemini_dir "{dir}" login"#),
        CliBackend::Custom => {
            format!(r#"# Sign in using your custom CLI with profile directory "{dir}""#)
        }
    }
}

fn backend_subdir(backend: CliBackend) -> &'static str {
    backend.as_str()
}

impl PersistenceService {
    /// Registers a named extra CLI account (`N107`). Never performs sign-in itself.
    pub fn register_extra_cli_account(
        &self,
        backend: CliBackend,
        label: &str,
    ) -> Result<CliAccountRecord, Error> {
        let label = label.trim();
        if label.is_empty() || label.len() > 64 {
            return Err(Error::Validation(
                "Account label must be between 1 and 64 characters.".into(),
            ));
        }
        if label.eq_ignore_ascii_case("primary") {
            return Err(Error::Validation(
                "Account label 'primary' is reserved for the developer's main login.".into(),
            ));
        }
        let id = Uuid::new_v4().to_string();
        let now = self.clock.now().to_rfc3339();
        let db = self.connection()?;
        db.execute(
            "INSERT INTO cli_accounts(id, backend, label, is_primary, created_at, updated_at)
             VALUES(?1, ?2, ?3, 0, ?4, ?4)",
            params![id, backend.as_str(), label, now],
        )?;
        Ok(CliAccountRecord {
            id,
            backend,
            label: label.to_owned(),
            is_primary: false,
            created_at: now,
        })
    }

    /// Lists available accounts for one backend or all metered backends (primary first).
    pub fn list_cli_accounts(
        &self,
        backend: Option<CliBackend>,
    ) -> Result<Vec<CliAccountRecord>, Error> {
        let db = self.connection()?;
        let mut records = Vec::new();
        let backends: Vec<CliBackend> = match backend {
            Some(single) => vec![single],
            None => vec![
                CliBackend::Claude,
                CliBackend::Codex,
                CliBackend::Gemini,
                CliBackend::Opencode,
                CliBackend::Antigravity,
            ],
        };
        for b in &backends {
            records.push(CliAccountRecord {
                id: PRIMARY_ACCOUNT_ID.to_owned(),
                backend: *b,
                label: "Primary".to_owned(),
                is_primary: true,
                created_at: String::new(),
            });
        }
        let mut stmt = if backend.is_some() {
            db.prepare(
                "SELECT id, backend, label, is_primary, created_at
                 FROM cli_accounts
                 WHERE backend=?1 AND is_primary=0
                 ORDER BY label ASC, created_at ASC",
            )?
        } else {
            db.prepare(
                "SELECT id, backend, label, is_primary, created_at
                 FROM cli_accounts
                 WHERE is_primary=0
                 ORDER BY backend ASC, label ASC, created_at ASC",
            )?
        };
        let rows = if let Some(b) = backend {
            stmt.query_map([b.as_str()], map_account_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map([], map_account_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        records.extend(rows);
        Ok(records)
    }

    /// Assigns the CLI account used by `project_id` for `backend` (`N107`, `I27`).
    ///
    /// Passing `None` or `Some("primary")` selects the developer's primary login (`F28-Q18`).
    /// Updates both `project_cli_accounts` and the `TerminalRepository` selection (`select_cli_account`)
    /// so CLI process launches immediately resolve the chosen account profile.
    pub fn set_project_cli_account(
        &self,
        project_id: &str,
        backend: CliBackend,
        account_id: Option<&str>,
    ) -> Result<(), Error> {
        let normalized = account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != PRIMARY_ACCOUNT_ID);
        let parsed_uuid = if let Some(id) = normalized {
            let uuid = Uuid::parse_str(id)
                .map_err(|_| Error::Validation(format!("Invalid extra CLI account id: {id}")))?;
            let db = self.connection()?;
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM cli_accounts WHERE id=?1 AND backend=?2)",
                    params![id, backend.as_str()],
                    |row| row.get(0),
                )
                .unwrap_or(false);
            if !exists {
                return Err(Error::NotFound(format!(
                    "Extra CLI account {id} is not registered for {}.",
                    backend.label()
                )));
            }
            Some(uuid)
        } else {
            None
        };

        let now = self.clock.now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        match normalized {
            Some(id) => {
                tx.execute(
                    "INSERT INTO project_cli_accounts(project_id, backend, account_id, updated_at)
                     VALUES(?1, ?2, ?3, ?4)
                     ON CONFLICT(project_id, backend) DO UPDATE
                       SET account_id=excluded.account_id, updated_at=excluded.updated_at",
                    params![project_id, backend.as_str(), id, now],
                )?;
            }
            None => {
                tx.execute(
                    "DELETE FROM project_cli_accounts WHERE project_id=?1 AND backend=?2",
                    params![project_id, backend.as_str()],
                )?;
            }
        }
        tx.commit()?;

        // Production caller wiring for 1B's `select_cli_account` + project-scoped selection.
        if let Some(terminals) = self
            .terminal_service
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            let _ =
                terminals
                    .repository()
                    .select_project_cli_account(project_id, backend, parsed_uuid);
            let _ = terminals
                .repository()
                .select_cli_account(backend, parsed_uuid);
        } else {
            // Keep runtime_settings aligned even before TerminalService is attached.
            let db = self.connection()?;
            db.execute(
                "INSERT INTO runtime_settings(key, value, updated_at) VALUES(?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                params![
                    format!("cli.account.project.{project_id}.{}", backend.as_str()),
                    parsed_uuid.map(|u| u.to_string()).unwrap_or_default(),
                    now,
                ],
            )?;
        }
        Ok(())
    }

    /// The name of the extra account a project uses with `backend`, `None` for the primary one.
    ///
    /// Only reads: [`Self::resolve_project_cli_account`] also makes the account the active one, and
    /// a screen that merely shows a number must not do that (F28 4F).
    pub fn project_extra_account_name(
        &self,
        project_id: &str,
        backend: CliBackend,
    ) -> Result<Option<String>, Error> {
        Ok(self
            .connection()?
            .query_row(
                "SELECT p.account_id, COALESCE(a.label, p.account_id)
                 FROM project_cli_accounts p
                 LEFT JOIN cli_accounts a ON a.id = p.account_id
                 WHERE p.project_id=?1 AND p.backend=?2",
                params![project_id, backend.as_str()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .filter(|(id, _)| !id.trim().is_empty() && id != PRIMARY_ACCOUNT_ID)
            .map(|(_, label)| label))
    }

    /// Resolves the active account and config directory for `(project_id, backend)` (`I27`, `F28-Q18`).
    ///
    /// Also synchronizes the active route selection into `TerminalRepository::select_cli_account`
    /// when a terminal service is attached so execution launches use the project's chosen account.
    pub fn resolve_project_cli_account(
        &self,
        project_id: &str,
        backend: CliBackend,
    ) -> Result<ResolvedProjectAccount, Error> {
        let db = self.connection()?;
        let row: Option<(String, String)> = db
            .query_row(
                "SELECT p.account_id, COALESCE(a.label, p.account_id)
                 FROM project_cli_accounts p
                 LEFT JOIN cli_accounts a ON a.id = p.account_id
                 WHERE p.project_id=?1 AND p.backend=?2",
                params![project_id, backend.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((account_id, label))
                if !account_id.trim().is_empty() && account_id != PRIMARY_ACCOUNT_ID =>
            {
                let data_root = self
                    .db_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."));
                let config_dir = data_root
                    .join("cli-accounts")
                    .join(&account_id)
                    .join(backend_subdir(backend));
                let login_command = format_extra_account_login_command(backend, &config_dir);
                if let Some(terminals) = self
                    .terminal_service
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                    && let Ok(uuid) = Uuid::parse_str(&account_id)
                {
                    let _ = terminals.repository().select_project_cli_account(
                        project_id,
                        backend,
                        Some(uuid),
                    );
                    let _ = terminals
                        .repository()
                        .select_cli_account(backend, Some(uuid));
                }
                Ok(ResolvedProjectAccount {
                    account_id,
                    label,
                    is_primary: false,
                    config_dir: Some(config_dir),
                    login_command: Some(login_command),
                })
            }
            _ => Ok(ResolvedProjectAccount {
                account_id: PRIMARY_ACCOUNT_ID.to_owned(),
                label: "Primary".to_owned(),
                is_primary: true,
                config_dir: None,
                login_command: None,
            }),
        }
    }

    /// Returns the manual login command for an already-registered extra account (`I27`).
    pub fn login_command_for_extra_account(
        &self,
        backend: CliBackend,
        account_id: &str,
    ) -> Result<String, Error> {
        let db = self.connection()?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM cli_accounts WHERE id=?1 AND backend=?2 AND is_primary=0)",
            params![account_id, backend.as_str()],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::NotFound(format!(
                "Extra account {account_id} not found for {}.",
                backend.label()
            )));
        }
        let data_root = self
            .db_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let config_dir = data_root
            .join("cli-accounts")
            .join(account_id)
            .join(backend_subdir(backend));
        Ok(format_extra_account_login_command(backend, &config_dir))
    }

    /// Persists the list of extra account IDs explicitly permitted for `(project_id, backend)`
    /// (`I27`, `N107`, `G3`). Used to gate human-only `"Switch to account X"` options in quota
    /// alerts; defaults to empty (no account switching offered). Write UI owner: `4E`.
    pub fn set_project_permitted_cli_accounts(
        &self,
        project_id: &str,
        backend: CliBackend,
        account_ids: &[String],
    ) -> Result<(), Error> {
        let key = format!(
            "project.permitted_cli_accounts.{project_id}.{}",
            backend.as_str()
        );
        let cleaned: Vec<String> = account_ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();
        let value = serde_json::to_string(&cleaned).map_err(|e| Error::Runtime(e.to_string()))?;
        let now = self.clock.now().to_rfc3339();
        let db = self.connection()?;
        db.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![key, value, now],
        )?;
        self.clear_all_quota_alerts();
        Ok(())
    }

    /// Reads the account IDs explicitly permitted for `(project_id, backend)` (`I27`, `N107`).
    pub fn project_permitted_cli_accounts(
        &self,
        project_id: &str,
        backend: CliBackend,
    ) -> Result<Vec<String>, Error> {
        let key = format!(
            "project.permitted_cli_accounts.{project_id}.{}",
            backend.as_str()
        );
        let db = self.connection()?;
        let raw = Self::read_runtime_setting(&db, &key)?;
        Ok(raw
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default())
    }

    /// Lists human-only `"Switch to account X"` options for a quota alert (`I27`, `N107`).
    ///
    /// Only accounts explicitly permitted by the project are returned; if the project allows only
    /// one account for `backend`, returns an empty list. Never performs an automatic switch.
    pub fn list_project_permitted_switch_accounts(
        &self,
        project_id: &str,
        backend: CliBackend,
        current_account_id: &str,
        permitted_account_ids: Option<&[String]>,
    ) -> Result<Vec<SwitchAccountOption>, Error> {
        let all = self.list_cli_accounts(Some(backend))?;
        let stored_permitted;
        let permitted: &[String] = match permitted_account_ids {
            Some(explicit) => explicit,
            None => {
                stored_permitted = self.project_permitted_cli_accounts(project_id, backend)?;
                if stored_permitted.is_empty() {
                    return Ok(Vec::new());
                }
                &stored_permitted
            }
        };
        Ok(all
            .into_iter()
            .filter(|account| {
                account.id != current_account_id
                    && permitted.iter().any(|allowed| allowed == &account.id)
            })
            .map(|account| SwitchAccountOption {
                display_text: format!("Switch to account {}", account.label),
                account_id: account.id,
                label: account.label,
            })
            .collect())
    }
}

fn map_account_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CliAccountRecord> {
    let backend_raw: String = row.get(1)?;
    let backend = CliBackend::parse(&backend_raw).unwrap_or(CliBackend::Custom);
    Ok(CliAccountRecord {
        id: row.get(0)?,
        backend,
        label: row.get(2)?,
        is_primary: row.get::<_, i64>(3)? != 0,
        created_at: row.get(4)?,
    })
}
