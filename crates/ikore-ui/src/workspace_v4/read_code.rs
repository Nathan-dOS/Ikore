//! The readers that draw one row per line: code and source, diffs, the data tree, tables and
//! logs. All of them are virtual, so a file of 100,000 lines draws only what is in view.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontStyle, FontWeight, HighlightStyle,
    ListHorizontalSizingBehavior, Rgba, SharedString, StyledText, Window, div, prelude::*, px,
    uniform_list,
};
use ikore_core::workspace_reading::{Change, LineWriter};
use ikore_editor::data::{RowKind, tree_rows};
use ikore_editor::highlight::{Language, Token, highlight};
use ikore_editor::tables::{LogLevel, log_level};
use ikore_editor::{DiffMark, build_diff_rows};

use super::view::{agent_ink, changed_words};
use super::{
    BAND_MOVES, CODE_LINE, CURSOR_SLIDES, DATA_ROWS, FileKey, LINE_ENTERS, LINE_GLOWS, MARK_PULSES,
    TARGET_GLOWS, files, nav,
};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion::{ease_out_cubic, reduced_motion};
use crate::theme;
use crate::widgets::{icon, text_tooltip};

pub(crate) fn token_ink(token: Token) -> Rgba {
    match token {
        Token::Keyword => theme::purple(),
        Token::Type => theme::mix(theme::running(), theme::text(), 0.6),
        Token::Text => theme::success(),
        Token::Comment => theme::text_subtle(),
        Token::Number => theme::amber(),
        Token::Punct => theme::text_muted(),
        Token::Function => theme::accent(),
        Token::Property => theme::running(),
        Token::Attribute => theme::warning(),
        Token::Removed => theme::danger(),
    }
}

/// A line with its colours. Tabs take four spaces, and the colours move with them.
pub(crate) fn colored(line: &str, colors: &[(Range<usize>, Token)]) -> StyledText {
    marked(line, colors, &[]).0
}

/// A line with its colours and its marks, and where its tabs are.
pub(crate) fn marked(
    line: &str,
    colors: &[(Range<usize>, Token)],
    marks: &[(Range<usize>, Rgba)],
) -> (StyledText, Vec<usize>) {
    let mut text = String::with_capacity(line.len());
    let mut shifts: Vec<usize> = Vec::new();
    for (at, character) in line.char_indices() {
        if character == '\t' {
            text.push_str("    ");
            shifts.push(at);
        } else {
            text.push(character);
        }
    }
    let moved = |at: usize| at + shifts.iter().filter(|&&tab| tab < at).count() * 3;
    let highlights: Vec<(Range<usize>, HighlightStyle)> = colors
        .iter()
        .filter(|(range, _)| {
            range.end <= line.len()
                && range.start < range.end
                && line.is_char_boundary(range.start)
                && line.is_char_boundary(range.end)
        })
        .map(|(range, token)| {
            let style = HighlightStyle {
                color: Some(token_ink(*token).into()),
                font_style: (*token == Token::Comment).then_some(FontStyle::Italic),
                ..Default::default()
            };
            (moved(range.start)..moved(range.end), style)
        })
        .collect();
    // A space keeps the height of an empty line.
    if text.is_empty() {
        text.push(' ');
    }
    let marks: Vec<(Range<usize>, Rgba)> = marks
        .iter()
        .filter(|(range, _)| line.is_char_boundary(range.start) && line.is_char_boundary(range.end))
        .map(|(range, ground)| (moved(range.start)..moved(range.end), *ground))
        .collect();
    let highlights = super::pick::dressed(highlights, &marks);
    (StyledText::new(text).with_highlights(highlights), shifts)
}

fn number(value: Option<usize>, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .pr(px(10.0))
        .text_right()
        .text_color(theme::text_subtle())
        .children(value.map(|value| value.to_string()))
}

/// What the gutter of a file shows beside its lines.
struct Gutter {
    changed: Arc<HashSet<usize>>,
    authors: Option<Arc<Vec<LineWriter>>>,
    /// The text of each Star by the line it points at, and whether it is stale.
    stars: HashMap<usize, Vec<(String, String, bool)>>,
    arrived: Option<(Arc<HashSet<usize>>, std::time::Instant)>,
    writer: Option<String>,
    marks: super::pick::Marks,
    /// The line the holder wrote last, and when: where its caret rests.
    caret: Option<(usize, std::time::Instant)>,
    target: Option<(usize, std::time::Instant)>,
    band: Option<(usize, usize, gpui::Rgba)>,
    /// The Star just fixed, whose mark pulses.
    flashed: Option<String>,
    show_authors: bool,
    now: i64,
}

fn gutter(model: &mut AppModel, doc: &files::Doc) -> Gutter {
    let marks = model.ws_marks(&doc.key);
    let state = &mut model.workspace_v4;
    let key = doc.key.clone();
    let elsewhere = state.view_branch.is_some() && state.differs(&key.path);
    let changed = match state.heads.get(&key.path).cloned().filter(|_| !elsewhere) {
        Some(head) => {
            let cached = state
                .changed
                .get(&key.path)
                .filter(|(revision, _)| *revision == doc.revision)
                .map(|(_, lines)| Arc::clone(lines));
            cached.unwrap_or_else(|| {
                let lines = Arc::new(nav::new_lines(&head, &doc.text));
                state
                    .changed
                    .insert(key.path.clone(), (doc.revision.clone(), Arc::clone(&lines)));
                lines
            })
        }
        None => Arc::default(),
    };
    let mut stars: HashMap<usize, Vec<(String, String, bool)>> = HashMap::new();
    for note in state.notes.values() {
        for star in note.stars.values() {
            if star.path.as_deref() != Some(key.path.as_str()) {
                continue;
            }
            let symbol_line = star
                .symbol
                .as_deref()
                .and_then(|symbol| ikore_editor::outline::find_symbol(&doc.symbols, symbol))
                .map(|symbol| symbol.line);
            let Some(line) = symbol_line.or(star.line.map(|line| line as usize)) else {
                continue;
            };
            let words = note
                .words
                .get(&star.id)
                .cloned()
                .unwrap_or_else(|| star.text.clone());
            stars.entry(line - 1).or_default().push((
                star.id.clone(),
                words,
                star.state == ikore_core::sky_ui::SkyStarState::Stale,
            ));
        }
    }
    let holder = state.holder(&key).map(|holder| holder.agent.clone());
    let arrived = state
        .arrived
        .as_ref()
        .filter(|arrived| arrived.key == key && arrived.at.elapsed() < LINE_GLOWS)
        .map(|arrived| (Arc::new(arrived.lines.clone()), arrived.at));
    let caret = state
        .arrived
        .as_ref()
        .filter(|arrived| arrived.key == key && holder.is_some())
        .and_then(|arrived| Some((*arrived.lines.iter().max()?, arrived.at)));
    let target = state
        .target
        .as_ref()
        .filter(|target| target.key == key && target.at.elapsed() < TARGET_GLOWS)
        .map(|target| (target.line - 1, target.at));
    let band = state
        .band
        .as_ref()
        .filter(|(path, ..)| *path == key.path)
        .map(|(_, from, to, agent)| (*from, *to, agent_ink(agent)));
    Gutter {
        changed,
        authors: state.authors.get(&key.path).cloned().filter(|_| !elsewhere),
        stars,
        arrived,
        writer: holder,
        marks,
        caret,
        target,
        band,
        flashed: state
            .flashed_star
            .as_ref()
            .filter(|(_, at)| at.elapsed() < MARK_PULSES * 3)
            .map(|(id, _)| id.clone()),
        show_authors: state.show_authors,
        now: state.now(),
    }
}

fn writer_of(writer: Option<&LineWriter>) -> (Option<Rgba>, String, i64) {
    match writer {
        Some(LineWriter::Agent { name, at_ms }) => (Some(agent_ink(name)), name.clone(), *at_ms),
        Some(LineWriter::Developer) => (Some(theme::text_muted()), "you".into(), 0),
        _ => (None, String::new(), 0),
    }
}

fn code_row(
    doc: &files::Doc,
    gutter: &Gutter,
    at: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let colors = doc.colors.get(at).map_or(&[][..], Vec::as_slice);
    let line = doc.line(at);
    let (ink, name, when) = writer_of(gutter.authors.as_ref().and_then(|a| a.get(at)));
    let changed = gutter.changed.contains(&at);
    let first_of_run = gutter.show_authors
        && (at == 0 || writer_of(gutter.authors.as_ref().and_then(|a| a.get(at - 1))).1 != name);
    let stars = gutter.stars.get(&at);
    let in_band = gutter
        .band
        .is_some_and(|(from, to, _)| at >= from && at <= to);
    let mut row = div()
        .id(("ws-line", at))
        .h(px(CODE_LINE))
        .min_w_full()
        .flex()
        .items_center()
        .whitespace_nowrap()
        .relative();
    if in_band && let Some((from, _, ink)) = gutter.band {
        let tint = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .bg(theme::mix(ink, theme::surface(), 0.10));
        row = row.child(if reduced_motion() {
            tint.into_any_element()
        } else {
            tint.with_animation(
                ("ws-band", from * 100_000 + at),
                Animation::new(BAND_MOVES).with_easing(ease_out_cubic),
                |tint, part| tint.opacity(part),
            )
            .into_any_element()
        });
    }
    row = row
        .child(
            div()
                .w(px(3.0))
                .h_full()
                .flex_shrink_0()
                .when_some(changed.then(theme::success), |bar, color| bar.bg(color)),
        )
        .child(
            div()
                .w(px(3.0))
                .h_full()
                .ml(px(1.0))
                .flex_shrink_0()
                .when_some(ink, |bar, color| bar.bg(color)),
        );
    if gutter.show_authors {
        row = row.child(
            div()
                .w(px(116.0))
                .flex_shrink_0()
                .pl(px(6.0))
                .truncate()
                .text_size(px(10.5))
                .text_color(ink.unwrap_or_else(theme::text_subtle))
                .when(first_of_run && !name.is_empty(), |cell| {
                    let age = if when > 0 {
                        format!("{name} · {}", changed_words(when, gutter.now))
                    } else {
                        name.clone()
                    };
                    cell.child(age)
                }),
        );
    }
    let mark = div()
        .w(px(18.0))
        .flex_shrink_0()
        .flex()
        .justify_center()
        .when_some(stars, |cell, stars| {
            let stale = stars.iter().any(|(_, _, stale)| *stale);
            let count = stars.len();
            let words = stars
                .iter()
                .map(|(_, words, _)| words.clone())
                .collect::<Vec<_>>()
                .join("\n");
            let first = stars[0].0.clone();
            cell.child(
                div()
                    .id(("ws-star-mark", at))
                    .debug_selector(move || format!("ws-star-mark:{at}"))
                    .cursor_pointer()
                    .tooltip(text_tooltip(words))
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.ws_open_star(first.clone(), cx);
                    }))
                    .child(if count > 1 {
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if stale {
                                theme::amber()
                            } else {
                                theme::accent()
                            })
                            .child(count.to_string())
                            .into_any_element()
                    } else {
                        icon(
                            Icon::Star,
                            px(10.0),
                            if stale {
                                theme::amber()
                            } else {
                                theme::accent()
                            },
                        )
                        .into_any_element()
                    }),
            )
        });
    let mark = if gutter.flashed.as_ref().is_some_and(|flashed| {
        stars.is_some_and(|stars| stars.iter().any(|(id, _, _)| id == flashed))
    }) && !reduced_motion()
    {
        mark.with_animation(
            ("ws-mark-pulse", at),
            Animation::new(MARK_PULSES).with_easing(gpui::ease_in_out),
            |mark, part| mark.opacity(0.3 + 0.7 * (part * std::f32::consts::PI).sin().abs()),
        )
        .into_any_element()
    } else {
        mark.into_any_element()
    };
    // Both moves are told by the clock and not by an animation of the element: this row is
    // made again as the list scrolls and as the glow ends, and each time it would start over.
    let still = reduced_motion();
    let moved = |since: &std::time::Instant, lasts: std::time::Duration| {
        if still {
            1.0
        } else {
            ease_out_cubic((since.elapsed().as_secs_f32() / lasts.as_secs_f32()).min(1.0))
        }
    };
    let (styled, tabs) = marked(line, colors, &gutter.marks.over(at, 0, line.len()));
    let layout = styled.layout().clone();
    let mut code = div().pr(px(24.0)).child(styled);
    let arrived = gutter
        .arrived
        .as_ref()
        .filter(|(lines, _)| lines.contains(&at));
    if let Some((_, since)) = arrived {
        let part = moved(since, LINE_ENTERS);
        code = code.opacity(part).ml(px(-14.0 * (1.0 - part)));
    }
    if let (Some((line_at, since)), Some(writer)) = (&gutter.caret, &gutter.writer)
        && *line_at == at
    {
        // The name comes down with the line, once, and rests there until the next one.
        row = row.debug_selector(|| "ws-writer-row".into());
        let part = moved(since, CURSOR_SLIDES);
        code = code.flex().items_center().child(
            div().relative().h(px(CODE_LINE)).w_0().child(
                div()
                    .debug_selector(|| "ws-writer-caret".into())
                    .absolute()
                    .left(px(2.0))
                    .top(px(-CODE_LINE * (1.0 - part)))
                    .h(px(CODE_LINE))
                    .flex()
                    .items_center()
                    .child(div().w(px(2.0)).h(px(14.0)).bg(agent_ink(writer)))
                    .child(
                        div()
                            .ml(px(2.0))
                            .px(px(5.0))
                            .rounded(px(3.0))
                            .bg(agent_ink(writer))
                            .text_size(px(10.0))
                            .text_color(theme::surface())
                            .child(writer.clone()),
                    ),
            ),
        );
    }
    row = row
        .child(mark)
        .child(number(Some(at + 1), 44.0))
        .child(code);
    if let Some((_, since)) = arrived {
        let left = 1.0 - (since.elapsed().as_secs_f32() / LINE_GLOWS.as_secs_f32()).min(1.0);
        row = row.bg(theme::mix(theme::success(), theme::surface(), 0.16 * left));
    }
    if let Some((target, since)) = gutter.target
        && target == at
    {
        let left = 1.0 - (since.elapsed().as_secs_f32() / TARGET_GLOWS.as_secs_f32()).min(1.0);
        row = row.bg(theme::mix(
            theme::accent(),
            theme::surface(),
            0.08 + 0.2 * left,
        ));
    }
    super::pick::pickable(row, layout, line.to_owned(), (at, 0), tabs, cx).into_any_element()
}

/// Code, plain text, and the raw text of everything else.
pub(crate) fn source(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let count = doc.line_count();
    if count == 0 {
        return empty("This file is empty.");
    }
    let gutter = Rc::new(gutter(model, doc));
    // Glowing lines repaint until they rest.
    let glowing = gutter
        .arrived
        .as_ref()
        .map(|(_, at)| (*at, LINE_GLOWS))
        .or_else(|| gutter.target.map(|(_, at)| (at, TARGET_GLOWS)))
        .filter(|_| !reduced_motion());
    let drawn = Arc::clone(doc);
    let list = uniform_list(
        "ws-code",
        count,
        cx.processor(move |_, range: Range<usize>, _, cx| {
            range
                .map(|at| code_row(&drawn, &gutter, at, cx))
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(model.workspace_v4.line_scroll.clone())
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .with_width_from_item(Some(doc.longest_line()))
    .size_full();
    div()
        .id("ws-source")
        .debug_selector(|| "ws-source".into())
        // Scrolling by hand stops following the writer (`R47`).
        .on_scroll_wheel(cx.listener(|model, _, _, cx| {
            if model.workspace_v4.follow {
                model.workspace_v4.follow = false;
                cx.notify();
            }
        }))
        .flex_1()
        .min_h_0()
        .py(px(6.0))
        .font_family(theme::FONT_MONO)
        .text_size(px(12.5))
        .text_color(theme::text())
        .child(list)
        // Beside the list and not around it: what is in the list keeps its state as it ends.
        .children(glowing.map(|(since, lasts)| {
            div().absolute().size_0().with_animation(
                // Each glow is its own animation, so a later one repaints too.
                SharedString::from(format!("ws-glow:{since:?}")),
                Animation::new(lasts),
                |glow, _| glow,
            )
        }))
        .into_any_element()
}

pub(crate) fn empty(words: &'static str) -> AnyElement {
    div()
        .p(px(24.0))
        .text_size(px(13.0))
        .text_color(theme::text_subtle())
        .child(words)
        .into_any_element()
}

// ------------------------------------------------------------------ diffs

/// Lines of context kept around a change.
const CONTEXT: usize = 3;

#[derive(Debug, Clone)]
enum DiffRowView {
    Head {
        key: FileKey,
        path: String,
        added: usize,
        removed: usize,
        note: String,
    },
    Line {
        old: Option<usize>,
        new: Option<usize>,
        sign: char,
        text: String,
        colors: Vec<(Range<usize>, Token)>,
    },
    Gap {
        id: usize,
        count: usize,
    },
}

/// The unified rows of a change, equal stretches closed.
fn diff_rows(
    left: &str,
    right: &str,
    language: Language,
    open: &HashSet<usize>,
    first_gap: usize,
    out: &mut Vec<DiffRowView>,
) -> (usize, usize) {
    let rows = build_diff_rows(left, right);
    let old_colors = highlight(language, left);
    let new_colors = highlight(language, right);
    let color = |colors: &Vec<Vec<(Range<usize>, Token)>>, line: Option<usize>| {
        line.and_then(|line| colors.get(line - 1).cloned())
            .unwrap_or_default()
    };
    let changed: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.left.mark != DiffMark::Neutral || row.right.mark != DiffMark::Neutral
        })
        .map(|(at, _)| at)
        .collect();
    let mut keep = vec![false; rows.len()];
    for &at in &changed {
        let from = at.saturating_sub(CONTEXT);
        let to = (at + CONTEXT).min(rows.len() - 1);
        keep[from..=to].iter_mut().for_each(|k| *k = true);
    }
    let (mut added, mut removed) = (0, 0);
    let mut at = 0;
    let mut gap = first_gap;
    while at < rows.len() {
        if !keep[at] {
            let end = (at..rows.len()).find(|&i| keep[i]).unwrap_or(rows.len());
            if open.contains(&gap) {
                for row in &rows[at..end] {
                    out.push(DiffRowView::Line {
                        old: row.left.line,
                        new: row.right.line,
                        sign: ' ',
                        text: row.right.text.clone(),
                        colors: color(&new_colors, row.right.line),
                    });
                }
            } else {
                out.push(DiffRowView::Gap {
                    id: gap,
                    count: end - at,
                });
            }
            gap += 1;
            at = end;
            continue;
        }
        // A run of changes: the removed lines first, then the added ones.
        let end = (at..rows.len())
            .find(|&i| {
                rows[i].left.mark == DiffMark::Neutral && rows[i].right.mark == DiffMark::Neutral
            })
            .unwrap_or(rows.len());
        if end == at {
            let row = &rows[at];
            out.push(DiffRowView::Line {
                old: row.left.line,
                new: row.right.line,
                sign: ' ',
                text: row.right.text.clone(),
                colors: color(&new_colors, row.right.line),
            });
            at += 1;
            continue;
        }
        for row in &rows[at..end] {
            if row.left.line.is_some() {
                removed += 1;
                out.push(DiffRowView::Line {
                    old: row.left.line,
                    new: None,
                    sign: '−',
                    text: row.left.text.clone(),
                    colors: color(&old_colors, row.left.line),
                });
            }
        }
        for row in &rows[at..end] {
            if row.right.line.is_some() {
                added += 1;
                out.push(DiffRowView::Line {
                    old: None,
                    new: row.right.line,
                    sign: '+',
                    text: row.right.text.clone(),
                    colors: color(&new_colors, row.right.line),
                });
            }
        }
        at = end;
    }
    (added, removed)
}

fn diff_list(rows: Rc<Vec<DiffRowView>>, cx: &mut Context<AppModel>) -> AnyElement {
    if rows.is_empty() {
        return empty("The two versions are the same.");
    }
    let count = rows.len();
    let longest = (0..count)
        .max_by_key(|&at| match &rows[at] {
            DiffRowView::Line { text, .. } => text.len(),
            _ => 0,
        })
        .unwrap_or(0);
    let list = uniform_list(
        "ws-diff-rows",
        count,
        cx.processor(move |_, range: Range<usize>, _, cx| {
            range
                .map(|at| diff_row(&rows[at], at, cx))
                .collect::<Vec<_>>()
        }),
    )
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .with_width_from_item(Some(longest))
    .size_full();
    div()
        .id("ws-diff-view")
        .debug_selector(|| "ws-diff-view".into())
        .flex_1()
        .min_h_0()
        .py(px(6.0))
        .font_family(theme::FONT_MONO)
        .text_size(px(12.5))
        .text_color(theme::text())
        .child(list)
        .into_any_element()
}

fn diff_row(row: &DiffRowView, at: usize, cx: &mut Context<AppModel>) -> AnyElement {
    match row {
        DiffRowView::Head {
            key,
            path,
            added,
            removed,
            note,
        } => {
            let key = key.clone();
            div()
                .id(("ws-diff-head", at))
                .debug_selector({
                    let path = path.clone();
                    move || format!("ws-diff-head:{path}")
                })
                .h(px(CODE_LINE))
                // The band spans the view, not only its words.
                .min_w_full()
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .bg(theme::surface_raised())
                .border_b_1()
                .border_color(theme::border())
                .font_family(theme::FONT_UI)
                .cursor_pointer()
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_open(key.clone(), Default::default(), cx)
                }))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(path.clone()))
                .when(!note.starts_with("binary"), |head| {
                    head.child(
                        div()
                            .text_color(theme::success())
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(theme::danger())
                            .child(format!("−{removed}")),
                    )
                })
                .child(div().text_color(theme::text_subtle()).child(note.clone()))
                .child(div().text_color(theme::accent()).child("open"))
                .into_any_element()
        }
        DiffRowView::Gap { id, count } => {
            let id = *id;
            div()
                .id(("ws-gap", at))
                .debug_selector(move || format!("ws-gap:{id}"))
                .h(px(CODE_LINE))
                .pl(px(100.0))
                .flex()
                .items_center()
                .text_color(theme::text_subtle())
                .text_size(px(11.5))
                .cursor_pointer()
                .hover(|s| s.text_color(theme::accent()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    if let Some(diff) = model.workspace_v4.diff.as_mut() {
                        diff.open.insert(id);
                    } else {
                        model.workspace_v4.open_gaps.insert(id);
                    }
                    cx.notify();
                }))
                .child(format!(
                    "⋯ {count} equal {} · show",
                    if *count == 1 { "line" } else { "lines" }
                ))
                .into_any_element()
        }
        DiffRowView::Line {
            old,
            new,
            sign,
            text,
            colors,
        } => {
            let tone = match sign {
                '+' => Some(theme::success()),
                '−' => Some(theme::danger()),
                _ => None,
            };
            div()
                .h(px(CODE_LINE))
                .min_w_full()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .when_some(tone, |row, tone| {
                    row.bg(theme::mix(tone, theme::surface(), 0.12))
                })
                .child(number(*old, 44.0))
                .child(number(*new, 44.0))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .text_color(tone.unwrap_or_else(theme::text_subtle))
                        .child(sign.to_string()),
                )
                .child(div().pr(px(24.0)).child(colored(text, colors)))
                .into_any_element()
        }
    }
}

/// The comparison of the current file.
pub(crate) fn diff(model: &mut AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(diff) = model.workspace_v4.diff.clone() else {
        return empty("Nothing to compare.");
    };
    if super::backend::is_environment(&diff.key.path) {
        return empty("Values stay hidden, so environment files have no diff here.");
    }
    let mut open: Vec<usize> = diff.open.iter().copied().collect();
    open.sort_unstable();
    // The same two texts and open stretches give the same rows: not made again each frame.
    let rows = model.workspace_v4.memo.get(
        "diff",
        (
            &diff.key,
            Arc::as_ptr(&diff.left) as *const u8 as usize,
            Arc::as_ptr(&diff.right) as *const u8 as usize,
            open,
        ),
        || {
            let mut rows = Vec::new();
            diff_rows(
                &diff.left,
                &diff.right,
                Language::of(&diff.key.path),
                &diff.open,
                0,
                &mut rows,
            );
            rows
        },
    );
    diff_list(rows, cx)
}

/// Every change not committed, file by file (`R55`).
pub(crate) fn changes(model: &mut AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let changed: Vec<(String, Change)> = state
        .listing
        .git
        .changes
        .iter()
        .filter(|(_, change)| **change != Change::Deleted)
        .map(|(path, change)| (path.clone(), *change))
        .take(30)
        .collect();
    if changed.is_empty() {
        return empty("Nothing changed since the last commit.");
    }
    let mut opened: Vec<usize> = state.open_gaps.iter().copied().collect();
    opened.sort_unstable();
    // Made again only when a file, its commit or who holds it changes.
    let made_of: Vec<_> = changed
        .iter()
        .map(|(path, change)| {
            let key = FileKey::project(path.clone());
            (
                path.clone(),
                format!("{change:?}"),
                state.docs.get(&key).map(|doc| doc.revision.clone()),
                state
                    .heads
                    .get(path)
                    .map(|head| Arc::as_ptr(head) as *const u8 as usize),
                state.holder(&key).map(|holder| holder.agent.clone()),
            )
        })
        .collect();
    let made = state.memo.get("changes", (made_of, opened), || {
        let open = state.open_gaps.clone();
        let mut rows = Vec::new();
        let mut waiting = false;
        for (index, (path, change)) in changed.iter().enumerate() {
            let key = FileKey::project(path.clone());
            let secret = super::backend::is_environment(path);
            if secret
                || state
                    .docs
                    .get(&key)
                    .is_some_and(|doc| doc.text.is_empty() && !doc.bytes.is_empty())
            {
                let note = match change {
                    _ if secret => "binary · environment values are not shown here",
                    Change::Untracked => "binary · new, not in Git",
                    _ => "binary · open to compare",
                };
                rows.push(DiffRowView::Head {
                    key,
                    path: path.clone(),
                    added: 0,
                    removed: 0,
                    note: note.into(),
                });
                continue;
            }
            let head = state.heads.get(path);
            let new_file = matches!(change, Change::Untracked | Change::Added);
            let Some(doc) = state.docs.get(&key).filter(|_| head.is_some() || new_file) else {
                waiting = true;
                continue;
            };
            let head: &str = head.map_or("", |head| head.as_str());
            let head_at = rows.len();
            rows.push(DiffRowView::Gap { id: 0, count: 0 });
            let (added, removed) = diff_rows(
                head,
                &doc.text,
                Language::of(path),
                &open,
                index * 1_000,
                &mut rows,
            );
            let holder = state.holder(&key);
            let note = match (holder, change) {
                (Some(holder), _) => format!("{} holds it", holder.agent),
                (None, Change::Untracked) => "new, not in Git".to_owned(),
                _ => String::new(),
            };
            rows[head_at] = DiffRowView::Head {
                key,
                path: path.clone(),
                added,
                removed,
                note,
            };
        }
        (Rc::new(rows), waiting)
    });
    let (rows, waiting) = (Rc::clone(&made.0), made.1);
    if rows.is_empty() && waiting {
        return empty("Reading the changes…");
    }
    diff_list(rows, cx)
}

// ------------------------------------------------------------------ data tree

/// `Open all` and `Close all` of a data file.
fn fold_all(
    id: &'static str,
    words: &'static str,
    key: &FileKey,
    value: &Arc<ikore_editor::data::Value>,
    open: bool,
    cx: &mut Context<AppModel>,
) -> impl IntoElement {
    let key = key.clone();
    let value = Arc::clone(value);
    super::view_bars::action(id, None, words, false).on_click(cx.listener(
        move |model, _, _, cx| {
            let every: HashSet<String> = ikore_editor::data::branch_paths(&value, DATA_ROWS)
                .into_iter()
                .collect();
            let state = &mut model.workspace_v4;
            let (opened, closed) = if open {
                (every, HashSet::new())
            } else {
                (HashSet::new(), every)
            };
            state.data_opened.insert(key.clone(), opened);
            state.data_closed.insert(key.clone(), closed);
            cx.notify();
        },
    ))
}

pub(crate) fn data_tree(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(value) = doc.value.clone() else {
        return source(model, doc, cx);
    };
    let key = doc.key.clone();
    let input = model.ws_filter_input(&key, window, cx);
    let filter = input.read(cx).value().to_owned();
    let state = &model.workspace_v4;
    let empty_set = HashSet::new();
    let closed = state.data_closed.get(&key).unwrap_or(&empty_set);
    let opened = state.data_opened.get(&key).unwrap_or(&empty_set);
    let sorted = |paths: &HashSet<String>| {
        let mut paths: Vec<String> = paths.iter().cloned().collect();
        paths.sort_unstable();
        paths
    };
    let made_of = (&key, &doc.revision, sorted(closed), sorted(opened), &filter);
    let rows = state.memo.get("data", made_of, || {
        tree_rows(&value, 2, closed, opened, &filter, DATA_ROWS)
    });
    let count = rows.len();
    let selected = state.data_selected.clone();
    let shown = selected
        .clone()
        .filter(|path| rows.iter().any(|row| row.path == *path));
    let tree_key = key.clone();
    let list = uniform_list(
        "ws-data-rows",
        count,
        cx.processor(move |_, range: Range<usize>, _, cx| {
            range
                .map(|at| {
                    let row = &rows[at];
                    let path = row.path.clone();
                    let key = tree_key.clone();
                    let branch = row.kind == RowKind::Branch;
                    let open = row.open;
                    let ink = match row.kind {
                        RowKind::Branch => theme::text_subtle(),
                        RowKind::Text => theme::success(),
                        RowKind::Number => theme::amber(),
                        RowKind::Word => theme::purple(),
                    };
                    let selector = path.clone();
                    div()
                        .id(("ws-data", at))
                        .debug_selector(move || format!("ws-data:{selector}"))
                        .h(px(CODE_LINE + 2.0))
                        .pl(px(10.0 + row.depth as f32 * 16.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::surface_hover()))
                        .when(selected.as_deref() == Some(path.as_str()), |row| {
                            row.bg(theme::accent_soft())
                        })
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.workspace_v4.data_selected = Some(path.clone());
                            if branch {
                                let state = &mut model.workspace_v4;
                                if open {
                                    state
                                        .data_opened
                                        .entry(key.clone())
                                        .or_default()
                                        .remove(&path);
                                    state
                                        .data_closed
                                        .entry(key.clone())
                                        .or_default()
                                        .insert(path.clone());
                                } else {
                                    state
                                        .data_closed
                                        .entry(key.clone())
                                        .or_default()
                                        .remove(&path);
                                    state
                                        .data_opened
                                        .entry(key.clone())
                                        .or_default()
                                        .insert(path.clone());
                                }
                            }
                            cx.notify();
                        }))
                        .child(div().w(px(12.0)).when(branch, |cell| {
                            cell.child(icon(
                                if open {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                px(10.0),
                                theme::text_subtle(),
                            ))
                        }))
                        .child(div().text_color(theme::running()).child(row.key.clone()))
                        .child(div().text_color(ink).child(row.preview.clone()))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        }),
    )
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .size_full();
    let toolbar = div()
        .flex_shrink_0()
        .h(px(34.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme::border())
        .child(icon(Icon::Search, px(12.0), theme::text_subtle()))
        .child(
            div()
                .debug_selector(|| "ws-data-filter".into())
                .w(px(240.0))
                .text_size(px(12.5))
                .child(input),
        )
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(format!(
                    "{count} {}",
                    if count == 1 { "row" } else { "rows" }
                )),
        )
        .child(fold_all(
            "ws-data-open-all",
            "Open all",
            &key,
            &value,
            true,
            cx,
        ))
        .child(fold_all(
            "ws-data-close-all",
            "Close all",
            &key,
            &value,
            false,
            cx,
        ));
    let footer = div()
        .flex_shrink_0()
        .h(px(26.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_t_1()
        .border_color(theme::border())
        .font_family(theme::FONT_MONO)
        .text_size(px(11.0))
        .text_color(theme::text_muted())
        .child(shown.unwrap_or_else(|| "Click a row for its path".into()));
    div()
        .id("ws-data-tree")
        .debug_selector(|| "ws-data-tree".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(toolbar)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .py(px(4.0))
                .font_family(theme::FONT_MONO)
                .text_size(px(12.0))
                .child(list),
        )
        .child(footer)
        .into_any_element()
}

// ------------------------------------------------------------------ tables

pub(crate) fn table(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(table) = doc.table.clone() else {
        return source(model, doc, cx);
    };
    table_view(model, doc, "", &table, false, window, cx)
}

/// A table that is filtered, and sorted by the column that is clicked. `name` tells the sheets
/// of one file apart; `more` says there are rows that were not read.
pub(crate) fn table_view(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    name: &str,
    table: &Arc<ikore_editor::tables::Table>,
    more: bool,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let input = model.ws_filter_input(&doc.key, window, cx);
    let filter = input.read(cx).value().trim().to_lowercase();
    let sort = model.workspace_v4.table_sort;
    let made_of = (&doc.key, &doc.revision, &filter, name, sort);
    let shown: Rc<Vec<usize>> = model.workspace_v4.memo.get("table", made_of, || {
        let mut rows: Vec<usize> = (0..table.rows.len())
            .filter(|&at| {
                filter.is_empty()
                    || table.rows[at]
                        .iter()
                        .any(|cell| cell.to_lowercase().contains(&filter))
            })
            .collect();
        if let Some((column, down)) = sort {
            ikore_editor::tables::sorted(table, &mut rows, column, down);
        }
        rows
    });
    let columns = table.head.len();
    let widths: Rc<Vec<f32>> = Rc::new(
        (0..columns)
            .map(|column| {
                let longest = table
                    .rows
                    .iter()
                    .take(400)
                    .filter_map(|row| row.get(column))
                    .map(|cell| cell.chars().count())
                    .chain(std::iter::once(table.head[column].chars().count()))
                    .max()
                    .unwrap_or(4);
                (longest.min(40) as f32 * 7.4 + 24.0).max(64.0)
            })
            .collect(),
    );
    let total: f32 = widths.iter().sum::<f32>() + 56.0;
    let head = div()
        .flex_shrink_0()
        .h(px(28.0))
        .flex()
        .items_center()
        .w(px(total))
        .border_b_1()
        .border_color(theme::border_strong())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(number(None, 56.0))
        .children(table.head.iter().enumerate().map(|(column, name)| {
            let numeric = table.numbers.get(column) == Some(&true);
            let by = sort.filter(|(by, _)| *by == column).map(|(_, down)| down);
            div()
                .id(("ws-column", column))
                .debug_selector(move || format!("ws-column:{column}"))
                .w(px(widths[column]))
                .flex_shrink_0()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(|cell| cell.text_color(theme::text()))
                .when(numeric, |cell| cell.justify_end())
                // Up, down, and back to the order of the file.
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.table_sort = match model.workspace_v4.table_sort {
                        Some((by, false)) if by == column => Some((column, true)),
                        Some((by, true)) if by == column => None,
                        _ => Some((column, false)),
                    };
                    cx.notify();
                }))
                .child(div().min_w_0().truncate().child(name.clone()))
                .children(by.map(|down| {
                    icon(
                        if down {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronUp
                        },
                        px(10.0),
                        theme::accent(),
                    )
                }))
        }));
    let count = shown.len();
    let all = table.rows.len();
    let drawn = Arc::clone(table);
    let column_widths = Rc::clone(&widths);
    let rows = uniform_list(
        "ws-table-rows",
        count,
        cx.processor(move |_, range: Range<usize>, _, _| {
            range
                .map(|row| {
                    let at = shown[row];
                    div()
                        .h(px(26.0))
                        .flex()
                        .items_center()
                        .w(px(total))
                        .border_b_1()
                        .border_color(theme::border())
                        .hover(|s| s.bg(theme::surface_hover()))
                        .child(number(Some(at + 1), 56.0))
                        .children((0..drawn.head.len()).map(|column| {
                            let cell = drawn.rows[at].get(column).cloned().unwrap_or_default();
                            let numeric = drawn.numbers.get(column) == Some(&true);
                            let ink = match cell.to_ascii_lowercase().as_str() {
                                "ok" | "pass" | "passed" => theme::success(),
                                "fail" | "failed" | "error" => theme::danger(),
                                _ => theme::text(),
                            };
                            div()
                                .w(px(column_widths[column]))
                                .flex_shrink_0()
                                .px(px(10.0))
                                .truncate()
                                .text_color(ink)
                                .when(numeric, |c| c.text_right())
                                .child(cell)
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        }),
    )
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .with_width_from_item(Some(0))
    .size_full();
    div()
        .id("ws-table")
        .debug_selector(|| "ws-table".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .text_size(px(12.5))
        .font_family(theme::FONT_MONO)
        .child(
            div()
                .flex_shrink_0()
                .h(px(34.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_family(theme::FONT_UI)
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(icon(Icon::Search, px(12.0), theme::text_subtle()))
                .child(
                    div()
                        .debug_selector(|| "ws-table-filter".into())
                        .w(px(220.0))
                        .text_size(px(12.0))
                        .child(input),
                )
                .child(div().flex_1())
                .child(if count == all {
                    format!(
                        "{}{all} {} · {columns} {}",
                        if more { "First " } else { "" },
                        if all == 1 { "row" } else { "rows" },
                        if columns == 1 { "column" } else { "columns" },
                    )
                } else {
                    format!("{count} of {all} rows")
                }),
        )
        .child(
            div()
                .id("ws-table-scroll")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_x_scroll()
                .child(head)
                .child(div().flex_1().min_h_0().w(px(total)).child(rows)),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ logs

fn level_ink(level: LogLevel) -> Rgba {
    match level {
        LogLevel::Error => theme::danger(),
        LogLevel::Warn => theme::warning(),
        LogLevel::Info => theme::text(),
        LogLevel::Debug => theme::text_subtle(),
        LogLevel::Other => theme::text_muted(),
    }
}

pub(crate) fn log(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let only = model.workspace_v4.log_only;
    let made_of = (&doc.key, &doc.revision, format!("{only:?}"));
    let lines: Rc<Vec<usize>> = model.workspace_v4.memo.get("log", made_of, || {
        (0..doc.line_count())
            .filter(|&at| only.is_none_or(|level| log_level(doc.line(at)) == level))
            .collect()
    });
    let count = lines.len();
    let drawn = Arc::clone(doc);
    let marks = model.ws_marks(&doc.key);
    let list = uniform_list(
        "ws-log-rows",
        count,
        cx.processor(move |_, range: Range<usize>, _, cx| {
            range
                .map(|row| {
                    let at = lines[row];
                    let line = drawn.line(at);
                    let level = log_level(line);
                    let colors = drawn.colors.get(at).map_or(&[][..], Vec::as_slice);
                    let (styled, tabs) = marked(line, colors, &marks.over(at, 0, line.len()));
                    let layout = styled.layout().clone();
                    let row = div()
                        .h(px(CODE_LINE))
                        .min_w_full()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .text_color(level_ink(level))
                        .when(level == LogLevel::Error, |row| {
                            row.bg(theme::mix(theme::danger(), theme::surface(), 0.10))
                        })
                        .child(number(Some(at + 1), 52.0))
                        .child(div().pr(px(24.0)).child(styled));
                    super::pick::pickable(row, layout, line.to_owned(), (at, 0), tabs, cx)
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        }),
    )
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .with_width_from_item(Some(doc.longest_line()))
    .track_scroll(model.workspace_v4.line_scroll.clone())
    .size_full();
    let chip = |words: &'static str, level: Option<LogLevel>| {
        let id = SharedString::from(format!("ws-log:{words}"));
        let selector = id.clone();
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .px(px(9.0))
            .py(px(2.0))
            .rounded_full()
            .text_size(px(11.5))
            .cursor_pointer()
            .when(only == level, |c| {
                c.bg(theme::surface_raised()).text_color(theme::text())
            })
            .when(only != level, |c| c.text_color(theme::text_muted()))
            .hover(|c| c.text_color(theme::text()))
            .child(words)
    };
    let toolbar = div()
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(2.0))
        .border_b_1()
        .border_color(theme::border())
        .children(
            [
                ("All", None),
                ("Errors", Some(LogLevel::Error)),
                ("Warnings", Some(LogLevel::Warn)),
                ("Info", Some(LogLevel::Info)),
                ("Debug", Some(LogLevel::Debug)),
            ]
            .into_iter()
            .map(|(words, level)| {
                chip(words, level).on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.log_only = level;
                    cx.notify();
                }))
            }),
        );
    div()
        .id("ws-log")
        .debug_selector(|| "ws-log".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(toolbar)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .py(px(4.0))
                .font_family(theme::FONT_MONO)
                .text_size(px(12.0))
                .child(list),
        )
        .into_any_element()
}
