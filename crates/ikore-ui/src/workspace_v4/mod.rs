//! Feature 28 Sublayer 4D4: the `Workspace` screen (`N209`–`N211`, `R45`–`R57`), the reading
//! room of the project. The developer reads files here, follows the agents that write them and
//! edits by hand when they want to.
//!
//! The tree lives inside the screen, with what matters now on top (`Highlighted`). A file opens
//! read by its type, with the raw text one click away; a file an execution holds is read only and
//! its new lines arrive as they are written (`N51`); another branch is read without leaving this
//! one (`N187`).
//!
//! `files` reads one file into what a reader draws, `tree` builds the rows of the explorer, `nav`
//! opens and moves, `view` is the screen, `read_page`, `read_code` and `read_other` draw each
//! type, `panel` the side panel, `search` the field of the top line, `edit` the editor, `demo`
//! the demonstration and `shots` what the captures show.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Entity, ListState, ScrollHandle, SharedString, Task, UniformListScrollHandle};
use ikore_core::sky_survey::SurveyStar;
use ikore_core::workspace_reading::{
    AgentsInFiles, BranchFiles, FileCommit, GitStanding, LineWriter, NoteProblem, ProjectEntry,
};

use crate::text_input::NativeTextInput;

pub(crate) mod backend;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo_files;
pub(crate) mod edit;
pub(crate) mod files;
pub(crate) mod keys;
pub(crate) mod lens;
pub(crate) mod media;
pub(crate) mod nav;
pub(crate) mod panel;
pub(crate) mod pdf;
pub(crate) mod pick;
pub(crate) mod pictures;
pub(crate) mod read_binary;
pub(crate) mod read_code;
pub(crate) mod read_other;
pub(crate) mod read_page;
pub(crate) mod search;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod shots;
pub(crate) mod tasks;
pub(crate) mod tree;
pub(crate) mod view;
pub(crate) mod view_bars;

use backend::ReadingBackend;

/// The times of the prototype (`5.3`).
pub(crate) const OPENS: Duration = Duration::from_millis(220);
pub(crate) const FOLLOWS: Duration = Duration::from_millis(340);
pub(crate) const TAB_SLIDES: Duration = Duration::from_millis(340);
pub(crate) const TAB_ENTERS: Duration = Duration::from_millis(300);
pub(crate) const LINE_ENTERS: Duration = Duration::from_millis(450);
pub(crate) const LINE_GLOWS: Duration = Duration::from_millis(1_600);
pub(crate) const CURSOR_SLIDES: Duration = Duration::from_millis(350);
pub(crate) const BAND_MOVES: Duration = Duration::from_millis(500);
pub(crate) const STAR_FLASHES: Duration = Duration::from_millis(1_600);
pub(crate) const MARK_PULSES: Duration = Duration::from_millis(600);
pub(crate) const HIGHLIGHT_SLIDES: Duration = Duration::from_millis(380);
pub(crate) const HIGHLIGHT_ENTERS: Duration = Duration::from_millis(420);
pub(crate) const NOTICE_ENTERS: Duration = Duration::from_millis(350);
pub(crate) const TARGET_GLOWS: Duration = Duration::from_millis(2_500);
/// The page itself arrives on the shell's rail transition (`N200`); the chip flies to its tab.
pub(crate) const CHIP_FLIES: Duration = Duration::from_millis(820);

pub(crate) const ROW_HEIGHT: f32 = 24.0;
pub(crate) const CODE_LINE: f32 = 20.0;
/// Every tab is as wide as the others: closing one brings the next close button to the pointer.
pub(crate) const TAB_WIDTH: f32 = 172.0;
/// The tree inside the screen.
pub(crate) const TREE_WIDTH: f32 = 264.0;
/// Rows of one data tree at most; past it the filter narrows.
pub(crate) const DATA_ROWS: usize = 20_000;

/// Where a file lives: the project, or a read only root beside it (`N210`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub(crate) enum Root {
    #[default]
    Project,
    Nebula,
    Wiki,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FileKey {
    pub(crate) root: Root,
    pub(crate) path: String,
}

/// The view of all changes not committed, file by file (`R55`).
pub(crate) const CHANGES_PATH: &str = "@changes";

impl FileKey {
    pub(crate) fn project(path: impl Into<String>) -> Self {
        let mut path = path.into();
        // One spelling for one file, so a lock or a tab is found however it was written. Most
        // paths already are, and the tree makes many keys.
        if path.contains('\\')
            || path.contains("//")
            || path.contains("./")
            || path.starts_with('/')
            || path.ends_with('/')
        {
            path = ikore_core::workspace_reading::normalize_relative(&path).unwrap_or(path);
        }
        Self {
            root: Root::Project,
            path,
        }
    }

    pub(crate) fn changes() -> Self {
        Self::project(CHANGES_PATH)
    }

    pub(crate) fn is_changes(&self) -> bool {
        self.root == Root::Project && self.path == CHANGES_PATH
    }

    pub(crate) fn name(&self) -> &str {
        if self.is_changes() {
            return "All changes";
        }
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub(crate) fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    /// Stable text for element ids and preferences.
    pub(crate) fn id(&self) -> String {
        match self.root {
            Root::Project => self.path.clone(),
            Root::Nebula => format!("nebula:{}", self.path),
            Root::Wiki => format!("wiki:{}", self.path),
        }
    }
}

/// A root beside the project, read only (`N210`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtraRoot {
    pub(crate) root: Root,
    pub(crate) title: String,
    pub(crate) files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) entries: Arc<Vec<ProjectEntry>>,
    pub(crate) truncated: bool,
    pub(crate) git: GitStanding,
    pub(crate) roots: Vec<ExtraRoot>,
}

/// How the current file is looked at; the choice is kept by type (`N210`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Mode {
    /// The formatted reading of the type.
    #[default]
    Formatted,
    Source,
    /// The data tree of a file that also has another formatted reading.
    Tree,
    /// Two versions of a picture.
    Compare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PanelTab {
    #[default]
    File,
    Structure,
    Agents,
    History,
    Star,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Comparison {
    Side,
    #[default]
    Swipe,
    Overlay,
}

/// The groups of the `Highlighted` box (`R45`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Group {
    Highlighted,
    Differs,
    Now,
    MostUsed,
    ByAgent,
    Changed,
    Attention,
}

impl Group {
    pub(crate) const ALL: [Self; 7] = [
        Self::Highlighted,
        Self::Differs,
        Self::Now,
        Self::MostUsed,
        Self::ByAgent,
        Self::Changed,
        Self::Attention,
    ];
}

#[derive(Debug, Clone)]
pub(crate) struct Tab {
    pub(crate) key: FileKey,
    /// Replaced by the next file opened from the tree (`R46`).
    pub(crate) preview: bool,
    pub(crate) entered: Instant,
}

/// What is being compared with what, line by line.
#[derive(Debug, Clone)]
pub(crate) struct DiffView {
    pub(crate) key: FileKey,
    pub(crate) left_label: String,
    pub(crate) right_label: String,
    pub(crate) left: Arc<String>,
    pub(crate) right: Arc<String>,
    /// Collapsed equal stretches the developer opened.
    pub(crate) open: HashSet<usize>,
}

/// The developer's text of a file they were editing while an agent changed it (`R49`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) base: String,
    pub(crate) text: String,
}

/// The editor open over a file.
pub(crate) struct Editing {
    pub(crate) key: FileKey,
    /// The find and replace line, while open.
    pub(crate) find: Option<Find>,
    /// The text as it was read, and its revision: a save only lands on it.
    pub(crate) original: String,
    pub(crate) revision: String,
    pub(crate) editor: Entity<crate::NativeEditor>,
    pub(crate) problems: Vec<NoteProblem>,
    /// Who wrote the file meanwhile.
    pub(crate) conflict: Option<String>,
    pub(crate) saving: bool,
}

/// The two fields of find and replace.
pub(crate) struct Find {
    pub(crate) words: Entity<crate::text_input::NativeTextInput>,
    pub(crate) with: Entity<crate::text_input::NativeTextInput>,
}

/// What a note of the Observatory needs beside its text: the states of its Stars.
#[derive(Debug, Clone, Default)]
pub(crate) struct NoteStars {
    pub(crate) stars: HashMap<String, SurveyStar>,
    pub(crate) words: HashMap<String, String>,
    pub(crate) by_hand: HashSet<String>,
}

/// Lines an agent has just written, glowing for a moment (`5.3`).
#[derive(Debug, Clone)]
pub(crate) struct Arrived {
    pub(crate) key: FileKey,
    pub(crate) lines: HashSet<usize>,
    pub(crate) at: Instant,
}

/// The line a link or a Coordinate lands on, glowing for a moment.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub(crate) key: FileKey,
    pub(crate) line: usize,
    pub(crate) at: Instant,
}

/// How the current file came in: the slide it makes (`5.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Entrance {
    #[default]
    None,
    /// Opened from the tree, the search or a highlight: fades and rises.
    Open,
    /// A link or a Coordinate followed: in from the right.
    Follow,
    Back,
    /// A tab to the right or the left of the one before.
    Right,
    Left,
}

/// Where the developer came from, to go back to the same place (`N189`).
#[derive(Debug, Clone)]
pub(crate) struct Arrival {
    pub(crate) from: crate::app_model::AppView,
    pub(crate) label: String,
    pub(crate) at: Instant,
}

/// A picture and its size in pixels.
pub(crate) type Pictured = (Arc<gpui::Image>, Option<(u32, u32)>);

#[derive(Default)]
pub(crate) struct WorkspaceV4 {
    pub(crate) backend: Option<Arc<dyn ReadingBackend>>,
    /// The folder the listing is of.
    pub(crate) listed: Option<PathBuf>,
    pub(crate) listing: Listing,
    pub(crate) loading: bool,
    /// How the Sky of a project with code begins is asked in full over the file that is open.
    pub(crate) mapping_open: bool,
    pub(crate) error: Option<String>,
    /// What an ignored folder holds, once opened.
    pub(crate) folders: HashMap<String, Vec<ProjectEntry>>,
    pub(crate) agents: AgentsInFiles,
    /// Files agents read now: path, agent and execution.
    pub(crate) reading: Vec<(String, String, String)>,
    /// Notes whose Stars need attention: path, stale, set aside and planned.
    pub(crate) attention: Vec<(String, u32, u32, u32)>,
    /// The share of the code the Sky charts.
    pub(crate) coverage: Option<f64>,
    /// The pictures drawn lately, given back when they weigh too much.
    pub(crate) pictures: pictures::Pictures,
    /// The width of the reading column, for the pictures of a page.
    pub(crate) page_width: Rc<std::cell::Cell<f32>>,
    pub(crate) rows: Rc<Vec<tree::Row>>,
    pub(crate) rows_stale: bool,
    /// Files of the project, which decides how its folders start.
    pub(crate) project_files: usize,
    pub(crate) closed_groups: HashSet<Group>,
    /// Folders of the read only roots that are open.
    pub(crate) open_roots: HashSet<(Root, String)>,
    pub(crate) closed_roots: HashSet<Root>,
    /// The Nebula by its profile (`N210`), or by its folders.
    pub(crate) nebula_folders: bool,
    pub(crate) tree_scroll: UniformListScrollHandle,
    pub(crate) tree_focus: usize,
    /// A file opened before the project was listed: the tree goes to it once it is.
    pub(crate) reveal_pending: bool,
    /// The row under the pointer, or the last one there: a change the developer did not make
    /// leaves it where it is.
    pub(crate) tree_eye: Option<tree::Row>,
    pub(crate) tree_hovered: bool,
    /// The share of the explorer the developer gave to `Highlighted`; none is as tall as it
    /// needs, up to a limit.
    pub(crate) highlight_share: Option<f32>,
    /// The height it needed when the developer last changed what it shows, with what it was
    /// made of: work that goes on by itself never moves the tree under it.
    pub(crate) highlight_fit: (u64, f32),
    /// Which sources of `Highlighted` answered since the project opened: files, agents and Sky.
    pub(crate) answered: [bool; 3],
    /// When the rows of `Highlighted` last changed, so they slide.
    pub(crate) highlight_order: Vec<String>,
    /// The rows that are new or in another place, the only ones that slide.
    pub(crate) highlight_moved: HashSet<String>,
    pub(crate) highlight_changed: Option<Instant>,

    pub(crate) tabs: Vec<Tab>,
    pub(crate) tab_strip: ScrollHandle,
    pub(crate) tabs_hovered: bool,
    /// Room kept after the last tab while the pointer closes one after another, so the next
    /// close button comes under it.
    pub(crate) tab_tail: f32,
    pub(crate) current: Option<FileKey>,
    pub(crate) back: Vec<FileKey>,
    pub(crate) entrance: Entrance,
    pub(crate) entrance_serial: u64,
    pub(crate) docs: HashMap<FileKey, Arc<files::Doc>>,
    /// The text of each open file at the last commit.
    pub(crate) heads: HashMap<String, Arc<String>>,
    /// The picture of each image at the last commit, to compare with.
    pub(crate) head_images: HashMap<String, Pictured>,
    /// The changed lines of each file against the last commit, by revision.
    pub(crate) changed: HashMap<String, (String, Arc<HashSet<usize>>)>,
    /// Lines added to and removed from each file, as the view of all changes counted them.
    pub(crate) change_counts: std::rc::Rc<HashMap<String, (usize, usize)>>,
    /// The lines an agent reads now: file, first, last and agent.
    pub(crate) band: Option<(String, usize, usize, String)>,
    /// Equal stretches opened in the view of all changes.
    pub(crate) open_gaps: HashSet<usize>,
    pub(crate) data_selected: Option<String>,
    pub(crate) log_only: Option<ikore_editor::tables::LogLevel>,
    pub(crate) authors: HashMap<String, Arc<Vec<LineWriter>>>,
    pub(crate) notes: HashMap<String, Arc<NoteStars>>,
    pub(crate) modes: BTreeMap<String, Mode>,
    pub(crate) show_authors: bool,
    pub(crate) body_scroll: ScrollHandle,
    pub(crate) line_scroll: UniformListScrollHandle,
    pub(crate) page_list: Option<(FileKey, usize, ListState)>,
    /// Folded and unfolded rows of the data tree, by file.
    pub(crate) data_closed: HashMap<FileKey, HashSet<String>>,
    pub(crate) data_opened: HashMap<FileKey, HashSet<String>>,
    pub(crate) data_filter: Option<(FileKey, Entity<NativeTextInput>)>,
    /// `.env` values shown until the file is left.
    pub(crate) revealed: HashSet<usize>,
    pub(crate) open_cells: HashSet<(FileKey, usize)>,
    pub(crate) comparison: Comparison,
    /// The room the comparison of two pictures has, measured as it is drawn.
    pub(crate) compare_room: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    /// Where each drawing and picture looked at closely stands.
    pub(crate) lenses: HashMap<SharedString, lens::Lens>,
    /// What is open over the whole reading.
    pub(crate) stage: Option<lens::Stage>,
    /// The picture that takes the whole reading, which the zoom keys are for.
    pub(crate) looking: std::cell::RefCell<Option<(SharedString, (f32, f32))>>,
    pub(crate) media: Option<media::Playing>,
    /// How loud recordings and videos play, once the developer chose.
    pub(crate) volume: Option<f32>,
    pub(crate) muted_from: Option<f32>,
    pub(crate) pdf: Option<pdf::Pdf>,
    pub(crate) database: Option<read_binary::Database>,
    /// Words picked with the pointer, and words looked for.
    pub(crate) picked: Option<pick::Picked>,
    pub(crate) seek: Option<pick::Seek>,
    /// The sheet or table in view.
    pub(crate) sheet: usize,
    /// The column a table is sorted by, and whether it goes down.
    pub(crate) table_sort: Option<(usize, bool)>,
    /// Tasks ticked in a page and not saved yet.
    pub(crate) ticking: HashMap<FileKey, tasks::Ticking>,
    /// Where the swipe of a comparison stands, from 0 to 1.
    pub(crate) swipe: f32,
    pub(crate) zip_selected: Option<usize>,
    pub(crate) diff: Option<DiffView>,
    pub(crate) editing: Option<Editing>,
    /// Typed text kept aside, by project folder and file.
    pub(crate) drafts: HashMap<(PathBuf, FileKey), Draft>,
    /// The developer was told that closing loses the drafts.
    pub(crate) close_warned: bool,
    pub(crate) view_branch: Option<String>,
    pub(crate) branch_files: Option<BranchFiles>,
    pub(crate) branch_menu: bool,
    /// The app's sidebar as it was before this screen closed it.
    pub(crate) sidebar_before: Option<bool>,
    pub(crate) symbol_menu: bool,
    pub(crate) history: Option<(String, Arc<Vec<FileCommit>>)>,
    pub(crate) panel_tab: PanelTab,
    pub(crate) panel_scroll: ScrollHandle,
    pub(crate) selected_star: Option<String>,
    pub(crate) follow: bool,
    pub(crate) arrived: Option<Arrived>,
    pub(crate) target: Option<Target>,
    pub(crate) flashed_star: Option<(String, Instant)>,
    /// The agent that let a file go, told for a moment.
    pub(crate) released: Option<(FileKey, String, Instant)>,
    pub(crate) arrival: Option<Arrival>,
    pub(crate) visits: HashMap<String, Vec<i64>>,
    pub(crate) search: Option<Entity<NativeTextInput>>,
    pub(crate) search_open: bool,
    pub(crate) search_hits: Vec<search::Hit>,
    pub(crate) search_row: usize,
    /// What the list shows the results of.
    pub(crate) search_query: String,
    pub(crate) search_task: Option<Task<()>>,
    pub(crate) preferences_read: bool,
    pub(crate) load_task: Option<Task<()>>,
    /// One listing at a time: what changes meanwhile is listed after it.
    pub(crate) listing_running: bool,
    pub(crate) listing_dirty: bool,
    /// Files changed while another screen was in view.
    pub(crate) stale: bool,
    pub(crate) live_task: Option<Task<()>>,
    pub(crate) read_tasks: HashMap<FileKey, Task<()>>,
    /// Counts the projects shown, so an answer asked for another one is dropped.
    pub(crate) epoch: u64,
    /// Why a file could not be read, until it is read again.
    pub(crate) read_errors: HashMap<FileKey, SharedString>,
    /// Answers too costly to make each frame, by what they were made of.
    pub(crate) memo: Memo,
    /// A shot holds the clock still.
    pub(crate) fixed_now: Option<i64>,
}

/// The last answer of each costly computation of a screen that draws every frame.
#[derive(Default)]
pub(crate) struct Memo(std::cell::RefCell<Answers>);

type Answers = HashMap<&'static str, (u64, Rc<dyn std::any::Any>)>;

impl Memo {
    pub(crate) fn get<T: 'static>(
        &self,
        what: &'static str,
        made_of: impl std::hash::Hash,
        make: impl FnOnce() -> T,
    ) -> Rc<T> {
        use std::hash::BuildHasher;
        let stamp =
            std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
                .hash_one(made_of);
        if let Some((kept, value)) = self.0.borrow().get(what)
            && *kept == stamp
            && let Ok(value) = Rc::clone(value).downcast::<T>()
        {
            return value;
        }
        let value = Rc::new(make());
        self.0
            .borrow_mut()
            .insert(what, (stamp, Rc::clone(&value) as Rc<dyn std::any::Any>));
        value
    }
}

impl WorkspaceV4 {
    pub(crate) fn now(&self) -> i64 {
        self.fixed_now
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    pub(crate) fn doc(&self) -> Option<&Arc<files::Doc>> {
        self.current.as_ref().and_then(|key| self.docs.get(key))
    }

    /// The branch of the checkout.
    pub(crate) fn branch_name(&self) -> Option<String> {
        self.listing.git.branch.clone()
    }

    /// The execution that holds a project file (`N51`).
    pub(crate) fn holder(
        &self,
        key: &FileKey,
    ) -> Option<&ikore_core::workspace_reading::FileHolder> {
        (key.root == Root::Project)
            .then(|| {
                self.agents
                    .holders
                    .iter()
                    .find(|holder| holder.path.eq_ignore_ascii_case(&key.path))
            })
            .flatten()
    }

    /// The path differs on the branch in view.
    pub(crate) fn differs(&self, path: &str) -> bool {
        self.view_branch.is_some()
            && self
                .branch_files
                .as_ref()
                .is_some_and(|branch| branch.differs.contains_key(path))
    }

    pub(crate) fn mode_of(&self, doc: &files::Doc) -> Mode {
        let modes = doc.kind.modes();
        self.modes
            .get(doc.kind.name())
            .copied()
            .filter(|mode| modes.iter().any(|(each, _)| each == mode))
            // A type with no choice is read its own way: never the raw text of a `.env`.
            .unwrap_or_else(|| modes.first().map_or(Mode::Formatted, |(mode, _)| *mode))
    }
}
