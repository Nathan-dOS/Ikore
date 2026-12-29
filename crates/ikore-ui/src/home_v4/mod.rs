//! Feature 28 Sublayer 4D5a: the Home (`N234`, `N235`, `R71`–`R78`, `R82`), the one screen that
//! looks at every project. It answers from top to bottom, as a front page does: what needs you,
//! the pulse of each project, what happened since you left and how the week went.
//!
//! `story` works the sentences and the numbers out, `strip` draws the pulses, `charts` the week,
//! `view` is the page and `panel` its panel. `trip` goes to the other screens by a zoom from the
//! thing that was clicked and comes back to it (`N238`). The queue is the one of `needs_you`: the
//! same items, the same answers and the same commands as the quick card.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Bounds, Context, Entity, Pixels, Point, ScrollHandle, Subscription, Task,
    Window,
};
use ikore_core::persistence_service::{
    DayUsage, HomeQuery, HomeReading, NeedsYouItem, PulseHistory,
};
use serde_json::{Value, json};

use self::story::{Aim, Expected, Found, Line, Project, Week};
use self::trip::{Came, Trip};
use crate::app_model::{AppModel, AppView};
use crate::needs_you::words;
use crate::pulsations_v4::history::{HOUR, MINUTE, Ms, Pulses};
use crate::pulsations_v4::timeline::midnight;
use crate::text_input::NativeTextInput;

pub(crate) mod charts;
pub(crate) mod demo;
pub(crate) mod panel;
pub(crate) mod story;
pub(crate) mod strip;
pub(crate) mod trip;
pub(crate) mod view;

/// The Home counts as left after this long without being looked at: a trip to another screen and
/// back keeps what happened "since you left" as it was.
const AWAY: Ms = 30 * MINUTE;
/// Without a last visit, the Home tells the last day.
const FIRST_LOOK: Ms = 24 * HOUR;
const VISIT_KEY: &str = "ui.home.visit";
/// How old what is on screen may get before it is read again.
const STALE_AFTER: Duration = Duration::from_secs(15);
/// The soft beat of what runs, and the slow tick that moves the hour when nothing does.
const BEAT_TICK: Duration = Duration::from_millis(50);
const QUIET_TICK: Duration = Duration::from_secs(20);
const MOST_RUNS: usize = 600;
/// What was answered today, at most.
const RECEIPTS: usize = 60;
/// What was opened, at most.
const SEEN: usize = 400;
/// Things of the queue on screen before "Show more".
pub(crate) const QUEUE_ROWS: usize = 8;

/// The answered one leaves to the right, and then its place closes (`R71`).
pub(crate) const LEAVES: Duration = Duration::from_millis(220);
pub(crate) const OPENS: Duration = Duration::from_millis(340);
/// The bands come in order as the app opens (`R82`).
pub(crate) const ARRIVES: Duration = Duration::from_millis(320);
pub(crate) const ARRIVES_STEP: Duration = Duration::from_millis(42);
pub(crate) const GROWS: Duration = Duration::from_millis(900);
pub(crate) const GROWS_STEP: Duration = Duration::from_millis(90);
pub(crate) const GROWS_AFTER: Duration = Duration::from_millis(380);
/// And again, faster, when another project is chosen.
pub(crate) const FILTERS: Duration = Duration::from_millis(260);
pub(crate) const FILTERS_STEP: Duration = Duration::from_millis(50);
pub(crate) const FLASH: Duration = Duration::from_millis(1_200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tab {
    #[default]
    Item,
    Week,
    System,
}

/// What the panel is about. Without a choice it is the open thing of the queue (`R77`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Picked {
    Run { project: String, run: String },
    Line(String),
}

/// A chart of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chart {
    Tokens,
    Runs,
    Failures,
    Typical,
    Rework,
}

/// A place of a project that is not the Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) project: Option<String>,
    pub(crate) view: AppView,
    /// What was open there.
    pub(crate) what: Option<String>,
}

/// Something answered today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub(crate) at: Ms,
    pub(crate) project: String,
    pub(crate) words: String,
}

/// What the Home keeps from one opening of the app to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Visit {
    /// When the developer left, the last time they were really away.
    since: Option<Ms>,
    /// How long they were away then.
    away: Ms,
    /// The last moment the Home was on screen.
    seen_at: Option<Ms>,
    /// What was opened, here or on another screen, and when.
    seen: HashMap<String, Ms>,
    resolved: Vec<Resolved>,
}

impl Visit {
    fn write(&self) -> String {
        let resolved: Vec<Value> = self
            .resolved
            .iter()
            .map(|done| json!({"at": done.at, "project": done.project, "words": done.words}))
            .collect();
        json!({
            "since": self.since,
            "away": self.away,
            "seenAt": self.seen_at,
            "seen": self.seen,
            "resolved": resolved,
        })
        .to_string()
    }

    /// What cannot be read is as if it had never been written.
    fn read(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let words = |value: &Value| value.as_str().map(str::to_owned);
        let list = |name: &str| value[name].as_array().cloned().unwrap_or_default();
        Some(Self {
            since: value["since"].as_i64(),
            away: value["away"].as_i64().unwrap_or_default(),
            seen_at: value["seenAt"].as_i64(),
            seen: value["seen"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(what, at)| Some((what.clone(), at.as_i64()?)))
                .collect(),
            resolved: list("resolved")
                .iter()
                .filter_map(|done| {
                    Some(Resolved {
                        at: done["at"].as_i64()?,
                        project: words(&done["project"])?,
                        words: words(&done["words"])?,
                    })
                })
                .collect(),
        })
    }
}

/// The answered one, on its way out.
pub(crate) struct Leaving {
    pub(crate) item: NeedsYouItem,
    /// Its place in the queue.
    pub(crate) index: usize,
    pub(crate) height: f32,
    pub(crate) since: Instant,
}

/// The pulse under the pointer, and where the pointer is in the window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hover {
    pub(crate) project: String,
    pub(crate) run: String,
    pub(crate) at: Point<Pixels>,
}

/// Where a band of the page was drawn last, with the page at its top.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct BandPlace {
    pub(crate) top: Pixels,
    pub(crate) height: Pixels,
    /// The width of the page then: at another one it is as tall as it wants again.
    pub(crate) width: Pixels,
}

impl BandPlace {
    /// Out of sight, and not about to be seen with the next turn of the wheel.
    pub(crate) fn is_far(&self, page: Bounds<Pixels>, scrolled: Pixels) -> bool {
        const NEAR: Pixels = gpui::px(160.0);
        let top = self.top + scrolled;
        self.height > gpui::px(0.0)
            && self.width == page.size.width
            && (top > page.bottom() + NEAR || top + self.height < page.top() - NEAR)
    }
}

pub(crate) struct HomeV4 {
    pub(crate) projects: Vec<Project>,
    read: Option<HomeReading>,
    usage: Vec<DayUsage>,
    pub(crate) loaded: bool,
    load_task: Option<Task<()>>,
    load_again: bool,
    loaded_at: Option<Instant>,
    pub(crate) error: Option<String>,
    /// The offline demonstration: nothing is read from the core.
    pub(crate) demo: bool,

    pub(crate) filter: Option<String>,
    pub(crate) lines: Vec<Line>,
    pub(crate) week: Week,
    visit: Option<Visit>,
    /// When the visit was last written down.
    written_at: Option<Ms>,
    /// Where the developer was before the Home, to go on from there (`UF8`).
    pub(crate) place: Option<Place>,

    pub(crate) show_all: bool,
    pub(crate) show_resolved: bool,
    pub(crate) show_quiet: bool,
    pub(crate) picked: Option<Picked>,
    pub(crate) tab: Tab,
    pub(crate) chart: Option<Chart>,
    pub(crate) hover: Option<Hover>,

    pub(crate) search: Option<Entity<NativeTextInput>>,
    _search: Option<Subscription>,
    pub(crate) query: String,
    pub(crate) search_open: bool,
    pub(crate) search_pick: usize,

    pub(crate) scroll: ScrollHandle,
    pub(crate) panel_scroll: ScrollHandle,
    /// Where each thing that leads somewhere is on the window, by its key.
    pub(crate) places: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) bands: Rc<[Cell<BandPlace>; 4]>,
    /// The frame of the screen: what a trip grows to.
    pub(crate) frame: Rc<Cell<Bounds<Pixels>>>,

    pub(crate) arrived: Option<Instant>,
    pub(crate) filtered: Option<Instant>,
    pub(crate) leaving: Vec<Leaving>,
    /// The open thing, the one that closes, and since when.
    pub(crate) open: Option<String>,
    pub(crate) folding: Option<(String, f32)>,
    pub(crate) turned: Option<Instant>,
    /// How tall the open one is with everything it has.
    pub(crate) height: Rc<Cell<f32>>,
    /// Brings the open one into sight at the next frames.
    reveal: u8,
    pub(crate) flash: Option<(String, Instant)>,
    pub(crate) trip: Option<Trip>,
    /// The way back of the last trip.
    pub(crate) came: Option<Came>,
    /// Where the trip goes once the project it needs is open.
    pub(crate) pending: Option<(String, trip::Go)>,

    clock: Instant,
    tick_scheduled: bool,
    /// Tests and the latency gate hold the hour still.
    pub(crate) fixed_now: Option<Ms>,
}

impl Default for HomeV4 {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            read: None,
            usage: Vec::new(),
            loaded: false,
            load_task: None,
            load_again: false,
            loaded_at: None,
            error: None,
            demo: false,
            filter: None,
            lines: Vec::new(),
            week: Week::default(),
            visit: None,
            written_at: None,
            place: None,
            show_all: false,
            show_resolved: false,
            show_quiet: false,
            picked: None,
            tab: Tab::default(),
            chart: None,
            hover: None,
            search: None,
            _search: None,
            query: String::new(),
            search_open: false,
            search_pick: 0,
            scroll: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            places: Rc::default(),
            bounds: Rc::default(),
            bands: Rc::default(),
            frame: Rc::default(),
            arrived: None,
            filtered: None,
            leaving: Vec::new(),
            open: None,
            folding: None,
            turned: None,
            height: Rc::default(),
            reveal: 0,
            flash: None,
            trip: None,
            came: None,
            pending: None,
            clock: Instant::now(),
            tick_scheduled: false,
            fixed_now: None,
        }
    }
}

impl HomeV4 {
    /// Nothing of the reading on its way comes back.
    pub(crate) fn stop_reading(&mut self) {
        self.load_task = None;
        self.load_again = false;
    }
}

#[cfg(test)]
impl HomeV4 {
    pub(crate) fn is_reading(&self) -> bool {
        self.load_task.is_some()
    }

    /// The next reading is new, even of the same runs.
    pub(crate) fn forget_reading(&mut self) {
        self.read = None;
    }
}

impl HomeV4 {
    pub(crate) fn now(&self) -> Ms {
        self.fixed_now
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    /// The projects on screen: every one of them, or the chosen one.
    pub(crate) fn shown(&self) -> Vec<&Project> {
        self.projects
            .iter()
            .filter(|project| self.is_shown(&project.id))
            .collect()
    }

    pub(crate) fn is_shown(&self, project: &str) -> bool {
        self.filter.as_deref().is_none_or(|only| only == project)
    }

    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// Since when "since you left" counts.
    pub(crate) fn since(&self) -> Ms {
        self.visit
            .as_ref()
            .and_then(|visit| visit.since)
            .unwrap_or_else(|| self.now() - FIRST_LOOK)
            .max(self.now() - story::REACH)
    }

    /// How long the developer was away. `None` before the first real absence.
    pub(crate) fn away(&self) -> Option<Ms> {
        let visit = self.visit.as_ref()?;
        visit.since.map(|_| visit.away)
    }

    pub(crate) fn has_seen(&self, line: &Line) -> bool {
        let Some(visit) = &self.visit else {
            return false;
        };
        let run = line.run.as_ref();
        let opened = run.filter(|_| line.id.starts_with("run:"));
        let at = visit
            .seen
            .get(&line.id)
            .max(opened.and_then(|run| visit.seen.get(run)));
        // A run looked at while it still went on ended unseen.
        let end = opened
            .zip(line.project.as_ref())
            .and_then(|(run, (project, _))| {
                let pulses = &self.project(project)?.pulses;
                pulses.runs[pulses.run_by_id(run)?].data.end_ms
            });
        at.is_some_and(|at| end.is_none_or(|end| *at >= end))
    }

    /// What was answered today, the newest first, of the projects on screen.
    pub(crate) fn resolved_today(&self) -> Vec<&Resolved> {
        let today = crate::pulsations_v4::timeline::day_start(self.now());
        self.visit
            .iter()
            .flat_map(|visit| visit.resolved.iter().rev())
            .filter(|done| done.at >= today && self.is_shown(&done.project))
            .collect()
    }

    /// The soft beat of what runs, still with reduced motion.
    pub(crate) fn beat(&self, now: Instant) -> f32 {
        if crate::motion::reduced_motion() {
            return 0.5;
        }
        let seconds = now.saturating_duration_since(self.clock).as_secs_f32();
        0.5 + 0.5 * (seconds * std::f32::consts::TAU / 1.5).sin()
    }

    /// The Home is on screen at `now`. Being away long enough opens a new "since you left".
    fn look(&mut self, now: Ms) {
        let visit = self.visit.get_or_insert_default();
        if let Some(seen) = visit.seen_at.filter(|seen| now - seen >= AWAY) {
            visit.since = Some(seen);
            visit.away = now - seen;
            // What was opened on another screen meanwhile is not new.
            visit.seen.retain(|_, at| *at >= seen);
        }
        visit.seen_at = Some(now);
    }

    /// Moves what is on the way along. True while something still moves.
    fn advance(&mut self, at: Instant) -> bool {
        let over = |since: Instant, time: Duration| at.saturating_duration_since(since) >= time;
        self.leaving
            .retain(|leaving| !over(leaving.since, LEAVES + OPENS));
        if self.turned.is_some_and(|since| over(since, OPENS)) {
            self.turned = None;
            self.folding = None;
        }
        if self
            .arrived
            .is_some_and(|since| over(since, arrival_length()))
        {
            self.arrived = None;
        }
        if self
            .filtered
            .is_some_and(|since| over(since, FILTERS + FILTERS_STEP * 4))
        {
            self.filtered = None;
        }
        if self
            .flash
            .as_ref()
            .is_some_and(|(_, since)| over(*since, FLASH))
        {
            self.flash = None;
        }
        !self.leaving.is_empty()
            || self.turned.is_some()
            || self.arrived.is_some()
            || self.filtered.is_some()
            || self.flash.is_some()
    }

    fn runs_now(&self) -> bool {
        self.shown().iter().any(|project| project.now()[0] > 0)
    }

    /// Puts what was read on screen, in the order it had: a project never changes place while it
    /// is looked at.
    fn take_projects(&mut self, mut found: Vec<Project>, order: &[String]) {
        let place = |id: &str, known: &[Project]| {
            known
                .iter()
                .position(|project| project.id == id)
                .or_else(|| Some(known.len() + order.iter().position(|other| other == id)?))
                .unwrap_or(usize::MAX)
        };
        let known = std::mem::take(&mut self.projects);
        found.sort_by_key(|project| place(&project.id, &known));
        self.projects = found;
        if let Some(only) = &self.filter
            && self.project(only).is_none()
        {
            self.filter = None;
        }
    }
}

fn arrival_length() -> Duration {
    ARRIVES + ARRIVES_STEP * view::STEPS as u32 + GROWS
}

/// How far something that began at `since` is, from 0 to 1.
pub(crate) fn part(since: Instant, after: Duration, length: Duration, at: Instant) -> f32 {
    let passed = at.saturating_duration_since(since).saturating_sub(after);
    (passed.as_secs_f32() / length.as_secs_f32().max(0.001)).clamp(0.0, 1.0)
}

fn joined(history: PulseHistory, now: Ms) -> Pulses {
    Pulses::new(history, Vec::new()).read_at(now)
}

impl AppModel {
    /// The Home is where the queue is answered: the quick card does not open over it.
    pub(crate) fn home_has_the_queue(&self) -> bool {
        self.active_view() == AppView::Home
            && self.needs_you.loaded
            && !self.covers_the_screen()
            && !self.settings_modal.open
    }

    /// Where the developer comes from is where they may go on (`UF8`).
    pub(crate) fn remember_place_for_home(&mut self, cx: &gpui::App) {
        let from = self.active_view();
        if matches!(from, AppView::Settings | AppView::Learning) {
            return;
        }
        let what = crate::shell::active_sub_item_label(self, from, cx);
        let project = self.open_project_id(cx);
        if let Some(project) = project.as_ref().filter(|_| !self.home_v4.demo) {
            let text = json!({"view": from.id(), "what": what}).to_string();
            self.persist_ui_preference(&place_key(project), &text);
        }
        self.home_v4.place = Some(Place {
            project,
            view: from,
            what,
        });
    }

    /// Another project is open: the place to go on from is the one it was left at.
    pub(crate) fn recall_place_for_home(&mut self, project: &str) {
        if self.home_v4.demo {
            return;
        }
        let kept = self
            .read_ui_preference(&place_key(project))
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        self.home_v4.place = kept.and_then(|kept| {
            Some(Place {
                project: Some(project.to_owned()),
                view: AppView::from_id(kept["view"].as_str()?),
                what: kept["what"].as_str().map(str::to_owned),
            })
        });
    }

    /// Another screen takes the place of the Home.
    pub(crate) fn leave_home(&mut self, cx: &mut Context<Self>) {
        self.look_at_home(cx);
        self.keep_home_visit();
        self.needs_you.rest(cx);
        let state = &mut self.home_v4;
        state.hover = None;
        state.leaving.clear();
        state.arrived = None;
        state.filtered = None;
    }

    /// The Home was opened.
    pub(crate) fn open_home(&mut self, cx: &mut Context<Self>) {
        self.ensure_home_search(cx);
        self.look_at_home(cx);
        let state = &mut self.home_v4;
        if state.loaded && !state.lines.is_empty() {
            self.derive_home();
        }
        self.refresh_home(cx);
    }

    /// The Home is on screen now. It is written down from time to time, so the app that closes
    /// without a word still knows when it was last seen.
    fn look_at_home(&mut self, cx: &mut Context<Self>) {
        if self.home_v4.visit.is_none()
            && !self.home_v4.demo
            && let Some(text) = self.read_ui_preference(VISIT_KEY)
        {
            self.home_v4.visit = Visit::read(&text);
        }
        let now = self.home_v4.now();
        let since = |state: &HomeV4| state.visit.as_ref().map(|visit| visit.since);
        let before = since(&self.home_v4);
        self.home_v4.look(now);
        let written = self.home_v4.written_at;
        if before != since(&self.home_v4) || written.is_none_or(|at| now - at >= MINUTE) {
            self.keep_home_visit();
        }
        cx.notify();
    }

    fn keep_home_visit(&mut self) {
        if self.home_v4.demo {
            return;
        }
        self.home_v4.written_at = Some(self.home_v4.now());
        if let Some(visit) = &self.home_v4.visit {
            self.persist_ui_preference(VISIT_KEY, &visit.write());
        }
    }

    /// The app closes with the Home on screen: until now is when it was last seen.
    pub(crate) fn close_home(&mut self, cx: &mut Context<Self>) {
        if self.active_view() == AppView::Home && self.home_v4.visit.is_some() {
            self.look_at_home(cx);
            self.keep_home_visit();
        }
    }

    /// Something was opened, here or on another screen. What it is may only be told later, on the
    /// way back to the Home.
    pub(crate) fn mark_seen_on_home(&mut self, what: &str) {
        let now = self.home_v4.now();
        let Some(visit) = &mut self.home_v4.visit else {
            return;
        };
        let before = visit.seen.insert(what.to_owned(), now);
        while visit.seen.len() > SEEN {
            let oldest = visit.seen.iter().min_by_key(|(_, at)| **at);
            let Some(oldest) = oldest.map(|(what, _)| what.clone()) else {
                break;
            };
            visit.seen.remove(&oldest);
        }
        if before.is_none_or(|before| now - before >= MINUTE) {
            self.keep_home_visit();
        }
    }

    /// Something was answered: it goes to "Answered today".
    pub(crate) fn note_resolved(&mut self, project: &str, words: String) {
        let at = self.home_v4.now();
        let visit = self.home_v4.visit.get_or_insert_default();
        visit.resolved.push(Resolved {
            at,
            project: project.to_owned(),
            words,
        });
        let extra = visit.resolved.len().saturating_sub(RECEIPTS);
        visit.resolved.drain(..extra);
        self.keep_home_visit();
    }

    /// Reads every project again, off the interface thread.
    pub(crate) fn refresh_home(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| !self.home_v4.demo) else {
            return;
        };
        if self.home_v4.load_task.is_some() {
            self.home_v4.load_again = true;
            return;
        }
        let state = &self.home_v4;
        let now = state.now();
        let text = |at: Ms| {
            chrono::DateTime::from_timestamp_millis(at)
                .unwrap_or_default()
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let query = HomeQuery {
            runs_since: text(now - story::REACH),
            files_since_ms: state.since(),
            usage_days: story::last_days(now)
                .into_iter()
                .map(|day| (day.to_string(), text(midnight(day, now))))
                .collect(),
            most_runs: MOST_RUNS,
        };
        let before = state.read.clone();
        let runtime = core.runtime_handle().clone();
        self.home_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    let read = core.persistence().home_reading(&query)?;
                    // The same runs are the same drawing.
                    if before.as_ref() == Some(&read) {
                        return Ok(None);
                    }
                    let pulses: Vec<Pulses> = read
                        .projects
                        .iter()
                        .map(|project| joined(project.history.clone(), now))
                        .collect();
                    Ok::<_, ikore_core::persistence_service::PersistenceServiceError>(Some((
                        read, pulses,
                    )))
                })
                .await;
            this.update(cx, |model, cx| {
                let state = &mut model.home_v4;
                state.load_task = None;
                state.loaded_at = Some(Instant::now());
                match read {
                    Ok(Ok(found)) => {
                        state.error = None;
                        if let Some((read, pulses)) = found {
                            model.take_home(read, pulses);
                        }
                    }
                    Ok(Err(error)) => state.error = Some(error.to_string()),
                    Err(error) => state.error = Some(error.to_string()),
                }
                if std::mem::take(&mut model.home_v4.load_again) {
                    model.refresh_home(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn take_home(&mut self, read: HomeReading, pulses: Vec<Pulses>) {
        let order: Vec<String> = self
            .projects_sidebar
            .projects
            .iter()
            .map(|entry| entry.project.id.clone())
            .collect();
        let state = &mut self.home_v4;
        let mut found: Vec<Project> = read
            .projects
            .iter()
            .zip(pulses)
            .map(|(project, pulses)| Project {
                id: project.id.clone(),
                name: project.name.clone(),
                branch: project.branch.clone(),
                pulses: Rc::new(pulses),
                files: Rc::new(project.files.clone()),
            })
            .collect();
        // What could not be read now stays as it was.
        found.extend(
            state
                .projects
                .iter()
                .filter(|project| read.unread.contains(&project.id))
                .cloned(),
        );
        let first = !state.loaded;
        state.usage.clone_from(&read.usage);
        state.read = Some(read);
        state.loaded = true;
        state.take_projects(found, &order);
        if first && !crate::motion::reduced_motion() {
            state.arrived = Some(Instant::now());
        }
        self.derive_home();
    }

    /// Works out the sentences and the numbers of the projects on screen.
    pub(crate) fn derive_home(&mut self) {
        let state = &self.home_v4;
        let now = state.now();
        let shown = state.shown();
        let needs: Vec<&NeedsYouItem> = self
            .needs_you
            .waiting()
            .filter(|item| state.is_shown(&item.project_id))
            .collect();
        let usage: Vec<&DayUsage> = state
            .usage
            .iter()
            .filter(|used| match &state.filter {
                // What a project that is gone spent has no run to go with it here.
                None => used
                    .project_id
                    .as_deref()
                    .is_none_or(|id| state.project(id).is_some()),
                only => used.project_id == *only,
            })
            .collect();
        let mut lines = story::tell(&shown, &needs, state.since());
        if let Some(ideas) = self.home_ideas() {
            lines.insert(0, ideas);
        }
        let week = story::week(&shown, &usage, now);
        self.home_v4.lines = lines;
        self.home_v4.week = week;
        // They may be as tall as something else now.
        for band in self.home_v4.bands.iter() {
            band.set(BandPlace::default());
        }
    }

    /// Called on every poll of the app.
    pub(crate) fn follow_home(&mut self, runs_moved: bool, cx: &mut Context<Self>) {
        if self.active_view() != AppView::Home {
            return;
        }
        if self.quota.window_active {
            self.look_at_home(cx);
        }
        let old = self
            .home_v4
            .loaded_at
            .is_none_or(|loaded| loaded.elapsed() >= STALE_AFTER);
        if runs_moved || old {
            self.refresh_home(cx);
        }
    }

    // ------------------------------------------------------------ the queue

    /// What waits in the projects on screen, in the order of the queue.
    pub(crate) fn home_queue(&self) -> Vec<&NeedsYouItem> {
        self.needs_you
            .waiting()
            .filter(|item| self.home_v4.is_shown(&item.project_id))
            .collect()
    }

    /// The things of the queue on screen: the first ones, and always the open one.
    pub(crate) fn home_queue_shown(&self) -> Vec<&NeedsYouItem> {
        let all = self.home_queue();
        if self.home_v4.show_all || all.len() <= QUEUE_ROWS + 1 {
            return all;
        }
        let lit = self.needs_you.lit.as_deref();
        all.into_iter()
            .enumerate()
            .filter(|(index, item)| *index < QUEUE_ROWS || lit == Some(item.id.as_str()))
            .map(|(_, item)| item)
            .collect()
    }

    /// One of the queue is always open: the one that was, or the first. Something new never takes
    /// its place (`R71`).
    fn keep_one_open(&mut self) {
        let queue: Vec<String> = self
            .home_queue()
            .iter()
            .map(|item| item.id.clone())
            .collect();
        let lit = self.needs_you.lit.clone();
        if lit.as_ref().is_none_or(|lit| !queue.contains(lit)) {
            self.needs_you.lit = queue.first().cloned();
        }
        let lit = self.needs_you.lit.clone();
        let state = &mut self.home_v4;
        if state.open == lit {
            return;
        }
        let before = std::mem::replace(&mut state.open, lit);
        state.folding = before
            .filter(|id| queue.contains(id))
            .map(|id| (id, state.height.get()));
        state.height.set(0.0);
        let still = before_first(&state.folding, &state.leaving);
        if !still && !crate::motion::reduced_motion() {
            // After an answer, the next one waits for the place to be free.
            let from = state.leaving.last().map(|leaving| leaving.since + LEAVES);
            state.turned = Some(from.unwrap_or_else(Instant::now));
        } else {
            state.folding = None;
        }
    }

    /// Keeps the answered one on screen while it leaves.
    pub(crate) fn leave_the_queue(&mut self, id: &str) {
        if self.active_view() != AppView::Home || crate::motion::reduced_motion() {
            return;
        }
        let shown = self.home_queue_shown();
        let Some(index) = shown.iter().position(|item| item.id == id) else {
            return;
        };
        let item = shown[index].clone();
        let place = self.home_v4.places.borrow().get(&queue_key(id)).copied();
        let height = place.map_or(0.0, |place| f32::from(place.size.height));
        self.home_v4.leaving.push(Leaving {
            item,
            index,
            height,
            since: Instant::now(),
        });
    }

    /// The counter of the header and its key, on the Home: the queue itself, not a card over it.
    pub(crate) fn show_home_queue(&mut self, next: bool, cx: &mut Context<Self>) {
        if next {
            self.step_needs_you(true, cx);
            self.home_v4.reveal = 3;
        } else {
            self.home_v4.scroll.set_offset(Point::default());
        }
        self.needs_you.hold_the_keyboard();
        self.home_v4.picked = None;
        self.home_v4.tab = Tab::Item;
        if let Some(id) = self.needs_you.lit.clone() {
            self.home_v4.flash = Some((queue_key(&id), Instant::now()));
        }
        cx.notify();
    }

    pub(crate) fn open_in_home_queue(&mut self, id: &str, cx: &mut Context<Self>) {
        let of = self
            .needs_you
            .item(id)
            .map(|item| item.project_id.clone())
            .filter(|project| !self.home_v4.is_shown(project));
        if of.is_some() {
            self.filter_home(None, cx);
        }
        self.light_need(id, cx);
        self.home_v4.picked = None;
        self.home_v4.tab = Tab::Item;
        self.home_v4.reveal = 3;
        self.home_v4.flash = Some((queue_key(id), Instant::now()));
        cx.notify();
    }

    /// The latency gate answers the open one, as a click on its first answer would.
    pub(crate) fn answer_first_for_benchmark(&mut self, cx: &mut Context<Self>) {
        let first = self
            .needs_you
            .lit_item()
            .map(|item| (item.id.clone(), words::choices(item)));
        if let Some((id, choices)) = first
            && let Some(choice) = choices.first()
        {
            if choice.act == words::Act::LetItWait {
                self.needs_you.accept_quota(&id);
            }
            self.settle_need(&id, choice, cx);
        }
    }

    // ------------------------------------------------------------ choosing

    pub(crate) fn filter_home(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.home_v4.filter == project {
            return;
        }
        // What an answer asked for goes away with its thing.
        self.needs_you.rest(cx);
        let state = &mut self.home_v4;
        state.filter = project;
        state.picked = None;
        state.show_all = false;
        state.hover = None;
        state.leaving.clear();
        state.scroll.set_offset(Point::default());
        if !crate::motion::reduced_motion() {
            state.filtered = Some(Instant::now());
        }
        // Another list: the first of it is open, with nothing folding from the other one.
        self.needs_you.lit = None;
        self.home_v4.open = None;
        self.home_v4.turned = None;
        self.home_v4.folding = None;
        self.derive_home();
        cx.notify();
    }

    pub(crate) fn pick_on_home(&mut self, picked: Option<Picked>, cx: &mut Context<Self>) {
        self.home_v4.picked = picked;
        self.home_v4.tab = Tab::Item;
        self.home_v4.panel_scroll.set_offset(Point::default());
        cx.notify();
    }

    pub(crate) fn show_home_chart(&mut self, chart: Option<Chart>, cx: &mut Context<Self>) {
        self.home_v4.chart = chart;
        self.home_v4.tab = Tab::Week;
        self.home_v4
            .panel_scroll
            .scroll_to_item(chart.map_or(0, panel::chart_place));
        if self.context_rail_collapsed(cx) {
            self.set_context_rail_collapsed(false, cx);
        }
        cx.notify();
    }

    /// `Ctrl+Enter` acts on the open thing of the queue, or takes the first next step when
    /// nothing waits (`N166`). What asks before it acts still asks.
    pub(crate) fn home_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only what was already open on screen is answered: another one is shown first.
        let drawn = self.home_v4.open.clone();
        self.keep_one_open();
        if self.home_v4.open != drawn {
            cx.notify();
            return;
        }
        if self.needs_you.lit_item().is_some() {
            self.needs_you_enter(window, cx);
        } else if let Some(step) = view::next_steps(self, cx).into_iter().next() {
            self.go_from_home(step.go, &step.key, window, cx);
        }
    }

    /// `Esc` on the Home: what an answer asked for, the search, then the filter (`QH2`).
    pub(crate) fn home_escape(&mut self, cx: &mut Context<Self>) -> bool {
        // A project that takes long to open does not hold the Home.
        if self.home_v4.pending.is_some() {
            self.give_the_trip_up(cx);
            return true;
        }
        if self.needs_you.asking.is_some() || self.needs_you.draft.is_some() {
            self.needs_you_escape(cx);
            return true;
        }
        if self.home_v4.search_open {
            self.clear_home_search(cx);
            return true;
        }
        if self.home_v4.filter.is_some() {
            self.filter_home(None, cx);
            return true;
        }
        if self.home_v4.picked.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    // ------------------------------------------------------------ the search

    fn ensure_home_search(&mut self, cx: &mut Context<Self>) {
        if self.home_v4.search.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Run, agent or project", cx)
                .compact()
                .leading_inset(gpui::px(20.0))
        });
        self.home_v4._search = Some(cx.observe(&input, |model, input, cx| {
            let query = input.read(cx).value().to_owned();
            let state = &mut model.home_v4;
            if state.query != query {
                state.search_open = !query.trim().is_empty();
                state.search_pick = 0;
                state.query = query;
                cx.notify();
            }
        }));
        self.home_v4.search = Some(input);
    }

    pub(crate) fn clear_home_search(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.home_v4.search.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        self.home_v4.query.clear();
        self.home_v4.search_open = false;
        cx.notify();
    }

    pub(crate) fn home_found(&self) -> Vec<Found> {
        let needs: Vec<&NeedsYouItem> = self.needs_you.waiting().collect();
        story::search(&self.home_v4.projects, &needs, &self.home_v4.query)
    }

    pub(crate) fn pick_found_on_home(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(found) = self.home_found().into_iter().nth(index) else {
            return;
        };
        self.clear_home_search(cx);
        match found {
            Found::Project(id) => self.filter_home(Some(id), cx),
            Found::Need(id) => self.open_in_home_queue(&id, cx),
            Found::Run { project, run } => {
                if !self.home_v4.is_shown(&project) {
                    self.filter_home(None, cx);
                }
                self.home_v4.flash = Some((strip_key(&project), Instant::now()));
                self.pick_on_home(Some(Picked::Run { project, run }), cx);
            }
        }
    }

    // ------------------------------------------------------------ every frame

    pub(crate) fn advance_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_one_open();
        let at = Instant::now();
        // The review the Home opened is over: back to the thing it was about.
        if self.checkpoint_review.is_none() {
            self.come_back_from_review(at);
        }
        self.reveal_open(window);
        if self.home_v4.advance(at) {
            window.request_animation_frame();
        } else {
            self.schedule_home_tick(cx);
        }
    }

    fn reveal_open(&mut self, window: &mut Window) {
        let state = &mut self.home_v4;
        if state.reveal == 0 {
            return;
        }
        window.request_animation_frame();
        // The size of what opened is only known once it was drawn, and then it grows.
        if state.turned.is_some() {
            return;
        }
        state.reveal -= 1;
        let Some(id) = &state.open else {
            return;
        };
        let places = state.places.borrow();
        let (Some(place), screen) = (places.get(&queue_key(id)), state.bounds.get()) else {
            return;
        };
        const ROOM: Pixels = gpui::px(14.0);
        let mut offset = state.scroll.offset();
        if place.top() < screen.top() + ROOM || place.size.height > screen.size.height {
            offset.y += screen.top() + ROOM - place.top();
        } else if place.bottom() > screen.bottom() - ROOM {
            offset.y -= place.bottom() - screen.bottom() + ROOM;
        } else {
            return;
        }
        offset.y = offset.y.min(gpui::px(0.0));
        state.scroll.set_offset(offset);
    }

    fn schedule_home_tick(&mut self, cx: &mut Context<Self>) {
        if self.home_v4.tick_scheduled {
            return;
        }
        let beats = self.home_v4.runs_now() && !crate::motion::reduced_motion();
        let wait = if beats { BEAT_TICK } else { QUIET_TICK };
        self.home_v4.tick_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |model, cx| {
                model.home_v4.tick_scheduled = false;
                if model.active_view() == AppView::Home {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Where a line leads.
    pub(crate) fn follow_home_line(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = self.home_v4.lines.iter().find(|line| line.id == id) else {
            return;
        };
        let aim = line.aim.clone();
        if let Aim::Queue(need) = &aim {
            self.open_in_home_queue(need, cx);
            return;
        }
        self.mark_seen_on_home(id);
        let go = match aim {
            Aim::Queue(_) | Aim::Nowhere => return,
            Aim::Ideas => trip::Go::Ideas,
            Aim::Run { project, run } => trip::Go::Run {
                project,
                run,
                review: false,
            },
            Aim::Lanes(project) => trip::Go::Lanes(Some(project)),
            Aim::File { project, path } => trip::Go::File { project, path },
        };
        self.go_from_home(go, &line_key(id), window, cx);
    }

    /// "3 new ideas wait for your review", of the projects on screen (`R125`).
    fn home_ideas(&self) -> Option<Line> {
        let state = &self.home_v4;
        let new: Vec<_> = self
            .notes
            .snapshot
            .notes
            .iter()
            .filter(|note| note.is_new && !note.archived && state.is_shown(&note.project_id))
            .collect();
        let first = new.first()?;
        let one = new.iter().all(|note| note.project_id == first.project_id);
        let words = if new.len() == 1 {
            "1 new idea waits for your review".to_owned()
        } else {
            format!("{} new ideas wait for your review", new.len())
        };
        Some(Line {
            // Another idea makes it a new line to see.
            id: format!("ideas:{}", first.id),
            group: story::Group::Ideas,
            project: one
                .then(|| self.note_project_name(&first.project_id))
                .flatten()
                .map(|name| (first.project_id.clone(), name)),
            run: None,
            words,
            aim: Aim::Ideas,
        })
    }

    /// What should stop for the developer next.
    pub(crate) fn home_expected(&self) -> Option<Expected> {
        story::expected(&self.home_v4.shown(), self.home_v4.now())
    }
}

/// Nothing was open before and nothing leaves: the first one is just there.
fn before_first(folding: &Option<(String, f32)>, leaving: &[Leaving]) -> bool {
    folding.is_none() && leaving.is_empty()
}

fn place_key(project: &str) -> String {
    format!("ui.home.place:{project}")
}

pub(crate) fn queue_key(id: &str) -> String {
    format!("home-need:{id}")
}

pub(crate) fn line_key(id: &str) -> String {
    format!("home-line:{id}")
}

pub(crate) fn strip_key(project: &str) -> String {
    format!("home-strip:{project}")
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
