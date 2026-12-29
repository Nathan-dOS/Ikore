//! Opening, moving and following: what the Workspace does with the files of the project.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, ScrollStrategy, Window};
use ikore_core::workspace_reading::{AgentsInFiles, Change};
use ikore_editor::outline::{find_symbol, symbol_at};
use ikore_editor::rich::{Block, anchor_of};
use ikore_editor::{DiffMark, build_diff_rows};

use super::{
    Arrival, Arrived, DiffView, Draft, Entrance, FileKey, Group, Mode, PanelTab, Root, Tab, Target,
    files, tree,
};
use crate::app_model::{AppModel, AppView};
use crate::session::HeaderNoticeKind;

/// How often the files an agent works on are looked at again.
const LIVE_EVERY: Duration = Duration::from_millis(1_500);
/// Files whose content is kept.
const DOCS_KEPT: usize = 40;
/// Files the back button remembers.
const BACK_KEPT: usize = 20;
/// Visits of a file kept for its frecency.
const VISITS_KEPT: usize = 20;
/// Files remembered for frecency.
const VISITED_KEPT: usize = 200;

/// How a file is opened.
#[derive(Debug, Clone, Default)]
pub(crate) struct Open {
    /// The next file of the tree takes this tab (`R46`).
    pub(crate) preview: bool,
    pub(crate) entrance: Option<Entrance>,
    /// The line to land on, from 1.
    pub(crate) line: Option<usize>,
    pub(crate) symbol: Option<String>,
    /// A heading of the page.
    pub(crate) anchor: Option<String>,
    pub(crate) star: Option<String>,
    /// The back button returns to the file before.
    pub(crate) remember: bool,
    /// A click on its tab: its place is kept.
    pub(crate) from_tab: bool,
    /// Its folders open, the tree stays where it is (the file of the last visit).
    pub(crate) quiet: bool,
}

/// Files the system runs when they are opened.
fn runs_when_opened(path: &str) -> bool {
    const PROGRAMS: [&str; 24] = [
        "appref-ms",
        "application",
        "bat",
        "cmd",
        "com",
        "cpl",
        "exe",
        "hta",
        "jar",
        "js",
        "jse",
        "lnk",
        "msc",
        "msi",
        "msp",
        "pif",
        "ps1",
        "reg",
        "scr",
        "settingcontent-ms",
        "url",
        "vb",
        "vbs",
        "wsf",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| PROGRAMS.contains(&ext.to_ascii_lowercase().as_str()))
}

impl AppModel {
    pub(crate) fn ws_root(&self, cx: &gpui::App) -> Option<PathBuf> {
        self.workspace
            .read(cx)
            .root_path
            .as_ref()
            .map(|root| PathBuf::from(root.as_ref()))
    }

    fn ws_project(&self, cx: &gpui::App) -> Option<String> {
        self.workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
    }

    /// Reads the project the first time, and again when the project or the branch in view
    /// changed.
    pub(crate) fn ws_ensure(&mut self, cx: &mut Context<Self>) {
        let _ = self.ws_search_input(cx);
        self.ws_read_preferences(cx);
        let root = self.ws_root(cx);
        if root != self.workspace_v4.listed {
            self.ws_reset(root, cx);
        } else if std::mem::take(&mut self.workspace_v4.stale) {
            // Listed again, keeping the tabs, the editor and the place.
            self.ws_refresh(cx);
        }
        let branch = self.inspected_branch.clone();
        if branch != self.workspace_v4.view_branch {
            self.ws_view_branch(branch, cx);
        }
        if self.workspace_v4.current.is_none()
            && let Some(path) = self
                .workspace
                .read(cx)
                .active_relative_path
                .as_ref()
                .map(ToString::to_string)
        {
            self.ws_open(FileKey::project(path), Open::default(), cx);
        }
        self.ws_watch(cx);
    }

    fn ws_reset(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        // Typed text of the project left stays with it.
        self.ws_set_aside(cx);
        let state = &mut self.workspace_v4;
        state.epoch += 1;
        state.answered = Default::default();
        state.listing_running = false;
        state.listing_dirty = false;
        state.stale = false;
        state.read_errors.clear();
        state.revealed.clear();
        state.lenses.clear();
        state.picked = None;
        state.seek = None;
        state.stage = None;
        state.looking.replace(None);
        state.ticking.clear();
        // A search of the project left does not answer in this one.
        state.search_task = None;
        state.search_hits.clear();
        state.search_open = false;
        state.listed = root.clone();
        state.listing = Default::default();
        state.rows = Default::default();
        state.rows_stale = true;
        state.folders.clear();
        state.open_roots.clear();
        state.agents = AgentsInFiles::default();
        state.reading.clear();
        state.attention.clear();
        state.tabs.clear();
        state.current = None;
        state.back.clear();
        state.docs.clear();
        state.heads.clear();
        state.head_images.clear();
        state.changed.clear();
        state.band = None;
        state.reading.clear();
        state.authors.clear();
        state.notes.clear();
        state.diff = None;
        state.editing = None;
        state.view_branch = None;
        state.branch_files = None;
        state.history = None;
        state.read_tasks.clear();
        state.error = None;
        self.workspace_v4.database = None;
        self.ws_media_close(cx);
        self.ws_pdf_close(cx);
        if root.is_some() {
            self.ws_list(cx);
        }
    }

    /// Lists the files of the project again.
    pub(crate) fn ws_list(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.ws_root(cx) else {
            return;
        };
        let Some(backend) = self.workspace_v4.backend.clone() else {
            return;
        };
        // Agents write faster than a large repository is listed: finish one, then look again.
        if self.workspace_v4.listing_running {
            self.workspace_v4.listing_dirty = true;
            return;
        }
        self.workspace_v4.listing_running = true;
        self.workspace_v4.loading = self.workspace_v4.listing.entries.is_empty();
        let epoch = self.workspace_v4.epoch;
        let reply = backend.listing(root.clone());
        self.workspace_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |model, cx| {
                if model.workspace_v4.epoch != epoch {
                    return;
                }
                model.workspace_v4.listing_running = false;
                model.workspace_v4.loading = false;
                match reply {
                    Ok(mut listing) => {
                        model.workspace_v4.answered[0] = true;
                        let same = model.workspace_v4.listing == listing;
                        if model.workspace_v4.listing.entries == listing.entries {
                            listing.entries = Arc::clone(&model.workspace_v4.listing.entries);
                        }
                        model.workspace_v4.listing = listing;
                        model.workspace_v4.error = None;
                        model.workspace_v4.rows_stale |= !same;
                        model.ws_agents(cx);
                        model.ws_attention(cx);
                        match model.workspace_v4.current.clone() {
                            Some(key) => {
                                if std::mem::take(&mut model.workspace_v4.reveal_pending) {
                                    model.ws_reveal(&key, cx);
                                } else {
                                    model.ws_expand_to(&key, cx);
                                }
                                model.ws_load(key, cx);
                            }
                            None => model.ws_open_first(cx),
                        }
                    }
                    Err(error) => model.workspace_v4.error = Some(error),
                }
                if std::mem::take(&mut model.workspace_v4.listing_dirty) {
                    model.ws_list(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The project and branch an answer was asked for.
    fn ws_stamp(&self) -> (u64, Option<String>) {
        (
            self.workspace_v4.epoch,
            self.workspace_v4.view_branch.clone(),
        )
    }

    fn ws_is_late(&self, stamp: &(u64, Option<String>)) -> bool {
        *stamp != self.ws_stamp()
    }

    /// Reads again what may have changed on disk.
    pub(crate) fn ws_refresh(&mut self, cx: &mut Context<Self>) {
        self.workspace_v4.history = None;
        self.workspace_v4.read_errors.clear();
        self.ws_list(cx);
        if let Some(key) = self.workspace_v4.current.clone() {
            self.ws_load(key, cx);
        }
        self.ws_history(cx);
    }

    /// Keeps what was typed and not saved when the editor has to close (`R49`).
    pub(crate) fn ws_set_aside(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.workspace_v4.editing.take() else {
            return;
        };
        let text = editing.editor.read(cx).buffer.text().to_string();
        let Some(root) = self.workspace_v4.listed.clone() else {
            return;
        };
        if text == editing.original {
            return;
        }
        let name = editing.key.name().to_owned();
        self.workspace_v4.drafts.insert(
            (root, editing.key),
            Draft {
                base: editing.original,
                text,
            },
        );
        self.workspace_v4.close_warned = false;
        self.push_header_notice(
            HeaderNoticeKind::Notice,
            format!("Your changes to {name} are kept as a draft. Edit it again to get them back."),
            cx,
        );
    }

    /// On entering, the file the developer was on (`UF8`), else the read me.
    fn ws_open_first(&mut self, cx: &mut Context<Self>) {
        if self.workspace_v4.current.is_some() {
            return;
        }
        let exists = |path: &str| {
            self.workspace_v4
                .listing
                .entries
                .iter()
                .any(|entry| entry.path == path && !entry.folder)
        };
        let last = self
            .workspace_v4
            .visits
            .iter()
            .filter(|(path, _)| exists(path))
            .max_by_key(|(_, visits)| visits.iter().copied().max().unwrap_or(0))
            .map(|(path, _)| path.clone());
        let first = last.or_else(|| {
            ["README.md", "readme.md", "Readme.md"]
                .into_iter()
                .find(|path| exists(path))
                .map(str::to_owned)
        });
        if let Some(path) = first {
            self.ws_open(
                FileKey::project(path),
                Open {
                    quiet: true,
                    ..Open::default()
                },
                cx,
            );
        }
    }

    pub(crate) fn ws_agents(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(project)) =
            (self.workspace_v4.backend.clone(), self.ws_project(cx))
        else {
            return;
        };
        let reply = backend.agents(project);
        let epoch = self.workspace_v4.epoch;
        cx.spawn(async move |this, cx| {
            if let Ok(agents) = reply.await {
                let _ = this.update(cx, |model, cx| {
                    if model.workspace_v4.epoch == epoch {
                        model.workspace_v4.answered[1] = true;
                        model.ws_take_agents(agents, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn ws_take_agents(&mut self, agents: AgentsInFiles, cx: &mut Context<Self>) {
        if self.workspace_v4.agents == agents {
            return;
        }
        // A file let go by its execution says so for a moment.
        let released = self
            .workspace_v4
            .current
            .as_ref()
            .and_then(|key| {
                self.workspace_v4
                    .holder(key)
                    .map(|holder| (key.clone(), holder.agent.clone()))
            })
            .filter(|(key, _)| {
                !agents
                    .holders
                    .iter()
                    .any(|holder| holder.path.eq_ignore_ascii_case(&key.path))
            });
        let was_held = self
            .workspace_v4
            .current
            .as_ref()
            .is_some_and(|key| self.workspace_v4.holder(key).is_some());
        self.workspace_v4.agents = agents;
        // A file found held is followed from the start (`R47`).
        if !was_held
            && let Some(key) = self.workspace_v4.current.clone()
            && self.workspace_v4.holder(&key).is_some()
        {
            self.workspace_v4.follow = true;
            self.ws_follow_writer(&key);
        }
        if let Some((key, agent)) = released {
            self.workspace_v4.released = Some((key, agent, Instant::now()));
        }
        cx.notify();
    }

    /// Notes with Stars that need attention, from the Sky of the project.
    fn ws_attention(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(project)) =
            (self.workspace_v4.backend.clone(), self.ws_project(cx))
        else {
            return;
        };
        let reply = backend.sky(project, self.workspace_v4.view_branch.clone());
        let stamp = self.ws_stamp();
        cx.spawn(async move |this, cx| {
            let Ok(survey) = reply.await else {
                return;
            };
            let _ = this.update(cx, |model, cx| {
                if model.ws_is_late(&stamp) {
                    return;
                }
                use ikore_core::sky_ui::SkyStarState;
                model.workspace_v4.answered[2] = true;
                model.workspace_v4.coverage = survey.coverage;
                model.workspace_v4.attention = survey
                    .notes
                    .iter()
                    .filter_map(|note| {
                        let count = |state: SkyStarState| {
                            note.stars.iter().filter(|star| star.state == state).count() as u32
                        };
                        let (stale, aside, planned) = (
                            count(SkyStarState::Stale),
                            count(SkyStarState::Quarantined),
                            count(SkyStarState::Pending),
                        );
                        (stale + aside + planned > 0)
                            .then(|| (format!("observatory/{}", note.path), stale, aside, planned))
                    })
                    .collect();
                for note in &survey.notes {
                    let path = format!("observatory/{}", note.path);
                    // A Star that came back lights up where it is (`5.3`).
                    for star in &note.stars {
                        let was = model
                            .workspace_v4
                            .notes
                            .get(&path)
                            .and_then(|kept| kept.stars.get(&star.id))
                            .map(|kept| kept.state);
                        if was.is_some_and(|was| was == SkyStarState::Stale)
                            && star.state == SkyStarState::Verified
                        {
                            model.workspace_v4.flashed_star =
                                Some((star.id.clone(), Instant::now()));
                        }
                    }
                    let stars = note
                        .stars
                        .iter()
                        .map(|star| (star.id.clone(), star.clone()))
                        .collect::<HashMap<_, _>>();
                    let kept = model.workspace_v4.notes.get(&path).map(|n| (**n).clone());
                    let mut kept = kept.unwrap_or_default();
                    kept.stars = stars;
                    model.workspace_v4.notes.insert(path, Arc::new(kept));
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------------------------------------------------------------- opening

    /// A file another screen asked for.
    pub(crate) fn ws_show(&mut self, path: String, line: Option<usize>, cx: &mut Context<Self>) {
        self.ws_ensure(cx);
        self.ws_open(
            FileKey::project(path),
            Open {
                line,
                ..Open::default()
            },
            cx,
        );
    }

    /// Reads a file a page shows, without opening it.
    pub(crate) fn ws_prefetch(&mut self, key: FileKey, cx: &mut Context<Self>) {
        if !self.workspace_v4.docs.contains_key(&key)
            && !self.workspace_v4.read_tasks.contains_key(&key)
            && !self.workspace_v4.read_errors.contains_key(&key)
        {
            self.ws_load(key, cx);
        }
    }

    /// The note a Star mark in the code belongs to, opened on the Star.
    pub(crate) fn ws_open_star(&mut self, star: String, cx: &mut Context<Self>) {
        let note = self
            .workspace_v4
            .notes
            .iter()
            .find(|(_, note)| note.stars.contains_key(&star))
            .map(|(path, _)| path.clone());
        if let Some(path) = note {
            self.ws_open(
                FileKey::project(path),
                Open {
                    star: Some(star),
                    remember: true,
                    entrance: Some(Entrance::Follow),
                    ..Open::default()
                },
                cx,
            );
        }
    }

    pub(crate) fn ws_select_star(&mut self, star: String, cx: &mut Context<Self>) {
        self.workspace_v4.selected_star = Some(star);
        self.workspace_v4.panel_tab = PanelTab::Star;
        if self.context_rail_collapsed(cx) {
            self.set_context_rail_collapsed(false, cx);
        }
        cx.notify();
    }

    /// The filter of the data tree of one file.
    pub(crate) fn ws_filter_input(
        &mut self,
        key: &FileKey,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<crate::text_input::NativeTextInput> {
        if let Some((owner, input)) = &self.workspace_v4.data_filter
            && owner == key
        {
            return input.clone();
        }
        let words = match files::kind_of(key, b"") {
            files::Kind::Csv | files::Kind::Workbook | files::Kind::Database => "Filter rows",
            _ => "Filter keys and values",
        };
        let input = gpui::AppContext::new(cx, |cx| {
            crate::text_input::NativeTextInput::new(words, cx).compact()
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.workspace_v4.data_filter = Some((key.clone(), input.clone()));
        input
    }

    pub(crate) fn ws_open(&mut self, key: FileKey, how: Open, cx: &mut Context<Self>) {
        if let Some(editing) = &self.workspace_v4.editing
            && editing.key != key
        {
            if editing.editor.read(cx).buffer.text() != editing.original {
                let name = editing.key.name().to_owned();
                self.push_header_notice(
                    HeaderNoticeKind::Warning,
                    format!("Save or discard your changes to {name} before opening another file."),
                    cx,
                );
                return;
            }
            self.workspace_v4.editing = None;
        }
        let state = &mut self.workspace_v4;
        let previous = state.current.clone();
        let changed = previous.as_ref() != Some(&key);
        if changed {
            if how.remember
                && let Some(previous) = previous.clone()
            {
                state.back.push(previous);
                if state.back.len() > BACK_KEPT {
                    state.back.remove(0);
                }
            }
            state.revealed.clear();
            state.zip_selected = None;
            state.symbol_menu = false;
            state.selected_star = None;
            state.stage = None;
            state.picked = None;
            state.sheet = 0;
            state.table_sort = None;
            state.swipe = 0.5;
            if state.diff.as_ref().is_some_and(|diff| diff.key != key) {
                state.diff = None;
            }
        }
        let at = state.tabs.iter().position(|tab| tab.key == key);
        match at {
            Some(at) => {
                if !how.preview && !how.from_tab {
                    state.tabs[at].preview = false;
                }
            }
            None => {
                let tab = Tab {
                    key: key.clone(),
                    preview: how.preview,
                    entered: Instant::now(),
                };
                let replaced = how
                    .preview
                    .then(|| state.tabs.iter().position(|tab| tab.preview))
                    .flatten();
                match replaced {
                    Some(at) => state.tabs[at] = tab,
                    None => {
                        let after = previous
                            .as_ref()
                            .and_then(|p| state.tabs.iter().position(|tab| &tab.key == p))
                            .map_or(state.tabs.len(), |at| at + 1);
                        state.tabs.insert(after, tab);
                    }
                }
            }
        }
        if changed {
            state.entrance = how.entrance.unwrap_or(if how.from_tab {
                let index = |key: &FileKey| state.tabs.iter().position(|tab| &tab.key == key);
                match (previous.as_ref().and_then(index), index(&key)) {
                    (Some(before), Some(now)) if now < before => Entrance::Left,
                    _ => Entrance::Right,
                }
            } else {
                Entrance::Open
            });
            state.entrance_serial += 1;
        }
        state.current = Some(key.clone());
        // Going back never means staying.
        while state.back.last() == Some(&key) {
            state.back.pop();
        }
        if changed && let Some(at) = state.tabs.iter().position(|tab| tab.key == key) {
            state.tab_strip.scroll_to_item(at);
        }
        state.follow = state.holder(&key).is_some();
        if let Some(star) = &how.star {
            state.selected_star = Some(star.clone());
            state.panel_tab = PanelTab::Star;
        } else if state.panel_tab == PanelTab::Star && changed {
            state.panel_tab = PanelTab::File;
        }
        if !key.is_changes() && changed {
            self.ws_visit(&key);
        }
        if key.root == Root::Project && !key.is_changes() {
            self.workspace.update(cx, |workspace, _| {
                workspace.active_relative_path = Some(key.path.clone().into());
            });
        }
        if changed && !how.from_tab {
            if how.quiet {
                self.ws_expand_to(&key, cx);
            } else {
                self.workspace_v4.reveal_pending = self.workspace_v4.listing.entries.is_empty();
                self.ws_reveal(&key, cx);
            }
        }
        if changed && !how.from_tab {
            self.workspace_v4.body_scroll.set_offset(Default::default());
            self.workspace_v4
                .line_scroll
                .scroll_to_item(0, ScrollStrategy::Top);
        }
        let pending = (how.line, how.symbol, how.anchor, how.star);
        match self.workspace_v4.docs.get(&key) {
            Some(_) => {
                self.ws_land(&key, pending);
                // What changed on disk since it was read is read again.
                self.ws_load(key.clone(), cx);
            }
            None => self.ws_load_then(key.clone(), pending, cx),
        }
        self.ws_history(cx);
        cx.notify();
    }

    fn ws_load(&mut self, key: FileKey, cx: &mut Context<Self>) {
        self.ws_load_then(key, (None, None, None, None), cx);
    }

    fn ws_load_then(&mut self, key: FileKey, pending: Pending, cx: &mut Context<Self>) {
        if key.is_changes() {
            self.ws_heads_of_changes(cx);
            return;
        }
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            self.ws_load_from_tab(&key, cx);
            self.ws_land(&key, pending);
            return;
        };
        // Looking at a branch, every file of the project is that branch's.
        let branch = self
            .workspace_v4
            .view_branch
            .clone()
            .filter(|_| key.root == Root::Project);
        let reply = backend.read(root, key.clone(), branch);
        let stamp = self.ws_stamp();
        let task_key = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let read = match reply.await {
                Ok(file) => {
                    let key = key.clone();
                    Ok(cx
                        .background_executor()
                        .spawn(async move { files::read(key, file) })
                        .await)
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |model, cx| {
                if model.ws_is_late(&stamp) {
                    return;
                }
                model.workspace_v4.read_tasks.remove(&key);
                match read {
                    Ok(doc) => {
                        model.workspace_v4.read_errors.remove(&key);
                        model.ws_take(doc, cx);
                    }
                    Err(error) => {
                        model.ws_load_from_tab(&key, cx);
                        if !model.workspace_v4.docs.contains_key(&key) {
                            model
                                .workspace_v4
                                .read_errors
                                .insert(key.clone(), error.into());
                        }
                    }
                }
                model.ws_land(&key, pending);
                cx.notify();
            });
        });
        self.workspace_v4.read_tasks.insert(task_key, task);
    }

    /// The content of an open editor tab, when there is no file to read (a test, or a tab of a
    /// project that is not on this disk).
    fn ws_load_from_tab(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        if key.root != Root::Project {
            return;
        }
        let Some(file) = self.workspace.read(cx).tab(&key.path).map(|tab| {
            ikore_core::workspace_reading::ProjectFile {
                size: tab.content.len() as u64,
                modified_ms: 0,
                revision: tab.revision.clone(),
                bytes: tab.content.clone().into_bytes(),
            }
        }) else {
            return;
        };
        let doc = files::read(key.clone(), file);
        self.ws_take(doc, cx);
    }

    /// Reads the file from the disk again, whatever is shown of it.
    pub(crate) fn ws_read_again(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        self.ws_load(key.clone(), cx);
    }

    /// Shows a text of a file that is on its way to the disk.
    pub(crate) fn ws_show_text(&mut self, doc: files::Doc, cx: &mut Context<Self>) {
        self.ws_keep_doc(Arc::new(doc), cx);
    }

    pub(crate) fn ws_put_back(&mut self, doc: Arc<files::Doc>, cx: &mut Context<Self>) {
        self.ws_keep_doc(doc, cx);
    }

    fn ws_keep_doc(&mut self, doc: Arc<files::Doc>, cx: &mut Context<Self>) {
        let state = &mut self.workspace_v4;
        let key = doc.key.clone();
        // The page stays where it was read, whatever changed in it.
        if let Some((of, count, list)) = &mut state.page_list
            && *of == key
            && let Some(before) = state.docs.get(&key)
        {
            let top = list.logical_scroll_top();
            // A note has a head of its own above its blocks.
            let head = count.saturating_sub(before.blocks.len());
            let items = head + doc.blocks.len();
            let same = head
                + before
                    .blocks
                    .iter()
                    .zip(doc.blocks.iter())
                    .take_while(|(a, b)| a == b)
                    .count();
            let at = if top.item_ix <= same {
                top.item_ix
            } else {
                (top.item_ix + items).saturating_sub(*count)
            };
            list.splice(same..*count, items - same);
            list.scroll_to(gpui::ListOffset {
                item_ix: at,
                offset_in_item: top.offset_in_item,
            });
            *count = items;
        }
        state.docs.insert(key, doc);
        cx.notify();
    }

    /// Keeps a file that was read, and what lives beside it.
    pub(crate) fn ws_take(&mut self, doc: files::Doc, cx: &mut Context<Self>) {
        let key = doc.key.clone();
        // Ticks not saved yet are over what the disk says.
        if self.workspace_v4.ticking.contains_key(&key) {
            return;
        }
        let previous = self.workspace_v4.docs.get(&key).cloned();
        if previous
            .as_ref()
            .is_some_and(|previous| previous.revision == doc.revision && previous.kind == doc.kind)
        {
            return;
        }
        // A value shown is shown by its line: a new text hides them all again.
        if previous.is_some() && self.workspace_v4.current.as_ref() == Some(&key) {
            self.workspace_v4.revealed.clear();
        }
        // Lines that arrived since the last look glow (`5.3`).
        if let Some(previous) = previous.as_ref()
            && !previous.text.is_empty()
            && self.workspace_v4.holder(&key).is_some()
        {
            let lines = new_lines(&previous.text, &doc.text);
            if !lines.is_empty() {
                if self.workspace_v4.follow
                    && let Some(&last) = lines.iter().max()
                {
                    self.workspace_v4
                        .line_scroll
                        .scroll_to_item(last, ScrollStrategy::Center);
                }
                self.workspace_v4.arrived = Some(Arrived {
                    key: key.clone(),
                    lines,
                    at: Instant::now(),
                });
            }
        }
        // An agent wrote over what the developer is editing.
        if let Some(editing) = self.workspace_v4.editing.as_mut()
            && editing.key == key
            && editing.revision != doc.revision
            && !editing.saving
        {
            editing.conflict = Some(
                self.workspace_v4
                    .agents
                    .holders
                    .iter()
                    .find(|holder| holder.path.eq_ignore_ascii_case(&key.path))
                    .map_or_else(|| "Someone".to_owned(), |holder| holder.agent.clone()),
            );
        }
        if self.workspace_v4.docs.len() >= DOCS_KEPT {
            let open: HashSet<&FileKey> =
                self.workspace_v4.tabs.iter().map(|tab| &tab.key).collect();
            let gone: Vec<FileKey> = self
                .workspace_v4
                .docs
                .keys()
                .filter(|key| !open.contains(key))
                .cloned()
                .collect();
            for key in gone {
                self.workspace_v4.docs.remove(&key);
            }
        }
        self.ws_keep_doc(Arc::new(doc), cx);
        self.ws_beside(&key, cx);
        cx.notify();
    }

    /// The text at the last commit, the authors of the lines and the Stars of a note.
    fn ws_beside(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            return;
        };
        if key.root != Root::Project {
            return;
        }
        let Some(doc) = self.workspace_v4.docs.get(key).cloned() else {
            return;
        };
        let changed = self
            .workspace_v4
            .listing
            .git
            .changes
            .get(&key.path)
            .is_some_and(|change| *change == Change::Modified)
            || self.workspace_v4.holder(key).is_some()
            || (doc.kind == files::Kind::Image && self.workspace_v4.listing.git.repository);
        let binary = doc.text.is_empty() && doc.kind != files::Kind::Image;
        let stamp = self.ws_stamp();
        if changed && !binary {
            let reply = backend.at(root.clone(), "HEAD".into(), key.path.clone());
            let asked = stamp.clone();
            let path = key.path.clone();
            let picture = doc.kind == files::Kind::Image;
            cx.spawn(async move |this, cx| {
                if let Ok(Some(bytes)) = reply.await {
                    let _ = this.update(cx, |model, cx| {
                        if model.ws_is_late(&asked) {
                            return;
                        }
                        if picture {
                            if let (Some(image), pixels) = files::picture(&bytes) {
                                model.workspace_v4.head_images.insert(path, (image, pixels));
                            }
                        } else {
                            let key = FileKey::project(path.clone());
                            model
                                .workspace_v4
                                .heads
                                .insert(path, Arc::new(ikore_editor::decode::decode(&bytes).0));
                            model.ws_follow_writer(&key);
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let Some(project) = self.ws_project(cx) else {
            return;
        };
        if matches!(doc.kind, files::Kind::Code(_) | files::Kind::Markdown) {
            let reply = backend.authors(project.clone(), key.path.clone(), doc.text.to_string());
            let path = key.path.clone();
            let asked = stamp.clone();
            cx.spawn(async move |this, cx| {
                if let Ok(Some(authors)) = reply.await {
                    let _ = this.update(cx, |model, cx| {
                        if model.ws_is_late(&asked) {
                            return;
                        }
                        model.workspace_v4.authors.insert(path, Arc::new(authors));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        if doc.kind == files::Kind::Note
            && let Some(note) = note_id(&doc)
        {
            let reply = backend.note(project, note, self.workspace_v4.view_branch.clone());
            let path = key.path.clone();
            cx.spawn(async move |this, cx| {
                if let Ok(record) = reply.await {
                    let _ = this.update(cx, |model, cx| {
                        if model.ws_is_late(&stamp) {
                            return;
                        }
                        let mut kept = model
                            .workspace_v4
                            .notes
                            .get(&path)
                            .map(|n| (**n).clone())
                            .unwrap_or_default();
                        kept.words = record.words;
                        kept.by_hand = record.by_hand;
                        model.workspace_v4.notes.insert(path, Arc::new(kept));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// While following, the view keeps to the last line the holder wrote.
    fn ws_follow_writer(&mut self, key: &FileKey) {
        let state = &self.workspace_v4;
        if !state.follow || state.current.as_ref() != Some(key) || state.holder(key).is_none() {
            return;
        }
        let (Some(head), Some(doc)) = (state.heads.get(&key.path), state.docs.get(key)) else {
            return;
        };
        if let Some(&last) = new_lines(head, &doc.text).iter().max() {
            state
                .line_scroll
                .scroll_to_item(last, ScrollStrategy::Center);
        }
    }

    /// Lands on the line, symbol, heading or Star asked for.
    fn ws_land(&mut self, key: &FileKey, (line, symbol, anchor, star): Pending) {
        let Some(doc) = self.workspace_v4.docs.get(key).cloned() else {
            return;
        };
        let line = symbol
            .as_deref()
            .and_then(|symbol| {
                symbol
                    .parse::<usize>()
                    .ok()
                    .or_else(|| find_symbol(&doc.symbols, symbol).map(|found| found.line))
            })
            .or(line)
            .or_else(|| {
                let anchor = anchor_of(anchor.as_deref()?);
                doc.blocks.iter().find_map(|block| match block {
                    Block::Heading {
                        anchor: own, line, ..
                    } if *own == anchor => Some(*line),
                    _ => None,
                })
            })
            .or_else(|| {
                let star = star.as_deref()?;
                doc.stars
                    .iter()
                    .find(|each| each.id == star)
                    .map(|each| each.line)
            });
        if star.is_some() {
            self.workspace_v4.flashed_star = star.map(|id| (id, Instant::now()));
        }
        let Some(line) = line else {
            return;
        };
        self.workspace_v4.target = Some(Target {
            key: key.clone(),
            line,
            at: Instant::now(),
        });
        let mode = self.workspace_v4.mode_of(&doc);
        if reads_by_line(&doc, mode) {
            self.workspace_v4
                .line_scroll
                .scroll_to_item(line.saturating_sub(1), ScrollStrategy::Center);
        } else {
            let at = doc
                .blocks
                .iter()
                .rposition(|block| block.line() <= line)
                .unwrap_or(0);
            if let Some((_, items, list)) = &self.workspace_v4.page_list {
                list.scroll_to(gpui::ListOffset {
                    // Below the head of a note.
                    item_ix: at + items.saturating_sub(doc.blocks.len()),
                    offset_in_item: gpui::px(0.0),
                });
            }
        }
    }

    pub(crate) fn ws_select_tab(&mut self, key: FileKey, cx: &mut Context<Self>) {
        self.ws_open(
            key,
            Open {
                from_tab: true,
                ..Open::default()
            },
            cx,
        );
    }

    pub(crate) fn ws_pin(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .workspace_v4
            .tabs
            .iter_mut()
            .find(|tab| &tab.key == key)
        {
            tab.preview = false;
            cx.notify();
        }
    }

    pub(crate) fn ws_close_tab(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        if let Some(editing) = &self.workspace_v4.editing
            && &editing.key == key
            && editing.editor.read(cx).buffer.text() != editing.original
        {
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                format!("{} has changes that are not saved.", key.name()),
                cx,
            );
            return;
        }
        let Some(at) = self
            .workspace_v4
            .tabs
            .iter()
            .position(|tab| &tab.key == key)
        else {
            return;
        };
        self.workspace_v4.tabs.remove(at);
        if self
            .workspace_v4
            .media
            .as_ref()
            .is_some_and(|media| media.key == *key)
        {
            self.ws_media_close(cx);
        }
        if self
            .workspace_v4
            .pdf
            .as_ref()
            .is_some_and(|pdf| pdf.key == *key)
        {
            self.ws_pdf_close(cx);
        }
        self.ws_hold_tabs(at);
        if self
            .workspace_v4
            .editing
            .as_ref()
            .is_some_and(|editing| &editing.key == key)
        {
            self.workspace_v4.editing = None;
        }
        if key.root == Root::Project && self.workspace.read(cx).tab(&key.path).is_some() {
            self.close_workspace_tab(&key.path, cx);
        }
        if self.workspace_v4.current.as_ref() == Some(key) {
            self.workspace_v4.current = None;
            let next = self
                .workspace_v4
                .tabs
                .get(at.min(self.workspace_v4.tabs.len().saturating_sub(1)))
                .map(|tab| tab.key.clone());
            match next {
                Some(next) => self.ws_select_tab(next, cx),
                None => {
                    self.workspace.update(cx, |workspace, _| {
                        workspace.active_relative_path = None;
                    });
                }
            }
        }
        cx.notify();
    }

    /// After closing tab `at` with the pointer on the strip, the tabs stay lined up with it:
    /// the next one to the right comes under it, or, past the last, the one to the left does
    /// when there are tabs scrolled away on that side.
    fn ws_hold_tabs(&mut self, at: usize) {
        let state = &mut self.workspace_v4;
        if !state.tabs_hovered {
            return;
        }
        let room = f32::from(state.tab_strip.bounds().size.width);
        let mut down = -f32::from(state.tab_strip.offset().x);
        if at >= state.tabs.len() && down >= super::TAB_WIDTH {
            down -= super::TAB_WIDTH;
            state
                .tab_strip
                .set_offset(gpui::point(gpui::px(-down), gpui::px(0.0)));
        }
        let tabs = state.tabs.len() as f32 * super::TAB_WIDTH;
        state.tab_tail = (down + room - tabs).max(0.0);
        if down <= 0.0 {
            state.tab_tail = 0.0;
        }
    }

    pub(crate) fn ws_back(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.workspace_v4.back.pop() else {
            return;
        };
        self.ws_open(
            key,
            Open {
                entrance: Some(Entrance::Back),
                ..Open::default()
            },
            cx,
        );
    }

    /// A link of a page: a heading, another file, a web address.
    pub(crate) fn ws_follow(
        &mut self,
        from: &FileKey,
        target: &str,
        wiki: bool,
        cx: &mut Context<Self>,
    ) {
        let target = target.trim();
        if target.starts_with("http://") || target.starts_with("https://") {
            cx.open_url(target);
            return;
        }
        if let Some(anchor) = target.strip_prefix('#') {
            self.ws_open(
                from.clone(),
                Open {
                    anchor: Some(anchor.to_owned()),
                    ..Open::default()
                },
                cx,
            );
            return;
        }
        let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
        match self.ws_resolve(from, path, wiki) {
            Some(key) => self.ws_open(
                key,
                Open {
                    anchor: (!anchor.is_empty()).then(|| anchor.to_owned()),
                    entrance: Some(Entrance::Follow),
                    remember: true,
                    ..Open::default()
                },
                cx,
            ),
            None => self.push_header_notice(
                HeaderNoticeKind::Warning,
                format!("{target} is not in this project."),
                cx,
            ),
        }
    }

    /// The file a link names: beside the page, from the root, or by its name in a wiki.
    pub(crate) fn ws_resolve(&self, from: &FileKey, target: &str, wiki: bool) -> Option<FileKey> {
        let listing = &self.workspace_v4.listing;
        let files: Vec<&str> = match from.root {
            Root::Project => listing
                .entries
                .iter()
                .filter(|entry| !entry.folder)
                .map(|entry| entry.path.as_str())
                .collect(),
            root => listing
                .roots
                .iter()
                .find(|extra| extra.root == root)
                .map(|extra| extra.files.iter().map(String::as_str).collect())
                .unwrap_or_default(),
        };
        let exists = |path: &str| files.contains(&path);
        let key = |path: String| FileKey {
            root: from.root,
            path,
        };
        if wiki {
            let name = target.replace(' ', "-").to_lowercase();
            let name = name.split('|').next().unwrap_or(&name).to_owned();
            return files
                .iter()
                .find(|file| {
                    let stem = file.rsplit('/').next().unwrap_or(file);
                    stem.trim_end_matches(".md").to_lowercase() == name
                        || stem.to_lowercase() == name
                })
                .map(|file| key((*file).to_owned()));
        }
        let mut parts: Vec<&str> = if target.starts_with('/') {
            Vec::new()
        } else {
            from.folder().split('/').filter(|p| !p.is_empty()).collect()
        };
        for part in target.trim_start_matches('/').split('/') {
            match part {
                ".." => {
                    parts.pop();
                }
                "." | "" => {}
                part => parts.push(part),
            }
        }
        let joined = parts.join("/");
        if exists(&joined) {
            return Some(key(joined));
        }
        let rooted = target.trim_start_matches("./").trim_start_matches('/');
        exists(rooted).then(|| key(rooted.to_owned()))
    }

    /// The note of the Sky a `[[name]]` leads to.
    pub(crate) fn ws_note_named(&mut self, name: &str, cx: &mut Context<Self>) {
        let found = self
            .workspace_v4
            .listing
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .find(|path| {
                path.starts_with("observatory/")
                    && path
                        .rsplit('/')
                        .next()
                        .is_some_and(|stem| stem.trim_end_matches(".md") == name)
            })
            .map(str::to_owned);
        if let Some(path) = found {
            self.ws_open(
                FileKey::project(path),
                Open {
                    entrance: Some(Entrance::Follow),
                    remember: true,
                    ..Open::default()
                },
                cx,
            );
        }
    }

    pub(crate) fn ws_coordinate(&mut self, coordinate: &str, cx: &mut Context<Self>) {
        let (path, symbol) = files::split_coordinate(coordinate);
        let path = path.to_owned();
        let symbol = symbol.map(str::to_owned);
        self.ws_open(
            FileKey::project(path),
            Open {
                symbol,
                entrance: Some(Entrance::Follow),
                remember: true,
                ..Open::default()
            },
            cx,
        );
    }

    // ---------------------------------------------------------------- tree

    pub(crate) fn ws_reveal(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        self.ws_expand_to(key, cx);
        if let Some(at) = self
            .workspace_v4
            .rows
            .iter()
            .position(|row| row.key() == Some(key))
        {
            self.workspace_v4.tree_focus = at;
            // In sight, it stays where it is. Else it comes to the middle, by whole rows: the last
            // of Highlighted is cut right above the tree, and two halves would read as one line.
            let handle = &self.workspace_v4.tree_scroll;
            let (height, down) = {
                let base = &handle.0.borrow().base_handle;
                (
                    f32::from(base.bounds().size.height),
                    -f32::from(base.offset().y),
                )
            };
            let top = at as f32 * super::ROW_HEIGHT;
            let in_sight = height > 0.0 && top >= down && top + super::ROW_HEIGHT <= down + height;
            if !in_sight {
                let above = if height > 0.0 {
                    (height / super::ROW_HEIGHT / 2.0) as usize
                } else {
                    3
                };
                handle.scroll_to_item_strict_with_offset(at, ScrollStrategy::Top, above);
            }
        }
    }

    /// Opens the folders above a file.
    pub(crate) fn ws_expand_to(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        // Whether a folder is open by default depends on how many files there are now.
        self.ws_rows(cx);
        match key.root {
            Root::Project => {
                let files = self.workspace_v4.project_files;
                let mut above = String::new();
                let parts: Vec<String> = key.folder().split('/').map(str::to_owned).collect();
                for part in parts.iter().filter(|part| !part.is_empty()) {
                    above = if above.is_empty() {
                        part.clone()
                    } else {
                        format!("{above}/{part}")
                    };
                    // An ignored folder is closed until it is opened, and its content is listed
                    // then: what is under it comes into the tree with it.
                    if self.ws_is_ignored_folder(&above) {
                        if !self.workspace.read(cx).folders.toggled.contains(&above) {
                            let path = above.clone();
                            self.workspace
                                .update(cx, |workspace, _| workspace.folders.toggle(&path));
                            self.workspace_v4.rows_stale = true;
                        }
                        if !self.workspace_v4.folders.contains_key(&above) {
                            self.ws_list_folder(above.clone(), cx);
                            break;
                        }
                        continue;
                    }
                    let open = tree::expanded(&self.workspace.read(cx).folders, &above, files);
                    if !open {
                        let path = above.clone();
                        self.workspace
                            .update(cx, |workspace, _| workspace.folders.toggle(&path));
                        self.workspace_v4.rows_stale = true;
                    }
                }
                self.workspace_v4.closed_roots.remove(&Root::Project);
            }
            root => {
                let mut above = String::new();
                for part in key.folder().split('/').filter(|part| !part.is_empty()) {
                    above = if above.is_empty() {
                        part.to_owned()
                    } else {
                        format!("{above}/{part}")
                    };
                    self.workspace_v4.open_roots.insert((root, above.clone()));
                }
                if key.path.contains("/ADRs/") {
                    self.workspace_v4
                        .open_roots
                        .insert((root, "#decisions".into()));
                }
                self.workspace_v4.closed_roots.remove(&root);
                self.workspace_v4.rows_stale = true;
            }
        }
        self.ws_rows(cx);
    }

    /// The rows of the tree, built when they are stale.
    pub(crate) fn ws_rows(&mut self, cx: &mut Context<Self>) {
        if !self.workspace_v4.rows_stale {
            return;
        }
        let title = self
            .ws_root(cx)
            .and_then(|root| root.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "project".into());
        let folders = self.workspace.read(cx).folders.clone();
        let state = &mut self.workspace_v4;
        // Files come and go by themselves: the row looked at stays where it is (`steady.rs`).
        let handle = state.tree_scroll.0.borrow().base_handle.clone();
        let offset = handle.offset();
        let down = -f32::from(offset.y);
        let looked = state
            .tree_eye
            .as_ref()
            .filter(|_| state.tree_hovered)
            .and_then(|eye| state.rows.iter().position(|row| row == eye))
            .or_else(|| (down > 0.0).then_some((down / super::ROW_HEIGHT) as usize))
            .and_then(|at| state.rows.get(at).map(|row| (at, row.clone())));
        state.rebuild_rows(&title, &folders);
        if let Some((at, row)) = looked
            && let Some(now) = state.rows.iter().position(|each| *each == row)
            && now != at
        {
            let down = (down + (now as f32 - at as f32) * super::ROW_HEIGHT).max(0.0);
            handle.set_offset(gpui::point(offset.x, gpui::px(-down)));
        }
    }

    /// A folder Git ignores, or one inside it.
    fn ws_is_ignored_folder(&self, path: &str) -> bool {
        let state = &self.workspace_v4;
        let inside = state.folders.values().flatten();
        state
            .listing
            .entries
            .iter()
            .any(|entry| entry.folder && entry.ignored && entry.path == path)
            || inside
                .into_iter()
                .any(|entry| entry.folder && entry.path == path)
    }

    /// Lists what is in an ignored folder; the file being read is shown once it is there.
    fn ws_list_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            return;
        };
        let epoch = self.workspace_v4.epoch;
        let reply = backend.folder(root, path.clone());
        cx.spawn(async move |this, cx| {
            let Ok(entries) = reply.await else {
                return;
            };
            let _ = this.update(cx, |model, cx| {
                if model.workspace_v4.epoch != epoch {
                    return;
                }
                let under = format!("{path}/");
                model.workspace_v4.folders.insert(path, entries);
                model.workspace_v4.rows_stale = true;
                let reading = model.workspace_v4.current.clone();
                if let Some(key) =
                    reading.filter(|key| key.root == Root::Project && key.path.starts_with(&under))
                {
                    model.ws_reveal(&key, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn ws_toggle_folder(&mut self, root: Root, path: String, cx: &mut Context<Self>) {
        if root == Root::Project {
            self.workspace
                .update(cx, |workspace, _| workspace.folders.toggle(&path));
            if self.ws_is_ignored_folder(&path) && !self.workspace_v4.folders.contains_key(&path) {
                self.ws_list_folder(path, cx);
            }
        } else if !self.workspace_v4.open_roots.remove(&(root, path.clone())) {
            self.workspace_v4.open_roots.insert((root, path));
        }
        self.workspace_v4.rows_stale = true;
        cx.notify();
    }

    pub(crate) fn ws_toggle_root(&mut self, root: Root, cx: &mut Context<Self>) {
        if !self.workspace_v4.closed_roots.remove(&root) {
            self.workspace_v4.closed_roots.insert(root);
        }
        self.workspace_v4.rows_stale = true;
        cx.notify();
    }

    pub(crate) fn ws_collapse_all(&mut self, cx: &mut Context<Self>) {
        let files = self.workspace_v4.project_files;
        let open: Vec<String> = self
            .workspace_v4
            .rows
            .iter()
            .filter_map(|row| match row {
                tree::Row::Folder {
                    root: Root::Project,
                    path,
                    open: true,
                    ..
                } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.workspace.update(cx, |workspace, _| {
            for path in open {
                let default = files <= crate::file_tree::EXPAND_ALL_MAX_FILES;
                if default {
                    workspace.folders.toggled.insert(path);
                } else {
                    workspace.folders.toggled.remove(&path);
                }
            }
        });
        self.workspace_v4.open_roots.clear();
        self.workspace_v4.rows_stale = true;
        cx.notify();
    }

    pub(crate) fn ws_toggle_group(&mut self, group: Group, cx: &mut Context<Self>) {
        if !self.workspace_v4.closed_groups.remove(&group) {
            self.workspace_v4.closed_groups.insert(group);
        }
        self.ws_write_preferences();
        cx.notify();
    }

    // ---------------------------------------------------------------- modes and diffs

    pub(crate) fn ws_set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        self.workspace_v4
            .modes
            .insert(doc.kind.name().to_owned(), mode);
        self.workspace_v4.page_list = None;
        self.ws_write_preferences();
        cx.notify();
    }

    /// What changed since the last commit, or between this branch and the one in view.
    pub(crate) fn ws_toggle_diff(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.workspace_v4.current.clone() else {
            return;
        };
        if self
            .workspace_v4
            .diff
            .as_ref()
            .is_some_and(|diff| diff.key == key)
        {
            self.workspace_v4.diff = None;
            cx.notify();
            return;
        }
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        if super::backend::is_environment(&key.path) {
            self.ws_no_env_diff(cx);
            return;
        }
        if let Some(branch) = self.workspace_v4.view_branch.clone() {
            let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
            else {
                return;
            };
            let current = self
                .workspace_v4
                .branch_name()
                .unwrap_or_else(|| "this branch".into());
            let reply = backend.at(root, "HEAD".into(), key.path.clone());
            let stamp = self.ws_stamp();
            cx.spawn(async move |this, cx| {
                let base = reply.await.ok().flatten().unwrap_or_default();
                let _ = this.update(cx, |model, cx| {
                    if model.ws_is_late(&stamp) {
                        return;
                    }
                    model.workspace_v4.diff = Some(DiffView {
                        key,
                        left_label: current,
                        right_label: branch,
                        left: Arc::new(ikore_editor::decode::decode(&base).0),
                        right: Arc::clone(&doc.text),
                        open: HashSet::new(),
                    });
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(base) = self.workspace_v4.heads.get(&key.path).cloned() else {
            return;
        };
        self.workspace_v4.diff = Some(DiffView {
            key,
            left_label: "last commit".into(),
            right_label: "now".into(),
            left: base,
            right: Arc::clone(&doc.text),
            open: HashSet::new(),
        });
        cx.notify();
    }

    /// The change one commit made to the current file.
    pub(crate) fn ws_show_commit(&mut self, sha: String, cx: &mut Context<Self>) {
        let (Some(root), Some(backend), Some(key)) = (
            self.ws_root(cx),
            self.workspace_v4.backend.clone(),
            self.workspace_v4.current.clone(),
        ) else {
            return;
        };
        if super::backend::is_environment(&key.path) {
            self.ws_no_env_diff(cx);
            return;
        }
        let stamp = self.ws_stamp();
        let before = backend.at(root.clone(), format!("{sha}~1"), key.path.clone());
        let after = backend.at(root, sha.clone(), key.path.clone());
        cx.spawn(async move |this, cx| {
            let before = before.await.ok().flatten().unwrap_or_default();
            let after = after.await.ok().flatten().unwrap_or_default();
            let _ = this.update(cx, |model, cx| {
                if model.ws_is_late(&stamp) || model.workspace_v4.current.as_ref() != Some(&key) {
                    return;
                }
                model.workspace_v4.diff = Some(DiffView {
                    key,
                    left_label: format!("before {sha}"),
                    right_label: sha.clone(),
                    left: Arc::new(ikore_editor::decode::decode(&before).0),
                    right: Arc::new(ikore_editor::decode::decode(&after).0),
                    open: HashSet::new(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn ws_no_env_diff(&mut self, cx: &mut Context<Self>) {
        self.push_header_notice(
            HeaderNoticeKind::Notice,
            "Values stay hidden, so environment files have no diff here.",
            cx,
        );
    }

    fn ws_heads_of_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            return;
        };
        let changed: Vec<String> = self
            .workspace_v4
            .listing
            .git
            .changes
            .iter()
            .filter(|(path, change)| {
                **change != Change::Deleted && !super::backend::is_environment(path)
            })
            .map(|(path, _)| path.clone())
            .take(30)
            .collect();
        let stamp = self.ws_stamp();
        for path in changed {
            let key = FileKey::project(path.clone());
            if !self.workspace_v4.docs.contains_key(&key) {
                self.ws_load(key, cx);
            }
            let reply = backend.at(root.clone(), "HEAD".into(), path.clone());
            let asked = stamp.clone();
            cx.spawn(async move |this, cx| {
                let bytes = reply.await.ok().flatten().unwrap_or_default();
                let _ = this.update(cx, |model, cx| {
                    if model.ws_is_late(&asked) {
                        return;
                    }
                    model
                        .workspace_v4
                        .heads
                        .insert(path, Arc::new(ikore_editor::decode::decode(&bytes).0));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn ws_history(&mut self, cx: &mut Context<Self>) {
        if self.workspace_v4.panel_tab != PanelTab::History {
            return;
        }
        let (Some(root), Some(backend), Some(project), Some(key)) = (
            self.ws_root(cx),
            self.workspace_v4.backend.clone(),
            self.ws_project(cx),
            self.workspace_v4.current.clone(),
        ) else {
            return;
        };
        if key.root != Root::Project
            || key.is_changes()
            || self
                .workspace_v4
                .history
                .as_ref()
                .is_some_and(|(path, _)| *path == key.path)
        {
            return;
        }
        let path = key.path.clone();
        let reply = backend.history(root, project, path.clone());
        let epoch = self.workspace_v4.epoch;
        cx.spawn(async move |this, cx| {
            let commits = reply.await.unwrap_or_default();
            let _ = this.update(cx, |model, cx| {
                if model.workspace_v4.epoch != epoch {
                    return;
                }
                model.workspace_v4.history = Some((path, Arc::new(commits)));
                cx.notify();
            });
        })
        .detach();
    }

    // ---------------------------------------------------------------- branch

    /// Looks at another branch without going there (`N187`, `R54`).
    pub(crate) fn ws_view_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        self.ws_set_aside(cx);
        self.workspace_v4.read_tasks.clear();
        self.workspace_v4.read_errors.clear();
        self.workspace_v4.revealed.clear();
        self.workspace_v4.view_branch = branch.clone();
        self.workspace_v4.branch_files = None;
        self.workspace_v4.branch_menu = false;
        self.workspace_v4.diff = None;
        self.workspace_v4.docs.clear();
        self.workspace_v4.page_list = None;
        self.workspace_v4.rows_stale = true;
        let current = self.workspace_v4.current.clone();
        let (Some(branch), Some(root), Some(backend)) =
            (branch, self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            if let Some(key) = current {
                self.ws_load(key, cx);
            }
            cx.notify();
            return;
        };
        let reply = backend.branch_files(root, branch.clone());
        let stamp = self.ws_stamp();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |model, cx| {
                if model.ws_is_late(&stamp) {
                    return;
                }
                match reply {
                    Ok(files) => model.workspace_v4.branch_files = Some(files),
                    Err(error) => {
                        model.push_header_notice(HeaderNoticeKind::Warning, error, cx);
                    }
                }
                model.workspace_v4.rows_stale = true;
                if let Some(key) = model.workspace_v4.current.clone() {
                    model.ws_load(key, cx);
                }
                cx.notify();
            });
        })
        .detach();
        self.ws_attention(cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- live

    /// Keeps looking at the files while the screen is in view.
    fn ws_watch(&mut self, cx: &mut Context<Self>) {
        if self.workspace_v4.live_task.is_some() || self.workspace_v4.backend.is_none() {
            return;
        }
        self.workspace_v4.live_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_EVERY).await;
                let watching = this.update(cx, |model, cx| {
                    if model.active_view() != AppView::Workspace {
                        model.workspace_v4.live_task = None;
                        return false;
                    }
                    model.ws_tick(cx);
                    true
                });
                if !matches!(watching, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub(crate) fn ws_tick(&mut self, cx: &mut Context<Self>) {
        self.ws_agents(cx);
        let Some(key) = self.workspace_v4.current.clone() else {
            return;
        };
        if self.workspace_v4.holder(&key).is_some() {
            self.ws_load(key, cx);
        }
    }

    /// The files of the project changed on disk.
    pub(crate) fn ws_changed(&mut self, cx: &mut Context<Self>) {
        if self.workspace_v4.listed.is_none() {
            return;
        }
        if self.active_view() != AppView::Workspace {
            // Read again on the next visit.
            self.workspace_v4.stale = true;
            return;
        }
        self.ws_refresh(cx);
    }

    // ---------------------------------------------------------------- visits

    pub(crate) fn ws_visit(&mut self, key: &FileKey) {
        let now = self.workspace_v4.now();
        let visits = self.workspace_v4.visits.entry(key.id()).or_default();
        visits.insert(0, now);
        visits.truncate(VISITS_KEPT);
        if self.workspace_v4.visits.len() > VISITED_KEPT
            && let Some(oldest) = self
                .workspace_v4
                .visits
                .iter()
                .min_by_key(|(_, visits)| visits.first().copied().unwrap_or(0))
                .map(|(path, _)| path.clone())
        {
            self.workspace_v4.visits.remove(&oldest);
        }
        self.ws_write_preferences();
    }

    fn visits_key(&self) -> Option<String> {
        self.workspace_v4
            .listed
            .as_ref()
            .map(|root| format!("workspace.v4.visits:{}", root.display()))
    }

    fn ws_read_preferences(&mut self, cx: &mut Context<Self>) {
        if !self.workspace_v4.preferences_read {
            self.workspace_v4.preferences_read = true;
            if let Some(modes) = self.read_ui_preference("workspace.v4.modes") {
                for (kind, mode) in
                    serde_json::from_str::<Vec<(String, u8)>>(&modes).unwrap_or_default()
                {
                    let mode = match mode {
                        1 => Mode::Source,
                        2 => Mode::Tree,
                        3 => Mode::Compare,
                        _ => Mode::Formatted,
                    };
                    self.workspace_v4.modes.insert(kind, mode);
                }
            }
            if let Some((share, closed)) = self
                .read_ui_preference("workspace.v4.explorer")
                .and_then(|text| serde_json::from_str::<(Option<f32>, Vec<String>)>(&text).ok())
            {
                self.workspace_v4.highlight_share = share.map(|share| share.clamp(0.1, 0.85));
                self.workspace_v4.closed_groups = Group::ALL
                    .into_iter()
                    .filter(|group| closed.iter().any(|name| *name == format!("{group:?}")))
                    .collect();
            }
        }
        if self.ws_root(cx) != self.workspace_v4.listed
            && let Some(root) = self.ws_root(cx)
        {
            self.workspace_v4.visits = self
                .read_ui_preference(&format!("workspace.v4.visits:{}", root.display()))
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
        }
    }

    pub(crate) fn ws_write_preferences(&mut self) {
        if self.workspace_v4.fixed_now.is_some() {
            return;
        }
        let modes: Vec<(String, u8)> = self
            .workspace_v4
            .modes
            .iter()
            .map(|(kind, mode)| {
                let mode = match mode {
                    Mode::Formatted => 0,
                    Mode::Source => 1,
                    Mode::Tree => 2,
                    Mode::Compare => 3,
                };
                (kind.clone(), mode)
            })
            .collect();
        if let Ok(text) = serde_json::to_string(&modes) {
            self.persist_ui_preference("workspace.v4.modes", &text);
        }
        let closed: Vec<String> = self
            .workspace_v4
            .closed_groups
            .iter()
            .map(|group| format!("{group:?}"))
            .collect();
        if let Ok(text) = serde_json::to_string(&(self.workspace_v4.highlight_share, closed)) {
            self.persist_ui_preference("workspace.v4.explorer", &text);
        }
        if let Some(key) = self.visits_key()
            && let Ok(text) = serde_json::to_string(&self.workspace_v4.visits)
        {
            self.persist_ui_preference(&key, &text);
        }
    }

    // ---------------------------------------------------------------- outward and arrivals

    pub(crate) fn ws_copy_path(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(key.path.clone()));
        self.set_status_message("Path copied");
        cx.notify();
    }

    pub(crate) fn ws_open_externally(
        &mut self,
        key: &FileKey,
        reveal: bool,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .ws_root(cx)
            .zip(self.workspace_v4.backend.clone())
            .and_then(|(root, backend)| backend.externally(root, key.clone()));
        match path {
            Some(path) if reveal => cx.reveal_path(&path),
            // A file of a repository is never run from the reading room.
            Some(path) if runs_when_opened(&key.path) => {
                cx.reveal_path(&path);
                self.push_header_notice(
                    HeaderNoticeKind::Notice,
                    format!(
                        "{} is a program: it is shown in its folder, not run.",
                        key.name()
                    ),
                    cx,
                );
            }
            Some(path) => cx.open_with_system(&path),
            None => self.push_header_notice(
                HeaderNoticeKind::Warning,
                format!("{} is not on this disk.", key.name()),
                cx,
            ),
        }
    }

    pub(crate) fn ws_open_in_browser(&mut self, key: &FileKey, cx: &mut Context<Self>) {
        let path = self
            .ws_root(cx)
            .zip(self.workspace_v4.backend.clone())
            .and_then(|(root, backend)| backend.externally(root, key.clone()));
        if let Some(path) = path {
            let path = path.to_string_lossy().replace('\\', "/");
            let path = path.trim_start_matches("//?/");
            cx.open_url(&format!("file:///{}", path.replace(' ', "%20")));
        }
    }

    /// The run that holds or wrote the current file, in the Logs.
    pub(crate) fn ws_to_logs(&mut self, execution: String, cx: &mut Context<Self>) {
        self.select_view(AppView::Logs, cx);
        self.want_log(crate::logs_v4::Wanted::Execution(execution), cx);
    }

    pub(crate) fn ws_to_pulsations(&mut self, execution: String, cx: &mut Context<Self>) {
        self.select_view(AppView::Pulsations, cx);
        self.pulsations.update(cx, |pulsations, _| {
            pulsations.active_pulsation_id = Some(execution.into());
        });
        cx.notify();
    }

    pub(crate) fn ws_to_observatory(&mut self, cx: &mut Context<Self>) {
        self.select_view(AppView::Vault, cx);
    }

    pub(crate) fn ws_to_canvas(&mut self, cx: &mut Context<Self>) {
        self.select_view(AppView::Agents, cx);
    }

    /// Where the developer was when a file was opened from another screen (`N189`).
    pub(crate) fn ws_arrive_from(&mut self, from: AppView, label: String) {
        if from == AppView::Workspace {
            return;
        }
        self.workspace_v4.arrival = Some(Arrival {
            from,
            label,
            at: Instant::now(),
        });
    }

    pub(crate) fn ws_leave_visit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(arrival) = self.workspace_v4.arrival.take() else {
            return;
        };
        self.dispatch_ui_command(
            crate::shell_commands::UiCommand::Navigate(arrival.from),
            "workspace-back",
            window,
            cx,
        );
    }

    /// Escape, one level at a time: menus and search, a diff, a clean editor, the way back.
    pub(crate) fn ws_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let state = &mut self.workspace_v4;
        if state.branch_menu || state.symbol_menu {
            state.branch_menu = false;
            state.symbol_menu = false;
        } else if state.search_open {
            self.ws_clear_search(cx);
        } else if state.stage.is_some() {
            state.stage = None;
        } else if state.seek.is_some() {
            state.seek = None;
        } else if state
            .picked
            .as_ref()
            .is_some_and(|picked| picked.from != picked.to)
        {
            state.picked = None;
        } else if state.diff.is_some() {
            state.diff = None;
        } else if state
            .editing
            .as_ref()
            .is_some_and(|editing| editing.editor.read(cx).buffer.text() == editing.original)
        {
            self.ws_cancel_edit(window, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// The symbol the top of the reading is in.
    pub(crate) fn ws_symbol(&self) -> Option<&ikore_editor::outline::Symbol> {
        let doc = self.workspace_v4.doc()?;
        let lines = reads_by_line(doc, self.workspace_v4.mode_of(doc));
        let row = self.ws_top_row(doc, lines);
        let line = if lines {
            row + 3
        } else {
            // A page is rows of blocks: the heading over the first one in sight, once more than
            // the end of it is.
            let page = self.workspace_v4.page_list.as_ref();
            let ends = page.is_some_and(|(_, items, list)| {
                let at = row + items.saturating_sub(doc.blocks.len());
                list.bounds_for_item(at).is_some_and(|block| {
                    f32::from(block.bottom() - list.viewport_bounds().top()) < 36.0
                })
            });
            let row = (row + usize::from(ends)).min(doc.blocks.len().checked_sub(1)?);
            doc.blocks.get(row)?.line()
        };
        symbol_at(&doc.symbols, line)
    }
}

/// Line, symbol, heading and Star to land on once a file is read.
type Pending = (
    Option<usize>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The note id of a Constellation, from its front matter.
fn note_id(doc: &files::Doc) -> Option<String> {
    doc.blocks.iter().find_map(|block| match block {
        Block::FrontMatter(fields) => fields
            .iter()
            .find(|(key, _)| key == "id")
            .map(|(_, value)| value.clone()),
        _ => None,
    })
}

/// Whether the reader draws one row per line, so a line can be scrolled to.
pub(crate) fn reads_by_line(doc: &files::Doc, mode: Mode) -> bool {
    match doc.kind {
        files::Kind::Code(_) | files::Kind::Text => true,
        files::Kind::Markdown | files::Kind::Note | files::Kind::Wiki => {
            mode == Mode::Source || doc.blocks.is_empty()
        }
        files::Kind::Log => true,
        files::Kind::Data(_)
        | files::Kind::OpenApi(_)
        | files::Kind::Schema
        | files::Kind::Drawing
        | files::Kind::Csv
        | files::Kind::Notebook
        | files::Kind::Svg => mode == Mode::Source,
        _ => false,
    }
}

/// The lines of `after` that `before` did not have, from 0.
pub(crate) fn new_lines(before: &str, after: &str) -> HashSet<usize> {
    build_diff_rows(before, after)
        .iter()
        .filter(|row| matches!(row.right.mark, DiffMark::Add | DiffMark::Change))
        .filter_map(|row| row.right.line)
        .map(|line| line - 1)
        .collect()
}
