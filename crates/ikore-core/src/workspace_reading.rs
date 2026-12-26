//! What the Workspace reading room asks of a project (Feature 28, `4D4`, `N209`–`N211`): every
//! file, what Git says of them, the files of another branch without leaving this one (`N187`),
//! who holds a file and who wrote its lines (`N51`, `N122`), and the developer's save.
//!
//! Everything here reads, except [`AppCore::save_project_text`], which replaces one file only when
//! it still has the bytes the developer read, and never one an execution holds.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use ikore_contracts::line_diff::line_authors;
use ikore_sky::git_branch::GitRunner;
use ikore_sky::observatory::{default_observatory_config, parse_and_validate_constellation};
use rusqlite::{OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

use crate::app_core::AppCore;
use crate::sky_host::app::sky_app;
use crate::sky_ui::read_git_head_branch_fast;

/// A recorded write: who, the text before and after, and when.
type WriteRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// Files listed at most; past it the listing says so.
pub const MOST_PROJECT_FILES: usize = 100_000;
/// Bytes of one file read for the reader. A larger one is shown from its start.
pub const MOST_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Folders that are never walked without Git: their content shows only when opened.
const HEAVY_FOLDERS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
    ".gradle",
    "coverage",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    /// Relative to the project, with `/`.
    pub path: String,
    /// A folder listed without its content: an ignored one, opened on request.
    pub folder: bool,
    /// Ignored by Git, or a folder the app does not walk.
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectListing {
    pub entries: Vec<ProjectEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    pub bytes: Vec<u8>,
    /// The size on disk, which the bytes may not reach.
    pub size: u64,
    pub modified_ms: i64,
    /// Changes when the bytes do; what a save must still find.
    pub revision: String,
}

impl ProjectFile {
    pub fn truncated(&self) -> bool {
        self.size > self.bytes.len() as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitStanding {
    pub repository: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// What differs from the last commit.
    pub changes: BTreeMap<String, Change>,
    /// The other local branches.
    pub branches: Vec<String>,
}

/// The files of a branch other than this one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchFiles {
    pub files: Vec<String>,
    /// Paths that differ from the current checkout's HEAD, and how.
    pub differs: BTreeMap<String, Change>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub sha: String,
    pub subject: String,
    pub at_ms: i64,
    pub author: String,
    /// The agents that wrote the file for this commit; the commit itself is the developer's
    /// (`N122`).
    pub agents: Vec<String>,
}

/// An execution that holds a file until its commit or its end (`N51`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHolder {
    pub path: String,
    pub execution: String,
    /// The last agent of the execution to write it.
    pub agent: String,
    pub since_ms: i64,
    pub last_write_ms: i64,
}

/// What an agent wrote, the last time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTouch {
    pub agent: String,
    /// The id of the agent in its pipeline, which says its role.
    pub agent_id: String,
    pub execution: String,
    pub path: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentsInFiles {
    pub holders: Vec<FileHolder>,
    pub touches: Vec<AgentTouch>,
}

/// Who wrote a line: an agent, or the developer (`None` agent); `old` lines are from before the
/// app kept a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineWriter {
    Before,
    Developer,
    Agent { name: String, at_ms: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteProblem {
    pub code: String,
    pub message: String,
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveRefusal {
    /// The file changed since it was read.
    Changed,
    /// An execution holds it (`N51`).
    Held(String),
    Failed(String),
}

impl std::fmt::Display for SaveRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed => write!(f, "The file changed on disk since you opened it."),
            Self::Held(execution) => {
                write!(f, "{execution} holds this file until it commits or ends.")
            }
            Self::Failed(message) => f.write_str(message),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A path of the project, never outside it and never into `.git`.
/// The path as one spelling: separators as `/`, without `.`, empty parts or a step up.
pub fn normalize_relative(relative: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Where `relative` is on disk, only when it stays inside the project, links followed.
pub fn resolve_in_project(root: &Path, relative: &str) -> Result<PathBuf, String> {
    inside(root, relative)
}

pub(crate) fn inside(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let normalized = relative.replace('\\', "/");
    let path = Path::new(&normalized);
    // A drive (`C:`) names a place outside, also where the system would take it as a folder.
    let drive = normalized.split('/').next().is_some_and(|first| {
        first.len() == 2 && first.ends_with(':') && first.as_bytes()[0].is_ascii_alphabetic()
    });
    let ok = !normalized.is_empty()
        && !drive
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        && !normalized
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git"));
    if !ok {
        return Err("Invalid path.".into());
    }
    let full = root.join(path);
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let mut existing = full.as_path();
    while !existing.exists() {
        existing = existing.parent().ok_or("Invalid path.")?;
    }
    let resolved = existing.canonicalize().map_err(|error| error.to_string())?;
    if !resolved.starts_with(&canonical_root) {
        return Err("The file is outside the project.".into());
    }
    Ok(full)
}

fn git_output(git: &dyn GitRunner, root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    git.run(root, args, None, true)
        .ok()
        .filter(|output| output.success)
        .map(|output| output.stdout)
}

fn zero_paths(bytes: &[u8]) -> impl Iterator<Item = String> + '_ {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .filter_map(|part| std::str::from_utf8(part).ok())
        .map(str::to_owned)
}

/// Every file of a project: Git's tracked and untracked ones, with the ignored files and folders
/// marked, or a walk that leaves the heavy folders closed.
pub fn list_project(git: Option<&dyn GitRunner>, root: &Path) -> Result<ProjectListing, String> {
    if let Some(git) = git
        && let Some(kept) = git_output(
            git,
            root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                ".",
            ],
        )
    {
        let mut listing = ProjectListing::default();
        let mut seen = BTreeSet::new();
        for path in zero_paths(&kept) {
            if listing.entries.len() == MOST_PROJECT_FILES {
                listing.truncated = true;
                break;
            }
            // A deleted file stays in the index until the commit.
            if seen.insert(path.clone()) && root.join(&path).is_file() {
                listing.entries.push(ProjectEntry {
                    path,
                    folder: false,
                    ignored: false,
                });
            }
        }
        if let Some(ignored) = git_output(
            git,
            root,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "--",
                ".",
            ],
        ) {
            for path in zero_paths(&ignored) {
                if listing.entries.len() >= MOST_PROJECT_FILES {
                    listing.truncated = true;
                    break;
                }
                let folder = path.ends_with('/');
                let path = path.trim_end_matches('/').to_owned();
                if !path.is_empty() && seen.insert(path.clone()) {
                    listing.entries.push(ProjectEntry {
                        path,
                        folder,
                        ignored: true,
                    });
                }
            }
        }
        return Ok(listing);
    }
    let mut listing = ProjectListing::default();
    let walk = walkdir::WalkDir::new(root)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_str().unwrap_or_default();
            !(entry.file_type().is_dir() && name == ".git")
        });
    let mut walk = walk;
    while let Some(entry) = walk.next() {
        let entry = entry.map_err(|error| error.to_string())?;
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let path = relative.to_string_lossy().replace('\\', "/");
        if listing.entries.len() == MOST_PROJECT_FILES {
            listing.truncated = true;
            break;
        }
        if entry.file_type().is_dir() {
            let name = entry.file_name().to_str().unwrap_or_default();
            if HEAVY_FOLDERS.contains(&name) {
                listing.entries.push(ProjectEntry {
                    path,
                    folder: true,
                    ignored: true,
                });
                walk.skip_current_dir();
            }
        } else if entry.file_type().is_file() {
            listing.entries.push(ProjectEntry {
                path,
                folder: false,
                ignored: false,
            });
        }
    }
    Ok(listing)
}

/// What an ignored folder holds, one level, asked when it is opened.
pub fn list_folder(root: &Path, relative: &str) -> Result<Vec<ProjectEntry>, String> {
    let full = inside(root, relative)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(full).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        out.push(ProjectEntry {
            path: format!("{relative}/{}", entry.file_name().to_string_lossy()),
            folder: kind.is_dir(),
            ignored: true,
        });
        if out.len() == 2_000 {
            break;
        }
    }
    out.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.path.cmp(&b.path)));
    Ok(out)
}

pub fn read_project_file(root: &Path, relative: &str) -> Result<ProjectFile, String> {
    let full = inside(root, relative)?;
    let meta = fs::metadata(&full).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("This is not a file.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(&full)
        .map_err(|error| error.to_string())?
        .take(MOST_FILE_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_millis() as i64);
    Ok(ProjectFile {
        revision: hex(&bytes),
        size: meta.len(),
        modified_ms,
        bytes,
    })
}

/// A table of a database file: its columns and its first rows, as words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DatabaseTable {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// There are more rows than the ones read.
    pub more: bool,
}

/// What a database file holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DatabaseFile {
    pub tables: Vec<DatabaseTable>,
    /// Changes wait in the journal beside the file, which is not read.
    pub pending: bool,
}

/// Tables of a database read at most, and the letters of a cell.
const MOST_TABLES: usize = 200;
const MOST_CELL: usize = 400;

/// The tables of a `SQLite` file of the project. The file is opened as one that cannot change:
/// nothing is written, no journal is made beside it, and an app that has it open is not held.
/// Views and virtual tables, which run code of the file, are left out.
pub fn read_database(root: &Path, relative: &str, limit: usize) -> Result<DatabaseFile, String> {
    use rusqlite::types::ValueRef;
    use rusqlite::{Connection, OpenFlags};
    let full = inside(root, relative)?;
    let place = full.to_string_lossy().replace('\\', "/");
    let place = place.trim_start_matches("//?/");
    let escaped: String = place
        .chars()
        .map(|c| match c {
            '%' => "%25".into(),
            '?' => "%3f".into(),
            '#' => "%23".into(),
            other => other.to_string(),
        })
        .collect();
    let told = |error: rusqlite::Error| error.to_string();
    let db = Connection::open_with_flags(
        format!("file:///{}?immutable=1", escaped.trim_start_matches('/')),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(told)?;
    db.pragma_update(None, "trusted_schema", false)
        .map_err(told)?;
    let names: Vec<String> = db
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' \
             AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name",
        )
        .and_then(|mut names| {
            names
                .query_map([], |row| row.get(0))?
                .take(MOST_TABLES)
                .collect()
        })
        .map_err(told)?;
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        let columns: Vec<String> = db
            .prepare(&format!("SELECT * FROM {} LIMIT 0", quoted(&name)))
            .map_err(told)?
            .column_names()
            .map(str::to_owned)
            .collect();
        // Only what is shown of a cell is read: a picture kept in a row is told by its size.
        let cells: Vec<String> = columns
            .iter()
            .map(|column| {
                let column = quoted(column);
                format!(
                    "CASE typeof({column}) WHEN 'blob' THEN length({column}) || ' bytes' \
                     ELSE substr({column}, 1, {MOST_CELL}) END"
                )
            })
            .collect();
        let mut statement = db
            .prepare(&format!(
                "SELECT {} FROM {} LIMIT {}",
                cells.join(", "),
                quoted(&name),
                limit + 1
            ))
            .map_err(told)?;
        let count = columns.len();
        let mut rows: Vec<Vec<String>> = statement
            .query_map([], |row| {
                (0..count)
                    .map(|at| {
                        Ok(match row.get_ref(at)? {
                            ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                            _ => String::new(),
                        })
                    })
                    .collect()
            })
            .and_then(Iterator::collect)
            .map_err(told)?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        tables.push(DatabaseTable {
            name,
            columns,
            rows,
            more,
        });
    }
    let journal = full.with_file_name(format!(
        "{}-wal",
        full.file_name().unwrap_or_default().to_string_lossy()
    ));
    Ok(DatabaseFile {
        tables,
        pending: fs::metadata(journal).is_ok_and(|about| about.len() > 0),
    })
}

fn status_of(git: &dyn GitRunner, root: &Path) -> BTreeMap<String, Change> {
    let Some(output) = git_output(
        git,
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    ) else {
        return BTreeMap::new();
    };
    // Paths of `status` are relative to the repository; the project may be a folder of it.
    let prefix = git_output(git, root, &["rev-parse", "--show-prefix"])
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .unwrap_or_default();
    let mut out = BTreeMap::new();
    let mut parts = output.split(|byte| *byte == 0);
    while let Some(part) = parts.next() {
        if part.len() < 4 {
            continue;
        }
        let code = &part[..2];
        let Ok(path) = std::str::from_utf8(&part[3..]) else {
            continue;
        };
        // A rename carries the old path in the next field.
        if code.contains(&b'R') || code.contains(&b'C') {
            let _ = parts.next();
        }
        let change = if code == b"??" {
            Change::Untracked
        } else if code.contains(&b'D') {
            Change::Deleted
        } else if code.contains(&b'A') {
            Change::Added
        } else {
            Change::Modified
        };
        if let Some(path) = path.strip_prefix(&prefix) {
            out.insert(path.to_owned(), change);
        }
    }
    out
}

/// What a file holds at a revision (`HEAD`, a branch or a commit), if it is there.
pub fn file_at(
    git: &dyn GitRunner,
    root: &Path,
    revision: &str,
    relative: &str,
) -> Option<Vec<u8>> {
    if revision.starts_with('-') || revision.contains(':') {
        return None;
    }
    let spec = format!("{revision}:./{relative}");
    let size: u64 = git_output(git, root, &["cat-file", "-s", &spec])
        .and_then(|bytes| String::from_utf8_lossy(&bytes).trim().parse().ok())?;
    (size <= MOST_FILE_BYTES)
        .then(|| git_output(git, root, &["cat-file", "blob", &spec]))
        .flatten()
}

impl AppCore {
    pub fn project_files(&self, root: &Path) -> Result<ProjectListing, String> {
        let sky = sky_app(self.persistence().database_path());
        list_project(
            sky.shared_git_runner()
                .ok()
                .map(|git| git as &dyn GitRunner),
            root,
        )
    }

    pub fn project_git(&self, root: &Path) -> GitStanding {
        let sky = sky_app(self.persistence().database_path());
        let Ok(git) = sky.shared_git_runner() else {
            return GitStanding::default();
        };
        // A run that did not start or timed out is asked once more: a repository under load must
        // not read as a plain folder.
        let probe = || git.run(root, &["rev-parse", "--is-inside-work-tree"], None, true);
        if !probe()
            .or_else(|_| probe())
            .is_ok_and(|answer| answer.success)
        {
            return GitStanding::default();
        }
        let branch = read_git_head_branch_fast(root);
        let head = git_output(git, root, &["rev-parse", "--short", "HEAD"])
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned());
        let branches = git_output(
            git,
            root,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
        )
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .filter(|name| Some(name) != branch.as_ref())
                .collect()
        })
        .unwrap_or_default();
        GitStanding {
            repository: true,
            changes: status_of(git, root),
            branch,
            head,
            branches,
        }
    }

    /// The content of a file at the last commit, for its diff.
    pub fn project_file_at(&self, root: &Path, revision: &str, relative: &str) -> Option<Vec<u8>> {
        inside(root, relative).ok()?;
        let sky = sky_app(self.persistence().database_path());
        file_at(sky.shared_git_runner().ok()?, root, revision, relative)
    }

    /// The files of `branch`, read from Git without touching the checkout (`N187`).
    pub fn project_branch_files(&self, root: &Path, branch: &str) -> Result<BranchFiles, String> {
        let sky = sky_app(self.persistence().database_path());
        let git = sky
            .shared_git_runner()
            .map_err(|error| error.message.clone())?;
        let reference = format!("refs/heads/{branch}");
        if git_output(git, root, &["rev-parse", "-q", "--verify", &reference]).is_none() {
            return Err(format!("The branch {branch} was not found."));
        }
        let files = git_output(
            git,
            root,
            &["ls-tree", "-r", "-z", "--name-only", &reference, "--", "."],
        )
        .ok_or("Git could not list this branch.")?;
        let mut out = BranchFiles {
            files: zero_paths(&files).take(MOST_PROJECT_FILES).collect(),
            differs: BTreeMap::new(),
        };
        if let Some(diff) = git_output(
            git,
            root,
            &[
                "diff",
                "--name-status",
                "-z",
                "--no-renames",
                "--relative",
                "HEAD",
                &reference,
                "--",
                ".",
            ],
        ) {
            let mut parts = diff
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty());
            while let (Some(code), Some(path)) = (parts.next(), parts.next()) {
                let change = match code.first() {
                    Some(b'A') => Change::Added,
                    Some(b'D') => Change::Deleted,
                    _ => Change::Modified,
                };
                if let Ok(path) = std::str::from_utf8(path) {
                    out.differs.insert(path.to_owned(), change);
                }
            }
        }
        Ok(out)
    }

    /// The commits of a file, newest first, with the agents that wrote it for each one.
    pub fn project_history(
        &self,
        root: &Path,
        project_id: &str,
        relative: &str,
    ) -> Vec<FileCommit> {
        let sky = sky_app(self.persistence().database_path());
        let Ok(git) = sky.shared_git_runner() else {
            return Vec::new();
        };
        if inside(root, relative).is_err() {
            return Vec::new();
        }
        let Some(log) = git_output(
            git,
            root,
            &[
                "log",
                "-n",
                "40",
                "--format=%h%x1f%ct%x1f%an%x1f%s",
                "--",
                relative,
            ],
        ) else {
            return Vec::new();
        };
        let mut commits: Vec<FileCommit> = String::from_utf8_lossy(&log)
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(4, '\u{1f}');
                Some(FileCommit {
                    sha: fields.next()?.to_owned(),
                    at_ms: fields.next()?.parse::<i64>().ok()? * 1000,
                    author: fields.next()?.to_owned(),
                    subject: fields.next().unwrap_or_default().to_owned(),
                    agents: Vec::new(),
                })
            })
            .collect();
        let writes = self.agent_writes(project_id, Some(relative));
        for at in 0..commits.len() {
            let until = commits[at].at_ms;
            let after = commits.get(at + 1).map_or(0, |older| older.at_ms);
            let mut agents: Vec<String> = writes
                .iter()
                .filter(|write| write.at_ms > after && write.at_ms <= until)
                .map(|write| write.agent.clone())
                .collect();
            agents.sort();
            agents.dedup();
            commits[at].agents = agents;
        }
        commits
    }

    fn agent_writes(&self, project_id: &str, path: Option<&str>) -> Vec<AgentTouch> {
        let Ok(db) = self.persistence().connection() else {
            return Vec::new();
        };
        let query = "SELECT agent_name, agent_id, execution, path, written_at FROM write_history
             WHERE project=?1 AND author_kind='agent' AND state<>'aborted'
               AND (?2 IS NULL OR path=?2 COLLATE NOCASE)
             ORDER BY seq DESC LIMIT 2000";
        let Ok(mut statement) = db.prepare(query) else {
            return Vec::new();
        };
        statement
            .query_map(params![project_id, path], |row| {
                Ok(AgentTouch {
                    agent: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    agent_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    execution: row.get(2)?,
                    path: row.get::<_, String>(3)?.replace('\\', "/"),
                    at_ms: millis(&row.get::<_, String>(4)?),
                })
            })
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Who holds files, and what each agent wrote last (`N51`, `R45`).
    pub fn agents_in_files(&self, project_id: &str) -> AgentsInFiles {
        let touches = {
            let mut seen = BTreeSet::new();
            self.agent_writes(project_id, None)
                .into_iter()
                .filter(|touch| seen.insert((touch.agent.clone(), touch.path.clone())))
                .take(200)
                .collect::<Vec<_>>()
        };
        let mut holders = Vec::new();
        if let Ok(db) = self.persistence().connection() {
            let owned: Vec<(String, String)> = db
                .prepare("SELECT path, execution FROM write_owners WHERE project=?1")
                .ok()
                .and_then(|mut statement| {
                    statement
                        .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))
                        .ok()
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for (path, execution) in owned {
                let written: Option<(String, String, String)> = db
                    .query_row(
                        "SELECT agent_name, MIN(written_at), MAX(written_at) FROM write_history
                         WHERE project=?1 AND execution=?2 AND path=?3 COLLATE NOCASE
                           AND author_kind='agent' AND state<>'aborted'
                         GROUP BY execution",
                        params![project_id, execution, path],
                        |row| {
                            Ok((
                                row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                                row.get(1)?,
                                row.get(2)?,
                            ))
                        },
                    )
                    .optional()
                    .ok()
                    .flatten();
                let (agent, since, last) = written.unwrap_or_default();
                holders.push(FileHolder {
                    path: path.replace('\\', "/"),
                    execution,
                    agent,
                    since_ms: millis(&since),
                    last_write_ms: millis(&last),
                });
            }
        }
        AgentsInFiles { holders, touches }
    }

    /// Who wrote each line of `current`, from the record of writes (`N122`); `None` when the
    /// record cannot tell.
    pub fn project_line_authors(
        &self,
        project_id: &str,
        relative: &str,
        current: &str,
    ) -> Option<Vec<LineWriter>> {
        let db = self.persistence().connection().ok()?;
        let mut statement = db
            .prepare(
                "SELECT author_kind, agent_name, CAST(before_blob AS TEXT),
                        CAST(after_blob AS TEXT), written_at
                 FROM write_history WHERE project=?1 AND path=?2 COLLATE NOCASE
                   AND state='applied' ORDER BY seq DESC LIMIT 200",
            )
            .ok()?;
        let mut rows: Vec<WriteRow> = statement
            .query_map(params![project_id, relative], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .ok()?
            .filter_map(Result::ok)
            .collect();
        rows.reverse();
        let first = rows.first()?;
        let mut content = first.2.clone().unwrap_or_default();
        let mut authors = vec![LineWriter::Before; content.split_inclusive('\n').count()];
        for (kind, name, before, after, at) in &rows {
            let before = before.clone().unwrap_or_default();
            if before != content {
                // Something outside the record changed it: the developer.
                authors = line_authors(&content, &before, &authors, LineWriter::Developer)?;
            }
            let after = after.clone().unwrap_or_default();
            let writer = if kind == "developer" {
                LineWriter::Developer
            } else {
                LineWriter::Agent {
                    name: name.clone().unwrap_or_default(),
                    at_ms: millis(at),
                }
            };
            authors = line_authors(&before, &after, &authors, writer)?;
            content = after;
        }
        if content != current {
            authors = line_authors(&content, current, &authors, LineWriter::Developer)?;
        }
        Some(authors)
    }

    /// The developer's save of a text file: only over the bytes it read, never over a file an
    /// execution holds (`N51`), recorded like every developer write.
    pub fn save_project_text(
        &self,
        root: &Path,
        project_id: &str,
        relative: &str,
        expected_revision: &str,
        content: &str,
    ) -> Result<String, SaveRefusal> {
        let failed = |error: String| SaveRefusal::Failed(error);
        let relative =
            normalize_relative(relative).ok_or_else(|| failed("Invalid path.".into()))?;
        // The file behind links and other spellings: the same one an execution holds.
        let full = inside(root, &relative).map_err(SaveRefusal::Failed)?;
        let full = full
            .canonicalize()
            .map_err(|error| failed(error.to_string()))?;
        let canonical_root = root
            .canonicalize()
            .map_err(|error| failed(error.to_string()))?;
        let target = full
            .strip_prefix(&canonical_root)
            .ok()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| relative.clone());
        let held: Option<String> = self
            .persistence()
            .connection()
            .map_err(|error| failed(error.to_string()))?
            .query_row(
                "SELECT execution FROM write_owners WHERE project=?1 AND path_key IN (?2, ?3)",
                params![project_id, relative.to_lowercase(), target.to_lowercase()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| failed(error.to_string()))?;
        if let Some(execution) = held {
            return Err(SaveRefusal::Held(execution));
        }
        let current = fs::read(&full).map_err(|error| failed(error.to_string()))?;
        if current.len() as u64 > MOST_FILE_BYTES || hex(&current) != expected_revision {
            return Err(SaveRefusal::Changed);
        }
        let parent = full
            .parent()
            .ok_or_else(|| failed("Invalid path.".into()))?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| failed(error.to_string()))?;
        std::io::Write::write_all(&mut temporary, content.as_bytes())
            .map_err(|error| failed(error.to_string()))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| failed(error.to_string()))?;
        // The file keeps its permissions, such as being executable.
        let permissions = fs::metadata(&full)
            .map_err(|error| failed(error.to_string()))?
            .permissions();
        fs::set_permissions(temporary.path(), permissions)
            .map_err(|error| failed(error.to_string()))?;
        // The last look before the replacement.
        if fs::read(&full).map_err(|error| failed(error.to_string()))? != current {
            return Err(SaveRefusal::Changed);
        }
        temporary
            .persist(&full)
            .map_err(|error| failed(error.error.to_string()))?;
        Ok(hex(content.as_bytes()))
    }

    /// The problems that keep a note of the Observatory from being saved: its sections, its
    /// Stars and its language (`R50`, `ADR-013`).
    pub fn check_project_note(
        &self,
        root: &Path,
        relative: &str,
        content: &str,
    ) -> Vec<NoteProblem> {
        check_note(root, relative, content)
    }
}

/// See [`AppCore::check_project_note`].
pub fn check_note(root: &Path, relative: &str, content: &str) -> Vec<NoteProblem> {
    let Some(inner) = relative.strip_prefix("observatory/") else {
        return Vec::new();
    };
    let mut known = Vec::new();
    for entry in walkdir::WalkDir::new(root.join("observatory"))
        .max_depth(6)
        .into_iter()
        .filter_map(Result::ok)
        .take(20_000)
    {
        if let Ok(path) = entry.path().strip_prefix(root.join("observatory")) {
            let path = path.to_string_lossy().replace('\\', "/");
            if path.ends_with(".md") && !path.starts_with('.') {
                known.push(path);
            }
        }
    }
    let config = default_observatory_config();
    match parse_and_validate_constellation(root, inner, content, &known, &config) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .map(|error| {
                let code = serde_json::to_value(error.code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| format!("{:?}", error.code));
                NoteProblem {
                    line: line_of_problem(&code, content),
                    code,
                    message: error.message,
                }
            })
            .collect(),
    }
}

/// The line a problem is most likely on: the validator speaks of the whole note.
fn line_of_problem(code: &str, content: &str) -> Option<usize> {
    let lines = content.lines().enumerate();
    let code = code.to_ascii_lowercase();
    if code.contains("english") {
        return lines
            .filter(|(_, line)| {
                let prose = line.trim_start_matches(['>', ' ']);
                !prose.is_empty() && !prose.starts_with("[!") && !prose.contains("::")
            })
            .find(|(_, line)| {
                ikore_text_policy::agent_output_language::validate_english_prose("note", line)
                    .is_err()
            })
            .map(|(at, _)| at + 1);
    }
    if code.contains("star") || code.contains("kind") {
        return lines
            .filter(|(_, line)| line.starts_with("> [!star]"))
            .map(|(at, _)| at + 1)
            .next();
    }
    code.contains("frontmatter").then_some(1)
}

fn millis(text: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text).map_or(0, |time| time.timestamp_millis())
}

#[cfg(test)]
#[path = "workspace_reading_tests.rs"]
mod tests;
