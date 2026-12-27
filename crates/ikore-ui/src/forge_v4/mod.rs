//! Feature 28 Sublayer 4D5b: the Forge (`N232`, `N233`, `N248`–`N257`, `N278`–`N293`). It opens in
//! the deliveries: the board of the waves, every task and the map of what waits for what. A card
//! grows until it is the page of its delivery, and a creation until it is the journey, where four
//! agents take an idea to an approved feature.
//!
//! `desk` works out the cards and the tasks, and `steps` where a creation stands. `board`,
//! `tasks`, `map` and `page` draw the deliveries; `journey`, `talk`, `plan`, `weigh` and `rupture`
//! the creation, `folio` its sheet, and `panel` the panel. `acts` are the commands, `glide` is what
//! moves and `demo` the offline demonstration.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Bounds, Context, Entity, Pixels, ScrollHandle, Subscription, Task,
    UniformListScrollHandle, Window,
};
use ikore_contracts::forge::PlanTaskV1;
use ikore_core::feature_forge::Wave;
use ikore_core::persistence_service::{CreationReading, CreationStep, ForgeReading};

use self::acts::{Act, Done};
use self::desk::{Column, Desk, Found, TaskFilter, TaskState};
use self::glide::{Glides, Places};
use crate::app_model::{AppModel, AppView};
use crate::home_v4::part;
use crate::motion;
use crate::pulsations_v4::history::Ms;
use crate::session::HeaderNoticeKind;
use crate::text_input::{NativeTextInput, Submit};

pub(crate) mod acts;
pub(crate) mod board;
pub(crate) mod capture;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
pub(crate) mod desk;
pub(crate) mod folio;
pub(crate) mod glide;
pub(crate) mod journey;
pub(crate) mod map;
pub(crate) mod page;
pub(crate) mod panel;
pub(crate) mod plan;
pub(crate) mod rupture;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod shots;
pub(crate) mod steps;
pub(crate) mod talk;
pub(crate) mod tasks;
pub(crate) mod view;
pub(crate) mod weigh;

/// How old what is on screen may get before it is read again.
const STALE_AFTER: Duration = Duration::from_secs(15);
const BEAT_TICK: Duration = Duration::from_millis(50);
/// The draft of a feature that does not exist yet.
const NEW: &str = "new";
const WHOLE_KEY: &str = "ui.forge.whole_sheet";
const CONFIRMED_KEY: &str = "ui.forge.confirmed.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Look {
    #[default]
    Board,
    Tasks,
    Map,
}

/// What fills the screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Place {
    #[default]
    Deliveries,
    /// The page of a delivery.
    Feature(String),
    /// The journey, of a creation or of one that has not begun.
    Journey,
    /// A feature begun with the first Forge goes on where it was made.
    Older(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tab {
    #[default]
    Deliveries,
    Feature,
    Task,
    Journey,
    Agents,
}

/// What a note being written is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Asking {
    AdjustCard(String),
    RefuseCard(String),
    /// "Ask for another plan", with a word about the whole of it.
    AnotherPlan,
    Assumption(String),
    Check(String),
    Archive,
    NotAConflict(String),
    /// "Change" on the Ready step, and what a step should do differently.
    Change(usize),
    CompleteWithReason,
    Migration,
    /// The day a temporary exception is reviewed.
    Date,
}

/// What the developer chooses about a break, before it is approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    ChangeRule,
    Exception,
    Temporary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Until {
    TwoWeeks,
    Month,
    /// "When feature X ships".
    Ships(String),
    /// A day of the developer's, `YYYY-MM-DD`.
    On(String),
}

/// The page of a break, over the assessment.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rupture {
    pub(crate) rule: String,
    /// "Break now": only the reach and the decision (`N289`).
    pub(crate) fast: bool,
    pub(crate) way: Option<Way>,
    pub(crate) until: Until,
    /// The words for Sky, when the developer changed them.
    pub(crate) words: Option<String>,
    pub(crate) editing: bool,
    pub(crate) show_plan: bool,
    pub(crate) migration: Vec<PlanTaskV1>,
    /// Whether that deserves a feature of its own, and its title, as the core counted it. `None`
    /// while it counts.
    pub(crate) size: Option<Result<(bool, String), String>>,
}

/// The creation on screen, and what of it is only the screen's.
#[derive(Debug, Clone, Default)]
pub(crate) struct Journey {
    /// `None` before the first words are sent.
    pub(crate) creation: Option<String>,
    /// The note the first words came from (`N244`).
    pub(crate) note: Option<String>,
    /// The step on screen; the creation may stand at another one.
    pub(crate) at: usize,
    /// Came from Ready to change something: the step goes back there (`R66`).
    pub(crate) from_ready: bool,
    pub(crate) wave: Option<Wave>,
    pub(crate) by_rule: Option<bool>,
    pub(crate) rupture: Option<Rupture>,
    pub(crate) checks_open: bool,
    /// The version of the plan being looked at, when it is not the last one.
    pub(crate) old_plan: Option<(u32, Rc<ikore_contracts::forge::FeaturePlanV1>)>,
    pub(crate) adding: bool,
    /// The sentence just sent, until the core tells it back.
    pub(crate) sent: Option<String>,
}

enum Land {
    Go(Place),
    Break(Rupture),
    /// Folded back into this thing, which lights up.
    Light(String),
}

/// Something that grows until it fills, or folds back into where it came from.
pub(crate) struct Zoom {
    from: Bounds<Pixels>,
    /// Where it folds to, by key: it may have moved by the time it gets there.
    to: Option<String>,
    inside: bool,
    since: Instant,
    length: Duration,
    land: Option<Land>,
    landed: Option<Instant>,
}

/// Where another screen asked to go, while the project is still being read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wanted {
    Feature(String),
    Look(Look),
}

/// Where the Forge stood, for a visit that comes back to it (`N163`).
#[derive(Debug, Clone, Default)]
pub(crate) struct ForgePlace {
    look: Look,
    place: Place,
    tab: Tab,
    feature: Option<String>,
    journey: Journey,
}

/// What the words of the line that asks are for.
pub(crate) type Answered = Rc<dyn Fn(&mut AppModel, String, &mut Context<AppModel>)>;

/// The place, the step, whether a break is open, how many questions were asked, whether a line
/// asks for words and the last act.
type Focused = (Place, usize, bool, usize, bool, (u64, bool));

/// Something accepted, on its way to the sheet.
pub(crate) struct Flight {
    pub(crate) words: String,
    pub(crate) from: Bounds<Pixels>,
    /// The section of the sheet it goes to.
    pub(crate) to: &'static str,
    pub(crate) since: Instant,
}

/// The card under the pointer, and where on the board it would land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hold {
    pub(crate) feature: String,
    pub(crate) over: Option<(Column, usize)>,
}

pub(crate) struct ForgeV4 {
    pub(crate) project: Option<String>,
    pub(crate) read: Rc<ForgeReading>,
    pub(crate) desk: Rc<Desk>,
    pub(crate) loaded: bool,
    load_task: Option<Task<()>>,
    load_again: bool,
    loaded_at: Option<Instant>,
    pub(crate) error: Option<String>,
    pub(crate) busy: Option<Act>,
    /// The last act that began: an older one that ends does not end it.
    serial: u64,
    /// The offline demonstration: nothing is read from the core.
    pub(crate) demo: bool,
    /// The plans the demonstration left behind, by creation and version.
    #[cfg(any(test, feature = "visual-qa"))]
    demo_plans: Vec<(String, u32, ikore_contracts::forge::FeaturePlanV1)>,

    pub(crate) look: Look,
    pub(crate) place: Place,
    pub(crate) tab: Tab,
    pub(crate) feature: Option<String>,
    pub(crate) task: Option<String>,
    pub(crate) filter: TaskFilter,
    pub(crate) chosen: BTreeSet<String>,
    pub(crate) journey: Journey,
    wanted: Option<Wanted>,
    /// "Full sheet", kept from one feature to the next.
    pub(crate) whole: bool,
    /// Assumptions the developer said are right, by creation.
    pub(crate) confirmed: HashMap<String, BTreeSet<String>>,
    pub(crate) asking: Option<Asking>,
    /// The line whose words are being carried out: only it closes when they are.
    settling: Option<Asking>,
    /// What was written and not sent, by creation; a new feature has its own.
    drafts: HashMap<String, String>,
    /// Whose words are in the composer now.
    writing: Option<String>,
    /// Breaks left in the middle, with what was chosen, by creation, rule and way in.
    breaks: HashMap<(String, String, bool), Rupture>,
    /// The draft of a task whose prerequisites are being chosen (`capture`).
    pub(crate) after_open: Option<usize>,
    /// The archived features are shown in the panel.
    pub(crate) archived_open: bool,

    pub(crate) hover: Option<String>,
    pub(crate) hold: Option<Hold>,
    pub(crate) shaken: Option<(Column, Instant)>,
    /// What lights up now, by key: cards, rows, sections of the sheet.
    pub(crate) lit: Vec<(String, Instant, Duration)>,
    pub(crate) zoom: Option<Zoom>,
    pub(crate) flights: Vec<Flight>,
    /// The page of a delivery gives its place to another one.
    pub(crate) turning: Option<(Instant, Option<String>)>,
    /// A step came in from the side: since when, and from which one.
    pub(crate) turned: Option<(Instant, f32)>,
    /// What just appeared fades in.
    pub(crate) appeared: Option<(Instant, Duration)>,

    pub(crate) composer: Option<Entity<NativeTextInput>>,
    /// The one line that asks why, or what to change.
    pub(crate) field: Option<Entity<NativeTextInput>>,
    /// What it does with them, and whether they may be missing: `Enter` does the same as the
    /// button beside it.
    answered: RefCell<Option<(Answered, bool)>>,
    pub(crate) sky_words: Option<Entity<NativeTextInput>>,
    pub(crate) search: Option<Entity<NativeTextInput>>,
    _search: Option<Subscription>,
    _sent: Vec<Subscription>,
    pub(crate) query: String,
    pub(crate) search_open: bool,
    pub(crate) search_pick: usize,

    pub(crate) places: Places,
    pub(crate) glides: Glides,
    /// The whole screen, and the column of the step.
    pub(crate) frame: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) step_frame: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) board_scroll: ScrollHandle,
    pub(crate) columns: [ScrollHandle; 5],
    pub(crate) task_scroll: UniformListScrollHandle,
    pub(crate) map_scroll: ScrollHandle,
    pub(crate) page_scroll: ScrollHandle,
    pub(crate) step_scroll: ScrollHandle,
    pub(crate) sheet_scroll: ScrollHandle,
    pub(crate) panel_scroll: ScrollHandle,
    /// Brings this into sight at the next frames.
    pub(crate) reveal: Option<(String, u8)>,

    /// The place the keys were last given to.
    focused: Option<Focused>,
    clock: Instant,
    tick_scheduled: bool,
    /// Tests and the latency gate hold the hour still.
    pub(crate) fixed_now: Option<Ms>,
}

impl Default for ForgeV4 {
    fn default() -> Self {
        Self {
            project: None,
            read: Rc::default(),
            desk: Rc::default(),
            loaded: false,
            load_task: None,
            load_again: false,
            loaded_at: None,
            error: None,
            busy: None,
            serial: 0,
            demo: false,
            #[cfg(any(test, feature = "visual-qa"))]
            demo_plans: Vec::new(),
            look: Look::default(),
            place: Place::default(),
            tab: Tab::default(),
            feature: None,
            task: None,
            filter: TaskFilter::default(),
            chosen: BTreeSet::new(),
            journey: Journey::default(),
            wanted: None,
            whole: false,
            confirmed: HashMap::new(),
            asking: None,
            settling: None,
            drafts: HashMap::new(),
            writing: None,
            breaks: HashMap::new(),
            after_open: None,
            archived_open: false,
            hover: None,
            hold: None,
            shaken: None,
            lit: Vec::new(),
            zoom: None,
            flights: Vec::new(),
            turning: None,
            turned: None,
            appeared: None,
            composer: None,
            field: None,
            answered: RefCell::default(),
            sky_words: None,
            search: None,
            _search: None,
            _sent: Vec::new(),
            query: String::new(),
            search_open: false,
            search_pick: 0,
            places: Places::default(),
            glides: Glides::default(),
            frame: Rc::default(),
            step_frame: Rc::default(),
            board_scroll: ScrollHandle::new(),
            columns: std::array::from_fn(|_| ScrollHandle::new()),
            task_scroll: UniformListScrollHandle::new(),
            map_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            step_scroll: ScrollHandle::new(),
            sheet_scroll: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            reveal: None,
            focused: None,
            clock: Instant::now(),
            tick_scheduled: false,
            fixed_now: None,
        }
    }
}

pub(crate) fn card_key(feature: &str) -> String {
    format!("card:{feature}")
}

pub(crate) fn section_key(section: &str) -> String {
    format!("sheet:{section}")
}

impl ForgeV4 {
    pub(crate) fn now(&self) -> Ms {
        self.fixed_now
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    pub(crate) fn creation(&self, id: &str) -> Option<&CreationReading> {
        self.read.creations.iter().find(|read| read.view.id == id)
    }

    /// The creation of the journey on screen.
    pub(crate) fn current(&self) -> Option<&CreationReading> {
        self.creation(self.journey.creation.as_deref()?)
    }

    pub(crate) fn light(&mut self, key: impl Into<String>, length: Duration) {
        let key = key.into();
        self.lit.retain(|(known, _, _)| *known != key);
        self.lit.push((key, Instant::now(), length));
    }

    /// How much of its light a thing still has, from 1 to 0.
    pub(crate) fn light_of(&self, key: &str, at: Instant) -> f32 {
        self.lit
            .iter()
            .find(|(known, _, _)| known == key)
            .map_or(0.0, |(_, since, length)| {
                1.0 - part(*since, Duration::ZERO, *length, at)
            })
    }

    /// The line that asks is on screen: what its words will do.
    pub(crate) fn answers(&self, answered: Answered, optional: bool) {
        *self.answered.borrow_mut() = Some((answered, optional));
    }

    /// The soft beat of what runs, still with reduced motion.
    pub(crate) fn beat(&self, at: Instant) -> f32 {
        if motion::reduced_motion() {
            return 0.0;
        }
        let passed = at.saturating_duration_since(self.clock).as_secs_f32();
        (passed / glide::PULSES.as_secs_f32()).fract()
    }

    /// How much of what just appeared shows.
    pub(crate) fn shown(&self, at: Instant) -> f32 {
        self.appeared.map_or(1.0, |(since, length)| {
            part(since, Duration::ZERO, length, at)
        })
    }

    fn appear(&mut self, length: Duration) {
        let length = if motion::reduced_motion() {
            motion::REDUCED_FADE
        } else {
            length
        };
        self.appeared = Some((Instant::now(), length));
    }

    /// Moves what is on its way along. True while something still moves.
    fn advance(&mut self, at: Instant) -> bool {
        let over = |since: Instant, time: Duration| at.saturating_duration_since(since) >= time;
        self.lit.retain(|(_, since, length)| !over(*since, *length));
        self.flights.retain(|flight| {
            let lands = over(flight.since, glide::FLIES);
            !lands
        });
        if self
            .shaken
            .is_some_and(|(_, since)| over(since, glide::SHAKES))
        {
            self.shaken = None;
        }
        if self
            .turned
            .is_some_and(|(since, _)| over(since, glide::TURNS))
        {
            self.turned = None;
        }
        if self
            .appeared
            .is_some_and(|(since, length)| over(since, length))
        {
            self.appeared = None;
        }
        if let Some((since, next)) = &mut self.turning {
            if over(*since, glide::LEAVES)
                && let Some(next) = next.take()
            {
                self.place = Place::Feature(next.clone());
                self.feature = Some(next);
                self.page_scroll.set_offset(Default::default());
            }
            if self
                .turning
                .as_ref()
                .is_some_and(|(since, _)| over(*since, glide::LEAVES + glide::ENTERS))
            {
                self.turning = None;
            }
        }
        let sliding = self.glides.advance(at);
        sliding
            || !self.lit.is_empty()
            || !self.flights.is_empty()
            || self.shaken.is_some()
            || self.turned.is_some()
            || self.appeared.is_some()
            || self.turning.is_some()
            || self.zoom.is_some()
    }

    fn runs_now(&self) -> bool {
        match self.place {
            Place::Deliveries => {
                self.look == Look::Board && self.desk.cards.iter().any(|card| card.live.is_some())
            }
            Place::Journey => self
                .current()
                .is_some_and(|read| steps::Standing::of(read).working.is_some()),
            _ => false,
        }
    }

    /// Everything of the project that was open goes with it.
    fn forget(&mut self, project: Option<String>) {
        let kept = (self.whole, self.look, self.demo, self.fixed_now);
        let wanted = self.wanted.take();
        let serial = self.serial + 1;
        let (composer, field, words) = (
            self.composer.take(),
            self.field.take(),
            self.sky_words.take(),
        );
        let (search, subscription) = (self.search.take(), self._search.take());
        let sent = std::mem::take(&mut self._sent);
        *self = Self {
            project,
            whole: kept.0,
            serial,
            wanted,
            look: kept.1,
            demo: kept.2,
            fixed_now: kept.3,
            composer,
            field,
            sky_words: words,
            search,
            _search: subscription,
            _sent: sent,
            ..Self::default()
        };
    }

    /// How much Now would hold if this feature went in, and whether that is too much.
    pub(crate) fn would_pass(&self, feature: &str, column: Column) -> bool {
        column == Column::Now
            && self
                .desk
                .column(Column::Now)
                .filter(|card| card.id != feature)
                .count()
                >= self.desk.limit
            && self
                .desk
                .card(feature)
                .is_some_and(|card| card.column != Column::Now)
    }
}

// ------------------------------------------------------------------ reading

impl AppModel {
    /// The Forge was opened.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn open_forge_v4(&mut self, cx: &mut Context<Self>) {
        self.ensure_forge_inputs(cx);
        self.refresh_forge_v4(cx);
    }

    pub(crate) fn ensure_forge_inputs(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        if state.composer.is_some() {
            return;
        }
        state.composer = Some(cx.new(|cx| NativeTextInput::new("", cx).multiline().compact()));
        state.field = Some(cx.new(|cx| {
            NativeTextInput::new("", cx)
                .multiline()
                .compact()
                .max_rows(4)
        }));
        state.sky_words = Some(cx.new(|cx| {
            NativeTextInput::new("The decision, in English", cx)
                .multiline()
                .enter_inserts_newline()
                .compact()
                .max_rows(12)
        }));
        if let Some(composer) = &state.composer {
            let sent = cx.subscribe(composer, |model, _, _: &Submit, cx| model.send_to_amber(cx));
            state._sent.push(sent);
        }
        if let Some(field) = &state.field {
            let sent = cx.subscribe(field, |model, _, _: &Submit, cx| model.answer_asked(cx));
            state._sent.push(sent);
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Feature or task", cx)
                .compact()
                .leading_inset(gpui::px(20.0))
        });
        state._search = Some(cx.observe(&input, |model, input, cx| {
            let query = input.read(cx).value().to_owned();
            let state = &mut model.forge_v4;
            if state.query != query {
                state.search_open = !query.trim().is_empty();
                state.search_pick = 0;
                state.query = query;
                cx.notify();
            }
        }));
        state.search = Some(input);
        let whole = self.read_ui_preference(WHOLE_KEY).as_deref() == Some("true");
        self.forge_v4.whole = whole;
    }

    /// Reads the open project again, off the interface thread.
    pub(crate) fn refresh_forge_v4(&mut self, cx: &mut Context<Self>) {
        if self.forge_v4.demo {
            return;
        }
        let project = self.open_project_id(cx);
        if self.forge_v4.project != project {
            self.forge_v4.forget(project.clone());
        }
        let (Some(core), Some(project)) = (self.core.clone(), project) else {
            return;
        };
        if self.forge_v4.load_task.is_some() {
            self.forge_v4.load_again = true;
            return;
        }
        let runtime = core.runtime_handle().clone();
        self.forge_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let of = project.clone();
            let read = runtime
                .spawn_blocking(move || acts::read(&core, &of).map_err(|error| error.to_string()))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |model, cx| {
                let state = &mut model.forge_v4;
                state.load_task = None;
                state.loaded_at = Some(Instant::now());
                // An act that runs reads the project itself once it is done.
                if state.project.as_ref() == Some(&project) && state.busy.is_none() {
                    match read {
                        Ok(read) => {
                            state.error = None;
                            model.take_forge_v4(&project, read);
                            model.arrive_in_forge(true, cx);
                        }
                        Err(error) => state.error = Some(error),
                    }
                }
                if std::mem::take(&mut model.forge_v4.load_again) {
                    model.refresh_forge_v4(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn take_forge_v4(&mut self, project: &str, read: ForgeReading) {
        let state = &mut self.forge_v4;
        if state.loaded && *state.read == read {
            return;
        }
        state.project = Some(project.to_owned());
        state.read = Rc::new(read);
        state.loaded = true;
        self.derive_forge_v4();
    }

    /// Works out the cards again, and lights up what is new on the screen (`5.3`).
    pub(crate) fn derive_forge_v4(&mut self) {
        let state = &mut self.forge_v4;
        let before = state.desk.clone();
        let desk = Desk::of(&state.read, state.now());
        let known = !before.cards.is_empty();
        let mut lights = Vec::new();
        let order = |desk: &Desk| -> Vec<(String, Column)> {
            let cards = desk.cards.iter();
            cards.map(|card| (card.id.clone(), card.column)).collect()
        };
        if known && order(&before) != order(&desk) {
            state.glides.begin(&state.places);
        }
        for card in &desk.cards {
            let Some(old) = before.card(&card.id) else {
                continue;
            };
            for criterion in card.criteria.iter().filter(|c| c.proof.is_some()) {
                let was = old.criteria.iter().find(|c| c.id == criterion.id);
                if was.is_some_and(|c| c.proof.is_none()) {
                    lights.push(format!("criterion:{}", criterion.id));
                }
            }
        }
        for task in desk.tasks.iter().filter(|t| t.state == TaskState::Done) {
            if before
                .task(&task.id)
                .is_some_and(|old| old.state != TaskState::Done)
            {
                lights.push(format!("task:{}", task.id));
            }
        }
        state.chosen.retain(|id| {
            desk.task(id)
                .is_some_and(|task| task.state == TaskState::Ready)
        });
        if state
            .feature
            .as_ref()
            .is_some_and(|id| desk.card(id).is_none())
        {
            state.feature = None;
        }
        if state
            .task
            .as_ref()
            .is_some_and(|id| desk.task(id).is_none())
        {
            state.task = None;
        }
        if let Place::Feature(id) = &state.place
            && desk.card(id).is_none()
        {
            state.place = Place::Deliveries;
        }
        state.desk = Rc::new(desk);
        for key in lights {
            state.light(key, glide::LIGHTS);
        }
        self.follow_the_journey();
    }

    /// The step on screen goes with the creation, unless the developer is looking at another one.
    fn follow_the_journey(&mut self) {
        let state = &mut self.forge_v4;
        let Some(id) = state.journey.creation.clone() else {
            return;
        };
        let Some(read) = state.creation(&id) else {
            // It ended, here or elsewhere. What it made is on the board.
            if state.place == Place::Journey && state.busy.is_none() && state.zoom.is_none() {
                state.place = Place::Deliveries;
                state.tab = Tab::Deliveries;
            }
            if state.busy.is_none() {
                state.journey = Journey::default();
            }
            return;
        };
        let rule_gone = state.journey.rupture.as_ref().is_some_and(|rupture| {
            !steps::conflicts(read)
                .iter()
                .any(|analysis| analysis.rule_id == rupture.rule)
        });
        let answered = read.talk.iter().any(|turn| {
            turn.answer.is_some() && turn.answer.as_deref() == state.journey.sent.as_deref()
        });
        let old = state
            .journey
            .old_plan
            .as_ref()
            .is_some_and(|(version, _)| !read.view.plan_versions.contains(version));
        if rule_gone {
            state.journey.rupture = None;
        }
        if answered {
            state.journey.sent = None;
        }
        if old {
            state.journey.old_plan = None;
        }
    }

    /// Called on every poll of the app.
    pub(crate) fn follow_forge_v4(&mut self, runs_moved: bool, cx: &mut Context<Self>) {
        if self.active_view() != AppView::Forge {
            return;
        }
        let state = &self.forge_v4;
        let old = state
            .loaded_at
            .is_none_or(|loaded| loaded.elapsed() >= STALE_AFTER);
        // What an agent of the journey does is not a run that moves: it is asked for often.
        let working = state.place == Place::Journey
            && state
                .current()
                .is_some_and(|read| steps::Standing::of(read).working.is_some());
        let elsewhere = state.project != self.open_project_id(cx);
        if runs_moved || old || working || elsewhere {
            self.refresh_forge_v4(cx);
        }
    }

    // ------------------------------------------------------------ every frame

    pub(crate) fn advance_forge_v4(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = Instant::now();
        self.land_zoom(at);
        self.follow_with_the_focus(window, cx);
        if let Some(composer) = self.forge_v4.composer.clone() {
            let asks = if self.forge_v4.journey.creation.is_none() {
                "A few words, for example: export the history as CSV"
            } else {
                "Or answer in your own words"
            };
            composer.update(cx, |input, cx| input.set_placeholder(asks, cx));
        }
        let state = &mut self.forge_v4;
        if state.advance(at) {
            window.request_animation_frame();
        }
        if let Some((key, frames)) = state.reveal.take() {
            // Its place is only known once it was drawn.
            let found = self.reveal_in_step(&key);
            if !found && frames > 0 {
                self.forge_v4.reveal = Some((key, frames - 1));
                window.request_animation_frame();
            }
        }
        let state = &mut self.forge_v4;
        if state.runs_now() && !motion::reduced_motion() && !state.tick_scheduled {
            state.tick_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BEAT_TICK).await;
                this.update(cx, |model, cx| {
                    model.forge_v4.tick_scheduled = false;
                    if model.active_view() == AppView::Forge {
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Scrolls the step until this is in the middle of it.
    fn reveal_in_step(&mut self, key: &str) -> bool {
        let state = &self.forge_v4;
        let Some(place) = state.places.borrow().get(key).copied() else {
            return false;
        };
        let frame = state.step_frame.get();
        if frame.size.height <= gpui::px(1.0) {
            return false;
        }
        let scroll = &state.step_scroll;
        let middle = place.center().y - frame.center().y;
        let mut offset = scroll.offset();
        offset.y = (offset.y - middle).clamp(-scroll.max_offset().height, gpui::px(0.0));
        scroll.set_offset(offset);
        true
    }

    // ------------------------------------------------------------ going places

    fn place_of(&self, key: &str) -> Option<Bounds<Pixels>> {
        let state = &self.forge_v4;
        let frame = state.frame.get();
        state
            .places
            .borrow()
            .get(key)
            .map(|place| place.intersect(&frame))
            .filter(|place| place.size.width > gpui::px(1.0) && place.size.height > gpui::px(1.0))
    }

    fn start_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.forge_v4.hover = None;
        self.forge_v4.zoom = Some(zoom);
        cx.notify();
    }

    /// Goes to a place, growing from the thing named `key` when it is on screen.
    fn grow_to(
        &mut self,
        place: Place,
        key: Option<&str>,
        length: Duration,
        cx: &mut Context<Self>,
    ) {
        let from = key.and_then(|key| self.place_of(key));
        match from {
            Some(from) if !motion::reduced_motion() => self.start_zoom(
                Zoom {
                    from,
                    to: None,
                    inside: false,
                    since: Instant::now(),
                    length,
                    land: Some(Land::Go(place)),
                    landed: None,
                },
                cx,
            ),
            _ => {
                self.forge_v4.place = place;
                self.forge_v4.appear(glide::FADES);
                cx.notify();
            }
        }
    }

    /// Back to the deliveries, folding into the card of `feature`.
    fn fold_into_card(&mut self, feature: &str, length: Duration, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        state.place = Place::Deliveries;
        state.tab = Tab::Deliveries;
        state.asking = None;
        let key = card_key(feature);
        // The last place of the card is where it is again, once the board is drawn.
        if motion::reduced_motion() || state.look != Look::Board {
            state.appear(glide::FADES);
            state.light(key, glide::LIGHTS);
        } else {
            let from = state.frame.get();
            let zoom = Zoom {
                from,
                to: Some(key.clone()),
                inside: false,
                since: Instant::now(),
                length,
                land: Some(Land::Light(key)),
                landed: None,
            };
            self.start_zoom(zoom, cx);
        }
        cx.notify();
    }

    fn land_zoom(&mut self, at: Instant) {
        let Some(zoom) = &mut self.forge_v4.zoom else {
            return;
        };
        let reveals = if zoom.inside {
            glide::BREAK_REVEALS
        } else {
            glide::REVEALS
        };
        if zoom
            .landed
            .is_some_and(|since| at.saturating_duration_since(since) >= reveals)
        {
            self.forge_v4.zoom = None;
            return;
        }
        if zoom.landed.is_some() || at.saturating_duration_since(zoom.since) < zoom.length {
            return;
        }
        zoom.landed = Some(at);
        match zoom.land.take() {
            Some(Land::Go(place)) => {
                self.forge_v4.place = place;
                self.forge_v4.appear(glide::REVEALS);
            }
            Some(Land::Break(rupture)) => {
                self.forge_v4.journey.rupture = Some(rupture);
                self.forge_v4.step_scroll.set_offset(Default::default());
                self.forge_v4.appear(glide::BREAK_REVEALS);
            }
            Some(Land::Light(key)) => self.forge_v4.light(key, glide::LIGHTS),
            None => {}
        }
    }

    /// The keys follow what is on screen: the card or the button that was pressed is gone, and
    /// `Esc` would have nowhere to go. In the conversation they go to the line that is written.
    fn follow_with_the_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        let now = (
            state.place.clone(),
            state.journey.at,
            state.journey.rupture.is_some(),
            // Each question is answered from the same line, one after the other.
            state.current().map_or(0, |read| read.talk.len()),
            state.asking.is_some(),
            // An act often takes away the button that began it.
            (state.serial, state.busy.is_some()),
        );
        if state
            .zoom
            .as_ref()
            .is_some_and(|zoom| zoom.landed.is_none())
            || state.focused.as_ref() == Some(&now)
        {
            return;
        }
        let first = state.focused.replace(now).is_none();
        let editing = state
            .journey
            .rupture
            .as_ref()
            .is_some_and(|rupture| rupture.editing);
        if state.asking.is_some() || editing || state.search_open || state.busy.is_some() {
            // Who is writing keeps the keys.
            return;
        }
        let writes = state.place == Place::Journey
            && state.journey.at == steps::CONVERSATION
            && !state.whole;
        match state.composer.clone().filter(|_| writes) {
            Some(composer) => {
                gpui::Focusable::focus_handle(composer.read(cx), cx).focus(window);
            }
            None if !first => self.shell_focus.focus(window),
            None => {}
        }
    }

    /// Opens what a card stands for: the page of the delivery, or the journey of a creation.
    pub(crate) fn open_forge_feature(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.forge_v4.zoom.is_some() {
            return;
        }
        let Some(card) = self.forge_v4.desk.card(id).cloned() else {
            return;
        };
        self.forge_v4.search_open = false;
        self.forge_v4.feature = Some(id.to_owned());
        let key = self.card_or_node(id);
        if card.older {
            self.open_older_feature(id, cx);
            self.forge_v4.tab = Tab::Feature;
            self.grow_to(Place::Older(id.to_owned()), Some(&key), glide::OPENS, cx);
            return;
        }
        let creating = card.creating.as_ref();
        if let Some(creating) = creating.filter(|_| card.state == desk::CardState::Creating) {
            let id = creating.id.clone();
            self.open_creation(&id, Some(&key), cx);
            return;
        }
        self.forge_v4.tab = Tab::Feature;
        if let Place::Feature(open) = &self.forge_v4.place {
            if open != id && !motion::reduced_motion() {
                self.forge_v4.turning = Some((Instant::now(), Some(id.to_owned())));
            } else {
                self.forge_v4.place = Place::Feature(id.to_owned());
            }
            cx.notify();
            return;
        }
        self.forge_v4.page_scroll.set_offset(Default::default());
        self.grow_to(Place::Feature(id.to_owned()), Some(&key), glide::OPENS, cx);
    }

    fn card_or_node(&self, feature: &str) -> String {
        match self.forge_v4.look {
            Look::Map => format!("node:{feature}"),
            _ => card_key(feature),
        }
    }

    pub(crate) fn open_creation(&mut self, id: &str, key: Option<&str>, cx: &mut Context<Self>) {
        self.ensure_forge_inputs(cx);
        let Some(read) = self.forge_v4.creation(id) else {
            return;
        };
        let at = steps::Standing::of(read).step;
        let feature = read.view.feature_id.clone();
        self.read_confirmed(id);
        let state = &mut self.forge_v4;
        state.feature = Some(feature);
        state.journey = Journey {
            creation: Some(id.to_owned()),
            at,
            ..Default::default()
        };
        state.asking = None;
        state.tab = Tab::Journey;
        state.step_scroll.set_offset(Default::default());
        state.sheet_scroll.set_offset(Default::default());
        self.write_for(id, None, cx);
        self.grow_to(Place::Journey, key, glide::JOURNEY_OPENS, cx);
    }

    /// "New feature": the journey opens before anything exists. The words of a note come as the
    /// first answer (`N244`); nothing is sent until the developer sends it.
    pub(crate) fn begin_feature(
        &mut self,
        words: Option<(String, Option<String>)>,
        key: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.ensure_forge_inputs(cx);
        let (mut text, note) = words.map_or((None, None), |(text, note)| (Some(text), note));
        // What was written by hand and not sent stays above the words of the note.
        if note.is_some()
            && self.forge_v4.journey.note.is_none()
            && let Some(seed) = &mut text
        {
            let written = if self.forge_v4.writing.as_deref() == Some(NEW) {
                self.forge_v4
                    .composer
                    .as_ref()
                    .map(|input| input.read(cx).value().to_owned())
            } else {
                self.forge_v4.drafts.get(NEW).cloned()
            };
            if let Some(written) = written.filter(|w| !w.trim().is_empty() && w != seed) {
                *seed = format!("{written}\n\n{seed}");
            }
        }
        let state = &mut self.forge_v4;
        state.journey = Journey {
            note,
            ..Default::default()
        };
        state.feature = None;
        state.asking = None;
        state.tab = Tab::Journey;
        state.error = None;
        self.write_for(NEW, text.as_deref(), cx);
        self.grow_to(Place::Journey, key, glide::JOURNEY_OPENS, cx);
    }

    /// Whose words the composer holds changes: what was written and not sent is kept, and what was
    /// kept comes back.
    fn write_for(&mut self, whose: &str, words: Option<&str>, cx: &mut Context<Self>) {
        let written = self
            .forge_v4
            .composer
            .as_ref()
            .map(|input| input.read(cx).value().to_owned())
            .unwrap_or_default();
        let state = &mut self.forge_v4;
        let same = state.writing.as_deref() == Some(whose);
        if same && words.is_none() {
            return;
        }
        if let Some(before) = state.writing.replace(whose.to_owned())
            && !same
        {
            if written.trim().is_empty() {
                state.drafts.remove(&before);
            } else {
                state.drafts.insert(before, written);
            }
        }
        let kept = state.drafts.remove(whose).unwrap_or_default();
        let text = words.map_or(kept, str::to_owned);
        self.write_composer(&text, cx);
    }

    /// What was sent arrived: the composer is empty again, unless something else is in it by now.
    fn sent_to_amber(&mut self, words: &str, cx: &mut Context<Self>) {
        let same = self
            .forge_v4
            .composer
            .as_ref()
            .is_some_and(|input| input.read(cx).value().trim() == words.trim());
        if same {
            self.write_composer("", cx);
        }
    }

    pub(crate) fn write_composer(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(composer) = self.forge_v4.composer.clone() {
            let text = text.to_owned();
            composer.update(cx, |input, cx| input.set_value(text, cx));
        }
    }

    /// One step out of what is open: the break, the page or the journey. `false` when there was
    /// nothing to leave.
    pub(crate) fn leave_in_forge(&mut self, cx: &mut Context<Self>) -> bool {
        if self.forge_v4.zoom.is_some() {
            return true;
        }
        if self.forge_v4.search_open {
            self.clear_forge_search(cx);
            return true;
        }
        if self.forge_v4.asking.take().is_some() {
            cx.notify();
            return true;
        }
        if self.forge_v4.place == Place::Journey && self.forge_v4.journey.rupture.is_some() {
            self.close_rupture(cx);
            return true;
        }
        match self.forge_v4.place.clone() {
            Place::Deliveries => {
                if !self.forge_v4.chosen.is_empty() {
                    self.forge_v4.chosen.clear();
                    cx.notify();
                    return true;
                }
                false
            }
            Place::Feature(id) | Place::Older(id) => {
                self.fold_into_card(&id, glide::CLOSES, cx);
                true
            }
            Place::Journey => {
                let feature = self
                    .forge_v4
                    .current()
                    .map(|read| read.view.feature_id.clone());
                match feature {
                    Some(feature) => self.fold_into_card(&feature, glide::CLOSES, cx),
                    None => {
                        self.forge_v4.place = Place::Deliveries;
                        self.forge_v4.tab = Tab::Deliveries;
                        self.forge_v4.appear(glide::FADES);
                    }
                }
                cx.notify();
                true
            }
        }
    }

    /// "Forge" on the line at the top: out of whatever is open, to the deliveries.
    pub(crate) fn leave_forge_place(&mut self, cx: &mut Context<Self>) {
        self.keep_break(cx);
        self.forge_v4.asking = None;
        self.forge_v4.search_open = false;
        self.forge_v4.journey.rupture = None;
        self.leave_in_forge(cx);
    }

    /// A feature begun before the journey: the pages of the first Forge open on it.
    fn open_older_feature(&mut self, id: &str, cx: &mut Context<Self>) {
        self.forge.section = crate::forge::ForgeSection::Incubation;
        self.forge_action(crate::forge::ForgeAction::SelectFeature(id.to_owned()), cx);
    }

    /// The pages of the first Forge, as a feature begun before the journey opens them.
    #[cfg(test)]
    pub(crate) fn open_first_forge(&mut self, cx: &mut Context<Self>) {
        self.refresh_forge_v4(cx);
        self.forge_v4.place = Place::Older("feature-0".into());
        cx.notify();
    }

    pub(crate) fn look_in_forge(&mut self, look: Look, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        if state.look != look || state.place != Place::Deliveries {
            state.look = look;
            state.place = Place::Deliveries;
            state.hover = None;
            state.appear(glide::FADES);
        }
        cx.notify();
    }

    pub(crate) fn go_to_step(&mut self, step: usize, cx: &mut Context<Self>) {
        self.keep_break(cx);
        let state = &mut self.forge_v4;
        let was = state.journey.at;
        if state.whole {
            state.whole = false;
        } else if was == step && state.journey.rupture.is_none() {
            return;
        }
        state.journey.rupture = None;
        state.journey.old_plan = None;
        state.journey.at = step;
        if step == steps::READY {
            state.journey.from_ready = false;
        }
        state.asking = None;
        state.step_scroll.set_offset(Default::default());
        if motion::reduced_motion() {
            state.appear(motion::REDUCED_FADE);
        } else {
            let side = if step >= was { 1.0 } else { -1.0 };
            state.turned = Some((Instant::now(), side));
        }
        cx.notify();
    }

    /// "Continue" of a step: on to the next one, or back to Ready when that is where it came from.
    pub(crate) fn go_on_from(&mut self, step: usize, cx: &mut Context<Self>) {
        let ready = self.forge_v4.journey.from_ready
            && self
                .forge_v4
                .current()
                .is_some_and(|read| read.view.step == CreationStep::Ready);
        self.go_to_step(if ready { steps::READY } else { step + 1 }, cx);
    }

    pub(crate) fn set_whole_sheet(&mut self, whole: bool, cx: &mut Context<Self>) {
        if self.forge_v4.whole == whole {
            return;
        }
        self.forge_v4.whole = whole;
        self.forge_v4.asking = None;
        self.forge_v4.step_scroll.set_offset(Default::default());
        if motion::reduced_motion() {
            self.forge_v4.appear(motion::REDUCED_FADE);
        } else {
            self.forge_v4.turned = Some((Instant::now(), if whole { 1.0 } else { -1.0 }));
        }
        self.persist_ui_preference(WHOLE_KEY, if whole { "true" } else { "false" });
        cx.notify();
    }

    // ------------------------------------------------------------ a line that asks

    /// Opens the one line where a reason or a change is written.
    pub(crate) fn ask_in_forge(
        &mut self,
        asking: Asking,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_forge_inputs(cx);
        self.forge_v4.asking = Some(asking);
        if let Some(field) = self.forge_v4.field.clone() {
            field.update(cx, |input, cx| input.set_value("", cx));
            gpui::Focusable::focus_handle(field.read(cx), cx).focus(window);
        }
        cx.notify();
    }

    /// The words on the line go where it asked for them.
    pub(crate) fn answer_asked(&mut self, cx: &mut Context<Self>) {
        let state = &self.forge_v4;
        if state.asking.is_none() || state.busy.is_some() {
            return;
        }
        let Some((answered, optional)) = state.answered.borrow().clone() else {
            return;
        };
        let words = self.asked_words(cx);
        if optional || !words.is_empty() {
            self.forge_v4.settling = self.forge_v4.asking.clone();
            answered(self, words, cx);
        }
    }

    pub(crate) fn asked_words(&self, cx: &gpui::App) -> String {
        self.forge_v4
            .field
            .as_ref()
            .map(|field| field.read(cx).value().trim().to_owned())
            .unwrap_or_default()
    }

    // ------------------------------------------------------------ assumptions

    fn read_confirmed(&mut self, creation: &str) {
        if self.forge_v4.confirmed.contains_key(creation) {
            return;
        }
        let known = self
            .read_ui_preference(&format!("{CONFIRMED_KEY}{creation}"))
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        self.forge_v4.confirmed.insert(creation.to_owned(), known);
    }

    pub(crate) fn confirm_assumption(&mut self, creation: &str, id: &str, cx: &mut Context<Self>) {
        let known = self
            .forge_v4
            .confirmed
            .entry(creation.to_owned())
            .or_default();
        known.insert(id.to_owned());
        let text = serde_json::to_string(known).unwrap_or_default();
        self.persist_ui_preference(&format!("{CONFIRMED_KEY}{creation}"), &text);
        let flagged = self
            .forge_v4
            .creation(creation)
            .is_some_and(|read| read.flagged_assumptions.contains(id));
        if flagged {
            self.do_in_forge(
                Act::FlagAssumption {
                    creation: creation.to_owned(),
                    assumption: id.to_owned(),
                    flagged: false,
                },
                cx,
            );
        }
        cx.notify();
    }

    // ------------------------------------------------------------ the sheet

    /// What was accepted flies from where it was to its section of the sheet, which lights up.
    pub(crate) fn fly_to_sheet(
        &mut self,
        words: impl Into<String>,
        from: &str,
        to: &'static str,
        cx: &mut Context<Self>,
    ) {
        let start = self.place_of(from);
        let there = self.place_of(&section_key(to)).is_some();
        let state = &mut self.forge_v4;
        let now = Instant::now();
        if let Some(from) = start
            && there
            && !motion::reduced_motion()
            && !state.whole
        {
            state.flights.push(Flight {
                words: words.into(),
                from,
                to,
                since: now,
            });
            // The section lights up as the chip lands.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(glide::FLIES).await;
                this.update(cx, |model, cx| {
                    model.forge_v4.light(section_key(to), glide::SHEET_LIGHTS);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            state.light(section_key(to), glide::SHEET_LIGHTS);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ after an act

    /// What the screen does once an act is over.
    pub(crate) fn after_act(
        &mut self,
        act: Act,
        outcome: Result<Done, String>,
        here: bool,
        cx: &mut Context<Self>,
    ) {
        let settling = self.forge_v4.settling.take();
        let done = match outcome {
            Ok(done) => done,
            Err(error) => {
                // What was written stays where it is, to be sent again.
                self.forge_v4.journey.sent = None;
                self.forge_trouble(error, cx);
                cx.notify();
                return;
            }
        };
        if settling.is_some() && self.forge_v4.asking == settling {
            self.forge_v4.asking = None;
        }
        let say = |model: &mut Self, words: String, cx: &mut Context<Self>| {
            model.push_header_notice(HeaderNoticeKind::Notice, words, cx);
        };
        if !here {
            self.after_act_elsewhere(&act, &done, cx);
            cx.notify();
            return;
        }
        match act {
            Act::Begin { .. } | Act::BeginAgain { .. } => {
                self.forge_v4.drafts.remove(NEW);
                self.forge_v4.writing = done.creation.clone();
                self.write_composer("", cx);
                self.forge_v4.journey = Journey {
                    creation: done.creation,
                    ..Default::default()
                };
                self.forge_v4.feature = done.feature;
                self.forge_v4.place = Place::Journey;
                self.forge_v4.tab = Tab::Journey;
                self.forge_v4
                    .light(section_key("objective"), glide::SHEET_LIGHTS);
            }
            Act::Answer { text, .. } => {
                self.forge_v4.journey.sent = None;
                self.sent_to_amber(text.as_deref().unwrap_or_default(), cx);
            }
            Act::Correct { .. } => {
                if let Some(creation) = done.creation {
                    self.open_creation(&creation, None, cx);
                }
            }
            // Another plan is being written: the step says so by itself.
            Act::AnswerPlan { note, .. } => {
                let settled = note.is_none()
                    && self
                        .forge_v4
                        .current()
                        .is_some_and(|read| read.view.step != CreationStep::Plan);
                if settled {
                    self.go_on_from(steps::PLAN, cx);
                }
            }
            Act::Approve { .. } => self.go_on_from(steps::ASSESSMENT, cx),
            Act::SuggestWave { .. } => {
                self.forge_v4.journey.by_rule = done.by_rule;
                self.go_on_from(steps::DEPENDENCIES, cx);
            }
            Act::ChooseWave { .. } => self.go_to_step(steps::READY, cx),
            Act::Change { step, .. } => {
                self.forge_v4.journey.from_ready = true;
                self.go_to_step(steps::step_index(step), cx);
            }
            Act::UsePlan { .. } => {
                self.forge_v4.journey.rupture = None;
                self.go_to_step(steps::PLAN, cx);
                say(
                    self,
                    "The plan changed. Prumo looks at it before you do.".into(),
                    cx,
                );
            }
            Act::Finish {
                implement, another, ..
            } => self.creation_ended(done, implement, another, cx),
            Act::Archive { .. } => {
                self.forge_v4.journey = Journey::default();
                self.forge_v4.place = Place::Deliveries;
                self.forge_v4.tab = Tab::Deliveries;
                self.forge_v4.appear(glide::FADES);
                say(
                    self,
                    "The feature was archived with your reason.".into(),
                    cx,
                );
            }
            Act::Stop { .. } => say(
                self,
                "The creation stopped. The feature stays in Arriving.".into(),
                cx,
            ),
            Act::NotAConflict { rule, .. } => {
                say(
                    self,
                    format!("Noted: {rule} is not a conflict here. The reason stays with it."),
                    cx,
                );
                self.forge_v4
                    .light(section_key("architecture"), glide::SHEET_LIGHTS);
            }
            Act::Break { request, .. } => self.break_approved(&request, cx),
            Act::LoadProject { load: true, .. } => {
                self.select_view(AppView::Vault, cx);
                self.select_vault_section(crate::sky::VaultSection::Sky, cx);
                self.observatory_v4.charge.open = true;
                say(
                    self,
                    "The Observatory loads the project, and shows the cost first. The creation \
                     waits for you in the Forge."
                        .into(),
                    cx,
                );
            }
            Act::Place { feature, wave, .. } => {
                self.forge_v4.light(card_key(&feature), glide::LIGHTS);
                let desk = self.forge_v4.desk.clone();
                if wave == Some(Wave::Current) && desk.past_the_limit(&feature) {
                    self.push_header_notice(
                        HeaderNoticeKind::Warning,
                        format!(
                            "Now has {} of {}. The feature stays there, and starts when another \
                             one leaves or when you put it higher.",
                            desk.in_now(),
                            desk.limit
                        ),
                        cx,
                    );
                }
            }
            Act::Evidence { .. } => say(
                self,
                "The evidence is a ready task of this feature. It goes in the next batch.".into(),
                cx,
            ),
            Act::Complete { feature, .. } => {
                self.forge_v4.look = Look::Board;
                self.fold_into_card(&feature, glide::CLOSES, cx);
            }
            Act::Implement { .. } => {
                self.forge_v4.chosen.clear();
                if let Some(run) = done.run {
                    self.see_run_in_pulsations(&run, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The developer went somewhere else while the act ran: the screen stays, and only what they
    /// would miss is said.
    fn after_act_elsewhere(&mut self, act: &Act, done: &Done, cx: &mut Context<Self>) {
        let words = match act {
            Act::Begin { text, .. } => {
                self.forge_v4.drafts.remove(NEW);
                self.sent_to_amber(text, cx);
                "The creation began. It is in Arriving, in the Forge."
            }
            Act::BeginAgain { .. } => "The creation began again. It is in Arriving, in the Forge.",
            Act::Finish { .. } => "The feature was created. It is on the board of the Forge.",
            Act::Implement { .. } if done.run.is_some() => "The batch started.",
            Act::Correct { .. } => "The corrective review is open, in the Forge.",
            Act::Answer { text, .. } => {
                self.forge_v4.journey.sent = None;
                self.sent_to_amber(text.as_deref().unwrap_or_default(), cx);
                return;
            }
            _ => return,
        };
        self.push_header_notice(HeaderNoticeKind::Notice, words, cx);
    }

    /// The feature is made: its sheet becomes a card and flies to its wave (`N232`).
    fn creation_ended(
        &mut self,
        done: Done,
        implement: bool,
        another: bool,
        cx: &mut Context<Self>,
    ) {
        let sheet = self.place_of("sheet");
        let state = &mut self.forge_v4;
        let feature = done.feature.unwrap_or_default();
        state.journey = Journey::default();
        state.feature = Some(feature.clone());
        state.look = Look::Board;
        state.place = Place::Deliveries;
        state.tab = Tab::Deliveries;
        if implement && let Some(run) = done.run {
            self.see_run_in_pulsations(&run, cx);
            return;
        }
        if another {
            self.begin_feature(None, None, cx);
            return;
        }
        let key = card_key(&feature);
        match sheet {
            Some(from) if !motion::reduced_motion() => self.start_zoom(
                Zoom {
                    from,
                    to: Some(key.clone()),
                    inside: false,
                    since: Instant::now(),
                    length: glide::LANDS,
                    land: Some(Land::Light(key)),
                    landed: None,
                },
                cx,
            ),
            _ => {
                self.forge_v4.appear(glide::FADES);
                self.forge_v4.light(key, glide::LIGHTS);
            }
        }
    }

    // ------------------------------------------------------------ other screens

    pub(crate) fn see_run_in_pulsations(&mut self, run: &str, cx: &mut Context<Self>) {
        self.select_pulsation(run.to_owned(), cx);
        self.select_view(AppView::Pulsations, cx);
    }

    pub(crate) fn see_run_in_logs(&mut self, run: &str, cx: &mut Context<Self>) {
        let run = run.to_owned();
        self.select_view(AppView::Logs, cx);
        self.want_log(crate::logs_v4::Wanted::Execution(run), cx);
    }

    /// Another screen leads to a feature: its page or its journey opens over the board.
    pub(crate) fn show_in_forge(&mut self, feature: &str, cx: &mut Context<Self>) {
        self.forge_v4.wanted = Some(Wanted::Feature(feature.to_owned()));
        // The projects and the Companion point at it from now on.
        self.forge_v4.feature = Some(feature.to_owned());
        self.forge.selected_feature = Some(feature.to_owned());
        self.select_view(AppView::Forge, cx);
        self.arrive_in_forge(false, cx);
    }

    /// Another screen leads to the board, the tasks or the map.
    pub(crate) fn show_forge_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.forge_v4.wanted = Some(Wanted::Look(look));
        self.select_view(AppView::Forge, cx);
        self.arrive_in_forge(false, cx);
    }

    /// Goes where another screen asked, once the project was read. A feature that is not there yet
    /// waits for a `fresh` reading before it is given up.
    fn arrive_in_forge(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        match state.wanted.clone() {
            Some(Wanted::Look(look)) => {
                state.wanted = None;
                state.tab = Tab::Deliveries;
                self.look_in_forge(look, cx);
            }
            Some(Wanted::Feature(id)) => {
                let Some(card) = state.desk.card(&id) else {
                    if fresh || state.demo {
                        state.wanted = None;
                        state.feature = None;
                        self.push_header_notice(
                            HeaderNoticeKind::Warning,
                            "This feature is not in the Forge any more: it was archived or \
                             removed.",
                            cx,
                        );
                    }
                    return;
                };
                let correction = card.correction().map(|creating| creating.id.clone());
                state.wanted = None;
                state.zoom = None;
                state.place = Place::Deliveries;
                state.look = Look::Board;
                match correction {
                    // What waits of a delivery under correction is the correction.
                    Some(creation) => self.open_creation(&creation, None, cx),
                    None => self.open_forge_feature(&id, cx),
                }
            }
            None => {}
        }
    }

    pub(crate) fn forge_place(&self) -> ForgePlace {
        let state = &self.forge_v4;
        ForgePlace {
            look: state.look,
            place: state.place.clone(),
            tab: state.tab,
            feature: state.feature.clone(),
            journey: state.journey.clone(),
        }
    }

    pub(crate) fn put_back_forge_place(&mut self, place: ForgePlace) {
        let state = &mut self.forge_v4;
        state.zoom = None;
        state.wanted = None;
        state.look = place.look;
        state.place = place.place;
        state.tab = place.tab;
        state.feature = place.feature;
        state.journey = place.journey;
    }

    // ------------------------------------------------------------ search

    pub(crate) fn clear_forge_search(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.forge_v4.search.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        self.forge_v4.query.clear();
        self.forge_v4.search_open = false;
        cx.notify();
    }

    pub(crate) fn pick_found_in_forge(&mut self, index: usize, cx: &mut Context<Self>) {
        let found = self.forge_v4.desk.search(&self.forge_v4.query);
        let Some(found) = found.into_iter().nth(index) else {
            return;
        };
        self.clear_forge_search(cx);
        match found {
            Found::Feature(id) => self.open_forge_feature(&id, cx),
            Found::Task(id) => {
                let state = &mut self.forge_v4;
                let done = state
                    .desk
                    .task(&id)
                    .is_some_and(|task| task.state == TaskState::Done);
                state.filter = if done {
                    TaskFilter::Done
                } else {
                    TaskFilter::Open
                };
                state.task = Some(id.clone());
                state.tab = Tab::Task;
                let place = state
                    .desk
                    .tasks
                    .iter()
                    .filter(|task| state.filter.keeps(task))
                    .position(|task| task.id == id);
                if let Some(place) = place {
                    state
                        .task_scroll
                        .scroll_to_item(place, gpui::ScrollStrategy::Center);
                }
                self.look_in_forge(Look::Tasks, cx);
                self.forge_v4.light(format!("task:{id}"), glide::LIGHTS);
            }
        }
    }
}
