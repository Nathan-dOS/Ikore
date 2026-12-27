//! The right panel of the Companion tab (`QC3`, `QC8`): the conversation — what is attached,
//! the evidence, the projects it read and its actions — and the scope: the projects the Companion
//! reads and its model.

use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, SharedString, Stateful, div, prelude::*, px,
};
use ikore_core::chat_service::{ChatExecutionTargetRequest, ConversationMark};
use ikore_core::companion_reach::Evidence;

use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::companion_hub::CompanionPanelTab;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn};

/// The panel's tabs, then the open one.
pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let tab = model.companion.panel_tab;
    let body = match tab {
        CompanionPanelTab::Conversation => conversation_tab(model, cx),
        CompanionPanelTab::Scope => scope_tab(model, cx),
    };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .line_height(gpui::relative(1.4))
        .child(
            div()
                .flex_shrink_0()
                .h(px(38.0))
                .pl(px(6.0))
                .pr(px(6.0))
                .divider(Side::Bottom)
                .flex()
                .items_center()
                .child(tab_button(
                    CompanionPanelTab::Conversation,
                    "Conversation",
                    tab,
                    cx,
                ))
                .child(tab_button(CompanionPanelTab::Scope, "Scope", tab, cx))
                .child(div().flex_1())
                .child(hide),
        )
        .child(
            div()
                .id("companion-panel")
                .debug_selector(|| "companion-panel".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
        .into_any_element()
}

fn tab_button(
    tab: CompanionPanelTab,
    label: &'static str,
    active: CompanionPanelTab,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    crate::work_panel::tab_frame(format!("companion-panel-tab:{label}"), tab == active)
        .on_click(cx.listener(move |model, _, _, cx| {
            model.companion.panel_tab = tab;
            cx.notify();
        }))
        .child(label)
        .into_any_element()
}

/// A part of the panel, told from the next by a line, as in the other screens.
fn section(
    title: &'static str,
    count: Option<usize>,
    tip: Option<(&'static str, &'static str)>,
) -> Div {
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
                .pb(px(3.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title)
                .children(count.map(|count| {
                    div()
                        .font_family(theme::code_font())
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(count.to_string())
                }))
                .children(tip.map(|(id, tip)| info_tip(id, tip))),
        )
}

/// A name and its value.
fn fact(name: &'static str, value: String) -> Div {
    div()
        .py(px(2.0))
        .flex()
        .gap(px(10.0))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(76.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().flex_1().min_w_0().truncate().child(value))
}

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.0))
        .line_height(px(17.0))
        .text_color(theme::text_muted())
        .child(text.into())
}

fn conversation_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let Some(id) = model.companion_tab_conversation(cx) else {
        return div().px(px(14.0)).py(px(14.0)).child(muted(
            "Open a conversation to see what it is about and what it read.",
        ));
    };
    let summary = model.companion.summary(&id).cloned();
    let attachments = summary
        .as_ref()
        .map(|summary| summary.attachments.clone())
        .unwrap_or_default();
    let mut evidence: Vec<Evidence> = Vec::new();
    if let Some(cited) = model.companion.evidence.get(&id) {
        for item in cited.values().flatten() {
            if !evidence.iter().any(|known| known.label == item.label) {
                evidence.push(item.clone());
            }
        }
    }
    let projects = summary
        .as_ref()
        .map(|summary| summary.read_projects.clone())
        .unwrap_or_default();
    let chat = model.chat.read(cx);
    let record = chat.record(&id).cloned();
    let messages = summary.as_ref().map_or_else(
        || chat.messages_for(&id).len(),
        |summary| summary.messages as usize,
    );
    // A CLI's own tool calls are never rendered; only an API turn's reads are.
    let api_activity = crate::chat_view::should_show_tool_activity(record.as_ref());
    let tools = if api_activity {
        chat.tool_calls_by_conversation
            .get(&id)
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let activity_open = chat.tool_activity_open;
    let started = summary
        .as_ref()
        .map(|summary| summary.created_at.clone())
        .or_else(|| record.as_ref().map(|record| record.created_at.clone()))
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default();
    let pinned = summary.as_ref().is_some_and(|summary| summary.pinned);
    let archived = summary.as_ref().is_some_and(|summary| summary.archived);
    let confirm = model.companion.confirm_delete.as_deref() == Some(id.as_str());
    let deletable = !chat.busy && !chat.is_streaming(&id);
    let floating = model.floating(&id);
    let model_line = record
        .as_ref()
        .map(crate::chat_view::conversation_target_line)
        .unwrap_or_default();

    let mut attached = section(
        "Attached",
        None,
        Some((
            "companion-attached-info",
            "What this conversation is about, with its state now.",
        )),
    );
    if attachments.is_empty() {
        attached = attached.child(muted(
            "Nothing attached. Ask Companion, on a run or an alert, attaches it.",
        ));
    }
    for attachment in &attachments {
        let waiting = crate::companion_reading::waiting_for(model, attachment).is_some();
        attached = attached.child(
            div()
                .py(px(2.0))
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(div().pt(px(2.0)).child(icon(
                    crate::companion_reading::attachment_icon(attachment.kind),
                    px(13.0),
                    if waiting {
                        theme::warning()
                    } else {
                        theme::text_muted()
                    },
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(theme::strong())
                                .truncate()
                                .child(attachment.label.clone()),
                        )
                        .child(muted(crate::companion_reading::attachment_state(
                            model, attachment,
                        ))),
                ),
        );
    }
    let mut cited = section(
        "Evidence",
        Some(evidence.len()),
        Some((
            "companion-evidence-info",
            "Every place the answers were read from. A click goes there.",
        )),
    );
    if evidence.is_empty() {
        cited = cited.child(muted("Nothing cited yet."));
    } else {
        cited = cited.child(div().flex().flex_col().items_start().gap(px(5.0)).children(
            evidence.iter().enumerate().map(|(index, item)| {
                crate::companion_reading::evidence_chip(
                    SharedString::from(format!("panel-evidence:{index}")),
                    item,
                    cx,
                )
            }),
        ));
    }
    if !tools.is_empty() {
        cited = cited
            .child(
                div()
                    .id("chat-toggle-activity")
                    .debug_selector(|| "chat-toggle-activity".into())
                    .tab_index(0)
                    .mt(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme::text()))
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.chat.update(cx, |chat, _| {
                            chat.tool_activity_open = !chat.tool_activity_open
                        });
                        cx.notify();
                    }))
                    .child(icon(
                        if activity_open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        px(11.0),
                        theme::text_subtle(),
                    ))
                    .child(format!("What it read, call by call \u{b7} {}", tools.len())),
            )
            .when(activity_open, |cited| {
                cited.child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .children(tools.into_iter().map(crate::chat_view::render_tool_call)),
                )
            });
    }
    let read = section(
        "Projects it read",
        None,
        Some((
            "companion-projects-info",
            "The projects this conversation read from. Scope chooses what it may read.",
        )),
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(5.0))
            .when(projects.is_empty(), |row| row.child(muted("None yet.")))
            .children(projects.iter().map(|name| {
                div()
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::surface_raised())
                    .text_size(px(10.5))
                    .line_height(px(16.0))
                    .text_color(theme::text_muted())
                    .child(name.clone())
            })),
    );
    let mut about = section(
        "This conversation",
        None,
        Some((
            "companion-this-info",
            "Pinned conversations stay at the top. Archived ones fold at the end of the list.",
        )),
    )
    .child(fact("Model", model_line))
    .child(fact("Started", started))
    .child(fact("Messages", messages.to_string()));
    let (pin, take, archive, delete) = (id.clone(), id.clone(), id.clone(), id.clone());
    about = about.child(
        div()
            .pt(px(7.0))
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(with_icon(
                small_btn(
                    "companion-panel-pin",
                    if pinned { "Unpin" } else { "Pin" },
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, _, cx| {
                        model.mark_companion(pin.clone(), ConversationMark::Pinned, !pinned, cx)
                    },
                ),
                Icon::Pin,
            ))
            .when(!floating, |row| {
                row.child(with_icon(
                    small_btn(
                        "companion-panel-take",
                        "Take with me",
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        move |model, _, cx| model.take_companion_with_me(take.clone(), cx),
                    ),
                    Icon::Maximize,
                ))
            })
            .child(with_icon(
                small_btn(
                    "companion-panel-archive",
                    if archived { "Restore" } else { "Archive" },
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, _, cx| {
                        model.mark_companion(
                            archive.clone(),
                            ConversationMark::Archived,
                            !archived,
                            cx,
                        )
                    },
                ),
                Icon::Archive,
            ))
            .child(with_icon(
                small_btn(
                    format!("chat-delete:{delete}"),
                    if confirm {
                        "Delete it"
                    } else {
                        "Delete\u{2026}"
                    },
                    if confirm {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Secondary
                    },
                    deletable,
                    cx,
                    move |model, _, cx| model.delete_companion_conversation(delete.clone(), cx),
                ),
                Icon::Trash,
            )),
    );
    if confirm {
        about = about.child(
            div()
                .mt(px(8.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .card_corners()
                .bg(theme::danger_soft())
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(px(12.5))
                .child("Delete this conversation and its messages? It cannot be undone.")
                .child(div().flex().child(small_btn(
                    "companion-delete-not-now",
                    "Not now",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| {
                        model.companion.confirm_delete = None;
                        cx.notify();
                    },
                ))),
        );
    }
    div()
        .flex()
        .flex_col()
        .child(attached)
        .child(cited)
        .child(read)
        .child(about)
}

/// `sonnet · medium · claude CLI` of a target chosen but not tied to a conversation.
fn target_words(
    model: &AppModel,
    target: &ChatExecutionTargetRequest,
    cx: &Context<AppModel>,
) -> String {
    crate::chat_view::target_request_line(model.chat.read(cx), target)
}

fn switch_row(
    id: String,
    name: String,
    read: bool,
    cx: &mut Context<AppModel>,
    toggle: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-7.0))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .row_corners()
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.bg(theme::surface_hover()))
        .on_click(cx.listener(move |model, _, _, cx| toggle(model, cx)))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(if read { "reads" } else { "out" }),
        )
        .child(crate::widgets::switch(read, true))
}

fn scope_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let projects = model.companion.projects.clone();
    let settings = model.companion.settings.clone();
    let id = model.companion_tab_conversation(cx);
    let record = id
        .as_ref()
        .and_then(|id| model.chat.read(cx).record(id).cloned());
    let model_line = settings
        .model
        .as_ref()
        .map(|target| target_words(model, target, cx))
        .or_else(|| {
            record
                .as_ref()
                .map(crate::chat_view::conversation_target_line)
        })
        .unwrap_or_else(|| "the panel's choice".into());
    let reserve = settings
        .fallback
        .as_ref()
        .map(|target| target_words(model, target, cx))
        .unwrap_or_else(|| "none".into());
    let used = record
        .as_ref()
        .and_then(|record| record.cli_backend)
        .and_then(|backend| {
            let account = model.quota.account(backend);
            let quota = model.quota.backend(backend)?;
            let reading = crate::quota_ring::Reading::new(quota, &account, chrono::Utc::now());
            reading.tightest().map(crate::quota_ring::Bar::words)
        })
        .unwrap_or_else(|| "not known".into());
    let mut reach = section(
        "Projects",
        None,
        Some((
            "companion-scope-info",
            "What the Companion may read. The filter at the top of the tab only narrows the list.",
        )),
    );
    if projects.is_empty() {
        reach = reach.child(muted("The projects appear here once they are read."));
    }
    for project in projects {
        let project_id = project.id.clone();
        let read_now = !project.excluded;
        reach = reach.child(switch_row(
            format!("companion-scope:{}", project.name),
            project.name.clone(),
            read_now,
            cx,
            move |model, cx| model.set_companion_excluded(project_id.clone(), read_now, cx),
        ));
    }
    let answers = section(
        "Model",
        None,
        Some((
            "companion-model-info",
            "The Companion has its own model and reserve, apart from each project's agents.",
        )),
    )
    .child(fact("Answers", model_line))
    .child(fact("Quota", used))
    .child(fact("Reserve", reserve))
    .child(div().pt(px(6.0)).flex().child(with_icon(
        small_btn(
            "companion-scope-settings",
            "Change in Settings",
            ButtonVariant::Secondary,
            true,
            cx,
            |model, _, cx| model.open_settings(Some(crate::settings::SettingsPage::Companion), cx),
        ),
        Icon::Settings,
    )));
    let kinds = section("What it reads", None, None)
        .child(muted("Executions, agents and their setup, queues, quota, alerts, outputs, diffs and the Sky. Never credentials, and never another conversation."))
        .child(div().pt(px(4.0)).child(muted("It only reads. Every button it shows is the same one of its screen.")))
        .when(!settings.disclosed, |kinds| {
            kinds.child(
                div()
                    .debug_selector(|| "companion-scope-notice".into())
                    .mt(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0)).card_corners()
                    .border_1()
                    .border_color(theme::warning()).frame()
                    .bg(theme::warning_soft())
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .child("What it reads, the history of executions included, goes to the provider of its model, with secrets removed.")
                    .child(div().flex().child(small_btn(
                        "companion-scope-understood",
                        "I understand",
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| model.accept_companion_disclosure(cx),
                    ))),
            )
        });
    div()
        .flex()
        .flex_col()
        .child(reach)
        .child(answers)
        .child(kinds)
}

/// A button with its glyph before the words.
pub(crate) fn with_icon(
    button: gpui::Stateful<gpui::Div>,
    glyph: Icon,
) -> gpui::Stateful<gpui::Div> {
    button
        .flex_row_reverse()
        .child(icon(glyph, px(12.0), theme::text_muted()))
}
