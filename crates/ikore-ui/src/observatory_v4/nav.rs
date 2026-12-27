//! Reading the Sky and going around it: the trips of the camera, the note that opens and the very
//! place it goes back to, what an execution read, the search, the other branch, the other
//! project, and the ways to and from the other screens (`N188`, `N189`, `R13`–`R20`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Focusable as _, Pixels, Point, ScrollWheelEvent, Window, px};
use ikore_core::persistence_service::SkyReader;
use ikore_core::sky_survey::SkySurvey;

use super::backend::ObservatoryBackend;
use super::chart::{Figure, Galaxy, Kind, Reader, RegionId, readers};
use super::flight::{Camera, Pace};
use super::land::{Backdrop, DETAIL, Land, Pictures, Plan, groups};
use super::{
    BEAT_TICK, Chip, Drag, Focus, Found, Hover, ObservatoryV4, PanelTab, Reading, Travel, Visit,
    Wanted, radius,
};
use crate::app_model::{AppModel, AppView};
use crate::motion;
use crate::pipelines_v4::world::Point2;
use crate::pulsations_v4::history::{DAY, Ms};
use crate::session::HeaderNoticeKind;
use crate::shell_commands::UiCommand;
use crate::sky::VaultSection;
use crate::text_input::NativeTextInput;

/// How far back the reads of the agents go.
const REACH: Ms = 14 * DAY;
/// How old what is on screen may get, with an agent at work and without.
const STALE_LIVE: Duration = Duration::from_secs(4);
const STALE_QUIET: Duration = Duration::from_secs(45);
/// The same for how the projects of the list stand.
const STALE_LIST: Duration = Duration::from_secs(60);
/// What another screen asked for is no longer waited for after this.
const WANTED_FOR: Duration = Duration::from_secs(12);
/// How long the name of the agent flies to the way back (`R20`).
pub(crate) const CHIP: Duration = Duration::from_millis(860);
const DRAG_THRESHOLD: f32 = 4.0;
/// Notes and regions the search lists.
const FOUND_NOTES: usize = 7;
const FOUND_REGIONS: usize = 3;
/// Galaxies kept to travel to without waiting.
const KNOWN: usize = 6;

/// Where the places of a project are kept for the developer (`N182`).
fn plan_key(project: &str) -> String {
    format!("ui.observatory.sky:{project}")
}

/// How a question to the Companion about a note begins: what it is, where it is and what it
/// needs, so the answer is about it.
pub(crate) fn about_note(project: &str, note: &super::chart::Note) -> String {
    let mut about = format!(
        "About the note \"{}\" of {project} (observatory/{})",
        note.title, note.path
    );
    if note.needs() > 0 {
        let stars = super::charge::counted(note.needs(), "Star", "Stars");
        about.push_str(&format!(", with {stars} to repair"));
    }
    about.push_str(":\n\n");
    about
}

/// Since when the reads of the agents count.
fn reach() -> String {
    let since = chrono::Utc::now() - chrono::Duration::milliseconds(REACH);
    since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Everything a reading becomes, made away from the thread that draws.
pub(crate) struct Charted {
    pub(crate) galaxy: Arc<Galaxy>,
    pub(crate) readers: Vec<Reader>,
    /// The places changed: they are kept again.
    pub(crate) plan: Option<String>,
    pub(crate) indexing: bool,
}

/// The Sky of a survey. `before` is the one on screen: what did not change is not made again.
pub(crate) fn chart(
    name: &str,
    survey: SkySurvey,
    sessions: Vec<SkyReader>,
    kept: Option<&str>,
    before: Option<&Galaxy>,
) -> Charted {
    let readers = readers(sessions);
    let mut reads: HashMap<String, f32> = HashMap::new();
    for mark in readers.iter().flat_map(|reader| &reader.marks) {
        *reads.entry(mark.note.clone()).or_default() += 1.0;
    }
    let named: Vec<&str> = survey
        .notes
        .iter()
        .filter_map(|note| note.region.as_deref())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let indexing = survey.indexing;
    let (land, pictures, plan) = shape(name, &survey, &named, kept, before);
    Charted {
        galaxy: Arc::new(Galaxy::chart(name, survey, &reads, land, pictures)),
        readers,
        plan,
        indexing,
    }
}

fn shape(
    name: &str,
    survey: &SkySurvey,
    named: &[&str],
    kept: Option<&str>,
    before: Option<&Galaxy>,
) -> (Arc<Land>, Pictures, Option<String>) {
    let mut named = named.to_vec();
    named.sort_unstable();
    let groups = groups(&survey.folders, &named, name);
    let known = before
        .map(|before| before.land.plan.clone())
        .or_else(|| Plan::from_text(kept?));
    let plan = known
        .as_ref()
        .map_or_else(|| Plan::new(&groups), |known| known.following(&groups));
    if let Some(before) = before
        && before.land.plan == plan
        && before.land.same_light(&groups)
    {
        return (before.land.clone(), before.pictures.clone(), None);
    }
    let text = plan.to_text();
    let changed = kept != Some(text.as_str());
    let land = Land::new(&groups, plan);
    let pictures = Pictures::new(&land, DETAIL);
    (Arc::new(land), pictures, changed.then_some(text))
}

// ------------------------------------------------------------------ the camera and what is open

impl ObservatoryV4 {
    /// The camera got where it was going.
    pub(super) fn land(&mut self, _at: Instant) {
        if self.travel.as_ref().is_some_and(|travel| travel.crossed) {
            self.travel = None;
        }
        self.still = false;
    }

    pub(crate) fn goal(&self) -> Camera {
        self.pilot.goal()
    }

    /// Opens a note: the camera goes to it, the rest fades and its Stars light up (`N192`).
    pub(crate) fn open(&mut self, note: usize, at: Instant) {
        let Some(galaxy) = self.galaxy.clone().filter(|_| self.travel.is_none()) else {
            return;
        };
        let Some(known) = galaxy.notes.get(note) else {
            return;
        };
        if self.open_note() == Some(note) {
            return;
        }
        let hop = self.open_note().is_some();
        if !hop {
            self.back = Some(self.goal());
        }
        let figure = Rc::new(Figure::of(known));
        let [width, height] = self.screen();
        let k = (width.min(height) * 0.36 / figure.reach).clamp(1.2, super::flight::CLOSEST);
        let screen = self.screen();
        let pace = if hop { Pace::HOP } else { Pace::FOCUS };
        self.pilot.fly(Camera { at: known.at, k }, screen, pace, at);
        let flight = self
            .pilot
            .flight
            .map_or(Duration::ZERO, |flight| flight.length);
        self.focus = Some(Focus {
            note,
            figure,
            tied: known.ties.iter().map(|tie| tie.note).collect(),
            k,
            // From one note to another, the Sky is already dark.
            since: if hop {
                at.checked_sub(super::REVEAL).unwrap_or(at)
            } else {
                at
            },
            stars_at: at + flight.mul_f32(0.62),
            leaving: None,
        });
        self.star = None;
        self.hover = None;
        self.pointed = None;
        self.panel_tab = PanelTab::Note;
        self.said = None;
    }

    /// Closes the note. `back` takes the camera to the very place it was.
    pub(super) fn leave_note(&mut self, at: Instant, back: bool) {
        let Some(focus) = self.focus.as_mut().filter(|focus| focus.leaving.is_none()) else {
            return;
        };
        focus.leaving = Some(at);
        self.star = None;
        self.hover = None;
        self.panel_tab = PanelTab::Sky;
        self.said = None;
        let place = self.back.take();
        if back && let Some(place) = place {
            let screen = self.screen();
            self.pilot.fly(place, screen, Pace::BACK, at);
        }
    }

    pub(crate) fn choose_star(&mut self, star: Option<usize>, at: Instant) {
        self.star = star;
        self.star_since = star.map(|_| at);
        self.panel_tab = if star.is_some() {
            PanelTab::Star
        } else {
            PanelTab::Note
        };
        self.said = None;
    }

    fn see(
        &mut self,
        [left, top, right, bottom]: [f32; 4],
        room: Point2,
        most: f32,
        pace: Pace,
        at: Instant,
    ) {
        let screen = self.screen();
        let (width, height) = ((right - left).max(1.0), (bottom - top).max(1.0));
        let k = (screen[0] / (width * room[0]))
            .min(screen[1] / (height * room[1]))
            .clamp(self.whole_scale(), most);
        let to = Camera {
            at: [(left + right) * 0.5, (top + bottom) * 0.5],
            k,
        };
        self.pilot.fly(to, screen, pace, at);
    }

    pub(crate) fn go_to_region(&mut self, region: RegionId, at: Instant) {
        let Some(galaxy) = self.galaxy.clone().filter(|_| self.travel.is_none()) else {
            return;
        };
        let bounds = match region {
            RegionId::Top(top) => galaxy.land.tops[top].bounds,
            RegionId::Leaf(leaf) => galaxy.land.leaves[leaf].bounds,
        };
        self.leave_note(at, false);
        self.see(bounds, [1.15, 1.15], 6.0, Pace::REGION, at);
        self.hover = None;
    }

    pub(crate) fn see_whole(&mut self, at: Instant) {
        let Some(galaxy) = self.galaxy.clone().filter(|_| self.travel.is_none()) else {
            return;
        };
        self.leave_note(at, false);
        let screen = self.screen();
        let to = Camera::whole(galaxy.land.size, screen);
        self.pilot.fly(to, screen, Pace::WHOLE, at);
    }

    pub(crate) fn zoom_by(&mut self, factor: f32, anchor: Option<Point2>) {
        if self.travel.is_some() || self.galaxy.is_none() {
            return;
        }
        let screen = self.screen();
        let anchor = anchor.unwrap_or([screen[0] * 0.5, screen[1] * 0.5]);
        let least = self.whole_scale() * 0.55;
        self.pilot.zoom(factor, anchor, screen, least);
        self.still = false;
    }

    /// Lights what an execution read, and shows all of it (`R17`).
    pub(crate) fn read_with(&mut self, reader: &str, at: Instant) {
        let (Some(galaxy), Some(known)) = (
            self.galaxy.clone(),
            self.readers.iter().find(|known| known.id == reader),
        ) else {
            return;
        };
        let notes: Vec<usize> = known
            .marks
            .iter()
            .filter_map(|mark| galaxy.find(&mark.note))
            .collect();
        self.focus = None;
        self.back = None;
        self.star = None;
        self.kind = None;
        self.panel_tab = PanelTab::Sky;
        self.said = None;
        if !notes.is_empty() {
            let bounds = notes.iter().fold(
                [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
                |[left, top, right, bottom], note| {
                    let [x, y] = galaxy.notes[*note].at;
                    [left.min(x), top.min(y), right.max(x), bottom.max(y)]
                },
            );
            let [left, top, right, bottom] = bounds;
            // One note, or some very close, are seen with what is around them.
            let (wide, tall) = (
                (160.0 - (right - left)).max(0.0),
                (120.0 - (bottom - top)).max(0.0),
            );
            let bounds = [
                left - wide * 0.5,
                top - tall * 0.5,
                right + wide * 0.5,
                bottom + tall * 0.5,
            ];
            self.see(bounds, [1.5, 1.6], 3.2, Pace::READING, at);
        }
        let flight = self
            .pilot
            .flight
            .map_or(Duration::ZERO, |flight| flight.length);
        self.reading = Some(Reading {
            reader: reader.to_owned(),
            set: notes.iter().copied().collect(),
            notes,
            since: at + flight.mul_f32(0.55),
        });
    }

    /// A new reading of the same execution: what was lit stays, and what is new lights up.
    pub(crate) fn read_again(&mut self) {
        let (Some(reading), Some(galaxy)) = (&mut self.reading, &self.galaxy) else {
            return;
        };
        let Some(reader) = self.readers.iter().find(|known| known.id == reading.reader) else {
            // It left the last two weeks, or its record was taken away.
            self.reading = None;
            return;
        };
        let notes: Vec<usize> = reader
            .marks
            .iter()
            .filter_map(|mark| galaxy.find(&mark.note))
            .collect();
        reading.set = notes.iter().copied().collect();
        reading.notes = notes;
    }

    /// The first camera of a Sky, or the same view after the stage changed its size.
    fn fit(&mut self) {
        let screen = self.screen();
        if screen[0] < 2.0 || self.fitted == screen {
            return;
        }
        let Some(galaxy) = &self.galaxy else {
            return;
        };
        let size = galaxy.land.size;
        if self.fitted[0] < 2.0 {
            self.pilot.hold(Camera::whole(size, screen));
        } else if self.pilot.flight.is_some() || self.travel.is_some() {
            // Its goal was worked out for the old size: it is put right when it gets there.
            return;
        } else {
            let scale = Camera::fit(size, screen) / Camera::fit(size, self.fitted);
            let camera = self.pilot.camera;
            self.pilot.hold(Camera {
                k: camera.k * scale,
                ..camera
            });
            if let Some(focus) = &mut self.focus {
                focus.k *= scale;
            }
            if let Some(back) = &mut self.back {
                back.k *= scale;
            }
        }
        self.fitted = screen;
        self.still = false;
    }

    /// Puts another galaxy on screen, keeping what is open when it is the same Sky.
    pub(super) fn show(&mut self, galaxy: Arc<Galaxy>) {
        let before = self
            .galaxy
            .take()
            .filter(|before| before.project == galaxy.project && before.branch == galaxy.branch);
        if let Some(before) = before {
            let id = |note: usize| galaxy.find(&before.notes.get(note)?.id);
            // The places of the notes in the reading may be others.
            let since = std::mem::take(&mut self.since);
            let since = since
                .into_iter()
                .filter_map(|(note, at)| Some((id(note)?, at)))
                .collect();
            let opened = self.focus.as_ref().map(|focus| focus.note);
            let focus = self.focus.take().and_then(|focus| {
                let note = id(focus.note)?;
                let known = &galaxy.notes[note];
                Some(Focus {
                    note,
                    figure: Rc::new(Figure::of(known)),
                    tied: known.ties.iter().map(|tie| tie.note).collect(),
                    ..focus
                })
            });
            let star = self.star.and_then(|star| {
                let id = &before.notes.get(opened?)?.stars.get(star)?.id;
                let note = &galaxy.notes[focus.as_ref()?.note];
                note.stars.iter().position(|known| known.id == *id)
            });
            self.since = since;
            if focus.is_none() && self.panel_tab != PanelTab::Sky {
                self.panel_tab = PanelTab::Sky;
            }
            if star.is_none() && self.panel_tab == PanelTab::Star {
                self.panel_tab = PanelTab::Note;
            }
            self.focus = focus;
            self.star = star;
        } else {
            self.focus = None;
            self.back = None;
            self.star = None;
            self.reading = None;
            self.kind = None;
            self.since.clear();
            self.panel_tab = PanelTab::Sky;
            // The same note says something else on another branch.
            self.record = None;
            self.code = None;
        }
        // Where the notes and the names were is of the Sky that left.
        self.seen = Rc::default();
        self.labels.borrow_mut().clear();
        self.hover = None;
        self.pointed = None;
        self.galaxy = Some(galaxy);
        self.read_again();
        self.find_again();
        self.still = false;
    }

    // -------------------------------------------------------------- the search

    /// What the words find: the regions first, then the notes that matter most.
    fn find_again(&mut self) {
        let query = self.search.query.trim().to_lowercase();
        self.search.results.clear();
        self.search.hits = Rc::default();
        let Some(galaxy) = self.galaxy.as_ref().filter(|_| !query.is_empty()) else {
            return;
        };
        let land = &galaxy.land;
        let named = |region: &super::land::Region| {
            region.path.to_lowercase().contains(&query)
                || region.name.to_lowercase().contains(&query)
        };
        let tops = (0..land.tops.len())
            .filter(|top| named(&land.tops[*top]))
            .map(|top| Found::Region(RegionId::Top(top)));
        // A region alone in another is the same place.
        let leaves = (0..land.leaves.len())
            .filter(|leaf| {
                let region = &land.leaves[*leaf];
                region.name.to_lowercase().contains(&query)
                    && region.path != land.tops[region.top].path
            })
            .map(|leaf| Found::Region(RegionId::Leaf(leaf)));
        self.search.results = tops.chain(leaves).take(FOUND_REGIONS).collect();
        let mut hits: Vec<usize> = (0..galaxy.notes.len())
            .filter(|note| galaxy.notes[*note].title.to_lowercase().contains(&query))
            .collect();
        self.search.hits = Rc::new(hits.iter().copied().collect());
        hits.sort_by(|a, b| {
            let (a, b) = (&galaxy.notes[*a], &galaxy.notes[*b]);
            let begins = |title: &str| title.to_lowercase().starts_with(&query);
            begins(&b.title)
                .cmp(&begins(&a.title))
                .then(b.light.total_cmp(&a.light))
                .then(a.title.cmp(&b.title))
        });
        self.search
            .results
            .extend(hits.into_iter().take(FOUND_NOTES).map(Found::Note));
        self.search.pick = self
            .search
            .pick
            .min(self.search.results.len().saturating_sub(1));
    }

    pub(crate) fn look_for(&mut self, words: &str) {
        self.search.query = words.to_owned();
        self.search.pick = 0;
        self.search.open = !words.trim().is_empty();
        self.find_again();
    }

    // -------------------------------------------------------------- the pointer

    /// What is under a point of the stage. The Stars win over the notes, and these over names.
    pub(crate) fn hit(&self, at: Point2) -> Option<Hover> {
        let galaxy = self.galaxy.as_ref().filter(|_| self.travel.is_none())?;
        let screen = self.screen();
        let camera = self.pilot.camera;
        let far = |place: Point2| {
            let [x, y] = camera.to_screen(place, screen);
            (x - at[0]).hypot(y - at[1])
        };
        let open = self.focus.as_ref().filter(|focus| focus.leaving.is_none());
        if let Some(focus) = open {
            let middle = galaxy.notes[focus.note].at;
            let star = focus
                .figure
                .dots
                .iter()
                .map(|dot| far([middle[0] + dot.from[0], middle[1] + dot.from[1]]))
                .enumerate()
                .filter(|(_, far)| *far < 12.0)
                .min_by(|(_, a), (_, b)| a.total_cmp(b));
            if let Some((star, _)) = star {
                return Some(Hover::Star(star));
            }
        }
        let zoom = self.zoom();
        let note = self
            .seen
            .iter()
            .filter(|seen| match open {
                Some(focus) => seen.note == focus.note || focus.tied.contains(&seen.note),
                None => seen.alpha >= 0.2,
            })
            .map(|seen| {
                let note = &galaxy.notes[seen.note];
                (
                    seen.note,
                    far(note.at) - radius(note, zoom) * self.crowd * 0.6,
                )
            })
            .filter(|(_, far)| *far < 13.0)
            .min_by(|(_, a), (_, b)| a.total_cmp(b));
        if let Some((note, _)) = note {
            return Some(Hover::Note(note));
        }
        self.labels
            .borrow()
            .iter()
            .find(|label| {
                let [left, top, right, bottom] = label.area;
                at[0] >= left && at[0] <= right && at[1] >= top && at[1] <= bottom
            })
            .map(|label| label.names)
    }

    fn take_hover(&mut self, hover: Option<Hover>, at: Instant) -> bool {
        if self.hover == hover {
            return false;
        }
        self.hover = hover;
        self.hover_since = hover.map(|_| at);
        true
    }

    /// Nothing of a Sky that is not on screen any more stays open.
    fn show_nothing(&mut self) {
        self.seen = Rc::default();
        self.labels.borrow_mut().clear();
        self.since.clear();
        self.hover = None;
        self.pilot.still();
    }

    /// Lands everything that is on its way, at once.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn settle(&mut self) {
        let long_ago = Duration::from_secs(60);
        if let Some(flight) = self.pilot.flight.take() {
            self.pilot.hold(flight.goal());
            self.land(Instant::now());
        }
        let past = |at: Instant| at.checked_sub(long_ago).unwrap_or(at);
        if let Some(focus) = &mut self.focus {
            focus.since = past(focus.since);
            focus.stars_at = past(focus.stars_at);
        }
        if let Some(reading) = &mut self.reading {
            reading.since = past(reading.since);
        }
        if self
            .focus
            .as_ref()
            .is_some_and(|focus| focus.leaving.is_some())
        {
            self.focus = None;
        }
        for since in self.since.values_mut() {
            *since = past(*since);
        }
        self.hover_since = self.hover_since.map(past);
        self.star_since = self.star_since.map(past);
        self.growing_until = None;
        self.veil = None;
        self.dawn = None;
        self.chip = None;
    }
}

// ------------------------------------------------------------------ the app

impl AppModel {
    pub(crate) fn observatory_backend(&self) -> Option<Arc<dyn ObservatoryBackend>> {
        self.observatory_v4.backend.clone()
    }

    /// The files and the links of the workspace are in front of the Sky, until the Workspace has
    /// them (`4D4`).
    pub(crate) fn sees_vault_files(&self) -> bool {
        self.sky.vault_section == VaultSection::FilesAndGraph
    }

    /// The screen came to the front.
    pub(crate) fn open_observatory_screen(&mut self, cx: &mut Context<Self>) {
        self.ensure_sky_search(cx);
        self.own_observatory(cx);
        // Who comes by another way has no block to go back to.
        self.observatory_v4.visit = None;
        self.observatory_v4.chip = None;
        if self.sees_vault_files() {
            return;
        }
        self.refresh_observatory(cx);
        self.read_charge(cx);
        self.refresh_sky_overview(cx);
    }

    /// Another project is open: the camera leaves for its galaxy (`R18`), and every project keeps
    /// the place it was seen from (`UF8`).
    pub(crate) fn own_observatory(&mut self, cx: &mut Context<Self>) {
        let project = self.open_project_id(cx);
        if self.observatory_v4.project_id == project {
            return;
        }
        let on_screen = self.active_view() == AppView::Vault;
        #[cfg(any(test, feature = "visual-qa"))]
        let demo = project
            .as_deref()
            .and_then(|project| self.observatory_v4.demo.as_ref()?.galaxy(project, None));
        #[cfg(not(any(test, feature = "visual-qa")))]
        let demo: Option<Arc<Galaxy>> = None;
        let at = Instant::now();
        let state = &mut self.observatory_v4;
        let before = std::mem::replace(&mut state.project_id, project.clone());
        // Until a travel crosses, the galaxy on screen is still the one that was left before.
        let own = state
            .galaxy
            .clone()
            .filter(|galaxy| before.as_ref() == Some(&galaxy.project));
        if let (Some(before), Some(galaxy)) = (before, own) {
            let place = state.back.take().unwrap_or_else(|| state.goal());
            state.places.insert(before.clone(), place);
            if state.branch.is_none() {
                state.known.insert(before, galaxy);
            }
        }
        state.focus = None;
        state.back = None;
        state.star = None;
        state.reading = None;
        state.kind = None;
        state.hover = None;
        state.pointed = None;
        state.said = None;
        state.asking = false;
        state.aside = false;
        state.visit = None;
        state.record = None;
        state.code = None;
        state.branch = None;
        state.readers = Rc::default();
        #[cfg(any(test, feature = "visual-qa"))]
        {
            state.loaded = state.demo.is_some();
        }
        #[cfg(not(any(test, feature = "visual-qa")))]
        {
            state.loaded = false;
        }
        state.error = None;
        state.load_task = None;
        state.readers_task = None;
        state.late = false;
        state.loaded_at = None;
        state.panel_tab = PanelTab::Sky;
        state.charge = Default::default();
        #[cfg(any(test, feature = "visual-qa"))]
        if let (Some(demo), Some(project)) = (&state.demo, &project) {
            state.readers = Rc::new(demo.readers(project, state.now()));
        }
        let Some(project) = project else {
            state.galaxy = None;
            state.travel = None;
            return;
        };
        let ready = demo.or_else(|| state.known.get(&project).cloned());
        if !on_screen || state.galaxy.is_none() || state.screen()[0] < 2.0 {
            state.travel = None;
            state.galaxy = None;
            if let Some(galaxy) = ready {
                self.arrive_at(galaxy, at);
            }
            return;
        }
        // The Sky that is left goes away at once; where to depends on what is read.
        let screen = state.screen();
        if let Some(galaxy) = &state.galaxy {
            let whole = Camera::whole(galaxy.land.size, screen);
            state.travel = Some(Travel {
                to: project,
                other: None,
                crossed: false,
            });
            let out = Camera {
                k: whole.k * 0.5,
                ..whole
            };
            state.pilot.fly(out, screen, Pace::WHOLE, at);
        }
        if let Some(galaxy) = ready {
            self.arrive_at(galaxy, at);
        }
        self.read_charge(cx);
    }

    /// The galaxy of the open project is known: the camera goes to it, or it comes out of the
    /// dark when there was none before.
    fn arrive_at(&mut self, galaxy: Arc<Galaxy>, at: Instant) {
        let order = |project: &str| {
            self.projects_sidebar
                .projects
                .iter()
                .position(|entry| entry.project.id == project)
                .unwrap_or_default()
        };
        let from = self
            .observatory_v4
            .galaxy
            .as_ref()
            .map(|galaxy| order(&galaxy.project));
        let to = order(&galaxy.project);
        let state = &mut self.observatory_v4;
        let screen = state.screen();
        let place = state
            .places
            .get(&galaxy.project)
            .copied()
            .unwrap_or_else(|| Camera::whole(galaxy.land.size, screen));
        let going = state
            .travel
            .as_ref()
            .is_some_and(|travel| travel.to == galaxy.project);
        let (true, Some(leaving), Some(from)) = (going, &state.galaxy, from) else {
            let placed = state.places.contains_key(&galaxy.project) && screen[0] > 2.0;
            state.travel = None;
            state.show(galaxy);
            state.fitted = if placed { screen } else { [0.0, 0.0] };
            state.pilot.hold(place);
            state.dawn = Some(at);
            return;
        };
        // Down the list is to the right, as the prototype has it.
        let side = if to >= from { 1.0 } else { -1.0 };
        let (here, there) = (leaving.land.size, galaxy.land.size);
        let away = [
            side * (here[0] + there[0]) * 0.92,
            -side * (here[1] + there[1]) * 0.3,
        ];
        let target = Camera {
            at: [place.at[0] + away[0], place.at[1] + away[1]],
            k: place.k,
        };
        if motion::reduced_motion() {
            state.travel = None;
            state.show(galaxy);
            state.pilot.hold(place);
            state.dawn = Some(at);
            return;
        }
        state.travel = Some(Travel {
            to: galaxy.project.clone(),
            other: Some((galaxy, away)),
            crossed: false,
        });
        state.pilot.fly(target, screen, Pace::TRAVEL, at);
    }

    /// Halfway between two galaxies, the one ahead becomes the one on screen.
    fn cross_over(&mut self) {
        let state = &mut self.observatory_v4;
        let Some(travel) = state.travel.as_mut().filter(|travel| !travel.crossed) else {
            return;
        };
        let (Some((_, away)), Some(galaxy)) = (&travel.other, &state.galaxy) else {
            return;
        };
        let away = *away;
        let middle = galaxy.land.size.map(|side| side * 0.5);
        let [x, y] = state.pilot.camera.at;
        // How much of the way was made, along the line between the two.
        let length = away[0].hypot(away[1]).max(1.0);
        let made = ((x - middle[0]) * away[0] + (y - middle[1]) * away[1]) / (length * length);
        // A camera left far out of its galaxy may land before half of the way.
        if made < 0.5 && state.pilot.flight.is_some() {
            return;
        }
        let Some((ahead, _)) = travel.other.take() else {
            return;
        };
        travel.crossed = true;
        let behind = state.galaxy.clone();
        let travel = state.travel.take();
        state.show(ahead);
        state.pilot.shift([-away[0], -away[1]]);
        // A slow frame may cross and land at once: then there is nothing left of the way.
        state.travel = travel
            .filter(|_| state.pilot.flight.is_some())
            .map(|travel| Travel {
                other: behind.map(|behind| (behind, [-away[0], -away[1]])),
                ..travel
            });
    }

    /// Reads the Sky and what the agents read of it again, off the thread that draws.
    pub(crate) fn refresh_observatory(&mut self, cx: &mut Context<Self>) {
        self.own_observatory(cx);
        let name = self.observatory_project_name(cx);
        let state = &mut self.observatory_v4;
        #[cfg(any(test, feature = "visual-qa"))]
        if state.demo.is_some() {
            return;
        }
        let (Some(project), Some(backend)) = (state.project_id.clone(), state.backend.clone())
        else {
            state.loaded = true;
            return;
        };
        if state.load_task.is_some() {
            state.load_again = true;
            return;
        }
        let branch = state.branch.clone();
        let before = state
            .galaxy
            .clone()
            .filter(|galaxy| galaxy.project == project)
            .or_else(|| state.known.get(&project).cloned());
        let kept = self.read_ui_preference(&plan_key(&project));
        let since = reach();
        let asked = (project.clone(), branch.clone());
        self.observatory_v4.load_task = Some(cx.spawn(async move |this, cx| {
            let survey = backend.survey(project.clone(), branch).await;
            // What nobody recorded is not a failure of the Sky: what was known of it stays.
            let sessions = backend.reading(project, since).await.ok();
            let known = sessions.is_some();
            let sessions = sessions.unwrap_or_default();
            let charted = match survey {
                Ok(survey) => Ok(cx
                    .background_executor()
                    .spawn(async move {
                        chart(&name, survey, sessions, kept.as_deref(), before.as_deref())
                    })
                    .await),
                Err(error) => Err(error),
            };
            this.update(cx, |model, cx| {
                let state = &mut model.observatory_v4;
                state.load_task = None;
                state.loaded_at = Some(Instant::now());
                let current = (state.project_id.clone(), state.branch.clone())
                    == (Some(asked.0.clone()), asked.1);
                if current {
                    match charted {
                        Ok(charted) => {
                            model.take_sky(charted, known);
                            model.read_open_note(true, cx);
                            model.read_open_star(cx);
                        }
                        Err(error) => {
                            let state = &mut model.observatory_v4;
                            state.error = Some(error);
                            state.loaded = true;
                            // There is nowhere to go to, and what is on screen was left.
                            if state
                                .travel
                                .take_if(|travel| travel.other.is_none())
                                .is_some()
                            {
                                state.galaxy = None;
                                state.show_nothing();
                            }
                        }
                    }
                }
                if std::mem::take(&mut model.observatory_v4.load_again) || !current {
                    model.refresh_observatory(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads how the projects of the list stand, off the thread that draws: when the list is not
    /// the one that was asked about, and now and then.
    fn read_sky_standings(&mut self, at: Instant, cx: &mut Context<Self>) {
        let sidebar = &self.projects_sidebar;
        let state = &mut self.observatory_v4;
        if !sidebar.open || state.standings_task.is_some() {
            return;
        }
        let asked: Vec<(String, Vec<String>)> = sidebar
            .projects
            .iter()
            .map(|entry| {
                let id = entry.project.id.clone();
                let others = sidebar.branches_by_project.get(&id).into_iter().flatten();
                let others = others
                    .filter(|branch| !branch.active)
                    .map(|branch| branch.name.clone())
                    .collect();
                (id, others)
            })
            .collect();
        let recent = state
            .standings_at
            .is_some_and(|read| at.saturating_duration_since(read) < STALE_LIST);
        #[cfg(any(test, feature = "visual-qa"))]
        let in_demo = state.demo.is_some();
        #[cfg(not(any(test, feature = "visual-qa")))]
        let in_demo = false;
        if asked == state.standings_of && (recent || in_demo) {
            return;
        }
        state.standings_at = Some(at);
        state.standings_of = asked.clone();
        #[cfg(any(test, feature = "visual-qa"))]
        if let Some(demo) = &state.demo {
            state.standings = asked
                .into_iter()
                .filter_map(|(id, branches)| {
                    let standing = demo.standing(&id, &branches)?;
                    Some((id, standing))
                })
                .collect();
            return;
        }
        let Some(backend) = state.backend.clone() else {
            return;
        };
        let known = state.standings.clone();
        state.standings_task = Some(cx.spawn(async move |this, cx| {
            let mut standings = HashMap::new();
            for (id, branches) in asked {
                let before = known.get(&id).cloned();
                // A project whose folder is gone says nothing, and the others are still read.
                if let Ok(standing) = backend.standing(id.clone(), branches, before).await {
                    standings.insert(id, standing);
                }
            }
            this.update(cx, |model, cx| {
                let state = &mut model.observatory_v4;
                state.standings_task = None;
                if state.standings != standings {
                    state.standings = standings;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The words of the Observatory for a project of the list, or for one of its branches. The
    /// other screens have their own.
    pub(crate) fn sky_words_of_list(&self, project: &str, branch: Option<&str>) -> Option<String> {
        if self.active_view() != AppView::Vault {
            return None;
        }
        match branch {
            Some(branch) => self.observatory_v4.branch_words(project, branch),
            None => self.observatory_v4.charted_of(project),
        }
    }

    /// Reads what the agents read again. The notes are not: the app is told when they change.
    fn refresh_sky_readers(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        #[cfg(any(test, feature = "visual-qa"))]
        if state.demo.is_some() {
            return;
        }
        if state.readers_task.is_some() {
            return;
        }
        let (Some(project), Some(backend)) = (state.project_id.clone(), state.backend.clone())
        else {
            return;
        };
        let read = backend.reading(project.clone(), reach());
        state.readers_task = Some(cx.spawn(async move |this, cx| {
            let sessions = read.await;
            this.update(cx, |model, cx| {
                let state = &mut model.observatory_v4;
                state.readers_task = None;
                state.loaded_at = Some(Instant::now());
                if state.project_id.as_deref() != Some(project.as_str()) {
                    return;
                }
                if let Ok(sessions) = sessions {
                    let known = readers(sessions);
                    if *state.readers != known {
                        state.readers = Rc::new(known);
                        state.read_again();
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn observatory_project_name(&self, cx: &gpui::App) -> String {
        let project = self.open_project_id(cx);
        self.projects_sidebar
            .projects
            .iter()
            .find(|entry| Some(&entry.project.id) == project.as_ref())
            .map(|entry| entry.project.name.clone())
            .or_else(|| {
                let root = self.workspace.read(cx).root_path.clone()?;
                let name = std::path::Path::new(root.as_ref()).file_name()?;
                Some(name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "project".into())
    }

    /// Takes a Sky that was read. The same project keeps what is open and its place.
    /// `known` says whether what the agents read could be read too.
    pub(crate) fn take_sky(&mut self, charted: Charted, known: bool) {
        let at = Instant::now();
        let Charted {
            galaxy,
            readers,
            plan,
            indexing,
        } = charted;
        // The places are the ones of the project on its own branch: another one only looks.
        if let Some(plan) = plan.filter(|_| self.observatory_v4.branch.is_none()) {
            self.persist_ui_preference(&plan_key(&galaxy.project), &plan);
        }
        let state = &mut self.observatory_v4;
        state.loaded = true;
        state.indexing = indexing;
        state.error = None;
        if known {
            state.readers = Rc::new(readers);
        }
        if state.branch.is_none() {
            if state.known.len() >= KNOWN && !state.known.contains_key(&galaxy.project) {
                state.known.clear();
            }
            state.known.insert(galaxy.project.clone(), galaxy.clone());
        }
        let shown = state.galaxy.as_ref().map(|before| {
            (
                before.project == galaxy.project,
                before.branch == galaxy.branch,
            )
        });
        match shown {
            Some((true, same_branch)) => {
                state.show(galaxy);
                if !same_branch {
                    state.veil = Some(at);
                }
            }
            // On the way to it already: it is taken when the camera gets there.
            _ if state.travel.as_ref().is_some_and(|travel| {
                travel
                    .other
                    .as_ref()
                    .is_some_and(|(other, _)| other.project == galaxy.project)
            }) =>
            {
                state.late = true;
            }
            _ => self.arrive_at(galaxy, at),
        }
    }

    /// Every frame of the screen: the camera, what is being read now and what was asked for.
    pub(crate) fn advance_observatory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = Instant::now();
        self.ensure_sky_search(cx);
        self.own_observatory(cx);
        self.follow_inspected_branch(cx);
        self.observatory_v4.let_go_of_pictures(window);
        if self.observatory_v4.backdrop.is_none() && self.observatory_v4.backdrop_task.is_none() {
            let made = cx.background_executor().spawn(async { Backdrop::new() });
            self.observatory_v4.backdrop_task = Some(cx.spawn(async move |this, cx| {
                let backdrop = made.await;
                this.update(cx, |model, cx| {
                    model.observatory_v4.backdrop = Some(backdrop);
                    cx.notify();
                })
                .ok();
            }));
        }
        self.go_on_with_demo();
        self.observatory_v4.fit();
        self.cross_over();
        self.take_wanted(at, cx);
        let state = &mut self.observatory_v4;
        state
            .chip
            .take_if(|chip| at.saturating_duration_since(chip.since) >= CHIP);
        let more = state.advance(at);
        // The Sky moved under a still pointer: what was there is somewhere else now.
        if !state.pilot.moving() && !state.still && state.travel.is_none() {
            state.still = true;
            if state.over && state.drag.is_none() {
                let hover = state.hit(state.pointer);
                state.take_hover(hover, at);
            }
        } else if state.pilot.moving() {
            state.still = false;
        }
        let stale = if state.beats() {
            STALE_LIVE
        } else {
            STALE_QUIET
        };
        let old = state
            .loaded_at
            .is_some_and(|read| at.saturating_duration_since(read) >= stale);
        let quiet = state.load_task.is_none() && state.travel.is_none();
        if quiet && std::mem::take(&mut state.late) {
            self.refresh_observatory(cx);
        } else if quiet && old && !state.pilot.moving() {
            self.refresh_sky_readers(cx);
        }
        self.follow_charge(at, cx);
        self.read_sky_standings(at, cx);
        if more {
            window.request_animation_frame();
        } else {
            self.schedule_observatory_tick(cx);
        }
    }

    /// In the demonstration, the agent at work goes from one note to the next.
    fn go_on_with_demo(&mut self) {
        #[cfg(any(test, feature = "visual-qa"))]
        {
            let state = &mut self.observatory_v4;
            let now = state.now();
            if state.fixed_now.is_some() || state.branch.is_some() || state.travel.is_some() {
                return;
            }
            let (Some(demo), Some(project)) = (&mut state.demo, &state.project_id) else {
                return;
            };
            if demo.go_on(now) {
                state.readers = Rc::new(demo.readers(project, now));
                state.read_again();
            }
        }
    }

    fn schedule_observatory_tick(&mut self, cx: &mut Context<Self>) {
        if self.observatory_v4.tick_scheduled {
            return;
        }
        let beats = self.observatory_v4.beats() && !motion::reduced_motion();
        let wait = if beats {
            BEAT_TICK
        } else {
            Duration::from_secs(3)
        };
        self.observatory_v4.tick_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |model, cx| {
                model.observatory_v4.tick_scheduled = false;
                if model.active_view() == AppView::Vault {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The branch looked at in the top line or in the sidebar is the one of the Sky (`N187`).
    fn follow_inspected_branch(&mut self, cx: &mut Context<Self>) {
        let wanted = self.inspected_branch.clone();
        if self.observatory_v4.branch == wanted || self.observatory_v4.travel.is_some() {
            return;
        }
        let at = Instant::now();
        let project = self.observatory_v4.project_id.clone();
        let state = &mut self.observatory_v4;
        state.leave_note(at, true);
        state.reading = None;
        state.error = None;
        state.branch.clone_from(&wanted);
        state.load_task = None;
        // Coming back, the Sky of the project is known.
        #[cfg(any(test, feature = "visual-qa"))]
        let known = project.as_deref().and_then(|project| match &state.demo {
            Some(demo) => demo.galaxy(project, wanted.as_deref()),
            None if wanted.is_none() => state.known.get(project).cloned(),
            None => None,
        });
        #[cfg(not(any(test, feature = "visual-qa")))]
        let known = project
            .as_deref()
            .filter(|_| wanted.is_none())
            .and_then(|project| state.known.get(project).cloned());
        if let Some(galaxy) = known {
            state.focus = None;
            state.show(galaxy);
            state.veil = Some(at);
        }
        self.refresh_observatory(cx);
        cx.notify();
    }

    // -------------------------------------------------------------- what other screens ask

    /// Another screen asks for something of the Sky; it is shown when it is there.
    pub(crate) fn want_in_observatory(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        self.observatory_v4.wanted = Some((wanted, Instant::now()));
        if self.sees_vault_files() {
            self.select_vault_section(VaultSection::Sky, cx);
        }
    }

    fn take_wanted(&mut self, at: Instant, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        // The chip gets to its place before the Sky moves (`R20`).
        if state.travel.is_some() || state.chip.is_some() || state.fitted[0] < 2.0 {
            return;
        }
        if state.galaxy.is_none() && !state.loaded {
            return;
        }
        let Some((wanted, asked)) = state.wanted.take() else {
            return;
        };
        let found = match &wanted {
            Wanted::Reading(id) => {
                let known = state.readers.iter().any(|reader| reader.id == *id);
                if known {
                    let id = id.clone();
                    state.read_with(&id, at);
                }
                known
            }
            Wanted::Agent { pipeline, agent } => {
                let reader = state
                    .readers
                    .iter()
                    .find(|reader| {
                        reader.pipeline.as_ref() == Some(pipeline)
                            && (reader.agent_id == *agent
                                || reader.marks.iter().any(|mark| mark.agent == *agent))
                    })
                    .map(|reader| reader.id.clone());
                if let Some(id) = &reader {
                    state.read_with(id, at);
                }
                reader.is_some()
            }
        };
        let state = &mut self.observatory_v4;
        if found {
            return;
        }
        // It may have begun after what is known was read.
        #[cfg(any(test, feature = "visual-qa"))]
        let in_demo = state.demo.is_some();
        #[cfg(not(any(test, feature = "visual-qa")))]
        let in_demo = false;
        let fresh =
            in_demo || state.backend.is_none() || state.loaded_at.is_some_and(|read| read > asked);
        if !state.loaded || (!fresh && asked.elapsed() < WANTED_FOR) {
            state.wanted = Some((wanted, asked));
            if state.loaded && state.load_task.is_none() {
                self.refresh_sky_readers(cx);
            }
            return;
        }
        self.push_header_notice(
            HeaderNoticeKind::Notice,
            "No reading of the Sky was recorded for it.",
            cx,
        );
    }

    /// From the block of an agent: its name flies to the way back, and then what it read lights
    /// up (`R20`).
    pub(crate) fn arrive_in_observatory(
        &mut self,
        visit: Visit,
        from: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.want_in_observatory(
            Wanted::Agent {
                pipeline: visit.pipeline.clone(),
                agent: visit.agent_id.clone(),
            },
            cx,
        );
        let state = &mut self.observatory_v4;
        state.visit = Some(visit);
        state.chip = (!motion::reduced_motion()).then(|| Chip {
            from,
            since: Instant::now(),
        });
        cx.notify();
    }

    /// Back to the block the developer came from.
    pub(crate) fn leave_observatory_visit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(visit) = self.observatory_v4.visit.take() else {
            return;
        };
        self.observatory_v4.reading = None;
        self.dispatch_ui_command(
            UiCommand::Navigate(AppView::Agents),
            "observatory-visit",
            window,
            cx,
        );
        self.open_pipeline_in_v4(visit.pipeline, None, cx);
    }

    // -------------------------------------------------------------- opening things

    pub(crate) fn open_sky_note(&mut self, note: usize, cx: &mut Context<Self>) {
        self.observatory_v4.open(note, Instant::now());
        self.read_open_note(false, cx);
        self.scroll_sky_panel_to_top();
        cx.notify();
    }

    pub(crate) fn leave_sky_note(&mut self, cx: &mut Context<Self>) {
        self.observatory_v4.leave_note(Instant::now(), true);
        self.scroll_sky_panel_to_top();
        cx.notify();
    }

    pub(crate) fn choose_sky_star(&mut self, star: Option<usize>, cx: &mut Context<Self>) {
        self.observatory_v4.choose_star(star, Instant::now());
        self.read_open_star(cx);
        self.scroll_sky_panel_to_top();
        cx.notify();
    }

    pub(crate) fn go_to_sky_region(&mut self, region: RegionId, cx: &mut Context<Self>) {
        self.observatory_v4.go_to_region(region, Instant::now());
        cx.notify();
    }

    /// Out of everything that is open, to the whole Sky.
    pub(crate) fn see_whole_sky(&mut self, cx: &mut Context<Self>) {
        self.sky.vault_section = VaultSection::Sky;
        self.observatory_v4.reading = None;
        self.observatory_v4.kind = None;
        self.observatory_v4.see_whole(Instant::now());
        self.scroll_sky_panel_to_top();
        cx.notify();
    }

    /// Chooses an execution, or lets it go when it is the one chosen (`R17`).
    pub(crate) fn toggle_sky_reading(&mut self, reader: &str, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        let chosen = state
            .reading
            .as_ref()
            .is_some_and(|reading| reading.reader == reader);
        if chosen {
            state.reading = None;
        } else {
            state.read_with(reader, Instant::now());
        }
        self.scroll_sky_panel_to_top();
        cx.notify();
    }

    pub(crate) fn toggle_sky_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        state.kind = (state.kind != Some(kind)).then_some(kind);
        cx.notify();
    }

    pub(crate) fn scroll_sky_panel_to_top(&mut self) {
        self.observatory_v4
            .panel_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
    }

    /// What the note says of itself, read when it opens, and `again` when the Sky was read again:
    /// what is on screen stays there until the answer.
    fn read_open_note(&mut self, again: bool, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        let (Some(galaxy), Some(note)) = (&state.galaxy, state.open_note()) else {
            return;
        };
        let note = &galaxy.notes[note];
        let (id, path) = (note.id.clone(), note.path.clone());
        if state.record.as_ref().is_some_and(|(known, _)| *known == id) {
            if !again {
                return;
            }
        } else {
            state.record = None;
        }
        #[cfg(any(test, feature = "visual-qa"))]
        if let Some(demo) = &state.demo {
            state.record = Some((id, demo.record(note)));
            return;
        }
        let (Some(backend), Some(project)) = (state.backend.clone(), state.project_id.clone())
        else {
            return;
        };
        let branch = state.branch.clone();
        let read = backend.record(project.clone(), path, branch.clone());
        state.record_task = Some(cx.spawn(async move |this, cx| {
            let record = read.await;
            this.update(cx, |model, cx| {
                let state = &mut model.observatory_v4;
                let current = state.project_id.as_ref() == Some(&project) && state.branch == branch;
                if let Ok(record) = record
                    && current
                {
                    state.record = Some((id, record));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The code of the Star that is open.
    fn read_open_star(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        let Some((_note, star)) = state
            .galaxy
            .as_ref()
            .zip(state.open_note())
            .zip(state.star)
            .and_then(|((galaxy, note), star)| {
                let note = &galaxy.notes[note];
                Some((note.clone(), note.stars.get(star)?.clone()))
            })
        else {
            state.code = None;
            return;
        };
        // The code of the same Star stays on screen until it is read again.
        state.code.take_if(|(known, _)| *known != star.id);
        let Some(path) = star.path.clone() else {
            return;
        };
        #[cfg(any(test, feature = "visual-qa"))]
        if let Some(demo) = &state.demo {
            state.code = Some((star.id.clone(), demo.code(&_note, &star)));
            return;
        }
        // On another branch, the file of the checkout is another one.
        if state.branch.is_some() {
            return;
        }
        let (Some(backend), Some(project)) = (state.backend.clone(), state.project_id.clone())
        else {
            return;
        };
        let read = backend.code(project, path, star.line, star.symbol.clone());
        state.code_task = Some(cx.spawn(async move |this, cx| {
            let code = read.await;
            this.update(cx, |model, cx| {
                model.observatory_v4.code = Some((star.id, code.ok().flatten()));
                cx.notify();
            })
            .ok();
        }));
    }

    // -------------------------------------------------------------- the search

    pub(crate) fn ensure_sky_search(
        &mut self,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<NativeTextInput> {
        if let Some(input) = &self.observatory_v4.search.input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            NativeTextInput::new("Find a note or a region", cx)
                .compact()
                .leading_inset(px(20.0))
        });
        let watch = cx.observe(&input, |model, input, cx| {
            let words = input.read(cx).value().to_owned();
            if words != model.observatory_v4.search.query {
                model.observatory_v4.look_for(&words);
                cx.notify();
            }
        });
        let search = &mut self.observatory_v4.search;
        search.watch = Some(watch);
        search.input = Some(input.clone());
        input
    }

    pub(crate) fn clear_sky_search(&mut self, cx: &mut Context<Self>) {
        self.observatory_v4.look_for("");
        if let Some(input) = self.observatory_v4.search.input.clone() {
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        cx.notify();
    }

    /// Points the telescope at what was found (`R13`).
    pub(crate) fn pick_in_sky(&mut self, place: usize, cx: &mut Context<Self>) {
        let Some(found) = self.observatory_v4.search.results.get(place).copied() else {
            return;
        };
        self.clear_sky_search(cx);
        match found {
            Found::Region(region) => self.go_to_sky_region(region, cx),
            Found::Note(note) => self.open_sky_note(note, cx),
        }
    }

    // -------------------------------------------------------------- the pointer

    fn sky_point(&self, position: Point<Pixels>) -> Point2 {
        let origin = self.observatory_v4.bounds.get().origin;
        [
            f32::from(position.x - origin.x),
            f32::from(position.y - origin.y),
        ]
    }

    pub(crate) fn point_at_sky(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.sky_point(position);
        let state = &mut self.observatory_v4;
        state.over = true;
        if state.pointer == at {
            return;
        }
        state.pointer = at;
        if state.pilot.flight.is_some() || state.travel.is_some() {
            return;
        }
        let hover = state.hit(at);
        // The words follow the pointer, so they move with it.
        if state.take_hover(hover, Instant::now()) || hover.is_some() {
            cx.notify();
        }
    }

    pub(crate) fn leave_sky(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.observatory_v4;
        state.over = false;
        if state.drag.is_none() && state.take_hover(None, Instant::now()) {
            cx.notify();
        }
    }

    pub(crate) fn press_on_sky(&mut self, position: Point<Pixels>) {
        let at = self.sky_point(position);
        let state = &mut self.observatory_v4;
        if state.travel.is_some() || state.galaxy.is_none() {
            return;
        }
        state.drag = Some(Drag {
            start: at,
            last: at,
            at: Instant::now(),
            speed: [0.0, 0.0],
            moved: false,
        });
    }

    pub(crate) fn drag_sky(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.sky_point(position);
        let state = &mut self.observatory_v4;
        state.pointer = at;
        let Some(mut drag) = state.drag else {
            return;
        };
        let far = (at[0] - drag.start[0]).hypot(at[1] - drag.start[1]);
        if !drag.moved && far <= DRAG_THRESHOLD {
            return;
        }
        if !drag.moved {
            drag.moved = true;
            state.pilot.still();
            state.hover = None;
        }
        let by = [at[0] - drag.last[0], at[1] - drag.last[1]];
        state.pilot.push(by);
        let now = Instant::now();
        let passed = now.saturating_duration_since(drag.at).as_secs_f32() * 1_000.0;
        let passed = passed.max(1.0);
        drag.speed = [by[0] / passed, by[1] / passed];
        drag.at = now;
        drag.last = at;
        state.drag = Some(drag);
        cx.notify();
    }

    pub(crate) fn release_sky(
        &mut self,
        position: Point<Pixels>,
        twice: bool,
        cx: &mut Context<Self>,
    ) {
        let at = self.sky_point(position);
        let state = &mut self.observatory_v4;
        let Some(drag) = state.drag.take() else {
            return;
        };
        if drag.moved {
            // A hand that stopped before letting go does not throw the Sky.
            if drag.at.elapsed() < Duration::from_millis(70) {
                state.pilot.let_go(drag.speed);
            }
            state.still = false;
            cx.notify();
            return;
        }
        match state.hit(at) {
            Some(Hover::Star(star)) => self.choose_sky_star(Some(star), cx),
            Some(Hover::Note(note)) if state.open_note() != Some(note) => {
                self.open_sky_note(note, cx);
            }
            Some(Hover::Region(region)) => self.go_to_sky_region(region, cx),
            Some(Hover::Note(_)) | None if state.star.is_some() => self.choose_sky_star(None, cx),
            None if twice && state.focus.is_none() => {
                state.zoom_by(2.2, Some(at));
                cx.notify();
            }
            _ => {}
        }
    }

    pub(crate) fn scroll_sky(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let at = self.sky_point(event.position);
        let delta = f32::from(event.delta.pixel_delta(px(20.0)).y);
        if delta == 0.0 {
            return;
        }
        let strength = if event.modifiers.control {
            0.01
        } else {
            0.0032
        };
        let state = &mut self.observatory_v4;
        state.pointer = at;
        state.hover = None;
        state.zoom_by((delta * strength).exp(), Some(at));
        cx.notify();
    }

    // -------------------------------------------------------------- the keyboard

    /// Out of what is open, one step at a time (`4.6.6`).
    pub(crate) fn observatory_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sees_vault_files() {
            self.select_vault_section(VaultSection::Sky, cx);
            return true;
        }
        let state = &mut self.observatory_v4;
        if state.search.open || !state.search.query.is_empty() {
            self.clear_sky_search(cx);
        } else if state.charge.crossing.take().is_some() {
        } else if state.star.is_some() {
            self.choose_sky_star(None, cx);
        } else if state.open_note().is_some() {
            self.leave_sky_note(cx);
        } else if state.visit.is_some() {
            self.leave_observatory_visit(window, cx);
        } else if state.reading.take().is_some() || state.kind.take().is_some() {
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// The keys of the screen. They are listed in Settings and never on the screen (`N195`).
    pub(crate) fn observatory_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sees_vault_files() {
            return false;
        }
        let step = |model: &mut Self, by: Point2| {
            let screen = model.observatory_v4.screen();
            let camera = model.observatory_v4.goal();
            let to = Camera {
                at: [
                    camera.at[0] + by[0] * screen[0] * 0.25 / camera.k,
                    camera.at[1] + by[1] * screen[1] * 0.25 / camera.k,
                ],
                ..camera
            };
            let pace = Pace {
                per_unit: 400.0,
                least: 240,
                most: 320,
            };
            model
                .observatory_v4
                .pilot
                .fly(to, screen, pace, Instant::now());
        };
        match event.keystroke.key.as_str() {
            "/" => {
                let input = self.ensure_sky_search(cx);
                input.read(cx).focus_handle(cx).focus(window);
            }
            "+" | "=" => self.observatory_v4.zoom_by(1.6, None),
            "-" | "_" => self.observatory_v4.zoom_by(1.0 / 1.6, None),
            "0" => self.observatory_v4.see_whole(Instant::now()),
            "left" if self.can_step_in_sky() => step(self, [-1.0, 0.0]),
            "right" if self.can_step_in_sky() => step(self, [1.0, 0.0]),
            "up" if self.can_step_in_sky() => step(self, [0.0, -1.0]),
            "down" if self.can_step_in_sky() => step(self, [0.0, 1.0]),
            // From one Star to the next, for who does not use the pointer.
            "left" | "right" | "up" | "down" => {
                let forward = matches!(event.keystroke.key.as_str(), "right" | "down");
                self.step_sky_star(forward, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn can_step_in_sky(&self) -> bool {
        self.observatory_v4.travel.is_none() && self.observatory_v4.open_note().is_none()
    }

    fn step_sky_star(&mut self, forward: bool, cx: &mut Context<Self>) {
        let state = &self.observatory_v4;
        let Some(focus) = state.focus.as_ref().filter(|focus| focus.leaving.is_none()) else {
            return;
        };
        let count = focus.figure.dots.len();
        if count == 0 {
            return;
        }
        let turn = |star: usize| focus.figure.dots[star].turn;
        let next = match state.star {
            None => 0,
            Some(star) if forward => (turn(star) + 1) % count,
            Some(star) => (turn(star) + count - 1) % count,
        };
        let star = (0..count).find(|star| turn(*star) == next);
        self.choose_sky_star(star, cx);
    }

    // -------------------------------------------------------------- the ways out (N189)

    /// The code of the Star or of the note that is open, in the Workspace.
    pub(crate) fn see_code_of_sky(&mut self, cx: &mut Context<Self>) {
        let state = &self.observatory_v4;
        let Some(place) =
            state
                .galaxy
                .as_ref()
                .zip(state.open_note())
                .and_then(|(galaxy, note)| {
                    let stars = &galaxy.notes[note].stars;
                    let star = match state.star {
                        Some(star) => stars.get(star)?,
                        None => stars.iter().find(|star| star.path.is_some())?,
                    };
                    Some((star.path.clone()?, star.line))
                })
        else {
            return;
        };
        let (path, line) = place;
        let cursor = line.map(|line| ikore_editor::TextPosition {
            line: line.saturating_sub(1) as usize,
            column: 0,
        });
        self.select_view(AppView::Workspace, cx);
        self.open_workspace_file_at(path, cursor, cx);
    }

    /// The note itself, in the editor. The app reminds that the text is always in English.
    pub(crate) fn edit_sky_note(&mut self, cx: &mut Context<Self>) {
        let state = &self.observatory_v4;
        let Some(path) = state
            .galaxy
            .as_ref()
            .zip(state.open_note())
            .map(|(galaxy, note)| format!("observatory/{}", galaxy.notes[note].path))
        else {
            return;
        };
        self.select_view(AppView::Workspace, cx);
        self.open_sky_constellation_file(path, Vec::new(), cx);
    }

    /// "Ask the Companion" on a note: a conversation opens with the note written in the message,
    /// ready for the question (`N134`). Nothing is sent.
    pub(crate) fn ask_companion_about_note(&mut self, cx: &mut Context<Self>) {
        let state = &self.observatory_v4;
        let Some(about) = state
            .galaxy
            .as_ref()
            .zip(state.open_note())
            .map(|(galaxy, note)| about_note(&galaxy.name, &galaxy.notes[note]))
        else {
            return;
        };
        self.companion_dock.pending_text = Some(about);
        self.new_companion_chat(cx);
    }

    /// The execution chosen, on the canvas of its pipeline.
    pub(crate) fn see_reading_on_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, pipeline)) = self
            .observatory_v4
            .reader()
            .and_then(|reader| Some((reader.id.clone(), reader.pipeline.clone()?)))
        else {
            return;
        };
        self.dispatch_ui_command(
            UiCommand::Navigate(AppView::Agents),
            "observatory-reading",
            window,
            cx,
        );
        self.open_pipeline_in_v4(pipeline, Some(id), cx);
    }

    /// Asks the repairer for the Stars of this branch that went stale or were set aside (`N222`).
    pub(crate) fn repair_stars(&mut self, cx: &mut Context<Self>) {
        let branch = self.active_branch_name(cx);
        let state = &mut self.observatory_v4;
        let (Some(project), Some(backend), Some(branch)) =
            (state.project_id.clone(), state.backend.clone(), branch)
        else {
            return;
        };
        if std::mem::replace(&mut state.asking, true) {
            return;
        }
        let asked = backend.repair(project.clone(), branch);
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            this.update(cx, |model, cx| {
                if model.observatory_v4.project_id.as_ref() != Some(&project) {
                    return;
                }
                model.observatory_v4.asking = false;
                let words = match result {
                    Ok(Some(_)) => "The star-repair started. You review what it proposes.".into(),
                    Ok(None) => "The star-repair is queued: it starts when no other run uses the \
                                 files, or it is already at work."
                        .into(),
                    Err(error) => error,
                };
                model.observatory_v4.said = Some(("repair", words));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}
