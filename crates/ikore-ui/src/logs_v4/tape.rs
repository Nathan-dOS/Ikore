//! What is a picture on the `Logs` screen: the tape of five tracks with the tokens under it, the
//! minimap of a run, the histogram of the week and the small line of a pattern (`R37`, `R34`).

use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Rgba, Window};

use super::data::{Book, Bucket, Level, Run, Track};
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::Rect;
use crate::pulsations_v4::history::{HOUR, MINUTE, Ms, SECOND};
use crate::pulsations_v4::pen::{Align, Ink, Pen};
use crate::pulsations_v4::timeline::{clock_seconds, day_name};
use crate::theme;

/// The column of the names of the tracks.
pub(crate) const LABELS: f32 = 92.0;
/// The line of the ruler.
pub(crate) const RULER: f32 = 20.0;
/// The height of one track.
pub(crate) const TRACK: f32 = 17.0;
pub(crate) const HEIGHT: f32 = 132.0;
const RIGHT: f32 = 10.0;

pub(crate) fn level_ink(level: Level) -> Rgba {
    match level {
        Level::Info => theme::text(),
        Level::Wait => theme::needs(),
        Level::Warn => theme::amber(),
        Level::Quota => theme::warning(),
        Level::Refused => theme::needs(),
        Level::Error => theme::danger(),
    }
}

/// The colour of the small marks of an event: what is quiet is grey.
pub(crate) fn mark_ink(level: Level) -> Rgba {
    match level {
        Level::Info => theme::text_muted(),
        other => level_ink(other),
    }
}

fn x_of(at: Ms, width: f32, from: Ms, to: Ms) -> f32 {
    let room = (width - LABELS - RIGHT).max(1.0);
    LABELS + (at - from) as f32 / (to - from).max(1) as f32 * room
}

/// The moment under a horizontal position of the tape.
pub(crate) fn moment_at(x: f32, width: f32, from: Ms, to: Ms) -> Ms {
    let room = (width - LABELS - RIGHT).max(1.0);
    from + ((x - LABELS) / room * (to - from) as f32) as Ms
}

/// Where the block of a step is on the tape.
pub(crate) fn step_rect(track: Track, at: Ms, span: Ms, width: f32, (from, to): (Ms, Ms)) -> Rect {
    let row = Track::ALL.iter().position(|of| *of == track).unwrap_or(0);
    let y = RULER + 4.0 + row as f32 * TRACK;
    let x = x_of(at, width, from, to);
    let end = x_of(at + span, width, from, to);
    Rect::new(x, y + 2.0, (end - x).max(2.5), TRACK - 5.0)
}

/// What the tape shows.
pub(crate) struct Tape {
    pub(crate) book: Rc<Book>,
    pub(crate) run: usize,
    pub(crate) window: (Ms, Ms),
    pub(crate) now: Ms,
    /// The stretch the blocks below are showing.
    pub(crate) band: Option<(Ms, Ms)>,
    pub(crate) selected: Option<u64>,
    pub(crate) hovered: Option<u64>,
    pub(crate) cursor: Option<Ms>,
    /// How far into its beat what runs is, from 0 to 1; `None` with reduced motion.
    pub(crate) beat: Option<f32>,
}

impl Tape {
    fn run(&self) -> Option<&Run> {
        self.book.runs.get(self.run)
    }

    /// The step under a position, the last drawn first.
    pub(crate) fn hit(&self, x: f32, y: f32, width: f32) -> Option<u64> {
        if x < LABELS {
            return None;
        }
        let run = self.run()?;
        run.blocks.iter().rev().find_map(|block| {
            let rect = step_rect(
                block.kind.track(),
                block.at,
                run.span_of(block, self.now),
                width,
                self.window,
            );
            let inside = x >= rect.x - 2.0
                && x <= rect.x + rect.w + 2.0
                && y >= rect.y - 2.0
                && y <= rect.y + rect.h + 2.0;
            inside.then_some(block.key)
        })
    }

    pub(crate) fn paint(&self, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(run) = self.run() else {
            return;
        };
        let mut pen = Pen::new(window, cx, area);
        let width = f32::from(area.size.width);
        let height = f32::from(area.size.height);
        let (from, to) = self.window;
        let tokens_top = RULER + 4.0 + Track::ALL.len() as f32 * TRACK + 4.0;
        let tokens_height = (height - tokens_top - 6.0).max(4.0);
        let base = tokens_top + tokens_height;

        // The names of the tracks and their lines.
        pen.fill(Rect::new(0.0, 0.0, LABELS, height), theme::surface());
        pen.upright(LABELS - 0.5, 0.0, height, 1.0, theme::border());
        let label = Ink::new(11.0, theme::text_muted());
        for (row, track) in Track::ALL.iter().enumerate() {
            let y = RULER + 4.0 + row as f32 * TRACK;
            pen.write(track.words(), [10.0, y + 12.0], label, Align::Left, None);
            pen.level(LABELS, width, y + TRACK, 1.0, faded(theme::border(), 0.6));
        }
        pen.write("tokens", [10.0, base - 3.0], label, Align::Left, None);

        let clip = Rect::new(LABELS, 0.0, (width - LABELS).max(0.0), height);
        let live = run.live();
        pen.layer(clip, |pen| {
            self.ruler(pen, run, width, height);
            for turn in &run.turns {
                let x = x_of(turn.start, width, from, to);
                if x >= LABELS && x <= width {
                    pen.upright(x, RULER, tokens_top, 1.0, faded(theme::text_muted(), 0.35));
                }
            }
            if let Some((first, last)) = self.band {
                let a = x_of(first, width, from, to).max(LABELS);
                let b = x_of(last, width, from, to).min(width);
                if b > a {
                    pen.fill(
                        Rect::new(a, RULER, b - a, height - RULER),
                        faded(theme::accent(), 0.07),
                    );
                    pen.fill(
                        Rect::new(a, height - 3.0, b - a, 2.0),
                        faded(theme::accent(), 0.35),
                    );
                }
            }
            self.steps(pen, run, width);
            // Tokens of each turn: nothing where no CLI measured it.
            let most = run.turns.iter().filter_map(|turn| turn.tokens).max();
            pen.level(LABELS, width, base, 1.0, faded(theme::border(), 0.8));
            if let Some(most) = most.filter(|most| *most > 0) {
                for turn in &run.turns {
                    let Some(tokens) = turn.tokens else {
                        continue;
                    };
                    let end = run.turn_end(turn, self.now);
                    let a = x_of(turn.start, width, from, to).max(LABELS);
                    let b = x_of(end, width, from, to);
                    if b <= a {
                        continue;
                    }
                    let tall = tokens as f32 / most as f32 * (tokens_height - 2.0);
                    let future = self.cursor.is_some_and(|at| turn.start > at);
                    let ink = faded(theme::text(), if future { 0.08 } else { 0.22 });
                    pen.fill(Rect::new(a, base - tall, (b - a - 1.0).max(1.5), tall), ink);
                }
            } else {
                pen.write(
                    "not measured",
                    [LABELS + 8.0, base - 3.0],
                    Ink::new(10.5, theme::text_subtle()),
                    Align::Left,
                    None,
                );
            }
            // The cursor of the replay, or the present.
            if let Some(at) = self.cursor {
                let x = x_of(at, width, from, to);
                if x >= LABELS && x <= width {
                    pen.upright(x, RULER - 6.0, height, 2.0, theme::accent());
                    pen.disc([x, RULER - 6.0], 4.0, theme::accent());
                }
            } else if live {
                let x = x_of(self.now, width, from, to);
                if x >= LABELS && x <= width {
                    pen.upright(x, RULER - 4.0, height, 1.5, faded(theme::running(), 0.8));
                }
            }
        });
        pen.strokes();
    }

    /// Ticks relative to the start of the run.
    fn ruler(&self, pen: &mut Pen<'_>, run: &Run, width: f32, height: f32) {
        let (from, to) = self.window;
        let span = (to - from).max(1) as f32;
        let ms_per_px = span / (width - LABELS - RIGHT).max(1.0);
        let step = [
            SECOND,
            5 * SECOND,
            10 * SECOND,
            15 * SECOND,
            30 * SECOND,
            MINUTE,
            2 * MINUTE,
            5 * MINUTE,
            10 * MINUTE,
            15 * MINUTE,
            30 * MINUTE,
            HOUR,
        ]
        .into_iter()
        .find(|step| *step as f32 / ms_per_px >= 80.0)
        .unwrap_or(HOUR);
        let start = run.data.start_ms;
        let mut at = start;
        // A zoom far into the run skips what is off the left.
        if from > start {
            at = start + (from - start) / step * step;
        }
        while at <= to {
            let x = x_of(at, width, from, to);
            if x >= LABELS {
                pen.upright(x, RULER - 4.0, height, 1.0, faded(theme::border(), 0.9));
                let first = at == start;
                let words = if first {
                    clock_seconds(start)
                } else {
                    // To the second, so two ticks never read the same.
                    format!("+{}", super::data::elapsed(at - start))
                };
                let ink = if first {
                    Ink::new(10.5, theme::text()).mono().strong()
                } else {
                    Ink::new(10.5, theme::text_muted()).mono()
                };
                // A name that would be cut at the edge is left out, not shortened.
                if x + 3.0 + pen.measure(&words, ink) <= width - RIGHT {
                    pen.write(&words, [x + 3.0, 14.0], ink, Align::Left, None);
                }
            }
            at += step;
        }
    }

    fn steps(&self, pen: &mut Pen<'_>, run: &Run, width: f32) {
        let live = run.live();
        for block in &run.blocks {
            if block.at > self.now + 50 {
                continue;
            }
            let running = live && block.meta == "running";
            let span = run.span_of(block, self.now);
            let rect = step_rect(block.kind.track(), block.at, span, width, self.window);
            if rect.x > width || rect.x + rect.w < LABELS {
                continue;
            }
            let future = self.cursor.is_some_and(|at| block.at > at);
            let selected = self.selected == Some(block.key);
            let hovered = self.hovered == Some(block.key);
            pen.through(if future { 0.28 } else { 1.0 }, |pen| {
                if matches!(block.level, Level::Wait | Level::Quota) {
                    let ink = level_ink(block.level);
                    pen.fill_round(rect, 3.0, faded(ink, 0.12));
                    pen.hatch(rect, faded(ink, 0.8));
                } else {
                    let ink = if running {
                        theme::running()
                    } else if block.level == Level::Info {
                        let strength = if block.kind.track() == Track::Talk {
                            0.32
                        } else {
                            0.5
                        };
                        faded(theme::text(), strength)
                    } else {
                        level_ink(block.level)
                    };
                    pen.fill_round(rect, 3.0, ink);
                }
                if running && let Some(beat) = self.beat {
                    let strength = 0.3 + 0.4 * beat;
                    pen.outline(
                        Rect::new(rect.x - 1.5, rect.y - 1.5, rect.w + 3.0, rect.h + 3.0),
                        4.0,
                        2.0,
                        faded(theme::running(), strength),
                    );
                }
                if selected {
                    pen.outline(
                        Rect::new(rect.x - 2.0, rect.y - 2.0, rect.w + 4.0, rect.h + 4.0),
                        4.0,
                        2.0,
                        theme::accent(),
                    );
                } else if hovered {
                    pen.outline(
                        Rect::new(rect.x - 1.5, rect.y - 1.5, rect.w + 3.0, rect.h + 3.0),
                        4.0,
                        1.3,
                        faded(theme::accent(), 0.7),
                    );
                }
                if rect.w > 46.0 && block.kind == super::data::Kind::Command {
                    let ink = if block.level == Level::Info {
                        theme::surface()
                    } else {
                        theme::canvas()
                    };
                    pen.write(
                        &block.title,
                        [rect.x + 3.0, rect.y + rect.h - 3.0],
                        Ink::new(10.0, ink).mono(),
                        Align::Left,
                        Some(rect.w - 6.0),
                    );
                }
            });
        }
    }
}

/// A row of the minimap: its estimated height and, for a block, its level, whether it is
/// still to come in a replay, and its key.
pub(crate) type MiniRow = (f32, Option<(Level, bool, u64)>);

/// The blocks of a run as short marks down the side, with what is on screen framed.
pub(crate) struct Minimap {
    pub(crate) rows: Vec<MiniRow>,
    /// The first row on screen and how many are.
    pub(crate) seen: (usize, usize),
    pub(crate) selected: Option<u64>,
}

impl Minimap {
    fn total(&self) -> f32 {
        self.rows.iter().map(|row| row.0).sum::<f32>().max(1.0)
    }

    /// The row at a fraction of the height.
    pub(crate) fn row_at(&self, fraction: f32) -> usize {
        let aim = fraction.clamp(0.0, 1.0) * self.total();
        let mut passed = 0.0;
        for (index, row) in self.rows.iter().enumerate() {
            passed += row.0;
            if passed >= aim {
                return index;
            }
        }
        self.rows.len().saturating_sub(1)
    }

    pub(crate) fn paint(&self, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut pen = Pen::new(window, cx, area);
        let width = f32::from(area.size.width);
        let height = f32::from(area.size.height);
        pen.fill_round(
            Rect::new(0.0, 0.0, width, height),
            5.0,
            faded(theme::border(), 0.6),
        );
        let total = self.total();
        let mut y = 0.0;
        let (first, count) = self.seen;
        let (mut top, mut bottom) = (0.0, 0.0);
        for (index, (tall, block)) in self.rows.iter().enumerate() {
            let at = y / total * height;
            let size = (tall / total * height - 1.0).max(2.0);
            if index == first {
                top = at;
            }
            if index + 1 == first + count {
                bottom = at + size;
            }
            if let Some((level, quiet, key)) = block {
                let ink = if *level == Level::Info {
                    faded(theme::text(), if *quiet { 0.14 } else { 0.3 })
                } else {
                    level_ink(*level)
                };
                pen.fill(Rect::new(1.5, at, width - 3.0, size.min(6.0)), ink);
                if self.selected == Some(*key) {
                    pen.fill(Rect::new(0.0, at - 1.0, width, 3.0), theme::accent());
                }
            }
            y += tall;
        }
        if bottom > top {
            pen.outline(
                Rect::new(0.0, top, width, (bottom - top).max(6.0)),
                3.0,
                1.0,
                faded(theme::accent(), 0.8),
            );
        }
        pen.strokes();
    }
}

/// The events of the week, one bar an hour, stacked by level.
pub(crate) struct Hours {
    pub(crate) from: Ms,
    pub(crate) buckets: Vec<Bucket>,
    pub(crate) now: Ms,
    pub(crate) hovered: Option<usize>,
    pub(crate) chosen: Option<(Ms, Ms)>,
}

/// Where the bars start and end, and the room of the names of the days.
const PAD: f32 = 4.0;
const DAYS: f32 = 18.0;

/// The hour under a horizontal position.
pub(crate) fn hour_at(x: f32, width: f32, hours: usize) -> usize {
    let bar = (width - PAD * 2.0) / hours.max(1) as f32;
    (((x - PAD) / bar.max(0.1)).floor().max(0.0) as usize).min(hours.saturating_sub(1))
}

/// The moment under a horizontal position of the histogram.
pub(crate) fn hour_moment(x: f32, width: f32, from: Ms, now: Ms) -> Ms {
    let part = ((x - PAD) / (width - PAD * 2.0).max(1.0)).clamp(0.0, 1.0);
    from + (part * (now - from) as f32) as Ms
}

/// Whether the name of a day has room under it. The first day of the week is what is left of it,
/// narrower as today goes on, and half a name says nothing.
fn name_fits(name: &str, room: f32) -> bool {
    // The letters of a terminal are all this wide, at 11 px.
    const LETTER: f32 = 6.7;
    name.chars().count() as f32 * LETTER + 6.0 <= room
}

impl Hours {
    pub(crate) fn paint(&self, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut pen = Pen::new(window, cx, area);
        let width = f32::from(area.size.width);
        let height = f32::from(area.size.height);
        let count = self.buckets.len().max(1);
        let bar = (width - PAD * 2.0) / count as f32;
        let floor = height - DAYS;
        let most = self
            .buckets
            .iter()
            .map(Bucket::total)
            .max()
            .unwrap_or(0)
            .max(4) as f32;
        let x = |at: Ms| PAD + (at - self.from) as f32 / HOUR as f32 * bar;

        // The days, one in two shaded, each with its name under it.
        let mut day = crate::pulsations_v4::timeline::day_start(self.from);
        while day < self.now {
            let next = crate::pulsations_v4::timeline::next_day(day);
            let left = x(day.max(self.from));
            let right = x(next).min(width);
            if (day / (24 * HOUR)) % 2 == 0 {
                pen.fill(
                    Rect::new(left, 0.0, right - left, floor),
                    faded(theme::text(), 0.025),
                );
            }
            if day >= self.from {
                pen.upright(left.round(), 0.0, floor, 1.0, theme::border());
            }
            let today = day + 24 * HOUR > self.now;
            let ink = if today {
                theme::text()
            } else {
                theme::text_muted()
            };
            let name = day_name(day.max(self.from), self.now);
            let style = Ink::new(11.0, ink).mono();
            if today {
                // Early in the day its column is narrow: the name ends at the edge instead.
                pen.write(
                    &name,
                    [width - 3.0, height - 5.0],
                    style,
                    Align::Right,
                    None,
                );
            } else if name_fits(&name, right - left) {
                pen.write(&name, [left + 4.0, height - 5.0], style, Align::Left, None);
            }
            day = next;
        }
        for (index, bucket) in self.buckets.iter().enumerate() {
            let mut y = floor;
            let left = PAD + index as f32 * bar;
            for level in Level::ALL {
                let events = bucket.counts[level.index()];
                if events == 0 {
                    continue;
                }
                let tall = events as f32 / most * (floor - 14.0);
                let ink = match level {
                    Level::Info => faded(theme::text(), 0.2),
                    Level::Wait => faded(theme::needs(), 0.45),
                    other => faded(level_ink(other), 0.9),
                };
                pen.fill(
                    Rect::new(left + 0.5, y - tall, (bar - 1.0).max(1.0), tall),
                    ink,
                );
                y -= tall;
            }
            if self.hovered == Some(index) {
                pen.fill(
                    Rect::new(left, 0.0, bar, floor),
                    faded(theme::accent(), 0.14),
                );
            }
        }
        // The height of the tallest hour, when there is any.
        if self.buckets.iter().any(|bucket| bucket.total() > 0) {
            pen.write(
                &(most as u32).to_string(),
                [width - 6.0, 11.0],
                Ink::new(10.5, theme::text_subtle()).mono(),
                Align::Right,
                None,
            );
        }
        if let Some((from, to)) = self.chosen {
            let a = x(from.max(self.from));
            let b = x(to.min(self.now)).max(a);
            pen.fill(
                Rect::new(a, 0.0, b - a, floor),
                faded(theme::accent(), 0.12),
            );
            pen.fill(Rect::new(a, 0.0, 1.5, floor), theme::accent());
            pen.fill(Rect::new(b, 0.0, 1.5, floor), theme::accent());
        }
        pen.fill(
            Rect::new(width - PAD - 1.0, 0.0, 1.5, floor),
            faded(theme::running(), 0.7),
        );
        pen.level(0.0, width, height - 0.5, 1.0, theme::border());
        pen.strokes();
    }
}

/// The times of a pattern over the last seven days.
pub(crate) const SPARK: (f32, f32) = (128.0, 22.0);

pub(crate) fn paint_spark(
    marks: &[(Ms, Level)],
    now: Ms,
    area: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut pen = Pen::new(window, cx, area);
    let (width, height) = SPARK;
    let from = now - super::data::WEEK;
    pen.level(0.0, width, height - 2.0, 1.0, theme::border_strong());
    for (at, level) in marks.iter().take(120) {
        let x = 2.0 + (at - from).max(0) as f32 / super::data::WEEK as f32 * (width - 4.0);
        pen.upright(x, height - 12.0, height - 2.0, 1.5, mark_ink(*level));
    }
    pen.strokes();
}

#[cfg(test)]
mod tests {
    use super::name_fits;

    /// The first day of the week is narrower in the afternoon: its name is whole or not there.
    #[test]
    fn a_day_with_no_room_for_its_name_has_none() {
        let hour = 4.4;
        assert!(name_fits("Thu 17", 13.0 * hour));
        assert!(!name_fits("Thu 17", 9.0 * hour));
        assert!(name_fits("yesterday", 24.0 * hour));
    }
}
