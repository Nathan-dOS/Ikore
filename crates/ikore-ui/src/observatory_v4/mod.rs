//! Feature 28 Sublayer 4D1: the `Observatory` screen, the Sky of the repository (`N192`,
//! `N197`–`N199`, `R13`–`R20`).
//!
//! Every folder of the code is a region of the Sky and every note a star in the region it is
//! about; what has no Stars is dark. From far away only the brightest have a name, and the rest
//! comes as the camera gets closer. A note opens in its own Stars, `Esc` goes back to the very
//! place, and what an agent read lights up in the order it was read.
//!
//! `land` is the shape of the Sky and its light, `chart` the notes in it, `flight` the camera,
//! `paint` draws, `nav` reads and moves, `charge` loads what is not charted yet (`I96`), `view`
//! is the screen and `panel` what is beside it. `demo` is the project of the prototype and
//! `shots` the places a capture opens.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Bounds, Entity, Pixels, RenderImage, ScrollHandle, Subscription, Task, Window};
use ikore_core::sky_survey::{CodeExcerpt, NoteChange, NoteRecord, SkyStanding, SurveyStar};

use self::chart::{Figure, Galaxy, Kind, Reader, RegionId};
use self::flight::{Camera, Pilot};
use self::land::Backdrop;
use crate::motion;
use crate::pipelines_v4::world::Point2;
use crate::pulsations_v4::history::Ms;
use crate::pulsations_v4::pen::ramp;
use crate::screen_focus::ScreenFocus;
use crate::text_input::NativeTextInput;

pub(crate) mod backend;
pub(crate) mod charge;
pub(crate) mod chart;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
pub(crate) mod flight;
pub(crate) mod land;
pub(crate) mod nav;
pub(crate) mod paint;
pub(crate) mod panel;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod shots;
pub(crate) mod view;

// The times of the prototype (`5.3`).
/// The rest of the Sky fades while the camera goes to a note, and comes back when it leaves.
const REVEAL: Duration = Duration::from_millis(520);
const CONCEAL: Duration = Duration::from_millis(420);
/// The Stars of a note light one after the other.
const STAR_AFTER: f32 = 34.0;
const STAR_TAKES: f32 = 250.0;
const STARS_LEAVE: Duration = Duration::from_millis(260);
/// The Lines grow from the note under the pointer, from the one in focus and from a Star.
const HOVER_LINES: Duration = Duration::from_millis(230);
const FOCUS_LINES: Duration = Duration::from_millis(420);
const STAR_LINE: Duration = Duration::from_millis(260);
/// The constellations that come up as the camera gets closer.
const APPEARS: Duration = Duration::from_millis(360);
/// What an agent read lights up in order.
const MARK_AFTER: f32 = 170.0;
/// The Sky of another branch comes through a veil.
pub(crate) const VEIL: Duration = Duration::from_millis(640);
pub(crate) const DAWN: Duration = Duration::from_millis(520);
/// How often the ring of what is read now goes out, and the frames it takes.
const BEAT: f32 = 1_500.0;
pub(crate) const BEAT_TICK: Duration = Duration::from_millis(33);

/// The Lines of the notes on screen are drawn up to this many: past it they are one grey.
const MOST_LINES: usize = 1_600;

/// How the animations give way when a Sky is too full for the time of a frame (`F28-C4-D08`).
/// It is about what is on screen, not about the size of the project.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ease {
    /// Lines that grow at the same time; the others are just there.
    pub(crate) growing: usize,
    /// How much of its time a Line takes to grow.
    pub(crate) time: f32,
    /// Notes with a halo.
    pub(crate) halos: usize,
}

impl Ease {
    const FULL: Self = Self {
        growing: MOST_LINES,
        time: 1.0,
        halos: 700,
    };

    /// Full up to `FROM` notes on screen, and down to a third at `TO`.
    const FROM: f32 = 900.0;
    const TO: f32 = 2_400.0;

    pub(crate) fn of(seen: usize) -> Self {
        let load = ramp(Self::FROM, Self::TO, seen as f32);
        if load <= 0.0 {
            return Self::FULL;
        }
        Self {
            growing: (MOST_LINES as f32 * (1.0 - 0.9 * load)) as usize,
            time: 1.0 - 0.66 * load,
            halos: (700.0 * (1.0 - 0.7 * load)) as usize,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PanelTab {
    #[default]
    Sky,
    Note,
    Star,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hover {
    Note(usize),
    /// A Star of the note in focus.
    Star(usize),
    Region(RegionId),
}

/// The note the camera went to.
#[derive(Debug, Clone)]
pub(crate) struct Focus {
    pub(crate) note: usize,
    pub(crate) figure: Rc<Figure>,
    /// The notes it is tied to: they stay, faint and with their names (`R14`).
    pub(crate) tied: HashSet<usize>,
    /// How close it is seen: far enough away from it, the focus ends.
    k: f32,
    since: Instant,
    stars_at: Instant,
    pub(crate) leaving: Option<Instant>,
}

/// An execution chosen to see what it read (`R17`).
#[derive(Debug, Clone)]
pub(crate) struct Reading {
    pub(crate) reader: String,
    /// The notes of this Sky it read, in order.
    pub(crate) notes: Vec<usize>,
    pub(crate) set: HashSet<usize>,
    since: Instant,
}

/// The pointer moves the Sky.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drag {
    start: Point2,
    last: Point2,
    at: Instant,
    speed: Point2,
    pub(crate) moved: bool,
}

/// From the galaxy of a project to the one of another (`R18`). Halfway the other one becomes the
/// galaxy on screen, and the one that was left is the other.
pub(crate) struct Travel {
    /// The project it goes to.
    pub(crate) to: String,
    /// The other galaxy and where it is, seen from the one on screen, once it was read.
    pub(crate) other: Option<(Arc<Galaxy>, Point2)>,
    crossed: bool,
}

/// The agent the developer came from (`R20`, `N189`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Visit {
    pub(crate) pipeline: String,
    pub(crate) agent_id: String,
    pub(crate) agent: String,
}

/// Its name flies from its block to the way back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chip {
    pub(crate) from: gpui::Point<Pixels>,
    pub(crate) since: Instant,
}

/// What another screen asked to see, before the Sky had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// What an execution read.
    Reading(String),
    /// What an agent of a pipeline read, whatever its execution.
    Agent { pipeline: String, agent: String },
}

/// A name on the Sky that can be clicked: of a region, or of a note a Line leads to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Label {
    /// Left, top, right and bottom, on the stage.
    pub(crate) area: [f32; 4],
    pub(crate) names: Hover,
}

/// A note on screen, and how much of it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Seen {
    pub(crate) note: usize,
    pub(crate) alpha: f32,
}

#[derive(Default)]
pub(crate) struct Search {
    pub(crate) input: Option<Entity<NativeTextInput>>,
    pub(crate) watch: Option<Subscription>,
    pub(crate) query: String,
    pub(crate) open: bool,
    pub(crate) pick: usize,
    /// Every note with the words; the others fade.
    pub(crate) hits: Rc<HashSet<usize>>,
    pub(crate) results: Vec<Found>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    Region(RegionId),
    Note(usize),
}

/// The size the stage had, and until when going back to it is an echo.
type Before = (Bounds<Pixels>, Instant);

/// Everything the screen remembers.
pub(crate) struct ObservatoryV4 {
    pub(crate) backend: Option<Arc<dyn backend::ObservatoryBackend>>,
    /// The offline demonstration: nothing is read from the core.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) demo: Option<demo::Demo>,
    pub(crate) project_id: Option<String>,
    /// The Sky on screen: of the project, on its branch or on the one looked at.
    pub(crate) galaxy: Option<Arc<Galaxy>>,
    /// The branch looked at without going there.
    pub(crate) branch: Option<String>,
    pub(crate) readers: Rc<Vec<Reader>>,
    pub(crate) loaded: bool,
    pub(crate) indexing: bool,
    pub(crate) error: Option<String>,
    load_task: Option<Task<()>>,
    load_again: bool,
    /// Another Sky of the project came while the camera was on its way to it.
    late: bool,
    /// What the agents read is asked for more often than the notes, which say when they change.
    readers_task: Option<Task<()>>,
    /// When what the agents read was last known.
    loaded_at: Option<Instant>,
    /// Known galaxies, to travel without waiting.
    known: HashMap<String, Arc<Galaxy>>,
    /// How each project of the list stands, and what was asked to know it.
    standings: HashMap<String, SkyStanding>,
    standings_of: Vec<(String, Vec<String>)>,
    standings_at: Option<Instant>,
    standings_task: Option<Task<()>>,
    pub(crate) backdrop: Option<Backdrop>,
    backdrop_task: Option<Task<()>>,
    /// The pictures the renderer keeps. One that no galaxy has any more is taken from it: GPUI
    /// never does by itself.
    painted: Vec<Arc<RenderImage>>,

    pub(crate) pilot: Pilot,
    /// The camera was placed for this size.
    fitted: Point2,
    places: HashMap<String, Camera>,
    pub(crate) travel: Option<Travel>,
    pub(crate) drag: Option<Drag>,
    pub(crate) hover: Option<Hover>,
    hover_since: Option<Instant>,
    pub(crate) pointer: Point2,
    /// The pointer is over the stage, and nothing moved under it since `hover` was read.
    over: bool,
    still: bool,

    pub(crate) focus: Option<Focus>,
    /// Where the camera was before the first note that was opened.
    back: Option<Camera>,
    pub(crate) star: Option<usize>,
    star_since: Option<Instant>,
    pub(crate) reading: Option<Reading>,
    pub(crate) kind: Option<Kind>,
    pub(crate) search: Search,
    pub(crate) wanted: Option<(Wanted, Instant)>,
    pub(crate) visit: Option<Visit>,
    pub(crate) chip: Option<Chip>,
    /// The Sky changed its branch.
    pub(crate) veil: Option<Instant>,
    /// The first Sky of a project comes out of the dark.
    pub(crate) dawn: Option<Instant>,
    /// A row of another surface points at a note.
    pub(crate) pointed: Option<usize>,

    /// Since when each note is on screen.
    since: HashMap<usize, Instant>,
    /// Until when something new on screen still grows.
    growing_until: Option<Instant>,
    pub(crate) seen: Rc<Vec<Seen>>,
    /// The notes are smaller where many of them share the screen.
    pub(crate) crowd: f32,
    pub(crate) labels: Rc<RefCell<Vec<Label>>>,

    pub(crate) panel_tab: PanelTab,
    pub(crate) panel_scroll: ScrollHandle,
    pub(crate) record: Option<(String, NoteRecord)>,
    record_task: Option<Task<()>>,
    pub(crate) code: Option<(String, Option<CodeExcerpt>)>,
    code_task: Option<Task<()>>,
    pub(crate) charge: charge::ChargeDesk,
    /// What a request to an agent answered, under the button that asked.
    pub(crate) said: Option<(&'static str, String)>,
    pub(crate) asking: bool,
    /// What waits for an answer is open over the Sky, while the panel is not on screen.
    pub(crate) aside: bool,
    /// The panel is not on screen, so the button of the Companion rests on the corner of the Sky.
    pub(crate) bare: bool,

    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The size before this one, and until when it is the same change.
    pub(crate) bounds_before: Rc<Cell<Option<Before>>>,
    pub(crate) back_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) focus_handles: ScreenFocus,
    clock: Instant,
    tick_scheduled: bool,
    /// Tests and captures hold the hour still.
    pub(crate) fixed_now: Option<Ms>,
}

impl Default for ObservatoryV4 {
    fn default() -> Self {
        Self {
            backend: None,
            #[cfg(any(test, feature = "visual-qa"))]
            demo: None,
            project_id: None,
            galaxy: None,
            branch: None,
            readers: Rc::default(),
            loaded: false,
            indexing: false,
            error: None,
            load_task: None,
            load_again: false,
            late: false,
            readers_task: None,
            loaded_at: None,
            known: HashMap::new(),
            standings: HashMap::new(),
            standings_of: Vec::new(),
            standings_at: None,
            standings_task: None,
            backdrop: None,
            backdrop_task: None,
            painted: Vec::new(),
            pilot: Pilot::default(),
            fitted: [0.0, 0.0],
            places: HashMap::new(),
            travel: None,
            drag: None,
            hover: None,
            hover_since: None,
            pointer: [0.0, 0.0],
            over: false,
            still: true,
            focus: None,
            back: None,
            star: None,
            star_since: None,
            reading: None,
            kind: None,
            search: Search::default(),
            wanted: None,
            visit: None,
            chip: None,
            veil: None,
            dawn: None,
            pointed: None,
            since: HashMap::new(),
            growing_until: None,
            seen: Rc::default(),
            crowd: 1.0,
            labels: Rc::default(),
            panel_tab: PanelTab::default(),
            panel_scroll: ScrollHandle::new(),
            record: None,
            record_task: None,
            code: None,
            code_task: None,
            charge: charge::ChargeDesk::default(),
            said: None,
            asking: false,
            aside: false,
            bare: false,
            bounds: Rc::default(),
            bounds_before: Rc::default(),
            back_bounds: Rc::default(),
            focus_handles: ScreenFocus::default(),
            clock: Instant::now(),
            tick_scheduled: false,
            fixed_now: None,
        }
    }
}

/// How far a passage of `length` that began at `since` is, from 0 to 1. With reduced motion it is
/// over at once.
fn part(since: Instant, length: Duration, at: Instant) -> f32 {
    if motion::reduced_motion() {
        return 1.0;
    }
    let passed = at.saturating_duration_since(since).as_secs_f32();
    (passed / length.as_secs_f32()).clamp(0.0, 1.0)
}

/// The same, for what still needs a short fade when nothing may move (`4.6.4`).
fn fade(since: Instant, length: Duration, at: Instant) -> f32 {
    let length = if motion::reduced_motion() {
        motion::REDUCED_FADE
    } else {
        length
    };
    let passed = at.saturating_duration_since(since).as_secs_f32();
    (passed / length.as_secs_f32()).clamp(0.0, 1.0)
}

impl ObservatoryV4 {
    pub(crate) fn now(&self) -> Ms {
        self.fixed_now
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    /// The size of the stage.
    pub(crate) fn screen(&self) -> Point2 {
        let size = self.bounds.get().size;
        [f32::from(size.width), f32::from(size.height)]
    }

    /// The note that is open, unless it is being left.
    pub(crate) fn open_note(&self) -> Option<usize> {
        self.focus
            .as_ref()
            .filter(|focus| focus.leaving.is_none())
            .map(|focus| focus.note)
    }

    /// What a Star says, as it was written once its note was read.
    pub(crate) fn words_of<'a>(&'a self, note: &chart::Note, star: &'a SurveyStar) -> &'a str {
        self.record
            .as_ref()
            .filter(|(id, _)| *id == note.id)
            .and_then(|(_, record)| record.words.get(&star.id))
            .map_or(star.text.as_str(), String::as_str)
    }

    /// How much of a project has Stars, on its own branch. The Sky on screen says the same as the
    /// panel beside it; the one of another branch is not the one of the project.
    pub(crate) fn charted_of(&self, project: &str) -> Option<String> {
        self.galaxy
            .as_ref()
            .filter(|galaxy| galaxy.project == project && self.branch.is_none())
            .and_then(|galaxy| galaxy.charted())
            .or_else(|| {
                let part = self.standings.get(project)?.coverage?;
                Some(chart::percent(part as f32))
            })
    }

    /// What another branch of a project has of its own.
    pub(crate) fn branch_words(&self, project: &str, branch: &str) -> Option<String> {
        let notes = *self.standings.get(project)?.branches.get(branch)?;
        Some(if notes == 0 {
            "same notes".to_owned()
        } else {
            charge::counted(notes as usize, "note changed", "notes changed")
        })
    }

    pub(crate) fn reader(&self) -> Option<&Reader> {
        let id = &self.reading.as_ref()?.reader;
        self.readers.iter().find(|reader| reader.id == *id)
    }

    /// The scale of the whole Sky on this screen.
    pub(crate) fn whole_scale(&self) -> f32 {
        self.galaxy
            .as_ref()
            .map_or(0.3, |galaxy| Camera::fit(galaxy.land.size, self.screen()))
    }

    /// How many times larger than the whole Sky it is seen.
    pub(crate) fn zoom(&self) -> f32 {
        self.pilot.camera.k / self.whole_scale()
    }

    /// How much of the focus is there: 0 is the whole Sky, 1 only the note.
    fn reveal(&self, at: Instant) -> f32 {
        let Some(focus) = &self.focus else {
            return 0.0;
        };
        match focus.leaving {
            Some(since) => 1.0 - fade(since, CONCEAL, at),
            None => fade(focus.since, REVEAL, at),
        }
    }

    /// The notes an agent has in front right now, with the Star it was given last.
    pub(crate) fn live(&self) -> Vec<(usize, Option<String>)> {
        let Some(galaxy) = self.galaxy.as_ref().filter(|_| self.branch.is_none()) else {
            return Vec::new();
        };
        let now = self.now();
        self.readers
            .iter()
            .filter_map(|reader| {
                let mark = reader.reading_now(now)?;
                Some((galaxy.find(&mark.note)?, mark.stars.last().cloned()))
            })
            .collect()
    }

    /// Whether a note is on screen whatever the distance (`R13`): what asks for someone, what an
    /// agent has in front, and what the developer asked for.
    fn always(&self, note: usize, live: &[(usize, Option<String>)]) -> bool {
        let Some(galaxy) = &self.galaxy else {
            return false;
        };
        let known = &galaxy.notes[note];
        known.kind == Kind::Hub
            || known.needs() > 0
            || (self.branch.is_some() && known.change != NoteChange::Same)
            || self.hover == Some(Hover::Note(note))
            || self.pointed == Some(note)
            || self.search.hits.contains(&note)
            || live.iter().any(|(live, _)| *live == note)
            || self
                .reading
                .as_ref()
                .is_some_and(|reading| reading.set.contains(&note))
            || self
                .focus
                .as_ref()
                .is_some_and(|focus| focus.note == note || focus.tied.contains(&note))
    }

    /// How much a note is dimmed by what the developer is looking for.
    fn dim(&self, note: usize, reveal: f32) -> f32 {
        let mut dim = 1.0;
        if let Some(focus) = &self.focus {
            if focus.note == note {
                return 1.0;
            }
            let least = if focus.tied.contains(&note) {
                0.42
            } else {
                0.045
            };
            dim = 1.0 + (least - 1.0) * reveal;
        }
        if !self.search.query.is_empty() && !self.search.hits.contains(&note) {
            dim *= 0.16;
        }
        if let (Some(kind), Some(galaxy)) = (self.kind, &self.galaxy)
            && galaxy.notes[note].kind != kind
        {
            dim *= 0.12;
        }
        if let Some(reading) = &self.reading
            && !reading.set.contains(&note)
        {
            dim *= 0.2;
        }
        dim
    }

    /// How much of the notes shows on the way between two galaxies: nothing halfway.
    fn presence(&self, galaxy: &Galaxy) -> f32 {
        let Some(travel) = &self.travel else {
            return 1.0;
        };
        let near = travel.other.as_ref().map_or(1.0, |(_, away)| {
            let middle = galaxy.land.size.map(|side| side * 0.5);
            let [x, y] = self.pilot.camera.at;
            let from = (x - middle[0]).hypot(y - middle[1]);
            1.0 - ramp(0.15, 0.48, from / away[0].hypot(away[1]).max(1.0))
        });
        ramp(0.18, 0.5, self.zoom()) * near
    }

    /// The notes on screen: the faintest come only as the camera gets closer, like the stars of
    /// a planetarium. How many are drawn does not grow with the project.
    fn look_up(&mut self, at: Instant) {
        let Some(galaxy) = self.galaxy.clone() else {
            self.seen = Rc::default();
            return;
        };
        let screen = self.screen();
        let camera = self.pilot.camera;
        let zoom = self.zoom();
        let presence = self.presence(&galaxy);
        let mut seen = Vec::with_capacity(self.seen.len() + 16);
        if presence > 0.01 {
            let limit = faintest(galaxy.notes.len(), zoom);
            // One type alone has the Sky for itself.
            let of_kind = self.kind.map(|kind| {
                let count = Kind::ALL.iter().position(|each| *each == kind);
                let count = count.map_or(0, |place| galaxy.by_kind[place]);
                (kind, faintest(count, zoom))
            });
            let reveal = self.reveal(at);
            let live = self.live();
            let [left, top] = camera.to_sky([-30.0, -30.0], screen);
            let [right, bottom] = camera.to_sky([screen[0] + 30.0, screen[1] + 30.0], screen);
            for (index, note) in galaxy.notes.iter().enumerate() {
                let [x, y] = note.at;
                if x < left || x > right || y < top || y > bottom {
                    continue;
                }
                let limit = match of_kind {
                    Some((kind, more)) if note.kind == kind => more.max(limit),
                    _ => limit,
                };
                let mut alpha = shown(note.rank, limit);
                if alpha < 1.0 && self.always(index, &live) {
                    alpha = 1.0;
                }
                if alpha <= 0.01 {
                    continue;
                }
                alpha *= self.dim(index, reveal) * presence;
                if alpha > 0.012 {
                    seen.push(Seen { note: index, alpha });
                }
            }
        }
        // What was not here a moment ago grows its Lines.
        let mut since = HashMap::with_capacity(seen.len());
        for one in &seen {
            let first = self.since.get(&one.note).copied().unwrap_or_else(|| {
                self.growing_until = Some(at + APPEARS + Duration::from_millis(60));
                at
            });
            since.insert(one.note, first);
        }
        self.since = since;
        self.crowd = (420.0 / seen.len().max(1) as f32).sqrt().clamp(0.62, 1.0);
        self.seen = Rc::new(seen);
    }

    /// Gives back to the renderer the memory of the pictures nobody has any more: each change of
    /// how much is charted makes new ones.
    fn let_go_of_pictures(&mut self, window: &mut Window) {
        let here = self.galaxy.as_ref();
        let other = self
            .travel
            .as_ref()
            .and_then(|travel| travel.other.as_ref());
        for galaxy in here.into_iter().chain(other.map(|(galaxy, _)| galaxy)) {
            for picture in [&galaxy.pictures.light, &galaxy.pictures.borders] {
                if !self.painted.iter().any(|known| Arc::ptr_eq(known, picture)) {
                    self.painted.push(picture.clone());
                }
            }
        }
        self.painted.retain(|picture| {
            let held = Arc::strong_count(picture) > 1;
            if !held {
                window.drop_image(picture.clone()).ok();
            }
            held
        });
    }

    /// How many pictures the renderer keeps for this screen.
    #[cfg(test)]
    pub(crate) fn pictures_kept(&self) -> usize {
        self.painted.len()
    }

    /// One frame of everything that moves. True while there is more to come.
    pub(crate) fn advance(&mut self, at: Instant) -> bool {
        let screen = self.screen();
        let landed = self.pilot.step(at, screen);
        if landed {
            self.land(at);
        }
        // Far enough from a note, the focus ends by itself.
        if let Some(focus) = &self.focus
            && focus.leaving.is_none()
            && self.pilot.flight.is_none()
            && self.pilot.camera.k < focus.k * 0.42
        {
            self.leave_note(at, false);
        }
        if let Some(focus) = &self.focus
            && focus
                .leaving
                .is_some_and(|since| fade(since, CONCEAL, at) >= 1.0)
        {
            self.focus = None;
        }
        self.veil.take_if(|since| fade(*since, VEIL, at) >= 1.0);
        self.dawn.take_if(|since| fade(*since, DAWN, at) >= 1.0);
        self.growing_until.take_if(|until| *until <= at);
        self.look_up(at);
        self.pilot.moving()
            || self.travel.is_some()
            || self.veil.is_some()
            || self.dawn.is_some()
            || self.growing_until.is_some()
            || self.chip.is_some()
            || self.hover_since.is_some_and(|since| {
                at.saturating_duration_since(since) < HOVER_LINES.max(STAR_LINE)
            })
            || self
                .star_since
                .is_some_and(|since| at.saturating_duration_since(since) < STAR_LINE)
            || self.focus.as_ref().is_some_and(|focus| {
                let stars = focus.figure.dots.len() as f32 * STAR_AFTER + STAR_TAKES;
                let lit = focus.stars_at + Duration::from_millis(stars as u64 + 40);
                focus.leaving.is_some() || at < lit.max(focus.since + REVEAL)
            })
            || self.reading.as_ref().is_some_and(|reading| {
                let marks = reading.notes.len() as f32 * MARK_AFTER + 600.0;
                at < reading.since + Duration::from_millis(marks as u64)
            })
    }

    /// Something is alive on screen, so it needs a soft tick (`4.6.4`).
    pub(crate) fn beats(&self) -> bool {
        !self.live().is_empty() || self.reader().is_some_and(Reader::running)
    }
}

/// The faintest place by light that shows at this distance: the whole Sky shows some three
/// hundred, and twice as close shows four times as many.
fn faintest(count: usize, zoom: f32) -> f32 {
    (340.0 / count.max(1) as f32 * zoom * zoom).min(1.2)
}

/// How much of a note of this place shows under that limit: the last ones come in slowly.
fn shown(rank: f32, limit: f32) -> f32 {
    let sure = limit * 0.72;
    if rank < sure {
        1.0
    } else if rank > limit {
        0.0
    } else {
        1.0 - (rank - sure) / (limit * 0.28)
    }
}

/// The size of a note on the screen.
fn radius(note: &chart::Note, zoom: f32) -> f32 {
    let hub = if note.kind == Kind::Hub { 1.3 } else { 1.0 };
    (0.85 + 2.2 * note.light) * zoom.sqrt().clamp(1.0, 2.6) * hub
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
