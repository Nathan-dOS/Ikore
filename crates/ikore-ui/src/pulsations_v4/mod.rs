//! Feature 28 Sublayer 4D2: the `Pulsations` screen (`N202`–`N205`, `R21`–`R32`).
//!
//! What ran in the project, on every branch, as lanes of pulses; one pulse on the map or as a
//! trace, with its replay; the inside of one run; and the last runs of a pipeline as a grid.
//! `history` holds what happened and answers for any moment, `timeline` the window of time,
//! `lanes`, `map`, `trace`, `grid` and `inside` draw, `stage` moves between them, `nav` reads
//! and goes around, and `view`, `sheet` and `panel` are the controls.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{Bounds, Entity, Pixels, Subscription, Task};
use ikore_contracts::pipeline_file::PipelineFileV1;
use ikore_core::persistence_service::PulseHistory;

use self::history::{Filter, Grid, Lane, Moment, Ms, Pulses, TraceRow};
use self::inside::Drawing;
use self::map::{Map, MapHit};
use self::replay::{Comet, Replay};
use self::stage::{Go, Turn};
use self::timeline::{Preset, TimeCamera};
use crate::pipelines_v4::world::{Camera, Point2};
use crate::pulsations::PulsationDetailSection;
use crate::screen_focus::ScreenFocus;
use crate::text_input::NativeTextInput;

#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo_review;
pub(crate) mod grid;
pub(crate) mod history;
pub(crate) mod inside;
pub(crate) mod lanes;
pub(crate) mod map;
pub(crate) mod nav;
pub(crate) mod panel;
pub(crate) mod pen;
pub(crate) mod replay;
pub(crate) mod sheet;
pub(crate) mod stage;
pub(crate) mod timeline;
pub(crate) mod trace;
pub(crate) mod view;

/// Where the screen is. Runs are named by their id, so a new reading of the history moves
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Level {
    /// Every pulse, on its lanes.
    #[default]
    Lanes,
    /// The last runs of a pipeline.
    Grid(String),
    /// One pulse, by the run that began it.
    Pulse(String),
    /// Inside one run.
    Inside(String),
}

/// How a pulse is seen. The app remembers the choice (`R29`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PulseView {
    #[default]
    Map,
    Trace,
}

impl PulseView {
    pub(crate) const PREFERENCE: &'static str = "ui.pulsations.view";

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Trace => "trace",
        }
    }

    pub(crate) fn from_id(id: &str) -> Self {
        if id == "trace" {
            Self::Trace
        } else {
            Self::Map
        }
    }
}

/// The tabs under the drawing of a run (`N190`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SheetTab {
    #[default]
    History,
    Review,
    Preparation,
    Artifacts,
    Report,
}

impl SheetTab {
    pub(crate) const ALL: [Self; 5] = [
        Self::History,
        Self::Review,
        Self::Preparation,
        Self::Artifacts,
        Self::Report,
    ];
}

/// The tabs of the right panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PanelTab {
    #[default]
    All,
    Pulse,
    Run,
    Agent,
}

/// What is under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Hover {
    Run(usize),
    Ruler,
    Grid(grid::GridHit),
    Map(MapHit),
    Trace(TraceRow),
    Block(String),
}

/// What the pointer is moving.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Drag {
    /// The time, from where it was.
    Time {
        start: Point2,
        span: timeline::Span,
        last: (f32, Instant),
        speed: f64,
        moved: bool,
    },
    /// A stretch of the ruler.
    Range { from: f32, to: f32 },
    /// The map or the drawing.
    Camera {
        start: Point2,
        camera: Camera,
        moved: bool,
    },
    /// The rows of the trace.
    Rows {
        start: Point2,
        scroll: f32,
        moved: bool,
    },
}

/// What another screen sent flies to its pulse (`N200`).
#[derive(Debug, Clone)]
pub(crate) struct Chip {
    pub(crate) run: String,
    pub(crate) label: String,
    pub(crate) from: Point2,
    pub(crate) since: Instant,
}

/// Everything the screen remembers.
pub(crate) struct PulsationsV4 {
    pub(crate) pulses: Rc<Pulses>,
    /// What was read, kept to join it again when the pipelines change.
    pub(crate) read: Option<PulseHistory>,
    /// The pipelines the runs were joined with, to know when they change.
    joined_with: Vec<Lane>,
    pub(crate) project_id: Option<String>,
    load_task: Option<Task<()>>,
    load_again: bool,
    loaded_at: Option<Instant>,
    pub(crate) error: Option<String>,
    /// The offline demonstration: nothing is read from the core.
    pub(crate) demo: bool,

    pub(crate) level: Level,
    pub(crate) pulse_view: PulseView,
    /// What is between the level that left and the one that arrives.
    pub(crate) turn: Option<Turn>,
    /// The steps still to take to where the developer asked to go.
    pub(crate) steps: Vec<Go>,
    /// The time flies to this pulse before it opens.
    pub(crate) opening: Option<String>,
    /// Where the time was when a pulse opened, and the lane of the grid it opened from.
    saved: Option<(timeline::Span, Option<String>)>,
    /// A run asked for from another screen, before it was read.
    pub(crate) wanted: Option<(String, Instant)>,
    /// The tab it opens on, when it is not the one of the section.
    pub(crate) wanted_tab: Option<SheetTab>,
    /// Where on the window the developer clicked to come here.
    pub(crate) came_from: Option<gpui::Point<Pixels>>,
    /// The chip that flies from there to the pulse.
    pub(crate) chip: Option<Chip>,

    pub(crate) time: TimeCamera,
    placed: bool,
    /// When the sweep that opens the lanes began.
    pub(crate) sweep: Option<Instant>,
    pub(crate) map: Rc<Map>,
    pub(crate) map_camera: Camera,
    pub(crate) drawings: HashMap<String, Rc<Drawing>>,
    /// The definitions the runs used, by run, read when one is opened.
    pub(crate) files: HashMap<String, Arc<PipelineFileV1>>,
    pub(crate) outputs: HashMap<String, Vec<(String, String)>>,
    file_task: Option<Task<()>>,
    pub(crate) inside_camera: Camera,
    /// The stage the cameras were placed for.
    fitted: Point2,
    /// The developer moved a camera: it stays where it was left.
    by_hand: bool,

    pub(crate) hidden: HashSet<String>,
    pub(crate) filter: Filter,
    pub(crate) grid_branch: Option<String>,
    pub(crate) search: Option<Entity<NativeTextInput>>,
    _search: Option<Subscription>,
    pub(crate) search_open: bool,
    pub(crate) search_pick: usize,

    pub(crate) hover: Option<Hover>,
    hover_pulse: Option<(usize, Instant)>,
    pub(crate) pointer: Point2,
    /// The pointer is over the stage.
    over: bool,
    /// What is drawn did not move under the pointer since `hover` was read.
    still: bool,
    /// The stretch of time on screen when it was last looked at.
    drawn: timeline::Span,
    /// The pulse just closed, and since when it is lit.
    recent: Option<(String, Instant)>,
    pub(crate) drag: Option<Drag>,
    pub(crate) agent: Option<String>,

    pub(crate) replay: Replay,
    pub(crate) bar_pointer: Option<f32>,
    pub(crate) bar_held: bool,
    pub(crate) comets: Vec<Comet>,
    story: Option<(String, Rc<Pulses>, Rc<Vec<Moment>>)>,

    pub(crate) folded: Rc<HashSet<String>>,
    pub(crate) trace_scroll: f32,

    pub(crate) sheet_tab: SheetTab,
    /// The section of the pulsation panels this screen last followed.
    pub(crate) seen_section: PulsationDetailSection,
    /// The tabs take the whole stage.
    pub(crate) sheet_full: bool,
    /// The run open waits for the review of its result: its tabs have more room, all of them,
    /// so their line does not move under the pointer.
    pub(crate) to_review: bool,
    pub(crate) history_scroll: gpui::ScrollHandle,
    pub(crate) panel_tab: PanelTab,

    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) bar_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) branch_anchor: Rc<Cell<Bounds<Pixels>>>,
    /// What has the keyboard after a click on the screen or on its panel.
    pub(crate) focus: ScreenFocus,
    clock: Instant,
    tick_scheduled: bool,
    /// Tests and the latency gate hold the hour still.
    pub(crate) fixed_now: Option<Ms>,
}

impl Default for PulsationsV4 {
    fn default() -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            pulses: Rc::default(),
            read: None,
            joined_with: Vec::new(),
            project_id: None,
            load_task: None,
            load_again: false,
            loaded_at: None,
            error: None,
            demo: false,
            level: Level::Lanes,
            pulse_view: PulseView::default(),
            turn: None,
            steps: Vec::new(),
            opening: None,
            saved: None,
            wanted: None,
            wanted_tab: None,
            came_from: None,
            chip: None,
            time: TimeCamera::at(Preset::Week.span(now)),
            placed: false,
            sweep: None,
            map: Rc::default(),
            map_camera: Camera::default(),
            drawings: HashMap::new(),
            files: HashMap::new(),
            outputs: HashMap::new(),
            file_task: None,
            inside_camera: Camera::default(),
            fitted: [0.0, 0.0],
            by_hand: false,
            hidden: HashSet::new(),
            filter: Filter::default(),
            grid_branch: None,
            search: None,
            _search: None,
            search_open: false,
            search_pick: 0,
            hover: None,
            hover_pulse: None,
            pointer: [0.0, 0.0],
            over: false,
            still: true,
            drawn: Preset::Week.span(now),
            recent: None,
            drag: None,
            agent: None,
            replay: Replay::default(),
            bar_pointer: None,
            bar_held: false,
            comets: Vec::new(),
            story: None,
            folded: Rc::default(),
            trace_scroll: 0.0,
            sheet_tab: SheetTab::default(),
            seen_section: PulsationDetailSection::default(),
            sheet_full: false,
            to_review: false,
            history_scroll: gpui::ScrollHandle::new(),
            panel_tab: PanelTab::default(),
            bounds: Rc::default(),
            bar_bounds: Rc::default(),
            branch_anchor: Rc::default(),
            focus: ScreenFocus::default(),
            clock: Instant::now(),
            tick_scheduled: false,
            fixed_now: None,
        }
    }
}

impl PulsationsV4 {
    pub(crate) fn now(&self) -> Ms {
        self.fixed_now
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    /// The run a level is about.
    pub(crate) fn run(&self) -> Option<usize> {
        match &self.level {
            Level::Inside(id) | Level::Pulse(id) => self.pulses.run_by_id(id),
            Level::Lanes | Level::Grid(_) => None,
        }
    }

    /// The run open inside.
    pub(crate) fn inside(&self) -> Option<usize> {
        match &self.level {
            Level::Inside(id) => self.pulses.run_by_id(id),
            _ => None,
        }
    }

    /// The pulse on screen, by its place in the history.
    pub(crate) fn pulse(&self) -> Option<usize> {
        self.run().map(|run| self.pulses.runs[run].pulse)
    }

    /// Which pulses the filter leaves lit.
    pub(crate) fn lit(&self) -> Vec<bool> {
        self.pulses
            .pulses
            .iter()
            .map(|pulse| self.filter.is_empty() || self.pulses.passes(pulse, &self.filter))
            .collect()
    }

    /// The lanes on screen: those that ran, without the ones the developer hid (`R24`).
    pub(crate) fn shown_lanes(&self) -> Vec<usize> {
        (0..self.pulses.lanes.len())
            .filter(|lane| {
                let known = &self.pulses.lanes[*lane];
                !self.hidden.contains(&known.id)
                    && (history::is_implementation(known)
                        || self.pulses.runs.iter().any(|run| run.lane == *lane))
            })
            .collect()
    }

    /// The grid of the pipeline on screen.
    pub(crate) fn grid_of(&self, lane: &str) -> Option<Grid> {
        let columns = grid::columns(self.size()[0]);
        self.pulses
            .lane_by_id(lane)
            .map(|lane| self.pulses.grid(lane, columns, self.now()))
    }

    /// Everything that happened in the pulse on screen, told once for each reading.
    pub(crate) fn story(&mut self) -> Rc<Vec<Moment>> {
        let Some(pulse) = self.pulse().map(|pulse| &self.pulses.pulses[pulse]) else {
            return Rc::default();
        };
        let root = &self.pulses.runs[pulse.root].data.id;
        if let Some((known, seen, story)) = &self.story
            && known == root
            && Rc::ptr_eq(seen, &self.pulses)
        {
            return story.clone();
        }
        let story = Rc::new(self.pulses.pulse_story(pulse));
        self.story = Some((root.clone(), self.pulses.clone(), story.clone()));
        story
    }

    pub(crate) fn size(&self) -> Point2 {
        let size = self.bounds.get().size;
        [f32::from(size.width), f32::from(size.height)]
    }

    /// The height the drawing has over the tabs.
    pub(crate) fn open_height(&self) -> f32 {
        self.size()[1] - self.sheet_height()
    }

    /// The tabs have the whole stage: the developer asked for it, or the window leaves no
    /// room for a drawing over what has to be read.
    pub(crate) fn sheet_fills(&self) -> bool {
        let height = self.size()[1];
        self.sheet_full || height < 420.0 || (self.to_review && height < 620.0)
    }

    pub(crate) fn sheet_height(&self) -> f32 {
        let height = self.size()[1];
        if self.sheet_fills() {
            return height;
        }
        // A review is read, not looked at: its drawing keeps only what it needs. A small
        // window gives the tabs more of what there is.
        let least = if self.to_review {
            height - 274.0
        } else {
            (height - 210.0).min(250.0)
        };
        (height * 0.46).max(least)
    }

    /// The soft beat of what is alive, still with reduced motion.
    pub(crate) fn beat(&self, now: Instant) -> f32 {
        if crate::motion::reduced_motion() {
            return 0.5;
        }
        let seconds = now.saturating_duration_since(self.clock).as_secs_f32();
        0.5 + 0.5 * (seconds * std::f32::consts::TAU / 1.6).sin()
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
