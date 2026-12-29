//! What each agent read of the Sky, for the `Observatory` screen (`R17`): the Constellations the
//! searches of its session answered with, in the order they came.
//!
//! Read-only. The host keeps what the CLI said about each call, so a session whose content was
//! withheld, or a CLI that does not say what a tool answered, has nothing to show here. That is
//! an absence of a record, never a claim that the agent read nothing.

use std::collections::{HashMap, HashSet};

use ikore_terminal::{EventDetailV1, ToolKind};
use rusqlite::params;
use serde::Serialize;

use super::logs_reading::{READABLE_PAYLOAD, ms, read_sessions, settle};
use super::{LogRun, LogsQuery, PersistenceService, PersistenceServiceError as Error, RunHistory};

/// One Constellation a search answered with, the first time the session saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkyMark {
    pub constellation_id: String,
    /// The Stars of it the session was given, in the order they came.
    pub stars: Vec<String>,
    pub at_ms: i64,
}

/// One session of an agent that read the Sky.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkyReader {
    pub run: LogRun,
    /// The oldest first.
    pub marks: Vec<SkyMark>,
    /// When it last did anything the host kept, to tell a read that goes on from a past one.
    pub last_step_ms: i64,
}

/// Whether a call is a read of the Sky: each CLI writes the name of the tool its own way.
fn reads_the_sky(kind: ToolKind, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let tool = name
        .rsplit(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
        .next()
        .unwrap_or_default();
    let tool = tool.rsplit("__").next().unwrap_or(tool);
    kind == ToolKind::Mcp && name.contains("ikore") && matches!(tool, "search" | "read_star")
}

/// An identifier written right after `key`, whatever the quotes and escapes between them.
fn id_after<'a>(text: &'a str, key: &str, prefix: &str) -> Option<(&'a str, usize)> {
    let start = text.find(key)? + key.len();
    let rest = &text[start..];
    let gap = rest.find(|letter: char| !matches!(letter, '"' | '\\' | ':' | ' '))?;
    let id = &rest[gap..];
    if !id.starts_with(prefix) {
        return None;
    }
    let end = id
        .find(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
        .unwrap_or(id.len());
    Some((&id[..end], start + gap + end))
}

/// The Stars of an answer with the Constellation of each. A Line names Constellations too, and
/// those were not read: only the field of a Star's own Constellation counts.
fn stars_of_answer(text: &str) -> Vec<(String, String)> {
    const KEY: &str = "constellationId";
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(KEY) {
        let (before, here) = rest.split_at(at);
        let Some((note, end)) = id_after(here, KEY, "con_") else {
            rest = &here[KEY.len()..];
            continue;
        };
        let star = before
            .rfind("star_")
            .map(|at| &before[at..])
            .map(|star| {
                let end = star
                    .find(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
                    .unwrap_or(star.len());
                star[..end].to_owned()
            })
            .unwrap_or_default();
        found.push((note.to_owned(), star));
        rest = &here[end..];
    }
    found
}

impl PersistenceService {
    /// The sessions going on at `query.since` or later that read the Sky, the newest first.
    pub fn sky_reading(
        &self,
        project_id: &str,
        query: &LogsQuery,
    ) -> Result<Vec<SkyReader>, Error> {
        let history = self.pulse_history(project_id, &query.since, query.most_runs)?;
        let executions: HashMap<&str, &RunHistory> = history
            .runs
            .iter()
            .map(|run| (run.id.as_str(), run))
            .collect();
        let db = self.connection()?;
        let limit = i64::try_from(query.most_runs).unwrap_or(i64::MAX);
        let (mut runs, _) = read_sessions(&db, project_id, &query.since, limit, &executions, None)?;
        for run in &mut runs {
            let history = run
                .execution_id
                .as_deref()
                .and_then(|id| executions.get(id))
                .copied();
            settle(run, history);
        }

        // Only the sessions that called an MCP tool may have read the Sky, and of those only the
        // calls and their answers are opened: the rest of two weeks stays closed.
        let mut last: HashMap<String, i64> = HashMap::new();
        let mut statement = db.prepare(
            "SELECT e.run_id, MAX(e.occurred_at) AS occurred_at
               FROM execution_timeline_events e
              WHERE e.project_id = ?1 AND e.occurred_at >= ?2
              GROUP BY e.run_id
             HAVING MAX(e.event_kind = 'sky_mcp') = 1",
        )?;
        let mut rows = statement.query(params![project_id, query.since])?;
        while let Some(row) = rows.next()? {
            let at: String = row.get("occurred_at")?;
            last.insert(row.get("run_id")?, ms(&at).unwrap_or_default());
        }
        if last.is_empty() {
            return Ok(Vec::new());
        }

        let mut calls: HashSet<(String, u32)> = HashSet::new();
        let mut marks: HashMap<String, Vec<SkyMark>> = HashMap::new();
        let mut statement = db.prepare(&format!(
            "SELECT e.run_id, e.occurred_at,
                    json_extract({READABLE_PAYLOAD}, '$.detail') AS detail,
                    json_extract({READABLE_PAYLOAD}, '$.content') AS content
               FROM execution_timeline_events e
              WHERE e.project_id = ?1 AND e.occurred_at >= ?2
                AND e.event_kind IN ('sky_mcp', 'tool_result')
                AND e.run_id IN (
                    SELECT run_id FROM execution_timeline_events
                     WHERE project_id = ?1 AND occurred_at >= ?2 AND event_kind = 'sky_mcp')
              ORDER BY e.id ASC"
        ))?;
        let mut rows = statement.query(params![project_id, query.since])?;
        while let Some(row) = rows.next()? {
            let run: String = row.get("run_id")?;
            let at: String = row.get("occurred_at")?;
            let at_ms = ms(&at).unwrap_or_default();
            let detail: Option<String> = row.get("detail")?;
            let Some(detail) =
                detail.and_then(|detail| serde_json::from_str::<EventDetailV1>(&detail).ok())
            else {
                continue;
            };
            match detail {
                EventDetailV1::ActionCall {
                    ordinal,
                    kind,
                    name,
                    ..
                } if reads_the_sky(kind, &name) => {
                    calls.insert((run, ordinal));
                }
                EventDetailV1::ActionResult { ordinal, .. }
                    if calls.contains(&(run.clone(), ordinal)) =>
                {
                    let content: Option<String> = row.get("content")?;
                    let known = marks.entry(run).or_default();
                    for (note, star) in stars_of_answer(content.as_deref().unwrap_or_default()) {
                        let place = known.iter().position(|mark| mark.constellation_id == note);
                        let mark = match place {
                            Some(place) => &mut known[place],
                            None => {
                                known.push(SkyMark {
                                    constellation_id: note,
                                    stars: Vec::new(),
                                    at_ms,
                                });
                                let last = known.len() - 1;
                                &mut known[last]
                            }
                        };
                        if !star.is_empty() && !mark.stars.contains(&star) {
                            mark.stars.push(star);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut readers: Vec<SkyReader> = runs
            .into_iter()
            .filter_map(|run| {
                let marks = marks.remove(&run.id).filter(|marks| !marks.is_empty())?;
                Some(SkyReader {
                    last_step_ms: last.get(&run.id).copied().unwrap_or(run.start_ms),
                    run,
                    marks,
                })
            })
            .collect();
        readers.sort_by(|a, b| {
            b.run
                .start_ms
                .cmp(&a.run.start_ms)
                .then_with(|| b.run.id.cmp(&a.run.id))
        });
        Ok(readers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_is_known_however_the_cli_writes_its_name() {
        for name in ["mcp__ikore__search", "ikore.search", "ikore/read_star"] {
            assert!(reads_the_sky(ToolKind::Mcp, name), "{name}");
        }
        for name in ["mcp__ikore__propose_stars", "mcp__github__search", "Grep"] {
            assert!(!reads_the_sky(ToolKind::Mcp, name), "{name}");
        }
        assert!(!reads_the_sky(ToolKind::Search, "ikore search"));
    }

    #[test]
    fn an_answer_names_the_stars_it_gave_and_not_the_ends_of_their_lines() {
        let plain = r#"{"results":[{"stars":[
            {"id":"star_A1","constellationId":"con_A","lines":[{"type":"link","target":"con_Z"}]},
            {"id":"star_B1","constellationId":"con_B","lines":[]}]}]}"#;
        let known = [("con_A", "star_A1"), ("con_B", "star_B1")]
            .map(|(note, star)| (note.to_owned(), star.to_owned()));
        assert_eq!(stars_of_answer(plain), known);
        // Some CLIs keep the answer as text inside their own JSON, and the host may cut it.
        let nested = plain.replace('"', "\\\"");
        assert_eq!(stars_of_answer(&nested), known);
        assert_eq!(stars_of_answer(&plain[..plain.len() / 2]), known[..1]);
        assert!(stars_of_answer("constellationId").is_empty());
        assert!(stars_of_answer("The Sky has no Star for this.").is_empty());
    }
}
