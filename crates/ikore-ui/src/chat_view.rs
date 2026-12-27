use gpui::{
    AnimationExt as _, AnyElement, Context, IntoElement, SharedString, div, prelude::*, px,
};
use ikore_core::chat_service::{
    ChatConversation, ChatExecutionTargetRequest, ChatMessage, ChatMessageModelEvidence,
    ChatModelVerification, ChatToolArgumentValue, ChatToolCall, ChatTransportKind,
};
use ikore_core::terminals::{CliAvailabilityState, CliBackend};
#[cfg(test)]
use ikore_editor::{parse_chat_content, parse_markdown};

use crate::agents::CliModelPickerTarget;
use crate::agents_view::cli_model_picker_panel;
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::theme;

use crate::selectable_message::SelectableMessage;

/// The Companion tab (`QC1`–`QC3`): the conversations of every project on the left, the one
/// being read in the column, and its composer. A conversation is here or in the floating chat,
/// never in both (ADR-039).
pub(crate) fn chat_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let project_open = model.chat.read(cx).project_id.is_some();
    if !project_open {
        return div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .max_w(px(460.0))
                    .text_center()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(crate::companion_reading::companion_dot(40.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(theme::strong())
                            .child("Open a project to chat"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(theme::text_muted())
                            .child("The Companion starts from the open project and reads the others you keep in Scope. It never changes anything."),
                    ),
            )
            .into_any_element();
    }
    let selected = model.companion_tab_conversation(cx);
    let floating = selected.as_deref().is_some_and(|id| model.floating(id));
    let active_model_picker = model
        .agents
        .read(cx)
        .active_model_picker
        .clone()
        .filter(|picker| picker.target == CliModelPickerTarget::Companion);
    let main = match &selected {
        Some(id) if floating => away(model, id, cx),
        Some(id) if model.chat.read(cx).record(id).is_some() => reading(model, id, cx),
        Some(_) => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child("Loading the conversation\u{2026}")
            .into_any_element(),
        None => start(model, cx),
    };
    div()
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .child(crate::companion_list::column(model, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(theme::bg())
                .children(
                    crate::sky_view::companion_fix_card(model, "chat", cx)
                        .map(|card| centred(chat_column().pt_3().child(card))),
                )
                .child(main),
        )
        .when_some(active_model_picker, |panel, picker| {
            panel.child(cli_model_picker_panel(model, picker, cx))
        })
        .into_any_element()
}

/// The page for no conversation at all: three questions of the moment (`R112`) and the target
/// the next one starts on.
fn start(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let (busy, target_change_pending, available, loading) = {
        let chat = model.chat.read(cx);
        (
            chat.busy,
            chat.target_change_pending,
            chat.new_conversation_target_available() || model.companion.settings.model.is_some(),
            chat.loading && model.companion.conversations.is_empty(),
        )
    };
    if loading {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child("Loading conversations\u{2026}")
            .into_any_element();
    }
    let (read, _) = model.companion.reach_counts();
    let about = if read > 1 {
        format!(
            "I read the executions, the agents, the queues and the Sky of {read} projects and answer with the link of where each thing came from. I change nothing."
        )
    } else {
        "I read the executions, the agents, the queues and the Sky of your projects and answer with the link of where each thing came from. I change nothing.".into()
    };
    let questions = model.questions_of_the_moment();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .justify_center()
        .child(centred(
            chat_column()
                .debug_selector(|| "chat-start".into())
                .w(px(560.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(crate::companion_reading::companion_dot(40.0))
                .child(
                    div()
                        .mt(px(6.0))
                        .text_size(px(18.0))
                        .font_weight(theme::strong())
                        .child("Ask anything about your projects"),
                )
                // Full width, so the wrapped lines are measured where they are painted.
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(13.0))
                        .line_height(px(20.0))
                        .text_color(theme::text_muted())
                        .child(about),
                )
                .child(
                    div()
                        .mt(px(8.0))
                        .w(px(360.0))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .children(
                            {
                                let count = questions.len();
                                questions
                                    .into_iter()
                                    .enumerate()
                                    .map(move |(index, question)| {
                                        (index, index + 1 == count, question)
                                    })
                            }
                            .map(|(index, last, question)| {
                                let text = question.clone();
                                crate::sheet::row(
                                    format!("companion-question:{index}"),
                                    crate::sheet::Node::Choice,
                                    (index == 0, last),
                                    false,
                                )
                                .tab_index(0)
                                .rounded(px(9.0))
                                .control_corners()
                                .focus_visible(|row| row.bg(theme::surface_hover()))
                                .when(!available || busy, |row| row.cursor_default().opacity(0.55))
                                .when(available && !busy, |row| {
                                    row.on_click(cx.listener(move |model, _, _, cx| {
                                        model.ask_question_of_the_moment(text.clone(), cx)
                                    }))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .child(question),
                                )
                            }),
                        ),
                )
                .child(
                    div()
                        .mt(px(14.0))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .text_size(px(12.5))
                        .child(
                            composer_targets(model, None, cx)
                                .flex_shrink_0()
                                .max_w(px(360.0)),
                        )
                        .child(crate::widgets::info_tip(
                            "chat-start-target",
                            TARGET_REMEMBERED_TIP,
                        ))
                        .child(
                            crate::widgets::small_btn(
                                "chat-start-conversation",
                                if busy {
                                    "Please wait\u{2026}"
                                } else {
                                    "Start conversation"
                                },
                                crate::widgets::ButtonVariant::Primary,
                                available && !busy && !target_change_pending,
                                cx,
                                |model, _, cx| model.new_companion_conversation(cx),
                            )
                            .ml(px(8.0)),
                        ),
                ),
        ))
        .into_any_element()
}

/// The conversation that is floating now, with the way to bring it back (`R109`).
fn away(model: &AppModel, id: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let title = model.companion_title(id, cx).unwrap_or_default();
    let back = id.to_owned();
    let recent = model
        .companion
        .conversations
        .iter()
        .filter(|item| !item.archived && item.id != id && !model.floating(&item.id))
        .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
        .map(|item| item.id.clone());
    div()
        .debug_selector(|| "companion-away".into())
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(
            div()
                .size(px(46.0))
                .rounded(px(12.0)).card_corners()
                .border_1()
                .border_dashed()
                .border_color(theme::border_strong()).frame()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::widgets::icon(
                    crate::icons::Icon::Maximize,
                    px(18.0),
                    theme::purple(),
                )),
        )
        .child(
            div()
                .max_w(px(460.0))
                .text_center()
                .text_size(px(13.5))
                .font_weight(theme::strong())
                .child(format!("\u{201c}{title}\u{201d} is in the floating chat")),
        )
        .child(
            div()
                .max_w(px(420.0))
                .text_center()
                .text_size(px(13.0))
                .line_height(px(20.0))
                .text_color(theme::text_muted())
                .child("A conversation is in one place at a time. It follows you across the screens, at the same point."),
        )
        .child(
            div()
                .mt(px(4.0))
                .flex()
                .gap(px(8.0))
                .child(crate::widgets::small_btn(
                    "companion-bring-back",
                    "Bring to the tab",
                    crate::widgets::ButtonVariant::Primary,
                    true,
                    cx,
                    move |model, _, cx| model.bring_companion_to_tab(back.clone(), cx),
                ))
                .when_some(recent, |row, recent| {
                    row.child(crate::widgets::small_btn(
                        "companion-open-recent",
                        "Open the most recent",
                        crate::widgets::ButtonVariant::Secondary,
                        true,
                        cx,
                        move |model, _, cx| {
                            model.show_companion_conversation(recent.clone(), cx)
                        },
                    ))
                }),
        )
        .into_any_element()
}

/// The column of one conversation: its title held on top, the messages, and the composer.
fn reading(model: &AppModel, id: &str, cx: &mut Context<AppModel>) -> AnyElement {
    use crate::companion_reading::Surface;
    let (
        conversation,
        hidden_messages,
        question_span,
        streaming,
        busy,
        target_change_pending,
        queued,
    ) = {
        let chat = model.chat.read(cx);
        let (_, hidden) = chat.rendered_messages_for(id);
        (
            chat.record(id).cloned(),
            hidden,
            crate::chat_questions::QuestionSpan::of(
                chat.messages_for(id),
                chat.rendered_messages_for(id).1,
            ),
            chat.is_streaming(id),
            chat.busy || chat.is_busy(id),
            chat.target_change_pending,
            chat.queued(id).to_vec(),
        )
    };
    let Some(conversation) = conversation else {
        return div().into_any_element();
    };
    let title = model
        .companion_title(id, cx)
        .unwrap_or_else(|| conversation.title.clone());
    let time = chrono::DateTime::parse_from_rfc3339(&conversation.updated_at)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default();
    let attachments = crate::companion_reading::attachments(model, id, Surface::Tab, cx);
    let leading_message_children = attachments.len() + usize::from(hidden_messages > 0);
    // Where the message a search found stands among the column's children.
    let seek_child = model.companion.seek.borrow().as_ref().and_then(|wanted| {
        model
            .chat
            .read(cx)
            .rendered_messages_for(id)
            .0
            .iter()
            .position(|message| &message.id == wanted)
            .map(|position| leading_message_children + position)
    });
    let messages = crate::companion_reading::messages(model, id, Surface::Tab, cx);
    let empty = model.chat.read(cx).messages_for(id).is_empty();
    let shortcuts = crate::companion_reading::shortcuts(model, id, Surface::Tab, cx);
    let suggestions = empty
        .then(|| crate::companion_reading::suggestions(model, id, cx))
        .flatten();
    let (show_question_rail, active_question) = {
        let layout = model.chat_question_layout.borrow();
        (
            question_span.total() >= 2 && (layout.scrolls() || hidden_messages > 0),
            layout.active(-model.chat_scroll.offset().y),
        )
    };
    // Never another conversation's field: what is typed would go there.
    let Some(draft) = model.chat_composer_for(id) else {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child("Loading the conversation\u{2026}")
            .into_any_element();
    };
    let draft_empty = draft.read(cx).value().trim().is_empty();
    let deferred = model.chat.read(cx).target_change_deferred;
    let accepted =
        model.companion.settings.disclosed || model.chat.read(cx).disclosure_accepted_for(id);
    let conversation_id = id.to_owned();
    let take = conversation_id.clone();
    let send = conversation_id.clone();
    let cancel = conversation_id.clone();
    let target = composer_targets(model, Some(&conversation), cx);
    let target = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .min_w_0()
        .child(target)
        .child(crate::widgets::info_tip("chat-composer-keys", COMPOSER_TIP));
    let line = crate::companion_reading::reach_line(
        model,
        id,
        target.into_any_element(),
        Surface::Tab,
        cx,
    );
    let disclosure = crate::companion_reading::disclosure(model, id, cx);
    let measured = model.companion.reading_bounds.clone();
    let arrives = SharedString::from(format!("companion-reading:{id}"));
    let column = div()
        .relative()
        .flex_1()
        .w_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        // Where the column is, for the conversation that leaves it or arrives.
        .child(
            gpui::canvas(
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(centred(
            chat_column()
                .debug_selector(|| "chat-header".into())
                .pt(px(12.0))
                .pb(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(16.0))
                        .font_weight(theme::strong())
                        .child(title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(time),
                )
                .child(crate::widgets::info_tip(
                    "companion-conversation-info",
                    "Every answer cites where it read it. Enter sends; while a reply is on the way, what you write waits in a queue.",
                ))
                .child(
                    crate::companion_panel::with_icon(
                        crate::widgets::small_btn(
                            "companion-take-with-me",
                            "Take with me",
                            crate::widgets::ButtonVariant::Secondary,
                            true,
                            cx,
                            move |model, _, cx| model.take_companion_with_me(take.clone(), cx),
                        ),
                        crate::icons::Icon::Maximize,
                    )
                    .flex_shrink_0(),
                ),
        ))
        .when(!conversation.connection_available, |panel| {
            panel.child(centred(chat_column().child(warning(
                if conversation.provider_id == "specification" {
                    "Questions presented by Specification, without extra LLM. Answer in the Pulsations view; this conversation preserves history."
                } else {
                    "The pinned connection was removed or blocked. History remains readable."
                },
            ))))
        })
        .when_some(model.canvas_authoring_load_error(cx), |panel, error| {
            panel.child(centred(chat_column().child(
                div().p_3().text_sm().text_color(theme::danger()).child(error),
            )))
        })
        .child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                // The same width on the other side keeps the conversation centred.
                .when(show_question_rail, |row| {
                    row.child(div().w(px(crate::chat_questions::RAIL_WIDTH)).flex_shrink_0())
                })
                .child(
                    div()
                        .id("chat-messages-scroll")
                        .debug_selector(|| "chat-messages-scroll".into())
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&model.chat_scroll)
                        .flex()
                        .flex_col()
                        .items_center()
                        // Beside the rail its gutter is already part of the margin.
                        .child(centred_within(
                            chat_column()
                                .debug_selector(|| "chat-messages-column".into())
                                .flex()
                                .flex_col()
                                .gap(px(16.0))
                                .pt(px(4.0))
                                .pb(px(22.0))
                                .children(attachments)
                                .children(messages)
                                .children(suggestions)
                                .children(shortcuts)
                                .on_children_prepainted(seeking(
                                    cx.entity_id(),
                                    model.companion.seek.clone(),
                                    seek_child,
                                    model.chat_scroll.clone(),
                                    crate::chat_questions::measure_questions(
                                        cx.entity_id(),
                                        model.chat_question_layout.clone(),
                                        model.chat_scroll.clone(),
                                        question_span.clone(),
                                        leading_message_children,
                                    ),
                                )),
                            if show_question_rail {
                                CHAT_MARGIN - crate::chat_questions::RAIL_WIDTH
                            } else {
                                CHAT_MARGIN
                            },
                        )),
                )
                .when(show_question_rail, |row| {
                    row.child(crate::chat_questions::question_rail(
                        question_span.total(),
                        active_question,
                        cx,
                    ))
                }),
        )
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .divider(Side::Top)
                .bg(theme::surface())
                .pt(px(10.0))
                .pb(px(11.0))
                .child(centred(
                    chat_column()
                        .debug_selector(|| "chat-composer".into())
                        .flex()
                        .flex_col()
                        .when(!queued.is_empty(), |composer| {
                            composer.child(queued_messages(
                                conversation_id.clone(),
                                queued,
                                streaming || busy,
                                cx,
                            ))
                        })
                        .children(disclosure)
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(8.0))
                                .child(div().flex_1().min_w_0().child(draft))
                                // Stopping stays in reach while the next message is written.
                                .when(streaming, |row| {
                                    row.child(crate::companion_reading::send_button(
                                        "chat-cancel-turn".into(),
                                        true,
                                        true,
                                        38.0,
                                        cx,
                                        move |model, cx| {
                                            let active = model
                                                .chat
                                                .read(cx)
                                                .active_conversation
                                                .as_ref()
                                                .is_some_and(|active| active.as_ref() == cancel);
                                            if active {
                                                model.cancel_chat_turn(cx);
                                            } else {
                                                model.cancel_chat_turn_for(cancel.clone(), cx);
                                            }
                                        },
                                    ))
                                })
                                .when(!streaming || !draft_empty, |row| {
                                    row.child(crate::companion_reading::send_button(
                                        "chat-send-message".into(),
                                        false,
                                        !draft_empty
                                            && accepted
                                            && conversation.connection_available
                                            && (streaming || !busy && !target_change_pending),
                                        38.0,
                                        cx,
                                        move |model, cx| {
                                            let active = model
                                                .chat
                                                .read(cx)
                                                .active_conversation
                                                .as_ref()
                                                .is_some_and(|active| active.as_ref() == send);
                                            if active {
                                                model.send_chat_message(cx);
                                            } else if let Some(input) =
                                                model.chat_composer_for(&send)
                                            {
                                                let content = input.read(cx).value().to_owned();
                                                if streaming {
                                                    model.queue_chat_message(
                                                        send.clone(),
                                                        content,
                                                        Some(input),
                                                        cx,
                                                    );
                                                } else {
                                                    model.send_chat_message_to(
                                                        send.clone(),
                                                        content,
                                                        cx,
                                                    );
                                                }
                                            }
                                        },
                                    ))
                                }),
                        )
                        .child(
                            line.debug_selector(|| "chat-composer-actions".into())
                                .mt(px(6.0))
                                .when(deferred, |line| {
                                    line.child(
                                        div()
                                            .debug_selector(|| "chat-composer-target-deferred".into())
                                            .text_color(theme::accent())
                                            .child("Applies to the next message"),
                                    )
                                }),
                        ),
                )),
        );
    if crate::motion::reduced_motion() {
        return column.into_any_element();
    }
    column
        .with_animation(
            arrives,
            gpui::Animation::new(std::time::Duration::from_millis(240))
                .with_easing(crate::motion::ease_page),
            |column, progress| column.opacity(progress).pt(px(6.0 * (1.0 - progress))),
        )
        .into_any_element()
}

/// Model, effort and route of the next message, as quiet words that open their menus.
fn composer_targets(
    model: &AppModel,
    conversation: Option<&ikore_core::chat_service::ChatConversation>,
    cx: &mut Context<AppModel>,
) -> gpui::Div {
    let chat = model.chat.read(cx);
    let selected_transport = chat.selected_transport;
    let selected_cli_backend = chat.selected_cli_backend;
    let selected_cli_model = chat.selected_cli_model.clone();
    let selected_cli_model_profile = chat.selected_cli_model_profile.clone();
    let selected_cli_model_source = chat.selected_cli_model_source;
    let selected_connection = chat.selected_connection_id.as_ref().and_then(|selected| {
        chat.eligible_connections()
            .find(|connection| connection.id == selected.as_ref())
            .cloned()
    });
    let enabled = !chat.busy && !chat.target_change_pending;
    let cli_target = selected_transport == ChatTransportKind::Cli;
    let target = ComposerTarget {
        model: if cli_target {
            crate::agents_view::cli_model_label(
                selected_cli_model_source,
                selected_cli_model.as_deref(),
            )
        } else {
            selected_connection
                .as_ref()
                .map(|connection| {
                    visible_api_model(conversation, &connection.default_model).to_owned()
                })
                .unwrap_or_else(|| "none".into())
        },
        effort: cli_target.then(|| ComposerEffort {
            selected: selected_cli_model_profile.clone(),
            levels: model.model_profiles(selected_cli_backend, selected_cli_model.as_deref(), cx),
        }),
        route: if cli_target {
            format!("{} CLI", selected_cli_backend.label())
        } else {
            selected_connection
                .map(|connection| format!("API \u{b7} {}", connection.display_name))
                .unwrap_or_else(|| "API \u{b7} no connection".into())
        },
        enabled,
    };
    composer_target_controls(target, cx)
}

fn visible_api_model<'a>(
    conversation: Option<&'a ChatConversation>,
    connection_default: &'a str,
) -> &'a str {
    conversation
        .filter(|conversation| conversation.transport == ChatTransportKind::Api)
        .map(|conversation| conversation.model_id.as_str())
        .unwrap_or(connection_default)
}

pub(crate) fn should_show_tool_activity(
    conversation: Option<&ikore_core::chat_service::ChatConversation>,
) -> bool {
    conversation.is_none_or(|conversation| conversation.transport != ChatTransportKind::Cli)
}

pub(crate) fn render_message(message: ChatMessage, cx: &mut Context<AppModel>) -> AnyElement {
    render_message_with_canvas(message, None, cx)
}

fn render_message_with_canvas(
    message: ChatMessage,
    canvas_card: Option<AnyElement>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let assistant = message.role == "assistant";
    let copy_text = copyable_chat_message_text(&message);
    // A finished message can start a new conversation with the history up to it.
    let branch = (!matches!(message.status.as_str(), "pending" | "streaming")).then(|| {
        let (conversation_id, message_id) = (message.conversation_id.clone(), message.id.clone());
        compact_icon_action(
            SharedString::from(format!("chat-branch:{message_id}")),
            crate::icons::Icon::GitBranch,
            "Branch from here: a new conversation with the history up to this message",
            theme::text_muted(),
            true,
            cx,
            move |model, cx| {
                model.fork_chat_conversation(conversation_id.clone(), message_id.clone(), cx)
            },
        )
    });
    let meta = format!(
        "{} · {}",
        message.status,
        crate::time::format_timestamp(&message.created_at)
    );
    let model_line = message_model_line(&message)
        .map(|line| (format!("chat-message-model:{}", message.id), line));
    let body = div()
        .min_w_0()
        .flex()
        .flex_col()
        .when(message.content.is_empty(), |card| {
            card.child(div().text_sm().text_color(theme::text_muted()).child(
                if matches!(message.status.as_str(), "pending" | "streaming") {
                    "Thinking…"
                } else {
                    "No content."
                },
            ))
        })
        .when(!message.content.is_empty(), |card| {
            let model = cx.entity().downgrade();
            card.child(
                SelectableMessage::new(
                    format!("chat-text:{}", message.id),
                    message.content.clone(),
                )
                .on_copy_diff(move |diff, cx| {
                    let _ = model.update(cx, |model, cx| model.copy_chat_diff(diff, cx));
                }),
            )
        })
        .when_some(message.error_message, |card, error| {
            card.child(div().mt_2().text_sm().text_color(theme::danger()).child(
                SelectableMessage::new(format!("chat-error:{}", message.id), error),
            ))
        });
    let id = message.id;
    if assistant {
        let copy_id = format!("chat-copy-message:{id}");
        div()
            .debug_selector(move || format!("chat-message:{id}"))
            .w_full()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(28.0))
                    .rounded_full()
                    .bg(theme::accent_soft())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::widgets::icon(
                        crate::icons::Icon::Sparkles,
                        px(14.0),
                        theme::accent(),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .font_weight(theme::strong())
                                    .text_color(theme::text())
                                    .child("Companion"),
                            )
                            .child(meta)
                            .when_some(copy_text, |header, text| {
                                header.child(compact_icon_action(
                                    SharedString::from(copy_id),
                                    crate::icons::Icon::Copy,
                                    "Copy message",
                                    theme::text_muted(),
                                    true,
                                    cx,
                                    move |_, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            text.clone(),
                                        ))
                                    },
                                ))
                            })
                            .children(branch),
                    )
                    .child(body)
                    .when_some(model_line, |message, (selector, line)| {
                        message.child(
                            div()
                                .debug_selector(move || selector)
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(line),
                        )
                    })
                    .when_some(canvas_card, |message, card| message.child(card)),
            )
            .into_any_element()
    } else {
        let copy_id = format!("chat-copy-message:{id}");
        div()
            .debug_selector(move || format!("chat-message:{id}"))
            .w_full()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .max_w(gpui::relative(0.85))
                    .min_w_0()
                    .px_4()
                    .py_3()
                    .rounded_xl()
                    .bg(theme::accent_soft())
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_xs().text_color(theme::text_subtle()).child(meta))
                    .when_some(copy_text, |row, text| {
                        row.child(compact_icon_action(
                            SharedString::from(copy_id),
                            crate::icons::Icon::Copy,
                            "Copy message",
                            theme::text_muted(),
                            true,
                            cx,
                            move |_, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                            },
                        ))
                    })
                    .children(branch),
            )
            .into_any_element()
    }
}

pub(crate) fn cli_availability_label(state: CliAvailabilityState) -> &'static str {
    match state {
        CliAvailabilityState::Available => "ready",
        CliAvailabilityState::AuthRequired => "login required",
        CliAvailabilityState::UnsupportedVersion => "unsupported version",
        CliAvailabilityState::CapabilityMissing => "adapter update required",
        CliAvailabilityState::Missing => "not installed",
        CliAvailabilityState::ProbeFailed => "probe failed",
        CliAvailabilityState::Probing => "probing",
        CliAvailabilityState::Unsupported => "unsupported",
    }
}

/// What the developer should know about a target before choosing one.
const TARGET_REMEMBERED_TIP: &str = "The choice is remembered for this project. A CLI route uses the CLI's existing login: Ikore does not request or store its API key.";

/// Brings the child at `index` into view once, a third of the way down, then lets `measure`
/// see the same children.
fn seeking(
    view: gpui::EntityId,
    seek: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    index: Option<usize>,
    scroll: gpui::ScrollHandle,
    measure: impl Fn(Vec<gpui::Bounds<gpui::Pixels>>, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl Fn(Vec<gpui::Bounds<gpui::Pixels>>, &mut gpui::Window, &mut gpui::App) + 'static {
    move |children, window, cx| {
        if let Some(child) = index.and_then(|index| children.get(index))
            && seek.borrow_mut().take().is_some()
        {
            let viewport = scroll.bounds();
            let offset = scroll.offset();
            let top = child.top() - viewport.top() - offset.y;
            let to = (top - viewport.size.height * 0.3)
                .max(px(0.0))
                .min(scroll.max_offset().height);
            scroll.set_offset(gpui::point(offset.x, -to));
            cx.defer(move |cx| cx.notify(view));
        }
        measure(children, window, cx);
    }
}

const COMPOSER_TIP: &str = "Enter sends. Shift+Enter adds a new line. While the Companion replies, Enter queues the message: up to 8 wait and leave in order, one per reply. Model, effort and route apply to this conversation from its next message and are remembered for this project. A CLI route uses the CLI's existing login: Ikore does not request or store its API key.";

/// What the composer shows and lets the developer change for the next message.
struct ComposerTarget {
    /// The model in use. Its picker lists every model the Companion can reach, on any route.
    model: String,
    /// Effort of a CLI target. An API connection has none.
    effort: Option<ComposerEffort>,
    route: String,
    enabled: bool,
}

/// The effort profile in use and the levels the selected model offers.
struct ComposerEffort {
    /// `None` leaves the effort to the CLI.
    selected: Option<String>,
    levels: Vec<String>,
}

fn composer_target_controls(target: ComposerTarget, cx: &mut Context<AppModel>) -> gpui::Div {
    let enabled = target.enabled;
    div()
        .debug_selector(|| "chat-composer-target".into())
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.0))
        .child(composer_model_control(target.model, enabled, cx))
        .when_some(target.effort, |row, effort| {
            let label = effort
                .selected
                .clone()
                .unwrap_or_else(|| "default effort".into());
            row.child(div().opacity(0.6).child("\u{b7}"))
                .child(crate::select_menu::quiet_control(
                    "chat-composer-profile",
                    label,
                    "Effort of the next message",
                    enabled && !effort.levels.is_empty(),
                    cx,
                ))
        })
        .child(div().opacity(0.6).child("\u{b7}"))
        .child(crate::select_menu::quiet_control(
            "chat-composer-route",
            target.route,
            "Route of the next message",
            enabled,
            cx,
        ))
}

/// Opens the Companion model picker, which lists every model of every route.
fn composer_model_control(model: String, enabled: bool, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .id("chat-composer-model")
        .debug_selector(|| "chat-composer-model".into())
        .tab_index(0)
        .h(px(20.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .control_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .flex()
        .items_center()
        .text_color(if enabled {
            theme::text_muted()
        } else {
            theme::text_subtle()
        })
        .focus_visible(|style| style.border_color(theme::accent()))
        .child(model)
        .tooltip(crate::widgets::text_tooltip("Model of the next message"))
        .when(enabled, |control| {
            control
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_hover()).text_color(theme::text()))
                .on_click(cx.listener(|model, _, _, cx| model.open_companion_model_picker(cx)))
                .on_key_down(cx.listener(|model, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                        model.open_companion_model_picker(cx);
                        cx.stop_propagation();
                    }
                }))
        })
        .into_any_element()
}

/// `model · effort · route` of a stored conversation, for a composer that
/// shows the target without changing it.
pub(crate) fn conversation_target_line(conversation: &ChatConversation) -> String {
    let mut parts = vec![if conversation.model_id == "default" {
        "CLI default".to_owned()
    } else {
        conversation.model_id.clone()
    }];
    if let Some(profile) = &conversation.model_profile {
        parts.push(profile.clone());
    }
    parts.push(match (conversation.transport, conversation.cli_backend) {
        (ChatTransportKind::Cli, Some(backend)) => format!("{} CLI", backend.label()),
        (ChatTransportKind::Cli, None) => "CLI".into(),
        (ChatTransportKind::Api, _) => format!("{} API", conversation.provider_id),
    });
    parts.join(" · ")
}

/// The same line for a target that is chosen but not stored yet.
pub(crate) fn target_request_line(
    chat: &crate::chat::ChatModel,
    target: &ChatExecutionTargetRequest,
) -> String {
    match target {
        ChatExecutionTargetRequest::Cli {
            backend,
            model,
            model_profile,
        } => {
            let mut parts = vec![model.clone().unwrap_or_else(|| "CLI default".into())];
            parts.extend(model_profile.clone());
            parts.push(format!("{} CLI", backend.label()));
            parts.join(" · ")
        }
        ChatExecutionTargetRequest::Api { connection_id } => chat
            .connections
            .iter()
            .find(|connection| &connection.id == connection_id)
            .map(|connection| {
                format!(
                    "{} · {} API",
                    connection.default_model, connection.provider_id
                )
            })
            .unwrap_or_else(|| "API".into()),
    }
}

/// One line under an assistant answer: the model that served it, the effort
/// profile, the route, and how far the CLI output confirmed the model.
///
/// A turn that never reached a model call keeps the label frozen at send time.
pub(crate) fn message_model_line(message: &ChatMessage) -> Option<String> {
    let Some(evidence) = &message.model_evidence else {
        return message
            .target_label
            .as_ref()
            .map(|target| format!("requested: {target}"));
    };
    let mut parts = vec![match &evidence.observed_model {
        Some(observed) => observed.clone(),
        None => format!("requested {}", evidence.requested_model),
    }];
    if let Some(profile) = &evidence.model_profile {
        parts.push(profile.clone());
    }
    parts.push(match evidence.transport {
        ChatTransportKind::Cli => format!(
            "{} CLI",
            CliBackend::parse(&evidence.provider_id)
                .map_or(evidence.provider_id.as_str(), |backend| backend.label())
        ),
        ChatTransportKind::Api => format!("{} API", evidence.provider_id),
    });
    let settled = !matches!(message.status.as_str(), "pending" | "streaming");
    if settled && evidence.transport == ChatTransportKind::Cli {
        parts.push(cli_model_confirmation(evidence));
    }
    Some(parts.join(" · "))
}

fn cli_model_confirmation(evidence: &ChatMessageModelEvidence) -> String {
    match (evidence.verification, &evidence.observed_model) {
        (ChatModelVerification::Verified, _) => "verified".into(),
        (ChatModelVerification::FamilyVerified, _) => {
            format!("family match for {}", evidence.requested_model)
        }
        // No specific model was requested, so the CLI picked its own default.
        (ChatModelVerification::Unverified, Some(_)) if evidence.requested_model == "default" => {
            "chosen by the CLI".into()
        }
        // A model was reported, but not by every completed call of the turn.
        (ChatModelVerification::Unverified, Some(_)) => "partly confirmed".into(),
        (ChatModelVerification::Unverified, None) => "model not confirmed".into(),
    }
}

pub(crate) fn copyable_chat_message_text(message: &ChatMessage) -> Option<String> {
    let content = (!message.content.trim().is_empty()).then_some(message.content.as_str());
    let error = message
        .error_message
        .as_deref()
        .filter(|error| !error.trim().is_empty());
    match (content, error) {
        (Some(content), Some(error)) => Some(format!("{content}\n\n{error}")),
        (Some(content), None) => Some(content.to_owned()),
        (None, Some(error)) => Some(error.to_owned()),
        (None, None) => None,
    }
}

/// The conversation's reading width: header, messages and composer line up on it, centred in the
/// pane like a chat app, however wide the window is. Always place it through [`centred`].
/// A column of up to `CHAT_COLUMN_WIDTH`. Its width is a length, not a share of the pane: a
/// share is unknown while the heights are measured, and wrapped text came out too short.
fn chat_column() -> gpui::Div {
    div()
        .w(px(CHAT_COLUMN_WIDTH))
        .max_w_full()
        .min_w_0()
        .flex_shrink_0()
}

/// Centres a [`chat_column`] in its pane. The flex row resolves the column's clamped width before
/// its height is measured: placed straight in the pane, wrapped text was measured at the pane's
/// full width but painted at the column's, so a long draft pushed Send out through the composer
/// and the end of a long answer could never be scrolled into view.
fn centred(column: gpui::Div) -> gpui::Div {
    centred_within(column, CHAT_MARGIN)
}

/// [`centred`] leaving `margin` at each side of a narrow pane.
fn centred_within(column: gpui::Div, margin: f32) -> gpui::Div {
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .justify_center()
        .px(px(margin))
        .child(column)
}

/// What the column keeps from the edges of its pane.
const CHAT_MARGIN: f32 = 36.0;

const CHAT_COLUMN_WIDTH: f32 = 760.0;

pub(crate) fn render_tool_call(tool: ChatToolCall) -> impl IntoElement {
    let label = tool_label(&tool.tool_name);
    let arguments = summarize_arguments(&tool);
    let status = tool.status.clone();
    div()
        .p_3()
        .rounded_md()
        .card_corners()
        .border_1()
        .border_color(if tool.status == "failed" {
            theme::danger()
        } else {
            theme::border()
        })
        .frame()
        .bg(theme::surface_raised())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(label)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(status),
                ),
        )
        .child(
            div()
                .mt_1()
                .font_family(theme::code_font())
                .text_xs()
                .child(arguments),
        )
        .when_some(tool.result_summary, |card, summary| {
            card.child(div().mt_1().text_sm().child(summary))
        })
        .when_some(tool.error_message, |card, error| {
            card.child(
                div()
                    .mt_1()
                    .text_sm()
                    .text_color(theme::danger())
                    .child(error),
            )
        })
        .child(
            div()
                .mt_1()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format!(
                    "{} bytes · round {}",
                    tool.result_bytes,
                    tool.round_index + 1
                )),
        )
}

fn summarize_arguments(tool: &ChatToolCall) -> String {
    let display = |key: &str| match tool.sanitized_arguments.get(key) {
        Some(ChatToolArgumentValue::Text(value)) => Some(value.clone()),
        Some(ChatToolArgumentValue::Integer(value)) => Some(value.to_string()),
        Some(ChatToolArgumentValue::Boolean(value)) => Some(value.to_string()),
        None => None,
    };
    let path = display("path").unwrap_or_else(|| ".".into());
    display("query")
        .map(|query| format!("{path} · “{query}”"))
        .unwrap_or(path)
}

fn tool_label(name: &str) -> String {
    match name {
        "list_repository_tree" => "Listing tree".into(),
        "search_repository" => "Searching repository".into(),
        "read_repository_file" => "Reading file".into(),
        _ => name.to_string(),
    }
}

/// The messages that wait for the conversation's next turn, in the order they will leave.
fn queued_messages(
    conversation_id: String,
    queued: Vec<String>,
    replying: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let count = queued.len();
    div()
        .debug_selector(|| "chat-queue".into())
        .mb(px(7.0))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(if replying {
                    format!("{count} queued · they leave in order, one per reply")
                } else {
                    format!("{count} queued · waiting until you send the first one")
                }),
        )
        .children(queued.into_iter().enumerate().map(|(index, text)| {
            let (up_id, send_id, remove_id) = (
                conversation_id.clone(),
                conversation_id.clone(),
                conversation_id.clone(),
            );
            div()
                .debug_selector(move || format!("chat-queued:{index}"))
                .px_2()
                .rounded_md()
                .card_corners()
                .bg(theme::canvas())
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme::text_subtle())
                        .child(format!("{}.", index + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_sm()
                        .child(text.replace('\n', " ")),
                )
                .when(index > 0, |row| {
                    row.child(compact_icon_action(
                        SharedString::from(format!("chat-queued-up:{index}")),
                        crate::icons::Icon::ChevronUp,
                        "Send earlier",
                        theme::text_muted(),
                        true,
                        cx,
                        move |model, cx| model.move_queued_chat_message(up_id.clone(), index, cx),
                    ))
                })
                // A free conversation sends at once; one that replies sends in order.
                .when(!replying, |row| {
                    row.child(compact_icon_action(
                        SharedString::from(format!("chat-queued-send:{index}")),
                        crate::icons::Icon::Send,
                        "Send now",
                        theme::accent(),
                        true,
                        cx,
                        move |model, cx| {
                            model.send_queued_chat_message_now(send_id.clone(), index, cx)
                        },
                    ))
                })
                .child(compact_icon_action(
                    SharedString::from(format!("chat-queued-remove:{index}")),
                    crate::icons::Icon::X,
                    "Remove from the queue",
                    theme::text_muted(),
                    true,
                    cx,
                    move |model, cx| model.remove_queued_chat_message(remove_id.clone(), index, cx),
                ))
        }))
        .into_any_element()
}

pub(crate) fn compact_icon_action(
    id: SharedString,
    glyph: crate::icons::Icon,
    tooltip: impl Into<SharedString>,
    ink: gpui::Rgba,
    enabled: bool,
    cx: &mut Context<AppModel>,
    handler: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let debug_id = id.clone();
    div()
        .id(id)
        .debug_selector(move || debug_id.to_string())
        .flex_shrink_0()
        .size(px(30.0))
        .rounded_md()
        .control_corners()
        .flex()
        .items_center()
        .justify_center()
        .opacity(if enabled { 1.0 } else { 0.45 })
        .tab_index(0)
        .focus_visible(|style| {
            if crate::appearance::profiles::active().is_v4() {
                style.border_1().border_color(ink)
            } else {
                style.border_2().border_color(theme::accent())
            }
        })
        .tooltip(crate::widgets::text_tooltip(tooltip))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| handler(model, cx)))
        })
        .child(crate::widgets::icon(glyph, px(15.0), ink))
}

pub(crate) fn action(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
    cx: &mut Context<AppModel>,
    handler: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    use crate::widgets::ButtonVariant;
    let id: SharedString = id.into();
    // Sending leads, and so does starting the first conversation; cancelling is danger; a new
    // conversation beside an open one is tinted; panel toggles and copy stay secondary.
    let variant = if matches!(id.as_ref(), "chat-send-message" | "chat-start-conversation") {
        ButtonVariant::Primary
    } else if id.as_ref() == "chat-cancel-turn" {
        ButtonVariant::Danger
    } else if id.as_ref() == "chat-new-conversation" {
        ButtonVariant::Tinted
    } else {
        ButtonVariant::Secondary
    };
    let glyph = crate::widgets::action_icon(&id);
    let selector = id.clone();
    crate::widgets::button_frame(
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .mt_2(),
        variant,
        enabled,
    )
    .when(enabled, |button| {
        button.on_click(cx.listener(move |model, _, _, cx| handler(model, cx)))
    })
    .gap_2()
    .when_some(glyph, |button, glyph| {
        button.child(crate::widgets::icon(
            glyph,
            px(14.0),
            crate::widgets::button_ink(variant, enabled),
        ))
    })
    .child(label)
    .into_any_element()
}

fn warning(message: &'static str) -> impl IntoElement {
    div()
        .p_3()
        .rounded_md()
        .card_corners()
        .bg(theme::warning_soft())
        .text_sm()
        .text_color(theme::words(theme::warning()))
        .child(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ikore_core::terminals::CliModelSelectionSource;

    fn message(role: &str, content: &str, error: Option<&str>) -> ChatMessage {
        ChatMessage {
            id: "message".into(),
            conversation_id: "conversation".into(),
            ordinal: 0,
            role: role.into(),
            content: content.into(),
            status: "completed".into(),
            execution_id: None,
            generation_id: None,
            last_sequence: 0,
            input_tokens: None,
            output_tokens: None,
            estimated_cost_usd: None,
            error_code: None,
            error_message: error.map(str::to_owned),
            target_label: None,
            model_evidence: None,
            created_at: "now".into(),
            updated_at: "now".into(),
        }
    }

    fn cli_evidence(
        backend: &str,
        requested: &str,
        profile: Option<&str>,
        observed: Option<&str>,
        verification: ChatModelVerification,
    ) -> ChatMessageModelEvidence {
        ChatMessageModelEvidence {
            transport: ChatTransportKind::Cli,
            provider_id: backend.into(),
            requested_model: requested.into(),
            model_profile: profile.map(str::to_owned),
            observed_model: observed.map(str::to_owned),
            verification,
        }
    }

    fn model_line(status: &str, evidence: ChatMessageModelEvidence) -> String {
        let mut message = message("assistant", "Answer", None);
        message.status = status.into();
        message.model_evidence = Some(evidence);
        message_model_line(&message).unwrap()
    }

    #[test]
    fn model_line_names_the_observed_model_the_route_and_the_evidence() {
        assert_eq!(
            model_line(
                "completed",
                cli_evidence(
                    "codex",
                    "gpt-5.6-luna",
                    Some("low"),
                    Some("gpt-5.6-luna"),
                    ChatModelVerification::Verified,
                ),
            ),
            "gpt-5.6-luna · low · Codex CLI · verified"
        );
        assert_eq!(
            model_line(
                "completed",
                cli_evidence(
                    "claude",
                    "sonnet",
                    Some("high"),
                    Some("claude-sonnet-5-5"),
                    ChatModelVerification::FamilyVerified,
                ),
            ),
            "claude-sonnet-5-5 · high · Claude CLI · family match for sonnet"
        );
        assert_eq!(
            model_line(
                "completed",
                cli_evidence(
                    "gemini",
                    "default",
                    None,
                    Some("gemini-3-pro"),
                    ChatModelVerification::Unverified,
                ),
            ),
            "gemini-3-pro · Gemini CLI · chosen by the CLI"
        );
        assert_eq!(
            model_line(
                "failed",
                cli_evidence(
                    "opencode",
                    "glm-5",
                    None,
                    None,
                    ChatModelVerification::Unverified
                ),
            ),
            "requested glm-5 · OpenCode CLI · model not confirmed"
        );
    }

    #[test]
    fn model_line_claims_no_evidence_for_running_or_api_turns() {
        assert_eq!(
            model_line(
                "streaming",
                cli_evidence(
                    "claude",
                    "sonnet",
                    Some("high"),
                    None,
                    ChatModelVerification::Unverified,
                ),
            ),
            "requested sonnet · high · Claude CLI"
        );
        assert_eq!(
            model_line(
                "completed",
                ChatMessageModelEvidence {
                    transport: ChatTransportKind::Api,
                    provider_id: "openai".into(),
                    requested_model: "gpt-4.1-mini".into(),
                    model_profile: None,
                    observed_model: None,
                    verification: ChatModelVerification::Unverified,
                },
            ),
            "requested gpt-4.1-mini · openai API"
        );
    }

    #[test]
    fn model_line_does_not_overstate_a_partly_confirmed_turn() {
        assert_eq!(
            model_line(
                "completed",
                cli_evidence(
                    "claude",
                    "claude-sonnet-5-5",
                    None,
                    Some("claude-sonnet-5-5"),
                    ChatModelVerification::Unverified,
                ),
            ),
            "claude-sonnet-5-5 · Claude CLI · partly confirmed"
        );
    }

    #[test]
    fn model_line_falls_back_to_the_frozen_target_without_model_calls() {
        let mut pending = message("assistant", "", None);
        assert_eq!(message_model_line(&pending), None);
        pending.target_label = Some("claude / sonnet / high".into());
        assert_eq!(
            message_model_line(&pending).as_deref(),
            Some("requested: claude / sonnet / high")
        );
    }

    #[test]
    fn message_copy_includes_user_assistant_and_error_text() {
        assert_eq!(
            copyable_chat_message_text(&message("user", "Question", None)).as_deref(),
            Some("Question")
        );
        assert_eq!(
            copyable_chat_message_text(&message("assistant", "Answer", None)).as_deref(),
            Some("Answer")
        );
        assert_eq!(
            copyable_chat_message_text(&message("assistant", "", Some("CLI failed"))).as_deref(),
            Some("CLI failed")
        );
        assert_eq!(
            copyable_chat_message_text(&message("assistant", "Partial", Some("CLI failed")))
                .as_deref(),
            Some("Partial\n\nCLI failed")
        );
        assert!(copyable_chat_message_text(&message("assistant", "  ", Some("  "))).is_none());
    }

    #[test]
    fn renders_safe_markdown_with_copy_only_diff() {
        let content = "Safe<script>alert(1)</script>\n\n```diff\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n```";
        let parts = parse_chat_content(content);
        let rendered = format!("{parts:?}");
        assert!(!format!("{:?}", parse_markdown(content)).contains("alert"));
        assert!(rendered.contains("UnifiedDiff"));
        assert!(rendered.contains("src/a.rs"));
        assert!(!rendered.to_ascii_lowercase().contains("apply"));
    }

    #[test]
    fn cli_conversations_never_render_internal_tool_activity() {
        let conversation = ikore_core::chat_service::ChatConversation {
            id: "cli-chat".into(),
            project_id: "project".into(),
            connection_id: None,
            provider_id: "claude".into(),
            model_id: "sonnet".into(),
            transport: ChatTransportKind::Cli,
            cli_backend: Some(ikore_core::terminals::CliBackend::Claude),
            model_profile: Some("high".into()),
            model_source: CliModelSelectionSource::Catalog,
            title: "CLI chat".into(),
            connection_available: true,
            created_at: "now".into(),
            updated_at: "now".into(),
        };
        assert!(!should_show_tool_activity(Some(&conversation)));
        assert!(should_show_tool_activity(None));
        assert_eq!(
            conversation_target_line(&conversation),
            "sonnet · high · Claude CLI"
        );
        assert_eq!(
            visible_api_model(Some(&conversation), "configured"),
            "configured"
        );
        let mut api_conversation = conversation;
        api_conversation.transport = ChatTransportKind::Api;
        api_conversation.model_id = "frozen-model".into();
        assert_eq!(
            visible_api_model(Some(&api_conversation), "changed-default"),
            "frozen-model"
        );
    }
}
