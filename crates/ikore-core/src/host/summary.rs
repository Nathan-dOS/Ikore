//! Typed 1-line agent summary artifact (`I34`, `N114`).
//!
//! Each agent may optionally emit a structured 1-line summary `(action, where, nextStep)`.
//! Out-of-format output is recorded as an `invalid_output` event (ready for the `3B` `N214` loop)
//! and never overwrites the last valid summary or alters execution status.

use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::timeline_redaction::redact_or_omit;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Maximum character count for [`AgentSummaryV1::action`].
pub const MAX_SUMMARY_ACTION_CHARS: usize = 48;
/// Maximum character count for [`AgentSummaryV1::where_target`].
pub const MAX_SUMMARY_WHERE_CHARS: usize = 72;
/// Maximum character count for [`AgentSummaryV1::next_step`].
pub const MAX_SUMMARY_NEXT_STEP_CHARS: usize = 64;
/// Maximum combined character count across `action`, `where`, and `next_step`.
pub const MAX_SUMMARY_TOTAL_CHARS: usize = 160;

/// Typed 1-line agent summary artifact (`I34`, `N114`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSummaryV1 {
    pub action: String,
    #[serde(rename = "where")]
    pub where_target: String,
    pub next_step: String,
}

/// Validation failure for an [`AgentSummaryV1`] payload.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SummaryValidationError {
    #[error("invalid summary JSON: {0}")]
    InvalidJson(String),
    #[error("summary field `{field}` cannot be empty")]
    EmptyField { field: &'static str },
    #[error("summary field `{field}` must stay on a single line")]
    MultiLineField { field: &'static str },
    #[error("summary field `{field}` exceeds maximum length of {max} characters (got {actual})")]
    FieldTooLong {
        field: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("summary total length exceeds maximum of {max} characters (got {actual})")]
    TotalTooLong { max: usize, actual: usize },
}

fn validate_single_line_field(
    field: &'static str,
    raw: &str,
    max: usize,
) -> Result<usize, SummaryValidationError> {
    if raw.contains('\n') || raw.contains('\r') {
        return Err(SummaryValidationError::MultiLineField { field });
    }
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 {
        return Err(SummaryValidationError::EmptyField { field });
    }
    if count > max {
        return Err(SummaryValidationError::FieldTooLong {
            field,
            max,
            actual: count,
        });
    }
    Ok(count)
}

impl AgentSummaryV1 {
    /// Parses and validates a JSON summary payload strictly (`deny_unknown_fields`).
    pub fn parse_json(raw: &str) -> Result<Self, SummaryValidationError> {
        let parsed: Self = serde_json::from_str(raw)
            .map_err(|error| SummaryValidationError::InvalidJson(error.to_string()))?;
        parsed.validate()?;
        Ok(parsed)
    }

    /// Validates single-line format, non-emptiness, per-field caps, and total length cap.
    pub fn validate(&self) -> Result<(), SummaryValidationError> {
        let action_len =
            validate_single_line_field("action", &self.action, MAX_SUMMARY_ACTION_CHARS)?;
        let where_len =
            validate_single_line_field("where", &self.where_target, MAX_SUMMARY_WHERE_CHARS)?;
        let next_len =
            validate_single_line_field("nextStep", &self.next_step, MAX_SUMMARY_NEXT_STEP_CHARS)?;
        let total = action_len + where_len + next_len;
        if total > MAX_SUMMARY_TOTAL_CHARS {
            return Err(SummaryValidationError::TotalTooLong {
                max: MAX_SUMMARY_TOTAL_CHARS,
                actual: total,
            });
        }
        Ok(())
    }

    /// Formats the single-line execution display string (`N114`), e.g.
    /// `"Code · wrote login.rs and auth.rs; next: tests"`.
    #[must_use]
    pub fn format_line(&self, agent_label: &str) -> String {
        format!(
            "{} · {} {}; next: {}",
            agent_label.trim(),
            self.action.trim(),
            self.where_target.trim(),
            self.next_step.trim()
        )
    }
}

/// What stands for the reason of a refused output when the reason quotes it.
const QUOTED_REASON: &str = "invalid summary JSON: the reason quoted the output and was left out";

/// What a summary row keeps: each field redacted as the text it is, and the line built from them.
pub(super) fn kept_summary(
    summary: &AgentSummaryV1,
    agent_label: &str,
) -> (AgentSummaryV1, String) {
    let kept = AgentSummaryV1 {
        action: redact_or_omit(summary.action.trim()),
        where_target: redact_or_omit(summary.where_target.trim()),
        next_step: redact_or_omit(summary.next_step.trim()),
    };
    let line = kept.format_line(&redact_or_omit(agent_label));
    (kept, line)
}

/// The reason an output was refused, as its row keeps it. A value the parser quotes from the
/// output is written escaped (`"API_KEY=\"…\""`), where the redaction cannot find it, so a
/// reason with a quoted value is left out.
pub(super) fn kept_reason(reason: &str) -> String {
    if reason.contains('"') {
        QUOTED_REASON.to_owned()
    } else {
        redact_or_omit(reason)
    }
}

/// Persisted summary (or invalid-output) event on an execution (`V93`, `I34`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSummaryRecord {
    pub id: i64,
    pub execution_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub summary: Option<AgentSummaryV1>,
    pub display_line: String,
    pub valid: bool,
    pub invalid_reason: Option<String>,
    pub created_at: String,
}

/// Result error when persisting an agent summary payload.
#[derive(Debug, Error)]
pub enum SummaryRecordError {
    #[error("invalid summary output: {reason}")]
    InvalidOutput { record_id: i64, reason: String },
    #[error(transparent)]
    Persistence(Box<Error>),
}

impl From<Error> for SummaryRecordError {
    fn from(error: Error) -> Self {
        Self::Persistence(Box::new(error))
    }
}

impl From<rusqlite::Error> for SummaryRecordError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Persistence(Box::new(Error::from(error)))
    }
}

impl PersistenceService {
    /// Validates and records a 1-line summary emitted by an agent (`I34`, `N114`).
    ///
    /// - Valid payloads are stored in `execution_agent_summaries` (`valid = 1`) and surfaced via
    ///   [`Self::last_summary`].
    /// - Out-of-format payloads are recorded as an `invalid_output` event (`valid = 0`) and return
    ///   [`SummaryRecordError::InvalidOutput`].
    /// - Recording a summary NEVER alters execution or pulsation status (`I34`: "status comes only
    ///   from the app").
    /// - The output is judged as the agent wrote it, and kept and returned redacted.
    pub fn record_agent_summary(
        &self,
        execution_id: &str,
        agent_id: &str,
        agent_label: &str,
        raw_json: &str,
    ) -> Result<ExecutionSummaryRecord, SummaryRecordError> {
        let now = Utc::now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match AgentSummaryV1::parse_json(raw_json) {
            Ok(summary) => {
                let (summary, display_line) = kept_summary(&summary, agent_label);
                tx.execute(
                    "INSERT INTO execution_agent_summaries(
                        execution_id, agent_id, agent_label, action, where_target, next_step,
                        display_line, valid, invalid_reason, created_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, NULL, ?8)",
                    params![
                        execution_id,
                        agent_id,
                        agent_label,
                        summary.action,
                        summary.where_target,
                        summary.next_step,
                        display_line,
                        now
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.commit()?;
                Ok(ExecutionSummaryRecord {
                    id,
                    execution_id: execution_id.to_owned(),
                    agent_id: agent_id.to_owned(),
                    agent_label: agent_label.to_owned(),
                    summary: Some(summary),
                    display_line,
                    valid: true,
                    invalid_reason: None,
                    created_at: now,
                })
            }
            Err(validation_err) => {
                let reason = kept_reason(&validation_err.to_string());
                tx.execute(
                    "INSERT INTO execution_agent_summaries(
                        execution_id, agent_id, agent_label, action, where_target, next_step,
                        display_line, valid, invalid_reason, created_at
                     ) VALUES (?1, ?2, ?3, '', '', '', '', 0, ?4, ?5)",
                    params![execution_id, agent_id, agent_label, reason, now],
                )?;
                let record_id = tx.last_insert_rowid();
                tx.commit()?;
                Err(SummaryRecordError::InvalidOutput { record_id, reason })
            }
        }
    }

    /// Returns the most recent valid 1-line summary for `execution_id` (`I34` read model).
    pub fn last_summary(
        &self,
        execution_id: &str,
    ) -> Result<Option<ExecutionSummaryRecord>, Error> {
        let db = self.connection()?;
        let row = db
            .query_row(
                "SELECT id, execution_id, agent_id, agent_label, action, where_target, next_step,
                        display_line, valid, invalid_reason, created_at
                 FROM execution_agent_summaries
                 WHERE execution_id = ?1 AND valid = 1
                 ORDER BY id DESC
                 LIMIT 1",
                [execution_id],
                row_to_summary_record,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists all summary and invalid-output events for `execution_id` in chronological order.
    pub fn list_summary_events(
        &self,
        execution_id: &str,
    ) -> Result<Vec<ExecutionSummaryRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, execution_id, agent_id, agent_label, action, where_target, next_step,
                    display_line, valid, invalid_reason, created_at
             FROM execution_agent_summaries
             WHERE execution_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], row_to_summary_record)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

fn row_to_summary_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExecutionSummaryRecord> {
    let valid = row.get::<_, i32>(8)? != 0;
    let action: String = row.get(4)?;
    let where_target: String = row.get(5)?;
    let next_step: String = row.get(6)?;
    let summary = valid.then_some(AgentSummaryV1 {
        action,
        where_target,
        next_step,
    });
    Ok(ExecutionSummaryRecord {
        id: row.get(0)?,
        execution_id: row.get(1)?,
        agent_id: row.get(2)?,
        agent_label: row.get(3)?,
        summary,
        display_line: row.get(7)?,
        valid,
        invalid_reason: row.get(9)?,
        created_at: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_summary_parses_and_formats_single_line() {
        let raw = r#"{"action":"wrote","where":"login.rs and auth.rs","nextStep":"tests"}"#;
        let parsed = AgentSummaryV1::parse_json(raw).expect("valid summary");
        assert_eq!(
            parsed.format_line("Code"),
            "Code · wrote login.rs and auth.rs; next: tests"
        );
    }

    #[test]
    fn summary_rejects_multiline_empty_unknown_field_and_length_overflow() {
        assert!(matches!(
            AgentSummaryV1::parse_json(
                r#"{"action":"wrote\nmore","where":"login.rs","nextStep":"tests"}"#
            ),
            Err(SummaryValidationError::MultiLineField { field: "action" })
        ));
        assert!(matches!(
            AgentSummaryV1::parse_json(r#"{"action":"   ","where":"login.rs","nextStep":"tests"}"#),
            Err(SummaryValidationError::EmptyField { field: "action" })
        ));
        assert!(matches!(
            AgentSummaryV1::parse_json(
                r#"{"action":"wrote","where":"login.rs","nextStep":"tests","status":"done"}"#
            ),
            Err(SummaryValidationError::InvalidJson(_))
        ));
        let long_action = "a".repeat(MAX_SUMMARY_ACTION_CHARS + 1);
        assert!(matches!(
            AgentSummaryV1::parse_json(&format!(
                r#"{{"action":"{long_action}","where":"login.rs","nextStep":"tests"}}"#
            )),
            Err(SummaryValidationError::FieldTooLong {
                field: "action",
                ..
            })
        ));
        let action_ok = "a".repeat(48);
        let where_ok = "w".repeat(72);
        let next_ok = "n".repeat(64);
        assert!(matches!(
            AgentSummaryV1::parse_json(&format!(
                r#"{{"action":"{action_ok}","where":"{where_ok}","nextStep":"{next_ok}"}}"#
            )),
            Err(SummaryValidationError::TotalTooLong { .. })
        ));
    }
}
