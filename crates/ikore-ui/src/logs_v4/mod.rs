//! Feature 28 Sublayer 4D3: the `Logs` screen (`N206`–`N208`, `N220`, `R33`–`R44`), the most
//! technical view of one agent. A log is the run of an agent; the chain stays in `Pulsations`.
//!
//! By the rail it opens as an explorer: the events of every agent by hour, and the patterns that
//! put like events together. From an agent or from `Pulsations` it opens straight on the run: the
//! tape of five tracks on top and the blocks below, in step, with the detail of a block in the
//! panel and the raw output played back.
//!
//! `data` works out blocks, patterns and counts, `demo` is the week of the prototype, `nav` reads
//! and moves, `view` is the screen, `explore`, `run`, `term` and `panel` draw, and `tape` paints
//! what is a picture.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Entity, FocusHandle, ListAlignment, ListState, Pixels, Point, ScrollHandle,
    Subscription, Task, UniformListScrollHandle, Window, px,
};
use ikore_core::persistence_service::LogsReading;

use self::data::{Book, Bucket, Filters, Pattern, Spot};
use crate::app_model::AppView;
use crate::pulsations_v4::history::Ms;
use crate::text_input::NativeTextInput;

pub(crate) mod data;
pub(crate) mod demo;
pub(crate) mod explore;
pub(crate) mod nav;
pub(crate) mod panel;
pub(crate) mod run;
pub(crate) mod shots;
pub(crate) mod tape;
pub(crate) mod term;
pub(crate) mod view;

/// The times of the prototype (`5.3`).
pub(crate) const GROWS: Duration = Duration::from_millis(460);
pub(crate) const REVEALS: Duration = Duration::from_millis(220);
pub(crate) const SHRINKS: Duration = Duration::from_millis(440);
pub(crate) const LEAVES: Duration = Duration::from_millis(170);
pub(crate) const ENTERS: Duration = Duration::from_millis(280);
pub(crate) const ARRIVES: Duration = Duration::from_millis(450);
pub(crate) const ARRIVES_STEP: Duration = Duration::from_millis(22);
pub(crate) const OPENS: Duration = Duration::from_millis(260);
pub(crate) const FADES: Duration = Duration::from_millis(240);
pub(crate) const FLASHES: Duration = Duration::from_millis(1_100);

/// Events listed at first in `Events`; `Show more` brings as many again.
pub(crate) const EVENT_ROWS: usize = 250;
/// Occurrences listed inside an open pattern.
pub(crate) const PATTERN_ROWS: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Mode {
    #[default]
    Patterns,
    Events,
}

/// How the run is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Surface {
    #[default]
    Blocks,
    Terminal,
}

/// The pace of the replay: the whole run in this long (`5.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Speed {
    Slow,
    #[default]
    Normal,
    Fast,
}

impl Speed {
    pub(crate) const ALL: [Self; 3] = [Self::Slow, Self::Normal, Self::Fast];

    pub(crate) fn whole(self) -> Duration {
        Duration::from_secs(match self {
            Self::Slow => 40,
            Self::Normal => 18,
            Self::Fast => 7,
        })
    }

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Fast => "fast",
        }
    }
}

/// Which blocks of a run show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Only {
    #[default]
    All,
    Track(data::Track),
    Problems,
}

impl Only {
    pub(crate) const ALL: [Self; 7] = [
        Self::All,
        Self::Track(data::Track::Talk),
        Self::Track(data::Track::Tools),
        Self::Track(data::Track::Commands),
        Self::Track(data::Track::Files),
        Self::Track(data::Track::Sky),
        Self::Problems,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Track(data::Track::Talk) => "Talk",
            Self::Track(data::Track::Tools) => "Tools",
            Self::Track(data::Track::Commands) => "Commands",
            Self::Track(data::Track::Files) => "Files",
            Self::Track(data::Track::Sky) => "Sky",
            Self::Problems => "Problems",
        }
    }

    pub(crate) fn passes(self, block: &data::Block) -> bool {
        match self {
            Self::All => true,
            Self::Track(track) => block.kind.track() == track,
            Self::Problems => block.level.is_problem() || block.level == data::Level::Wait,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PanelTab {
    #[default]
    Logs,
    Run,
    Block,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DetailTab {
    #[default]
    Output,
    Input,
    Raw,
    Timings,
}

impl DetailTab {
    pub(crate) const ALL: [Self; 4] = [Self::Output, Self::Input, Self::Raw, Self::Timings];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Output => "Output",
            Self::Input => "Input",
            Self::Raw => "Raw",
            Self::Timings => "Timings",
        }
    }
}

/// A row of the explorer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExRow {
    Pattern(usize),
    Occurrence(Spot),
    MoreOccurrences(usize),
    Event(Spot),
    ShowMore(usize),
    Empty,
}

/// The explorer for the filters in use: worked out once, not at each frame.
#[derive(Debug, Default)]
pub(crate) struct Explorer {
    pub(crate) events: Vec<Spot>,
    pub(crate) patterns: Vec<Pattern>,
    pub(crate) rows: Vec<ExRow>,
    /// What the panel shows of the whole week, worked out with the list and not at each frame.
    pub(crate) attention: Vec<Pattern>,
    pub(crate) problems: usize,
    pub(crate) facets: Vec<Vec<(String, usize)>>,
    pub(crate) hours_from: Ms,
    pub(crate) hours: Vec<Bucket>,
}

/// A row of the blocks of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunRow {
    Turn(usize),
    Block(usize),
    Empty,
}

/// What another screen asked for, before the reading had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// The run of the orchestration behind a session.
    AgentRun(String),
    /// The run of an execution where work goes on, or the last (`R42`).
    Execution(String),
    /// An execution at a moment of its history, and the agent in view if one is (`R44`).
    Moment {
        execution: String,
        agent: Option<String>,
        at: Ms,
    },
}

/// The explorer row that grows into the run, or the run that goes back into it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Zoom {
    pub(crate) from: Bounds<Pixels>,
    pub(crate) since: Instant,
    pub(crate) back: bool,
}

/// The run on screen leaves to one side and the next comes from the other.
#[derive(Debug, Clone)]
pub(crate) struct Slide {
    pub(crate) direction: f32,
    pub(crate) since: Instant,
    /// The run that is waiting to come in, until the old one has left.
    pub(crate) next: Option<String>,
}

/// What the pointer is moving.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Drag {
    /// A stretch of the histogram, from a moment.
    Hours { from: Ms, to: Ms },
    /// The replay cursor on the tape.
    Cursor,
    /// The tape itself, from a pointer position and a window.
    Pan { x: f32, window: (Ms, Ms) },
}

/// What is under the pointer on a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Hover {
    Hour(usize),
    Step(u64),
}

pub(crate) type Places = Rc<RefCell<HashMap<String, Bounds<Pixels>>>>;

/// Everything the screen remembers.
pub(crate) struct LogsV4 {
    pub(crate) book: Rc<Book>,
    /// The demonstration keeps what it "read", to read one run whole.
    pub(crate) read: Option<Rc<LogsReading>>,
    /// The offline demonstration: nothing is read from the core.
    pub(crate) demo: bool,
    pub(crate) project_id: Option<String>,
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) load_task: Option<Task<()>>,
    pub(crate) load_again: bool,
    pub(crate) loaded_at: Option<Instant>,
    pub(crate) detail_task: Option<Task<()>>,
    pub(crate) detail_at: Option<Instant>,
    pub(crate) recording_task: Option<Task<()>>,
    pub(crate) tick: Option<Task<()>>,

    pub(crate) filters: Filters,
    pub(crate) mode: Mode,
    pub(crate) open_pattern: Option<String>,
    pub(crate) shown_events: usize,
    pub(crate) explorer: Rc<Explorer>,
    pub(crate) explore_list: ListState,

    /// The run on screen; `None` is the explorer.
    pub(crate) open: Option<String>,
    pub(crate) selected: Option<u64>,
    pub(crate) hover: Option<Hover>,
    pub(crate) pointer: Point<Pixels>,
    /// Blocks the developer opened or closed by hand.
    pub(crate) toggles: HashMap<u64, bool>,
    pub(crate) toggled: Option<(u64, Instant)>,
    pub(crate) only: Only,
    pub(crate) surface: Surface,
    pub(crate) surfaced: Option<Instant>,
    /// The run follows what it is doing (`R44`).
    pub(crate) follow: bool,
    /// Where the replay is; `None` shows the whole run (`R38`).
    pub(crate) cursor: Option<Ms>,
    pub(crate) playing: Option<Instant>,
    pub(crate) speed: Speed,
    /// The stretch of the tape on screen, when zoomed.
    pub(crate) window: Option<(Ms, Ms)>,
    pub(crate) rows: Rc<Vec<RunRow>>,
    pub(crate) blocks_list: ListState,
    pub(crate) recording: Option<(String, Rc<Vec<term::TermLine>>)>,
    pub(crate) term_scroll: UniformListScrollHandle,
    pub(crate) arrived: Option<Instant>,
    pub(crate) slide: Option<Slide>,
    pub(crate) zoom: Option<Zoom>,
    pub(crate) flash: Option<(u64, Instant)>,
    /// The screen the developer came from, to go back (`N189`).
    pub(crate) visit: Option<AppView>,
    /// The explorer row the run grew from.
    pub(crate) from_row: Option<String>,

    pub(crate) panel_tab: PanelTab,
    pub(crate) detail_tab: DetailTab,
    pub(crate) full_output: bool,
    pub(crate) full_scroll: UniformListScrollHandle,
    pub(crate) panel_scroll: ScrollHandle,

    pub(crate) search: Option<Entity<NativeTextInput>>,
    pub(crate) _search: Option<Subscription>,
    pub(crate) match_at: usize,
    /// Where the branch filter of the top line was drawn, for its list.
    pub(crate) branch_anchor: Rc<Cell<Bounds<Pixels>>>,

    pub(crate) drag: Option<Drag>,
    pub(crate) hours_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) tape_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) mini_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) places: Places,
    pub(crate) wanted: Option<Wanted>,
    pub(crate) wanted_since: Option<Instant>,
    /// The block asked for before the whole run was read: it is chosen again when it is.
    pub(crate) pending: Option<u64>,
    /// The run changed while its content was being read.
    pub(crate) detail_again: bool,
    pub(crate) recording_at: Option<Instant>,
    pub(crate) recording_stale: bool,
    /// The explorer is behind the run on screen, and catches up when it is next seen.
    pub(crate) explorer_stale: bool,
    /// How many lines the terminal drew last.
    pub(crate) term_shown: Cell<usize>,
    /// What has the keyboard after a click on the screen or on its panel.
    pub(crate) screen_focus: Option<FocusHandle>,
    pub(crate) panel_focus: Option<FocusHandle>,
}

impl Default for LogsV4 {
    fn default() -> Self {
        Self {
            book: Rc::default(),
            read: None,
            demo: false,
            project_id: None,
            loaded: false,
            error: None,
            load_task: None,
            load_again: false,
            loaded_at: None,
            detail_task: None,
            detail_at: None,
            recording_task: None,
            tick: None,
            filters: Filters::default(),
            mode: Mode::default(),
            open_pattern: None,
            shown_events: EVENT_ROWS,
            explorer: Rc::default(),
            explore_list: ListState::new(0, ListAlignment::Top, px(400.0)),
            open: None,
            selected: None,
            hover: None,
            pointer: Point::default(),
            toggles: HashMap::new(),
            toggled: None,
            only: Only::default(),
            surface: Surface::default(),
            surfaced: None,
            follow: true,
            cursor: None,
            playing: None,
            speed: Speed::default(),
            window: None,
            rows: Rc::default(),
            blocks_list: ListState::new(0, ListAlignment::Top, px(600.0)),
            recording: None,
            term_scroll: UniformListScrollHandle::new(),
            arrived: None,
            slide: None,
            zoom: None,
            flash: None,
            visit: None,
            from_row: None,
            panel_tab: PanelTab::default(),
            detail_tab: DetailTab::default(),
            full_output: false,
            full_scroll: UniformListScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            search: None,
            _search: None,
            match_at: 0,
            branch_anchor: Rc::default(),
            drag: None,
            hours_bounds: Rc::default(),
            tape_bounds: Rc::default(),
            mini_bounds: Rc::default(),
            stage_bounds: Rc::default(),
            places: Places::default(),
            wanted: None,
            wanted_since: None,
            pending: None,
            detail_again: false,
            recording_at: None,
            recording_stale: false,
            explorer_stale: false,
            term_shown: Cell::new(0),
            screen_focus: None,
            panel_focus: None,
        }
    }
}

impl LogsV4 {
    /// Whether what has the keyboard is a control of this screen or of its panel.
    pub(crate) fn owns_focus(&self, window: &Window, cx: &App) -> bool {
        [&self.screen_focus, &self.panel_focus]
            .into_iter()
            .flatten()
            .any(|focus| focus.contains_focused(window, cx))
    }

    pub(crate) fn run_index(&self) -> Option<usize> {
        self.open.as_deref().and_then(|id| self.book.run(id))
    }

    pub(crate) fn run(&self) -> Option<&data::Run> {
        self.run_index().map(|index| &self.book.runs[index])
    }

    pub(crate) fn block(&self, key: u64) -> Option<&data::Block> {
        self.run()?.blocks.iter().find(|block| block.key == key)
    }

    pub(crate) fn selected_block(&self) -> Option<&data::Block> {
        self.selected.and_then(|key| self.block(key))
    }

    /// Whether a block shows its body.
    pub(crate) fn is_open(&self, block: &data::Block) -> bool {
        block.has_body()
            && self
                .toggles
                .get(&block.key)
                .copied()
                .unwrap_or_else(|| block.opens_by_itself())
    }

    /// The tape shows the whole run unless it was zoomed.
    pub(crate) fn tape_window(&self, now: Ms) -> (Ms, Ms) {
        if let Some(window) = self.window {
            return window;
        }
        self.run().map_or((now - 1_000, now), |run| {
            let (from, to) = (run.data.start_ms, run.end(now));
            let room = ((to - from) / 40).max(500);
            (from - room, to + room)
        })
    }
}

/// A segment of this screen: the shared one, and on the chosen one the ring of the prototype, so
/// the choice reads in the light theme too.
pub(crate) fn ringed(
    element: gpui::Stateful<gpui::Div>,
    chosen: bool,
) -> gpui::Stateful<gpui::Div> {
    use gpui::Styled as _;
    let element = crate::widgets::segment(element, chosen);
    if !chosen {
        return element;
    }
    element
        .bg(crate::theme::surface())
        .shadow(vec![gpui::BoxShadow {
            color: crate::theme::border_strong().into(),
            offset: gpui::point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(1.0),
        }])
}
