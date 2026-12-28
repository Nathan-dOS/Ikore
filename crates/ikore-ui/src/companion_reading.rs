//! What the two surfaces of the Companion draw the same way (`QC3`, `QC4`): what a conversation
//! is about, its messages with what each reply read, the shortcuts to answer what waits and the
//! composer. A conversation is in one surface at a time.

use gpui::{
    AnyElement, Context, IntoElement, SharedString, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};
use ikore_core::chat_service::{ChatMessage, ChatToolCall, ChatTransportKind};
use ikore_core::companion_reach::{Attachment, AttachmentKind, Evidence, EvidenceKind};
use ikore_core::persistence_service::{Need, NeedsYouItem};

use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::{Side, Surface as _};
use crate::icons::Icon;
use crate::selectable_message::SelectableMessage;
use crate::theme;
use crate::widgets::{Tooltip, icon, info_tip};

/// How much room the surface gives: the tab's column or a floating window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    Tab,
    Float,
}

impl Surface {
    fn floating(self) -> bool {
        self == Self::Float
    }
}

/// The dot of the Companion: a blend of the accent and the features' purple.
pub(crate) fn companion_dot(size: f32) -> gpui::Div {
    div()
        .flex_shrink_0()
        .size(px(size))
        .rounded_full()
        .bg(linear_gradient(
            135.0,
            linear_color_stop(theme::accent(), 0.0),
            linear_color_stop(theme::purple(), 1.0),
        ))
}

pub(crate) fn attachment_icon(kind: AttachmentKind) -> Icon {
    match kind {
        AttachmentKind::Run => Icon::Activity,
        AttachmentKind::Agent => Icon::Bot,
        AttachmentKind::Checkpoint => Icon::Flag,
        AttachmentKind::Question => Icon::CircleHelp,
        AttachmentKind::Alert => Icon::TriangleAlert,
    }
}

/// The colour of what an attachment is waiting for (`N187`): answered turns green.
fn attachment_tone(attachment: &Attachment, waiting: bool) -> gpui::Rgba {
    if attachment.resolved_at.is_some() {
        return theme::success();
    }
    match attachment.kind {
        AttachmentKind::Alert if waiting => theme::warning(),
        AttachmentKind::Checkpoint | AttachmentKind::Question if waiting => theme::needs(),
        _ => theme::border_strong(),
    }
}

/// The waiting entry behind an attachment, while it waits.
pub(crate) fn waiting_for<'a>(
    model: &'a AppModel,
    attachment: &Attachment,
) -> Option<&'a NeedsYouItem> {
    let id = attachment.need_id.as_ref()?;
    model.needs_you.waiting().find(|item| &item.id == id)
}

/// What the attachment says about itself now.
pub(crate) fn attachment_state(model: &AppModel, attachment: &Attachment) -> String {
    if let Some(at) = &attachment.resolved_at {
        return format!(
            "resolved at {} by you",
            crate::companion_hub::when_label(at, chrono::Local::now().date_naive())
        );
    }
    let project = model
        .companion
        .project_name(&attachment.project_id)
        .map(str::to_owned)
        .unwrap_or_default();
    let now = match waiting_for(model, attachment) {
        Some(item) => {
            let mut parts = vec![crate::needs_you::words::title(item)];
            // When it goes on by itself (`I50`).
            if let Need::Quota(quota) = &item.need
                && !quota.gave_up
                && let Some(time) = quota.until.as_deref().and_then(crate::time::clock_label)
            {
                parts.push(format!("back at {time}"));
            }
            if item.held.files > 0 {
                parts.push(format!(
                    "holds {}",
                    plural(item.held.files, "file", "files")
                ));
            }
            parts.join(" \u{b7} ")
        }
        None => "waits for nothing from you".into(),
    };
    if project.is_empty() {
        now
    } else {
        format!("{now} \u{b7} {project}")
    }
}

pub(crate) fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The card of what the conversation is about, with its way there.
fn attachment_card(
    model: &AppModel,
    attachment: &Attachment,
    surface: Surface,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let waiting = waiting_for(model, attachment).is_some();
    let tone = attachment_tone(attachment, waiting);
    let floating = surface.floating();
    let need = attachment.need_id.clone().filter(|_| waiting);
    let subject = attachment.subject_id.clone();
    let project = attachment.project_id.clone();
    let kind = attachment.kind;
    let id = format!("companion-attachment:{subject}:{}", kind.as_str());
    let selector = id.clone();
    let card = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(if floating { px(14.0) } else { px(12.0) })
        .py(if floating { px(8.0) } else { px(9.0) })
        .when(!floating, |card| card.bg(theme::surface()))
        .child(
            div()
                .flex_shrink_0()
                .size(px(if floating { 24.0 } else { 28.0 }))
                .rounded(px(8.0))
                .card_corners()
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(attachment_icon(kind), px(14.0), theme::text_muted())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(theme::strong())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(attachment.label.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(attachment_state(model, attachment)),
                ),
        )
        .when(!floating, |card| {
            card.child(way_button(
                format!("{id}:go"),
                Icon::Activity,
                "Open the execution",
                cx,
                move |model, window, cx| {
                    if let Some(need) = &need {
                        model.go_to_need(need, window, cx);
                    } else {
                        model.open_companion_evidence(
                            EvidenceKind::Pulsation,
                            project.clone(),
                            subject.clone(),
                            cx,
                        );
                    }
                },
            ))
        });
    let card = if floating {
        // The floating window is a sheet: no box inside it.
        let marked = tone != theme::border_strong();
        card.relative().divider(Side::Bottom).when(marked, |band| {
            band.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(tone),
            )
        })
    } else if tone == theme::border_strong() {
        card.rounded(px(10.0))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
    } else {
        crate::widgets::edged(tone, card)
    };
    card.debug_selector(move || selector.clone())
        .into_any_element()
}

fn way_button(
    id: String,
    glyph: Icon,
    tip: &'static str,
    cx: &mut Context<AppModel>,
    click: impl Fn(&mut AppModel, &mut gpui::Window, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    crate::widgets::small_icon_button(id, glyph, tip, true, cx, click)
}

fn evidence_icon(kind: EvidenceKind) -> Icon {
    match kind {
        EvidenceKind::Logs => AppView::Logs.icon(),
        EvidenceKind::Pulsation => AppView::Pulsations.icon(),
        EvidenceKind::File => Icon::FileText,
        EvidenceKind::Pipeline => Icon::Workflow,
    }
}

/// One place a reply was read from, as a chip that goes there.
pub(crate) fn evidence_chip(
    id: SharedString,
    evidence: &Evidence,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (kind, project, subject) = (
        evidence.kind,
        evidence.project_id.clone(),
        evidence.subject_id.clone(),
    );
    let selector = id.clone();
    let tip = SharedString::from(evidence.label.clone());
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .group("evidence")
        .tab_index(0)
        .h(px(24.0))
        .max_w_full()
        .px(px(9.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .text_color(theme::text())
        .cursor_pointer()
        .hover(|style| {
            style
                .border_color(theme::accent())
                .text_color(theme::accent())
        })
        .focus_visible(|style| style.border_color(theme::accent()))
        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into())
        .on_click(cx.listener(move |model, _, _, cx| {
            model.open_companion_evidence(kind, project.clone(), subject.clone(), cx);
        }))
        .child(icon(evidence_icon(kind), px(12.0), theme::text_muted()))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(evidence.label.clone()),
        )
        .into_any_element()
}

/// The layers of reading a reply shows before its text (`R104`).
pub(crate) fn reading_layer(tool: &ChatToolCall) -> &'static str {
    match tool.tool_name.as_str() {
        "list_runs" => "Reading the summaries",
        "inspect_run" => "Reading the timeline of an execution",
        "read_run_output" | "read_agent_output" | "search_agent_outputs" => "Reading an output",
        "read_run_changes" => "Reading what changed",
        "read_agent_setup" => "Reading how an agent is set up",
        "read_app_state" | "list_pending_decisions" | "read_pending_decision" => {
            "Checking queues and quota"
        }
        "search_pulsations" | "read_pulsation" => "Searching the history",
        "sky_search" | "sky_read_star" => "Reading the Sky",
        "list_repository_tree" | "search_repository" | "read_repository_file" => {
            "Reading the repository"
        }
        _ => "Looking up",
    }
}

/// "read 2 runs and the repository" for the line under a reply.
fn read_summary(evidence: &[Evidence], attached: bool) -> Option<String> {
    let mut runs = std::collections::BTreeSet::new();
    let mut files = 0usize;
    for item in evidence {
        match item.kind {
            EvidenceKind::Logs | EvidenceKind::Pulsation => {
                runs.insert(item.subject_id.as_str());
            }
            EvidenceKind::File => files += 1,
            EvidenceKind::Pipeline => {}
        }
    }
    let mut parts = Vec::new();
    if attached {
        parts.push("the attachment".to_owned());
    }
    if !runs.is_empty() {
        parts.push(plural(runs.len(), "run", "runs"));
    }
    if files > 0 {
        parts.push(plural(files, "file", "files"));
    }
    // `the attachment, 1 run and 2 files`.
    let last = parts.pop()?;
    Some(if parts.is_empty() {
        format!("read {last}")
    } else {
        format!("read {} and {last}", parts.join(", "))
    })
}

fn message_time(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// The small actions of a message, shown on hover: copy and branch.
fn message_actions(message: &ChatMessage, cx: &mut Context<AppModel>) -> gpui::Div {
    let id = message.id.clone();
    let text = crate::chat_view::copyable_chat_message_text(message);
    let settled = !matches!(message.status.as_str(), "pending" | "streaming");
    let conversation = message.conversation_id.clone();
    let branch_id = message.id.clone();
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .when(crate::appearance::profiles::active().is_v4(), |row| {
            row.opacity(0.0)
                .group_hover("companion-message", |row| row.opacity(1.0))
        })
        .when_some(text, |row, text| {
            row.child(
                crate::chat_view::compact_icon_action(
                    SharedString::from(format!("chat-copy-message:{id}")),
                    Icon::Copy,
                    "Copy message",
                    theme::text_subtle(),
                    true,
                    cx,
                    move |_, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                    },
                )
                .reveal_action("companion-message"),
            )
        })
        .when(settled, |row| {
            row.child(
                crate::chat_view::compact_icon_action(
                    SharedString::from(format!("chat-branch:{branch_id}")),
                    Icon::GitBranch,
                    "Branch from here: a new conversation with the history up to this message",
                    theme::text_subtle(),
                    true,
                    cx,
                    move |model, cx| {
                        model.fork_chat_conversation(conversation.clone(), branch_id.clone(), cx)
                    },
                )
                .reveal_action("companion-message"),
            )
        })
}

fn message_body(message: &ChatMessage, cx: &mut Context<AppModel>) -> gpui::Div {
    let model = cx.entity().downgrade();
    let content = message.content.clone();
    let id = message.id.clone();
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .when(content.is_empty(), |body| {
            body.child(div().text_color(theme::text_muted()).child(
                if matches!(message.status.as_str(), "pending" | "streaming") {
                    "The Companion is replying\u{2026}"
                } else {
                    "No content."
                },
            ))
        })
        .when(!content.is_empty(), |body| {
            // Every block ends with a gap for the next one; the last has none after it.
            body.child(div().min_w_0().mb(gpui::rems(-0.75)).child(
                SelectableMessage::new(format!("chat-text:{id}"), content).on_copy_diff(
                    move |diff, cx| {
                        let _ = model.update(cx, |model, cx| model.copy_chat_diff(diff, cx));
                    },
                ),
            ))
        })
        .when_some(message.error_message.clone(), |body, error| {
            body.child(
                div()
                    .mt_1()
                    .text_color(theme::danger())
                    .child(SelectableMessage::new(format!("chat-error:{id}"), error)),
            )
        })
}

/// A message of the developer: a bubble at the right.
fn developer_message(
    message: &ChatMessage,
    surface: Surface,
    glow: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = message.id.clone();
    let time = message_time(&message.created_at);
    let edge = theme::mix(theme::accent(), theme::bg(), 0.3);
    div()
        .debug_selector(move || format!("chat-message:{id}"))
        .group("companion-message")
        .w_full()
        .flex()
        .flex_col()
        .items_end()
        .child(
            // Copy and branch wait beside the bubble: under it they kept a line of their own.
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .child(message_actions(message, cx).flex_shrink_0())
                .child(
                    div()
                        .max_w(gpui::relative(if surface.floating() { 0.86 } else { 0.78 }))
                        .min_w_0()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(12.0))
                        .card_corners()
                        .rounded_br(px(4.0))
                        .bg(theme::accent_soft())
                        .border_1()
                        .border_color(if glow { theme::accent() } else { edge })
                        .frame()
                        .text_size(px(if surface.floating() { 12.8 } else { 13.2 }))
                        .line_height(px(if surface.floating() { 19.0 } else { 20.0 }))
                        .child(message_body(message, cx)),
                ),
        )
        .child(
            div()
                .mt(px(3.0))
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(theme::text_subtle())
                .child(time),
        )
        .into_any_element()
}

/// A reply of the Companion: the text, what it cites, its shortcuts and what served it.
fn companion_message(
    model: &AppModel,
    message: &ChatMessage,
    // What the reply cites, and whether it also read what is attached.
    (evidence, attached): (&[Evidence], bool),
    canvas_card: Option<AnyElement>,
    surface: Surface,
    glow: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = message.id.clone();
    let replying = matches!(message.status.as_str(), "pending" | "streaming");
    let tools = replying.then(|| {
        model
            .chat
            .read(cx)
            .tool_calls_by_conversation
            .get(&message.conversation_id)
            .into_iter()
            .flatten()
            .filter(|tool| tool.assistant_message_id == message.id)
            .map(reading_layer)
            .collect::<Vec<_>>()
    });
    let model_line = crate::chat_view::message_model_line(message);
    let read = (!replying)
        .then(|| read_summary(evidence, attached))
        .flatten();
    let model_selector = format!("chat-message-model:{id}");
    let meta = [model_line.clone(), read]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let no_meta = meta.is_empty();
    let mut layers = tools.unwrap_or_default();
    layers.dedup();
    div()
        .debug_selector({
            let id = id.clone();
            move || format!("chat-message:{id}")
        })
        .group("companion-message")
        .relative()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .children(layers.into_iter().enumerate().map(|(index, layer)| {
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .py(px(2.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(crate::animated_icon::status_glyph(
                    SharedString::from(format!("reading:{id}:{index}")),
                    crate::animated_icon::StatusGlyph::Loading,
                    px(13.0),
                    theme::text_subtle(),
                ))
                .child(layer)
        }))
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(if surface.floating() { 13.0 } else { 13.4 }))
                .line_height(px(if surface.floating() { 20.0 } else { 21.7 }))
                .when(glow, |text| {
                    text.rounded(px(8.0))
                        .row_corners()
                        .bg(theme::accent_soft())
                        .px(px(4.0))
                })
                .child(message_body(message, cx)),
        )
        .when(!evidence.is_empty() && !replying, |block| {
            block.child(div().mt(px(9.0)).flex().flex_wrap().gap(px(6.0)).children(
                evidence.iter().enumerate().map(|(index, item)| {
                    evidence_chip(
                        SharedString::from(format!("evidence:{}:{index}", message.id)),
                        item,
                        cx,
                    )
                }),
            ))
        })
        .when_some(canvas_card, |block, card| block.child(card))
        .when(!meta.is_empty(), |block| {
            block.child(
                div()
                    .mt(px(7.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .children(meta.into_iter().enumerate().flat_map(|(index, part)| {
                        let selector =
                            (index == 0 && model_line.is_some()).then(|| model_selector.clone());
                        let separator = (index > 0)
                            .then(|| div().opacity(0.6).child("\u{b7}").into_any_element());
                        let text = match selector {
                            Some(selector) => div()
                                .debug_selector(move || selector.clone())
                                .child(part)
                                .into_any_element(),
                            None => div().child(part).into_any_element(),
                        };
                        separator.into_iter().chain([text])
                    })),
            )
        })
        // Copy and branch come at the end of the last line, the one of the model, so they never
        // cover what is being read. A reply that says neither keeps a line for them.
        .when(no_meta && !replying, |block| block.pb(px(26.0)))
        .child(
            message_actions(message, cx)
                .absolute()
                .bottom(px(-4.0))
                .right_0()
                .rounded(px(7.0))
                .row_corners()
                .when(crate::appearance::profiles::active().is_v4(), |row| {
                    row.bg(theme::surface_raised())
                })
                .when(!crate::appearance::profiles::active().is_v4(), |row| {
                    row.group_hover("companion-message", |row| row.bg(theme::surface_raised()))
                }),
        )
        .into_any_element()
}

/// The messages of a conversation, oldest first, with "Show earlier" above them.
pub(crate) fn messages(
    model: &AppModel,
    conversation_id: &str,
    surface: Surface,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let (messages, hidden) = {
        let chat = model.chat.read(cx);
        let (messages, hidden) = chat.rendered_messages_for(conversation_id);
        (messages.to_vec(), hidden)
    };
    let attached = model
        .companion
        .summary(conversation_id)
        .is_some_and(|summary| !summary.attachments.is_empty());
    let evidence = model.companion.evidence.get(conversation_id);
    let glow = model
        .companion
        .highlight
        .as_ref()
        .filter(|(_, at)| at.elapsed() < std::time::Duration::from_millis(1_600))
        .map(|(id, _)| id.clone());
    let mut out = Vec::with_capacity(messages.len() + 1);
    if hidden > 0 {
        let id = conversation_id.to_owned();
        out.push(
            div()
                .flex()
                .justify_center()
                .child(crate::chat_view::action(
                    "chat-show-earlier",
                    "Show earlier messages",
                    true,
                    cx,
                    move |model, cx| {
                        let id = id.clone();
                        model.chat.update(cx, |chat, _| {
                            chat.history_expanded = Some(id.into());
                        });
                        cx.notify();
                    },
                ))
                .into_any_element(),
        );
    }
    for (index, message) in messages.iter().enumerate() {
        let lit = glow.as_deref() == Some(message.id.as_str());
        out.push(if message.role == "assistant" {
            let cited = evidence
                .and_then(|evidence| evidence.get(&message.id))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let canvas_card = (surface == Surface::Tab && message.status == "completed")
                .then(|| {
                    crate::canvas_authoring_ui::render_canvas_authoring_card(model, &message.id, cx)
                })
                .flatten();
            companion_message(
                model,
                message,
                (cited, attached && index == 1),
                canvas_card,
                surface,
                lit,
                cx,
            )
        } else {
            developer_message(message, surface, lit, cx)
        });
    }
    out
}

/// The attachment cards a conversation opens with.
pub(crate) fn attachments(
    model: &AppModel,
    conversation_id: &str,
    surface: Surface,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let attachments = model
        .companion
        .summary(conversation_id)
        .map(|summary| summary.attachments.clone())
        .unwrap_or_default();
    attachments
        .iter()
        .map(|attachment| attachment_card(model, attachment, surface, cx))
        .collect()
}

/// The buttons of what still waits, as the same commands of the original card (`N129`).
pub(crate) fn shortcuts(
    model: &AppModel,
    conversation_id: &str,
    surface: Surface,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let attachments = model
        .companion
        .summary(conversation_id)
        .map(|summary| summary.attachments.clone())
        .unwrap_or_default();
    attachments
        .iter()
        .filter_map(|attachment| match &attachment.resolved_at {
            Some(at) => attachment.need_id.as_ref().map(|_| resolved(at, surface)),
            None => {
                let item = waiting_for(model, attachment)?.clone();
                Some(crate::needs_you::card::shortcut(
                    model,
                    &item,
                    surface.floating(),
                    cx,
                ))
            }
        })
        .collect()
}

fn resolved(at: &str, surface: Surface) -> AnyElement {
    let card = div()
        .px(px(12.0))
        .py(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .text_color(theme::success())
        .child(icon(Icon::Check, px(13.0), theme::success()))
        .child(format!("Resolved at {} by you", message_time(at)));
    if surface.floating() {
        crate::sheet::entry(theme::success(), card.mx(px(-12.0)).px(px(14.0))).into_any_element()
    } else {
        crate::widgets::edged(theme::success(), card.bg(theme::surface())).into_any_element()
    }
}

/// Two questions to start with, chosen by what is attached (`R108`).
pub(crate) fn suggestions(
    model: &AppModel,
    conversation_id: &str,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let summary = model.companion.summary(conversation_id)?;
    let attachment = summary.attachments.first()?;
    let asked: [&str; 2] = match waiting_for(model, attachment).map(|item| &item.need) {
        Some(Need::Question { .. }) => [
            "What changes if I answer now?",
            "What did it do before asking?",
        ],
        Some(Need::Quota(_)) => [
            "What did it finish before stopping?",
            "Who else waits for this quota?",
        ],
        Some(Need::LoopExhausted { .. }) => ["Why did it fail?", "What did it try in each round?"],
        _ => ["What changed, in short?", "Is anything in it risky?"],
    };
    let id = conversation_id.to_owned();
    Some(
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .children(asked.into_iter().enumerate().map(|(index, question)| {
                let id = id.clone();
                crate::sheet::row(
                    format!("companion-suggestion:{index}"),
                    crate::sheet::Node::Choice,
                    (index == 0, index + 1 == asked.len()),
                    false,
                )
                .tab_index(0)
                .rounded(px(9.0))
                .control_corners()
                .focus_visible(|row| row.bg(theme::surface_hover()))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .on_click(cx.listener(move |model, _, _, cx| {
                    model
                        .chat
                        .update(cx, |chat, _| chat.acknowledge_disclosure_for(&id));
                    model.send_chat_message_to(id.clone(), question.to_owned(), cx);
                }))
                .child(div().flex_1().min_w_0().truncate().child(question))
            }))
            .into_any_element(),
    )
}

/// The line under the field: the model and its route, what the Companion reads, and that it only
/// reads. With the quota over it turns amber and says who answers (`QC8`).
pub(crate) fn reach_line(
    model: &AppModel,
    conversation_id: &str,
    target: AnyElement,
    surface: Surface,
    cx: &mut Context<AppModel>,
) -> gpui::Div {
    let (read, out) = model.companion.reach_counts();
    let exhausted = model.companion_reserve_note(conversation_id, cx);
    let amber = exhausted.is_some();
    let reserved = model.companion.settings.fallback.is_some();
    let projects = if read == 0 && out == 0 {
        "reads this project".to_owned()
    } else {
        let mut text = format!("reads {}", plural(read, "project", "projects"));
        if out > 0 {
            text.push_str(&format!(" \u{b7} {out} out"));
        }
        text
    };
    let names = model
        .companion
        .projects
        .iter()
        .map(|project| {
            if project.excluded {
                format!("{}: not read", project.name)
            } else {
                format!("{}: read", project.name)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let tip = if names.is_empty() {
        "The Companion reads the projects you keep in Scope and never writes anything.".to_owned()
    } else {
        format!("{names}. It reads them and never writes anything.")
    };
    // Three pieces with air between them, and no mark in the air: in a narrow column the last one
    // moves down whole and leaves nothing hanging behind.
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(12.0))
        .gap_y(px(1.0))
        .min_w_0()
        .text_size(px(11.5))
        .text_color(theme::text_muted())
        .when_some(exhausted, |line, note| {
            line.child(
                div()
                    .debug_selector(|| "companion-reserve".into())
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(theme::words(theme::amber()))
                    .child(icon(Icon::TriangleAlert, px(12.0), theme::amber()))
                    .child(note)
                    .child(info_tip(
                        "companion-reserve-info",
                        // Without a reserve, say how to have one (`I50`).
                        if reserved {
                            "Its account is over the quota limit, so the reserve chosen in Settings answers meanwhile."
                        } else {
                            "Its account is over the quota limit. Choose a reserve in Settings, Companion, and it answers meanwhile."
                        },
                    )),
            )
        })
        .when(!amber || !surface.floating(), |line| line.child(target))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(4.0))
                .whitespace_nowrap()
                .child(projects)
                .child(info_tip(format!("companion-reach:{conversation_id}"), tip))
                .child(
                    div()
                        .text_color(theme::text_subtle())
                        .child("\u{b7} read-only"),
                ),
        )
}

/// The first time a conversation sends what it reads to a provider, the developer agrees.
pub(crate) fn disclosure(
    model: &AppModel,
    conversation_id: &str,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let chat = model.chat.read(cx);
    if model.companion.settings.disclosed
        || chat.disclosure_accepted_for(conversation_id)
        || !chat.messages_for(conversation_id).is_empty()
    {
        return None;
    }
    let cli = chat
        .record(conversation_id)
        .is_some_and(|record| record.transport == ChatTransportKind::Cli);
    let id = conversation_id.to_owned();
    Some(
        div()
            .debug_selector(|| "companion-disclosure".into())
            .mb(px(8.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(9.0)).card_corners()
            .border_1()
            .border_color(theme::warning()).frame()
            .bg(theme::warning_soft())
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(12.0))
            .child(div().flex_1().min_w_0().child(if cli {
                "What the Companion reads, history of executions included, goes to the provider this CLI uses."
            } else {
                "What the Companion reads, history of executions included, goes to this connection's API."
            }))
            .child(crate::widgets::small_btn(
                "chat-acknowledge-disclosure",
                "I understand",
                crate::widgets::ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| {
                    model
                        .chat
                        .update(cx, |chat, _| chat.acknowledge_disclosure_for(&id));
                    model.accept_companion_disclosure(cx);
                    cx.notify();
                },
            ))
            .into_any_element(),
    )
}

/// The square button that sends, or stops the reply.
pub(crate) fn send_button(
    id: String,
    streaming: bool,
    enabled: bool,
    size: f32,
    cx: &mut Context<AppModel>,
    click: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = id.clone();
    let tip = if streaming { "Stop the reply" } else { "Send" };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .size(px(size))
        .rounded(px(9.0))
        .control_corners()
        .flex()
        .items_center()
        .justify_center()
        .tab_index(0)
        .bg(if streaming {
            theme::surface_raised()
        } else {
            theme::accent()
        })
        .border_1()
        .border_color(if streaming {
            theme::border_strong()
        } else {
            gpui::transparent_black().into()
        })
        .opacity(if enabled { 1.0 } else { 0.45 })
        .focus_visible(|style| style.border_color(theme::text()))
        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip)).into())
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .on_click(cx.listener(move |model, _, _, cx| {
                    click(model, cx);
                    cx.stop_propagation();
                }))
        })
        .child(if streaming {
            icon(Icon::Square, px(14.0), theme::text())
        } else {
            icon(Icon::Send, px(15.0), theme::on_accent())
        })
        .into_any_element()
}
