//! Learning view (`F28-C4-D06`): honest architectural anchor on the v4 rail.
//!
//! Self-improvement and retrospective learning arrive in Feature 14. Rather than
//! fabricating metrics or exposing legacy Productivity / Spending tabs, this view
//! explains what will live here and keeps navigation paths to Pipelines and Logs
//! one click away.

use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};

use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::shell_commands::UiCommand;
use crate::theme;
use crate::widgets::{ButtonVariant, btn, icon, info_tip};

pub(crate) fn learning_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let project_name = model
        .workspace
        .read(cx)
        .root_path
        .as_ref()
        .and_then(|root| {
            std::path::Path::new(root.as_ref())
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });

    div()
        .id("learning-panel")
        .debug_selector(|| "learning-panel".into())
        .flex_1()
        .size_full()
        .overflow_y_scroll()
        .p_6()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                // Centred while there is room, and whole when there is not.
                .my_auto()
                .flex_shrink_0()
                // A fixed width: the lines are measured as they will wrap.
                .w(px(560.0))
                .max_w_full()
                .p_6()
                .rounded_lg()
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface_raised())
                .shadow(theme::card_shadow())
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .size(px(40.0))
                                        .rounded_lg()
                                        .control_corners()
                                        .bg(theme::accent_soft())
                                        .border_1()
                                        .border_color(theme::border())
                                        .frame()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(Icon::BookOpen, px(20.0), theme::accent())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_lg()
                                                        .font_weight(theme::strong())
                                                        .text_color(theme::text())
                                                        .child("Learning"),
                                                )
                                                .child(info_tip(
                                                    "learning-anchor",
                                                    "Learning will show verified lessons from past runs, failures that repeat and better instructions for the agents. It does not mix in productivity or spending reports.",
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_subtle())
                                                .child("Self-improvement of your pipelines"),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px_2()
                                .py(px(3.0))
                                .rounded_full()
                                .border_1()
                                .border_color(theme::border())
                                .frame()
                                .bg(theme::surface())
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Coming soon"),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .child(
                            "This workspace will turn completed executions, review decisions, and recurring checks into structured engineering memory for your pipelines.",
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .row_corners()
                        .border_1()
                        .border_color(theme::border())
                        .frame()
                        .bg(theme::surface())
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_subtle())
                                .child("What will live here"),
                        )
                        .child(feature_bullet(
                            Icon::CheckCircle,
                            "Post-execution retrospectives grounded in real run logs and diffs",
                        ))
                        .child(feature_bullet(
                            Icon::Sparkles,
                            "Suggested prompt and skill improvements reviewed before adoption",
                        ))
                        .child(feature_bullet(
                            Icon::ShieldCheck,
                            "Recurring verification failure patterns per repository and branch",
                        )),
                )
                .when_some(project_name, |card, name| {
                    card.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_subtle())
                            .child(format!(
                                "Current project: {name}. No learning records are generated yet."
                            )),
                    )
                })
                .child(
                    div()
                        .pt_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(btn(
                            "learning-open-pipelines",
                            "Open Pipelines",
                            ButtonVariant::Secondary,
                            true,
                            cx,
                            |model, cx| {
                                model.dispatch_ui_command_no_window(
                                    UiCommand::Navigate(AppView::Agents),
                                    "learning",
                                    cx,
                                );
                            },
                        ))
                        .child(btn(
                            "learning-open-logs",
                            "Inspect Logs",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, cx| {
                                model.dispatch_ui_command_no_window(
                                    UiCommand::Navigate(AppView::Logs),
                                    "learning",
                                    cx,
                                );
                            },
                        )),
                ),
        )
        .into_any_element()
}

fn feature_bullet(glyph: Icon, text: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(theme::text_muted())
        .child(icon(glyph, px(14.0), theme::text_subtle()))
        .child(div().min_w_0().child(text))
        .into_any_element()
}
