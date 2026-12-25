//! What the Workspace asks of the core, away from the thread that draws. Tests and the
//! demonstration answer in its place, without a database, Git or an agent.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use ikore_core::AppCore;
use ikore_core::sky_survey::{NoteRecord, SkySurvey};
use ikore_core::workspace_reading::{
    AgentsInFiles, BranchFiles, DatabaseTable, FileCommit, LineWriter, NoteProblem, ProjectEntry,
    ProjectFile, SaveRefusal, list_folder, read_database, read_project_file,
};

use super::{ExtraRoot, FileKey, Listing, Root};

pub(crate) type Reply<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'static>>;

/// One line found by `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextHit {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) text: String,
}

/// A save: the new revision, or why it did not land.
pub(crate) type Saved = Result<String, SaveRefusal>;

pub(crate) trait ReadingBackend: Send + Sync {
    fn listing(&self, root: PathBuf) -> Reply<Listing>;
    fn folder(&self, root: PathBuf, path: String) -> Reply<Vec<ProjectEntry>>;
    /// The file as it is on disk, or on `branch` without going there.
    fn read(&self, root: PathBuf, key: FileKey, branch: Option<String>) -> Reply<ProjectFile>;
    /// The tables of a database file, read where it is.
    fn tables(&self, root: PathBuf, key: FileKey) -> Reply<Vec<DatabaseTable>>;
    /// The text at a revision, for diffs.
    fn at(&self, root: PathBuf, revision: String, path: String) -> Reply<Option<Vec<u8>>>;
    fn branch_files(&self, root: PathBuf, branch: String) -> Reply<BranchFiles>;
    fn history(&self, root: PathBuf, project: String, path: String) -> Reply<Vec<FileCommit>>;
    fn agents(&self, project: String) -> Reply<AgentsInFiles>;
    fn authors(
        &self,
        project: String,
        path: String,
        text: String,
    ) -> Reply<Option<Vec<LineWriter>>>;
    /// The states of the Stars of a project, and what a note records.
    fn sky(&self, project: String, branch: Option<String>) -> Reply<SkySurvey>;
    fn note(&self, project: String, note: String, branch: Option<String>) -> Reply<NoteRecord>;
    fn save(
        &self,
        root: PathBuf,
        project: String,
        path: String,
        revision: String,
        content: String,
    ) -> Reply<Saved>;
    fn check_note(&self, root: PathBuf, path: String, content: String) -> Reply<Vec<NoteProblem>>;
    fn search(&self, root: PathBuf, files: Vec<String>, query: String) -> Reply<Vec<TextHit>>;
    /// Opens in the app the system uses for the file.
    fn externally(&self, root: PathBuf, key: FileKey) -> Option<PathBuf>;
}

/// The folder a clone of the project's GitHub wiki takes beside it (`repo.wiki.git`).
fn wiki_beside(root: &std::path::Path) -> Option<PathBuf> {
    let name = root.file_name()?.to_str()?;
    let wiki = root.parent()?.join(format!("{name}.wiki"));
    wiki.is_dir().then_some(wiki)
}

fn extra_base(root: &std::path::Path, which: Root) -> Option<PathBuf> {
    match which {
        Root::Project => Some(root.to_path_buf()),
        Root::Wiki => wiki_beside(root),
        Root::Nebula => None,
    }
}

/// Text files searched at most by `#`, and each one's size.
const SEARCHED_FILES: usize = 20_000;
const SEARCHED_BYTES: u64 = 512 * 1024;
const MOST_HITS: usize = 200;
/// Rows of each table of a database read at most.
const DATABASE_ROWS: usize = 2_000;

/// `.env` and its family, however they are cased.
pub(crate) fn is_environment(path: &str) -> bool {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
}

/// Lines of text files that hold `query`, ignoring case.
pub(crate) fn search_files(root: &std::path::Path, files: &[String], query: &str) -> Vec<TextHit> {
    let needle = query.to_lowercase();
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }
    // Environment files are not searched: a hit would print their secrets.
    for path in files
        .iter()
        .filter(|path| !is_environment(path))
        .take(SEARCHED_FILES)
    {
        // A link that leaves the project is not followed.
        let Ok(full) = ikore_core::workspace_reading::resolve_in_project(root, path) else {
            continue;
        };
        if std::fs::metadata(&full).map_or(true, |meta| meta.len() > SEARCHED_BYTES) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else {
            continue;
        };
        for (at, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                hits.push(TextHit {
                    path: path.clone(),
                    line: at + 1,
                    text: line.trim().chars().take(160).collect(),
                });
                if hits.len() == MOST_HITS {
                    return hits;
                }
            }
        }
    }
    hits
}

pub(crate) struct CoreReadingBackend {
    core: Arc<AppCore>,
}

impl CoreReadingBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AppCore) -> Result<T, String> + Send + 'static,
    ) -> Reply<T> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || work(&core))
                .await
                .map_err(|error| format!("The reading was interrupted: {error}"))?
        })
    }
}

impl ReadingBackend for CoreReadingBackend {
    fn listing(&self, root: PathBuf) -> Reply<Listing> {
        self.run(move |core| {
            let files = core.project_files(&root)?;
            let mut roots = Vec::new();
            if let Some(wiki) = wiki_beside(&root)
                && let Ok(listing) = core.project_files(&wiki)
            {
                roots.push(ExtraRoot {
                    root: Root::Wiki,
                    title: wiki
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    files: listing
                        .entries
                        .into_iter()
                        .filter(|entry| !entry.folder && !entry.ignored)
                        .map(|entry| entry.path)
                        .collect(),
                });
            }
            Ok(Listing {
                truncated: files.truncated,
                entries: Arc::new(files.entries),
                git: core.project_git(&root),
                roots,
            })
        })
    }

    fn folder(&self, root: PathBuf, path: String) -> Reply<Vec<ProjectEntry>> {
        self.run(move |_| list_folder(&root, &path))
    }

    fn read(&self, root: PathBuf, key: FileKey, branch: Option<String>) -> Reply<ProjectFile> {
        self.run(move |core| {
            let base = extra_base(&root, key.root).ok_or("This root is not here.")?;
            match branch.filter(|_| key.root == Root::Project) {
                Some(branch) => {
                    let bytes = core
                        .project_file_at(&base, &format!("refs/heads/{branch}"), &key.path)
                        .ok_or_else(|| format!("This file is not on {branch}."))?;
                    Ok(ProjectFile {
                        size: bytes.len() as u64,
                        revision: String::new(),
                        modified_ms: 0,
                        bytes,
                    })
                }
                None => read_project_file(&base, &key.path),
            }
        })
    }

    fn tables(&self, root: PathBuf, key: FileKey) -> Reply<Vec<DatabaseTable>> {
        self.run(move |_| {
            let base = extra_base(&root, key.root).ok_or("This root is not here.")?;
            read_database(&base, &key.path, DATABASE_ROWS)
        })
    }

    fn at(&self, root: PathBuf, revision: String, path: String) -> Reply<Option<Vec<u8>>> {
        self.run(move |core| Ok(core.project_file_at(&root, &revision, &path)))
    }

    fn branch_files(&self, root: PathBuf, branch: String) -> Reply<BranchFiles> {
        self.run(move |core| core.project_branch_files(&root, &branch))
    }

    fn history(&self, root: PathBuf, project: String, path: String) -> Reply<Vec<FileCommit>> {
        self.run(move |core| Ok(core.project_history(&root, &project, &path)))
    }

    fn agents(&self, project: String) -> Reply<AgentsInFiles> {
        self.run(move |core| Ok(core.agents_in_files(&project)))
    }

    fn authors(
        &self,
        project: String,
        path: String,
        text: String,
    ) -> Reply<Option<Vec<LineWriter>>> {
        self.run(move |core| Ok(core.project_line_authors(&project, &path, &text)))
    }

    fn sky(&self, project: String, branch: Option<String>) -> Reply<SkySurvey> {
        self.run(move |core| {
            core.sky_survey(&project, branch.as_deref())
                .map_err(|error| error.message)
        })
    }

    fn note(&self, project: String, note: String, branch: Option<String>) -> Reply<NoteRecord> {
        self.run(move |core| {
            core.sky_note_record(&project, &note, branch.as_deref())
                .map_err(|error| error.message)
        })
    }

    fn save(
        &self,
        root: PathBuf,
        project: String,
        path: String,
        revision: String,
        content: String,
    ) -> Reply<Saved> {
        self.run(
            move |core| Ok(core.save_project_text(&root, &project, &path, &revision, &content)),
        )
    }

    fn check_note(&self, root: PathBuf, path: String, content: String) -> Reply<Vec<NoteProblem>> {
        self.run(move |core| Ok(core.check_project_note(&root, &path, &content)))
    }

    fn search(&self, root: PathBuf, files: Vec<String>, query: String) -> Reply<Vec<TextHit>> {
        self.run(move |_| Ok(search_files(&root, &files, &query)))
    }

    fn externally(&self, root: PathBuf, key: FileKey) -> Option<PathBuf> {
        let base = extra_base(&root, key.root)?;
        // Inside the root, links followed.
        ikore_core::workspace_reading::resolve_in_project(&base, &key.path)
            .ok()
            .filter(|full| full.exists())
    }
}
