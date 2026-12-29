//! Draws the Sky (`R14`–`R17`, `N199`): the light of the regions, the notes with their Lines, the
//! Stars of the note in focus and the way an agent read.
//!
//! Shapes and letters are cheap; lines are gathered by colour, and there are two layers for
//! everything that moves, so a full Sky costs the same few passes as an empty one (`ADR-039`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{Bounds, Pixels, RenderImage, Rgba, Window, point, px, size};
use ikore_core::sky_survey::NoteChange;
use ikore_core::sky_ui::SkyStarState;

use super::chart::{Galaxy, Note, RegionId, broken, percent};
use super::flight::Camera;
use super::land::{AROUND, Backdrop, FAR_TILE};
use super::{
    APPEARS, BEAT, Ease, FOCUS_LINES, Focus, HOVER_LINES, Hover, Label, MARK_AFTER, MOST_LINES,
    ObservatoryV4, Reading, STAR_AFTER, STAR_LINE, STAR_TAKES, STARS_LEAVE, Seen, part, radius,
};
use crate::motion::{self, ease_in_out_cubic, ease_out_cubic};
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::pulsations_v4::pen::{Align, Ink, Pen, cut_curve, mix, ramp};
use crate::theme::night;

/// Grows a little past its size and comes back.
fn pop(t: f32) -> f32 {
    let t = t - 1.0;
    1.0 + 2.701_58 * t * t * t + 1.701_58 * t * t
}

/// A few steps of transparency instead of one for each line: the renderer pays by colour.
fn stepped(alpha: f32) -> f32 {
    (alpha * 24.0).round() / 24.0
}

// ------------------------------------------------------------------ what never moves

/// The night behind the Sky. The far stars move a little with the camera.
pub(crate) fn paint_backdrop(
    backdrop: &Backdrop,
    camera: Camera,
    area: Bounds<Pixels>,
    window: &mut Window,
) {
    window
        .paint_image(area, Default::default(), backdrop.night.clone(), 0, false)
        .ok();
    let [x, y] = camera
        .at
        .map(|at| (-at * camera.k * 0.035).rem_euclid(FAR_TILE));
    let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
    let mut left = x - FAR_TILE;
    while left < width {
        let mut top = y - FAR_TILE;
        while top < height {
            let tile = Bounds::new(
                area.origin + point(px(left), px(top)),
                size(px(FAR_TILE), px(FAR_TILE)),
            );
            window
                .paint_image(tile, Default::default(), backdrop.far.clone(), 0, false)
                .ok();
            top += FAR_TILE;
        }
        left += FAR_TILE;
    }
}

/// A picture of a galaxy with how much of it shows: the light of its regions, or their borders.
pub(crate) struct Plate {
    pub(crate) picture: Arc<RenderImage>,
    pub(crate) alpha: f32,
    /// On the stage.
    area: [f32; 4],
}

impl Plate {
    pub(crate) fn paint(&self, area: Bounds<Pixels>, window: &mut Window) {
        let [x, y, width, height] = self.area;
        let place = Bounds::new(
            area.origin + point(px(x), px(y)),
            size(px(width), px(height)),
        );
        window
            .paint_image(place, Default::default(), self.picture.clone(), 0, false)
            .ok();
    }
}

impl ObservatoryV4 {
    /// The pictures under the notes, of the galaxy on screen and of the other one on a travel.
    pub(crate) fn plates(&self, at: Instant) -> Vec<Plate> {
        let Some(galaxy) = &self.galaxy else {
            return Vec::new();
        };
        let screen = self.screen();
        let camera = self.pilot.camera;
        let other = self
            .travel
            .as_ref()
            .and_then(|travel| travel.other.as_ref());
        let dim = mix(1.0, 0.16, self.reveal(at));
        let mut plates = Vec::new();
        for (galaxy, away) in [(galaxy, [0.0, 0.0])]
            .into_iter()
            .chain(other.map(|(galaxy, away)| (galaxy, *away)))
        {
            let size = galaxy.land.size;
            let zoom = camera.k / Camera::fit(size, screen);
            let [x, y] = camera.to_screen(away, screen);
            let area = [x, y, size[0] * camera.k, size[1] * camera.k];
            // The light goes past the edge of the Sky.
            let [wide, high] = [area[2] * AROUND, area[3] * AROUND];
            let around = [
                x - wide,
                y - high,
                area[2] + wide * 2.0,
                area[3] + high * 2.0,
            ];
            if around[0] > screen[0]
                || around[1] > screen[1]
                || around[0] + around[2] < 0.0
                || around[1] + around[3] < 0.0
            {
                continue;
            }
            let light = (1.0 - ramp(4.0, 14.0, zoom) * 0.8) * dim;
            let borders = (1.0 - ramp(1.6, 2.6, zoom)) * 0.95 * dim;
            for (picture, alpha, area) in [
                (&galaxy.pictures.light, light, around),
                (&galaxy.pictures.borders, borders, area),
            ] {
                if alpha > 0.02 {
                    plates.push(Plate {
                        picture: picture.clone(),
                        alpha,
                        area,
                    });
                }
            }
        }
        plates
    }

    /// Everything the stage paints this frame, apart from the model.
    pub(crate) fn scene(&self, at: Instant) -> Option<Scene> {
        let galaxy = self.galaxy.clone()?;
        let ease = Ease::of(self.seen.len());
        let grown = self
            .seen
            .iter()
            .map(|seen| {
                let since = self.since.get(&seen.note).copied().unwrap_or(at);
                part(since, APPEARS.mul_f32(ease.time), at)
            })
            .collect();
        let hover = self
            .hover
            .filter(|_| self.drag.is_none_or(|drag| !drag.moved));
        let running = self.reader().is_some_and(super::chart::Reader::running);
        Some(Scene {
            camera: self.pilot.camera,
            screen: self.screen(),
            zoom: self.zoom(),
            seen: self.seen.clone(),
            grown,
            ease,
            reveal: self.reveal(at),
            focus: self.focus.clone(),
            star: self.star,
            star_since: self.star_since,
            hover,
            hover_since: self.hover_since,
            reading: self.reading.clone().map(|reading| (reading, running)),
            hits: self.search.hits.clone(),
            narrowed: self.kind.is_some(),
            bare: self.bare,
            crowd: self.crowd,
            pointed: self.pointed,
            live: self.live(),
            elsewhere: self.branch.is_some(),
            traveling: self.travel.is_some(),
            other: self.travel.as_ref().and_then(|travel| travel.other.clone()),
            at,
            beat: if motion::reduced_motion() {
                0.3
            } else {
                let passed = at.saturating_duration_since(self.clock).as_secs_f32();
                (passed * 1_000.0 / BEAT).fract()
            },
            clock: at.saturating_duration_since(self.clock).as_secs_f32(),
            labels: self.labels.clone(),
            galaxy,
        })
    }
}

// ------------------------------------------------------------------ what moves

pub(crate) struct Scene {
    galaxy: Arc<Galaxy>,
    camera: Camera,
    screen: Point2,
    zoom: f32,
    seen: Rc<Vec<Seen>>,
    /// How far the Lines of each note in `seen` grew since it came on screen.
    grown: Vec<f32>,
    ease: Ease,
    reveal: f32,
    focus: Option<Focus>,
    star: Option<usize>,
    star_since: Option<Instant>,
    hover: Option<Hover>,
    hover_since: Option<Instant>,
    reading: Option<(Reading, bool)>,
    hits: Rc<std::collections::HashSet<usize>>,
    /// Only one type of note is lit.
    narrowed: bool,
    bare: bool,
    crowd: f32,
    pointed: Option<usize>,
    live: Vec<(usize, Option<String>)>,
    /// The Sky is of a branch the developer is not on.
    elsewhere: bool,
    traveling: bool,
    other: Option<(Arc<Galaxy>, Point2)>,
    at: Instant,
    /// Where the ring of what is alive is, from 0 to 1.
    beat: f32,
    clock: f32,
    labels: Rc<RefCell<Vec<Label>>>,
}

/// What is already written somewhere on the stage.
#[derive(Default)]
struct Taken(Vec<[f32; 4]>);

impl Taken {
    fn free(&self, area: [f32; 4]) -> bool {
        self.0.iter().all(|taken| {
            area[2] <= taken[0] || area[0] >= taken[2] || area[3] <= taken[1] || area[1] >= taken[3]
        })
    }

    /// Takes the area when nothing is there.
    fn take(&mut self, area: [f32; 4]) -> bool {
        let free = self.free(area);
        if free {
            self.0.push(area);
        }
        free
    }

    fn overlap(&self, area: [f32; 4]) -> f32 {
        self.0
            .iter()
            .map(|taken| {
                let width = area[2].min(taken[2]) - area[0].max(taken[0]);
                let height = area[3].min(taken[3]) - area[1].max(taken[1]);
                width.max(0.0) * height.max(0.0)
            })
            .sum()
    }
}

/// Words with their place.
struct Written {
    text: String,
    /// Where they begin and their baseline.
    at: Point2,
    ink: Ink,
}

/// A Line on its way from one note to another.
struct Reach {
    curve: [Point2; 4],
    grown: f32,
    alpha: f32,
    out: bool,
    word: Option<String>,
}

/// What floats over the corners of the stage: the way back, the counts and the zoom.
fn corners(screen: Point2, reading: bool, bare: bool) -> Taken {
    let [width, height] = screen;
    let now = if reading { 300.0 } else { 0.0 };
    Taken(vec![
        [width - now, 0.0, width, 50.0],
        [0.0, 0.0, 270.0, 50.0],
        [0.0, height - 34.0, 420.0, height],
        [
            width - 178.0,
            height - if bare { 100.0 } else { 52.0 },
            width,
            height,
        ],
    ])
}

/// The curve of a Line: the prototype bends it by its length, always to the same side.
fn bent(from: Point2, to: Point2) -> [Point2; 4] {
    let (x, y) = (to[0] - from[0], to[1] - from[1]);
    let length = x.hypot(y).max(1.0);
    let bend = (length * 0.12).min(60.0);
    let middle = [
        (from[0] + to[0]) * 0.5 - y / length * bend,
        (from[1] + to[1]) * 0.5 + x / length * bend,
    ];
    let toward = |end: Point2| {
        [
            end[0] + (middle[0] - end[0]) * 2.0 / 3.0,
            end[1] + (middle[1] - end[1]) * 2.0 / 3.0,
        ]
    };
    [from, toward(from), toward(to), to]
}

fn on_curve([a, b, c, d]: [Point2; 4], t: f32) -> Point2 {
    let u = 1.0 - t;
    let mix = |axis: usize| {
        u * u * u * a[axis]
            + 3.0 * u * u * t * b[axis]
            + 3.0 * u * t * t * c[axis]
            + t * t * t * d[axis]
    };
    [mix(0), mix(1)]
}

fn shortened(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

impl Scene {
    fn place(&self, at: Point2) -> Point2 {
        self.camera.to_screen(at, self.screen)
    }

    fn inside(&self, [x, y]: Point2, margin: f32) -> bool {
        x > -margin && y > -margin && x < self.screen[0] + margin && y < self.screen[1] + margin
    }

    fn open(&self) -> Option<&Focus> {
        self.focus.as_ref()
    }

    /// The Stars of the note in focus: where each one is now, and how much of it is there.
    fn stars(&self) -> Vec<(Point2, Point2, f32)> {
        let Some(focus) = self.open() else {
            return Vec::new();
        };
        let middle = self.galaxy.notes[focus.note].at;
        let center = self.place(middle);
        let leaving = focus
            .leaving
            .map_or(0.0, |since| part(since, STARS_LEAVE, self.at));
        let back = ease_in_out_cubic(leaving);
        let passed = self
            .at
            .saturating_duration_since(focus.stars_at)
            .as_secs_f32()
            * 1_000.0;
        let to = |from: Point2| {
            let at = self.place([middle[0] + from[0], middle[1] + from[1]]);
            [mix(at[0], center[0], back), mix(at[1], center[1], back)]
        };
        focus
            .figure
            .dots
            .iter()
            .map(|dot| {
                let there = if self.at < focus.stars_at {
                    0.0
                } else if motion::reduced_motion() {
                    1.0
                } else {
                    ((passed - dot.turn as f32 * STAR_AFTER) / STAR_TAKES).clamp(0.0, 1.0)
                };
                let parent = dot
                    .parent
                    .map_or(center, |parent| to(focus.figure.dots[parent].from));
                (to(dot.from), parent, there.min(1.0 - leaving))
            })
            .collect()
    }

    pub(crate) fn paint(&self, pen: &mut Pen<'_>) {
        let area = Rect::new(0.0, 0.0, self.screen[0], self.screen[1]);
        if self.screen[0] < 2.0 {
            return;
        }
        let mut taken = corners(self.screen, !self.live.is_empty(), self.bare);
        let mut labels = Vec::new();
        let names = self.region_names(pen, &mut taken, &mut labels);
        let reaches = self.reaches();
        let stars = self.stars();
        pen.layer(area, |pen| {
            self.paint_borders(pen);
            self.paint_constellations(pen);
            for reach in &reaches {
                self.paint_reach(pen, reach);
            }
            self.paint_stems(pen, &stars);
            self.paint_trail(pen);
            for name in &names {
                pen.write(&name.text, name.at, name.ink, Align::Left, None);
            }
        });
        pen.layer(area, |pen| {
            self.paint_notes(pen);
            self.paint_stars(pen, &stars);
            for reach in reaches.iter().filter(|reach| reach.grown < 1.0) {
                let tip = on_curve(reach.curve, ease_out_cubic(reach.grown));
                pen.disc(tip, 1.9, faded(night::line_tip(), reach.alpha));
            }
            self.paint_title(pen, &stars, &mut taken);
            self.paint_star_words(pen, &stars, &mut taken);
            self.paint_line_words(pen, &reaches, &mut taken);
            self.paint_marks(pen, &mut taken);
            self.paint_posts(pen, &mut taken, &mut labels);
            self.paint_note_names(pen, &mut taken);
            self.paint_galaxy_names(pen);
        });
        *self.labels.borrow_mut() = labels;
    }

    // -------------------------------------------------------------- the regions

    /// The borders up close, where their picture would be a blur.
    fn paint_borders(&self, pen: &mut Pen<'_>) {
        let alpha = ramp(1.6, 2.6, self.zoom) * mix(1.0, 0.16, self.reveal);
        if alpha <= 0.02 || self.traveling {
            return;
        }
        for (kind, strength, side) in [(1, 0.24, 1.1), (0, 0.55, 1.7)] {
            for (at, here) in &self.galaxy.land.borders[kind] {
                let [x, y] = self.place(*at);
                if *here > 0.0 && self.inside([x, y], 4.0) {
                    let color = faded(night::border(), strength * alpha * here);
                    pen.fill(Rect::new(x - side * 0.5, y - side * 0.5, side, side), color);
                }
            }
        }
    }

    /// The names of the regions, the largest first: one that would cover another moves aside, or
    /// waits for the camera to come closer.
    fn region_names(
        &self,
        pen: &Pen<'_>,
        taken: &mut Taken,
        labels: &mut Vec<Label>,
    ) -> Vec<Written> {
        let mut names = Vec::new();
        let there = if self.focus.is_some() {
            1.0 - self.reveal
        } else {
            1.0
        };
        // Without notes there is nothing to name yet, and the screen says so where they would be.
        if self.traveling || there <= 0.01 || self.galaxy.notes.is_empty() {
            return names;
        }
        let land = &self.galaxy.land;
        let far = (1.0 - ramp(2.2, 3.4, self.zoom)) * there;
        if far > 0.01 {
            let ink = Ink::new(13.0, faded(night::region(), 0.8 * far)).medium();
            let small = Ink::new(11.0, faded(night::region_part(), 0.62 * far)).mono();
            for (top, region) in land.tops.iter().enumerate() {
                let text = spaced(&region.name);
                let part = region
                    .charted
                    .map(|part| format!("{} charted", percent(part)));
                let width = pen.measure(&text, ink);
                let under = part.as_ref().map_or(0.0, |part| pen.measure(part, small));
                let half = width.max(under) * 0.5;
                let middle = self.place(self.galaxy.names[top]);
                if !self.inside(middle, 0.0) {
                    continue;
                }
                // Whole on screen, even when its region is by the edge.
                let least = half + 10.0;
                let x = middle[0].clamp(least, (self.screen[0] - least).max(least));
                let spot = [0.0, 26.0, -26.0, 52.0, -52.0]
                    .into_iter()
                    .find_map(|down| {
                        let y = middle[1] + down;
                        let area = [x - half - 6.0, y - 12.0, x + half + 6.0, y + 24.0];
                        taken.take(area).then_some((y, area))
                    });
                let Some((y, area)) = spot else {
                    continue;
                };
                names.push(Written {
                    text,
                    at: [x - width * 0.5, y + 4.5],
                    ink,
                });
                if let Some(part) = part {
                    names.push(Written {
                        text: part,
                        at: [x - under * 0.5, y + 20.0],
                        ink: small,
                    });
                }
                labels.push(Label {
                    area,
                    names: Hover::Region(RegionId::Top(top)),
                });
            }
        }
        let near = ramp(1.5, 2.3, self.zoom) * (1.0 - ramp(9.0, 13.0, self.zoom)) * there;
        if near > 0.01 {
            let ink = Ink::new(11.5, faded(night::region_inside(), 0.66 * near));
            for (leaf, region) in land.leaves.iter().enumerate() {
                let [x, y] = self.place(region.label);
                if !self.inside([x, y], 40.0) {
                    continue;
                }
                let text = match region.charted {
                    Some(part) => format!("{} · {}", region.name, percent(part)),
                    None => region.name.clone(),
                };
                let half = pen.measure(&text, ink) * 0.5;
                let y = y - 14.0;
                let area = [x - half - 5.0, y - 9.0, x + half + 5.0, y + 9.0];
                if !taken.take(area) {
                    continue;
                }
                names.push(Written {
                    text,
                    at: [x - half, y + 4.0],
                    ink,
                });
                labels.push(Label {
                    area,
                    names: Hover::Region(RegionId::Leaf(leaf)),
                });
            }
        }
        names
    }

    // -------------------------------------------------------------- the Lines

    /// The Lines between the notes on screen, faint: they come up as the camera gets closer, each
    /// one growing when its two ends are there (`N199`).
    fn paint_constellations(&self, pen: &mut Pen<'_>) {
        let there = if self.focus.is_some() {
            1.0 - self.reveal
        } else {
            1.0
        };
        let alpha = ramp(1.15, 2.2, self.zoom) * 0.14 * there;
        // Something is looked for: the Lines of the rest would only be in its way.
        let looking = self.reading.is_some() || !self.hits.is_empty() || self.narrowed;
        if alpha <= 0.005 || self.traveling || looking {
            return;
        }
        // A Line that crosses the Sky says little from here: it fades as it gets longer.
        let far = self.screen[0].hypot(self.screen[1]);
        let mut grown: std::collections::HashMap<usize, f32> =
            std::collections::HashMap::with_capacity(self.seen.len());
        for (seen, part) in self.seen.iter().zip(&self.grown) {
            grown.insert(seen.note, *part);
        }
        let mut lines = Vec::new();
        let mut growing = 0;
        'all: for seen in self.seen.iter() {
            let note = &self.galaxy.notes[seen.note];
            let from = self.place(note.at);
            for tie in note.ties.iter().filter(|tie| tie.out) {
                let (Some(here), Some(there)) = (grown.get(&seen.note), grown.get(&tie.note))
                else {
                    continue;
                };
                let mut part = here.min(*there);
                if part < 1.0 {
                    growing += 1;
                    if growing > self.ease.growing {
                        part = 1.0;
                    }
                }
                if part <= 0.0 {
                    continue;
                }
                let part = ease_out_cubic(part);
                let to = self.place(self.galaxy.notes[tie.note].at);
                let end = [mix(from[0], to[0], part), mix(from[1], to[1], part)];
                let class = match (to[0] - from[0]).hypot(to[1] - from[1]) / far {
                    long if long < 0.1 => 0,
                    long if long < 0.2 => 1,
                    long if long < 0.42 => 2,
                    _ => continue,
                };
                lines.push((from, end, class));
                if lines.len() >= MOST_LINES {
                    break 'all;
                }
            }
        }
        // Many of them together would be a fog over the notes.
        let calm = (320.0 / lines.len().max(1) as f32).clamp(0.4, 1.0);
        let colors = [1.0, 0.62, 0.3].map(|part| faded(night::line(), alpha * part * calm));
        for (from, end, class) in lines {
            pen.stroke(&[from, end], 0.7, colors[class]);
        }
    }

    /// The Lines of a note, in the order they grow.
    fn note_reaches(&self, note: usize, alpha: f32, words: bool, grown: f32) -> Vec<Reach> {
        if alpha <= 0.01 {
            return Vec::new();
        }
        let known = &self.galaxy.notes[note];
        let from = self.place(known.at);
        known
            .ties
            .iter()
            .enumerate()
            .filter_map(|(index, tie)| {
                let own = if grown >= 1.0 {
                    1.0
                } else {
                    (grown * 1.35 - (index as f32 * 0.035).min(0.35)).clamp(0.0, 1.0)
                };
                (own > 0.0).then(|| Reach {
                    curve: bent(from, self.place(self.galaxy.notes[tie.note].at)),
                    grown: own,
                    alpha,
                    out: tie.out,
                    word: (words && index < 10).then(|| tie.kind.clone()),
                })
            })
            .collect()
    }

    fn reaches(&self) -> Vec<Reach> {
        if self.traveling {
            return Vec::new();
        }
        let hovered = self
            .hover_since
            .map_or(1.0, |since| part(since, HOVER_LINES, self.at));
        let mut all = Vec::new();
        if let Some(focus) = self.open() {
            let begins = focus
                .stars_at
                .checked_sub(std::time::Duration::from_millis(160))
                .unwrap_or(focus.stars_at);
            let grown = if focus.leaving.is_some() {
                1.0
            } else {
                part(begins, FOCUS_LINES, self.at)
            };
            all = self.note_reaches(focus.note, 0.5 * self.reveal, true, grown);
            if let Some(Hover::Note(note)) = self.hover
                && note != focus.note
            {
                all.extend(self.note_reaches(note, 0.3, false, hovered));
            }
            all.extend(self.star_reach(focus));
        } else if let Some(Hover::Note(note)) = self.hover {
            all = self.note_reaches(note, 0.55, true, hovered);
        } else if let Some(note) = self.pointed {
            all = self.note_reaches(note, 0.4, false, 1.0);
        }
        all
    }

    /// The Lines a Star declares, from the Star itself.
    fn star_reach(&self, focus: &Focus) -> Vec<Reach> {
        let (star, since) = match (self.hover, self.star) {
            (Some(Hover::Star(star)), _) => (star, self.hover_since),
            (_, Some(star)) => (star, self.star_since),
            _ => return Vec::new(),
        };
        if focus.leaving.is_some() {
            return Vec::new();
        }
        let note = &self.galaxy.notes[focus.note];
        let (Some(known), Some(dot)) = (note.stars.get(star), focus.figure.dots.get(star)) else {
            return Vec::new();
        };
        let from = self.place([note.at[0] + dot.from[0], note.at[1] + dot.from[1]]);
        let grown = since.map_or(1.0, |since| part(since, STAR_LINE, self.at));
        known
            .lines
            .iter()
            .filter(|(_, to)| (*to as usize) < self.galaxy.notes.len())
            .map(|(kind, to)| Reach {
                curve: bent(from, self.place(self.galaxy.notes[*to as usize].at)),
                grown,
                alpha: 0.75,
                out: true,
                word: Some(kind.clone()),
            })
            .collect()
    }

    fn paint_reach(&self, pen: &mut Pen<'_>, reach: &Reach) {
        let grown = ease_out_cubic(reach.grown);
        let alpha = stepped(reach.alpha * (0.35 + 0.65 * grown));
        let color = if reach.out {
            night::line_out()
        } else {
            night::line_in()
        };
        let dash = (!reach.out).then_some([3.0, 4.0]);
        // A Line may go far out of the stage: only what is near it is worth its dashes.
        let shown = self.nearby(reach.curve, grown);
        pen.curve(
            cut_curve(reach.curve, shown),
            1.0,
            faded(color, alpha),
            dash,
        );
    }

    /// How much of a curve is drawn: up to where it left the stage for good.
    fn nearby(&self, curve: [Point2; 4], grown: f32) -> f32 {
        if self.inside(on_curve(curve, grown), 40.0) {
            return grown;
        }
        let last = (0..=48)
            .rev()
            .map(|step| step as f32 / 48.0 * grown)
            .find(|t| self.inside(on_curve(curve, *t), 40.0));
        last.map_or(0.0, |t| (t + grown / 48.0).min(grown))
    }

    /// The word of each Line, in the middle of what is on screen.
    fn paint_line_words(&self, pen: &mut Pen<'_>, reaches: &[Reach], taken: &mut Taken) {
        let ink = Ink::new(10.5, night::line_text()).mono();
        for reach in reaches.iter().filter(|reach| reach.grown > 0.8) {
            // Most Lines are only a link: the word says when one is more than that.
            let Some(word) = reach.word.as_ref().filter(|word| *word != "link") else {
                continue;
            };
            let shown = self.nearby(reach.curve, 1.0);
            let (from, to) = (reach.curve[0], on_curve(reach.curve, shown));
            if (to[0] - from[0]).hypot(to[1] - from[1]) < 70.0 {
                continue;
            }
            let half = pen.measure(word, ink) * 0.5 + 4.0;
            let alpha = reach.alpha.max(0.6) * ((reach.grown - 0.8) / 0.2).clamp(0.0, 1.0);
            for t in [0.5, 0.62, 0.38, 0.74] {
                let [x, y] = on_curve(reach.curve, shown * t);
                let area = [x - half, y - 7.0, x + half, y + 7.0];
                if !self.inside([x, y], -8.0) || !taken.take(area) {
                    continue;
                }
                let plate = Rect::new(area[0], area[1], half * 2.0, 14.0);
                pen.fill_round(plate, 3.0, faded(night::line_plate(), alpha));
                let words = Ink {
                    color: faded(ink.color, alpha),
                    ..ink
                };
                pen.write(word, [x, y + 3.6], words, Align::Centre, None);
                break;
            }
        }
    }

    /// Where a Line leaves the stage, the name of the note it goes to: a step to it without
    /// looking for it (`R14`).
    fn paint_posts(&self, pen: &mut Pen<'_>, taken: &mut Taken, labels: &mut Vec<Label>) {
        let Some(focus) = self.open().filter(|focus| focus.leaving.is_none()) else {
            return;
        };
        let there = ramp(0.7, 1.0, self.reveal);
        if there <= 0.01 {
            return;
        }
        let note = &self.galaxy.notes[focus.note];
        let from = self.place(note.at);
        let mut named = std::collections::HashSet::new();
        for tie in note.ties.iter() {
            if named.len() >= 10 || !named.insert(tie.note) {
                continue;
            }
            let to = self.place(self.galaxy.notes[tie.note].at);
            if self.inside(to, -24.0) {
                continue;
            }
            let curve = bent(from, to);
            let (left, right) = (16.0, self.screen[0] - 16.0);
            let (top, bottom) = (30.0, self.screen[1] - 20.0);
            let edge = (0..=160)
                .map(|step| on_curve(curve, step as f32 / 160.0))
                .take_while(|[x, y]| *x > left && *x < right && *y > top && *y < bottom)
                .last();
            let Some([x, y]) = edge else {
                continue;
            };
            let title = shortened(&self.galaxy.notes[tie.note].title, 30);
            let lit = self.hover == Some(Hover::Note(tie.note));
            let ink = Ink::new(
                11.5,
                faded(night::name(), if lit { 1.0 } else { 0.78 } * there),
            );
            let width = pen.measure(&title, ink);
            let x = (x - width * 0.5).clamp(left, (right - width).max(left));
            let spot = [0.0, 17.0, -17.0, 34.0, -34.0, 51.0]
                .into_iter()
                .find_map(|down| {
                    let y = (y + down).clamp(top, bottom);
                    let area = [x - 5.0, y - 9.0, x + width + 5.0, y + 9.0];
                    taken.take(area).then_some((y, area))
                });
            let Some((y, area)) = spot else {
                continue;
            };
            let plate = Rect::new(area[0], area[1], area[2] - area[0], 18.0);
            pen.fill_round(plate, 5.0, faded(night::line_plate(), there));
            if lit {
                pen.outline(plate, 5.0, 1.0, faded(night::line_out(), 0.7));
            }
            pen.write(&title, [x, y + 4.0], ink, Align::Left, None);
            labels.push(Label {
                area,
                names: Hover::Note(tie.note),
            });
        }
    }

    // -------------------------------------------------------------- the notes

    fn paint_notes(&self, pen: &mut Pen<'_>) {
        let open = self.open().map(|focus| focus.note);
        let mut halos = self.ease.halos;
        for seen in self.seen.iter() {
            let note = &self.galaxy.notes[seen.note];
            let at = self.place(note.at);
            let alpha = seen.alpha;
            let mut size = radius(note, self.zoom) * self.crowd;
            if Some(seen.note) == open {
                size *= mix(1.0, 1.9, self.reveal);
            }
            if size > 1.35 && halos > 0 {
                halos -= 1;
                pen.disc(at, size * 3.4, faded(night::halo(), alpha * 0.055));
                pen.disc(at, size * 1.9, faded(night::glow(), alpha * 0.14));
            }
            if size < 1.15 {
                let square = Rect::new(at[0] - size, at[1] - size, size * 2.0, size * 2.0);
                pen.fill(square, faded(night::faint_note(), alpha));
            } else {
                pen.disc(at, size, faded(night::note(), alpha));
            }
            if note.needs() > 0 {
                let color = faded(night::amber(), alpha * 0.9);
                self.ring(pen, at, size + 3.4, color, note.quarantined > 0);
            }
            if self.live.iter().any(|(live, _)| *live == seen.note) {
                let color = faded(night::live(), alpha.max(0.5) * (1.0 - self.beat) * 0.9);
                self.ring(pen, at, size + 3.0 + self.beat * 8.0, color, false);
            }
            if self.elsewhere && note.change != NoteChange::Same {
                let color = faded(night::text(), alpha * 0.85);
                self.ring(pen, at, size + 6.5, color, true);
            }
            if self.pointed == Some(seen.note) {
                self.ring(pen, at, size + 6.0, night::trail(), false);
            }
            if self.hover == Some(Hover::Note(seen.note)) && Some(seen.note) != open {
                let color = faded(night::star(), if open.is_some() { 0.75 } else { 0.9 });
                self.ring(pen, at, size + 5.0, color, false);
            }
        }
    }

    fn ring(&self, pen: &mut Pen<'_>, [x, y]: Point2, radius: f32, color: Rgba, dashed: bool) {
        let area = Rect::new(x - radius, y - radius, radius * 2.0, radius * 2.0);
        pen.frame(area, radius, faded(color, 0.0), 1.1, color, dashed);
    }

    /// The names of the notes that matter most here, none over another (`R13`).
    fn paint_note_names(&self, pen: &mut Pen<'_>, taken: &mut Taken) {
        if self.traveling {
            return;
        }
        let open = self.open().map(|focus| focus.note);
        let hovered = match self.hover {
            Some(Hover::Note(note)) => Some(note),
            _ => None,
        };
        let read = |note: usize| {
            self.reading
                .as_ref()
                .is_some_and(|(reading, _)| reading.set.contains(&note))
        };
        let matters = |note: usize| {
            let known = &self.galaxy.notes[note];
            let sum = |yes: bool, weight: f32| if yes { weight } else { 0.0 };
            sum(hovered == Some(note), 1e4)
                + sum(self.pointed == Some(note), 5e3)
                + sum(self.hits.contains(&note), 900.0)
                + sum(read(note), 800.0)
                + sum(known.kind == super::chart::Kind::Hub, 300.0)
                + sum(known.needs() > 0, 120.0)
                + known.light * 100.0
        };
        let mut notes: Vec<(f32, Seen)> = self
            .seen
            .iter()
            .filter(|seen| Some(seen.note) != open)
            .filter(|seen| seen.alpha > 0.3 || hovered == Some(seen.note))
            .filter(|seen| {
                self.focus
                    .as_ref()
                    .is_none_or(|focus| focus.tied.contains(&seen.note))
            })
            .map(|seen| (matters(seen.note), *seen))
            .collect();
        notes.sort_by(|(a, x), (b, y)| b.total_cmp(a).then(x.note.cmp(&y.note)));
        let most = if self.focus.is_some() {
            10
        } else {
            (7.0 + (self.zoom - 1.0) * 9.0).clamp(7.0, 28.0) as usize
        };
        let mut written = 0;
        for (_, seen) in notes.into_iter().take(most * 5) {
            if written >= most {
                break;
            }
            let note = &self.galaxy.notes[seen.note];
            let [x, y] = self.place(note.at);
            if x < 0.0 || x > self.screen[0] || y < 20.0 || y > self.screen[1] - 30.0 {
                continue;
            }
            let color = if note.needs() > 0 {
                night::amber_text()
            } else {
                night::name()
            };
            let ink = Ink::new(11.0, faded(color, (seen.alpha + 0.15).min(1.0) * 0.86));
            let title = shortened(&note.title, 28);
            let width = pen.measure(&title, ink);
            // Beside the number of a note that was read, above any other.
            let (left, base) = if read(seen.note) {
                (x + 24.0, y - 7.0)
            } else {
                (
                    x - width * 0.5,
                    y - radius(note, self.zoom) * self.crowd - 7.0,
                )
            };
            let area = [left - 4.0, base - 11.0, left + width + 4.0, base + 4.0];
            let own = hovered == Some(seen.note);
            if !taken.take(area) && !own {
                continue;
            }
            pen.write(&title, [left, base], ink, Align::Left, None);
            written += 1;
        }
    }

    // -------------------------------------------------------------- the Stars

    fn paint_stems(&self, pen: &mut Pen<'_>, stars: &[(Point2, Point2, f32)]) {
        let leaving = self
            .open()
            .and_then(|focus| focus.leaving)
            .map_or(0.0, |since| part(since, STARS_LEAVE, self.at));
        let color = faded(night::stem(), stepped(0.42 * (1.0 - leaving * 0.6)));
        for (at, parent, there) in stars.iter().filter(|(_, _, there)| *there > 0.0) {
            let grown = ease_out_cubic((there / 0.6).clamp(0.0, 1.0));
            let end = [mix(parent[0], at[0], grown), mix(parent[1], at[1], grown)];
            pen.stroke(&[*parent, end], 1.0, color);
        }
    }

    fn star_size(&self, star: usize, there: f32) -> f32 {
        let size = self
            .open()
            .and_then(|focus| focus.figure.dots.get(star))
            .map_or(0.5, |dot| dot.size);
        (2.0 + 1.6 * size) * (0.55 + 0.45 * pop(there))
    }

    fn paint_stars(&self, pen: &mut Pen<'_>, stars: &[(Point2, Point2, f32)]) {
        let Some(focus) = self.open() else {
            return;
        };
        let note = &self.galaxy.notes[focus.note];
        let live: Vec<&str> = self
            .live
            .iter()
            .filter(|(live, _)| *live == focus.note)
            .filter_map(|(_, star)| star.as_deref())
            .collect();
        for (index, (at, _, there)) in stars.iter().enumerate() {
            let shown = ((there - 0.35) / 0.65).clamp(0.0, 1.0);
            let Some(star) = note.stars.get(index).filter(|_| shown > 0.0) else {
                continue;
            };
            let size = self.star_size(index, shown);
            let amber = broken(star.state);
            let read = live.contains(&star.id.as_str());
            // Only a Star an agent is reading twinkles (`R16`).
            let twinkle = if read && !motion::reduced_motion() {
                0.72 + 0.28 * (self.clock * 6.25).sin()
            } else {
                1.0
            };
            if star.state == SkyStarState::Pending {
                let color = faded(night::star_planned(), shown * 0.85);
                self.ring(pen, *at, size + 0.6, color, false);
            } else {
                let (halo, glow, core) = if amber {
                    (night::amber(), night::amber_glow(), night::amber_core())
                } else {
                    (night::star_halo(), night::star_glow(), night::star())
                };
                let unsure = star.state == SkyStarState::Unverified;
                let core = if unsure { night::star_unsure() } else { core };
                pen.disc(*at, size * 4.2, faded(halo, shown * 0.06 * twinkle));
                pen.disc(*at, size * 2.1, faded(glow, shown * 0.18 * twinkle));
                let strength = if unsure { 0.6 } else { 1.0 };
                pen.disc(*at, size, faded(core, shown * twinkle * strength));
                if star.state == SkyStarState::Verified {
                    let reach = size * 3.4;
                    let color = faded(night::star_rays(), shown * 0.32 * twinkle);
                    pen.level(at[0] - reach, at[0] + reach, at[1], 0.8, color);
                    pen.upright(at[0], at[1] - reach, at[1] + reach, 0.8, color);
                }
            }
            if amber {
                let color = faded(night::amber(), shown * 0.9);
                let out = star.state == SkyStarState::Quarantined;
                self.ring(pen, *at, size + 4.2, color, out);
            }
            if read {
                let color = faded(night::live(), shown * (1.0 - self.beat) * 0.85);
                self.ring(pen, *at, size + 4.0 + self.beat * 10.0, color, false);
            }
            if self.star == Some(index) {
                self.ring(pen, *at, size + 7.5, faded(night::star(), 0.95), false);
            } else if self.hover == Some(Hover::Star(index)) {
                self.ring(pen, *at, size + 6.5, faded(night::star(), 0.6), false);
            }
        }
    }

    /// The title of the note in focus, where it covers the least of its figure. The place is
    /// worked out for the end of the flight, so the title does not jump on the way.
    fn paint_title(&self, pen: &mut Pen<'_>, stars: &[(Point2, Point2, f32)], taken: &mut Taken) {
        let Some(focus) = self.open().filter(|_| self.reveal > 0.01) else {
            return;
        };
        let note = &self.galaxy.notes[focus.note];
        let region = &self.galaxy.land.leaves[note.leaf].name;
        let about = format!("{} · {region}", note.kind.words());
        let ink = Ink::new(14.0, faded(night::title(), 0.95 * self.reveal)).strong();
        let small = Ink::new(11.5, faded(night::about(), 0.8 * self.reveal));
        let half = pen
            .measure(&note.title, ink)
            .max(pen.measure(&about, small))
            * 0.5
            + 6.0;
        let mut figure = Taken::default();
        let spot = |from: Point2| from.map(|side| side * focus.k);
        for dot in &focus.figure.dots {
            let [x, y] = spot(dot.from);
            figure.0.push([x - 34.0, y - 12.0, x + 34.0, y + 24.0]);
            let [px, py] = spot(
                dot.parent
                    .map_or([0.0, 0.0], |parent| focus.figure.dots[parent].from),
            );
            for step in 1..5 {
                let (x, y) = (mix(px, x, step as f32 / 5.0), mix(py, y, step as f32 / 5.0));
                figure.0.push([x - 3.0, y - 3.0, x + 3.0, y + 3.0]);
            }
        }
        for tie in &note.ties {
            let to = self.galaxy.notes[tie.note].at;
            let curve = bent([0.0, 0.0], spot([to[0] - note.at[0], to[1] - note.at[1]]));
            let length = (curve[3][0]).hypot(curve[3][1]).max(1.0);
            for step in 1..14 {
                let [x, y] = on_curve(curve, (step as f32 * 18.0 / length).min(1.0));
                figure.0.push([x - 1.5, y - 1.5, x + 1.5, y + 1.5]);
            }
        }
        let size = radius(note, focus.k / (self.camera.k / self.zoom)) * 1.9;
        let top = (0..9)
            .flat_map(|step| {
                let away = size + 14.0 + step as f32 * 22.0;
                [-away - 36.0, away]
            })
            .min_by(|a, b| {
                let cost =
                    |top: f32| figure.overlap([-half, top, half, top + 36.0]) + top.abs() * 1.7;
                cost(*a).total_cmp(&cost(*b))
            })
            .unwrap_or(-60.0);
        // From far away it is beside the note, and goes to its place with the camera.
        let near = if top < 0.0 { -48.0 } else { 14.0 };
        let there = (self.camera.k / focus.k).clamp(0.0, 1.0);
        let [x, y] = self.place(note.at);
        let y = y + mix(near, top, there);
        // The Stars are there before the title takes its place, and the title never covers one.
        for (at, _, there) in stars.iter().filter(|(_, _, there)| *there > 0.0) {
            let around = 9.0 * there;
            taken.0.push([
                at[0] - around,
                at[1] - around,
                at[0] + around,
                at[1] + around,
            ]);
        }
        taken.0.push([x - half, y, x + half, y + 36.0]);
        // What still goes under it is cut around the words.
        let plate = Rect::new(x - half, y + 1.0, half * 2.0, 35.0);
        pen.fill_round(plate, 6.0, faded(night::line_plate(), 0.9 * self.reveal));
        pen.write(&note.title, [x, y + 14.0], ink, Align::Centre, None);
        pen.write(&about, [x, y + 31.0], small, Align::Centre, None);
    }

    /// The kind of each Star, where it fits; the pointer tells the rest.
    fn paint_star_words(
        &self,
        pen: &mut Pen<'_>,
        stars: &[(Point2, Point2, f32)],
        taken: &mut Taken,
    ) {
        let Some(focus) = self.open().filter(|focus| focus.leaving.is_none()) else {
            return;
        };
        let note: &Note = &self.galaxy.notes[focus.note];
        let mut order: Vec<usize> = (0..stars.len()).collect();
        // What asks for repair is named first.
        order.sort_by_key(|star| {
            let chosen = self.star == Some(*star) || self.hover == Some(Hover::Star(*star));
            let state = note.stars.get(*star).map(|star| broken(star.state));
            (!chosen, state != Some(true), *star)
        });
        for index in order {
            let (at, _, there) = stars[index];
            let shown = ((there - 0.35) / 0.65).clamp(0.0, 1.0);
            let Some(star) = note.stars.get(index).filter(|_| shown > 0.6) else {
                continue;
            };
            let color = if broken(star.state) {
                night::amber_text()
            } else {
                night::about()
            };
            let ink = Ink::new(10.5, faded(color, 0.72 * shown)).mono();
            let half = pen.measure(&star.kind, ink) * 0.5;
            let size = self.star_size(index, 1.0);
            let [x, y] = at;
            let spots = [
                [x - half, y + size + 9.0],
                [x - half, y - size - 22.0],
                [x + size + 12.0, y - 6.5],
                [x - size - 12.0 - half * 2.0, y - 6.5],
            ];
            for [left, top] in spots {
                let area = [left - 2.0, top, left + half * 2.0 + 2.0, top + 13.0];
                if taken.take(area) {
                    let plate = Rect::new(area[0], area[1], area[2] - area[0], 13.0);
                    pen.fill_round(plate, 3.0, faded(night::line_plate(), 0.8 * shown));
                    pen.write(&star.kind, [left, top + 10.0], ink, Align::Left, None);
                    break;
                }
            }
        }
    }

    // -------------------------------------------------------------- what was read

    /// How far the mark of the note in this place of the order is there.
    fn marked(&self, reading: &Reading, place: usize, before: f32, takes: f32) -> f32 {
        if motion::reduced_motion() {
            return 1.0;
        }
        let passed = self
            .at
            .saturating_duration_since(reading.since)
            .as_secs_f32()
            * 1_000.0;
        if self.at < reading.since {
            return 0.0;
        }
        ((passed - before - place as f32 * MARK_AFTER) / takes).clamp(0.0, 1.0)
    }

    /// The way from one note to the next in the order they were read. It moves only while the
    /// execution goes on.
    fn paint_trail(&self, pen: &mut Pen<'_>) {
        let Some((reading, running)) = &self.reading else {
            return;
        };
        let color = faded(night::trail(), 0.75 * (1.0 - self.reveal * 0.85));
        let (on, off) = (5.0, 5.0);
        let moved = if *running && !motion::reduced_motion() {
            (self.clock * 1_000.0 / 60.0) % (on + off)
        } else {
            0.0
        };
        for (place, pair) in reading.notes.windows(2).enumerate() {
            let grown = ease_out_cubic(self.marked(reading, place + 1, 250.0, 260.0));
            if grown <= 0.0 {
                break;
            }
            let from = self.place(self.galaxy.notes[pair[0]].at);
            let to = self.place(self.galaxy.notes[pair[1]].at);
            let (x, y) = (to[0] - from[0], to[1] - from[1]);
            let length = x.hypot(y);
            // A step that is all out of the stage, or that would be a line of a mile.
            if length < 1.0 || length > 12_000.0 {
                continue;
            }
            let (x, y) = (x / length, y / length);
            let end = length * grown;
            let mut start = moved - (on + off);
            while start < end {
                let (a, b) = (start.max(0.0), (start + on).min(end));
                start += on + off;
                if b <= a {
                    continue;
                }
                let first = [from[0] + x * a, from[1] + y * a];
                if self.inside(first, 8.0) {
                    let last = [from[0] + x * b, from[1] + y * b];
                    pen.stroke(&[first, last], 1.4, color);
                }
            }
        }
    }

    /// The number of each note that was read, in its order.
    fn paint_marks(&self, pen: &mut Pen<'_>, taken: &mut Taken) {
        let Some((reading, _)) = &self.reading else {
            return;
        };
        let there = 1.0 - self.reveal * 0.6;
        // The notes themselves are never covered by the number of another.
        for note in &reading.notes {
            let [x, y] = self.place(self.galaxy.notes[*note].at);
            taken.0.push([x - 4.0, y - 4.0, x + 4.0, y + 4.0]);
        }
        for (place, note) in reading.notes.iter().enumerate() {
            let shown = self.marked(reading, place, 0.0, 220.0) * there;
            let [x, y] = self.place(self.galaxy.notes[*note].at);
            if shown <= 0.0 || !self.inside([x, y], 20.0) {
                continue;
            }
            let text = (place + 1).to_string();
            let radius = if text.len() > 2 { 10.0 } else { 7.5 };
            let around = |[x, y]: Point2| [x - radius, y - radius, x + radius, y + radius];
            let spots = [
                [x + 12.0, y - 12.0],
                [x - 12.0, y - 12.0],
                [x + 12.0, y + 12.0],
                [x - 12.0, y + 12.0],
            ];
            let free = spots.into_iter().find(|spot| taken.free(around(*spot)));
            let at = free.unwrap_or(spots[0]);
            pen.disc(at, radius, faded(night::trail_ground(), shown));
            self.ring(pen, at, radius, faded(night::trail(), shown), false);
            let ink = Ink::new(10.5, faded(night::trail_text(), shown)).strong();
            pen.write(&text, [at[0], at[1] + 3.8], ink, Align::Centre, None);
            taken.0.push(around(at));
        }
    }

    // -------------------------------------------------------------- between galaxies

    fn paint_galaxy_names(&self, pen: &mut Pen<'_>) {
        if !self.traveling {
            return;
        }
        let here = (&self.galaxy, [0.0, 0.0]);
        let other = self.other.as_ref().map(|(galaxy, away)| (galaxy, *away));
        for (galaxy, away) in std::iter::once(here).chain(other) {
            let [width, height] = galaxy.land.size;
            let zoom = self.camera.k / Camera::fit(galaxy.land.size, self.screen);
            let alpha = 1.0 - ramp(0.4, 0.8, zoom);
            if alpha <= 0.01 {
                continue;
            }
            let [x, y] = self.place([away[0] + width * 0.5, away[1] + height]);
            let ink = Ink::new(13.0, faded(night::title(), 0.9 * alpha)).strong();
            pen.write(&galaxy.name, [x, y + 22.0], ink, Align::Centre, None);
            if let Some(part) = galaxy.charted() {
                let ink = Ink::new(11.0, faded(night::region_inside(), 0.75 * alpha)).mono();
                let text = format!("Sky: {part} charted");
                pen.write(&text, [x, y + 39.0], ink, Align::Centre, None);
            }
        }
    }
}

/// A name with air between its letters, as the maps of the sky write their regions.
fn spaced(name: &str) -> String {
    if name.chars().count() > 20 {
        return name.to_owned();
    }
    let mut text = String::with_capacity(name.len() * 2);
    for (index, letter) in name.chars().enumerate() {
        if index > 0 {
            text.push('\u{2006}');
        }
        text.push(letter);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_takes_only_room_that_is_free() {
        let mut taken = Taken::default();
        assert!(taken.take([0.0, 0.0, 50.0, 20.0]));
        assert!(!taken.take([40.0, 10.0, 90.0, 30.0]));
        assert!(taken.take([50.0, 0.0, 90.0, 20.0]), "side by side is free");
        assert_eq!(taken.overlap([45.0, 0.0, 55.0, 10.0]), 100.0);
    }

    #[test]
    fn a_line_bends_but_begins_and_ends_on_its_notes() {
        let (from, to) = ([10.0, 20.0], [310.0, 20.0]);
        let curve = bent(from, to);
        assert_eq!(on_curve(curve, 0.0), from);
        assert_eq!(on_curve(curve, 1.0), to);
        let [x, y] = on_curve(curve, 0.5);
        assert!((x - 160.0).abs() < 0.01 && y > 30.0, "{x} {y}");
    }

    #[test]
    fn a_long_title_is_cut_between_letters() {
        assert_eq!(shortened("Checkpoint handoff", 28), "Checkpoint handoff");
        assert_eq!(shortened("Ação da fila de execução", 10), "Ação da f…");
    }
}
