//! Deterministic model-less execution summaries (`I50`, `N133`), Companion shared-quota
//! warnings (`I50`), and deterministic Logs failure-pattern aggregation (`N207`).
//!
//! Read-only host services ready for UI/Companion integration in `4D2`, `4D3`, and `4E`.
//! Never invokes an LLM and never reads wall-clock time directly.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use ikore_terminal::CliBackend;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::timeline::TimelineEventKind;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// High-level deterministic state of an execution (`I50`, `N133`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeterministicExecutionState {
    WaitingQuota,
    StoppedWithError,
    Running,
    Completed,
    Unknown,
}

/// Model-less summary synthesized purely from persisted host tables (`I50`, `N133`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionDeterministicSummary {
    pub execution_id: String,
    pub state: DeterministicExecutionState,
    pub stop_reason: Option<String>,
    pub stopped_at: Option<String>,
    pub resumes_at: Option<String>,
    pub held_files: Vec<String>,
    pub held_file_count: usize,
    pub last_agent_id: Option<String>,
    pub last_agent_label: Option<String>,
    /// Compact single-line English summary shown in the sidebar and read cheaply by Companion
    /// (e.g. `"Stopped at 10:03 by quota; resumes at 15:00; holds 4 files"`).
    pub summary_line: String,
}

/// Allowed alternative connection suggested when Companion shares an exhausted quota bucket (`I50`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAlternativeConnection {
    pub backend: CliBackend,
    pub model: String,
    pub account_id: String,
    pub account_label: String,
}

/// Warning emitted when Companion shares an exhausted quota bucket (`I50`, `N133`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionQuotaWarning {
    pub exhausted_backend: CliBackend,
    pub exhausted_account_id: String,
    pub exhausted_account_label: String,
    pub alternatives: Vec<CompanionAlternativeConnection>,
    pub message: String,
}

/// Grouped failure/problem pattern card for the Logs explorer (`N207`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailurePatternCard {
    pub signature: String,
    pub event_kind: TimelineEventKind,
    pub severity_rank: u8,
    pub title: String,
    pub occurrence_count: usize,
    pub affected_runs: Vec<String>,
    pub affected_agents: Vec<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub sample_summary: String,
}

/// Formats an RFC3339 timestamp into short `HH:MM` UTC clock time for compact summaries.
#[must_use]
pub fn format_short_hhmm(iso: &str) -> String {
    DateTime::parse_from_rfc3339(iso)
        .map(|dt| dt.with_timezone(&Utc).format("%H:%M").to_string())
        .unwrap_or_else(|_| iso.to_owned())
}

/// Normalizes volatile numbers, hex hashes, and timestamps so repeated occurrences of the
/// same error or failing test group into one deterministic pattern fingerprint (`N207`).
#[must_use]
pub fn normalize_failure_signature(kind: TimelineEventKind, raw_summary: &str) -> String {
    let mut normalized = String::with_capacity(raw_summary.len() + 24);
    normalized.push_str(kind.as_str());
    normalized.push(':');

    let mut prev_space = true;
    for token in raw_summary.split_whitespace() {
        let cleaned = normalize_token(token);
        if cleaned.is_empty() {
            continue;
        }
        if !prev_space {
            normalized.push(' ');
        }
        normalized.push_str(&cleaned);
        prev_space = false;
        if normalized.len() >= 180 {
            break;
        }
    }
    normalized
}

fn normalize_token(token: &str) -> String {
    let trimmed = token.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
    if trimmed.is_empty() {
        return String::new();
    }
    // RFC3339 timestamps or HH:MM(:SS)
    if trimmed.contains('T')
        && trimmed.contains(':')
        && DateTime::parse_from_rfc3339(trimmed).is_ok()
    {
        return "<time>".to_owned();
    }
    if trimmed.len() >= 4
        && trimmed.len() <= 8
        && trimmed.contains(':')
        && trimmed.chars().all(|c| c.is_ascii_digit() || c == ':')
    {
        return "<time>".to_owned();
    }
    // Pure integers (line numbers, durations, pids)
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return "<n>".to_owned();
    }
    // Long hex digests / UUIDs
    if trimmed.len() >= 8
        && trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && trimmed.chars().any(|c| c.is_ascii_digit())
    {
        return "<id>".to_owned();
    }
    // Preserve code/test names cleanly in lowercase
    trimmed.to_ascii_lowercase()
}

fn format_held_files_clause(count: usize) -> String {
    match count {
        0 => "holds 0 files".to_owned(),
        1 => "holds 1 file".to_owned(),
        n => format!("holds {n} files"),
    }
}

fn problem_severity_rank(kind: TimelineEventKind) -> Option<u8> {
    match kind {
        TimelineEventKind::Error => Some(0),
        TimelineEventKind::PermissionRefusal => Some(1),
        TimelineEventKind::QuotaWait => Some(2),
        TimelineEventKind::Warning | TimelineEventKind::Compaction => Some(3),
        _ => None,
    }
}

impl PersistenceService {
    /// Generates a deterministic, model-less execution summary from persisted host state
    /// (`I50`, `N133`).
    ///
    /// Reads `quota_wait_states`, `write_owners` (held file locks), and
    /// `execution_timeline_events` without invoking any model.
    pub fn summarize_execution_deterministic(
        &self,
        execution_id: &str,
    ) -> Result<ExecutionDeterministicSummary, Error> {
        let db = self.connection()?;

        // 1. Held files from mediated write ownership (`N35`, `V88`).
        let mut held_stmt =
            db.prepare("SELECT path FROM write_owners WHERE execution = ?1 ORDER BY path ASC")?;
        let held_files: Vec<String> = held_stmt
            .query_map([execution_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(held_stmt);
        let held_file_count = held_files.len();

        // 2. Active quota wait state (`I25`, `V92`).
        let quota_wait: Option<(String, Option<String>, String)> = db
            .query_row(
                "SELECT status, waiting_quota_until, updated_at
                 FROM quota_wait_states
                 WHERE execution_id = ?1",
                [execution_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        // 3. Latest timeline events for this execution.
        let events = self.list_timeline_events_for_execution(execution_id)?;
        let last_event = events.last();
        let last_agent_id = last_event.map(|ev| ev.agent_id.as_str().to_owned());
        let last_agent_label = last_event.map(|ev| ev.display_agent_label.clone());

        let holds_clause = format_held_files_clause(held_file_count);

        if let Some((status, until, updated_at)) = quota_wait
            && (status == "waiting" || status == "needs_developer")
        {
            let stopped_at = events
                .iter()
                .rfind(|ev| ev.kind == TimelineEventKind::QuotaWait)
                .map(|ev| ev.occurred_at.clone())
                .unwrap_or(updated_at);
            let stopped_hhmm = format_short_hhmm(&stopped_at);
            let resume_clause = match until.as_deref() {
                Some(ts) => format!("resumes at {}", format_short_hhmm(ts)),
                None => "reset time unknown".to_owned(),
            };
            let summary_line =
                format!("Stopped at {stopped_hhmm} by quota; {resume_clause}; {holds_clause}");
            return Ok(ExecutionDeterministicSummary {
                execution_id: execution_id.to_owned(),
                state: DeterministicExecutionState::WaitingQuota,
                stop_reason: Some("quota".to_owned()),
                stopped_at: Some(stopped_at),
                resumes_at: until,
                held_files,
                held_file_count,
                last_agent_id,
                last_agent_label,
                summary_line,
            });
        }

        if let Some(last_err) = events
            .iter()
            .rfind(|ev| ev.kind == TimelineEventKind::Error)
            && !events
                .iter()
                .any(|ev| ev.id > last_err.id && ev.kind == TimelineEventKind::Completed)
        {
            let stopped_hhmm = format_short_hhmm(&last_err.occurred_at);
            let summary_line = format!(
                "Stopped at {stopped_hhmm} by error ({}); {holds_clause}",
                last_err.summary
            );
            return Ok(ExecutionDeterministicSummary {
                execution_id: execution_id.to_owned(),
                state: DeterministicExecutionState::StoppedWithError,
                stop_reason: Some(last_err.summary.clone()),
                stopped_at: Some(last_err.occurred_at.clone()),
                resumes_at: None,
                held_files,
                held_file_count,
                last_agent_id,
                last_agent_label,
                summary_line,
            });
        }

        if let Some(completed) = events
            .iter()
            .rfind(|ev| ev.kind == TimelineEventKind::Completed)
        {
            let done_hhmm = format_short_hhmm(&completed.occurred_at);
            let summary_line = format!("Completed at {done_hhmm}; {holds_clause}");
            return Ok(ExecutionDeterministicSummary {
                execution_id: execution_id.to_owned(),
                state: DeterministicExecutionState::Completed,
                stop_reason: None,
                stopped_at: Some(completed.occurred_at.clone()),
                resumes_at: None,
                held_files,
                held_file_count,
                last_agent_id,
                last_agent_label,
                summary_line,
            });
        }

        if let Some(last) = last_event {
            let active_label = last.display_agent_label.as_str();
            let summary_line = format!("Running ({active_label}); {holds_clause}");
            return Ok(ExecutionDeterministicSummary {
                execution_id: execution_id.to_owned(),
                state: DeterministicExecutionState::Running,
                stop_reason: None,
                stopped_at: None,
                resumes_at: None,
                held_files,
                held_file_count,
                last_agent_id,
                last_agent_label,
                summary_line,
            });
        }

        Ok(ExecutionDeterministicSummary {
            execution_id: execution_id.to_owned(),
            state: DeterministicExecutionState::Unknown,
            stop_reason: None,
            stopped_at: None,
            resumes_at: None,
            held_files,
            held_file_count,
            last_agent_id: None,
            last_agent_label: None,
            summary_line: format!("No recorded events; {holds_clause}"),
        })
    }

    /// Checks whether Companion shares an exhausted `(backend, account_id)` quota bucket and, if
    /// so, returns an English warning suggesting allowed alternative connections (`I50`, `N133`).
    pub fn check_companion_quota_overlap(
        &self,
        project_id: &str,
        companion_backend: CliBackend,
        companion_account_id: &str,
        exhausted_backend: CliBackend,
        exhausted_account_id: &str,
    ) -> Result<Option<CompanionQuotaWarning>, Error> {
        if companion_backend != exhausted_backend || companion_account_id != exhausted_account_id {
            return Ok(None);
        }

        let exhausted_account = self.resolve_project_cli_account(project_id, exhausted_backend)?;
        let exhausted_label = if exhausted_account.account_id == exhausted_account_id {
            exhausted_account.label
        } else {
            exhausted_account_id.to_owned()
        };

        let allowed_models = self.list_project_allowed_models(project_id)?;
        let mut alternatives = Vec::new();
        for (backend, model) in allowed_models {
            let acct = self.resolve_project_cli_account(project_id, backend)?;
            if backend == exhausted_backend && acct.account_id == exhausted_account_id {
                continue;
            }
            alternatives.push(CompanionAlternativeConnection {
                backend,
                model,
                account_id: acct.account_id,
                account_label: acct.label,
            });
        }

        let message = if let Some(first) = alternatives.first() {
            format!(
                "Companion shares the exhausted {} ({exhausted_label}) quota. Switch Companion to an allowed connection such as {} ({}, {}).",
                exhausted_backend.label(),
                first.backend.label(),
                first.model,
                first.account_label
            )
        } else {
            format!(
                "Companion shares the exhausted {} ({exhausted_label}) quota. No other allowed connection is configured for this project.",
                exhausted_backend.label()
            )
        };

        Ok(Some(CompanionQuotaWarning {
            exhausted_backend,
            exhausted_account_id: exhausted_account_id.to_owned(),
            exhausted_account_label: exhausted_label,
            alternatives,
            message,
        }))
    }

    /// Deterministically groups repeated error, refusal, quota, and warning events across runs
    /// into Logs explorer pattern cards (`N207`).
    pub fn aggregate_failure_patterns(
        &self,
        project_id: &str,
        min_occurrences: usize,
    ) -> Result<Vec<FailurePatternCard>, Error> {
        let min_occ = min_occurrences.max(1);
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT e.event_kind, e.run_id, e.agent_label_at_event, i.current_label,
                    e.occurred_at, e.summary
             FROM execution_timeline_events e
             LEFT JOIN agent_identities i ON i.agent_id = e.agent_id
             WHERE e.project_id = ?1
               AND e.event_kind IN ('error', 'permission_refusal', 'quota_wait', 'warning', 'compaction')
             ORDER BY e.id ASC",
        )?;

        struct Accum {
            kind: TimelineEventKind,
            severity_rank: u8,
            count: usize,
            runs: BTreeSet<String>,
            agents: BTreeSet<String>,
            first_seen_at: String,
            last_seen_at: String,
            sample_summary: String,
        }

        let mut groups: BTreeMap<String, Accum> = BTreeMap::new();
        for row in stmt.query_map(params![project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })? {
            let (kind_raw, run_id, label_at_event, current_label, occurred_at, summary) = row?;
            let Some(kind) = TimelineEventKind::parse(&kind_raw) else {
                continue;
            };
            let Some(severity_rank) = problem_severity_rank(kind) else {
                continue;
            };
            let signature = normalize_failure_signature(kind, &summary);
            let agent_display = current_label.unwrap_or(label_at_event);
            let entry = groups.entry(signature).or_insert_with(|| Accum {
                kind,
                severity_rank,
                count: 0,
                runs: BTreeSet::new(),
                agents: BTreeSet::new(),
                first_seen_at: occurred_at.clone(),
                last_seen_at: occurred_at.clone(),
                sample_summary: summary.clone(),
            });
            entry.count += 1;
            entry.runs.insert(run_id);
            entry.agents.insert(agent_display);
            entry.last_seen_at = occurred_at;
        }

        let mut cards: Vec<FailurePatternCard> = groups
            .into_iter()
            .filter(|(_, acc)| acc.count >= min_occ)
            .map(|(signature, acc)| {
                let run_word = if acc.runs.len() == 1 { "run" } else { "runs" };
                let title = format!(
                    "{} ({} occurrences across {} {run_word})",
                    acc.sample_summary,
                    acc.count,
                    acc.runs.len()
                );
                FailurePatternCard {
                    signature,
                    event_kind: acc.kind,
                    severity_rank: acc.severity_rank,
                    title,
                    occurrence_count: acc.count,
                    affected_runs: acc.runs.into_iter().collect(),
                    affected_agents: acc.agents.into_iter().collect(),
                    first_seen_at: acc.first_seen_at,
                    last_seen_at: acc.last_seen_at,
                    sample_summary: acc.sample_summary,
                }
            })
            .collect();

        cards.sort_by(|a, b| {
            a.severity_rank
                .cmp(&b.severity_rank)
                .then_with(|| b.occurrence_count.cmp(&a.occurrence_count))
                .then_with(|| a.signature.cmp(&b.signature))
        });

        Ok(cards)
    }
}
