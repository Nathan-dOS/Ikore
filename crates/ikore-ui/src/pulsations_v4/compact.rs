//! The strip of a project's last hours (`R74`): the same pulses in one line, ready for the
//! Home. What waits for the developer is stacked on top of its pulse, and only what runs now
//! is alive.

use std::rc::Rc;

use gpui::{AnyElement, IntoElement, canvas, div, prelude::*, px};
use ikore_core::persistence_service::WaitFor;

use super::history::{HOUR, Ms, Pulses, State};
use super::lanes::{self, Place};
use super::pen::{Align, Ink, Pen};
use super::timeline::{Span, clock, ticks};
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::Rect;
use crate::theme;

/// How much time the strip shows.
pub(crate) const REACH: Ms = 8 * HOUR;
/// A wait on top of its pulse, and the room between two of them.
const FLAG: f32 = 6.0;
const FLAG_GAP: f32 = 2.0;
const FOOT: f32 = 14.0;

/// One thing that waits, on the strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Flag {
    pub(crate) run: usize,
    pub(crate) since: Ms,
    pub(crate) wait: WaitFor,
    /// How many are under it, on the same stretch of time.
    pub(crate) level: usize,
}

/// What still waits, stacked: two that overlap in time never share a level.
pub(crate) fn flags(pulses: &Pulses, now: Ms) -> Vec<Flag> {
    let mut found: Vec<Flag> = pulses
        .runs
        .iter()
        .enumerate()
        .flat_map(|(index, run)| {
            run.data
                .agents
                .iter()
                .flat_map(|agent| &agent.waits)
                .filter(|wait| wait.end_ms.is_none() && wait.wait != WaitFor::Call)
                .map(move |wait| Flag {
                    run: index,
                    since: wait.start_ms.min(now),
                    wait: wait.wait,
                    level: 0,
                })
        })
        .collect();
    // Every one of them reaches the present, so each new one goes over the last.
    found.sort_by_key(|flag| (flag.since, flag.run));
    for (level, flag) in found.iter_mut().enumerate() {
        flag.level = level;
    }
    found
}

/// The strip, as wide as its place and `height` tall.
#[allow(dead_code, reason = "the Home of 4D5a puts it on each project")]
pub(crate) fn strip(pulses: Rc<Pulses>, now: Ms, height: f32, beat: f32) -> AnyElement {
    div()
        .debug_selector(|| "pulse-strip".into())
        .w_full()
        .h(px(height))
        .child(
            canvas(
                |_, _, _| (),
                move |area, _, window, cx| {
                    let width = f32::from(area.size.width);
                    let mut pen = Pen::new(window, cx, area);
                    paint(&mut pen, &pulses, now, [width, height], beat);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

pub(crate) fn paint(pen: &mut Pen<'_>, pulses: &Pulses, now: Ms, size: [f32; 2], beat: f32) {
    let [width, height] = size;
    let span = Span {
        from: (now - REACH) as f64,
        to: now as f64 + REACH as f64 * 0.03,
    };
    let x = |at: Ms| ((at as f64 - span.from) / span.length() * f64::from(width)) as f32;
    let base = height - FOOT;
    let flags = flags(pulses, now);
    let top = flags.len() as f32 * (FLAG + FLAG_GAP);
    let shown: Vec<usize> = (0..pulses.runs.len())
        .filter(|run| pulses.runs[*run].end_or(now) >= now - REACH)
        .collect();
    let most = shown.iter().map(|run| pulses.runs[*run].height()).max();
    let unit = ((base - top - 4.0) / most.unwrap_or(4).max(4) as f32).max(1.5);
    pen.layer(Rect::new(0.0, 0.0, width, height), |pen| {
        pen.fill(
            Rect::new(0.0, base, width, 1.0),
            faded(theme::text_muted(), 0.3),
        );
        for mark in ticks(span, width, now) {
            pen.fill(
                Rect::new(x(mark.at), base, 1.0, 4.0),
                faded(theme::text_muted(), 0.5),
            );
            let ink = Ink::new(10.0, theme::text_subtle()).mono();
            pen.write(
                &clock(mark.at),
                [x(mark.at) + 3.0, height - 2.0],
                ink,
                Align::Left,
                None,
            );
        }
        for index in shown {
            let run = &pulses.runs[index];
            let place = Place {
                base,
                unit,
                from: x(run.data.start_ms),
                to: x(run.end_or(now)),
                left: 0.0,
                right: width,
            };
            // The dot is only for what works now: a wait has its flag.
            let works = run.data.end_ms.is_none() && run.state_at(now) == State::Running;
            let beat = if works { beat } else { 0.0 };
            lanes::one(pen, run, &place, &x, now, false, theme::text(), beat);
        }
        for flag in &flags {
            let from = x(flag.since).max(0.0);
            let color = if flag.wait == WaitFor::Quota {
                theme::warning()
            } else {
                theme::needs()
            };
            let y = flag.level as f32 * (FLAG + FLAG_GAP);
            pen.fill_round(
                Rect::new(from, y, (x(now) - from).max(4.0), FLAG),
                2.0,
                faded(color, 0.85),
            );
        }
    });
}
