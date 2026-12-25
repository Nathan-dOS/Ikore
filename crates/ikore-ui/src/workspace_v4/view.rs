//! The screen: the explorer on the left, then the tabs, the path of the file, what there is to
//! say about it, and the reading.

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontWeight, Rgba, SharedString, Window, div,
    prelude::*, px, uniform_list,
};
use ikore_core::sky_survey::SurveyStar;
use ikore_core::workspace_reading::Change;

use super::nav::Open;
use super::tree::{Activity, Mark, Row, age_words, highlighted};
use super::{
    CHIP_FLIES, Entrance, FileKey, Group, HIGHLIGHT_ENTERS, HIGHLIGHT_SLIDES, Mode, Root,
    TAB_ENTERS, TREE_WIDTH, WorkspaceV4, files,
};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion::{ease_out_cubic, reduced_motion};
use crate::theme;
use crate::widgets::{icon, text_tooltip};

pub(crate) fn workspace_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.ws_ensure(cx);
    model.ws_rows(cx);
    model.ws_edit_broken_note(window, cx);
    // Told again by the picture drawn in this frame.
    model.workspace_v4.looking.replace(None);
    model.ws_weigh_pictures(window, cx);
    model.ws_seek_refresh();
    track_highlight_order(&mut model.workspace_v4);
    fit_highlight(&mut model.workspace_v4);
    let body = div()
        .id("ws-screen")
        .debug_selector(|| "ws-screen".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .bg(theme::surface())
        // The line between `Highlighted` and the tree was let go.
        .on_drop(cx.listener(|model, _: &Split, _, _| model.ws_write_preferences()))
        .child(explorer(model, cx))
        .child(center(model, window, cx));
    // Arriving from another screen, the page rises a little as the rail comes down (`N200`).
    body.into_any_element()
}

// ------------------------------------------------------------------ explorer

/// Remembers when the rows of `Highlighted` moved, so they slide once.
fn track_highlight_order(state: &mut WorkspaceV4) {
    let order: Vec<String> = marks(state)
        .into_iter()
        .filter_map(|mark| match mark {
            Mark::File { group, key, .. } => Some(format!("{group:?}:{}", key.id())),
            _ => None,
        })
        .collect();
    if order != state.highlight_order {
        if !state.highlight_order.is_empty() {
            state.highlight_changed = Some(std::time::Instant::now());
            state.highlight_moved = order
                .iter()
                .enumerate()
                .filter(|(at, id)| state.highlight_order.get(*at) != Some(*id))
                .map(|(_, id)| id.clone())
                .collect();
        }
        state.highlight_order = order;
    }
}

/// The line between `Highlighted` and the tree, dragged by the developer.
struct Split;

/// The most of the explorer `Highlighted` takes before the developer says otherwise.
const HIGHLIGHT_MOST: f32 = 0.46;

/// How tall `Highlighted` is while the developer has not dragged it. It is measured from its
/// rows, never from the screen, and only again when the developer changes what it shows.
fn fit_highlight(state: &mut WorkspaceV4) {
    use std::hash::BuildHasher;
    let mut closed: Vec<String> = state
        .closed_groups
        .iter()
        .map(|group| format!("{group:?}"))
        .collect();
    closed.sort_unstable();
    let made_of = (
        closed,
        &state.listed,
        &state.view_branch,
        state.branch_files.is_some(),
        // What each source brings the first time it answers. What it brings later, such as the
        // first file changed, comes in without the line moving.
        state.answered,
    );
    let stamp =
        std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
            .hash_one(made_of);
    if state.highlight_fit.0 == stamp || (state.tree_hovered && state.highlight_fit.1 > 0.0) {
        return;
    }
    let rows: f32 = marks(state)
        .iter()
        .map(|mark| match mark {
            Mark::File { .. } => HIGHLIGHT_ROW,
            Mark::Group { .. } | Mark::Empty { .. } => HIGHLIGHT_GROUP,
        })
        .sum();
    // The first files opened in a project have their room from the start, or they would come in
    // out of sight: the line does not move to show them.
    let used = state.visits.len();
    let kept = if state.closed_groups.contains(&Group::MostUsed) || used >= HIGHLIGHT_KEPT {
        0.0
    } else {
        let empty = if used == 0 { HIGHLIGHT_GROUP } else { 0.0 };
        (HIGHLIGHT_KEPT - used) as f32 * HIGHLIGHT_ROW - empty
    };
    // The title, the room under the last row and the border.
    state.highlight_fit = (stamp, HIGHLIGHT_TITLE + rows + kept + 5.0);
}

const HIGHLIGHT_TITLE: f32 = 28.0;
const HIGHLIGHT_GROUP: f32 = 22.0;
const HIGHLIGHT_ROW: f32 = 36.0;
/// Rows of the most used files that always have their room.
const HIGHLIGHT_KEPT: usize = 4;

fn explorer(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let header = div()
        .flex_shrink_0()
        .h(px(36.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child("Explorer"),
        )
        .child(tool(
            "ws-reveal",
            Icon::Target,
            "Show the open file in the tree",
            cx,
            |model, cx| {
                if let Some(key) = model.workspace_v4.current.clone() {
                    model.ws_reveal(&key, cx);
                    cx.notify();
                }
            },
        ))
        .child(tool(
            "ws-collapse",
            Icon::ChevronUp,
            "Close the folders",
            cx,
            AppModel::ws_collapse_all,
        ));
    let mut column = div()
        .id("ws-explorer")
        .debug_selector(|| "ws-explorer".into())
        .flex_shrink_0()
        .w(px(TREE_WIDTH))
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(theme::border())
        .child(header);
    let mut area = div()
        .id("ws-explorer-area")
        .debug_selector(|| "ws-explorer-area".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_drag_move::<Split>(
            cx.listener(|model, event: &gpui::DragMoveEvent<Split>, _, cx| {
                let height = f32::from(event.bounds.size.height).max(1.0);
                let y = f32::from(event.event.position.y - event.bounds.origin.y);
                model.workspace_v4.highlight_share = Some((y / height).clamp(0.1, 0.85));
                cx.notify();
            }),
        )
        .child(highlight_box(model, cx));
    let count = state.rows.len();
    let failed = state.error.is_some() && state.listing.entries.is_empty();
    let waiting = state.loading && state.listing.entries.is_empty();
    if count == 0 || failed || waiting {
        let words = if state.loading {
            "Reading the project…".to_owned()
        } else if let Some(error) = &state.error {
            error.clone()
        } else if state.listed.is_none() {
            "Open a project to read its files.".to_owned()
        } else {
            "This project has no files yet.".to_owned()
        };
        area = area.child(
            div()
                .px(px(14.0))
                .py(px(10.0))
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(words),
        );
    } else {
        area = area.child(
            div()
                .id("ws-tree-box")
                .debug_selector(|| "ws-tree-box".into())
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .on_hover(cx.listener(|model, hovered, _, cx| {
                    model.workspace_v4.tree_hovered = *hovered;
                    cx.notify();
                }))
                .child(
                    uniform_list(
                        "ws-tree",
                        count,
                        cx.processor(|model, range: std::ops::Range<usize>, _, cx| {
                            let rows = std::rc::Rc::clone(&model.workspace_v4.rows);
                            range
                                .filter_map(|at| {
                                    rows.get(at).map(|row| {
                                        let eye = row.clone();
                                        div()
                                            .id(("ws-row", at))
                                            .on_hover(cx.listener(move |model, hovered, _, _| {
                                                if *hovered {
                                                    model.workspace_v4.tree_eye = Some(eye.clone());
                                                }
                                            }))
                                            .child(tree_row(model, at, row, cx))
                                    })
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(state.tree_scroll.clone())
                    .flex_1()
                    .min_h_0()
                    .py(px(4.0)),
                ),
        );
    }
    column = column.child(area);
    if state.listing.truncated {
        column = column.child(
            div()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(4.0))
                .border_t_1()
                .border_color(theme::border())
                .text_size(px(11.0))
                .text_color(theme::warning())
                .child("Only the first 100,000 files are listed."),
        );
    }
    column.into_any_element()
}

fn tool(
    id: &'static str,
    glyph: Icon,
    words: &'static str,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(px(22.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .text_color(theme::text_subtle())
        .hover(|b| b.bg(theme::surface_hover()).text_color(theme::text()))
        .tooltip(text_tooltip(words))
        .on_click(cx.listener(move |model, _, _, cx| act(model, cx)))
        .child(icon(glyph, px(13.0), theme::text_muted()))
        .into_any_element()
}

fn group_name(group: Group, branch: Option<&str>) -> String {
    match group {
        Group::Highlighted => "Highlighted".into(),
        Group::Differs => format!("Different on {}", branch.unwrap_or("the branch")),
        Group::Now => "Now".into(),
        Group::MostUsed => "Your most used".into(),
        Group::ByAgent => "Last file of each agent".into(),
        Group::Changed => "Changed, not committed".into(),
        Group::Attention => "Need attention".into(),
    }
}

/// The marks of the `Highlighted` box, from what the screen knows.
pub(crate) fn marks(state: &WorkspaceV4) -> Vec<Mark> {
    let mut now: Vec<(String, String, String)> = state
        .agents
        .holders
        .iter()
        .filter(|holder| state.now() - holder.last_write_ms < 120_000)
        .map(|holder| {
            (
                holder.path.clone(),
                holder.agent.clone(),
                "writes".to_owned(),
            )
        })
        .collect();
    for (path, agent, _) in &state.reading {
        if !now.iter().any(|(each, _, _)| each == path) {
            now.push((path.clone(), agent.clone(), "reads".to_owned()));
        }
    }
    let differs = state
        .branch_files
        .as_ref()
        .filter(|_| state.view_branch.is_some())
        .map(|branch| branch.differs.keys().cloned().collect())
        .unwrap_or_default();
    let activity = Activity {
        now,
        touches: &state.agents.touches,
        changes: &state.listing.git.changes,
        attention: &state.attention,
        visits: &state.visits,
        differs,
        branch: state.view_branch.as_deref(),
    };
    highlighted(&activity, &state.closed_groups, state.now())
}

fn highlight_box(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let closed = state.closed_groups.contains(&Group::Highlighted);
    let title = group_header(
        "ws-highlighted",
        "Highlighted".into(),
        None,
        !closed,
        true,
        Group::Highlighted,
        cx,
    );
    if closed {
        return div()
            .flex_shrink_0()
            .border_b_1()
            .border_color(theme::border())
            .child(title)
            .into_any_element();
    }
    let marks = marks(state);
    let mut rows: Vec<AnyElement> = Vec::with_capacity(marks.len());
    let branch = state.view_branch.clone();
    for (at, mark) in marks.iter().enumerate() {
        rows.push(match mark {
            Mark::Group { group, count, open } => {
                let mut head = group_header(
                    format!("ws-group:{group:?}"),
                    group_name(*group, branch.as_deref()),
                    Some(*count),
                    *open,
                    false,
                    *group,
                    cx,
                );
                if *group == Group::Changed && *open {
                    head = div()
                        .relative()
                        .child(head)
                        .child(
                            div()
                                .id("ws-view-together")
                                .debug_selector(|| "ws-view-together".into())
                                .absolute()
                                .right(px(10.0))
                                .top(px(3.0))
                                .text_size(px(11.0))
                                .text_color(theme::accent())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::accent_hover()))
                                .on_click(cx.listener(|model, _, _, cx| {
                                    cx.stop_propagation();
                                    model.ws_open(FileKey::changes(), Open::default(), cx);
                                }))
                                .child("view together"),
                        )
                        .into_any_element();
                }
                head
            }
            Mark::Empty { words } => div()
                .flex_shrink_0()
                .h(px(HIGHLIGHT_GROUP))
                .pl(px(28.0))
                .flex()
                .items_center()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(*words)
                .into_any_element(),
            Mark::File {
                group,
                key,
                who,
                what,
                age,
                dot,
            } => highlight_row(model, at, *group, key, who.as_deref(), what, age, *dot, cx),
        });
    }
    let list = div()
        .id("ws-highlight-scroll")
        .debug_selector(|| "ws-highlight-scroll".into())
        .min_h_0()
        .overflow_y_scroll()
        .pb(px(4.0))
        .flex()
        .flex_col()
        .children(rows);
    div()
        .debug_selector(|| "ws-highlight-box".into())
        .relative()
        .flex_shrink_0()
        // The line is where the developer left it, or where the rows ended when they last
        // changed what the box shows; it never moves by itself.
        .map(|column| match state.highlight_share {
            Some(share) => column.h(gpui::relative(share)),
            None => column
                .h(px(state.highlight_fit.1))
                .max_h(gpui::relative(HIGHLIGHT_MOST)),
        })
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(theme::border())
        .child(title)
        // Rows that come by themselves do not move the one looked at; the developer's own
        // click, a file opened or a branch read, is not compared with what was there before.
        .child(crate::steady::steady(
            "ws-highlight-steady",
            format!(
                "highlight:{}:{}:{}",
                state.view_branch.as_deref().unwrap_or_default(),
                // The branch's files are listed after it is chosen.
                state.branch_files.is_some(),
                state.current.as_ref().map(FileKey::id).unwrap_or_default()
            ),
            list,
        ))
        .child(
            div()
                .id("ws-split")
                .debug_selector(|| "ws-split".into())
                .group("ws-split")
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(6.0))
                .cursor_row_resize()
                .tooltip(text_tooltip("Drag to divide · double click to fit"))
                .on_drag(Split, |_, _, _, cx| cx.new(|_| gpui::Empty))
                .on_click(cx.listener(|model, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() > 1 {
                        model.workspace_v4.highlight_share = None;
                        model.workspace_v4.highlight_fit = Default::default();
                        model.ws_write_preferences();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.0))
                        .group_hover("ws-split", |line| line.bg(theme::accent())),
                ),
        )
        .into_any_element()
}

/// What a group of the box holds, told on hover (`N236`).
fn group_words(group: Group) -> &'static str {
    match group {
        Group::Highlighted => "What to look at first: the files moving now and the ones you use.",
        Group::Differs => "Files that are not the same on the branch you are reading.",
        Group::Now => "Files an agent holds or reads right now.",
        Group::MostUsed => "By how often you opened each one, weighed by how recent.",
        Group::ByAgent => "The last file each agent touched.",
        Group::Changed => "Changed since the last commit.",
        Group::Attention => "Notes with Stars that no longer match the code, or wait for you.",
    }
}

fn group_header(
    id: impl Into<SharedString>,
    name: String,
    count: Option<usize>,
    open: bool,
    top: bool,
    group: Group,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .h(px(if top {
            HIGHLIGHT_TITLE
        } else {
            HIGHLIGHT_GROUP
        }))
        .pl(px(if top { 8.0 } else { 14.0 }))
        .flex()
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .text_size(px(if top { 12.0 } else { 11.0 }))
        .text_color(if top {
            theme::text()
        } else {
            theme::text_subtle()
        })
        .when(top, |h| h.font_weight(FontWeight::SEMIBOLD))
        .hover(|s| s.text_color(theme::text()))
        .on_click(cx.listener(move |model, _, _, cx| model.ws_toggle_group(group, cx)))
        .tooltip(text_tooltip(group_words(group)))
        .child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            px(10.0),
            theme::text_subtle(),
        ))
        .child(name)
        .children(count.map(|count| {
            div()
                .pl(px(2.0))
                .font_family(theme::FONT_MONO)
                .text_size(px(10.5))
                .text_color(theme::text_subtle())
                .child(count.to_string())
        }))
        .into_any_element()
}

/// The icon of a file by its name, before it is read.
pub(crate) fn file_icon(key: &FileKey) -> (Icon, Rgba) {
    let kind = files::kind_of(key, b"");
    let ink = match kind {
        files::Kind::Note => theme::accent(),
        files::Kind::Code(ikore_editor::highlight::Language::Rust) => theme::amber(),
        files::Kind::Code(_) | files::Kind::Html => theme::warning(),
        files::Kind::Markdown | files::Kind::Wiki => theme::running(),
        files::Kind::Image | files::Kind::Drawing => theme::purple(),
        files::Kind::Audio | files::Kind::Video => theme::accent(),
        files::Kind::Pdf => theme::danger(),
        files::Kind::Csv | files::Kind::Workbook | files::Kind::Database | files::Kind::Zip => {
            theme::success()
        }
        files::Kind::Document => theme::running(),
        files::Kind::Slides => theme::warning(),
        _ => theme::text_subtle(),
    };
    (kind.icon(), ink)
}

/// The colour of an agent, from its name.
pub(crate) fn agent_ink(name: &str) -> Rgba {
    let palette = [
        theme::success(),
        theme::purple(),
        theme::amber(),
        theme::running(),
        theme::accent(),
        theme::needs(),
    ];
    let hash = name.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    palette[hash as usize % palette.len()]
}

#[allow(clippy::too_many_arguments)]
fn highlight_row(
    model: &AppModel,
    at: usize,
    group: Group,
    key: &FileKey,
    who: Option<&str>,
    what: &str,
    age: &str,
    dot: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.workspace_v4;
    let selected = state.current.as_ref() == Some(key);
    let (glyph, ink) = file_icon(key);
    let held = state.holder(key).is_some();
    let target = key.clone();
    let id = SharedString::from(format!("ws-hl:{group:?}:{}", key.id()));
    let selector = id.clone();
    let mark = id.clone();
    let row = div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .h(px(HIGHLIGHT_ROW))
        .flex_shrink_0()
        .relative()
        .pl(px(14.0))
        .pr(px(10.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .when(selected, |row| {
            row.bg(theme::accent_soft()).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(theme::accent()),
            )
        })
        .when(!selected, |row| row.hover(|s| s.bg(theme::surface_hover())))
        .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
            let pin = event.click_count() > 1;
            model.ws_open(
                target.clone(),
                Open {
                    preview: !pin,
                    ..Open::default()
                },
                cx,
            );
            if pin {
                model.ws_pin(&target, cx);
            }
        }))
        .child(
            div()
                .w(px(14.0))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(if dot {
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(agent_ink(who.unwrap_or_default()))
                        .into_any_element()
                } else {
                    icon(glyph, px(13.0), ink).into_any_element()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(theme::text())
                        .child(key.name().to_owned()),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(4.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .children(who.map(|who| {
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(agent_ink(who))
                                .child(who.to_owned())
                        }))
                        .child(div().min_w_0().truncate().child(what.to_owned())),
                ),
        )
        .children((!age.is_empty()).then(|| {
            div()
                .flex_shrink_0()
                .font_family(theme::FONT_MONO)
                .text_size(px(10.5))
                .text_color(theme::text_subtle())
                .child(age.to_owned())
        }))
        .when(held, |row| {
            row.child(icon(Icon::Lock, px(11.0), theme::text_subtle()))
        })
        .children(
            (group == Group::Differs)
                .then(|| differs_letter(state, &key.path))
                .flatten()
                .map(branch_mark),
        );
    // The box slides when what it says changes places (`5.3`).
    let row = match state.highlight_changed {
        Some(changed)
            if !reduced_motion()
                && changed.elapsed() < HIGHLIGHT_ENTERS
                && state
                    .highlight_moved
                    .contains(&format!("{group:?}:{}", key.id())) =>
        {
            row.with_animation(
                ("ws-hl-slide", at),
                Animation::new(HIGHLIGHT_SLIDES).with_easing(ease_out_cubic),
                |row, part| row.opacity(0.35 + 0.65 * part).top(px(-4.0 * (1.0 - part))),
            )
            .into_any_element()
        }
        _ => row.into_any_element(),
    };
    // The mark is on a frame that does not slide, or the column would chase the slide.
    div()
        .relative()
        .flex_shrink_0()
        .child(crate::steady::mark(mark))
        .child(row)
        .into_any_element()
}

/// How a file differs on the branch in view, as Git writes it.
fn differs_letter(state: &super::WorkspaceV4, path: &str) -> Option<&'static str> {
    let change = state.branch_files.as_ref()?.differs.get(path)?;
    Some(match change {
        Change::Modified => "M",
        Change::Added => "A",
        Change::Deleted => "D",
        Change::Untracked => "U",
    })
}

fn branch_mark(letter: &'static str) -> gpui::Div {
    div()
        .flex_shrink_0()
        .font_family(theme::FONT_MONO)
        .text_size(px(10.5))
        .text_color(theme::purple())
        .child(letter)
}

fn tree_row(model: &AppModel, at: usize, row: &Row, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let base = |depth: usize| {
        div()
            .h(px(super::ROW_HEIGHT))
            .w_full()
            .pl(px(8.0 + depth as f32 * 12.0))
            .pr(px(8.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(12.5))
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
    };
    let chevron = |open: bool| {
        div().w(px(12.0)).flex_shrink_0().child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            px(10.0),
            theme::text_subtle(),
        ))
    };
    match row {
        Row::Head { root, title, open } => {
            let root = *root;
            let (glyph, chip) = match root {
                Root::Project => (
                    Icon::Repo,
                    state.view_branch.clone().or_else(|| state.branch_name()),
                ),
                Root::Nebula => (Icon::Cloud, Some("Nebula".to_owned())),
                Root::Wiki => (Icon::BookOpen, None),
            };
            let nebula_folders = state.nebula_folders;
            base(0)
                .id(("ws-root", at))
                .debug_selector(move || format!("ws-root:{root:?}"))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .on_click(cx.listener(move |model, _, _, cx| model.ws_toggle_root(root, cx)))
                .child(chevron(*open))
                .child(icon(glyph, px(12.0), theme::text_muted()))
                .child(div().min_w_0().truncate().child(title.clone()))
                .children(chip.map(|chip| {
                    div()
                        .ml(px(4.0))
                        .px(px(6.0))
                        .rounded_full()
                        .bg(theme::surface_raised())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme::text_muted())
                        .child(chip)
                }))
                .when(root == Root::Nebula && *open, |head| {
                    head.child(div().flex_1()).child(
                        div()
                            .id("ws-nebula-mode")
                            .debug_selector(|| "ws-nebula-mode".into())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme::accent())
                            .on_click(cx.listener(|model, _, _, cx| {
                                cx.stop_propagation();
                                model.workspace_v4.nebula_folders =
                                    !model.workspace_v4.nebula_folders;
                                model.workspace_v4.rows_stale = true;
                                cx.notify();
                            }))
                            .child(if nebula_folders { "Profile" } else { "Folders" }),
                    )
                })
                .into_any_element()
        }
        Row::Section {
            root,
            id,
            title,
            detail,
            depth,
            open,
        } => {
            let root = *root;
            let path = format!("#{id}");
            base(*depth)
                .id(("ws-section", at))
                .debug_selector({
                    let path = path.clone();
                    move || format!("ws-section:{path}")
                })
                .text_color(theme::text_muted())
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_toggle_folder(root, path.clone(), cx)
                }))
                .child(chevron(*open))
                .child(div().min_w_0().truncate().child(title.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(theme::text_subtle())
                        .child(detail.clone()),
                )
                .into_any_element()
        }
        Row::Folder {
            root,
            path,
            name,
            depth,
            open,
            ignored,
        } => {
            let root = *root;
            let target = path.clone();
            let prefix = format!("{path}/");
            let changed = root == Root::Project
                && !open
                && state
                    .listing
                    .git
                    .changes
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(changed, _)| changed.starts_with(&prefix));
            base(*depth)
                .id(("ws-folder", at))
                .debug_selector({
                    let path = path.clone();
                    move || format!("ws-folder:{path}")
                })
                .text_color(if *ignored {
                    theme::text_subtle()
                } else {
                    theme::text_muted()
                })
                .when(*ignored, |row| row.italic())
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_toggle_folder(root, target.clone(), cx)
                }))
                .child(chevron(*open))
                .child(icon(
                    if *open {
                        Icon::FolderOpen
                    } else {
                        Icon::Folder
                    },
                    px(12.0),
                    theme::text_subtle(),
                ))
                .child(div().min_w_0().truncate().child(name.clone()))
                .when(changed, |row| {
                    row.child(div().flex_1())
                        .child(div().size(px(5.0)).rounded_full().bg(theme::warning()))
                })
                .into_any_element()
        }
        Row::File {
            key,
            name,
            depth,
            ignored,
            dim,
        } => file_tree_row(
            model,
            at,
            key,
            name,
            *depth,
            *ignored,
            *dim,
            base(*depth),
            cx,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn file_tree_row(
    model: &AppModel,
    at: usize,
    key: &FileKey,
    name: &str,
    _depth: usize,
    ignored: bool,
    dim: bool,
    base: Div,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.workspace_v4;
    let selected = state.current.as_ref() == Some(key);
    let (glyph, ink) = file_icon(key);
    let change = (key.root == Root::Project)
        .then(|| state.listing.git.changes.get(&key.path).copied())
        .flatten();
    let other = state.differs(&key.path) && key.root == Root::Project;
    let held = state.holder(key).map(|holder| holder.agent.clone());
    let read_by = state
        .reading
        .iter()
        .find(|(path, _, _)| key.root == Root::Project && *path == key.path)
        .map(|(_, agent, _)| agent.clone());
    let stars = (key.root == Root::Project)
        .then(|| state.notes.get(&key.path).map(|note| note.stars.len()))
        .flatten()
        .filter(|count| *count > 0);
    let tint = match change {
        Some(Change::Modified) => Some(theme::warning()),
        Some(Change::Added | Change::Untracked) => Some(theme::success()),
        _ => None,
    };
    let target = key.clone();
    let selector = key.id();
    base.id(("ws-file", at))
        .debug_selector(move || format!("ws-file:{selector}"))
        .relative()
        .text_color(match tint {
            Some(tint) => tint,
            None if ignored || dim => theme::text_subtle(),
            None => theme::text_muted(),
        })
        .when(ignored, |row| row.italic())
        .when(dim, |row| row.opacity(0.6))
        .when(selected, |row| {
            row.bg(theme::accent_soft())
                .text_color(theme::text())
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(theme::accent()),
                )
        })
        .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
            let pin = event.click_count() > 1;
            model.ws_open(
                target.clone(),
                Open {
                    preview: !pin,
                    ..Open::default()
                },
                cx,
            );
            if pin {
                model.ws_pin(&target, cx);
            }
        }))
        .child(div().w(px(12.0)).flex_shrink_0())
        .child(icon(glyph, px(12.0), ink))
        .child(div().min_w_0().truncate().child(name.to_owned()))
        .child(div().flex_1())
        .children(read_by.map(|agent| icon(Icon::Eye, px(11.0), agent_ink(&agent))))
        .children(held.map(|agent| icon(Icon::Lock, px(11.0), agent_ink(&agent))))
        .children(stars.map(|count| {
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .text_size(px(10.5))
                .text_color(theme::text_subtle())
                .child(icon(Icon::Star, px(9.0), theme::text_subtle()))
                .child(count.to_string())
        }))
        .children(change.map(|change| {
            let letter = match change {
                Change::Modified => "M",
                Change::Added => "A",
                Change::Deleted => "D",
                Change::Untracked => "U",
            };
            div()
                .font_family(theme::FONT_MONO)
                .text_size(px(10.5))
                .text_color(tint.unwrap_or_else(theme::text_subtle))
                .child(letter)
        }))
        .children(
            (other && change.is_none())
                .then(|| differs_letter(state, &key.path))
                .flatten()
                .map(branch_mark),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ center

/// A project with code asks once how its Sky begins (`I96`, `N262`); after the answer it lives
/// in the panel. Over a file that is open it is one line, and the reading keeps its room.
fn mapping_question(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    use crate::workspace::BrownfieldOnboardingState;
    if model.workspace.read(cx).brownfield.state != BrownfieldOnboardingState::Pending {
        return None;
    }
    let card = |cx: &mut Context<AppModel>| {
        div()
            .flex_shrink_0()
            .p(px(8.0))
            .child(mapping_card(model, cx))
    };
    if model.workspace_v4.current.is_none() {
        return Some(card(cx).into_any_element());
    }
    let open = model.workspace_v4.mapping_open;
    let line = div()
        .debug_selector(|| "ws-mapping-line".into())
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme::border())
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .child(icon(Icon::Star, px(13.0), theme::accent()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child("This project already has code, and the app can make its Sky from it."),
        )
        .child(
            super::view_bars::action(
                "ws-mapping-choose",
                None,
                if open { "Close" } else { "Choose how" },
                false,
            )
            .on_click(cx.listener(move |model, _, _, cx| {
                model.workspace_v4.mapping_open = !open;
                cx.notify();
            })),
        );
    Some(
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(line)
            .children(open.then(|| card(cx)))
            .into_any_element(),
    )
}

pub(crate) fn mapping_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let onboarding = model.workspace.read(cx).brownfield.clone();
    let ways = crate::observatory_v4::charge::onboarding(model, "workspace", cx);
    let active = model
        .workspace_v4
        .current
        .as_ref()
        .filter(|key| key.root == Root::Project)
        .map(|key| key.path.clone());
    crate::workspace_view::brownfield_onboarding_card(
        onboarding,
        ways,
        active,
        model.confirm_brownfield_revoke,
        cx,
    )
    .into_any_element()
}

fn center(model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>) -> AnyElement {
    let column = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .relative();
    let Some(key) = model.workspace_v4.current.clone() else {
        if let Some(error) = model.workspace_v4.error.clone() {
            return column.child(unread(error, cx)).into_any_element();
        }
        return column
            .children(mapping_question(model, cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .text_color(theme::text_subtle())
                    .child(icon(Icon::FileText, px(28.0), theme::text_subtle()))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .child("Choose a file in the tree, or search for one above."),
                    ),
            )
            .into_any_element();
    };
    let body = body(model, &key, window, cx);
    column
        .children(mapping_question(model, cx))
        .child(tabs(model, cx))
        .child(super::view_bars::path_bar(model, &key, cx))
        .children(super::view_bars::banners(model, &key, cx))
        .children(super::pick::seek_line(model, cx))
        .child(entering(model, body))
        .children(flying_chip(model, &key))
        .into_any_element()
}

/// The project could not be listed: what happened, and how to try again.
fn unread(error: String, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .debug_selector(|| "ws-unread".into())
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(32.0))
        .child(icon(Icon::TriangleAlert, px(28.0), theme::warning()))
        .child(
            div()
                .max_w(px(420.0))
                .text_size(px(13.0))
                .text_color(theme::text_muted())
                .child(error),
        )
        .child(
            super::view_bars::action("ws-retry", Some(Icon::RotateCw), "Try again", false)
                .on_click(cx.listener(|model, _, _, cx| model.ws_list(cx))),
        )
        .into_any_element()
}

/// Arriving from another screen, the name of the file flies to its tab (`5.3`).
fn flying_chip(model: &AppModel, key: &FileKey) -> Option<AnyElement> {
    let arrival = model.workspace_v4.arrival.as_ref()?;
    if reduced_motion() || arrival.at.elapsed() >= CHIP_FLIES {
        return None;
    }
    let tab = model
        .workspace_v4
        .tabs
        .iter()
        .position(|tab| &tab.key == key)
        .unwrap_or(0);
    let to = 12.0 + tab as f32 * 140.0;
    let (glyph, ink) = file_icon(key);
    let serial = arrival.at.elapsed().as_millis() as usize / 100_000;
    let chip = div()
        .debug_selector(|| "ws-flying-chip".into())
        .absolute()
        .h(px(26.0))
        .px(px(10.0))
        .rounded_full()
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::accent())
        .shadow(theme::floating_shadow())
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.0))
        .child(icon(glyph, px(12.0), ink))
        .child(key.name().to_owned());
    Some(
        chip.with_animation(
            ("ws-chip", serial),
            Animation::new(CHIP_FLIES).with_easing(crate::motion::cubic_bezier(0.4, 0.0, 0.2, 1.0)),
            move |chip, part| {
                let fade = if part < 0.75 {
                    1.0
                } else {
                    1.0 - (part - 0.75) * 4.0
                };
                chip.left(px(260.0 + (to - 260.0) * part))
                    .top(px(300.0 * (1.0 - part) + 6.0 * part))
                    .opacity(fade)
            },
        )
        .into_any_element(),
    )
}

/// The reading comes in the way the developer moved (`5.3`).
fn entering(model: &AppModel, body: AnyElement) -> AnyElement {
    let state = &model.workspace_v4;
    let entrance = state.entrance;
    let serial = state.entrance_serial;
    let frame = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(body);
    if entrance == Entrance::None {
        return frame.into_any_element();
    }
    let reduced = reduced_motion();
    let duration = if reduced {
        crate::motion::REDUCED_FADE
    } else {
        match entrance {
            Entrance::Open => super::OPENS,
            Entrance::Follow | Entrance::Back => super::FOLLOWS,
            _ => super::TAB_SLIDES,
        }
    };
    frame
        .with_animation(
            ("ws-entrance", serial),
            Animation::new(duration).with_easing(ease_out_cubic),
            move |frame, part| {
                let rest = 1.0 - part;
                let frame = frame.opacity(if reduced { part } else { 0.2 + 0.8 * part });
                if reduced {
                    return frame;
                }
                match entrance {
                    Entrance::Open => frame.top(px(8.0 * rest)),
                    Entrance::Follow | Entrance::Right => frame.left(px(28.0 * rest)),
                    Entrance::Back | Entrance::Left => frame.left(px(-28.0 * rest)),
                    Entrance::None => frame,
                }
            },
        )
        .into_any_element()
}

/// The name of a tab in two: what may be cut, and the type, which always shows.
pub(crate) fn tab_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 9 => name.split_at(at),
        _ => (name, ""),
    }
}

/// The name of a tab in `room` pixels: cut in its middle when it is long, so the type is always
/// there, right after the cut. Measured once for each name.
fn tab_words(name: &str, room: f32, cx: &gpui::App) -> SharedString {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CUT: RefCell<HashMap<(String, u32), SharedString>> = RefCell::default();
    }
    let asked = (name.to_owned(), room as u32);
    if let Some(cut) = CUT.with_borrow(|cut| cut.get(&asked).cloned()) {
        return cut;
    }
    let system = cx.text_system();
    let font = system.resolve_font(&gpui::font(theme::FONT_UI));
    let wide = |c: char| {
        system
            .advance(font, px(12.5), c)
            .map_or(7.0, |advance| f32::from(advance.width))
    };
    let cut = SharedString::from(cut_name(name, room, wide));
    CUT.with_borrow_mut(|kept| {
        if kept.len() > 500 {
            kept.clear();
        }
        kept.insert(asked, cut.clone());
    });
    cut
}

pub(crate) fn cut_name(name: &str, room: f32, wide: impl Fn(char) -> f32) -> String {
    let measure = |text: &str| text.chars().map(&wide).sum::<f32>();
    if measure(name) <= room {
        return name.to_owned();
    }
    let (stem, kind) = tab_name(name);
    // A hair of room, or the cut and the dot of the type read as four dots.
    let mut left = room - measure(kind) - wide('…') - 1.5;
    let kept: String = stem
        .chars()
        .take_while(|&c| {
            left -= wide(c);
            left >= 0.0
        })
        .collect();
    format!("{}…\u{200a}{kind}", kept.trim_end())
}

fn tabs(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let tabs: Vec<AnyElement> = state
        .tabs
        .iter()
        .enumerate()
        .map(|(at, tab)| {
            let key = tab.key.clone();
            let selected = state.current.as_ref() == Some(&tab.key);
            let (glyph, ink) = if tab.key.is_changes() {
                (Icon::GitCompare, theme::warning())
            } else {
                file_icon(&tab.key)
            };
            let held = state.holder(&tab.key).is_some();
            let dirty = state.editing.as_ref().is_some_and(|editing| {
                editing.key == tab.key && editing.editor.read(cx).buffer.text() != editing.original
            });
            let sound = super::media::tab_mark(model, &tab.key, cx);
            // What is left between the icon and the close button.
            let room = super::TAB_WIDTH
                - 62.0
                - if held { 16.0 } else { 0.0 }
                - if dirty { 12.0 } else { 0.0 }
                - if sound.is_some() { 18.0 } else { 0.0 };
            let id = SharedString::from(format!("ws-tab:{}", tab.key.id()));
            let selector = id.clone();
            let close_key = tab.key.clone();
            let pin_key = tab.key.clone();
            let element = div()
                .id(id.clone())
                .group(id)
                .debug_selector(move || selector.to_string())
                .relative()
                .flex_shrink_0()
                .h_full()
                .w(px(super::TAB_WIDTH))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .border_r_1()
                .border_color(theme::border())
                .cursor_pointer()
                .text_size(px(12.5))
                .when(tab.preview, |t| t.italic())
                .text_color(if selected {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(selected, |t| {
                    t.bg(theme::surface_raised()).child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top_0()
                            .h(px(2.0))
                            .bg(theme::accent()),
                    )
                })
                .when(!selected, |t| t.hover(|s| s.bg(theme::surface_hover())))
                .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() > 1 {
                        model.ws_pin(&pin_key, cx);
                    }
                    model.ws_select_tab(key.clone(), cx);
                }))
                .on_mouse_down(gpui::MouseButton::Middle, {
                    let key = close_key.clone();
                    cx.listener(move |model, _, _, cx| model.ws_close_tab(&key, cx))
                })
                .tooltip(text_tooltip(tab.key.path.clone()))
                .child(icon(glyph, px(12.0), ink))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(tab_words(tab.key.name(), room, cx)),
                )
                .children(sound)
                .when(held, |t| {
                    t.child(icon(Icon::Lock, px(10.0), theme::success()))
                })
                .when(dirty, |t| {
                    t.child(div().size(px(6.0)).rounded_full().bg(theme::warning()))
                })
                .child(
                    div()
                        .id(("ws-tab-close", at))
                        .debug_selector(move || format!("ws-tab-close:{at}"))
                        .size(px(18.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .hover(|s| s.bg(theme::border_strong()))
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.ws_close_tab(&close_key, cx);
                        }))
                        .child(icon(Icon::X, px(10.0), theme::text_muted())),
                );
            if reduced_motion() || tab.entered.elapsed() >= TAB_ENTERS {
                element.into_any_element()
            } else {
                element
                    .with_animation(
                        ("ws-tab-enter", at),
                        Animation::new(TAB_ENTERS).with_easing(ease_out_cubic),
                        |tab, part| tab.opacity(part).top(px(6.0 * (1.0 - part))),
                    )
                    .into_any_element()
            }
        })
        .collect();
    div()
        .id("ws-tabs")
        .debug_selector(|| "ws-tabs".into())
        .flex_shrink_0()
        .h(px(36.0))
        .flex()
        .overflow_x_scroll()
        .track_scroll(&state.tab_strip)
        .on_hover(cx.listener(|model, hovered, _, cx| {
            model.workspace_v4.tabs_hovered = *hovered;
            if !*hovered && model.workspace_v4.tab_tail > 0.0 {
                model.workspace_v4.tab_tail = 0.0;
                cx.notify();
            }
        }))
        .border_b_1()
        .border_color(theme::border())
        .children(tabs)
        .when(state.tab_tail > 0.0, |strip| {
            strip.child(div().flex_shrink_0().w(px(state.tab_tail)))
        })
        .into_any_element()
}

fn body(
    model: &mut AppModel,
    key: &FileKey,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.workspace_v4;
    if key.is_changes() {
        return super::read_code::changes(model, cx);
    }
    if state.editing.as_ref().is_some_and(|e| &e.key == key) {
        return super::edit::surface(model, cx);
    }
    if state.diff.as_ref().is_some_and(|d| &d.key == key) {
        return super::read_code::diff(model, cx);
    }
    let Some(doc) = state.docs.get(key).cloned() else {
        let words = state
            .read_errors
            .get(key)
            .cloned()
            .unwrap_or_else(|| "Reading…".into());
        return div()
            .p(px(24.0))
            .text_size(px(13.0))
            .text_color(theme::text_subtle())
            .child(words)
            .into_any_element();
    };
    if let Some(stage) = state.stage.clone().filter(|stage| stage.of() == key)
        && let Some(large) = super::lens::stage(model, &doc, &stage, cx)
    {
        return large;
    }
    let state = &model.workspace_v4;
    let mode = state.mode_of(&doc);
    if mode == Mode::Source && !matches!(doc.kind, files::Kind::Image) {
        return super::read_code::source(model, &doc, cx);
    }
    if mode == Mode::Tree {
        return super::read_code::data_tree(model, &doc, window, cx);
    }
    match doc.kind {
        files::Kind::Markdown | files::Kind::Wiki if !doc.blocks.is_empty() => {
            super::read_page::page(model, &doc, cx)
        }
        files::Kind::Note if !doc.blocks.is_empty() => super::read_page::note(model, &doc, cx),
        files::Kind::Code(_) | files::Kind::Text => super::read_code::source(model, &doc, cx),
        files::Kind::Data(_) => super::read_code::data_tree(model, &doc, window, cx),
        files::Kind::Csv => super::read_code::table(model, &doc, window, cx),
        files::Kind::Log => super::read_code::log(model, &doc, cx),
        files::Kind::OpenApi(_) => super::read_other::openapi(model, &doc, cx),
        files::Kind::Schema => super::read_other::schema(model, &doc, cx),
        files::Kind::Drawing => super::read_other::drawing(model, &doc, cx),
        files::Kind::Env => super::read_other::env(model, &doc, cx),
        files::Kind::Notebook => super::read_other::notebook(model, &doc, cx),
        files::Kind::Html => super::read_other::html(model, &doc, cx),
        files::Kind::Svg => super::read_other::svg(model, &doc, cx),
        files::Kind::Image => super::read_other::image(model, &doc, cx),
        files::Kind::Audio | files::Kind::Video => super::media::player(model, &doc, window, cx),
        files::Kind::Pdf => super::pdf::pages(model, &doc, window, cx),
        files::Kind::Document | files::Kind::Slides if !doc.blocks.is_empty() => {
            super::read_page::page(model, &doc, cx)
        }
        files::Kind::Workbook if !doc.sheets.is_empty() => {
            let sheets = std::sync::Arc::clone(&doc.sheets);
            super::read_binary::sheets(model, &doc, &sheets, false, window, cx)
        }
        files::Kind::Document | files::Kind::Slides | files::Kind::Workbook => {
            let why = if doc.truncated {
                "it is too large"
            } else {
                "it is closed by a password or damaged"
            };
            super::read_other::card_because(model, &doc, Some(why.into()), cx)
        }
        files::Kind::Database => super::read_binary::database(model, &doc, window, cx),
        files::Kind::Font => super::read_binary::font(model, &doc, cx),
        files::Kind::Zip => super::read_other::zip(model, &doc, cx),
        files::Kind::Binary => super::read_binary::bytes(model, &doc, cx),
        files::Kind::Card(_) => super::read_other::card(model, &doc, cx),
        _ => super::read_code::source(model, &doc, cx),
    }
}

/// Star states, as words and colours.
pub(crate) fn star_state(star: Option<&SurveyStar>) -> (&'static str, Rgba) {
    use ikore_core::sky_ui::SkyStarState;
    match star.map(|star| star.state) {
        Some(SkyStarState::Verified) => ("verified", theme::success()),
        Some(SkyStarState::Stale) => ("stale", theme::amber()),
        Some(SkyStarState::Quarantined) => ("set aside", theme::needs()),
        Some(SkyStarState::Pending) => ("planned", theme::gray()),
        Some(SkyStarState::Unverified) | None => ("not verified", theme::gray()),
    }
}

/// The words for when a file last changed.
pub(crate) fn changed_words(at: i64, now: i64) -> String {
    if at <= 0 {
        return "unknown".into();
    }
    let age = age_words(at, now);
    if age == "now" {
        "just now".into()
    } else {
        format!("{age} ago")
    }
}

fn readout(id: &'static str, text: String) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap_1()
        .font_family(theme::FONT_MONO)
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

/// The project's files and the agents in them now, in the status bar.
pub(crate) fn status_left(model: &AppModel) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    if state.listed.is_none() || state.listing.entries.is_empty() {
        return Vec::new();
    }
    let files = state.listing.entries.iter().filter(|e| !e.folder).count();
    let mut out = vec![readout(
        "status-ws-files",
        format!("{files} {}", if files == 1 { "file" } else { "files" }),
    )];
    let writing = state
        .agents
        .holders
        .iter()
        .filter(|holder| state.now() - holder.last_write_ms < 120_000)
        .map(|holder| holder.agent.clone())
        .chain(state.reading.iter().map(|(_, agent, _)| agent.clone()))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    if let Some(coverage) = state.coverage {
        out.push(readout(
            "status-ws-sky",
            format!("Sky: {:.0}% charted", coverage * 100.0),
        ));
    }
    if writing > 0 {
        out.push(readout(
            "status-ws-agents",
            format!(
                "{writing} {} in the files now",
                if writing == 1 { "agent" } else { "agents" }
            ),
        ));
    }
    out
}

/// The line endings, encoding and type of the open file.
pub(crate) fn status_right(model: &AppModel, cx: &gpui::App) -> Vec<AnyElement> {
    let Some(doc) = model.workspace_v4.doc() else {
        return Vec::new();
    };
    if doc.text.is_empty() {
        return vec![readout("status-ws-type", doc.kind.label().to_owned())];
    }
    // While writing, where the caret is.
    let caret = model.workspace_v4.editing.as_ref().map(|editing| {
        let head = editing.editor.read(cx).buffer.selection().head;
        readout(
            "status-ws-caret",
            format!("Ln {}, Col {}", head.line + 1, head.column + 1),
        )
    });
    let endings = if doc.text.contains("\r\n") {
        "CRLF"
    } else {
        "LF"
    };
    caret
        .into_iter()
        .chain([
            readout("status-ws-encoding", doc.encoding.label().into()),
            readout("status-ws-endings", endings.into()),
            readout("status-ws-type", doc.kind.label().to_owned()),
        ])
        .collect()
}

pub(crate) fn root_label(root: Root) -> &'static str {
    match root {
        Root::Project => "Project",
        Root::Nebula => "Nebula",
        Root::Wiki => "Wiki",
    }
}
