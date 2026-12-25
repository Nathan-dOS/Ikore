//! The side panel: the file, its structure, who read and wrote it, its commits and the Star
//! chosen in it.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::workspace_reading::{Change, LineWriter};
use ikore_editor::outline::SymbolKind;

use super::nav::Open;
use super::view::{agent_ink, changed_words, file_icon, star_state};
use super::view_bars::action;
use super::{FileKey, PanelTab, Root, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{icon, info_tip};

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.workspace_v4;
    let doc = state.doc().cloned();
    let has_star = state.selected_star.is_some() && doc.is_some();
    let tab = match state.panel_tab {
        PanelTab::Star if !has_star => PanelTab::File,
        tab => tab,
    };
    let tabs = [
        (PanelTab::File, "file", "File", true),
        (PanelTab::Structure, "structure", "Structure", doc.is_some()),
        (PanelTab::Agents, "agents", "Agents", doc.is_some()),
        (PanelTab::History, "history", "History", doc.is_some()),
        (PanelTab::Star, "star", "Star", has_star),
    ]
    .map(|(each, id, label, enabled)| {
        let frame = crate::work_panel::tab_frame(format!("ws-panel:{id}"), tab == each)
            .px(px(6.0))
            .text_size(px(12.5))
            .child(label);
        if enabled {
            frame
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.panel_tab = each;
                    model
                        .workspace_v4
                        .panel_scroll
                        .set_offset(Default::default());
                    model.ws_history(cx);
                    cx.notify();
                }))
                .into_any_element()
        } else {
            frame.opacity(0.35).cursor_default().into_any_element()
        }
    });
    let content = match (&doc, tab) {
        (Some(doc), PanelTab::File) => file_tab(model, doc, cx),
        (Some(doc), PanelTab::Structure) => structure_tab(model, doc, cx),
        (Some(doc), PanelTab::Agents) => agents_tab(model, doc, cx),
        (Some(doc), PanelTab::History) => history_tab(model, doc, cx),
        (Some(doc), PanelTab::Star) => star_tab(model, doc, cx),
        _ if state.current.as_ref().is_some_and(FileKey::is_changes) => changes_tab(model, cx),
        _ => vec![
            section("No file open", None)
                .child(muted(
                    "Open a file to see what it is, who wrote it and its history.",
                ))
                .into_any_element(),
        ],
    };
    let body = crate::steady::steady(
        "ws-panel-steady",
        format!(
            "{tab:?}:{}",
            state.current.as_ref().map(FileKey::id).unwrap_or_default()
        ),
        div()
            .id("ws-panel-scroll")
            .debug_selector(|| "ws-panel-scroll".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(content),
    )
    .scroll(&state.panel_scroll);
    div()
        .id("ws-panel")
        .debug_selector(|| "ws-panel".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .line_height(gpui::relative(1.4))
        .child(
            div()
                .id("work-panel-tabs")
                .debug_selector(|| "work-panel-tabs".into())
                .flex_shrink_0()
                .h(px(38.0))
                .px(px(6.0))
                .border_b_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(body)
        .into_any_element()
}

/// The changes not committed, listed beside the view of all of them.
fn changes_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let changes = &state.listing.git.changes;
    let count = changes.len();
    let list = changes
        .iter()
        .take(100)
        .enumerate()
        .map(|(at, (path, change))| {
            let target = FileKey::project(path.clone());
            let (letter, ink) = match change {
                Change::Modified => ("M", theme::warning()),
                Change::Added => ("A", theme::success()),
                Change::Untracked => ("U", theme::success()),
                Change::Deleted => ("D", theme::danger()),
            };
            let held = state.holder(&target).map(|holder| holder.agent.clone());
            div()
                .id(("ws-change", at))
                .h(px(26.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.0))
                .cursor_pointer()
                .hover(|row| row.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_open(
                        target.clone(),
                        Open {
                            remember: true,
                            ..Open::default()
                        },
                        cx,
                    );
                }))
                .child(
                    div()
                        .w(px(10.0))
                        .font_family(theme::FONT_MONO)
                        .text_color(ink)
                        .child(letter),
                )
                .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                .children(held.map(|agent| muted(agent.clone()).text_color(agent_ink(&agent))))
        });
    vec![
        section(
            format!(
                "{count} {} not committed",
                if count == 1 { "file" } else { "files" }
            ),
            None,
        )
        .children(list)
        .into_any_element(),
    ]
}

fn section(title: impl Into<SharedString>, aside: Option<AnyElement>) -> Div {
    let title: SharedString = title.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .pb(px(4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title)
                .children(aside),
        )
}

fn muted(text: impl Into<String>) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .child(text.into())
}

fn pair(name: &'static str, value: AnyElement) -> Div {
    div()
        .flex()
        .gap(px(10.0))
        .py(px(2.0))
        .text_size(px(12.0))
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn words(text: impl Into<String>) -> AnyElement {
    div()
        .text_color(theme::text())
        .child(text.into())
        .into_any_element()
}

fn root_words(model: &AppModel, root: Root) -> String {
    match root {
        Root::Project => model
            .workspace_v4
            .listed
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project".into()),
        Root::Nebula => "Nebula".into(),
        Root::Wiki => "Wiki".into(),
    }
}

fn file_tab(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let key = doc.key.clone();
    let holder = state.holder(&key);
    let chip = |text: String, ink: gpui::Rgba| {
        div()
            .px(px(8.0))
            .rounded_full()
            .bg(theme::surface_raised())
            .text_size(px(11.0))
            .text_color(ink)
            .child(text)
    };
    let (glyph, ink) = file_icon(&key);
    let copy = key.clone();
    let reveal = key.clone();
    let external = key.clone();
    let lines = doc.line_count();
    let mut head = div()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!(
                    "{} · {}",
                    doc.kind.label(),
                    root_words(model, key.root)
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(glyph, px(15.0), ink))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(key.name().to_owned()),
                ),
        )
        .child(
            div()
                .font_family(theme::FONT_MONO)
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child(key.path.clone()),
        );
    let mut chips = div()
        .flex()
        .flex_wrap()
        .gap(px(5.0))
        .child(chip(files::size_words(doc.size), theme::text_muted()));
    if lines > 0 {
        chips = chips.child(chip(
            format!("{lines} {}", if lines == 1 { "line" } else { "lines" }),
            theme::text_muted(),
        ));
    }
    if let Some(holder) = holder {
        chips = chips.child(chip(
            format!("{} holds it", holder.agent),
            agent_ink(&holder.agent),
        ));
    }
    head = head.child(chips).child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .child(
                action("ws-panel-reveal", Some(Icon::Target), "Show in tree", false).on_click(
                    cx.listener(move |model, _, _, cx| {
                        model.ws_reveal(&reveal, cx);
                        cx.notify();
                    }),
                ),
            )
            .child(
                action("ws-panel-copy", Some(Icon::Copy), "Copy path", false)
                    .on_click(cx.listener(move |model, _, _, cx| model.ws_copy_path(&copy, cx))),
            )
            .when(
                matches!(
                    doc.kind,
                    files::Kind::Image
                        | files::Kind::Audio
                        | files::Kind::Video
                        | files::Kind::Pdf
                        | files::Kind::Document
                        | files::Kind::Slides
                        | files::Kind::Workbook
                        | files::Kind::Database
                        | files::Kind::Font
                        | files::Kind::Zip
                        | files::Kind::Card(_)
                        | files::Kind::Binary
                ),
                |row| {
                    row.child(
                        action(
                            "ws-panel-open",
                            Some(Icon::ExternalLink),
                            "Open in system app",
                            false,
                        )
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.ws_open_externally(&external, false, cx)
                        })),
                    )
                },
            ),
    );
    let mut out = vec![head.into_any_element()];
    out.extend(editing_sections(model, doc, cx));
    if key.root == Root::Project {
        let git = &state.listing.git;
        let standing: AnyElement = match git.changes.get(&key.path) {
            None if !git.repository => words("no Git repository"),
            None => words(format!(
                "same as the last commit{}",
                git.head
                    .as_ref()
                    .map(|head| format!(" {head}"))
                    .unwrap_or_default()
            )),
            Some(change) => {
                let what = match change {
                    Change::Modified => "changed, not committed",
                    Change::Added => "added, not committed",
                    Change::Untracked => "new, not in Git",
                    Change::Deleted => "deleted",
                };
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(div().text_color(theme::warning()).child(what))
                    .children(state.heads.get(&key.path).map(|head| {
                        let made_of = (
                            &key,
                            &doc.revision,
                            std::sync::Arc::as_ptr(head) as *const u8 as usize,
                        );
                        let stats = state.memo.get("stats", made_of, || {
                            ikore_editor::diff_stats(head, &doc.text)
                        });
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_color(theme::success())
                                    .child(format!("+{}", stats.added)),
                            )
                            .child(
                                div()
                                    .text_color(theme::danger())
                                    .child(format!("−{}", stats.removed)),
                            )
                    }))
                    .into_any_element()
            }
        };
        let held: AnyElement = match holder {
            Some(holder) => div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(agent_ink(&holder.agent))
                        .font_weight(FontWeight::MEDIUM)
                        .child(holder.agent.clone()),
                )
                .child(muted(holder.execution.clone()))
                .into_any_element(),
            None => words("nobody: it is free"),
        };
        let last = state
            .agents
            .touches
            .iter()
            .find(|touch| touch.path == key.path);
        let last: AnyElement = match last {
            Some(touch) if touch.at_ms >= doc.modified_ms - 2_000 => words(format!(
                "{} · {}",
                touch.agent,
                changed_words(touch.at_ms, state.now())
            )),
            _ => words(format!(
                "you · {}",
                changed_words(doc.modified_ms, state.now())
            )),
        };
        let branches: AnyElement = match (&state.view_branch, &state.branch_files) {
            (Some(branch), Some(files)) if files.differs.contains_key(&key.path) => {
                words(format!("different on {branch}"))
            }
            (Some(branch), Some(_)) => words(format!("the same on {branch}")),
            _ if git.branches.is_empty() => words("no other branch"),
            _ => words(format!(
                "{} other {}",
                git.branches.len(),
                if git.branches.len() == 1 {
                    "branch"
                } else {
                    "branches"
                }
            )),
        };
        out.push(
            section("State", None)
                .child(pair("Git", standing))
                .child(pair("Held by", held))
                .child(pair("Last change", last))
                .child(pair("Branches", branches))
                .into_any_element(),
        );
        out.extend(stars_section(model, doc, cx));
        let onboarding = model.workspace.read(cx).brownfield.state;
        if matches!(
            onboarding,
            crate::workspace::BrownfieldOnboardingState::Enabled
                | crate::workspace::BrownfieldOnboardingState::Disabled
        ) {
            out.push(
                section("Sky of this project", None)
                    .child(super::view::mapping_card(model, cx))
                    .into_any_element(),
            );
        }
    } else {
        out.push(
            section("State", None)
                .child(muted("Read only: the app never writes in this root."))
                .into_any_element(),
        );
    }
    out
}

/// While the file is edited: what is not saved yet, and what was written meanwhile.
fn editing_sections(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let Some(editing) = state
        .editing
        .as_ref()
        .filter(|editing| editing.key == doc.key)
    else {
        return Vec::new();
    };
    let editor = editing.editor.read(cx);
    let typed = (
        &doc.key,
        editing.editor.entity_id(),
        editor.edit_generation(),
    );
    let mine = state.memo.get("unsaved", typed, || {
        let text = editor.buffer.text();
        (
            ikore_editor::diff_stats(&editing.original, &text),
            ikore_editor::mini_diff(&editing.original, &text, 2, 60),
        )
    });
    let (stats, lines) = &*mine;
    let counts = div()
        .flex()
        .gap(px(4.0))
        .child(
            div()
                .text_color(theme::success())
                .child(format!("+{}", stats.added)),
        )
        .child(
            div()
                .text_color(theme::danger())
                .child(format!("−{}", stats.removed)),
        )
        .into_any_element();
    let unsaved = section("Your changes, not saved", Some(counts));
    let mut out = vec![
        if lines.is_empty() {
            unsaved.child(muted("Nothing changed yet."))
        } else {
            unsaved.child(diff_box("ws-unsaved", lines))
        }
        .into_any_element(),
    ];
    if let Some(who) = &editing.conflict
        && *doc.text != editing.original
    {
        let written = (&doc.key, &doc.revision);
        let theirs = state.memo.get("theirs", written, || {
            ikore_editor::mini_diff(&editing.original, &doc.text, 2, 60)
        });
        out.push(
            section(format!("What {who} changed"), None)
                .child(diff_box("ws-theirs", &theirs))
                .into_any_element(),
        );
    }
    out
}

fn diff_box(id: &'static str, lines: &[ikore_editor::MiniLine]) -> impl IntoElement {
    use ikore_editor::MiniLine;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .max_h(px(360.0))
        .overflow_scroll()
        .py(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme::border())
        .bg(theme::bg())
        .font_family(theme::FONT_MONO)
        .text_size(px(12.0))
        .flex()
        .flex_col()
        .items_start()
        .children(lines.iter().map(|line| {
            let row = div()
                .flex_shrink_0()
                .min_w_full()
                .h(px(19.0))
                .px(px(10.0))
                .whitespace_nowrap();
            let spaced = |sign: &str, text: &str| format!("{sign} {}", text.replace('\t', "    "));
            match line {
                MiniLine::Same(text) => row.child(spaced(" ", text)),
                MiniLine::Removed(text) => row
                    .bg(theme::mix(theme::danger(), theme::bg(), 0.14))
                    .child(spaced("−", text)),
                MiniLine::Added(text) => row
                    .bg(theme::mix(theme::success(), theme::bg(), 0.14))
                    .child(spaced("+", text)),
                MiniLine::Gap => row
                    .bg(theme::surface_raised())
                    .text_color(theme::text_subtle())
                    .child("⋯"),
            }
        }))
}

/// The Stars of a note, or the Stars that point at a file of code.
fn stars_section(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let key = doc.key.clone();
    let mut rows: Vec<(String, String, String, &'static str, gpui::Rgba, FileKey)> = Vec::new();
    if doc.kind == files::Kind::Note {
        let note = state.notes.get(&key.path);
        for star in &doc.stars {
            let (words, tone) = star_state(note.and_then(|note| note.stars.get(&star.id)));
            rows.push((
                star.id.clone(),
                star.text.clone(),
                star.kind.clone(),
                words,
                tone,
                key.clone(),
            ));
        }
    } else {
        for (path, note) in &state.notes {
            for star in note.stars.values() {
                if star.path.as_deref() == Some(key.path.as_str()) {
                    let (words, tone) = star_state(Some(star));
                    let text = note
                        .words
                        .get(&star.id)
                        .cloned()
                        .unwrap_or_else(|| star.text.clone());
                    let name = path.rsplit('/').next().unwrap_or(path);
                    rows.push((
                        star.id.clone(),
                        text,
                        format!("{} · {name}", star.kind),
                        words,
                        tone,
                        FileKey::project(path.clone()),
                    ));
                }
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
    }
    if rows.is_empty() {
        return Vec::new();
    }
    let title = if doc.kind == files::Kind::Note {
        "Stars of this note"
    } else {
        "Stars pointing here"
    };
    let count = div()
        .font_family(theme::FONT_MONO)
        .font_weight(FontWeight::NORMAL)
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(rows.len().to_string())
        .into_any_element();
    let list = rows
        .into_iter()
        .map(|(id, text, kind, words, tone, target)| {
            let star = id.clone();
            div()
                .id(SharedString::from(format!("ws-panel-star:{id}")))
                .py(px(4.0))
                .flex()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|row| row.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_open(
                        target.clone(),
                        Open {
                            star: Some(star.clone()),
                            remember: true,
                            ..Open::default()
                        },
                        cx,
                    );
                }))
                .child(div().pt(px(2.0)).child(icon(Icon::Star, px(11.0), tone)))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(px(12.0)).child(text))
                        .child(muted(format!("{kind} · {words}")).text_size(px(11.0))),
                )
        });
    vec![
        section(title, Some(count))
            .children(list)
            .into_any_element(),
    ]
}

fn structure_tab(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let key = doc.key.clone();
    let mut list = section(
        if doc.symbols.iter().any(|s| s.kind == SymbolKind::Heading) {
            "Headings"
        } else {
            "Symbols"
        },
        None,
    );
    if doc.symbols.is_empty() {
        list = list.child(muted("This type has no structure to list."));
    }
    for (at, symbol) in doc.symbols.iter().take(400).enumerate() {
        let line = symbol.line;
        let target = key.clone();
        list = list.child(
            div()
                .id(("ws-outline", at))
                .debug_selector({
                    let name = symbol.name.clone();
                    move || format!("ws-outline:{name}")
                })
                .flex_shrink_0()
                .h(px(24.0))
                .pl(px(symbol.depth as f32 * 14.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .cursor_pointer()
                .hover(|row| row.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_open(
                        target.clone(),
                        Open {
                            line: Some(line),
                            ..Open::default()
                        },
                        cx,
                    );
                }))
                .child(icon(
                    match symbol.kind {
                        SymbolKind::Function => Icon::Braces,
                        SymbolKind::Heading => Icon::FileText,
                        SymbolKind::Const => Icon::Key,
                        SymbolKind::Module => Icon::Folder,
                        _ => Icon::Package,
                    },
                    px(11.0),
                    theme::text_subtle(),
                ))
                .child(div().min_w_0().truncate().child(symbol.label()))
                .child(div().flex_1())
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(10.5))
                        .text_color(theme::text_subtle())
                        .child(line.to_string()),
                ),
        );
    }
    let mut out = vec![list.into_any_element()];
    if key.root == Root::Project {
        let backlinks: Vec<String> = model
            .vault
            .read(cx)
            .index
            .as_ref()
            .map(|index| {
                index
                    .edges
                    .iter()
                    .filter(|edge| edge.target_path == key.path)
                    .map(|edge| edge.source_path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut links = section(
            "Links here",
            Some(info_tip(
                "ws-backlinks",
                "Pages of the project that link to this file.",
            )),
        );
        if backlinks.is_empty() {
            links = links.child(muted("No page links to this file."));
        }
        for (at, path) in backlinks.into_iter().enumerate() {
            let target = FileKey::project(path.clone());
            links = links.child(
                div()
                    .id(("ws-backlink", at))
                    .flex_shrink_0()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.ws_open(
                            target.clone(),
                            Open {
                                remember: true,
                                ..Open::default()
                            },
                            cx,
                        );
                    }))
                    .child(div().min_w_0().truncate().child(path)),
            );
        }
        out.push(links.into_any_element());
    }
    out
}

fn agents_tab(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let key = &doc.key;
    let mut people: Vec<(String, String, String, i64)> = Vec::new();
    if let Some(holder) = state.holder(key) {
        people.push((
            holder.agent.clone(),
            "holds it".into(),
            holder.execution.clone(),
            holder.last_write_ms,
        ));
    }
    for (path, agent, execution) in &state.reading {
        if key.root == Root::Project && *path == key.path {
            people.push((
                agent.clone(),
                "reads it now".into(),
                execution.clone(),
                state.now(),
            ));
        }
    }
    for touch in &state.agents.touches {
        if key.root == Root::Project
            && touch.path == key.path
            && !people.iter().any(|(agent, ..)| *agent == touch.agent)
        {
            people.push((
                touch.agent.clone(),
                "wrote it".into(),
                touch.execution.clone(),
                touch.at_ms,
            ));
        }
    }
    let mut who = section("Who read and wrote", None);
    if people.is_empty() {
        who = who.child(muted("No agent record for this file."));
    }
    for (at, (agent, what, execution, when)) in people.into_iter().enumerate() {
        let run = execution.clone();
        who = who.child(
            div()
                .id(("ws-agent", at))
                .debug_selector({
                    let agent = agent.clone();
                    move || format!("ws-agent:{agent}")
                })
                .py(px(4.0))
                .flex()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|row| row.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| model.ws_to_logs(run.clone(), cx)))
                .child(
                    div()
                        .mt(px(5.0))
                        .size(px(7.0))
                        .rounded_full()
                        .bg(agent_ink(&agent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(12.0)).child(format!("{agent} {what}")))
                        .child(muted(execution).truncate().text_size(px(11.0))),
                )
                .child(muted(changed_words(when, state.now())).text_size(px(11.0))),
        );
    }
    let mut out = vec![who.into_any_element()];
    if let Some(authors) = state.authors.get(&key.path).filter(|a| !a.is_empty()) {
        let mut shares: Vec<(String, usize)> = Vec::new();
        for writer in authors.iter() {
            let name = match writer {
                LineWriter::Agent { name, .. } => name.clone(),
                LineWriter::Developer => "you".into(),
                LineWriter::Before => "before the record".into(),
            };
            match shares.iter_mut().find(|(known, _)| *known == name) {
                Some(share) => share.1 += 1,
                None => shares.push((name, 1)),
            }
        }
        shares.sort_by_key(|share| std::cmp::Reverse(share.1));
        let total = authors.len() as f32;
        let bars = shares.into_iter().map(|(name, lines)| {
            let part = lines as f32 / total;
            let ink = match name.as_str() {
                "you" => theme::text_muted(),
                "before the record" => theme::gray(),
                name => agent_ink(name),
            };
            div()
                .py(px(3.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .text_size(px(12.0))
                        .child(div().text_color(ink).child(name))
                        .child(div().flex_1())
                        .child(muted(format!("{:.0}%", part * 100.0))),
                )
                .child(
                    div()
                        .h(px(3.0))
                        .rounded_full()
                        .bg(theme::surface_raised())
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(part))
                                .rounded_full()
                                .bg(ink),
                        ),
                )
        });
        out.push(
            section("Lines by writer", None)
                .children(bars)
                .into_any_element(),
        );
    }
    out
}

fn history_tab(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let key = &doc.key;
    let mut list = section(
        "Commits",
        Some(info_tip(
            "ws-commits",
            "The commits are yours; the app remembers which agents wrote for each one.",
        )),
    );
    let commits = state
        .history
        .as_ref()
        .filter(|(path, _)| *path == key.path && key.root == Root::Project);
    match commits {
        None => list = list.child(muted("Reading the history…")),
        Some((_, commits)) if commits.is_empty() => {
            list = list.child(muted("No commit holds this file yet."));
        }
        Some((_, commits)) => {
            for (at, commit) in commits.iter().enumerate() {
                let sha = commit.sha.clone();
                let by = if commit.agents.is_empty() {
                    "you".to_owned()
                } else {
                    format!("you with {}", commit.agents.join(", "))
                };
                list =
                    list.child(
                        div()
                            .id(("ws-commit", at))
                            .debug_selector({
                                let sha = commit.sha.clone();
                                move || format!("ws-commit:{sha}")
                            })
                            .py(px(5.0))
                            .flex()
                            .flex_col()
                            .cursor_pointer()
                            .hover(|row| row.bg(theme::surface_hover()))
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.ws_show_commit(sha.clone(), cx)
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .child(commit.subject.clone()),
                            )
                            .child(
                                muted(format!(
                                    "{} · {by} · {}",
                                    commit.sha,
                                    changed_words(commit.at_ms, state.now())
                                ))
                                .text_size(px(11.0)),
                            ),
                    );
            }
        }
    }
    vec![list.into_any_element()]
}

fn star_tab(
    model: &AppModel,
    doc: &std::sync::Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.workspace_v4;
    let Some(id) = state.selected_star.clone() else {
        return Vec::new();
    };
    let written = doc.stars.iter().find(|star| star.id == id);
    let note = state.notes.get(&doc.key.path);
    let surveyed = note.and_then(|note| note.stars.get(&id));
    let (words_state, tone) = star_state(surveyed);
    let text = written
        .map(|star| star.text.clone())
        .or_else(|| surveyed.map(|star| star.text.clone()))
        .unwrap_or_default();
    let kind = written
        .map(|star| star.kind.clone())
        .or_else(|| surveyed.map(|star| star.kind.clone()))
        .unwrap_or_default();
    let head = div()
        .px(px(14.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Star, px(13.0), tone))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(kind),
                )
                .child(
                    div()
                        .px(px(7.0))
                        .rounded_full()
                        .bg(theme::mix(tone, theme::surface(), 0.16))
                        .text_size(px(11.0))
                        .text_color(tone)
                        .child(words_state),
                ),
        )
        .child(div().text_size(px(13.0)).child(text));
    let mut out = vec![head.into_any_element()];
    if let Some(written) = written {
        let coordinates = written
            .coordinates
            .iter()
            .enumerate()
            .map(|(at, coordinate)| {
                let target = coordinate.clone();
                div()
                    .id(("ws-panel-coordinate", at))
                    .py(px(3.0))
                    .font_family(theme::FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .on_click(cx.listener(move |model, _, _, cx| model.ws_coordinate(&target, cx)))
                    .child(coordinate.clone())
            });
        out.push(
            section(
                "Coordinates",
                Some(info_tip(
                    "ws-coordinates",
                    "Where the Star points in the code. The first one is primary.",
                )),
            )
            .children(coordinates)
            .into_any_element(),
        );
    }
    let by = if note.is_some_and(|note| note.by_hand.contains(&id)) {
        "written by you"
    } else {
        "written by an agent"
    };
    out.push(
        section("Where it came from", None)
            .child(muted(format!("{by} · {id}")))
            .into_any_element(),
    );
    out
}
