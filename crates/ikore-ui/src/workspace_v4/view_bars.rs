//! The lines around the reading: the path of the file with its actions, what there is to say
//! about it, and the branch chip of the top line.

use crate::appearance::geometry::{Side, Surface};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontWeight, Rgba, SharedString, anchored,
    deferred, div, prelude::*, px,
};
use ikore_core::workspace_reading::Change;

use super::{FileKey, Mode, NOTICE_ENTERS, Root, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion::{ease_out_cubic, reduced_motion};
use crate::theme;
use crate::widgets::{icon, text_tooltip};

/// A small button of the path bar or of a notice: an icon, a word, lit when on.
pub(crate) fn action(
    id: impl Into<SharedString>,
    glyph: Option<Icon>,
    words: impl Into<SharedString>,
    on: bool,
) -> gpui::Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .rounded(px(6.0))
        .control_corners()
        .text_size(px(12.0))
        .cursor_pointer()
        .text_color(if on {
            theme::accent()
        } else {
            theme::text_muted()
        })
        .when(on, |b| b.bg(theme::accent_soft()))
        .hover(|b| b.bg(theme::surface_hover()).text_color(theme::text()))
        .children(glyph.map(|glyph| {
            icon(
                glyph,
                px(12.0),
                if on {
                    theme::accent()
                } else {
                    theme::text_muted()
                },
            )
        }))
        .child(words.into())
}

/// The one thing to do next, solid: a save with something to save, the way out of a card.
pub(crate) fn primary(
    id: impl Into<SharedString>,
    glyph: Option<Icon>,
    words: impl Into<SharedString>,
) -> gpui::Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .rounded(px(6.0))
        .control_corners()
        .bg(theme::accent())
        .text_size(px(12.0))
        .font_weight(theme::strong())
        .text_color(theme::on_accent())
        .cursor_pointer()
        .hover(|b| b.bg(theme::accent_hover()))
        .children(glyph.map(|glyph| icon(glyph, px(12.0), theme::on_accent())))
        .child(words.into())
}

/// The ways to look at one thing, side by side, the chosen one raised.
pub(crate) fn choices(id: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(1.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .control_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
}

pub(crate) fn choice(
    id: impl Into<SharedString>,
    words: impl Into<SharedString>,
    chosen: bool,
) -> gpui::Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .relative()
        .h(px(20.0))
        .px(px(9.0))
        .flex()
        .items_center()
        .rounded(px(6.0))
        .control_corners()
        .text_size(px(12.0))
        .cursor_pointer()
        .map(|side| {
            if chosen {
                side.bg(theme::surface())
                    .text_color(theme::text())
                    .child(crate::widgets::ring(
                        theme::border_strong(),
                        crate::appearance::profiles::active().profile.shape.outline,
                        0.0,
                        if crate::appearance::profiles::active().is_v4() {
                            6.
                        } else {
                            crate::appearance::profiles::active()
                                .profile
                                .shape
                                .control_radius
                        },
                    ))
            } else {
                side.text_color(theme::text_muted())
                    .hover(|side| side.text_color(theme::text()))
            }
        })
        .child(words.into())
}

/// What stands for a symbol in the path, its menu and the panel.
pub(crate) fn symbol_icon(kind: ikore_editor::outline::SymbolKind) -> Icon {
    use ikore_editor::outline::SymbolKind;
    match kind {
        SymbolKind::Function => Icon::CodeFile,
        SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait => Icon::Braces,
        SymbolKind::Impl => Icon::Package,
        SymbolKind::Const => Icon::Hash,
        SymbolKind::Module => Icon::Folder,
        SymbolKind::Heading => Icon::Outline,
    }
}

/// Why a file cannot be edited now, if it cannot.
pub(crate) fn edit_block(model: &AppModel, key: &FileKey, doc: &files::Doc) -> Option<String> {
    let state = &model.workspace_v4;
    if key.root != Root::Project {
        return Some("This root is read only".into());
    }
    if let Some(holder) = state.holder(key) {
        return Some(format!(
            "{} holds this file until it commits or ends",
            if holder.agent.is_empty() {
                &holder.execution
            } else {
                &holder.agent
            }
        ));
    }
    if state.view_branch.is_some() {
        return Some("You are reading another branch: read only".into());
    }
    if super::backend::is_environment(&key.path) {
        return Some("Values stay hidden here: edit this file in your own editor".into());
    }
    if std::str::from_utf8(&doc.bytes).is_err() {
        // Saving would write the text read, not the bytes on disk.
        return Some(format!(
            "{}, not UTF-8: saving here would change how it is written",
            if doc.encoding == ikore_editor::decode::Encoding::Utf8 {
                "Mixed text"
            } else {
                doc.encoding.label()
            }
        ));
    }
    if doc.truncated {
        return Some("Too large to edit here".into());
    }
    None
}

pub(crate) fn path_bar(model: &AppModel, key: &FileKey, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let mut left = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .overflow_hidden()
        .text_size(px(12.5))
        .text_color(theme::text_muted());
    let pill = |id: &'static str, words: String| {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_shrink_0()
            .h(px(22.0))
            .pl(px(6.0))
            .pr(px(9.0))
            .mr(px(4.0))
            .rounded_full()
            .border_1()
            .border_color(theme::border())
            .frame()
            .flex()
            .items_center()
            .gap(px(3.0))
            .text_size(px(11.5))
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
            .child(icon(Icon::ChevronLeft, px(11.0), theme::text_muted()))
            .child(words)
    };
    if let Some(arrival) = &state.arrival {
        left = left.child(
            pill("ws-arrival-back", format!("Back to {}", arrival.label))
                .on_click(cx.listener(|model, _, window, cx| model.ws_leave_visit(window, cx))),
        );
    } else if let Some(previous) = state.back.last() {
        left = left.child(
            pill("ws-back", previous.name().to_owned())
                .on_click(cx.listener(|model, _, _, cx| model.ws_back(cx))),
        );
    }
    let separator = || icon(Icon::ChevronRight, px(9.0), theme::text_subtle());
    if key.is_changes() {
        left = left
            .child(icon(Icon::GitCompare, px(12.0), theme::warning()))
            .child(div().text_color(theme::text()).child("Uncommitted changes"))
            .child(
                div()
                    .ml(px(6.0))
                    .text_color(theme::text_subtle())
                    .child("all in one view"),
            );
    } else {
        if key.root != Root::Project {
            left = left
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(18.0))
                        .px(px(7.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .border_1()
                        .border_color(theme::border_strong())
                        .control_edge(None)
                        .text_size(px(11.0))
                        .child(super::view::root_label(key.root)),
                )
                .child(separator());
        }
        for part in key.folder().split('/').filter(|part| !part.is_empty()) {
            left = left
                .child(div().flex_shrink_0().child(part.to_owned()))
                .child(separator());
        }
        let (glyph, ink) = super::view::file_icon(key);
        left = left.child(icon(glyph, px(13.0), ink)).child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text())
                .child(key.name().to_owned()),
        );
        if let Some(symbol) = model.ws_symbol() {
            left = left.child(separator()).child(
                div()
                    .id("ws-symbol")
                    .debug_selector(|| "ws-symbol".into())
                    .min_w_0()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(5.0))
                    .rounded(px(5.0))
                    .control_corners()
                    .text_color(theme::text())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::surface_hover()))
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.workspace_v4.symbol_menu = !model.workspace_v4.symbol_menu;
                        cx.notify();
                    }))
                    .child(icon(
                        symbol_icon(symbol.kind),
                        px(12.0),
                        theme::text_muted(),
                    ))
                    .child(div().min_w_0().truncate().child(symbol.label())),
            );
        }
    }

    let mut right = div().flex_shrink_0().flex().items_center().gap(px(4.0));
    let doc = state.docs.get(key).cloned();
    let editing = state.editing.as_ref().is_some_and(|e| &e.key == key);
    let diffing = state.diff.as_ref().is_some_and(|d| &d.key == key);
    if let Some(doc) = &doc {
        let modes = doc.kind.modes();
        if !modes.is_empty() && !editing && !diffing {
            let chosen = state.mode_of(doc);
            let track = choices("ws-modes").children(modes.iter().map(|(mode, words)| {
                let mode = *mode;
                choice(format!("ws-mode:{words}"), *words, mode == chosen)
                    .on_click(cx.listener(move |model, _, _, cx| model.ws_set_mode(mode, cx)))
            }));
            right = right.child(track);
        }
        let code = matches!(doc.kind, files::Kind::Code(_));
        if code && !editing && !diffing && state.authors.contains_key(&key.path) {
            right = right.child(
                action(
                    "ws-authorship",
                    Some(Icon::Users),
                    "Authorship",
                    state.show_authors,
                )
                .tooltip(text_tooltip("Who wrote each line"))
                .on_click(cx.listener(|model, _, _, cx| {
                    model.workspace_v4.show_authors = !model.workspace_v4.show_authors;
                    cx.notify();
                })),
            );
        }
        let against_branch = state.view_branch.is_some() && state.differs(&key.path);
        if (against_branch || state.heads.contains_key(&key.path))
            && !editing
            && key.root == Root::Project
            && !super::backend::is_environment(&key.path)
        {
            let words = if diffing {
                "Close the diff"
            } else if against_branch {
                "Compare with main"
            } else {
                "View diff"
            };
            right = right.child(
                action("ws-diff", Some(Icon::GitCompare), words, diffing)
                    .on_click(cx.listener(|model, _, _, cx| model.ws_toggle_diff(cx))),
            );
        }
        if doc.kind.editable() && !editing {
            match edit_block(model, key, doc) {
                Some(why) => {
                    right = right.child(
                        action("ws-edit", Some(Icon::Lock), "Edit", false)
                            .opacity(0.5)
                            .cursor_default()
                            .tooltip(text_tooltip(why)),
                    );
                }
                None => {
                    right = right.child(
                        action("ws-edit", Some(Icon::Pencil), "Edit", false)
                            .tooltip(text_tooltip("Edit the raw text"))
                            .on_click(
                                cx.listener(|model, _, window, cx| model.ws_start_edit(window, cx)),
                            ),
                    );
                }
            }
        }
    }
    if !key.is_changes() {
        let copy = key.clone();
        right = right.child(
            div()
                .id("ws-copy-path")
                .debug_selector(|| "ws-copy-path".into())
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .control_corners()
                .cursor_pointer()
                .hover(|b| b.bg(theme::surface_hover()))
                .tooltip(text_tooltip("Copy the path"))
                .on_click(cx.listener(move |model, _, _, cx| model.ws_copy_path(&copy, cx)))
                .child(icon(Icon::Copy, px(12.0), theme::text_muted())),
        );
    }
    let mut bar = div()
        .id("ws-path-bar")
        .debug_selector(|| "ws-path-bar".into())
        .flex_shrink_0()
        .relative()
        .h(px(34.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .divider(Side::Bottom)
        .child(left)
        .child(right);
    if state.symbol_menu
        && let Some(doc) = &doc
    {
        bar = bar.child(symbol_menu(doc, cx));
    }
    bar.into_any_element()
}

fn symbol_menu(doc: &files::Doc, cx: &mut Context<AppModel>) -> AnyElement {
    let rows = doc
        .symbols
        .iter()
        .take(200)
        .enumerate()
        .map(|(at, symbol)| {
            let line = symbol.line;
            let key = doc.key.clone();
            div()
                .id(("ws-symbol-row", at))
                .flex_shrink_0()
                .h(px(26.0))
                .pl(px(12.0 + symbol.depth as f32 * 14.0))
                .pr(px(12.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .cursor_pointer()
                .hover(|s| s.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.symbol_menu = false;
                    model.ws_open(
                        key.clone(),
                        super::nav::Open {
                            line: Some(line),
                            ..Default::default()
                        },
                        cx,
                    );
                }))
                .child(icon(
                    symbol_icon(symbol.kind),
                    px(12.0),
                    theme::text_subtle(),
                ))
                .child(div().min_w_0().truncate().child(symbol.label()))
                .child(div().flex_1())
                .child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(10.5))
                        .text_color(theme::text_subtle())
                        .child(line.to_string()),
                )
        });
    let sheet = crate::sheet::look(
        div()
            .id("ws-symbol-menu")
            .debug_selector(|| "ws-symbol-menu".into())
            .occlude()
            .w(px(300.0))
            .max_h(px(360.0))
            .overflow_y_scroll()
            .py(px(6.0))
            .flex()
            .flex_col(),
    )
    .on_mouse_down_out(cx.listener(|model, _, _, cx| {
        model.workspace_v4.symbol_menu = false;
        cx.notify();
    }))
    .children(rows);
    div()
        .absolute()
        .left(px(120.0))
        .top(px(32.0))
        .child(deferred(anchored().snap_to_window().child(sheet)).with_priority(2))
        .into_any_element()
}

struct Notice {
    id: &'static str,
    tone: Rgba,
    glyph: AnyElement,
    words: AnyElement,
    actions: Vec<AnyElement>,
}

fn words(
    strong: impl Into<String>,
    strong_ink: Rgba,
    rest: impl Into<String>,
    small: Option<String>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(4.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .font_weight(theme::strong())
                        .text_color(strong_ink)
                        .child(strong.into()),
                )
                .child(div().text_color(theme::text()).child(rest.into())),
        )
        .children(small.map(|small| {
            div()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(small)
        }))
        .into_any_element()
}

pub(crate) fn banners(
    model: &AppModel,
    key: &FileKey,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let mut notices: Vec<Notice> = Vec::new();
    let Some(doc) = state.docs.get(key).cloned() else {
        return Vec::new();
    };
    if let Some(diff) = state.diff.as_ref().filter(|diff| &diff.key == key) {
        notices.push(Notice {
            id: "diff",
            tone: theme::accent(),
            glyph: icon(Icon::GitCompare, px(14.0), theme::accent()).into_any_element(),
            words: words(
                "Diff",
                theme::accent(),
                format!("· {} ⇄ {}", diff.left_label, diff.right_label),
                Some("Equal stretches stay closed; click one to open it.".into()),
            ),
            actions: vec![
                action("ws-close-diff", None, "Back to the file", false)
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.workspace_v4.diff = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            ],
        });
    }
    let branch_differs = state.view_branch.is_some() && state.differs(&key.path);
    if let Some(holder) = state.holder(key).filter(|_| !branch_differs) {
        let agent = if holder.agent.is_empty() {
            "An agent".to_owned()
        } else {
            holder.agent.clone()
        };
        let writing = state.now() - holder.last_write_ms < 15_000;
        let since = chrono::DateTime::from_timestamp_millis(holder.since_ms)
            .map(|time| {
                time.with_timezone(&chrono::Local)
                    .format("%H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let execution = holder.execution.clone();
        let mut actions = vec![
            action("ws-to-logs", Some(Icon::ScrollText), "See in Logs", false)
                .on_click(
                    cx.listener(move |model, _, _, cx| model.ws_to_logs(execution.clone(), cx)),
                )
                .into_any_element(),
        ];
        if state.follow || writing {
            actions.push(
                action(
                    "ws-follow",
                    Some(Icon::Eye),
                    format!("Follow {agent}"),
                    state.follow,
                )
                .tooltip(text_tooltip("The view keeps to the line being written"))
                .on_click(cx.listener(|model, _, _, cx| {
                    model.workspace_v4.follow = !model.workspace_v4.follow;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        let ink = state.agent_ink(&agent);
        let pulse = gpui::div().size(px(9.0)).rounded_full().bg(ink);
        let glyph = if writing && !reduced_motion() {
            pulse
                .with_animation("ws-writing", crate::motion::soft_pulse(), |dot, part| {
                    dot.opacity(0.35 + 0.65 * part)
                })
                .into_any_element()
        } else {
            pulse.into_any_element()
        };
        notices.push(Notice {
            id: "held",
            tone: ink,
            glyph,
            words: words(
                agent.clone(),
                state.agent_words(&agent),
                format!(
                    "{} this file · {} · since {since}",
                    if writing { "writes" } else { "wrote" },
                    holder.execution
                ),
                Some(if writing {
                    "Read only until the run commits or ends. New lines show as they are written."
                        .into()
                } else {
                    "Read only until the run commits or ends. Nobody is writing it right now."
                        .into()
                }),
            ),
            actions,
        });
    }
    if let Some((_, agent, execution)) = state
        .reading
        .iter()
        .find(|(path, _, _)| key.root == Root::Project && *path == key.path)
        .filter(|_| state.holder(key).is_none() && !branch_differs)
    {
        let execution = execution.clone();
        let ink = state.agent_ink(agent);
        notices.push(Notice {
            id: "read",
            tone: ink,
            glyph: icon(Icon::Eye, px(14.0), ink).into_any_element(),
            words: words(
                agent.clone(),
                state.agent_words(agent),
                format!("reads this file now · {execution}"),
                Some("Reading does not hold the file: you can edit it.".into()),
            ),
            actions: vec![
                action("ws-to-logs", Some(Icon::ScrollText), "See in Logs", false)
                    .on_click(
                        cx.listener(move |model, _, _, cx| model.ws_to_logs(execution.clone(), cx)),
                    )
                    .into_any_element(),
            ],
        });
    }
    if let Some(branch) = &state.view_branch
        && key.root == Root::Project
    {
        let only_there = state
            .branch_files
            .as_ref()
            .and_then(|files| files.differs.get(&key.path))
            == Some(&Change::Added);
        // Until the branch is listed, nothing is claimed about this file.
        let (strong, rest, small) = if branch_differs || state.branch_files.is_none() {
            (
                branch.clone(),
                "is what you are reading · read only".to_owned(),
                Some(if only_there {
                    "This file exists only on that branch. Your checkout does not move.".to_owned()
                } else {
                    "Your checkout does not move.".to_owned()
                }),
            )
        } else {
            (
                branch.clone(),
                "has the same content of this file".to_owned(),
                None,
            )
        };
        notices.push(Notice {
            id: "branch",
            tone: theme::purple(),
            glyph: icon(Icon::GitBranch, px(14.0), theme::purple()).into_any_element(),
            words: words(strong, notice_strong_ink(theme::purple()), rest, small),
            actions: vec![
                action("ws-leave-branch", None, "Back to your branch", false)
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.set_inspected_branch(None, cx);
                        model.ws_view_branch(None, cx);
                    }))
                    .into_any_element(),
            ],
        });
    }
    if key.root != Root::Project {
        let (glyph, strong, rest) = match key.root {
            Root::Nebula => (
                Icon::Cloud,
                state
                    .listing
                    .roots
                    .iter()
                    .find(|root| root.root == Root::Nebula)
                    .map(|root| root.title.clone())
                    .unwrap_or_default(),
                "is a Nebula: documentation read on main, read only.",
            ),
            _ => (
                Icon::BookOpen,
                "The project Wiki".to_owned(),
                "is read only. [[Page]] links open here.",
            ),
        };
        notices.push(Notice {
            id: "root",
            tone: theme::gray(),
            glyph: icon(glyph, px(14.0), theme::text_muted()).into_any_element(),
            words: words(strong, theme::text(), rest, None),
            actions: Vec::new(),
        });
    }
    if doc.kind == files::Kind::Note
        && let Some(note) = state.notes.get(&key.path)
    {
        use ikore_core::sky_ui::SkyStarState;
        let stale = note
            .stars
            .values()
            .filter(|star| star.state == SkyStarState::Stale)
            .count();
        let aside: Vec<&String> = note
            .stars
            .values()
            .filter(|star| star.state == SkyStarState::Quarantined)
            .map(|star| &star.id)
            .collect();
        if stale > 0 {
            // While a repair holds the note, the way goes to its execution.
            let action =
                match state.holder(key).map(|holder| holder.execution.clone()) {
                    Some(execution) => action(
                        "ws-to-pulsations",
                        Some(Icon::Activity),
                        "See in Pulsations",
                        false,
                    )
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.ws_to_pulsations(execution.clone(), cx)
                    }))
                    .into_any_element(),
                    None => action(
                        "ws-to-observatory",
                        Some(Icon::Vault),
                        "See in Observatory",
                        false,
                    )
                    .on_click(cx.listener(|model, _, _, cx| model.ws_to_observatory(cx)))
                    .into_any_element(),
                };
            notices.push(Notice {
                id: "stale",
                tone: theme::amber(),
                glyph: icon(Icon::Star, px(14.0), theme::amber()).into_any_element(),
                words: words(
                    format!(
                        "{stale} stale {}",
                        if stale == 1 { "Star" } else { "Stars" }
                    ),
                    notice_strong_ink(theme::amber()),
                    "in this note",
                    None,
                ),
                actions: vec![action],
            });
        }
        if let Some(first) = aside.first() {
            let star = (*first).clone();
            let target = key.clone();
            notices.push(Notice {
                id: "aside",
                tone: theme::needs(),
                glyph: icon(Icon::TriangleAlert, px(14.0), theme::needs()).into_any_element(),
                words: words(
                    format!(
                        "{} {} set aside",
                        aside.len(),
                        if aside.len() == 1 { "Star" } else { "Stars" }
                    ),
                    notice_strong_ink(theme::needs()),
                    "· needs you: the automatic repair gave up",
                    None,
                ),
                actions: vec![
                    action("ws-show-star", None, "Show it", false)
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.ws_open(
                                target.clone(),
                                super::nav::Open {
                                    star: Some(star.clone()),
                                    ..Default::default()
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                ],
            });
        }
    }
    if let Some(words_of_notice) = model.sky.editor_english_notice.clone()
        && key.root == Root::Project
        && key.path.starts_with("observatory/")
        && !key.path.starts_with("observatory/.")
    {
        notices.push(Notice {
            id: "english",
            tone: theme::accent(),
            glyph: icon(Icon::Info, px(14.0), theme::accent()).into_any_element(),
            words: div()
                .debug_selector(|| "workspace-sky-english-notice".into())
                .text_size(px(12.5))
                .child(words_of_notice)
                .into_any_element(),
            actions: Vec::new(),
        });
    }
    if let Some((released, agent, at)) = &state.released
        && released == key
        && at.elapsed().as_secs() < 15
    {
        notices.push(Notice {
            id: "released",
            tone: theme::success(),
            glyph: icon(Icon::CheckCircle, px(14.0), theme::success()).into_any_element(),
            words: words(
                agent.clone(),
                theme::success(),
                "let the file go: its run ended. You can edit it.",
                None,
            ),
            actions: Vec::new(),
        });
    }
    if doc.truncated {
        notices.push(Notice {
            id: "truncated",
            tone: theme::warning(),
            glyph: icon(Icon::TriangleAlert, px(14.0), theme::warning()).into_any_element(),
            words: words(
                "Large file",
                notice_strong_ink(theme::warning()),
                format!(
                    "· only the first {} of {} are shown",
                    files::size_words(doc.bytes.len() as u64),
                    files::size_words(doc.size)
                ),
                None,
            ),
            actions: Vec::new(),
        });
    }
    if let Some(broken) = &doc.broken
        && state.mode_of(&doc) != Mode::Source
    {
        notices.push(Notice {
            id: "broken",
            tone: theme::danger(),
            glyph: icon(Icon::XCircle, px(14.0), theme::danger()).into_any_element(),
            words: words(
                format!("Line {}", broken.line),
                theme::danger(),
                format!("is not valid {}", doc.kind.label()),
                Some(broken.message.clone()),
            ),
            actions: Vec::new(),
        });
    }
    notices.into_iter().map(notice_strip).collect()
}

pub(crate) fn notice_strong_ink(tone: gpui::Rgba) -> gpui::Rgba {
    theme::words(tone)
}

pub(crate) fn notice_ground(tone: gpui::Rgba) -> gpui::Rgba {
    theme::mix(tone, theme::surface(), 0.07)
}

/// A notice is a strip with a bar in the colour of what it says, not a box.
fn notice_strip(notice: Notice) -> AnyElement {
    let id = SharedString::from(format!("ws-notice:{}", notice.id));
    let selector = id.clone();
    let strip = div()
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .relative()
        .pl(px(14.0))
        .pr(px(8.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .divider(Side::Bottom)
        .bg(notice_ground(notice.tone))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(2.5))
                .bg(notice.tone),
        )
        .child(div().flex_shrink_0().child(notice.glyph))
        .child(div().flex_1().min_w_0().child(notice.words))
        .children(notice.actions);
    if reduced_motion() {
        return strip.into_any_element();
    }
    strip
        .with_animation(
            id,
            Animation::new(NOTICE_ENTERS).with_easing(ease_out_cubic),
            |strip, part| strip.opacity(part).top(px(-6.0 * (1.0 - part))),
        )
        .into_any_element()
}

/// The branch chip of the top line: what is read, and the other branches to read without
/// leaving this one (`N187`, `N304`).
pub(crate) fn branch_filter(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let is_git_repo = model.sky.is_git_repo();
    let anchor = model.sky.branch_switcher.anchor.clone();
    let current = state
        .branch_name()
        .or_else(|| model.displayed_branch(cx).map(|(name, _)| name));
    let viewed = state.view_branch.clone();
    let words = viewed
        .clone()
        .or_else(|| current.clone())
        .unwrap_or_else(|| "no branch".into());
    let other = viewed.is_some();
    let chip = div()
        .id("topline-branch")
        .debug_selector(|| "topline-branch".into())
        .relative()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(2.0))
        .rounded_md()
        .control_corners()
        .when(other, |b| {
            b.bg(theme::accent_soft()).text_color(theme::accent())
        })
        .when(!other, |b| b.text_color(theme::text_muted()))
        .cursor_pointer()
        .hover(|s| s.bg(theme::surface_hover()))
        .flex()
        .items_center()
        .gap_1()
        .when(
            !state.branch_menu && !model.sky.branch_switcher.dropdown_open,
            |b| {
                b.tooltip(text_tooltip(
                    "Read the files of another branch without leaving yours",
                ))
            },
        )
        .child(
            gpui::canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_click(cx.listener(|model, _, _, cx| {
            model.workspace_v4.branch_menu = !model.workspace_v4.branch_menu;
            cx.notify();
        }))
        .child(icon(
            Icon::GitBranch,
            px(12.0),
            if other {
                theme::accent()
            } else {
                theme::text_subtle()
            },
        ))
        .child(
            div()
                .when(is_git_repo, |el| {
                    el.debug_selector(|| "sky-branch-selector".into())
                })
                .max_w(px(180.0))
                .truncate()
                .child(words),
        )
        .child(icon(Icon::ChevronDown, px(10.0), theme::text_subtle()));
    let mut holder = div().relative().flex_shrink_0().child(chip);
    if state.branch_menu {
        let mut choices: Vec<(Option<String>, String)> = vec![(
            None,
            current.clone().unwrap_or_else(|| "your checkout".into()),
        )];
        choices.extend(
            state
                .listing
                .git
                .branches
                .iter()
                .map(|branch| (Some(branch.clone()), branch.clone())),
        );
        let last = choices.len() - 1;
        let rows = choices
            .into_iter()
            .enumerate()
            .map(|(at, (branch, label))| {
                let chosen = branch == viewed;
                let kind = if chosen {
                    crate::sheet::Node::Current
                } else {
                    crate::sheet::Node::Choice
                };
                let note = if branch.is_none() {
                    "your checkout"
                } else {
                    "read only"
                };
                crate::sheet::row(
                    format!("ws-branch:{label}"),
                    kind,
                    (at == 0, at == last),
                    false,
                )
                .text_size(px(13.0))
                .child(div().min_w_0().truncate().child(label.clone()))
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(note),
                )
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.branch_menu = false;
                    model.set_inspected_branch(branch.clone(), cx);
                    model.ws_view_branch(branch.clone(), cx);
                }))
            });
        let sheet = crate::sheet::look(
            div()
                .id("ws-branch-menu")
                .debug_selector(|| "ws-branch-menu".into())
                .occlude()
                .w(px(300.0))
                .flex()
                .flex_col()
                .pb(px(6.0)),
        )
        .on_mouse_down_out(cx.listener(|model, _, _, cx| {
            model.workspace_v4.branch_menu = false;
            cx.notify();
        }))
        .child(crate::sheet::head("Read a branch"))
        .children(rows)
        .child(
            div()
                .id("ws-switch-checkout")
                .debug_selector(|| "ws-switch-checkout".into())
                .mt(px(4.0))
                .px(px(16.0))
                .flex_shrink_0()
                .h(px(32.0))
                .flex()
                .items_center()
                .divider(Side::Top)
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|row| row.text_color(theme::accent()))
                .on_click(cx.listener(|model, _, window, cx| {
                    model.workspace_v4.branch_menu = false;
                    model.dispatch_ui_command(
                        crate::shell_commands::UiCommand::ToggleBranchDropdown,
                        "topline-branch",
                        window,
                        cx,
                    );
                }))
                .child("Switch your checkout…"),
        );
        holder = holder.child(
            div().absolute().left_0().top(px(28.0)).child(
                deferred(anchored().snap_to_window().child(crate::sheet::arrive(
                    "ws-branch-menu-in",
                    div().child(sheet),
                )))
                .with_priority(2),
            ),
        );
    }
    holder.into_any_element()
}
