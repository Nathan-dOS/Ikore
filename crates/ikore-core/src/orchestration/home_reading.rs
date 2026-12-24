//! What the Home shows of every project at once (`N234`): what ran, the files each run changed,
//! the branch the project is on and the tokens of each day. A module of `persistence_service`.
//!
//! Read-only: it starts nothing, calls no model and runs no Git process. The sentences, the
//! numbers and the charts are worked out from it by the interface.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::params;
use serde::Serialize;

use super::{PersistenceService, PersistenceServiceError as Error, PulseHistory};

/// Files named for a run. A run that wrote more only says how many.
const FILES_NAMED: usize = 12;

/// The files a run changed, by their path in the project, in the order they were first written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunFiles {
    pub paths: Vec<String>,
    /// All of them, named here or not.
    pub count: usize,
}

/// One project of the Home.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeProject {
    pub id: String,
    pub name: String,
    /// The branch its folder is on now. `None` outside Git.
    pub branch: Option<String>,
    pub history: PulseHistory,
    /// By run: only the runs that ended since the moment asked for and changed something.
    pub files: HashMap<String, RunFiles>,
}

/// The tokens of a project on one day of the developer, by model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsage {
    /// `None` for what belongs to no project.
    pub project_id: Option<String>,
    /// `2026-12-23`.
    pub day: String,
    pub model: String,
    pub input: i64,
    pub output: i64,
    /// At least `input + output`.
    pub total: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeReading {
    pub projects: Vec<HomeProject>,
    pub usage: Vec<DayUsage>,
    /// Projects that could not be read: the screen keeps what it had of them.
    pub unread: Vec<String>,
}

/// Since when, and how much of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeQuery {
    /// Runs that went on at this moment or later (RFC 3339).
    pub runs_since: String,
    /// Changed files are only named for runs that ended after this (milliseconds).
    pub files_since_ms: i64,
    /// The days whose tokens are read, the oldest first: `2026-12-23` and when it began for the
    /// developer (RFC 3339). A day ends where the next one begins, also when the clocks change.
    pub usage_days: Vec<(String, String)>,
    /// Runs of each engine of each project at most.
    pub most_runs: usize,
}

/// The branch a folder is on, read from its files: a screen that looks at every project does not
/// start a process for each one. A linked worktree keeps its own `HEAD` where `.git` points.
fn branch_of(root: &Path) -> Option<String> {
    let dot = root.join(".git");
    let folder = if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = Path::new(text.trim().strip_prefix("gitdir:")?.trim()).to_path_buf();
        if target.is_absolute() {
            target
        } else {
            root.join(target)
        }
    } else {
        dot
    };
    let head = std::fs::read_to_string(folder.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(branch.to_owned()),
        // A commit with no branch is named as Git does.
        None if head.len() >= 7 && head.chars().all(|letter| letter.is_ascii_hexdigit()) => {
            Some(head[..7].to_owned())
        }
        None => None,
    }
}

impl PersistenceService {
    /// Everything the Home needs, of every project that is not archived, in the order of the
    /// list of projects.
    pub fn home_reading(&self, query: &HomeQuery) -> Result<HomeReading, Error> {
        let projects: Vec<(String, String, String)> = self
            .connection()?
            .prepare(
                "SELECT id, name, workspace_path FROM projects WHERE is_archived = 0
                  ORDER BY name COLLATE NOCASE, id",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut read = HomeReading {
            usage: self.usage_by_day(query)?,
            ..Default::default()
        };
        for (id, name, path) in projects {
            // One project that cannot be read never hides the others.
            match self.home_project(&id, query) {
                Ok((history, files)) => read.projects.push(HomeProject {
                    branch: branch_of(Path::new(&path)),
                    id,
                    name,
                    history,
                    files,
                }),
                Err(error) => {
                    eprintln!("home: {id}: {error}");
                    read.unread.push(id);
                }
            }
        }
        Ok(read)
    }

    fn home_project(
        &self,
        id: &str,
        query: &HomeQuery,
    ) -> Result<(PulseHistory, HashMap<String, RunFiles>), Error> {
        let history = self.pulse_history(id, &query.runs_since, query.most_runs)?;
        let db = self.connection()?;
        // Compared by what identifies the contents, never by the contents. A file written back as
        // it was did not change.
        let mut statement = db.prepare(
            "SELECT path, before_hash, after_hash FROM write_history
              WHERE project = ?1 AND execution = ?2 AND author_kind <> 'developer'
                AND state <> 'aborted' ORDER BY seq",
        )?;
        let mut files = HashMap::new();
        let ended = history
            .runs
            .iter()
            .filter(|run| run.end_ms.is_some_and(|end| end >= query.files_since_ms));
        for run in ended {
            // By file: how it was before the first write and after the last one.
            let mut changed: Vec<(String, Option<String>, Option<String>)> = Vec::new();
            let mut rows = statement.query(params![id, run.id])?;
            while let Some(row) = rows.next()? {
                let path = row.get::<_, String>(0)?.replace('\\', "/");
                let after = row.get(2)?;
                match changed
                    .iter_mut()
                    .find(|(known, _, _)| known.eq_ignore_ascii_case(&path))
                {
                    Some(known) => known.2 = after,
                    None => changed.push((path, row.get(1)?, after)),
                }
            }
            changed.retain(|(_, before, after)| before != after);
            if !changed.is_empty() {
                let count = changed.len();
                let paths = changed
                    .into_iter()
                    .take(FILES_NAMED)
                    .map(|(path, _, _)| path)
                    .collect();
                files.insert(run.id.clone(), RunFiles { paths, count });
            }
        }
        Ok((history, files))
    }

    fn usage_by_day(&self, query: &HomeQuery) -> Result<Vec<DayUsage>, Error> {
        let db = self.connection()?;
        // The text of a moment is indexed and its value is not: whole days of room on each side
        // hold any time zone, and what is left is compared by its value.
        let mut statement = db.prepare(
            "SELECT project_id,
                    COALESCE(observed_model, requested_model, 'Unknown model') AS model,
                    COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0),
                    SUM(MAX(COALESCE(total_tokens, 0),
                            COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)))
               FROM all_token_usage_records
              WHERE started_at >= date(?1, '-2 days')
                AND started_at < date(COALESCE(?2, '9999-01-01'), '+3 days')
                AND julianday(started_at) >= julianday(?1)
                AND (?2 IS NULL OR julianday(started_at) < julianday(?2))
              GROUP BY project_id, model ORDER BY project_id, model",
        )?;
        let mut usage = Vec::new();
        for (index, (day, from)) in query.usage_days.iter().enumerate() {
            let to = query.usage_days.get(index + 1).map(|(_, next)| next);
            let mut rows = statement.query(params![from, to])?;
            while let Some(row) = rows.next()? {
                usage.push(DayUsage {
                    project_id: row.get(0)?,
                    day: day.clone(),
                    model: row.get(1)?,
                    input: row.get(2)?,
                    output: row.get(3)?,
                    total: row.get(4)?,
                });
            }
        }
        Ok(usage)
    }
}

#[cfg(test)]
#[path = "home_reading_tests.rs"]
mod tests;
