//! What the captures of the Workspace show (`scripts/capture-ui-visual.ps1`).

use std::sync::Arc;

use gpui::{Context, Window};

use super::demo::{self, CAMERA, DemoBackend, LANES, PROJECT, ROOT, ZOOM_NOTE};
use super::nav::Open;
use super::{FileKey, Mode, PanelTab, Root};
use crate::app_model::{AppModel, AppView};

/// The clock of the captures.
const SHOT_NOW: i64 = 1_796_900_000_000;
/// Lines Ferro has written in the live shots.
const WRITTEN: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    Demo,
    Note,
    Code,
    Selection,
    Authors,
    Live,
    Data,
    Api,
    Csv,
    Env,
    Notebook,
    Drawing,
    Picture,
    Compare,
    Zip,
    Card,
    Binary,
    Video,
    Audio,
    Pdf,
    Word,
    Slides,
    Sheets,
    Database,
    Font,
    Large,
    Log,
    Html,
    Nebula,
    Wiki,
    Branch,
    BranchDiff,
    Changes,
    History,
    Agents,
    Structure,
    Search,
    Edit,
    Refused,
    Many,
    Reading,
    Narrow,
    Empty,
    Error,
    /// The real core over a project of `IKORE_VISUAL_QA_WORKSPACE`.
    Project,
}

impl Shot {
    const ALL: [(Self, &'static str); 45] = [
        (Self::Demo, "demo-4d4"),
        (Self::Note, "4d4-note"),
        (Self::Code, "4d4-code"),
        (Self::Selection, "4d4-selection"),
        (Self::Authors, "4d4-authors"),
        (Self::Live, "4d4-live"),
        (Self::Data, "4d4-data"),
        (Self::Api, "4d4-api"),
        (Self::Csv, "4d4-csv"),
        (Self::Env, "4d4-env"),
        (Self::Notebook, "4d4-notebook"),
        (Self::Drawing, "4d4-drawing"),
        (Self::Picture, "4d4-picture"),
        (Self::Compare, "4d4-compare"),
        (Self::Zip, "4d4-zip"),
        (Self::Card, "4d4-card"),
        (Self::Binary, "4d4-binary"),
        (Self::Video, "4d4-video"),
        (Self::Audio, "4d4-audio"),
        (Self::Pdf, "4d4-pdf"),
        (Self::Word, "4d4-word"),
        (Self::Slides, "4d4-slides"),
        (Self::Sheets, "4d4-sheets"),
        (Self::Database, "4d4-database"),
        (Self::Font, "4d4-font"),
        (Self::Large, "4d4-large"),
        (Self::Log, "4d4-log"),
        (Self::Html, "4d4-html"),
        (Self::Nebula, "4d4-nebula"),
        (Self::Wiki, "4d4-wiki"),
        (Self::Branch, "4d4-branch"),
        (Self::BranchDiff, "4d4-branch-diff"),
        (Self::Changes, "4d4-changes"),
        (Self::History, "4d4-history"),
        (Self::Agents, "4d4-agents"),
        (Self::Structure, "4d4-structure"),
        (Self::Search, "4d4-search"),
        (Self::Edit, "4d4-edit"),
        (Self::Refused, "4d4-refused"),
        (Self::Many, "4d4-many"),
        (Self::Reading, "4d4-reading"),
        (Self::Narrow, "4d4-narrow"),
        (Self::Empty, "4d4-empty"),
        (Self::Error, "4d4-error"),
        (Self::Project, "4d4-project"),
    ];

    #[cfg(test)]
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .map(|(shot, _)| shot)
            .filter(|shot| *shot != Self::Project)
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|(_, id)| *id == raw)
            .map(|(shot, _)| shot)
    }

    pub(crate) fn id(self) -> &'static str {
        Self::ALL
            .into_iter()
            .find(|(shot, _)| *shot == self)
            .map_or("4d4", |(_, id)| id)
    }

    /// The file the shot opens.
    fn file(self) -> Option<FileKey> {
        let project = |path: &str| Some(FileKey::project(path));
        match self {
            Self::Demo | Self::Search | Self::Many | Self::Narrow => project("README.md"),
            Self::Note => project(ZOOM_NOTE),
            Self::Code
            | Self::Selection
            | Self::Authors
            | Self::Structure
            | Self::History
            | Self::Agents => project(CAMERA),
            Self::Branch | Self::BranchDiff => project(CAMERA),
            Self::Live => project(LANES),
            Self::Data => project(".github/workflows/ci.yml"),
            Self::Api => project("docs/api/github-checks.yaml"),
            Self::Csv => project("bench/frame-times.csv"),
            Self::Env => project(".env"),
            Self::Notebook => project("notebooks/frame-budget.ipynb"),
            Self::Drawing => project(".ikore/drawings/architecture.ikore-canvas.json"),
            Self::Picture | Self::Compare => project("assets/screens/canvas-zoom.png"),
            Self::Zip => project("captures/vidro-2026-12-03.zip"),
            Self::Card => project("assets/fonts/CascadiaCode.woff2"),
            Self::Video => project("assets/demo/camera-fly.mp4"),
            Self::Audio => project("assets/demo/release-notes.mp3"),
            Self::Pdf => project("docs/manual.pdf"),
            Self::Word => project("docs/onboarding.docx"),
            Self::Slides => project("docs/presentation-v4.pptx"),
            Self::Sheets => project("bench/budget.xlsx"),
            Self::Database => project("bench/runs.db"),
            Self::Font => project("assets/fonts/consola.ttf"),
            Self::Large => project("README.md"),
            Self::Binary => project("assets/brand/icon.bin"),
            Self::Log => project("logs/ikore-2026-12-03.log"),
            Self::Html => project("docs/preview/index.html"),
            Self::Nebula => Some(FileKey {
                root: Root::Nebula,
                path: "02-Architecture/ADRs/ADR-044-sky-stars-and-host-search.md".into(),
            }),
            Self::Wiki => Some(FileKey {
                root: Root::Wiki,
                path: "Home.md".into(),
            }),
            Self::Changes => Some(FileKey::changes()),
            Self::Edit | Self::Refused => project(ZOOM_NOTE),
            Self::Reading => project("crates/ikore-ui/tests/canvas_zoom.rs"),
            Self::Empty | Self::Error | Self::Project => None,
        }
    }
}

/// The folders the demonstration starts with closed, as the prototype shows its tree.
const CLOSED: [&str; 11] = [
    ".github",
    ".ikore",
    "assets",
    "bench",
    "captures",
    "crates/ikore-core",
    "crates/ikore-runtime",
    "crates/ikore-ui/tests",
    "docs",
    "notebooks",
    "observatory",
];

/// The demonstration is opened for a person, not for a capture or a test.
pub(crate) fn used_by_hand() -> bool {
    !cfg!(test) && std::env::var_os("IKORE_VISUAL_QA_READY_FILE").is_none()
}

impl AppModel {
    pub(crate) fn open_workspace_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        let many = shot == Shot::Many;
        // The live shot shows Ferro in the middle of writing.
        let live = shot == Shot::Live;
        // By hand, Ferro is still writing; captures and tests hold still.
        let by_hand = shot == Shot::Demo && used_by_hand();
        let written = match (live, by_hand) {
            (true, _) => 7,
            (_, true) => 2,
            _ => WRITTEN,
        };
        let mut backend = DemoBackend::new(many, live, written, SHOT_NOW);
        if by_hand {
            backend = backend.writes_while_read();
        }
        if shot == Shot::Binary {
            backend.add(
                "assets/brand/icon.bin",
                b"\x00\x01\x02\x03IKORE\x00\x10".repeat(40),
            );
        }
        self.workspace_v4.fixed_now = Some(SHOT_NOW);
        self.workspace_v4.backend = Some(Arc::new(backend));
        // By hand it is the project of the other screens, which Notes names.
        let project = if by_hand {
            crate::pipelines_v4::demo::PROJECT
        } else {
            PROJECT
        };
        self.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some(project.into());
            workspace.root_path = Some(ROOT.into());
            workspace.folders.toggled = if many {
                [
                    "crates",
                    "crates/ikore-ui",
                    "crates/ikore-ui/src",
                    "crates/ikore-ui/src/canvas",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect()
            } else {
                CLOSED.into_iter().map(str::to_owned).collect()
            };
        });
        if shot == Shot::Empty {
            self.workspace.update(cx, |workspace, _| {
                workspace.root_path = None;
                workspace.project_id = None;
            });
        }
        if shot == Shot::Error {
            self.workspace_v4.backend = Some(Arc::new(FailingBackend));
        }
        self.select_view(AppView::Workspace, cx);
        // The captures show the screen as it begins.
        self.projects_sidebar.open = false;
        self.ws_ensure(cx);
        if shot != Shot::Empty {
            self.workspace_v4.visits = demo::visits(SHOT_NOW);
        }
        if matches!(shot, Shot::Branch | Shot::BranchDiff) {
            self.inspected_branch = Some("feat/canvas-zoom".into());
            self.ws_view_branch(Some("feat/canvas-zoom".into()), cx);
        }
        if shot == Shot::Reading {
            self.workspace_v4.reading = vec![(
                "crates/ikore-ui/tests/canvas_zoom.rs".into(),
                "Lince".into(),
                "Implementation #43".into(),
            )];
            self.workspace_v4.band = Some((
                "crates/ikore-ui/tests/canvas_zoom.rs".into(),
                5,
                12,
                "Lince".into(),
            ));
        }
        if let Some(file) = shot.file() {
            // The first page of a project stays where the tree was; a file picked is shown in it.
            let quiet = matches!(shot, Shot::Demo | Shot::Search | Shot::Many | Shot::Narrow);
            self.ws_open(
                file,
                Open {
                    quiet,
                    ..Open::default()
                },
                cx,
            );
        }
        for extra in ["README.md", ZOOM_NOTE, CAMERA] {
            let key = FileKey::project(extra);
            if Some(&key) != shot.file().as_ref() && shot != Shot::Empty {
                self.workspace_v4.tabs.push(super::Tab {
                    key,
                    preview: false,
                    entered: std::time::Instant::now(),
                });
            }
        }
        if by_hand {
            // The rail leads to Notes, which has its demonstration too.
            self.seed_notes_demo(false, cx);
        }
    }

    /// The demonstration at the scale of the latency gate (`ADR-039`): every frame file open in
    /// the tree, a source of its own to scroll, and an agent that writes.
    pub(crate) fn seed_workspace_scale(
        &mut self,
        long: Vec<u8>,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        let mut backend = DemoBackend::new(true, true, 0, SHOT_NOW);
        backend.add(path, long);
        self.workspace_v4.fixed_now = Some(SHOT_NOW);
        self.workspace_v4.backend = Some(Arc::new(backend));
        let parts = (0..demo::MANY_FILES / 500).map(|part| format!("bench/frames/part_{part:02}"));
        let open = [
            "bench",
            "bench/frames",
            "crates",
            "crates/ikore-ui",
            "crates/ikore-ui/src",
            "crates/ikore-ui/src/canvas",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain(parts)
        .collect();
        self.workspace.update(cx, |workspace, _| {
            workspace.project_id = Some(PROJECT.into());
            workspace.root_path = Some(ROOT.into());
            workspace.folders.toggled = open;
        });
        self.select_view(AppView::Workspace, cx);
        self.projects_sidebar.open = false;
        self.ws_ensure(cx);
        self.workspace_v4.visits = demo::visits(SHOT_NOW);
    }

    /// The real core answers in its own time: its files first, then the first page.
    fn place_project_shot(&mut self, cx: &mut Context<Self>) -> bool {
        if self.open_project_id(cx).is_none() {
            return false;
        }
        // A project that has just opened shows Home.
        if self.active_view() != AppView::Workspace {
            self.select_view(AppView::Workspace, cx);
            return false;
        }
        self.projects_sidebar.open = false;
        if self.workspace_v4.listing.entries.is_empty() {
            self.ws_ensure(cx);
            return false;
        }
        if self.workspace_v4.current.is_none() {
            let page = Open {
                quiet: true,
                ..Open::default()
            };
            self.ws_open(FileKey::project("README.md"), page, cx);
        }
        self.workspace_v4.doc().is_some()
    }

    /// Sets the state that needs the file read first. Returns false until it can.
    pub(crate) fn place_workspace_shot(
        &mut self,
        shot: Shot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(shot, Shot::Empty | Shot::Error) {
            return true;
        }
        if shot == Shot::Project {
            return self.place_project_shot(cx);
        }
        if self.workspace_v4.listing.entries.is_empty() {
            return false;
        }
        if shot != Shot::Changes && self.workspace_v4.doc().is_none() {
            return false;
        }
        // What Windows reads comes in its own time.
        let state = &self.workspace_v4;
        let ready = cfg!(test)
            || match shot {
                Shot::Video => state
                    .media
                    .as_ref()
                    .is_some_and(|media| media.picture.is_some() || media.error.is_some()),
                Shot::Audio => state
                    .media
                    .as_ref()
                    .is_some_and(|media| media.wave.is_some() || media.error.is_some()),
                Shot::Pdf => state
                    .pdf
                    .as_ref()
                    .is_some_and(|pdf| !pdf.pages.is_empty() || pdf.error.is_some()),
                Shot::Database => state
                    .database
                    .as_ref()
                    .is_some_and(|database| database.tables.is_some()),
                _ => true,
            };
        if !ready {
            cx.notify();
            return false;
        }
        match shot {
            Shot::Large => {
                let line = self
                    .workspace_v4
                    .doc()
                    .and_then(|doc| doc.diagrams.keys().min().copied());
                if let Some(line) = line {
                    let page = FileKey::project("README.md");
                    self.ws_stage(Some(super::lens::Stage::Diagram(page, line)), cx);
                }
            }
            // Two more of Ferro's lines arrive.
            Shot::Live => self.ws_tick(cx),
            Shot::Selection => {
                use super::pick::{Picked, Spot};
                if let Some(doc) = self.workspace_v4.doc() {
                    self.workspace_v4.picked = Some(Picked {
                        key: doc.key.clone(),
                        from: Spot {
                            row: 3,
                            piece: 0,
                            at: doc.line(3).len(),
                        },
                        to: Spot::default(),
                        dragging: false,
                    });
                }
            }
            Shot::Authors => self.workspace_v4.show_authors = true,
            Shot::Compare => self.ws_set_mode(Mode::Compare, cx),
            Shot::BranchDiff => self.ws_toggle_diff(cx),
            Shot::History => {
                self.workspace_v4.panel_tab = PanelTab::History;
                self.ws_history(cx);
            }
            Shot::Agents => self.workspace_v4.panel_tab = PanelTab::Agents,
            Shot::Structure => self.workspace_v4.panel_tab = PanelTab::Structure,
            Shot::Search => {
                let input = self.ws_search_input(cx);
                input.update(cx, |input, cx| input.set_value("ca", cx));
                // A field made this instant has no observer yet.
                self.ws_look_for("ca".into(), cx);
            }
            Shot::Edit | Shot::Refused => {
                self.ws_start_edit(window, cx);
                if shot == Shot::Refused
                    && let Some(editing) = self.workspace_v4.editing.as_ref()
                {
                    let editor = editing.editor.clone();
                    let text = editor.read(cx).buffer.text().replace(
                        "The canvas zoom moves the camera between the whole board and a single node.",
                        "O zoom do canvas move a câmera entre o quadro e um bloco, e também voa até alvos que estão muito longe.",
                    );
                    editor.update(cx, |editor, cx| editor.reset_plain_text(text, cx));
                    self.ws_save(cx);
                }
            }
            Shot::Narrow => self.set_context_rail_collapsed(true, cx),
            _ => {}
        }
        cx.notify();
        true
    }
}

/// A project that cannot be read.
struct FailingBackend;

impl super::backend::ReadingBackend for FailingBackend {
    fn listing(&self, _: std::path::PathBuf) -> super::backend::Reply<super::Listing> {
        Box::pin(std::future::ready(Err(
            "This folder could not be read. Check that it still exists.".into(),
        )))
    }
    fn folder(
        &self,
        _: std::path::PathBuf,
        _: String,
    ) -> super::backend::Reply<Vec<ikore_core::workspace_reading::ProjectEntry>> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn read(
        &self,
        _: std::path::PathBuf,
        _: FileKey,
        _: Option<String>,
    ) -> super::backend::Reply<ikore_core::workspace_reading::ProjectFile> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn tables(
        &self,
        _: std::path::PathBuf,
        _: FileKey,
    ) -> super::backend::Reply<ikore_core::workspace_reading::DatabaseFile> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn at(
        &self,
        _: std::path::PathBuf,
        _: String,
        _: String,
    ) -> super::backend::Reply<Option<Vec<u8>>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn branch_files(
        &self,
        _: std::path::PathBuf,
        _: String,
    ) -> super::backend::Reply<ikore_core::workspace_reading::BranchFiles> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn history(
        &self,
        _: std::path::PathBuf,
        _: String,
        _: String,
    ) -> super::backend::Reply<Vec<ikore_core::workspace_reading::FileCommit>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn agents(
        &self,
        _: String,
    ) -> super::backend::Reply<ikore_core::workspace_reading::AgentsInFiles> {
        Box::pin(std::future::ready(Ok(Default::default())))
    }
    fn authors(
        &self,
        _: String,
        _: String,
        _: String,
    ) -> super::backend::Reply<Option<Vec<ikore_core::workspace_reading::LineWriter>>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn sky(
        &self,
        _: String,
        _: Option<String>,
    ) -> super::backend::Reply<ikore_core::sky_survey::SkySurvey> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn note(
        &self,
        _: String,
        _: String,
        _: Option<String>,
    ) -> super::backend::Reply<ikore_core::sky_survey::NoteRecord> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn save(
        &self,
        _: std::path::PathBuf,
        _: String,
        _: String,
        _: String,
        _: String,
    ) -> super::backend::Reply<super::backend::Saved> {
        Box::pin(std::future::ready(Err("unavailable".into())))
    }
    fn check_note(
        &self,
        _: std::path::PathBuf,
        _: String,
        _: String,
    ) -> super::backend::Reply<Vec<ikore_core::workspace_reading::NoteProblem>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn search(
        &self,
        _: std::path::PathBuf,
        _: Vec<String>,
        _: String,
    ) -> super::backend::Reply<Vec<super::backend::TextHit>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn externally(&self, _: std::path::PathBuf, _: FileKey) -> Option<std::path::PathBuf> {
        None
    }
}
