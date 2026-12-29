//! What the canvas has to tell the developer, floating under the toolbar so nothing pushes the
//! pipeline around: problems of the file, what would stop a run, a paused stage that can be
//! edited and approved (`F28-Q58`) and the confirmation before a file is rewritten (`F28-Q56`).

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};

use super::{IMPLEMENTATION, PreflightSeverity, StagedEditApproveState, WouldReformatPrompt};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, small_btn, text_tooltip};

const TOP: f32 = 56.0;

fn card(id: &'static str, ink: gpui::Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .occlude()
        .max_w(px(760.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::mix(ink, theme::border(), 0.5))
        .frame()
        .bg(theme::surface())
        .shadow(theme::card_shadow())
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.5))
        .text_color(theme::text())
}

fn message(text: impl Into<SharedString>) -> gpui::Div {
    div().flex_1().min_w_0().child(text.into())
}

pub(crate) fn notices(
    model: &AppModel,
    inside: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.pipelines_v4;
    let mut stack = div()
        .absolute()
        .top(px(TOP))
        .left(px(12.0))
        .right(px(12.0))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.0));

    if let Some((text, is_error)) = state.banner_notice.clone() {
        let ink = if is_error {
            theme::danger()
        } else {
            theme::accent()
        };
        stack = stack.child(
            card("pipelines-v4-banner", ink)
                .child(icon(
                    if is_error {
                        Icon::TriangleAlert
                    } else {
                        Icon::Info
                    },
                    px(14.0),
                    ink,
                ))
                .child(message(text))
                .child(
                    div()
                        .id("pipelines-v4-banner-dismiss")
                        .debug_selector(|| "pipelines-v4-banner-dismiss".into())
                        .size(px(20.0))
                        .rounded(px(5.0))
                        .control_corners()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .tooltip(text_tooltip("Dismiss"))
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.pipelines_v4.banner_notice = None;
                            cx.notify();
                        }))
                        .child(icon(Icon::X, px(11.0), theme::text_subtle())),
                ),
        );
    }

    let dialogs = dialogs(model, cx);
    let Some(tile) = inside.and_then(|id| state.tile(id)) else {
        return div()
            .absolute()
            .inset_0()
            .child(stack)
            .children(dialogs)
            .into_any_element();
    };

    let refused = state
        .yaml_problems
        .as_ref()
        .filter(|(pipeline, _)| *pipeline == tile.id)
        .map_or(&[][..], |(_, problems)| problems);
    let problems = if tile.problems.is_empty() {
        refused
    } else {
        &tile.problems
    };
    if !problems.is_empty() {
        stack = stack.child(
            card("pipelines-yaml-problems-banner", theme::danger())
                .items_start()
                .child(icon(Icon::TriangleAlert, px(14.0), theme::danger()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .children(problems.iter().take(4).map(|problem| {
                            let place = match (problem.line, problem.column) {
                                (Some(line), Some(column)) => {
                                    format!("line {line}, column {column}: ")
                                }
                                (Some(line), None) => format!("line {line}: "),
                                _ => String::new(),
                            };
                            div()
                                .font_family(theme::code_font())
                                .text_size(px(11.5))
                                .child(format!("{place}{}", problem.message))
                        }))
                        .when(problems.len() > 4, |list| {
                            list.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_subtle())
                                    .child(format!("and {} more", problems.len() - 4)),
                            )
                        }),
                ),
        );
    }

    if tile.id == IMPLEMENTATION
        && state.staged_edit_approve.is_none()
        && let Some(candidate) = state.editable_candidate()
    {
        let stage = super::blocks::readable_id(candidate.stage.as_db_value());
        stack = stack.child(
            card("pipelines-q58-banner", theme::needs())
                .child(icon(Icon::TriangleAlert, px(14.0), theme::needs()))
                .child(
                    message(format!("{stage} needs you"))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme::text_muted())
                                .line_clamp(2)
                                .child(candidate.diagnostic.clone()),
                        ),
                )
                .when(candidate.allow_retry, |card| {
                    card.child(small_btn(
                        "pipelines-q58-round",
                        "One more round",
                        ButtonVariant::Secondary,
                        !state.asking_round,
                        cx,
                        |model, _, cx| model.retry_editable_candidate(cx),
                    ))
                })
                .child(small_btn(
                    "pipelines-q58-open",
                    "Edit and approve",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.open_staged_edit_approve_v4(cx),
                )),
        );
    }

    if tile.is_default_copy && model.inspected_branch.is_none() {
        let id = tile.id.clone();
        stack = stack.child(
            card("pipelines-default-copy-banner", theme::border_strong())
                .child(message(
                    "This is your project's copy of a default pipeline. The default stays as it came.",
                ))
                .child(small_btn(
                    "pipelines-restore-default",
                    "Restore default",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, _, cx| model.ask_to_restore_default(&id, cx),
                )),
        );
    }

    // What only delays a run is said when one is about to start; what the file itself has wrong
    // is said here.
    if model.inspected_branch.is_none() && !state.has_dialog() {
        let blocks = state
            .preflight_items
            .iter()
            .filter(|item| item.severity == PreflightSeverity::Block);
        for (index, item) in blocks.take(3).enumerate() {
            stack = stack.child(
                card("pipelines-preflight-bar", theme::danger())
                    .id(SharedString::from(format!("pipelines-preflight:{index}")))
                    .child(icon(Icon::TriangleAlert, px(14.0), theme::danger()))
                    .child(message(item.message.clone())),
            );
        }
    }

    let mut layers = div().absolute().inset_0().child(stack);
    if tile.is_editable() && model.inspected_branch.is_none() && !state.generic_agents.is_empty() {
        layers = layers.child(generic_palette(model, &tile.id, cx));
    }
    layers.children(dialogs).into_any_element()
}

/// The dialogs of the canvas. A link made in the overview may ask before it writes a file, so
/// they show there too.
fn dialogs(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.pipelines_v4;
    let mut dialogs = Vec::new();
    if let Some(prompt) = &state.would_reformat {
        let name = state
            .tile(&prompt.pipeline_id)
            .map_or_else(|| prompt.pipeline_id.clone(), |tile| tile.title.clone());
        dialogs.push(reformat_dialog(prompt, &name, cx));
    }
    if let Some(staged) = &state.staged_edit_approve {
        dialogs.push(staged_editor(staged, cx));
    }
    if let Some(form) = &state.run_form {
        dialogs.push(super::run_form::run_dialog(model, form, cx));
    }
    dialogs
}

/// The generic agents a pipeline of the developer can take (`N12`, `N32`, `N68`).
fn generic_palette(model: &AppModel, pipeline: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pipelines_v4;
    let uses = state.generic_preview.clone();
    div()
        .id("pipelines-generic-palette")
        .debug_selector(|| "pipelines-generic-palette".into())
        .occlude()
        .absolute()
        .top(px(TOP))
        .right(px(12.0))
        .w(px(204.0))
        .max_h(px(320.0))
        .overflow_y_scroll()
        .p(px(9.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .shadow(theme::card_shadow())
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_size(px(12.0))
        .child(
            div()
                .pb(px(2.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child("Generic agents"),
        )
        .children(state.generic_agents.iter().map(|generic| {
            let slug = generic
                .label
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>();
            let slug = match slug.trim_matches('-') {
                "" => "generic".to_owned(),
                slug => slug.to_owned(),
            };
            let selector = format!("generic-add:{}", generic.id);
            let (id, pipeline) = (generic.id.clone(), pipeline.to_owned());
            let preview = generic.id.clone();
            let used = uses
                .as_ref()
                .filter(|(shown, _)| *shown == generic.id)
                .map(|(_, uses)| match uses.len() {
                    0 => "Not used by any pipeline yet".to_owned(),
                    1 => format!("Used by {}", uses[0].pipeline_id),
                    many => format!("Used by {many} pipelines"),
                });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .tab_index(0)
                        .h(px(26.0))
                        .px(px(7.0))
                        .rounded(px(6.0))
                        .row_corners()
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .focus_visible(|style| style.border_color(theme::accent()))
                        .control_space(7.0, 0.0, theme::accent())
                        .tooltip(text_tooltip("Add to this pipeline"))
                        .on_click(cx.listener(move |model, _, _, cx| {
                            let _ =
                                model.add_generic_to_v4_pipeline(&pipeline, &id, &slug, false, cx);
                        }))
                        .child(
                            div()
                                .size(px(8.0))
                                .rounded(px(3.0))
                                .bg(super::blocks::role_color(&generic.label)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(generic.label.clone()),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("generic-uses:{preview}")))
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .hover(|style| style.text_color(theme::text()))
                                .tooltip(text_tooltip("Where it is used"))
                                .on_click(cx.listener({
                                    let preview = preview.clone();
                                    move |model, _, _, cx| {
                                        cx.stop_propagation();
                                        model.preview_generic_agent_uses(preview.clone(), cx);
                                    }
                                }))
                                .child("uses"),
                        ),
                )
                .when_some(used, |item, used| {
                    item.child(
                        div()
                            .debug_selector(|| "pipelines-generic-uses-banner".into())
                            .px(px(7.0))
                            .py(px(2.0))
                            .text_size(px(11.0))
                            .text_color(theme::text_subtle())
                            .child(used),
                    )
                })
        }))
        .into_any_element()
}

pub(crate) fn dialog(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .occlude()
        .absolute()
        .top(px(TOP))
        .bottom(px(12.0))
        .left(px(12.0))
        .right(px(12.0))
        .rounded(px(if crate::appearance::profiles::active().is_v4() {
            theme::RADIUS_MODAL
        } else {
            crate::appearance::geometry::sheet_radius()
        }))
        .border_1()
        .border_color(if crate::appearance::profiles::active().is_v4() {
            theme::border_strong()
        } else {
            crate::appearance::profiles::active().sheet_edge()
        })
        .control_edge(None)
        .bg(theme::surface())
        .shadow(theme::floating_shadow())
        .flex()
        .flex_col()
}

pub(crate) fn dialog_title(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(11.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .line_clamp(3)
                .child(detail.into()),
        )
}

fn reformat_dialog(
    prompt: &WouldReformatPrompt,
    name: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let side = |id: &'static str, title: &'static str, text: &str| {
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child(title),
            )
            .child(
                div()
                    .id(id)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(9.0))
                    .rounded(px(theme::RADIUS_MD))
                    .card_corners()
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::bg())
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(theme::text())
                    .child(text.to_owned()),
            )
    };
    dialog("pipelines-would-reformat-banner")
        .child(dialog_title(
            format!("Save {name} in the app's format?"),
            prompt.reason.clone(),
        ))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(14.0))
                .flex()
                .gap(px(12.0))
                .child(side(
                    "pipelines-reformat-original",
                    "Your file today",
                    &prompt.original_yaml,
                ))
                .child(side(
                    "pipelines-reformat-preview",
                    "How it would be saved",
                    &prompt.reformatted_yaml,
                )),
        )
        .child(
            footer("Comments and the order you wrote are lost when the app rewrites the file.")
                .child(small_btn(
                    "pipelines-reformat-cancel",
                    "Keep my file",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.cancel_would_reformat_v4(cx),
                ))
                .child(small_btn(
                    "pipelines-reformat-confirm",
                    "Save in the new format",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.confirm_would_reformat_v4(cx),
                )),
        )
        .into_any_element()
}

pub(crate) fn footer(note: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(10.0))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(note.into()),
        )
}

/// The candidate of the paused stage, editable file by file (`F28-Q58`).
fn staged_editor(staged: &StagedEditApproveState, cx: &mut Context<AppModel>) -> AnyElement {
    let selected = staged.selected_path.as_deref();
    let changed = |path: &str| {
        let current = if selected == Some(path) {
            staged.editor.read(cx).value().to_string()
        } else {
            staged
                .files
                .iter()
                .find(|file| file.relative_path == path)
                .map(|file| file.content.clone())
                .unwrap_or_default()
        };
        staged.original_contents.get(path) != Some(&current)
    };
    let any_change = staged.files.iter().any(|file| changed(&file.relative_path));
    let stage = super::blocks::readable_id(staged.candidate.stage.as_db_value());
    let files = staged.files.iter().map(|file| {
        let path = file.relative_path.clone();
        let active = selected == Some(path.as_str());
        let selector = format!("pipelines-q58-file:{path}");
        let edited = changed(&path);
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let (folder, name) = (folder.to_owned(), name.to_owned());
        let open = path.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .tab_index(0)
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .control_corners()
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .items_center()
            .gap(px(7.0))
            .cursor_pointer()
            .when(active, |row| row.bg(theme::accent_soft()))
            .when(!active, |row| {
                row.hover(|style| style.bg(theme::hover_bg()))
            })
            .focus_visible(|style| style.border_color(theme::accent()))
            .tooltip(text_tooltip(path.clone()))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.select_staged_file_v4(open.clone(), cx);
            }))
            .child(icon(Icon::FileText, px(13.0), theme::text_subtle()))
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
                            .child(name),
                    )
                    .when(!folder.is_empty(), |labels| {
                        labels.child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(folder),
                        )
                    }),
            )
            .when(edited || file.author_kind == "developer", |row| {
                row.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::accent())
                        .child(if edited { "edited" } else { "yours" }),
                )
            })
    });
    dialog("pipelines-q58-editor")
        .child(dialog_title(
            format!("Edit and approve · {stage}"),
            staged.candidate.diagnostic.clone(),
        ))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .id("pipelines-q58-files")
                        .w(px(208.0))
                        .flex_shrink_0()
                        .overflow_y_scroll()
                        .p(px(8.0))
                        .divider(Side::Right)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(files),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .font_family(theme::code_font())
                        .child(staged.editor.clone())
                        .when_some(staged.error.clone(), |body, error| {
                            body.child(
                                div()
                                    .debug_selector(|| "pipelines-q58-error".into())
                                    .font_family(theme::ui_font())
                                    .text_size(px(12.0))
                                    .text_color(theme::danger())
                                    .child(error),
                            )
                        }),
                ),
        )
        .child(
            footer("The app runs its checks on your version and goes on if they pass. No model is called.")
                .child(small_btn(
                    "pipelines-q58-cancel",
                    "Close",
                    ButtonVariant::Secondary,
                    !staged.sending,
                    cx,
                    |model, _, cx| model.close_staged_edit_v4(cx),
                ))
                .child(small_btn(
                    "pipelines-q58-submit",
                    if staged.sending {
                        "Sending…"
                    } else {
                        "Approve my version"
                    },
                    ButtonVariant::Primary,
                    any_change && !staged.sending,
                    cx,
                    |model, _, cx| {
                        model.submit_staged_edit_approve_v4(cx);
                    },
                )),
        )
        .into_any_element()
}
