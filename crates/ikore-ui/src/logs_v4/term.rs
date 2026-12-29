//! The raw output of a run played back (`N207`, `QL6`): what the CLI printed, at the pace it
//! came, in the letters of the dock's console. Only what a terminal would show is kept: colours
//! become tones, a carriage return writes over its line and the rest of the control codes go.

use std::rc::Rc;

use gpui::{AnyElement, Context, Rgba, div, prelude::*, px, rgb, uniform_list};
use ikore_core::persistence_service::LogFrame;

use super::data::Tone;
use crate::app_model::AppModel;
use crate::pulsations_v4::history::Ms;
use crate::pulsations_v4::timeline::clock_seconds;
use crate::theme;

const LINE: f32 = 19.0;
const TIME: f32 = 74.0;
/// A terminal is dark in both themes.
const GROUND: u32 = 0x0a0d12;
const INK: u32 = 0xd6dde8;
const QUIET: u32 = 0x4a5566;

/// One line of the recording, with when its first character came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TermLine {
    pub(crate) elapsed: Ms,
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

fn tone_of_colour(code: &str, current: Tone) -> Tone {
    code.split(';').fold(current, |tone, part| match part {
        "" | "0" | "39" => Tone::Plain,
        "31" | "91" => Tone::Bad,
        "32" | "92" => Tone::Good,
        "33" | "93" => Tone::Warn,
        "36" | "96" => Tone::Prompt,
        "2" | "90" => Tone::Muted,
        _ => tone,
    })
}

/// The lines of a recording.
pub(crate) fn lines(frames: &[LogFrame]) -> Vec<TermLine> {
    let mut lines = Vec::new();
    let mut text = String::new();
    let mut started: Option<Ms> = None;
    let mut tone = Tone::Plain;
    let mut line_tone = Tone::Plain;
    // A code may be cut between two pieces, and so may the two ends of a line.
    let mut escape: Option<String> = None;
    let mut returned = false;
    for frame in frames {
        let at = Ms::try_from(frame.elapsed_ms).unwrap_or(Ms::MAX);
        for letter in frame.text.chars() {
            if let Some(code) = &mut escape {
                code.push(letter);
                let finished = match code.chars().next() {
                    Some('[') => code.len() > 1 && ('\u{40}'..='\u{7e}').contains(&letter),
                    Some(']') => letter == '\u{7}' || code.ends_with("\u{1b}\\"),
                    _ => true,
                };
                if finished {
                    if code.starts_with('[') && letter == 'm' {
                        tone = tone_of_colour(&code[1..code.len() - 1], tone);
                    }
                    escape = None;
                }
                continue;
            }
            match letter {
                '\u{1b}' => escape = Some(String::new()),
                // Alone, it writes over the line; before a newline, it only ends it.
                '\r' => returned = true,
                '\n' => {
                    returned = false;
                    lines.push(TermLine {
                        elapsed: started.unwrap_or(at),
                        text: std::mem::take(&mut text),
                        tone: line_tone,
                    });
                    started = None;
                    line_tone = Tone::Plain;
                }
                '\t' => {
                    if std::mem::take(&mut returned) {
                        text.clear();
                    }
                    text.push_str("    ");
                }
                '\u{8}' => {
                    text.pop();
                }
                letter if letter.is_control() => {}
                letter => {
                    if std::mem::take(&mut returned) {
                        text.clear();
                    }
                    if started.is_none() {
                        started = Some(at);
                        line_tone = tone;
                    }
                    text.push(letter);
                }
            }
        }
    }
    if !text.is_empty() {
        lines.push(TermLine {
            elapsed: started.unwrap_or(0),
            text,
            tone: line_tone,
        });
    }
    lines
}

fn dark_palette() -> Option<&'static crate::appearance::profiles::Palette> {
    let look = crate::appearance::profiles::active();
    (!look.is_v4()).then(|| look.in_mode(theme::ThemeMode::Dark).palette())
}

fn ink(tone: Tone) -> Rgba {
    if let Some(p) = dark_palette() {
        return rgb(match tone {
            Tone::Plain => p.text,
            Tone::Muted => p.subtle,
            Tone::Good | Tone::Added => p.success,
            Tone::Bad | Tone::Removed => p.danger,
            Tone::Warn => p.warning.word,
            Tone::Prompt => p.accent,
        });
    }
    rgb(match tone {
        Tone::Plain => INK,
        Tone::Muted => 0x6b7787,
        Tone::Good | Tone::Added => 0x4ade80,
        Tone::Bad | Tone::Removed => 0xff7b72,
        Tone::Warn => 0xf2c66d,
        Tone::Prompt => 0x22d3ee,
    })
}

/// The recording up to the cursor, or all of it.
pub(crate) fn view(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let palette = dark_palette();
    let quiet = rgb(palette.map_or(QUIET, |p| p.subtle));
    let ground = || {
        div()
            .id("logs-terminal")
            .debug_selector(|| "logs-terminal".into())
            .size_full()
            .bg(rgb(palette.map_or(GROUND, |p| p.bg)))
            .text_color(ink(Tone::Plain))
            .font_family(theme::terminal_font())
            .text_size(px(12.5))
            .line_height(px(LINE))
    };
    let Some(run) = state.run() else {
        return ground().into_any_element();
    };
    let Some((of, lines)) = state
        .recording
        .as_ref()
        .filter(|(of, _)| *of == run.data.id)
        .map(|(of, lines)| (of.clone(), Rc::clone(lines)))
    else {
        let words = if state.recording_task.is_some() {
            "Reading the recording…"
        } else {
            "No recording of this run."
        };
        return ground()
            .px(px(16.0))
            .py(px(10.0))
            .text_color(quiet)
            .child(words)
            .into_any_element();
    };
    let _ = of;
    if lines.is_empty() {
        return ground()
            .px(px(16.0))
            .py(px(10.0))
            .text_color(quiet)
            .child("The app no longer keeps the raw output of this run. What it did is in Blocks.")
            .into_any_element();
    }
    let start = run.data.start_ms;
    let limit = state.cursor.map(|at| at - start);
    let shown = limit.map_or(lines.len(), |limit| {
        lines.partition_point(|line| line.elapsed <= limit)
    });
    let playing = state.playing.is_some();
    let live = run.live() && state.cursor.is_none();
    let caret = live || playing;
    // A CLI that names its model after itself says it once.
    let (cli, model) = (run.cli(), run.model());
    let tool = if cli == model {
        cli
    } else {
        format!("{cli} · {model}")
    };
    let header = [
        format!("{tool} · {} · {}", run.data.agent, run.label()),
        "recorded by the app; the output comes back as the CLI showed it".to_owned(),
    ];
    let count = header.len() + 1 + shown + usize::from(caret);
    // The end is followed only as lines come, and only by who was at it.
    let before = state.term_shown.replace(count);
    if (playing || live || limit.is_some()) && count > 0 && count != before {
        let at_end = {
            let scroll = state.term_scroll.0.borrow();
            let handle = &scroll.base_handle;
            -handle.offset().y >= handle.max_offset().height - px(LINE * 3.0)
        };
        if before == 0 || count < before || at_end {
            state
                .term_scroll
                .scroll_to_item(count - 1, gpui::ScrollStrategy::Bottom);
        }
    }
    let list = uniform_list(
        "logs-terminal-lines",
        count,
        cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
            range
                .map(|index| {
                    let row = div()
                        .h(px(LINE))
                        .px(px(16.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0));
                    let Some(line) = index
                        .checked_sub(header.len() + 1)
                        .and_then(|at| lines.get(at))
                        .filter(|_| index < header.len() + 1 + shown)
                    else {
                        if let Some(words) = header.get(index) {
                            return row.text_color(ink(Tone::Muted)).child(words.clone());
                        }
                        if index == header.len() {
                            return row;
                        }
                        return row
                            .child(div().w(px(TIME)))
                            .child(div().w(px(8.0)).h(px(15.0)).bg(ink(Tone::Plain)));
                    };
                    let at = index - header.len() - 1;
                    let second = |line: &TermLine| (start + line.elapsed) / 1_000;
                    let new_time = at == 0 || second(&lines[at - 1]) != second(line);
                    row.child(
                        div()
                            .w(px(TIME))
                            .flex_shrink_0()
                            .text_color(quiet)
                            .when(new_time, |time| {
                                time.child(clock_seconds(start + line.elapsed))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(ink(line.tone))
                            .child(line.text.clone()),
                    )
                })
                .collect()
        }),
    )
    .track_scroll(state.term_scroll.clone())
    .size_full()
    .py(px(10.0));
    ground().child(list).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(elapsed_ms: u64, text: &str) -> LogFrame {
        LogFrame {
            elapsed_ms,
            error_stream: false,
            text: text.into(),
        }
    }

    #[test]
    fn a_line_end_cut_between_two_pieces_keeps_its_line() {
        let found = lines(&[frame(0, "whole line\r"), frame(1, "\nnext\r\n")]);
        let said: Vec<_> = found.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(said, ["whole line", "next"]);
    }

    #[test]
    fn control_codes_become_tones_and_a_return_writes_over_its_line() {
        let found = lines(&[
            frame(0, "\u{1b}[36m$ cargo test\u{1b}[0m\r\n"),
            frame(5, "building 10%\rbuilding 90%\r\n\u{1b}[3"),
            frame(9, "1mFAIL one\u{1b}[0m\r\nlast\u{1b}]0;title\u{7}"),
        ]);
        assert_eq!(
            found
                .iter()
                .map(|line| (line.elapsed, line.text.as_str(), line.tone))
                .collect::<Vec<_>>(),
            vec![
                (0, "$ cargo test", Tone::Prompt),
                (5, "building 90%", Tone::Plain),
                (9, "FAIL one", Tone::Bad),
                (9, "last", Tone::Plain),
            ]
        );
    }

    #[test]
    fn appearance_terminal_uses_the_dark_variant_in_both_modes_without_rewriting_ansi() {
        use crate::appearance::profiles::{self, Look, PROFILES};
        use crate::theme::ThemeMode;
        let _guard = theme::ThemeTestGuard::new();
        let source = "\x1b[31merror 🦀\x1b[0m\r\n\tvalue => 0";
        let recording = lines(&[frame(1, source)]);
        for profile in &PROFILES {
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let p = look.in_mode(ThemeMode::Dark).palette();
                for (tone, code) in [
                    (Tone::Plain, p.text),
                    (Tone::Muted, p.subtle),
                    (Tone::Bad, p.danger),
                    (Tone::Good, p.success),
                    (Tone::Warn, p.warning.word),
                    (Tone::Prompt, p.accent),
                ] {
                    assert_eq!(ink(tone), rgb(code), "{} {mode:?} {tone:?}", profile.id());
                }
                assert_eq!(recording, lines(&[frame(1, source)]));
            }
        }
    }
}
