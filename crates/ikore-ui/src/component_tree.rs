//! The native renderer of `ComponentTreeV1` (`I58`, `N228`): the eight components of the closed
//! catalog, in GPUI, from a wide page down to about 400 px (`N167`).
//!
//! A tree is data. Nothing here runs, loads or interprets markup: a text is drawn as text. The
//! host's tree shows at once; the one an agent wrote joins below it when it arrives, marked, and
//! never moves what is already on screen. No component is a box inside a box: a line and the
//! space around it tell the parts apart.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{AnyElement, Context, Div, Rgba, SharedString, div, prelude::*, px};
use ikore_contracts::component_tree::{
    ComponentTreeV1, ComponentV1, CriterionRow, CriterionStatus, FileChange, FileEntry,
    QuestionOption, TimelineEntry, Tone, TreeProvenance,
};

use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{icon, text_tooltip};

/// Below this width a component puts its second column under the first.
const COMPACT_BELOW: f32 = 520.0;
/// Lines of a long text before "Show all".
const CLAMPED_LINES: usize = 8;
/// Rows of a long list before "Show all".
const CLAMPED_ROWS: usize = 8;

/// What a click inside a tree asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TreeAction {
    /// Show a long text or list whole, or fold it again.
    Fold(String),
    OpenFile {
        path: String,
        line: Option<u32>,
    },
    /// The option of a question, by its position.
    Choose {
        question_id: String,
        index: usize,
    },
}

type Act = Arc<dyn Fn(&mut AppModel, TreeAction, &mut gpui::Window, &mut Context<AppModel>)>;

/// How a tree is drawn here.
#[derive(Clone)]
pub(crate) struct TreeStyle<'a> {
    /// Unique on screen: the ids of the elements start with it.
    pub(crate) id: &'a str,
    pub(crate) width: f32,
    /// The long parts the developer opened.
    pub(crate) open: &'a HashSet<String>,
    /// The title of the outer card is already on screen.
    pub(crate) skip_title: bool,
    pub(crate) act: Act,
}

impl TreeStyle<'_> {
    fn compact(&self) -> bool {
        self.width < COMPACT_BELOW
    }
}

fn ink(tone: Tone) -> Rgba {
    match tone {
        Tone::Info => theme::text_subtle(),
        Tone::Ok => theme::success(),
        Tone::Warning => theme::warning(),
        Tone::Danger => theme::danger(),
    }
}

/// The whole tree. The components of one level that say one number each share a line.
pub(crate) fn render_tree(
    tree: &ComponentTreeV1,
    style: &TreeStyle<'_>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let written = tree.provenance == TreeProvenance::AgentWritten;
    let selector = format!("tree:{}", style.id);
    div()
        .debug_selector(move || selector)
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when(written, |tree| {
            tree.child(provenance(&format!("tree-written:{}", style.id)))
        })
        .children(level(&tree.root, style, style.id, 0, cx))
        .into_any_element()
}

/// Who wrote it. The host's own facts need no label: everything unmarked is the app's.
fn provenance(id: &str) -> AnyElement {
    let selector = id.to_owned();
    div()
        .id(SharedString::from(id.to_owned()))
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.5))
        .text_color(theme::words(theme::purple()))
        .tooltip(text_tooltip(
            "A model without tools presented the result. The counts and the files above are the app's own.",
        ))
        .child(icon(Icon::Sparkles, px(12.0), theme::purple()))
        .child("agent-written")
        .into_any_element()
}

fn level(
    nodes: &[ComponentV1],
    style: &TreeStyle<'_>,
    path: &str,
    depth: usize,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let mut metrics: Vec<&ComponentV1> = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if matches!(node, ComponentV1::Metric { .. }) {
            metrics.push(node);
            continue;
        }
        if !metrics.is_empty() {
            out.push(metric_line(&std::mem::take(&mut metrics)));
        }
        out.push(component(
            node,
            style,
            &format!("{path}.{index}"),
            depth,
            cx,
        ));
    }
    if !metrics.is_empty() {
        out.push(metric_line(&metrics));
    }
    out
}

fn component(
    node: &ComponentV1,
    style: &TreeStyle<'_>,
    path: &str,
    depth: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    match node {
        ComponentV1::CheckpointCard {
            title,
            summary,
            tone,
            children,
        } => checkpoint_card(
            (title, summary.as_deref(), *tone),
            children,
            style,
            path,
            depth,
            cx,
        ),
        ComponentV1::CriterionTable { rows } => criterion_table(rows, style, path, cx),
        ComponentV1::DiffNote {
            file,
            line_start,
            line_end,
            note,
            severity,
        } => diff_note(
            file,
            (*line_start, *line_end),
            note,
            *severity,
            style,
            path,
            cx,
        ),
        ComponentV1::Metric { .. } => metric_line(&[node]),
        ComponentV1::Timeline { entries } => timeline(entries, style, path, cx),
        ComponentV1::Callout { tone, text } => callout(*tone, text, style, path, cx),
        ComponentV1::FileList { files } => file_list(files, style, path, cx),
        ComponentV1::QuestionCard {
            question_id,
            prompt,
            options,
            ..
        } => question_card(question_id, prompt, options, style, path, cx),
    }
}

/// A heading and what is under it. A nested one hangs from a line in its tone.
fn checkpoint_card(
    (title, summary, tone): (&str, Option<&str>, Tone),
    children: &[ComponentV1],
    style: &TreeStyle<'_>,
    path: &str,
    depth: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let titled = depth > 0 || !style.skip_title;
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .when(depth > 0, |card| {
            card.pl(px(12.0)).border_l_2().border_color(theme::mix(
                ink(tone),
                theme::border_strong(),
                0.55,
            ))
        })
        .when(titled, |card| {
            card.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .when(depth == 0 && tone != Tone::Info, |line| {
                        line.child(
                            div()
                                .mt(px(6.0))
                                .size(px(7.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(ink(tone)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(if depth == 0 { 14.0 } else { 13.0 }))
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(plain(title)),
                    ),
            )
        })
        .when_some(
            summary.filter(|text| !text.trim().is_empty()),
            |card, text| card.child(body_text(text)),
        )
        .children(level(children, style, path, depth + 1, cx))
        .into_any_element()
}

/// The names the host quotes with backticks are drawn without them.
fn plain(text: &str) -> SharedString {
    text.replace('`', "").into()
}

fn body_text(text: &str) -> Div {
    div()
        .min_w_0()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted())
        .child(plain(text))
}

/// Numbers side by side; a long value takes the line below its label.
fn metric_line(nodes: &[&ComponentV1]) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .gap_x(px(22.0))
        .gap_y(px(8.0))
        .children(nodes.iter().filter_map(|node| {
            let ComponentV1::Metric { label, value, unit } = node else {
                return None;
            };
            let short = value.chars().count() <= 24;
            Some(
                div()
                    .min_w_0()
                    .max_w_full()
                    .flex()
                    .when(short, |metric| metric.items_baseline().gap(px(6.0)))
                    .when(!short, |metric| metric.flex_col().gap(px(2.0)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child(plain(label)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(if short { 13.5 } else { 12.5 }))
                            .when(short, |value| value.font_weight(theme::strong()))
                            .text_color(theme::text())
                            .child(match unit {
                                Some(unit) if unit == "%" => {
                                    SharedString::from(format!("{value}%"))
                                }
                                Some(unit) => SharedString::from(format!("{value} {unit}")),
                                None => SharedString::from(value.clone()),
                            }),
                    ),
            )
        }))
        .into_any_element()
}

fn criterion_table(
    rows: &[CriterionRow],
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (shown, more) = clamp_rows(rows.len(), path, style);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .children(rows.iter().take(shown).enumerate().map(|(index, row)| {
            let (mark, color, word) = match row.status {
                CriterionStatus::Pass => (Icon::Check, theme::success(), "Met"),
                CriterionStatus::Fail => (Icon::X, theme::danger(), "Not met"),
                CriterionStatus::Unknown => (Icon::CircleHelp, theme::warning(), "Not proven"),
                CriterionStatus::NotApplicable => {
                    (Icon::Minus, theme::text_subtle(), "Does not apply")
                }
            };
            let note = row.note.as_deref().filter(|note| !note.trim().is_empty());
            let words = div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme::text())
                .child(plain(&row.criterion));
            div()
                .id(SharedString::from(format!("{path}:criterion:{index}")))
                .py(px(6.0))
                .when(index > 0, |row| row.divider(Side::Top))
                .flex()
                .items_start()
                .gap(px(9.0))
                .child(
                    div()
                        .id(SharedString::from(format!("{path}:mark:{index}")))
                        .pt(px(2.0))
                        .flex_shrink_0()
                        .tooltip(text_tooltip(word))
                        .child(icon(mark, px(14.0), color)),
                )
                .child(match note {
                    Some(note) if style.compact() => div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(words)
                        .child(body_text(note)),
                    Some(note) => div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap(px(16.0))
                        .child(words)
                        .child(body_text(note).flex_1()),
                    None => words,
                })
        }))
        .children(more.map(|more| fold_button(path, rows.len(), more, style, cx)))
        .into_any_element()
}

fn diff_note(
    file: &str,
    (start, end): (u32, Option<u32>),
    note: &str,
    severity: Tone,
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let lines = match end.filter(|end| *end != start) {
        Some(end) => format!("{start}–{end}"),
        None => start.to_string(),
    };
    let act = Arc::clone(&style.act);
    let target = TreeAction::OpenFile {
        path: file.to_owned(),
        line: Some(start),
    };
    let name = file.rsplit('/').next().unwrap_or(file).to_owned();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(9.0))
        .child(
            // As wide as an icon, so the words of every component start on one line.
            div()
                .w(px(14.0))
                .flex_shrink_0()
                .pt(px(5.5))
                .flex()
                .justify_center()
                .child(div().size(px(7.0)).rounded_full().bg(ink(severity))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .id(SharedString::from(format!("{path}:open")))
                        .tab_index(0)
                        .focus_visible(|name| name.underline())
                        .max_w_full()
                        .truncate()
                        .cursor_pointer()
                        .font_family(theme::code_font())
                        .text_size(px(12.0))
                        .text_color(theme::text())
                        .hover(|name| name.text_color(theme::accent()))
                        .tooltip(text_tooltip(file.to_owned()))
                        .on_click(cx.listener(move |model, _, window, cx| {
                            act(model, target.clone(), window, cx);
                        }))
                        .child(format!("{name}:{lines}")),
                )
                .child(body_text(note)),
        )
        .into_any_element()
}

fn timeline(
    entries: &[TimelineEntry],
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (shown, more) = clamp_rows(entries.len(), path, style);
    let last = shown.saturating_sub(1);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .children(
            entries
                .iter()
                .take(shown)
                .enumerate()
                .map(|(index, entry)| {
                    let at = entry
                        .at_unix_ms
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string());
                    let line = |piece: Div| {
                        piece
                            .absolute()
                            .left(px(6.25))
                            .w(px(1.5))
                            .bg(theme::border_strong())
                    };
                    div()
                        .relative()
                        .pl(px(23.0))
                        .pb(px(if index == last { 0.0 } else { 10.0 }))
                        .when(index > 0, |row| row.child(line(div()).top_0().h(px(9.0))))
                        .when(index < last, |row| {
                            row.child(line(div()).top(px(9.0)).bottom_0())
                        })
                        .child(
                            div()
                                .absolute()
                                .left(px(2.5))
                                .top(px(4.5))
                                .size(px(9.0))
                                .rounded_full()
                                .bg(match entry.state {
                                    Tone::Info => theme::text_subtle(),
                                    tone => ink(tone),
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.5))
                                        .line_height(px(18.0))
                                        .text_color(theme::text())
                                        .child(plain(&entry.label)),
                                )
                                .children(at.map(|at| {
                                    div()
                                        .flex_shrink_0()
                                        .font_family(theme::code_font())
                                        .text_size(px(11.0))
                                        .text_color(theme::text_subtle())
                                        .child(at)
                                })),
                        )
                        .children(
                            entry
                                .detail
                                .as_deref()
                                .filter(|detail| !detail.trim().is_empty())
                                .map(body_text),
                        )
                }),
        )
        .children(more.map(|more| fold_button(path, entries.len(), more, style, cx)))
        .into_any_element()
}

/// A text of its own, held by a line in its tone. A long one opens where it is.
fn callout(
    tone: Tone,
    text: &str,
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let text = text.trim();
    let head = head_of(text, (style.width / 6.4).max(20.0) as usize);
    let long = head.is_some();
    let open = style.open.contains(path);
    div()
        .w_full()
        .min_w_0()
        .pl(px(12.0))
        .border_l_2()
        .border_color(match tone {
            Tone::Info => theme::border_strong(),
            tone => ink(tone),
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .min_w_0()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(match tone {
                    Tone::Info => theme::text_muted(),
                    _ => theme::text(),
                })
                .child(SharedString::from(match head {
                    Some(head) if !open => head,
                    _ => text.to_owned(),
                })),
        )
        .when(long, |callout| {
            callout.child(fold_link(
                path,
                if open { "Show less" } else { "Show all" }.into(),
                style,
                cx,
            ))
        })
        .into_any_element()
}

/// The start of a text that takes more than [`CLAMPED_LINES`] on screen, or `None` for one that
/// fits.
fn head_of(text: &str, per_line: usize) -> Option<String> {
    let mut left = CLAMPED_LINES;
    let mut head = String::new();
    for (index, line) in text.lines().enumerate() {
        if left == 0 {
            return Some(format!("{}…", head.trim_end()));
        }
        if index > 0 {
            head.push('\n');
        }
        let takes = line.chars().count() / per_line + 1;
        if takes > left {
            head.extend(line.chars().take(left * per_line));
            return Some(format!("{}…", head.trim_end()));
        }
        head.push_str(line);
        left -= takes;
    }
    None
}

fn file_list(
    files: &[FileEntry],
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (shown, more) = clamp_rows(files.len(), path, style);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .children(files.iter().take(shown).enumerate().map(|(index, file)| {
            let (letter, color, word) = match file.change {
                Some(FileChange::Added) => ("A", theme::success(), "Added"),
                Some(FileChange::Deleted) => ("D", theme::danger(), "Deleted"),
                Some(FileChange::Renamed) => ("R", theme::text_muted(), "Renamed"),
                Some(FileChange::Modified) => ("M", theme::text_muted(), "Changed"),
                None => ("·", theme::text_subtle(), "Mentioned"),
            };
            let act = Arc::clone(&style.act);
            let target = TreeAction::OpenFile {
                path: file.path.clone(),
                line: None,
            };
            div()
                .id(SharedString::from(format!("{path}:file:{index}")))
                .tab_index(0)
                .min_h(px(24.0))
                .when(!crate::appearance::profiles::active().is_v4(), |row| {
                    row.py(px(2.0))
                })
                .focus_row(theme::surface_hover())
                .flex()
                .items_center()
                .gap(px(9.0))
                .cursor_pointer()
                .rounded(px(5.0))
                .row_corners()
                .hover(|row| row.bg(theme::surface_hover()))
                .tooltip(text_tooltip(format!("{word} · {}", file.path)))
                .on_click(cx.listener(move |model, _, window, cx| {
                    act(model, target.clone(), window, cx);
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .font_family(theme::code_font())
                        .text_size(px(11.5))
                        .text_color(theme::words(color))
                        .child(letter),
                )
                .child(path_text(&file.path))
                .children(
                    file.note
                        .as_deref()
                        .filter(|note| !note.trim().is_empty() && !style.compact())
                        .map(|note| {
                            div()
                                .max_w(px(220.0))
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(note.to_owned())
                        }),
                )
        }))
        .children(more.map(|more| fold_button(path, files.len(), more, style, cx)))
        .into_any_element()
}

/// The name first and whole; the folder after it, quiet, gives way when space is short.
pub(crate) fn path_text(path: &str) -> Div {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_baseline()
        .gap(px(7.0))
        .child(
            div()
                .flex_shrink_0()
                .max_w_full()
                .truncate()
                .text_size(px(12.5))
                .text_color(theme::text())
                .child(name.to_owned()),
        )
        .when(!folder.is_empty(), |line| {
            line.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child(folder.to_owned()),
            )
        })
}

fn question_card(
    question_id: &str,
    prompt: &str,
    options: &[QuestionOption],
    style: &TreeStyle<'_>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(19.0))
                .text_color(theme::text())
                .child(plain(prompt)),
        )
        .children(options.iter().enumerate().map(|(index, option)| {
            let act = Arc::clone(&style.act);
            let target = TreeAction::Choose {
                question_id: question_id.to_owned(),
                index,
            };
            option_row(
                format!("{path}:option:{index}"),
                index,
                &option.label,
                // The host puts the recommended one first (`N47`).
                index == 0,
                false,
            )
            .on_click(cx.listener(move |model, _, window, cx| {
                act(model, target.clone(), window, cx);
            }))
        }))
        .into_any_element()
}

/// One numbered answer. `lit` is where the keyboard is.
pub(crate) fn option_row(
    id: String,
    index: usize,
    label: &str,
    recommended: bool,
    lit: bool,
) -> gpui::Stateful<Div> {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .w_full()
        .min_w_0()
        .min_h(px(32.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .row_corners()
        .border_1()
        .border_color(if lit {
            theme::mix(theme::accent(), theme::border_strong(), 0.6)
        } else if crate::appearance::profiles::active().is_v4() {
            theme::border()
        } else {
            // A control over the soft fill of the entry: a divider is lost on it.
            theme::border_strong()
        })
        .when(lit, |row| {
            if crate::appearance::profiles::active().is_v4() {
                row.bg(theme::surface_hover())
            } else {
                row.bg(theme::accent_soft()).font_weight(theme::strong())
            }
        })
        .cursor_pointer()
        .hover(|row| row.bg(theme::surface_hover()))
        .focus_visible(|row| row.border_color(theme::accent()))
        .control_space(9., 5., theme::accent())
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(
            div()
                .flex_shrink_0()
                .size(px(18.0))
                .rounded_full()
                .border_1()
                .border_color(if recommended {
                    theme::mix(theme::accent(), theme::border_strong(), 0.6)
                } else {
                    theme::border_strong()
                })
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::code_font())
                .text_size(px(10.5))
                .text_color(if recommended {
                    theme::accent()
                } else {
                    theme::text_muted()
                })
                .child((index + 1).to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .line_height(px(17.0))
                .text_color(theme::text())
                .child(plain(label)),
        )
        .when(recommended, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(theme::accent())
                    .child("recommended"),
            )
        })
}

/// How many rows of a list are on screen and whether it folds.
fn clamp_rows(total: usize, path: &str, style: &TreeStyle<'_>) -> (usize, Option<bool>) {
    // One row more than the limit is shown rather than hidden behind a button.
    if total <= CLAMPED_ROWS + 1 {
        (total, None)
    } else if style.open.contains(path) {
        (total, Some(true))
    } else {
        (CLAMPED_ROWS, Some(false))
    }
}

fn fold_button(
    path: &str,
    total: usize,
    open: bool,
    style: &TreeStyle<'_>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let label = if open {
        "Show less".to_owned()
    } else {
        format!("Show all {total}")
    };
    div()
        .pt(px(4.0))
        .child(fold_link(path, label, style, cx))
        .into_any_element()
}

fn fold_link(
    path: &str,
    label: String,
    style: &TreeStyle<'_>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let act = Arc::clone(&style.act);
    let key = path.to_owned();
    let selector = format!("fold:{path}");
    let link = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .max_w_full()
        .cursor_pointer()
        .text_size(px(12.0))
        .text_color(theme::accent())
        .hover(|link| link.text_color(theme::accent_hover()))
        .focus_visible(|link| link.underline())
        .on_click(cx.listener(move |model, _, window, cx| {
            act(model, TreeAction::Fold(key.clone()), window, cx);
        }))
        .child(label);
    // Only the words are the link, not the whole line.
    div().flex().child(link).into_any_element()
}

#[cfg(test)]
#[path = "component_tree_tests.rs"]
mod tests;
