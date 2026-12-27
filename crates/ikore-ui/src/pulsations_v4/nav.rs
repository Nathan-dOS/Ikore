//! Reading the history, going from one level to the next, and what the pointer and the
//! keyboard do. Everything here only looks: the decisions still belong to the panels the app
//! already has.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Pixels, Point, ScrollDelta, ScrollWheelEvent, Window};
use ikore_contracts::pipeline_file::{PipelineFileV1, PortTrigger};
use ikore_core::AppCore;
use ikore_core::persistence_service::{
    IMPLEMENTATION_PIPELINE, Pulsation, PulsationStatus, PulseHistory, RunHistory, SessionStatus,
};

use super::grid::{self, GridHit};
use super::history::{DAY, Lane, MINUTE, Ms, Pulses, order_lanes};
use super::inside::Drawing;
use super::map::{GAP, Map, MapHit, MapTile};
use super::stage::{APPROACH, Go, Move, Turn};
use super::timeline::{Preset, Span};
use super::{Drag, Hover, Level, PanelTab, PulsationsV4, PulseView, SheetTab, lanes, trace};
use crate::app_model::{AppModel, AppView};
use crate::logs_v4::Wanted;
use crate::pipelines_v4::blocks::{action_title, agent_title};
use crate::pipelines_v4::world::{Point2, snug_tile};
use crate::pipelines_v4::{GridTileKind, PipelineTileEntry};
use crate::pulsations::PulsationDetailSection;
use crate::shell_commands::UiCommand;
use crate::text_input::NativeTextInput;

/// How far back the screen reads, and how many runs of each engine at most.
const REACH: Ms = 30 * DAY;
const MOST_RUNS: usize = 600;
/// How old what is on screen may get before it is read again.
const STALE_AFTER: Duration = Duration::from_secs(15);
/// The soft beat of what is alive, and the slow tick that moves `now` when nothing is.
const BEAT_TICK: Duration = Duration::from_millis(50);
const QUIET_TICK: Duration = Duration::from_secs(5);
/// A pulsation younger than this may not have been read yet.
const JUST_CREATED: Ms = 2 * MINUTE;
/// A run asked for longer ago than this is no longer where the developer is going.
const WANTED_FOR: Duration = Duration::from_secs(2);
const DRAG_THRESHOLD: f32 = 4.0;
/// Results the search lists.
pub(crate) const SEARCH_ROWS: usize = 8;

/// What starts a pipeline, in a word or two.
fn trigger_word(file: &PipelineFileV1) -> &'static str {
    match &file.input.trigger {
        PortTrigger::Manual => "by you",
        PortTrigger::AppAction { .. } => "button",
        PortTrigger::Pipelines { .. } => "connection",
        PortTrigger::DefaultEvent { .. } | PortTrigger::DomainEvent { .. } => "event",
        PortTrigger::Schedule { .. } => "schedule",
    }
}

fn lane_of(tile: &PipelineTileEntry) -> Lane {
    let agents = tile
        .file
        .iter()
        .flat_map(|file| &file.agents)
        .map(|agent| (agent.id.as_str().to_owned(), agent_title(agent).0))
        .collect();
    let trigger = match &tile.file {
        _ if tile.id == IMPLEMENTATION_PIPELINE => "button",
        Some(file) => trigger_word(file),
        None => "",
    };
    Lane {
        id: tile.id.clone(),
        name: tile.title.clone(),
        trigger: trigger.into(),
        agents,
    }
}

/// A pulsation the app knows and the history did not read yet: it was just created.
fn known_run(pulsation: &Pulsation, now: Ms) -> RunHistory {
    let at = |text: &str| {
        chrono::DateTime::parse_from_rfc3339(text).map_or(now, |time| time.timestamp_millis())
    };
    let status = match pulsation.status {
        PulsationStatus::Checkpoint => SessionStatus::NeedsYou,
        PulsationStatus::Done => SessionStatus::Completed,
        PulsationStatus::Failed if pulsation.terminal_reason.as_deref() == Some("user_cancel") => {
            SessionStatus::Cancelled
        }
        PulsationStatus::Failed => SessionStatus::Failed,
        PulsationStatus::Idle => SessionStatus::Queued,
        PulsationStatus::Planning | PulsationStatus::Running => SessionStatus::Running,
    };
    let ended = matches!(
        pulsation.status,
        PulsationStatus::Done | PulsationStatus::Failed
    );
    let start_ms = at(&pulsation.created_at);
    RunHistory {
        id: pulsation.id.clone(),
        number: 0,
        pipeline_id: IMPLEMENTATION_PIPELINE.into(),
        pipeline_name: "Implementation".into(),
        branch: None,
        status,
        trigger_kind: "manual".into(),
        background: false,
        title: Some(pulsation.feature_name.clone()),
        error: None,
        start_ms,
        end_ms: ended.then(|| at(&pulsation.updated_at).max(start_ms)),
        agents: Vec::new(),
        roster: Vec::new(),
        origin: None,
    }
}

impl PulsationsV4 {
    /// Joins what was read again: the pipelines or the runs changed.
    fn join(&mut self, lanes: Vec<Lane>, extra: Vec<RunHistory>) {
        let mut history = self.read.clone().unwrap_or_default();
        for run in extra {
            if !history.runs.iter().any(|known| known.id == run.id) {
                history.runs.push(run);
            }
        }
        history.runs.sort_by_key(|run| run.start_ms);
        self.joined_with.clone_from(&lanes);
        self.pulses = Rc::new(Pulses::new(history, lanes).read_at(self.now()));
        self.hover = None;
        self.hover_pulse = None;
        self.still = false;
        let gone = |id: &String| self.pulses.run_by_id(id).is_none();
        let lost = match &self.level {
            Level::Inside(id) | Level::Pulse(id) => gone(id),
            Level::Grid(lane) => self.pulses.lane_by_id(lane).is_none(),
            Level::Lanes => false,
        };
        if lost {
            self.level = Level::Lanes;
            self.turn = None;
            self.steps.clear();
            self.panel_tab = PanelTab::All;
        }
    }

    /// The first time there is something to show: the week, or less when the project is new.
    fn place(&mut self, at: Instant) {
        if self.placed || self.pulses.runs.is_empty() {
            return;
        }
        self.placed = true;
        let now = self.now();
        let first = self.pulses.start().unwrap_or(now);
        let preset = match now - first {
            age if age < DAY / 6 => Preset::Hour,
            age if age < 2 * DAY => Preset::Day,
            _ => Preset::Week,
        };
        self.time = super::TimeCamera::at(preset.span(now));
        if !crate::motion::reduced_motion() {
            self.sweep = Some(at);
        }
    }

    pub(crate) fn root_of(&self, run: &str) -> Option<String> {
        let run = self.pulses.run_by_id(run)?;
        let root = self.pulses.pulse_of(run).root;
        Some(self.pulses.runs[root].data.id.clone())
    }

    /// The steps from where the screen is to `target`.
    pub(crate) fn path(&self, target: &Level) -> Vec<Go> {
        if self.level == *target {
            return Vec::new();
        }
        let root = |id: &str| self.root_of(id).unwrap_or_else(|| id.to_owned());
        let out = |level: &Level| {
            let mut steps = Vec::new();
            if matches!(level, Level::Inside(_)) {
                steps.push(Go::Leave);
            }
            if matches!(level, Level::Inside(_) | Level::Pulse(_)) {
                steps.push(Go::Close);
            }
            let from_grid = matches!(&self.saved, Some((_, Some(_))));
            if matches!(level, Level::Grid(_)) || (from_grid && !steps.is_empty()) {
                steps.push(Go::CloseGrid);
            }
            steps
        };
        match (&self.level, target) {
            (level, Level::Lanes) => out(level),
            (level, Level::Grid(lane)) => {
                let mut steps = out(level);
                steps.push(Go::Grid(lane.clone()));
                steps
            }
            (Level::Lanes | Level::Grid(_), Level::Pulse(id)) => vec![Go::Open(root(id))],
            (Level::Lanes | Level::Grid(_), Level::Inside(id)) => {
                vec![Go::Open(root(id)), Go::Enter(id.clone())]
            }
            (Level::Pulse(from), Level::Pulse(id)) if root(from) == root(id) => Vec::new(),
            (Level::Pulse(_), Level::Pulse(id)) => vec![Go::Beside(root(id))],
            (Level::Pulse(from), Level::Inside(id)) if root(from) == root(id) => {
                vec![Go::Enter(id.clone())]
            }
            (Level::Pulse(_), Level::Inside(id)) => {
                vec![Go::Beside(root(id)), Go::Enter(id.clone())]
            }
            (Level::Inside(from), Level::Pulse(id)) if root(from) == root(id) => vec![Go::Leave],
            (Level::Inside(_), Level::Pulse(id)) => vec![Go::Leave, Go::Beside(root(id))],
            (Level::Inside(from), Level::Inside(id)) if root(from) == root(id) => {
                vec![Go::Beside(id.clone())]
            }
            (Level::Inside(_), Level::Inside(id)) => {
                vec![Go::Leave, Go::Beside(root(id)), Go::Enter(id.clone())]
            }
        }
    }

    /// Another screen sent the developer to this run, and it is not there yet.
    pub(crate) fn is_going_into(&self, run: &str) -> bool {
        let wanted = self.wanted.as_ref().is_some_and(|(id, _)| id == run);
        wanted
            || self
                .steps
                .iter()
                .any(|step| matches!(step, Go::Enter(id) if id == run))
    }

    /// Whether the pointer may start something: nothing is on the way.
    pub(crate) fn settled(&self) -> bool {
        self.turn.is_none() && self.steps.is_empty() && self.opening.is_none()
    }

    fn begin(&mut self, kind: Move, from: super::stage::Shot, at: Instant) {
        self.hover = None;
        self.hover_pulse = None;
        self.drag = None;
        self.still = false;
        // The bar of the level that leaves has nobody over it any more.
        self.bar_pointer = None;
        self.bar_held = false;
        self.comets.clear();
        // A screen that was never painted has nowhere to come from.
        if self.size()[0] > 1.0 {
            self.turn = Some(Turn::new(kind, from, at));
        }
    }

    /// Takes the next steps, one after the other. Returns the run that was entered.
    fn take_steps(&mut self, at: Instant) -> Option<String> {
        let mut entered = None;
        if self.opening.is_some() && !self.time.moving() {
            self.arrive(at);
        }
        while self.turn.is_none() && self.opening.is_none() && !self.steps.is_empty() {
            match self.steps.remove(0) {
                Go::Open(id) => self.open(id, at),
                Go::Close => self.close(at),
                Go::Beside(id) => {
                    if matches!(self.level, Level::Inside(_)) {
                        entered = Some(id.clone());
                    }
                    self.beside(id, at);
                }
                Go::Enter(id) => {
                    self.enter(&id, at);
                    entered = Some(id);
                }
                Go::Leave => {
                    let from = self.shot();
                    let Some(root) = self.inside().map(|run| self.pulses.pulse_of(run).root) else {
                        continue;
                    };
                    self.level = Level::Pulse(self.pulses.runs[root].data.id.clone());
                    self.agent = None;
                    self.sheet_full = false;
                    self.panel_tab = PanelTab::Pulse;
                    self.fit();
                    self.begin(Move::Leave, from, at);
                }
                Go::Grid(lane) => {
                    let from = self.shot();
                    self.grid_branch.clone_from(&self.filter.branch);
                    self.level = Level::Grid(lane);
                    self.panel_tab = PanelTab::All;
                    self.begin(Move::GridIn, from, at);
                }
                Go::CloseGrid => {
                    let from = self.shot();
                    self.level = Level::Lanes;
                    self.begin(Move::GridOut, from, at);
                }
            }
        }
        entered
    }

    fn open(&mut self, id: String, at: Instant) {
        let Some(run) = self.pulses.run_by_id(&id) else {
            return;
        };
        let now = self.now();
        let pulse = self.pulses.pulse_of(run);
        let grid = match &self.level {
            Level::Grid(lane) => Some(lane.clone()),
            _ => None,
        };
        self.saved = Some((self.time.goal(), grid.clone()));
        if grid.is_some() || self.size()[0] <= 1.0 {
            self.opening = Some(id);
            self.arrive(at);
            return;
        }
        // The time goes to the pulse first, with its cascade lit on the way.
        let first = self.pulses.start().unwrap_or(now);
        let span = Span::of_pulse(pulse.start, pulse.end.unwrap_or(now)).kept(first, now);
        self.hover_pulse = Some((self.pulses.runs[run].pulse, at));
        self.time.fly(span, APPROACH, at);
        self.opening = Some(id);
        if !self.time.moving() {
            self.arrive(at);
        }
    }

    /// The time got there: the pulses turn into the map.
    fn arrive(&mut self, at: Instant) {
        let Some(id) = self.opening.take() else {
            return;
        };
        let Some(run) = self.pulses.run_by_id(&id) else {
            return;
        };
        let from = self.shot();
        let grid = matches!(self.level, Level::Grid(_));
        self.replay.open(self.pulses.pulse_of(run));
        self.level = Level::Pulse(id);
        self.agent = None;
        self.trace_scroll = 0.0;
        self.panel_tab = PanelTab::Pulse;
        self.fit();
        let kind = if grid || self.pulse_view == PulseView::Trace {
            Move::Fade
        } else {
            Move::Open
        };
        self.begin(kind, from, at);
    }

    fn close(&mut self, at: Instant) {
        let Some(pulse) = self.pulse() else {
            return;
        };
        let from = self.shot();
        let pulse = &self.pulses.pulses[pulse];
        let now = self.now();
        let root = self.pulses.runs[pulse.root].data.id.clone();
        let span = Span::of_pulse(pulse.start, pulse.end.unwrap_or(now));
        let speed = self.replay.speed;
        self.replay = Default::default();
        self.replay.speed = speed;
        self.panel_tab = PanelTab::All;
        self.agent = None;
        if let Some((_, Some(lane))) = self.saved.take_if(|(_, lane)| lane.is_some()) {
            self.level = Level::Grid(lane);
            self.begin(Move::Fade, from, at);
            return;
        }
        let first = self.pulses.start().unwrap_or(now);
        self.level = Level::Lanes;
        self.time.hold(span.kept(first, now), 0.0);
        let kind = if from.view == PulseView::Trace {
            Move::Fade
        } else {
            Move::Close
        };
        self.begin(kind, from, at);
        self.recent = Some((root, at));
        if self.turn.is_none()
            && let Some((span, _)) = self.saved.take()
        {
            self.time.hold(span.kept(first, now), 0.0);
        }
    }

    fn beside(&mut self, id: String, at: Instant) {
        let (Some(old), Some(new)) = (self.run(), self.pulses.run_by_id(&id)) else {
            return;
        };
        let from = self.shot();
        let start = |run: usize| self.pulses.runs[run].data.start_ms;
        let side = if start(new) >= start(old) { 1.0 } else { -1.0 };
        if matches!(self.level, Level::Inside(_)) {
            self.enter(&id, at);
        } else {
            self.replay.open(self.pulses.pulse_of(new));
            self.level = Level::Pulse(id);
            self.trace_scroll = 0.0;
            self.panel_tab = PanelTab::Pulse;
            self.fit();
        }
        self.turn = None;
        self.begin(Move::Slide(side), from, at);
    }

    fn enter(&mut self, id: &str, at: Instant) {
        let Some(run) = self.pulses.run_by_id(id) else {
            return;
        };
        let from = self.shot();
        let file = self.files.get(id).cloned();
        let drawing = Drawing::new(&self.pulses.runs[run], file.as_deref());
        self.drawings.insert(id.to_owned(), Rc::new(drawing));
        self.level = Level::Inside(id.to_owned());
        self.panel_tab = if self.agent.is_some() {
            PanelTab::Agent
        } else {
            PanelTab::Run
        };
        self.fit();
        self.begin(Move::Enter, from, at);
    }

    /// Puts the cameras where the pulse and the run on screen are seen whole.
    pub(crate) fn fit(&mut self) {
        let size = self.size();
        self.fitted = size;
        self.by_hand = false;
        if size[0] <= 1.0 {
            return;
        }
        if let Some(pulse) = self.pulse() {
            self.map_camera = self
                .map
                .camera(&self.pulses, &self.pulses.pulses[pulse], size);
        }
        if let Level::Inside(id) = &self.level
            && let Some(drawing) = self.drawings.get(id)
        {
            self.inside_camera = drawing.camera(size[0], self.open_height());
        }
    }

    /// The latency gate moves the pointer without a hand.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn point_for_benchmark(&mut self, hover: Hover, at: Instant) {
        if let Hover::Run(run) = &hover {
            self.hover_pulse = Some((self.pulses.runs[*run].pulse, at));
            self.pointer = [self.size()[0] * 0.5, self.size()[1] * 0.4];
            self.drawn = self.time.span;
            self.still = true;
        }
        self.hover = Some(hover);
    }

    /// And opens a pulse where it is, to measure the pulses that turn into the map.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn open_for_benchmark(&mut self, id: String, at: Instant) {
        if let Some(run) = self.pulses.run_by_id(&id) {
            let (now, pulse) = (self.now(), self.pulses.pulse_of(run));
            let span = Span::of_pulse(pulse.start, pulse.end.unwrap_or(now));
            self.time.hold(span, 0.0);
            self.opening = Some(id);
            self.arrive(at);
        }
    }

    /// Ends everything that is on the way at once: what a still picture and a test look at.
    pub(crate) fn settle(&mut self) -> Option<String> {
        let mut entered = None;
        if let Some(root) = self.chip.take().and_then(|chip| self.root_of(&chip.run)) {
            self.steps = self.path(&Level::Pulse(root));
        }
        for _ in 0..16 {
            let at = Instant::now();
            self.turn = None;
            self.sweep = None;
            let goal = self.time.goal();
            self.time.hold(goal, 0.0);
            entered = self.take_steps(at).or(entered);
            self.turn = None;
            if self.settled() {
                break;
            }
        }
        self.comets.clear();
        entered
    }
}

impl AppModel {
    /// The core the screen reads; the demonstration has none, whatever the app opened.
    pub(crate) fn pulsations_core(&self) -> Option<Arc<AppCore>> {
        self.core.clone().filter(|_| !self.pulsations_v4.demo)
    }

    /// Another project is open: what was on screen is not its own.
    pub(crate) fn own_pulses(&mut self, cx: &mut Context<Self>) {
        let project = self.open_project_id(cx);
        let state = &mut self.pulsations_v4;
        if state.project_id == project || state.demo {
            return;
        }
        *state = PulsationsV4 {
            project_id: project,
            pulse_view: state.pulse_view,
            bounds: state.bounds.clone(),
            bar_bounds: state.bar_bounds.clone(),
            branch_anchor: state.branch_anchor.clone(),
            wanted: state.wanted.take(),
            wanted_tab: state.wanted_tab.take(),
            came_from: state.came_from.take(),
            tick_scheduled: state.tick_scheduled,
            ..Default::default()
        };
        // What was typed was about the other project; the field stays.
        self.ensure_pulse_search(cx);
    }

    /// The review of a pulsation is what the developer has in front.
    pub(crate) fn reads_the_review(&self, cx: &gpui::App) -> bool {
        self.pulsations_v4.sheet_tab == SheetTab::Review && self.inside_implementation(cx)
    }

    /// Reads what ran again, off the interface thread. A refresh asked for while one runs is
    /// done once, after it.
    pub(crate) fn refresh_pulse_history(&mut self, cx: &mut Context<Self>) {
        if self.pulsations_v4.loaded_at.is_none()
            && let Some(view) = self.read_ui_preference(PulseView::PREFERENCE)
        {
            self.pulsations_v4.pulse_view = PulseView::from_id(&view);
        }
        self.own_pulses(cx);
        let project = self.open_project_id(cx);
        let (Some(core), Some(project_id)) = (self.pulsations_core(), project) else {
            self.join_pulses(cx);
            return;
        };
        if self.pulsations_v4.load_task.is_some() {
            self.pulsations_v4.load_again = true;
            return;
        }
        let since = chrono::Utc::now() - chrono::Duration::milliseconds(REACH);
        let since = since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let runtime = core.runtime_handle().clone();
        let asked = project_id.clone();
        self.pulsations_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || core.persistence().pulse_history(&asked, &since, MOST_RUNS))
                .await;
            this.update(cx, |model, cx| {
                model.pulsations_v4.load_task = None;
                model.pulsations_v4.loaded_at = Some(Instant::now());
                if model.open_project_id(cx).as_deref() == Some(&project_id) {
                    match read {
                        Ok(Ok(history)) => {
                            model.pulsations_v4.error = None;
                            model.take_pulse_history(history, cx);
                        }
                        Ok(Err(error)) => model.pulsations_v4.error = Some(error.to_string()),
                        Err(error) => model.pulsations_v4.error = Some(error.to_string()),
                    }
                }
                if std::mem::take(&mut model.pulsations_v4.load_again) {
                    model.refresh_pulse_history(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn pulses_loading(&self) -> bool {
        self.pulsations_v4.load_task.is_some() && self.pulsations_v4.read.is_none()
    }

    pub(crate) fn take_pulse_history(&mut self, history: PulseHistory, cx: &mut Context<Self>) {
        // The same runs are the same drawing: nothing under the pointer changes for them.
        if self.pulsations_v4.read.as_ref() == Some(&history) && !self.pipelines_moved() {
            return;
        }
        self.pulsations_v4.read = Some(history);
        self.join_pulses(cx);
    }

    /// A pipeline changed its name, its agents, its place or its connections since the runs were
    /// joined with it.
    fn pipelines_moved(&self) -> bool {
        let map = &self.pulsations_v4.map;
        let rects = self.pipelines_v4.tile_rects();
        self.pulse_lanes() != self.pulsations_v4.joined_with
            || rects.len() != map.tiles.len()
            || map.tiles.iter().any(|tile| {
                rects.get(&tile.id).map(|rect| snug_tile(*rect, GAP)) != Some(tile.rect)
            })
    }

    /// The pipelines of the project as lanes, in the order of their connections.
    fn pulse_lanes(&self) -> Vec<Lane> {
        let tiles = &self.pipelines_v4.tiles;
        let mut lanes: Vec<Lane> = tiles
            .iter()
            .filter(|tile| tile.kind != GridTileKind::ArchitectureDrawing)
            .map(lane_of)
            .collect();
        if !lanes.iter().any(|lane| lane.id == IMPLEMENTATION_PIPELINE) {
            lanes.insert(
                0,
                Lane {
                    id: IMPLEMENTATION_PIPELINE.into(),
                    name: "Implementation".into(),
                    trigger: "button".into(),
                    agents: Vec::new(),
                },
            );
        }
        let links: Vec<(String, String)> = self
            .pipelines_v4
            .inter_arrows
            .iter()
            .map(|arrow| (arrow.from_pipeline_id.clone(), arrow.to_pipeline_id.clone()))
            .collect();
        order_lanes(&mut lanes, &links);
        lanes
    }

    /// Joins the runs with the pipelines the project has now.
    pub(crate) fn join_pulses(&mut self, cx: &mut Context<Self>) {
        let lanes = self.pulse_lanes();
        let extra = self.runs_not_read(cx);
        let had = self.pulsations_v4.map.tiles.len();
        self.pulsations_v4.join(lanes, extra);
        self.place_pulse_map();
        self.pulsations_v4.place(Instant::now());
        // A camera the developer moved stays, unless what it looks at is another map.
        if !self.pulsations_v4.by_hand || had != self.pulsations_v4.map.tiles.len() {
            self.pulsations_v4.fit();
        }
        cx.notify();
    }

    /// The pulsations the history does not have and the screen still needs: those in the queue,
    /// one that was just created and the one the developer asked for.
    fn runs_not_read(&self, cx: &gpui::App) -> Vec<RunHistory> {
        let state = &self.pulsations_v4;
        if state.demo {
            return Vec::new();
        }
        let now = state.now();
        let known = self.pulsations.read(cx);
        let queue = known.coordination.iter().flat_map(|seen| &seen.queue);
        let queue: HashMap<&str, u64> = queue
            .map(|place| (place.pulsation_id.as_str(), place.sequence))
            .collect();
        let asked = state.wanted.as_ref().map(|(id, _)| id);
        let at = match &state.level {
            Level::Pulse(id) | Level::Inside(id) => Some(id),
            Level::Lanes | Level::Grid(_) => None,
        };
        let runs = known.pulsations.iter().filter_map(|pulsation| {
            let mut run = known_run(pulsation, now);
            let id = Some(&run.id);
            let place = queue.get(run.id.as_str());
            let new = run.end_ms.is_none()
                && pulsation.status != PulsationStatus::Idle
                && now - run.start_ms < JUST_CREATED;
            run.number = place.copied().unwrap_or_default();
            (place.is_some() || new || id == asked || id == at).then_some(run)
        });
        runs.collect()
    }

    /// The map keeps the places the `Pipelines` screen gives (`N182`), with the connections the
    /// runs showed besides those the definitions declare.
    fn place_pulse_map(&mut self) {
        let rects = self.pipelines_v4.tile_rects();
        let pulses = &self.pulsations_v4.pulses;
        let tiles: Vec<MapTile> = self
            .pipelines_v4
            .tiles
            .iter()
            .filter_map(|tile| {
                let view = self.pipelines_v4.tile_view(tile);
                let name = |id: &str| {
                    let file = tile.file.as_ref()?;
                    let agent = file.agents.iter().find(|agent| agent.id.as_str() == id);
                    let action = file.actions.iter().find(|action| action.id.as_str() == id);
                    agent
                        .map(|agent| agent_title(agent).0)
                        .or_else(|| Some(action_title(action?.action).0.to_owned()))
                };
                let nodes = view.graph.nodes.iter();
                Some(MapTile {
                    names: nodes
                        .map(|node| name(&node.id).unwrap_or_default())
                        .collect(),
                    id: tile.id.clone(),
                    title: tile.title.clone(),
                    lane: pulses.lane_by_id(&tile.id),
                    rect: snug_tile(*rects.get(&tile.id)?, GAP),
                    view,
                })
            })
            .collect();
        let mut arrows = self.pipelines_v4.inter_arrows.clone();
        for link in pulses.links() {
            let (from, to) = (&pulses.lanes[link.from].id, &pulses.lanes[link.to].id);
            let known = |arrow: &crate::pipelines_v4::InterPipelineArrow| {
                (&arrow.from_pipeline_id == from && &arrow.to_pipeline_id == to)
                    || (&arrow.from_pipeline_id == to && &arrow.to_pipeline_id == from)
            };
            if !arrows.iter().any(known) {
                arrows.push(crate::pipelines_v4::InterPipelineArrow {
                    from_pipeline_id: from.clone(),
                    to_pipeline_id: to.clone(),
                    label: String::new(),
                    bidirectional: link.both,
                });
            }
        }
        self.pulsations_v4.map = Rc::new(Map { tiles, arrows });
    }

    /// Reads again when a run of the open project moved, or when what is on screen got old.
    /// Called on every poll of the app.
    pub(crate) fn follow_pulse_history(&mut self, runs_moved: bool, cx: &mut Context<Self>) {
        let state = &self.pulsations_v4;
        let on_screen = self.active_view() == AppView::Pulsations;
        if state.demo || (!on_screen && state.read.is_none()) {
            return;
        }
        let old = state
            .loaded_at
            .is_none_or(|loaded| loaded.elapsed() >= STALE_AFTER);
        if (runs_moved || (on_screen && old)) && state.drag.is_none() {
            self.refresh_pulse_history(cx);
        }
    }

    /// The screen was opened: read, and go to the run another screen asked for.
    pub(crate) fn open_pulsations_screen(&mut self, cx: &mut Context<Self>) {
        self.ensure_pulse_search(cx);
        if self.pipelines_v4.tiles.is_empty() {
            self.refresh_pipelines_v4(cx);
        }
        self.refresh_pulse_history(cx);
        if self.pulsations_v4.read.is_some() && self.pipelines_moved() {
            self.join_pulses(cx);
        }
        self.pulsations_v4.seen_section = self.pulsations.read(cx).detail_section;
    }

    /// A pulsation chosen where the base is reviewed: that question is on the tab of the report,
    /// and it stays in front.
    pub(crate) fn choose_run_to_resume(&mut self, id: String, cx: &mut Context<Self>) {
        self.pulsations_v4.wanted_tab = Some(SheetTab::Report);
        self.select_pulsation(id, cx);
    }

    /// Another screen, the sidebar or a notice asked for a run.
    pub(crate) fn want_run_in_pulsations(&mut self, id: &str) {
        self.pulsations_v4.wanted = Some((id.to_owned(), Instant::now()));
    }

    // -------------------------------------------------------------- moving

    /// Every frame of the screen: the camera, the steps on the way and the tick of what lives.
    pub(crate) fn advance_pulsations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = Instant::now();
        let changed_pipelines = self.pulsations_v4.read.is_some()
            && self.pulsations_v4.map.tiles.len() != self.pipelines_v4.tiles.len();
        if changed_pipelines {
            self.join_pulses(cx);
        }
        if let Some((id, asked)) = self.pulsations_v4.wanted.take()
            && asked.elapsed() < WANTED_FOR + Duration::from_secs(8)
        {
            let mut known = self.pulsations_v4.pulses.run_by_id(&id);
            let listed = |id: &str, model: &Self, cx: &gpui::App| {
                let all = &model.pulsations.read(cx).pulsations;
                all.iter().any(|pulsation| pulsation.id == id)
            };
            if known.is_none() && listed(&id, self, cx) {
                // One older than what was read: it still opens, with what the app knows of it.
                self.pulsations_v4.wanted = Some((id.clone(), asked));
                self.join_pulses(cx);
                self.pulsations_v4.wanted = None;
                known = self.pulsations_v4.pulses.run_by_id(&id);
            }
            let from = self.pulsations_v4.came_from.take_if(|_| known.is_some());
            if let (Some(run), Some(from)) = (known, from) {
                self.fly_chip(run, from, at);
            } else if known.is_some() {
                let section = self.pulsations.read(cx).detail_section;
                let tab = self.pulsations_v4.wanted_tab.take();
                self.pulsations_v4.sheet_tab = tab.unwrap_or_else(|| tab_of(section));
                self.pulsations_v4.seen_section = section;
                self.go_in_pulsations(Level::Inside(id), cx);
            } else if self.pulsations_v4.load_task.is_some() || asked.elapsed() < WANTED_FOR {
                // Its history is still being read, or its project is still opening.
                self.pulsations_v4.wanted = Some((id, asked));
            } else if self.pulsations_v4.read.is_some() {
                self.pulsations_v4.wanted_tab = None;
                self.push_header_notice(
                    crate::session::HeaderNoticeKind::Notice,
                    "That run is older than what Pulsations shows.",
                    cx,
                );
            }
        }
        if let Some(chip) = self
            .pulsations_v4
            .chip
            .take_if(|chip| at.saturating_duration_since(chip.since) >= CHIP)
            && let Some(root) = self.pulsations_v4.root_of(&chip.run)
        {
            self.go_in_pulsations(Level::Pulse(root), cx);
        }
        self.follow_detail_section(cx);
        if let Some(entered) = self.pulsations_v4.take_steps(at) {
            self.entered_run(&entered, cx);
        }
        let to_review = self.inside_implementation(cx)
            && self.pulsations.read(cx).hitl.expected_checkpoint.is_some();
        let state = &mut self.pulsations_v4;
        if state.to_review != to_review {
            state.to_review = to_review;
            state.fit();
        }
        if state.fitted != state.size() && state.turn.is_none() {
            state.fit();
        }
        let more = state.advance(at) || state.chip.is_some();
        // The time went on under a still pointer: what was there is somewhere else now.
        if state.drag.is_none() && state.opening.is_none() {
            // With reduced motion it jumps, so what counts is that another stretch is on screen.
            if std::mem::replace(&mut state.drawn, state.time.span) != state.time.span {
                state.still = false;
                if matches!(state.hover, Some(Hover::Run(_))) {
                    state.hover = None;
                    state.hover_pulse = None;
                }
            }
            if !state.time.moving() && !state.still && state.settled() {
                state.still = true;
                if state.over {
                    let hover = self.pulse_hit(self.pulsations_v4.pointer);
                    self.take_hover(hover, cx);
                }
            }
        }
        let state = &mut self.pulsations_v4;
        if more || !state.settled() {
            window.request_animation_frame();
        } else {
            self.schedule_pulsations_tick(cx);
        }
    }

    fn schedule_pulsations_tick(&mut self, cx: &mut Context<Self>) {
        if self.pulsations_v4.tick_scheduled {
            return;
        }
        let beats = self.pulsations_v4.beats() && !crate::motion::reduced_motion();
        let wait = if beats { BEAT_TICK } else { QUIET_TICK };
        self.pulsations_v4.tick_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |model, cx| {
                model.pulsations_v4.tick_scheduled = false;
                if model.active_view() == AppView::Pulsations {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Goes to a level, by every step in between.
    pub(crate) fn go_in_pulsations(&mut self, target: Level, cx: &mut Context<Self>) {
        let steps = self.pulsations_v4.path(&target);
        self.pulsations_v4.steps = steps;
        self.pulsations_v4.search_open = false;
        cx.notify();
    }

    /// A run was entered: its definition is read, and a pulsation is the one the panels of the
    /// app are about.
    pub(crate) fn entered_run(&mut self, id: &str, cx: &mut Context<Self>) {
        self.mark_seen_on_home(id);
        let own = self
            .pulsations
            .read(cx)
            .pulsations
            .iter()
            .any(|pulsation| pulsation.id == id);
        if own && self.pulsations.read(cx).active_id().as_deref() != Some(id) {
            let tab = self.pulsations_v4.sheet_tab;
            self.select_pulsation(id.to_owned(), cx);
            self.pulsations_v4.wanted = None;
            self.pulsations_v4.sheet_tab = tab;
            self.pulsations_v4.seen_section = self.pulsations.read(cx).detail_section;
        }
        self.sync_viewing_execution(cx);
        self.read_run_definition(id, cx);
    }

    fn read_run_definition(&mut self, id: &str, cx: &mut Context<Self>) {
        let tile_file = self
            .pulsations_v4
            .pulses
            .run_by_id(id)
            .map(|run| self.pulsations_v4.pulses.runs[run].data.pipeline_id.clone())
            .and_then(|pipeline| self.pipelines_v4.tile(&pipeline))
            .and_then(|tile| tile.file.clone());
        // What the project has now is a good drawing until the version of the run arrives.
        if !self.pulsations_v4.files.contains_key(id)
            && let Some(file) = tile_file
        {
            self.draw_run(id, Arc::new(file));
        }
        let Some(core) = self.pulsations_core() else {
            return;
        };
        let runtime = core.runtime_handle().clone();
        let (asked, id) = (id.to_owned(), id.to_owned());
        self.pulsations_v4.file_task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || core.persistence().pipeline_execution(&asked))
                .await;
            this.update(cx, |model, cx| {
                if let Ok(Ok(Some(view))) = read {
                    let outputs = view
                        .nodes
                        .iter()
                        .filter_map(|node| Some((node.agent_id.clone(), node.output_text.clone()?)))
                        .collect();
                    model.pulsations_v4.outputs.insert(id.clone(), outputs);
                    model.draw_run(&id, Arc::new(view.definition));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn draw_run(&mut self, id: &str, file: Arc<PipelineFileV1>) {
        let state = &mut self.pulsations_v4;
        if let Some(run) = state.pulses.run_by_id(id) {
            let drawing = Drawing::new(&state.pulses.runs[run], Some(&file));
            state.drawings.insert(id.to_owned(), Rc::new(drawing));
        }
        state.files.insert(id.to_owned(), file);
        if state.level == Level::Inside(id.to_owned()) {
            let size = state.size();
            if size[0] > 1.0
                && !state.by_hand
                && let Some(drawing) = state.drawings.get(id)
            {
                state.inside_camera = drawing.camera(size[0], state.open_height());
            }
        }
    }

    /// `Esc` goes one level out, and what is open over the level goes first.
    pub(crate) fn pulsations_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let state = &mut self.pulsations_v4;
        if state.search_open {
            self.clear_pulse_search(cx);
            return true;
        }
        if state.sheet_full {
            state.sheet_full = false;
            state.fit();
        } else if state.agent.take().is_some() {
            state.panel_tab = PanelTab::Run;
        } else {
            let target = match &state.level {
                Level::Lanes if state.filter.is_empty() => return false,
                Level::Lanes => {
                    self.clear_pulse_filter(cx);
                    return true;
                }
                Level::Grid(_) => Level::Lanes,
                Level::Pulse(_) => match &state.saved {
                    Some((_, Some(lane))) => Level::Grid(lane.clone()),
                    _ => Level::Lanes,
                },
                Level::Inside(id) => match state.root_of(id) {
                    Some(root) => Level::Pulse(root),
                    None => Level::Lanes,
                },
            };
            if matches!((&state.level, &target), (Level::Pulse(_), Level::Grid(_))) {
                state.steps = vec![Go::Close];
            } else {
                self.go_in_pulsations(target, cx);
            }
        }
        cx.notify();
        true
    }

    /// The pulse, or the run of the chain, before or after the one on screen (`R31`).
    pub(crate) fn beside_in_pulsations(&self, forward: bool) -> Option<String> {
        let state = &self.pulsations_v4;
        let pulses = &state.pulses;
        let step = if forward { 1 } else { -1 };
        match &state.level {
            Level::Pulse(_) => {
                let other = pulses.neighbour(state.pulse()?, step, &state.filter)?;
                Some(pulses.runs[pulses.pulses[other].root].data.id.clone())
            }
            Level::Inside(id) => {
                let run = pulses.run_by_id(id)?;
                let chain = &pulses.pulse_of(run).runs;
                let at = chain.iter().position(|known| *known == run)?;
                let other = chain.get(at.checked_add_signed(step)?)?;
                Some(pulses.runs[*other].data.id.clone())
            }
            _ => None,
        }
    }

    pub(crate) fn go_beside_in_pulsations(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.pulsations_v4.settled() {
            return;
        }
        if let Some(id) = self.beside_in_pulsations(forward) {
            self.pulsations_v4.agent = None;
            self.pulsations_v4.steps = vec![Go::Beside(id)];
            cx.notify();
        }
    }

    pub(crate) fn set_pulse_view(&mut self, view: PulseView, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        if state.pulse_view == view || !state.settled() {
            return;
        }
        let from = state.shot();
        state.pulse_view = view;
        state.begin(Move::Fade, from, Instant::now());
        self.persist_ui_preference(PulseView::PREFERENCE, view.id());
        cx.notify();
    }

    /// Opens an agent of the run on screen in the panel, or closes it.
    pub(crate) fn select_pulse_agent(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        state.panel_tab = if agent.is_some() {
            PanelTab::Agent
        } else if state.inside().is_some() {
            PanelTab::Run
        } else {
            state.panel_tab
        };
        state.agent = agent;
        cx.notify();
    }

    // -------------------------------------------------------------- the time

    pub(crate) fn fly_to_preset(&mut self, preset: Option<Preset>, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        let now = state.now();
        let first = state.pulses.start().unwrap_or(now);
        let goal = state.time.goal();
        let span = match preset {
            Some(preset) => preset.span(now),
            // `Now` keeps how much time is seen and takes the present to the right.
            None => goal.moved(now as f64 + goal.length() * 0.1 - goal.to),
        };
        state.time.fly(
            span.kept(first, now),
            Duration::from_millis(620),
            Instant::now(),
        );
        cx.notify();
    }

    pub(crate) fn zoom_time(&mut self, factor: f64, x: Option<f32>, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        let now = state.now();
        let first = state.pulses.start().unwrap_or(now);
        let width = lanes::Layout::width(state.size());
        let part = x.map_or(0.5, |x| {
            f64::from(((x - lanes::NAMES) / width).clamp(0.0, 1.0))
        });
        let goal = state.time.goal().zoomed(factor, part).kept(first, now);
        state.time.follow(goal);
        cx.notify();
    }

    // -------------------------------------------------------------- filters and search

    pub(crate) fn set_pulse_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        state.grid_branch.clone_from(&branch);
        state.filter.branch = branch;
        cx.notify();
    }

    pub(crate) fn clear_pulse_filter(&mut self, cx: &mut Context<Self>) {
        self.pulsations_v4.filter = Default::default();
        self.pulsations_v4.grid_branch = None;
        self.clear_pulse_search(cx);
        cx.notify();
    }

    pub(crate) fn ensure_pulse_search(
        &mut self,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<NativeTextInput> {
        if let Some(input) = &self.pulsations_v4.search {
            return input.clone();
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Run, agent or #number", cx)
                .compact()
                .leading_inset(gpui::px(20.0))
        });
        let watch = cx.observe(&input, |model, input, cx| {
            let query = input.read(cx).value().to_owned();
            let state = &mut model.pulsations_v4;
            if query != state.filter.query {
                state.search_open = !query.trim().is_empty();
                state.search_pick = 0;
                state.filter.query = query;
                cx.notify();
            }
        });
        self.pulsations_v4._search = Some(watch);
        self.pulsations_v4.search = Some(input.clone());
        input
    }

    pub(crate) fn clear_pulse_search(&mut self, cx: &mut Context<Self>) {
        self.pulsations_v4.search_open = false;
        self.pulsations_v4.filter.query.clear();
        if let Some(input) = self.pulsations_v4.search.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        cx.notify();
    }

    /// What the search found, the newest first: the pulse and why it is there.
    pub(crate) fn pulse_results(&self) -> Vec<(usize, String)> {
        let state = &self.pulsations_v4;
        if state.filter.query.trim().is_empty() {
            return Vec::new();
        }
        state
            .pulses
            .pulses
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(index, pulse)| {
                Some((index, state.pulses.found(pulse, &state.filter.query)?))
            })
            .collect()
    }

    pub(crate) fn pick_pulse_result(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((pulse, _)) = self.pulse_results().into_iter().nth(index) else {
            return;
        };
        let pulses = &self.pulsations_v4.pulses;
        let root = pulses.runs[pulses.pulses[pulse].root].data.id.clone();
        self.clear_pulse_search(cx);
        self.go_in_pulsations(Level::Pulse(root), cx);
    }

    // -------------------------------------------------------------- the replay

    pub(crate) fn toggle_replay(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        if let Some(pulse) = state.pulse() {
            let now = state.now();
            let pulse = state.pulses.pulses[pulse].clone();
            state.replay.toggle(&pulse, now);
            cx.notify();
        }
    }

    pub(crate) fn seek_replay(&mut self, at: Ms, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        if let Some(pulse) = state.pulse() {
            let now = state.now();
            let pulse = state.pulses.pulses[pulse].clone();
            state.replay.seek(at, &pulse, now);
            state.comets.clear();
            cx.notify();
        }
    }

    pub(crate) fn step_replay(&mut self, forward: bool, cx: &mut Context<Self>) {
        let story = self.pulsations_v4.story();
        let state = &self.pulsations_v4;
        if let Some(pulse) = state.pulse() {
            let pulse = &state.pulses.pulses[pulse];
            let at = state.replay.beside(&story, pulse, state.now(), forward);
            self.seek_replay(at, cx);
        }
    }

    // -------------------------------------------------------------- the tabs of a run

    /// A section another part of the app asked for shows on its tab.
    fn follow_detail_section(&mut self, cx: &mut Context<Self>) {
        let section = self.pulsations.read(cx).detail_section;
        if section == self.pulsations_v4.seen_section {
            return;
        }
        self.pulsations_v4.seen_section = section;
        if self.inside_implementation(cx) {
            self.pulsations_v4.sheet_tab = tab_of(section);
        }
    }

    /// The run open is a pulsation the panels of the app know.
    pub(crate) fn inside_implementation(&self, cx: &gpui::App) -> bool {
        let Level::Inside(id) = &self.pulsations_v4.level else {
            return false;
        };
        self.pulsations.read(cx).active_id().as_ref() == Some(id)
    }

    pub(crate) fn select_sheet_tab(&mut self, tab: SheetTab, cx: &mut Context<Self>) {
        self.pulsations_v4.sheet_tab = tab;
        let section = match tab {
            SheetTab::History => None,
            SheetTab::Review => Some(PulsationDetailSection::Review),
            SheetTab::Preparation => Some(PulsationDetailSection::Preparation),
            SheetTab::Artifacts => Some(PulsationDetailSection::Artifacts),
            SheetTab::Report => Some(PulsationDetailSection::Overview),
        };
        if let Some(section) = section {
            self.pulsations
                .update(cx, |state, _| state.detail_section = section);
            self.pulsations_v4.seen_section = section;
        }
        cx.notify();
    }

    pub(crate) fn toggle_sheet_size(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        state.sheet_full = !state.sheet_full;
        if !state.sheet_full {
            state.fit();
        }
        cx.notify();
    }

    // -------------------------------------------------------------- to the other screens

    /// The run or the pulse on screen, where the `Pipelines` screen has it (`N189`).
    pub(crate) fn see_on_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.pulsations_v4;
        let Some(run) = state.run() else {
            return;
        };
        let run = &state.pulses.runs[run].data;
        let (pipeline, id) = (run.pipeline_id.clone(), run.id.clone());
        let agent = state.agent.clone();
        if self.pipelines_v4.tile(&pipeline).is_some() {
            self.open_pipeline_in_v4(pipeline.clone(), Some(id), cx);
            if let Some(agent) = agent {
                self.open_v4_agent_inspector(pipeline, agent, Some(window), cx);
            }
        }
        let go = UiCommand::Navigate(AppView::Agents);
        self.dispatch_ui_command(go, "pulsations", window, cx);
    }

    /// The `Logs` at the moment this screen shows: the run going then, and the agent in view.
    pub(crate) fn see_in_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.pulsations_v4;
        let at = state.now();
        let picked = state.run().map(|run| {
            let run = &state.pulses.runs[run].data;
            (run.id.clone(), run.pipeline_id.clone(), state.agent.clone())
        });
        if let Some((_, pipeline, Some(agent))) = &picked {
            let docked = self.dock_agent_of(pipeline, agent);
            self.agents
                .update(cx, |agents, _| agents.selected_agent = Some(docked));
        }
        let go = UiCommand::Navigate(AppView::Logs);
        self.dispatch_ui_command(go, "pulsations", window, cx);
        if let Some((execution, _, agent)) = picked {
            self.logs_v4.visit = Some(AppView::Pulsations);
            self.want_log(
                Wanted::Moment {
                    execution,
                    agent,
                    at,
                },
                cx,
            );
        }
    }

    pub(crate) fn see_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.pulsations_v4;
        if let (Some(run), Some(agent)) = (state.run(), state.agent.clone()) {
            let pipeline = state.pulses.runs[run].data.pipeline_id.clone();
            self.jump_from_block(&pipeline, &agent, None, window, cx);
        }
    }

    // -------------------------------------------------------------- the pointer

    fn pulse_point(&self, position: Point<Pixels>) -> Point2 {
        let origin = self.pulsations_v4.bounds.get().origin;
        [
            f32::from(position.x - origin.x),
            f32::from(position.y - origin.y),
        ]
    }

    /// What is at a point of the stage.
    pub(crate) fn pulse_hit(&self, at: Point2) -> Option<Hover> {
        let state = &self.pulsations_v4;
        if !state.settled() {
            return None;
        }
        let now = state.now();
        match &state.level {
            Level::Lanes => {
                if at[0] >= lanes::NAMES && at[1] < lanes::RULER {
                    return Some(Hover::Ruler);
                }
                let layout = state.lanes_layout();
                layout
                    .hit(&state.pulses, &state.lit(), at, now)
                    .map(Hover::Run)
            }
            Level::Grid(lane) => {
                let grid = state.grid_of(lane)?;
                grid::Layout::new(&grid, state.size())
                    .hit(&grid, at)
                    .map(Hover::Grid)
            }
            Level::Pulse(_) => {
                let pulse = &state.pulses.pulses[state.pulse()?];
                match state.pulse_view {
                    PulseView::Map => state
                        .map
                        .hit(&state.pulses, pulse, state.map_camera, at)
                        .map(Hover::Map),
                    PulseView::Trace => {
                        let layout = trace::Layout::new(
                            &state.pulses,
                            pulse,
                            &state.folded,
                            state.size(),
                            state.trace_scroll,
                            now,
                        );
                        layout.hit(at).cloned().map(Hover::Trace)
                    }
                }
            }
            Level::Inside(id) => {
                if at[1] > state.open_height() - 70.0 {
                    return None;
                }
                let block = state.drawings.get(id)?.hit(state.inside_camera, at)?;
                Some(Hover::Block(block.id.clone()))
            }
        }
    }

    pub(crate) fn point_at_pulses(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.pulse_point(position);
        self.pulsations_v4.pointer = at;
        self.pulsations_v4.over = true;
        let hover = self.pulse_hit(at);
        self.take_hover(hover, cx);
    }

    fn take_hover(&mut self, hover: Option<Hover>, cx: &mut Context<Self>) {
        if hover == self.pulsations_v4.hover {
            // The tip follows the pointer.
            if hover.is_some() {
                cx.notify();
            }
            return;
        }
        let state = &mut self.pulsations_v4;
        let pulse = match &hover {
            Some(Hover::Run(run)) => Some(state.pulses.runs[*run].pulse),
            _ => None,
        };
        if pulse != state.hover_pulse.map(|(pulse, _)| pulse) {
            state.hover_pulse = pulse.map(|pulse| (pulse, Instant::now()));
        }
        state.hover = hover;
        cx.notify();
    }

    pub(crate) fn leave_pulses(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        state.over = false;
        if state.drag.is_none() && state.hover.take().is_some() {
            state.hover_pulse = None;
            cx.notify();
        }
    }

    pub(crate) fn press_on_pulses(&mut self, position: Point<Pixels>) {
        let at = self.pulse_point(position);
        let state = &mut self.pulsations_v4;
        if !state.settled() {
            return;
        }
        state.time.stop();
        let camera = match state.level {
            Level::Inside(_) => state.inside_camera,
            _ => state.map_camera,
        };
        state.drag = Some(match state.level {
            Level::Lanes if at[0] >= lanes::NAMES && at[1] < lanes::RULER => Drag::Range {
                from: at[0],
                to: at[0],
            },
            Level::Lanes => Drag::Time {
                start: at,
                span: state.time.goal(),
                last: (at[0], Instant::now()),
                speed: 0.0,
                moved: false,
            },
            Level::Pulse(_) if state.pulse_view == PulseView::Trace => Drag::Rows {
                start: at,
                scroll: state.trace_scroll,
                moved: false,
            },
            _ => Drag::Camera {
                start: at,
                camera,
                moved: false,
            },
        });
    }

    pub(crate) fn drag_pulses(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.pulse_point(position);
        let state = &mut self.pulsations_v4;
        let now = state.now();
        let first = state.pulses.start().unwrap_or(now);
        let width = lanes::Layout::width(state.size());
        let far = |start: Point2| (at[0] - start[0]).hypot(at[1] - start[1]) > DRAG_THRESHOLD;
        let mut reach = None;
        match &mut state.drag {
            Some(Drag::Time {
                start,
                span,
                last,
                speed,
                moved,
            }) => {
                *moved |= far(*start);
                if *moved {
                    let by = -f64::from((at[0] - start[0]) / width) * span.length();
                    let clock = Instant::now();
                    let seconds = clock.saturating_duration_since(last.1).as_secs_f64();
                    if seconds > 0.004 {
                        // What the hand does last counts the most.
                        let fresh = f64::from(at[0] - last.0) / seconds;
                        *speed = *speed * 0.4 + fresh * 0.6;
                        *last = (at[0], clock);
                    }
                    let held = span.moved(by).kept(first, now);
                    state.time.hold(held, 0.0);
                }
            }
            Some(Drag::Range { to, .. }) => {
                *to = at[0].clamp(lanes::NAMES, lanes::NAMES + width);
            }
            Some(Drag::Camera {
                start,
                camera,
                moved,
            }) => {
                *moved |= far(*start);
                if *moved {
                    let held = crate::pipelines_v4::world::Camera {
                        x: camera.x + at[0] - start[0],
                        y: camera.y + at[1] - start[1],
                        k: camera.k,
                    };
                    state.by_hand = true;
                    if matches!(state.level, Level::Inside(_)) {
                        state.inside_camera = held;
                    } else {
                        state.map_camera = held;
                    }
                }
            }
            Some(Drag::Rows {
                start,
                scroll,
                moved,
            }) => {
                *moved |= far(*start);
                if *moved {
                    reach = Some(*scroll + start[1] - at[1]);
                }
            }
            None => return,
        }
        if let Some(scroll) = reach {
            self.scroll_trace_to(scroll);
        }
        self.pulsations_v4.hover = None;
        cx.notify();
    }

    fn scroll_trace_to(&mut self, scroll: f32) {
        let state = &mut self.pulsations_v4;
        let Some(pulse) = state.pulse() else {
            return;
        };
        let layout = trace::Layout::new(
            &state.pulses,
            &state.pulses.pulses[pulse],
            &state.folded,
            state.size(),
            0.0,
            state.now(),
        );
        state.trace_scroll = scroll.clamp(0.0, layout.reach);
    }

    pub(crate) fn release_pulses(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.pulse_point(position);
        let state = &mut self.pulsations_v4;
        let now = state.now();
        let first = state.pulses.start().unwrap_or(now);
        let moved = match state.drag.take() {
            Some(Drag::Time {
                moved, last, speed, ..
            }) => {
                // A hand that rested before it let go leaves the time where it is.
                if moved && last.1.elapsed() < Duration::from_millis(60) {
                    let goal = state.time.goal();
                    state.time.hold(goal, speed.clamp(-4000.0, 4000.0));
                }
                moved
            }
            Some(Drag::Range { from, to }) => {
                if (to - from).abs() > 10.0 {
                    let layout = state.lanes_layout();
                    let span = Span {
                        from: layout.time(from.min(to)),
                        to: layout.time(from.max(to)),
                    };
                    state.time.fly(
                        span.kept(first, now),
                        Duration::from_millis(520),
                        Instant::now(),
                    );
                }
                true
            }
            Some(Drag::Camera { moved, .. } | Drag::Rows { moved, .. }) => moved,
            None => return,
        };
        if !moved {
            self.click_pulses(at, cx);
        }
        cx.notify();
    }

    fn click_pulses(&mut self, at: Point2, cx: &mut Context<Self>) {
        let hit = self.pulse_hit(at);
        let state = &mut self.pulsations_v4;
        let id = |run: usize| state.pulses.runs[run].data.id.clone();
        let root = |run: usize| id(state.pulses.pulse_of(run).root);
        match hit {
            Some(Hover::Run(run)) => {
                let target = Level::Pulse(root(run));
                self.go_in_pulsations(target, cx);
            }
            Some(Hover::Grid(GridHit::Run(run) | GridHit::Cell { run, .. })) => {
                let target = Level::Pulse(root(run));
                self.go_in_pulsations(target, cx);
            }
            Some(Hover::Map(MapHit::Run(run))) => {
                let target = Level::Inside(id(run));
                self.go_in_pulsations(target, cx);
            }
            Some(Hover::Map(MapHit::Agent { run, agent })) => {
                let target = Level::Inside(id(run));
                state.agent = Some(agent);
                self.go_in_pulsations(target, cx);
            }
            Some(Hover::Trace(row)) => {
                let layout = trace::Layout::new(
                    &state.pulses,
                    &state.pulses.pulses[state.pulses.runs[row.run].pulse],
                    &state.folded,
                    state.size(),
                    state.trace_scroll,
                    state.now(),
                );
                let run = id(row.run);
                if layout.on_fold(&row, at[0]) {
                    let mut folded: HashSet<String> = (*state.folded).clone();
                    if !folded.remove(&run) {
                        folded.insert(run);
                    }
                    state.folded = Rc::new(folded);
                    self.scroll_trace_to(self.pulsations_v4.trace_scroll);
                    return;
                }
                state.agent = row.agent.map(|agent| {
                    state.pulses.runs[row.run].data.agents[agent]
                        .agent_id
                        .clone()
                });
                self.go_in_pulsations(Level::Inside(run), cx);
            }
            Some(Hover::Block(block)) => {
                let same = state.agent.as_ref() == Some(&block);
                self.select_pulse_agent((!same).then_some(block), cx);
            }
            Some(Hover::Map(MapHit::Other(_)) | Hover::Ruler) => {}
            None => {
                if state.agent.is_some() {
                    self.select_pulse_agent(None, cx);
                }
            }
        }
    }

    pub(crate) fn scroll_pulses(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let at = self.pulse_point(event.position);
        let [across, down] = match event.delta {
            ScrollDelta::Lines(lines) => [lines.x * 48.0, lines.y * 48.0],
            ScrollDelta::Pixels(pixels) => [f32::from(pixels.x), f32::from(pixels.y)],
        };
        if !self.pulsations_v4.settled() {
            return;
        }
        let state = &mut self.pulsations_v4;
        match state.level {
            Level::Lanes => {
                let sideways = if event.modifiers.shift && across == 0.0 {
                    down
                } else {
                    across
                };
                if sideways == 0.0 {
                    self.zoom_time((-f64::from(down) * 0.0022).exp(), Some(at[0]), cx);
                    return;
                }
                let now = state.now();
                let first = state.pulses.start().unwrap_or(now);
                let goal = state.time.goal();
                let part = f64::from(sideways / lanes::Layout::width(state.size()));
                let goal = goal.moved(-part * goal.length()).kept(first, now);
                state.time.follow(goal);
            }
            Level::Pulse(_) if state.pulse_view == PulseView::Trace => {
                let scroll = state.trace_scroll - down;
                self.scroll_trace_to(scroll);
            }
            Level::Pulse(_) | Level::Inside(_) => {
                let inside = matches!(state.level, Level::Inside(_));
                let camera = if inside {
                    &mut state.inside_camera
                } else {
                    &mut state.map_camera
                };
                let factor = (down * 0.0018).exp();
                let factor = (camera.k * factor).clamp(0.25, 2.4) / camera.k;
                *camera = camera.zoomed_at(factor, at);
                state.by_hand = true;
            }
            Level::Grid(_) => {}
        }
        cx.notify();
    }
}

fn tab_of(section: PulsationDetailSection) -> SheetTab {
    match section {
        PulsationDetailSection::Review => SheetTab::Review,
        // What a run opens on when nobody asked for a section.
        PulsationDetailSection::Overview => SheetTab::History,
        PulsationDetailSection::Preparation => SheetTab::Preparation,
        PulsationDetailSection::Artifacts => SheetTab::Artifacts,
    }
}

/// How long the chip of an arrival flies to its pulse (`N200`).
pub(crate) const CHIP: Duration = Duration::from_millis(900);

impl AppModel {
    /// A trip from another screen: the run is opened, and a chip flies from where it was
    /// clicked to its pulse.
    pub(crate) fn arrive_in_pulsations(&mut self, run: &str, from: Point<Pixels>) {
        self.want_run_in_pulsations(run);
        self.pulsations_v4.came_from = Some(from);
    }

    /// The lanes come to rest on the day of the run, and its chip flies to the pulse.
    fn fly_chip(&mut self, run: usize, from: Point<Pixels>, at: Instant) {
        let from = self.pulse_point(from);
        let state = &mut self.pulsations_v4;
        state.steps = state.path(&Level::Lanes);
        state.settle();
        let now = state.now();
        let first = state.pulses.start().unwrap_or(now);
        let data = &state.pulses.runs[run].data;
        let day = Preset::Day.span(now);
        // The present stays on screen when the run is of today; an older one goes to the middle.
        let span = if data.start_ms as f64 > day.from {
            day
        } else {
            day.moved(data.start_ms as f64 - day.centre())
        };
        state.time.hold(span.kept(first, now), 0.0);
        state.chip = Some(super::Chip {
            run: data.id.clone(),
            label: state.pulses.runs[run].label(),
            from,
            since: if crate::motion::reduced_motion() {
                at.checked_sub(CHIP).unwrap_or(at)
            } else {
                at
            },
        });
    }

    /// Opens the offline demonstration: the week of the prototype, or the load of the gate.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn seed_pulsations_demo(&mut self, large: bool, cx: &mut Context<Self>) {
        let (tiles, arrows, layout) = super::demo::tiles(large);
        self.pipelines_v4.demo = true;
        self.pipelines_v4.tiles = tiles;
        self.pipelines_v4.inter_arrows = arrows;
        self.pipelines_v4.layout = layout;
        let project_id = self.open_project_id(cx);
        self.pulsations_v4 = PulsationsV4 {
            demo: true,
            project_id,
            bounds: self.pulsations_v4.bounds.clone(),
            bar_bounds: self.pulsations_v4.bar_bounds.clone(),
            branch_anchor: self.pulsations_v4.branch_anchor.clone(),
            tick_scheduled: self.pulsations_v4.tick_scheduled,
            fixed_now: self.pulsations_v4.fixed_now,
            ..Default::default()
        };
        self.ensure_pulse_search(cx);
        let now = self.pulsations_v4.now();
        self.take_pulse_history(super::demo::history(now, large), cx);
        super::demo_review::seed(self, cx);
    }

    /// The keys of the screen. They are listed in Settings and never on the screen (`N195`).
    pub(crate) fn pulsations_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let on_lanes = self.pulsations_v4.level == Level::Lanes;
        let on_pulse = matches!(self.pulsations_v4.level, Level::Pulse(_) | Level::Inside(_));
        match event.keystroke.key.as_str() {
            "/" => {
                let input = self.ensure_pulse_search(cx);
                gpui::Focusable::focus_handle(input.read(cx), cx).focus(window);
            }
            "space" if on_pulse => {
                if !self.take_space(window) {
                    return false;
                }
                self.toggle_replay(cx);
            }
            "left" | "right" if on_pulse => {
                self.go_beside_in_pulsations(event.keystroke.key == "right", cx);
            }
            "left" | "right" if on_lanes => {
                let state = &mut self.pulsations_v4;
                let now = state.now();
                let first = state.pulses.start().unwrap_or(now);
                let goal = state.time.goal();
                let side = if event.keystroke.key == "right" {
                    0.25
                } else {
                    -0.25
                };
                let goal = goal.moved(goal.length() * side).kept(first, now);
                state.time.follow(goal);
                cx.notify();
            }
            "+" | "=" if on_lanes => self.zoom_time(1.0 / 1.6, None, cx),
            "-" if on_lanes => self.zoom_time(1.6, None, cx),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
impl AppModel {
    /// Inside the run of the active pulsation, on the section the model is at, with nothing
    /// still on its way.
    pub(crate) fn open_active_run_for_test(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pulsations.read(cx).active_id() else {
            return;
        };
        let section = self.pulsations.read(cx).detail_section;
        self.pulsations_v4.wanted = Some((id.clone(), Instant::now()));
        self.join_pulses(cx);
        let state = &mut self.pulsations_v4;
        state.seen_section = section;
        state.sheet_tab = match tab_of(section) {
            SheetTab::History => SheetTab::Report,
            tab => tab,
        };
        state.steps = state.path(&Level::Inside(id));
        state.wanted = None;
        state.settle();
        cx.notify();
    }
}
