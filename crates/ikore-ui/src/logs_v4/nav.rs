//! Reading the logs and going around them: the explorer and its filters, a run opening from the
//! row that was clicked and folding back into it, the runs of an agent side by side, the replay,
//! the live end and the ways to other screens (`N189`, `N207`).

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Focusable as _, KeyDownEvent, ListOffset, Pixels, ScrollStrategy,
    Window, px,
};
#[cfg(any(test, feature = "visual-qa"))]
use ikore_core::persistence_service::LogsReading;

use super::data::{self, Book, Facet, Kind, Level, Scope, Spot};
use super::{
    DetailTab, ENTERS, EVENT_ROWS, ExRow, Explorer, GROWS, LEAVES, LogsV4, Mode, Only,
    PATTERN_ROWS, PanelTab, RunRow, SHRINKS, Slide, Surface, Wanted, Zoom,
};
use crate::app_model::{AppModel, AppView};
use crate::motion;
use crate::pulsations_v4::history::{DAY, Ms};
use crate::text_input::NativeTextInput;

/// How old what is on screen may get, with something going on and without.
const STALE_LIVE: Duration = Duration::from_secs(5);
const STALE_QUIET: Duration = Duration::from_secs(30);
/// The open run of a live agent is read again this often.
const LIVE_RUN: Duration = Duration::from_millis(1_500);

pub(crate) fn now_ms() -> Ms {
    chrono::Utc::now().timestamp_millis()
}

impl AppModel {
    // -------------------------------------------------------------- reading

    /// Called whenever the Logs are on screen and something may have changed.
    pub(crate) fn read_logs(&mut self, cx: &mut Context<Self>) {
        self.ensure_logs_search(cx);
        self.start_logs_tick(cx);
        if self.logs_v4.demo {
            return;
        }
        let Some(backend) = self.logs_backend.clone() else {
            return;
        };
        let Some(project) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            self.logs_v4 = LogsV4 {
                search: self.logs_v4.search.take(),
                _search: self.logs_v4._search.take(),
                tick: self.logs_v4.tick.take(),
                loaded: true,
                ..LogsV4::default()
            };
            self.refresh_explorer();
            cx.notify();
            return;
        };
        // Another project: nothing of the last one stays on screen.
        if self.logs_v4.project_id.as_deref() != Some(project.as_str()) {
            let state = &mut self.logs_v4;
            state.project_id = Some(project.clone());
            state.book = Rc::default();
            state.loaded = false;
            state.open = None;
            state.load_task = None;
            state.detail_task = None;
            state.recording = None;
            state.filters.branch = None;
            state.filters.range = None;
            self.refresh_explorer();
        }
        if self.logs_v4.load_task.is_some() {
            self.logs_v4.load_again = true;
            return;
        }
        let since = chrono::DateTime::from_timestamp_millis(now_ms() - data::WEEK - DAY / 24)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.logs_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.reading(project.clone(), since).await;
            // Blocks and patterns are worked out away from the thread that draws.
            let built = match result {
                Ok(reading) => Ok(cx
                    .background_executor()
                    .spawn(async move { Book::new(&reading) })
                    .await),
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |model, cx| {
                let state = &mut model.logs_v4;
                state.load_task = None;
                if state.project_id.as_deref() != Some(project.as_str()) {
                    return;
                }
                match built {
                    Ok(book) => model.apply_logs(book, cx),
                    Err(error) => {
                        model.logs_v4.error = Some(error.presentable().to_string());
                        model.logs_v4.loaded = true;
                        cx.notify();
                    }
                }
                if std::mem::take(&mut model.logs_v4.load_again) {
                    model.read_logs(cx);
                }
            });
        }));
    }

    /// Takes a new reading in: the run on screen keeps its whole content and its place.
    pub(crate) fn apply_logs(&mut self, book: Book, cx: &mut Context<Self>) {
        let state = &mut self.logs_v4;
        let mut book = book;
        let mut moved = false;
        if let Some(open) = state.open.as_deref()
            && let Some(old) = state.book.run(open)
            && state.book.runs[old].whole
            && let Some(new) = book.run(open)
        {
            moved = state.book.runs[old].live() || state.book.runs[old].data != book.runs[new].data;
            let keep = state.book.runs[old].clone();
            let fresh = &mut book.runs[new];
            fresh.blocks = keep.blocks;
            fresh.turns = keep.turns;
            fresh.whole = true;
            // The list of events points into the blocks by place.
            book.index_events();
        }
        state.book = Rc::new(book);
        state.loaded = true;
        state.error = None;
        state.loaded_at = Some(Instant::now());
        if state
            .open
            .as_deref()
            .is_some_and(|open| state.book.run(open).is_none())
        {
            state.open = None;
        }
        self.refresh_explorer();
        self.rebuild_run_rows(false);
        if moved {
            self.logs_v4.recording_stale = true;
            self.read_log_detail(cx);
            if self.logs_v4.surface == Surface::Terminal {
                self.read_log_recording(cx);
            }
        }
        self.land_wanted_log(cx);
        // What was asked for and did not come is let go: it must not take the screen later.
        if self
            .logs_v4
            .wanted_since
            .is_some_and(|since| since.elapsed() >= Duration::from_secs(8))
        {
            self.logs_v4.wanted = None;
            self.logs_v4.wanted_since = None;
        }
        cx.notify();
    }

    /// The week of the prototype in place of a project.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn seed_logs_demo(&mut self, many: bool, cx: &mut Context<Self>) {
        let reading = super::demo::reading(now_ms(), many);
        self.load_logs_demo(reading, cx);
    }

    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn load_logs_demo(&mut self, reading: LogsReading, cx: &mut Context<Self>) {
        self.ensure_logs_search(cx);
        let book = Book::new(&reading);
        self.logs_v4.demo = true;
        self.logs_v4.read = Some(Rc::new(reading));
        self.apply_logs(book, cx);
    }

    fn start_logs_tick(&mut self, cx: &mut Context<Self>) {
        if self.logs_v4.tick.is_some() {
            return;
        }
        self.logs_v4.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(keep) = this.update(cx, |model, cx| model.tick_logs(cx)) else {
                    break;
                };
                if !keep {
                    break;
                }
            }
        }));
    }

    /// Once a second while the Logs are on screen: the clocks of what runs, and what is new.
    pub(crate) fn tick_logs(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active_view() != AppView::Logs {
            self.logs_v4.tick = None;
            return false;
        }
        let live = !self.logs_v4.book.live_runs().is_empty();
        if live {
            cx.notify();
        }
        let demo = self.logs_v4.demo;
        let stale = self
            .logs_v4
            .loaded_at
            .is_none_or(|at| at.elapsed() >= if live { STALE_LIVE } else { STALE_QUIET });
        if !demo && stale {
            self.read_logs(cx);
        }
        let open_live = self.logs_v4.run().is_some_and(data::Run::live);
        if !demo
            && open_live
            && self
                .logs_v4
                .detail_at
                .is_none_or(|at| at.elapsed() >= LIVE_RUN)
        {
            self.read_log_detail(cx);
        }
        if !demo
            && open_live
            && self.logs_v4.surface == Surface::Terminal
            && self
                .logs_v4
                .recording_at
                .is_none_or(|at| at.elapsed() >= LIVE_RUN)
        {
            self.read_log_recording(cx);
        }
        true
    }

    /// Reads the run on screen whole.
    pub(crate) fn read_log_detail(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.logs_v4.open.clone() else {
            return;
        };
        #[cfg(any(test, feature = "visual-qa"))]
        if self.logs_v4.demo {
            let Some(read) = self.logs_v4.read.clone() else {
                return;
            };
            let detail = super::demo::detail(&read, &id);
            Rc::make_mut(&mut self.logs_v4.book).fill(
                &id,
                &detail.events,
                detail.prompt.as_deref(),
            );
            self.logs_v4.detail_at = Some(Instant::now());
            self.take_log_detail(cx);
            cx.notify();
            return;
        }
        if self.logs_v4.detail_task.is_some() {
            self.logs_v4.detail_again = true;
            return;
        }
        let (Some(backend), Some(project)) =
            (self.logs_backend.clone(), self.logs_v4.project_id.clone())
        else {
            return;
        };
        self.logs_v4.detail_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.run(project.clone(), id.clone()).await;
            let _ = this.update(cx, |model, cx| {
                model.logs_v4.detail_task = None;
                if model.logs_v4.project_id.as_deref() != Some(project.as_str()) {
                    return;
                }
                match result {
                    Ok(detail) => {
                        model.logs_v4.detail_at = Some(Instant::now());
                        Rc::make_mut(&mut model.logs_v4.book).fill(
                            &id,
                            &detail.events,
                            detail.prompt.as_deref(),
                        );
                        model.take_log_detail(cx);
                    }
                    Err(error) => {
                        model.logs_v4.error = Some(error.presentable().to_string());
                    }
                }
                // Another run was opened while this one was being read, or this one moved on.
                if std::mem::take(&mut model.logs_v4.detail_again)
                    || model.logs_v4.open.as_deref() != Some(id.as_str())
                {
                    model.read_log_detail(cx);
                }
                cx.notify();
            });
        }));
    }

    /// The whole content of the run on screen arrived.
    fn take_log_detail(&mut self, cx: &mut Context<Self>) {
        self.logs_v4.explorer_stale = true;
        self.rebuild_run_rows(false);
        if let Some(key) = self.logs_v4.pending.take()
            && self.logs_v4.selected == Some(key)
        {
            self.choose_log_block(key, true, cx);
        }
    }

    /// Reads the raw output of the run on screen, to play it back.
    pub(crate) fn read_log_recording(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.logs_v4.open.clone() else {
            return;
        };
        if self
            .logs_v4
            .recording
            .as_ref()
            .is_some_and(|(of, _)| *of == id)
            && !self.logs_v4.run().is_some_and(data::Run::live)
            && !self.logs_v4.recording_stale
        {
            return;
        }
        self.logs_v4.recording_stale = false;
        self.logs_v4.recording_at = Some(Instant::now());
        #[cfg(any(test, feature = "visual-qa"))]
        if self.logs_v4.demo {
            let Some(read) = self.logs_v4.read.clone() else {
                return;
            };
            let frames = super::demo::recording(&read, &id);
            self.logs_v4.recording = Some((id, Rc::new(super::term::lines(&frames))));
            cx.notify();
            return;
        }
        let (Some(backend), Some(project)) =
            (self.logs_backend.clone(), self.logs_v4.project_id.clone())
        else {
            return;
        };
        self.logs_v4.recording_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.recording(project.clone(), id.clone()).await;
            let _ = this.update(cx, |model, cx| {
                model.logs_v4.recording_task = None;
                match result {
                    Ok(frames) => {
                        let lines = super::term::lines(&frames.unwrap_or_default());
                        model.logs_v4.recording = Some((id, Rc::new(lines)));
                    }
                    Err(error) => {
                        model.logs_v4.error = Some(error.presentable().to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    // -------------------------------------------------------------- the explorer

    /// Works out the list, the patterns and the histogram for the filters in use.
    pub(crate) fn refresh_explorer(&mut self) {
        let state = &mut self.logs_v4;
        let book = state.book.clone();
        let events = data::filtered(&book, &state.filters);
        let patterns = data::patterns(&book, &events);
        let (hours_from, hours) = data::histogram(&book, &state.filters, now_ms());
        let wrong: Vec<Spot> = book
            .events
            .iter()
            .copied()
            .filter(|spot| {
                book.block(*spot)
                    .is_some_and(|block| block.level.is_problem())
            })
            .collect();
        let problems = wrong.len();
        let mut attention = data::patterns(&book, &wrong);
        attention.truncate(3);
        let facets = Facet::ALL
            .into_iter()
            .map(|facet| data::facet_counts(&book, &state.filters, facet))
            .collect();
        state.explorer_stale = false;
        let mut rows = Vec::new();
        if events.is_empty() {
            rows.push(ExRow::Empty);
        } else if state.mode == Mode::Patterns {
            for (index, pattern) in patterns.iter().enumerate() {
                rows.push(ExRow::Pattern(index));
                if state.open_pattern.as_deref() == Some(pattern.key.as_str()) {
                    rows.extend(
                        pattern
                            .events
                            .iter()
                            .take(PATTERN_ROWS)
                            .map(|spot| ExRow::Occurrence(*spot)),
                    );
                    if pattern.events.len() > PATTERN_ROWS {
                        rows.push(ExRow::MoreOccurrences(pattern.events.len() - PATTERN_ROWS));
                    }
                }
            }
        } else {
            rows.extend(
                events
                    .iter()
                    .take(state.shown_events)
                    .map(|spot| ExRow::Event(*spot)),
            );
            if events.len() > state.shown_events {
                rows.push(ExRow::ShowMore(events.len() - state.shown_events));
            }
        }
        splice(&state.explore_list, &state.explorer.rows, &rows);
        state.explorer = Rc::new(Explorer {
            events,
            patterns,
            rows,
            attention,
            problems,
            facets,
            hours_from,
            hours,
        });
    }

    pub(crate) fn filters_changed(&mut self, cx: &mut Context<Self>) {
        self.logs_v4.open_pattern = None;
        self.logs_v4.shown_events = EVENT_ROWS;
        self.refresh_explorer();
        self.logs_v4.explore_list.scroll_to(ListOffset::default());
        cx.notify();
    }

    pub(crate) fn set_log_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.logs_v4.filters.scope = scope;
        self.filters_changed(cx);
    }

    pub(crate) fn set_log_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.logs_v4.mode = mode;
        self.filters_changed(cx);
    }

    pub(crate) fn toggle_log_facet(&mut self, facet: Facet, value: &str, cx: &mut Context<Self>) {
        self.logs_v4.filters.toggle(facet, value);
        self.fold_log(cx);
        self.filters_changed(cx);
    }

    pub(crate) fn set_log_range(&mut self, range: Option<(Ms, Ms)>, cx: &mut Context<Self>) {
        self.logs_v4.filters.range = range;
        self.filters_changed(cx);
    }

    pub(crate) fn set_log_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        self.logs_v4.filters.branch = branch;
        self.filters_changed(cx);
    }

    /// The branches the logs have, with how many events each holds.
    pub(crate) fn log_branch_choices(&self, cx: &gpui::App) -> Vec<crate::select_menu::Choice> {
        use crate::select_menu::Choice;
        let current = self.logs_v4.filters.branch.as_deref();
        let own = self.active_branch_name(cx);
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        for spot in &self.logs_v4.book.events {
            if let Some(branch) = &self.logs_v4.book.runs[spot.run].data.branch {
                *counts.entry(branch).or_default() += 1;
            }
        }
        std::iter::once(Choice::new("", "Every branch", current.is_none()))
            .chain(counts.into_iter().map(|(branch, count)| {
                let mut label = format!(
                    "{branch} · {}",
                    data::counted(count as u64, "event", "events")
                );
                if own.as_deref() == Some(branch) {
                    label.push_str(" · yours");
                }
                Choice::new(branch, &label, current == Some(branch))
            }))
            .collect()
    }

    pub(crate) fn toggle_log_pattern(&mut self, key: &str, cx: &mut Context<Self>) {
        let open = &mut self.logs_v4.open_pattern;
        *open = (open.as_deref() != Some(key)).then(|| key.to_owned());
        self.refresh_explorer();
        cx.notify();
    }

    pub(crate) fn show_more_log_events(&mut self, cx: &mut Context<Self>) {
        self.logs_v4.shown_events += EVENT_ROWS;
        self.refresh_explorer();
        cx.notify();
    }

    /// Back to the explorer with one pattern open, as the panel asks.
    pub(crate) fn show_log_pattern(&mut self, key: &str, cx: &mut Context<Self>) {
        self.fold_log(cx);
        self.logs_v4.mode = Mode::Patterns;
        if key.ends_with("|info") {
            self.logs_v4.filters.scope = Scope::Everything;
        }
        self.logs_v4.open_pattern = Some(key.to_owned());
        self.refresh_explorer();
        if let Some(at) = self.logs_v4.explorer.rows.iter().position(|row| {
            matches!(row, ExRow::Pattern(index)
                if self.logs_v4.explorer.patterns[*index].key == key)
        }) {
            self.logs_v4.explore_list.scroll_to_reveal_item(at);
        }
        cx.notify();
    }

    fn ensure_logs_search(&mut self, cx: &mut Context<Self>) {
        if self.logs_v4.search.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Search logs: text, agent, command or file", cx)
                .compact()
                .leading_inset(px(20.0))
        });
        self.logs_v4._search = Some(cx.observe(&input, |model, input, cx| {
            let query = input.read(cx).value().trim().to_lowercase();
            if model.logs_v4.filters.query != query {
                model.logs_v4.filters.query = query;
                model.logs_v4.match_at = 0;
                model.filters_changed(cx);
            }
        }));
        self.logs_v4.search = Some(input);
    }

    pub(crate) fn clear_log_search(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.logs_v4.search.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        self.logs_v4.filters.query.clear();
        self.filters_changed(cx);
    }

    /// Removes every filter of the explorer.
    fn clear_log_filters(&mut self, cx: &mut Context<Self>) {
        self.logs_v4.filters.chosen.clear();
        self.logs_v4.filters.range = None;
        self.logs_v4.filters.branch = None;
        self.clear_log_search(cx);
    }

    // -------------------------------------------------------------- a run

    /// Opens a run. `spot` is the block to land on and `from` the row it grew from.
    pub(crate) fn open_log(
        &mut self,
        id: &str,
        key: Option<u64>,
        from: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.logs_v4.book.run(id).is_none() {
            return;
        }
        // The developer went somewhere: nothing asked before takes them away.
        self.logs_v4.wanted = None;
        self.logs_v4.wanted_since = None;
        let previous = self.logs_v4.open.clone();
        if previous.as_deref() == Some(id) {
            if let Some(key) = key {
                self.choose_log_block(key, true, cx);
            }
            return;
        }
        // From a run to another of the same list, it slides to the side.
        if let Some(previous) = previous
            && !motion::reduced_motion()
        {
            let direction = match (self.logs_v4.book.run(&previous), self.logs_v4.book.run(id)) {
                (Some(before), Some(after)) if after < before => -1.0,
                _ => 1.0,
            };
            self.logs_v4.slide = Some(Slide {
                direction,
                since: Instant::now(),
                next: Some(id.to_owned()),
            });
            cx.notify();
            return;
        }
        let grows_from = from
            .as_ref()
            .and_then(|row| self.logs_v4.places.borrow().get(row).copied());
        self.put_log_on_screen(id, key, cx);
        self.logs_v4.from_row = from;
        if let Some(from) = grows_from.filter(|_| !motion::reduced_motion()) {
            self.logs_v4.zoom = Some(Zoom {
                from,
                since: Instant::now(),
                back: false,
            });
        }
    }

    /// The state of a run that has just come on screen, whichever way it came.
    fn put_log_on_screen(&mut self, id: &str, key: Option<u64>, cx: &mut Context<Self>) {
        let state = &mut self.logs_v4;
        let live = state
            .book
            .run(id)
            .is_some_and(|i| state.book.runs[i].live());
        state.open = Some(id.to_owned());
        state.selected = None;
        state.pending = key;
        state.detail_again = false;
        state.term_shown.set(0);
        state.hover = None;
        state.toggles.clear();
        state.toggled = None;
        state.window = None;
        state.cursor = None;
        state.playing = None;
        state.follow = key.is_none() && live;
        state.match_at = 0;
        state.full_output = false;
        state.detail_tab = DetailTab::Output;
        state.panel_tab = if key.is_some() {
            PanelTab::Block
        } else {
            PanelTab::Run
        };
        state.arrived = (!motion::reduced_motion()).then(Instant::now);
        state.detail_at = None;
        if state.surface == Surface::Terminal {
            state.recording = None;
        }
        self.hint_log_search(cx);
        self.refresh_explorer();
        self.rebuild_run_rows(true);
        self.read_log_detail(cx);
        if self.logs_v4.surface == Surface::Terminal {
            self.read_log_recording(cx);
        }
        if let Some(key) = key {
            self.choose_log_block(key, true, cx);
        } else if self.logs_v4.follow {
            self.scroll_to_log_end();
        }
        cx.notify();
    }

    /// The run folds back into the row it came from, and the explorer is on screen.
    pub(crate) fn close_log(&mut self, cx: &mut Context<Self>) {
        if self.logs_v4.open.is_none() {
            return;
        }
        let target = self
            .logs_v4
            .from_row
            .as_ref()
            .and_then(|row| self.logs_v4.places.borrow().get(row).copied());
        self.fold_log(cx);
        if let Some(from) = target.filter(|_| !motion::reduced_motion()) {
            self.logs_v4.zoom = Some(Zoom {
                from,
                since: Instant::now(),
                back: true,
            });
        }
    }

    /// Leaves the run at once: the explorer comes back where it was.
    pub(crate) fn fold_log(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.logs_v4;
        if state.open.is_none() {
            return;
        }
        state.open = None;
        state.selected = None;
        state.hover = None;
        state.playing = None;
        state.cursor = None;
        state.slide = None;
        state.zoom = None;
        state.recording = None;
        state.panel_tab = PanelTab::Logs;
        state.visit = None;
        state.rows = Rc::default();
        state.blocks_list.reset(0);
        self.hint_log_search(cx);
        cx.notify();
    }

    /// The field of the top line says where it looks.
    fn hint_log_search(&mut self, cx: &mut Context<Self>) {
        let words = if self.logs_v4.open.is_some() {
            "Search this run"
        } else {
            "Search logs: text, agent, command or file"
        };
        if let Some(input) = self.logs_v4.search.clone() {
            input.update(cx, |input, cx| input.set_placeholder(words, cx));
        }
    }

    /// The run before or after of the same agent (`R43`).
    pub(crate) fn step_log_run(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let runs = self.logs_v4.book.of_agent(&run.data.agent_id);
        let Some(at) = self
            .logs_v4
            .run_index()
            .and_then(|open| runs.iter().position(|run| *run == open))
        else {
            return;
        };
        let next = at
            .checked_add_signed(direction)
            .and_then(|at| runs.get(at))
            .copied();
        if let Some(next) = next {
            let id = self.logs_v4.book.runs[next].data.id.clone();
            self.open_log(&id, None, None, cx);
        }
    }

    /// The rows of the run for the filter in use. `fresh` starts the list again from the top.
    pub(crate) fn rebuild_run_rows(&mut self, fresh: bool) {
        let state = &mut self.logs_v4;
        let Some(run) = state.run() else {
            state.rows = Rc::default();
            state.blocks_list.reset(0);
            return;
        };
        let mut rows = Vec::new();
        let mut turn = 0;
        for (index, block) in run.blocks.iter().enumerate() {
            if !state.only.passes(block) {
                continue;
            }
            if block.turn != turn {
                turn = block.turn;
                rows.push(RunRow::Turn(turn as usize - 1));
            }
            rows.push(RunRow::Block(index));
        }
        if rows.is_empty() {
            rows.push(RunRow::Empty);
        }
        if fresh {
            state.blocks_list.reset(rows.len());
        } else {
            splice(&state.blocks_list, &state.rows, &rows);
        }
        let grew = rows.len() > state.rows.len();
        state.rows = Rc::new(rows);
        if grew && state.follow && state.cursor.is_none() && !fresh {
            self.scroll_to_log_end();
        }
    }

    pub(crate) fn scroll_to_log_end(&mut self) {
        let count = self.logs_v4.blocks_list.item_count();
        self.logs_v4.blocks_list.scroll_to(ListOffset {
            item_ix: count,
            offset_in_item: px(0.0),
        });
        self.logs_v4.scrolled = true;
    }

    /// Brings a block into view, a little below the top.
    pub(crate) fn scroll_to_log_block(&mut self, key: u64) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let Some(block) = run.blocks.iter().position(|block| block.key == key) else {
            return;
        };
        let Some(row) = self
            .logs_v4
            .rows
            .iter()
            .position(|row| *row == RunRow::Block(block))
        else {
            return;
        };
        self.logs_v4.blocks_list.scroll_to(ListOffset {
            item_ix: row.saturating_sub(1),
            offset_in_item: px(0.0),
        });
        self.logs_v4.scrolled = true;
    }

    /// The developer scrolled: leaving the end stops following it (`R44`).
    pub(crate) fn logs_scrolled(&mut self, at_end: bool, cx: &mut Context<Self>) {
        let live = self.logs_v4.run().is_some_and(data::Run::live);
        if live && self.logs_v4.follow != at_end {
            self.logs_v4.follow = at_end;
        }
        cx.notify();
    }

    pub(crate) fn toggle_log_block(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(block) = self.logs_v4.block(key) else {
            return;
        };
        let has_body = block.has_body();
        let open = !self.logs_v4.is_open(block);
        self.logs_v4.selected = Some(key);
        self.logs_v4.panel_tab = PanelTab::Block;
        self.logs_v4.full_output = false;
        self.logs_v4.detail_tab = self.default_detail_tab(key);
        if has_body {
            self.logs_v4.toggles.insert(key, open);
            self.logs_v4.toggled = (!motion::reduced_motion()).then(|| (key, Instant::now()));
            self.remeasure_log_row(key);
        }
        cx.notify();
    }

    fn default_detail_tab(&self, key: u64) -> DetailTab {
        match self.logs_v4.block(key).map(|block| block.kind) {
            Some(Kind::Command | Kind::Output) | None => DetailTab::Output,
            _ => DetailTab::Input,
        }
    }

    fn remeasure_log_row(&mut self, key: u64) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let Some(block) = run.blocks.iter().position(|block| block.key == key) else {
            return;
        };
        if let Some(row) = self
            .logs_v4
            .rows
            .iter()
            .position(|row| *row == RunRow::Block(block))
        {
            self.logs_v4.blocks_list.splice(row..row + 1, 1);
        }
    }

    /// Chooses a block, from the tape, the panel or a search.
    pub(crate) fn choose_log_block(&mut self, key: u64, open: bool, cx: &mut Context<Self>) {
        let Some(block) = self.logs_v4.block(key) else {
            return;
        };
        let has_body = block.has_body();
        if !self.logs_v4.only.passes(block) {
            self.logs_v4.only = Only::All;
            self.rebuild_run_rows(true);
        }
        self.logs_v4.selected = Some(key);
        self.logs_v4.panel_tab = PanelTab::Block;
        self.logs_v4.full_output = false;
        self.logs_v4.detail_tab = self.default_detail_tab(key);
        self.logs_v4.follow = false;
        if open && has_body {
            self.logs_v4.toggles.insert(key, true);
            self.remeasure_log_row(key);
        }
        self.scroll_to_log_block(key);
        self.logs_v4.flash = (!motion::reduced_motion()).then(|| (key, Instant::now()));
        cx.notify();
    }

    pub(crate) fn set_log_only(&mut self, only: Only, cx: &mut Context<Self>) {
        self.logs_v4.only = only;
        self.rebuild_run_rows(true);
        // The list went back to its top: the replay brings its block into view again.
        self.logs_v4.followed = None;
        cx.notify();
    }

    pub(crate) fn set_log_surface(&mut self, surface: Surface, cx: &mut Context<Self>) {
        if self.logs_v4.surface == surface {
            return;
        }
        self.logs_v4.surface = surface;
        self.logs_v4.term_shown.set(0);
        self.logs_v4.surfaced = (!motion::reduced_motion()).then(Instant::now);
        if surface == Surface::Terminal {
            self.read_log_recording(cx);
        }
        cx.notify();
    }

    // -------------------------------------------------------------- the replay (`R38`)

    /// Puts the cursor at a moment; the blocks follow it.
    pub(crate) fn seek_log(&mut self, at: Ms, cx: &mut Context<Self>) {
        let now = now_ms();
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let at = at.clamp(run.data.start_ms, run.end(now));
        self.logs_v4.cursor = Some(at);
        self.logs_v4.playing = None;
        self.logs_v4.follow = false;
        self.logs_v4.followed = None;
        self.follow_log_cursor();
        cx.notify();
    }

    /// The block the cursor is on stays in view.
    pub(crate) fn follow_log_cursor(&mut self) {
        let Some(at) = self.logs_v4.cursor else {
            return;
        };
        let key = self.logs_v4.run().and_then(|run| {
            run.blocks
                .iter()
                .rev()
                .find(|block| block.at <= at && self.logs_v4.only.passes(block))
                .map(|block| block.key)
        });
        if key != self.logs_v4.followed
            && let Some(key) = key
        {
            self.logs_v4.followed = Some(key);
            self.scroll_to_log_block(key);
        }
    }

    pub(crate) fn play_log(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        if self.logs_v4.playing.is_some() {
            self.logs_v4.playing = None;
        } else {
            let end = run.end(now);
            if self.logs_v4.cursor.is_none_or(|at| at >= end - 300) {
                self.logs_v4.cursor = Some(run.data.start_ms);
            }
            self.logs_v4.playing = Some(Instant::now());
            self.logs_v4.follow = false;
            self.logs_v4.followed = None;
        }
        cx.notify();
    }

    /// The step before or after the cursor, among the blocks the filter shows.
    pub(crate) fn step_log_event(&mut self, direction: isize, cx: &mut Context<Self>) {
        let now = now_ms();
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let at = self.logs_v4.cursor.unwrap_or_else(|| run.end(now));
        let shown = run
            .blocks
            .iter()
            .filter(|block| self.logs_v4.only.passes(block));
        let next = if direction < 0 {
            shown
                .clone()
                .rfind(|block| block.at < at - 200)
                .or_else(|| shown.clone().next())
        } else {
            shown.clone().find(|block| block.at > at + 200)
        };
        match next.map(|block| (block.key, block.at)) {
            Some((key, at)) => {
                self.choose_log_block(key, true, cx);
                self.logs_v4.cursor = Some(at + 1);
                self.logs_v4.playing = None;
                cx.notify();
            }
            None => self.go_live_log(cx),
        }
    }

    /// The whole run again, following its end if it goes on.
    pub(crate) fn go_live_log(&mut self, cx: &mut Context<Self>) {
        let live = self.logs_v4.run().is_some_and(data::Run::live);
        self.logs_v4.cursor = None;
        self.logs_v4.playing = None;
        self.logs_v4.follow = live;
        if live {
            self.scroll_to_log_end();
        }
        cx.notify();
    }

    /// Each frame while something moves: the replay, the slide and the zoom.
    pub(crate) fn advance_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        if let Some(last) = self.logs_v4.playing {
            let passed = now.saturating_duration_since(last);
            let clock = now_ms();
            if let Some(run) = self.logs_v4.run() {
                let (start, end, live) = (run.data.start_ms, run.end(clock), run.live());
                let span = (end - start).max(1) as f64;
                let step = passed.as_secs_f64() / self.logs_v4.speed.whole().as_secs_f64() * span;
                let next = self.logs_v4.cursor.unwrap_or(start) + step as Ms;
                if next >= end {
                    self.logs_v4.cursor = (!live).then_some(end);
                    self.logs_v4.playing = None;
                } else {
                    self.logs_v4.cursor = Some(next);
                    self.logs_v4.playing = Some(now);
                    self.follow_log_cursor();
                    window.request_animation_frame();
                }
            }
        }
        if let Some(slide) = self.logs_v4.slide.clone() {
            let passed = now.saturating_duration_since(slide.since);
            if let Some(next) = slide.next
                && passed >= LEAVES
            {
                self.put_log_on_screen(&next, None, cx);
                self.logs_v4.slide = Some(Slide {
                    direction: slide.direction,
                    since: slide.since,
                    next: None,
                });
            }
            if passed >= LEAVES + ENTERS {
                self.logs_v4.slide = None;
            }
            window.request_animation_frame();
        }
        if let Some(zoom) = self.logs_v4.zoom {
            let length = if zoom.back { SHRINKS } else { GROWS };
            if now.saturating_duration_since(zoom.since) >= length + super::REVEALS {
                self.logs_v4.zoom = None;
            } else {
                window.request_animation_frame();
            }
        }
        if let Some(at) = self.logs_v4.arrived {
            if now.saturating_duration_since(at)
                >= super::ARRIVES + super::ARRIVES_STEP * super::PATTERN_ROWS as u32
            {
                self.logs_v4.arrived = None;
            } else {
                window.request_animation_frame();
            }
        }
        if self
            .logs_v4
            .flash
            .is_some_and(|(_, at)| now.saturating_duration_since(at) >= super::FLASHES)
        {
            self.logs_v4.flash = None;
        } else if self.logs_v4.flash.is_some() {
            window.request_animation_frame();
        }
        if self
            .logs_v4
            .toggled
            .is_some_and(|(_, at)| now.saturating_duration_since(at) >= super::OPENS)
        {
            self.logs_v4.toggled = None;
        } else if let Some((key, _)) = self.logs_v4.toggled {
            self.remeasure_log_row(key);
            window.request_animation_frame();
        }
        if self
            .logs_v4
            .surfaced
            .is_some_and(|at| now.saturating_duration_since(at) >= super::FADES)
        {
            self.logs_v4.surfaced = None;
        }
        if std::mem::take(&mut self.logs_v4.scrolled) {
            window.request_animation_frame();
        }
    }

    // -------------------------------------------------------------- the way here and out

    /// Another screen asked for a log: it opens as soon as the reading has it.
    pub(crate) fn want_log(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        self.logs_v4.wanted = Some(wanted);
        self.logs_v4.wanted_since = Some(Instant::now());
        // With a reading on its way, the run is looked for in it: the last one may be old.
        if self.logs_v4.loaded && self.logs_v4.load_task.is_none() {
            self.land_wanted_log(cx);
        }
    }

    fn land_wanted_log(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.logs_v4.wanted.clone() else {
            return;
        };
        let book = &self.logs_v4.book;
        let found: Option<(usize, Option<u64>)> = match &wanted {
            Wanted::AgentRun(id) => book
                .runs
                .iter()
                .rposition(|run| run.data.agent_run_id.as_deref() == Some(id) || run.data.id == *id)
                .map(|run| (run, None)),
            Wanted::Execution(id) => book.of_execution(id).map(|run| (run, None)),
            Wanted::Moment {
                execution,
                agent,
                at,
            } => {
                let asked = |(_, run): &(usize, &data::Run)| {
                    run.data.execution_id.as_deref() == Some(execution)
                        && agent
                            .as_ref()
                            .is_none_or(|agent| run.data.agent_id == *agent)
                };
                // The one going at that moment; before any began, the first of them.
                let going = book
                    .runs
                    .iter()
                    .enumerate()
                    .filter(asked)
                    .filter(|(_, run)| run.data.start_ms <= *at + 1_000)
                    .max_by_key(|(_, run)| run.data.start_ms);
                going
                    .or_else(|| book.runs.iter().enumerate().find(asked))
                    .map(|(index, run)| {
                        // What went wrong right before the moment, or the last step before it.
                        let key = run
                            .blocks
                            .iter()
                            .filter(|block| block.at <= *at + 1_000)
                            .max_by_key(|block| (block.level >= Level::Warn, block.at))
                            .map(|block| block.key);
                        (index, key)
                    })
                    .or_else(|| book.of_execution(execution).map(|run| (run, None)))
            }
        };
        let Some((run, key)) = found else {
            return;
        };
        self.logs_v4.wanted = None;
        self.logs_v4.wanted_since = None;
        let id = self.logs_v4.book.runs[run].data.id.clone();
        self.logs_v4.from_row = None;
        if self.logs_v4.open.as_deref() == Some(id.as_str()) {
            if let Some(key) = key {
                self.choose_log_block(key, true, cx);
            }
        } else {
            // No slide from the run that was here: the arrival lands on its step at once.
            self.logs_v4.slide = None;
            self.logs_v4.zoom = None;
            self.put_log_on_screen(&id, key, cx);
        }
        if let Wanted::Moment { at, .. } = wanted {
            let chosen = key.and_then(|key| self.logs_v4.block(key).map(|block| block.at + 1));
            self.logs_v4.cursor = Some(chosen.unwrap_or(at));
            self.logs_v4.follow = false;
        }
    }

    /// `Esc`, one level at a time.
    pub(crate) fn logs_escape(&mut self, cx: &mut Context<Self>) -> bool {
        // The whole output first: it was the last thing opened.
        if self.logs_v4.open.is_some() && self.logs_v4.full_output {
            self.logs_v4.full_output = false;
            cx.notify();
            return true;
        }
        if self.logs_v4.open.is_some() {
            let live = self.logs_v4.run().is_some_and(data::Run::live);
            if self.logs_v4.cursor.is_some() && !live {
                self.go_live_log(cx);
                return true;
            }
            self.close_log(cx);
            return true;
        }
        if self.logs_v4.open_pattern.take().is_some() {
            self.refresh_explorer();
            cx.notify();
            return true;
        }
        if !self.logs_v4.filters.is_clear() {
            self.clear_log_filters(cx);
            return true;
        }
        false
    }

    /// The keys of the screen, listed only in Settings (`N195`).
    pub(crate) fn logs_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "/"
            && !modifiers.modified()
            && let Some(input) = self.logs_v4.search.clone()
        {
            input.update(cx, |input, cx| input.focus_handle(cx).focus(window));
            cx.notify();
            return true;
        }
        if self.logs_v4.open.is_none() {
            return false;
        }
        match key {
            "space" if !modifiers.modified() => {
                if !self.take_space(window) {
                    return false;
                }
                self.play_log(cx);
            }
            "left" | "right" => {
                let direction = if key == "left" { -1 } else { 1 };
                if modifiers.alt {
                    self.step_log_run(direction, cx);
                } else if !modifiers.modified() {
                    self.step_log_event(direction, cx);
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    /// The next block that has the words of the search.
    pub(crate) fn next_log_match(&mut self, cx: &mut Context<Self>) {
        let query = self.logs_v4.filters.query.clone();
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let matches: Vec<u64> = run
            .blocks
            .iter()
            .filter(|block| !query.is_empty() && block.matches(&query))
            .map(|block| block.key)
            .collect();
        if matches.is_empty() {
            return;
        }
        let at = self.logs_v4.match_at % matches.len();
        self.logs_v4.match_at = at + 1;
        self.choose_log_block(matches[at], true, cx);
    }

    /// An event of the explorer opens its run on it.
    pub(crate) fn open_log_event(&mut self, spot: Spot, row: String, cx: &mut Context<Self>) {
        let Some(run) = self.logs_v4.book.runs.get(spot.run) else {
            return;
        };
        let (id, key) = (
            run.data.id.clone(),
            run.blocks.get(spot.block).map(|block| block.key),
        );
        self.open_log(&id, key, Some(row), cx);
    }

    /// The panel shows the whole output of a block (`R41`).
    pub(crate) fn open_full_output(&mut self, key: u64, cx: &mut Context<Self>) {
        self.logs_v4.selected = Some(key);
        self.logs_v4.panel_tab = PanelTab::Block;
        self.logs_v4.detail_tab = DetailTab::Output;
        self.logs_v4.full_output = true;
        self.logs_v4
            .full_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        if self.context_rail_collapsed(cx) {
            self.set_context_rail_collapsed(false, cx);
        }
        cx.notify();
    }

    /// The same execution, on `Pulsations`.
    pub(crate) fn see_log_in_pulsations(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(execution) = self
            .logs_v4
            .run()
            .and_then(|run| run.data.execution_id.clone())
        else {
            self.select_view(AppView::Pulsations, cx);
            return;
        };
        self.arrive_in_pulsations(&execution, window.mouse_position());
        self.select_view(AppView::Pulsations, cx);
    }

    /// The agent on the canvas, inside the execution it ran in.
    pub(crate) fn see_log_on_canvas(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let pipeline = run
            .data
            .pipeline_id
            .clone()
            .unwrap_or_else(|| "implementation".into());
        let execution = run.data.execution_id.clone();
        let agent = run.data.agent_id.clone();
        self.select_view(AppView::Agents, cx);
        self.open_pipeline_in_v4(pipeline.clone(), execution, cx);
        let agent = self.dock_agent_of(&pipeline, &agent);
        self.agents
            .update(cx, |agents, _| agents.selected_agent = Some(agent));
        cx.notify();
    }

    /// The live terminal of the agent, in the dock.
    pub(crate) fn open_log_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let pipeline = run
            .data
            .pipeline_id
            .clone()
            .unwrap_or_else(|| "implementation".into());
        let agent = self.dock_agent_of(&pipeline, &run.data.agent_id.clone());
        self.focus_agent_in_dock(agent, None, cx);
        self.set_agent_dock_mode(crate::agent_dock::DockMode::Expanded, cx);
    }

    pub(crate) fn open_log_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.select_view(AppView::Workspace, cx);
        self.open_workspace_file(path.to_owned(), cx);
    }

    pub(crate) fn see_log_in_observatory(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.logs_v4.run() else {
            return;
        };
        let read = run.data.execution_id.as_ref().unwrap_or(&run.data.id);
        let wanted = crate::observatory_v4::Wanted::Reading(read.clone());
        self.want_in_observatory(wanted, cx);
        self.select_view(AppView::Vault, cx);
    }

    pub(crate) fn scroll_log_panel_to_top(&mut self) {
        self.logs_v4
            .panel_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
    }

    /// The pixels of the tape that stand for time, and the moment under a horizontal position.
    pub(crate) fn tape_moment(&self, x: Pixels, now: Ms) -> Ms {
        let area = self.logs_v4.tape_bounds.get();
        let (from, to) = self.logs_v4.tape_window(now);
        super::tape::moment_at(
            f32::from(x - area.origin.x),
            f32::from(area.size.width),
            from,
            to,
        )
    }
}

/// Tells a list what changed between two sets of rows, so it keeps its place.
pub(crate) fn splice<T: PartialEq>(list: &gpui::ListState, old: &[T], new: &[T]) {
    if list.item_count() != old.len() {
        list.reset(new.len());
        return;
    }
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if head + tail < old.len() || head + tail < new.len() {
        list.splice(head..old.len() - tail, new.len() - tail - head);
    }
}
