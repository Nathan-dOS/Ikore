//! The list of the Companion's conversations of every project (`QC2`, `R103`): pinned, today,
//! yesterday, this week, earlier and the folded archive, with what each is about, the projects it
//! read, its time and its state. Actions show on hover.

use crate::appearance::geometry::{Side, Surface};
use chrono::Local;
use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, IntoElement, SharedString, StyledText, div,
    list, prelude::*, px,
};
use ikore_core::chat_service::{ConversationMark, match_ranges};
use ikore_core::companion_reach::{AttachmentKind, ConversationSummary, MessageMatch};

use crate::app_model::AppModel;
use crate::companion_hub::{AttachmentFilter, ListGroup, ListRow, when_label};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn};

pub(crate) const LIST_WIDTH: f32 = 296.0;

fn kind_label(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Run => "run",
        AttachmentKind::Agent => "agent",
        AttachmentKind::Checkpoint => "checkpoint",
        AttachmentKind::Question => "question",
        AttachmentKind::Alert => "alert",
    }
}

/// The column: its header with the filters, then the rows.
pub(crate) fn column(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let live = model
        .companion
        .conversations
        .iter()
        .filter(|conversation| !conversation.archived)
        .count();
    let busy = model.chat.read(cx).busy;
    let filter = model.companion.filter;
    let project = model
        .companion
        .project_filter
        .as_deref()
        .and_then(|id| model.companion.project_name(id))
        .map(str::to_owned);
    div()
        .id("companion-list")
        .debug_selector(|| "companion-list".into())
        .w(px(LIST_WIDTH))
        .flex_shrink_0()
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .divider(Side::Right)
        .bg(theme::surface())
        .child(
            div()
                .flex_shrink_0()
                // A definite width: the chips wrap the same way while the height is measured.
                .w(px(LIST_WIDTH - 1.0))
                .pt(px(10.0))
                .pr(px(10.0))
                .pb(px(8.0))
                .pl(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .divider(Side::Bottom)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_x(px(4.0))
                        .gap_y(px(6.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(theme::strong())
                                        .child("Conversations"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_subtle())
                                        .child(live.to_string()),
                                )
                                .child(info_tip(
                                    "companion-list-info",
                                    "Conversations of every project, the newest first. A blue dot is a new reply, a pulsing ring a reply on the way, a purple mark a conversation in the floating chat.",
                                )),
                        )
                        .child(
                            crate::companion_panel::with_icon(
                                small_btn(
                                    "chat-new-conversation",
                                    if busy { "Please wait\u{2026}" } else { "New conversation" },
                                    ButtonVariant::Secondary,
                                    !busy,
                                    cx,
                                    |model, _, cx| model.new_companion_conversation(cx),
                                ),
                                Icon::Plus,
                            )
                            // The widest letters of the looks leave the title and this on one line.
                            .when(!crate::appearance::profiles::active().is_v4(), |button| {
                                button.button_space(5.0, 0.0).gap(px(4.0))
                            })
                            .flex_shrink_0(),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(
                            AttachmentFilter::ALL_FILTERS
                                .into_iter()
                                .map(|option| filter_chip(option, option == filter, cx)),
                        ),
                )
                .when_some(project, |header, name| {
                    header.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.5))
                            .text_color(theme::text_muted())
                            .child(icon(Icon::Repo, px(12.0), theme::text_subtle()))
                            .child(format!("Only {name} \u{b7} Esc shows every project")),
                    )
                }),
        )
        .child(
            // A GPUI list keeps no margin at its sides: what holds it does.
            div().flex_1().min_h_0().flex().flex_col().px(px(6.0)).child(
                list(
                    model.companion.list.clone(),
                    cx.processor(|model: &mut AppModel, index: usize, _, cx| row(model, index, cx)),
                )
                .flex_1()
                .min_h_0()
                .pb(px(12.0)),
            ),
        )
        .into_any_element()
}

fn filter_chip(filter: AttachmentFilter, on: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let glyph = match filter {
        AttachmentFilter::Run => Some(Icon::Activity),
        AttachmentFilter::Agent => Some(Icon::Bot),
        AttachmentFilter::Checkpoint => Some(Icon::Flag),
        AttachmentFilter::Alert => Some(Icon::TriangleAlert),
        AttachmentFilter::All | AttachmentFilter::None => None,
    };
    let selector = format!("companion-filter:{}", filter.label());
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .h(px(22.0))
        .px(px(8.0))
        .rounded(px(11.0))
        .border_1()
        .border_color(if on {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .when(on, |chip| chip.bg(theme::accent_soft()))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(11.5))
        .text_color(if on {
            theme::accent()
        } else {
            theme::text_muted()
        })
        .cursor_pointer()
        .hover(|chip| chip.bg(theme::surface_hover()))
        .focus_visible(|chip| chip.border_color(theme::accent()))
        .control_space(8., 0., theme::accent())
        .on_click(cx.listener(move |model, _, _, cx| model.set_companion_filter(filter, cx)))
        .when_some(glyph, |chip, glyph| {
            chip.child(icon(
                glyph,
                px(11.0),
                if on {
                    theme::accent()
                } else {
                    theme::text_subtle()
                },
            ))
        })
        .child(filter.label())
        .into_any_element()
}

fn row(model: &mut AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(row) = model.companion.rows.get(index).cloned() else {
        return div().into_any_element();
    };
    match row {
        ListRow::Group { group, count } => group_header(model, group, count, cx),
        ListRow::Conversation(id) => match model.companion.summary(&id) {
            Some(summary) => conversation_row(model, &summary.clone(), cx),
            None => div().into_any_element(),
        },
        ListRow::Match(index) => match model
            .companion
            .matches
            .as_ref()
            .and_then(|matches| matches.get(index))
        {
            Some(found) => match_row(model, &found.clone(), cx),
            None => div().into_any_element(),
        },
        ListRow::Empty(text) => div()
            .px(px(9.0))
            .py(px(16.0))
            .text_size(px(12.5))
            .line_height(px(19.0))
            .text_color(theme::text_muted())
            // The column beside says that it is loading; the list does not say there is none.
            .child(
                if model.chat.read(cx).loading && model.companion.conversations.is_empty() {
                    ""
                } else {
                    text
                },
            )
            .into_any_element(),
    }
}

fn group_header(
    model: &AppModel,
    group: ListGroup,
    count: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let fold = group == ListGroup::Archived;
    let open = model.companion.show_archived;
    div()
        .id(if fold {
            "chat-archived-toggle"
        } else {
            group.label()
        })
        .when(fold, |header| {
            header.debug_selector(|| "chat-archived-toggle".into())
        })
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(9.0))
        .pt(px(12.0))
        .pb(px(4.0))
        .rounded(px(6.0))
        .row_corners()
        .text_size(px(11.5))
        .line_height(px(16.0))
        .text_color(theme::text_subtle())
        .when(fold, |header| {
            header
                .tab_index(0)
                .cursor_pointer()
                .hover(|header| {
                    header
                        .text_color(theme::text_muted())
                        .bg(theme::surface_hover())
                })
                .focus_row(theme::surface_hover())
                .on_click(cx.listener(|model, _, _, cx| model.toggle_companion_archive(cx)))
                .child(icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    px(11.0),
                    theme::text_subtle(),
                ))
        })
        .child(group.label())
        .child(div().flex_1())
        .child(count.to_string())
        .into_any_element()
}

/// The mark of a row: a reply on the way, a new reply, or a conversation in the floating chat.
fn state_dot(
    model: &AppModel,
    summary: &ConversationSummary,
    cx: &Context<AppModel>,
) -> Option<AnyElement> {
    let replying = summary.replying || model.chat.read(cx).is_streaming(&summary.id);
    if replying {
        return Some(
            div()
                .debug_selector({
                    let id = summary.id.clone();
                    move || format!("companion-replying:{id}")
                })
                .flex_shrink_0()
                .size(px(8.0))
                .rounded_full()
                .bg(theme::running())
                .into_any_element(),
        );
    }
    if summary.unread {
        return Some(
            div()
                .debug_selector({
                    let id = summary.id.clone();
                    move || format!("companion-unread:{id}")
                })
                .flex_shrink_0()
                .size(px(8.0))
                .rounded_full()
                .bg(theme::accent())
                .into_any_element(),
        );
    }
    model.floating(&summary.id).then(|| {
        div()
            .debug_selector({
                let id = summary.id.clone();
                move || format!("companion-floating:{id}")
            })
            .flex_shrink_0()
            .child(icon(Icon::Maximize, px(11.0), theme::purple()))
            .into_any_element()
    })
}

fn project_tag(name: &str) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .rounded(px(4.0))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::border())
        .text_size(px(10.5))
        .line_height(px(15.0))
        .text_color(theme::text_muted())
        .child(name.to_owned())
}

fn conversation_row(
    model: &AppModel,
    summary: &ConversationSummary,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = summary.id.clone();
    let selected = model.companion.selected.as_deref() == Some(id.as_str());
    let today = Local::now().date_naive();
    // The same ground as the chosen run of the projects, which reads in both themes.
    let surface = if selected {
        theme::accent_soft()
    } else {
        theme::surface()
    };
    let attachment = summary.attachments.first().map(|attachment| {
        let name = attachment
            .label
            .split(" \u{b7} ")
            .next()
            .unwrap_or_default()
            .to_owned();
        (
            crate::companion_reading::attachment_icon(attachment.kind),
            format!("{name} \u{b7} {}", kind_label(attachment.kind)),
        )
    });
    let tags = summary
        .read_projects
        .iter()
        .take(2)
        .cloned()
        .collect::<Vec<_>>();
    let more = summary.read_projects.len().saturating_sub(2);
    let dot = state_dot(model, summary, cx);
    let selector = format!("chat-conversation:{id}");
    let title_selector = format!("chat-title:{id}");
    let open = id.clone();
    let group = SharedString::from(format!("companion-row:{id}"));
    let pinned = summary.pinned;
    let archived = summary.archived;
    div()
        .py(px(1.0))
        .child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .relative()
                .w_full()
                .pl(px(9.0))
                .pr(px(8.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .row_corners()
                .tab_index(0)
                .cursor_pointer()
                .when(selected, |row| row.bg(surface))
                .when(!selected, |row| {
                    row.hover(|row| row.bg(theme::surface_hover()))
                })
                .focus_row(theme::surface_hover())
                .when(
                    archived && crate::appearance::profiles::active().is_v4(),
                    |row| row.opacity(0.72),
                )
                .when(
                    archived && !crate::appearance::profiles::active().is_v4(),
                    |row| {
                        row.border_1()
                            .border_dashed()
                            .border_color(theme::border_strong())
                            .pl(px(8.0))
                            .pr(px(7.0))
                            .py(px(6.0))
                            .when(!selected, |row| row.bg(theme::bg()))
                    },
                )
                .on_click(cx.listener(move |model, _, _, cx| {
                    if model.floating(&open) {
                        model.bring_companion_to_tab(open.clone(), cx);
                    } else {
                        model.show_companion_conversation(open.clone(), cx);
                    }
                }))
                .when(selected, |row| row.child(open_mark()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .children(dot)
                        .child(
                            div()
                                .debug_selector(move || title_selector.clone())
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.8))
                                .line_height(px(18.0))
                                .child(crate::fading_title::FadingTitle::new(
                                    summary.title.clone(),
                                    surface,
                                )),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(when_label(&summary.updated_at, today)),
                        ),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .child(match attachment {
                            Some((glyph, label)) => div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_color(theme::words(theme::warning()))
                                .child(icon(glyph, px(11.0), theme::warning()))
                                .child(div().min_w_0().truncate().child(label)),
                            None => div()
                                .flex_shrink_0()
                                .text_color(theme::text_subtle())
                                .child("no attachment"),
                        })
                        .children(tags.iter().map(|name| project_tag(name)))
                        .when(more > 0, |row| row.child(project_tag(&format!("+{more}")))),
                )
                .child(row_actions(
                    &id,
                    group,
                    pinned,
                    archived,
                    model.floating(&id),
                    cx,
                )),
        )
        .into_any_element()
}

/// Pin, take with me and archive, over the row's end while the pointer is on it.
fn row_actions(
    id: &str,
    group: SharedString,
    pinned: bool,
    archived: bool,
    floating: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (pin_id, take_id, archive_id) = (id.to_owned(), id.to_owned(), id.to_owned());
    div()
        .absolute()
        .right(px(5.0))
        .top(px(4.0))
        .p(px(1.0))
        .rounded(px(6.0))
        .control_corners()
        .flex()
        .gap(px(1.0))
        .when(crate::appearance::profiles::active().is_v4(), |actions| {
            actions
                .bg(theme::surface_hover())
                .opacity(0.0)
                .group_hover(group.clone(), |s| s.opacity(1.0))
        })
        .when(!crate::appearance::profiles::active().is_v4(), |actions| {
            actions.group_hover(group.clone(), |s| s.bg(theme::surface_hover()))
        })
        .child(
            crate::chat_view::compact_icon_action(
                SharedString::from(format!("chat-pin:{pin_id}")),
                Icon::Pin,
                if pinned {
                    "Unpin conversation"
                } else {
                    "Pin conversation to the top"
                },
                if pinned {
                    theme::accent()
                } else {
                    theme::text_muted()
                },
                true,
                cx,
                move |model, cx| {
                    model.mark_companion(pin_id.clone(), ConversationMark::Pinned, !pinned, cx)
                },
            )
            .reveal_action(group.clone()),
        )
        .when(!floating, |actions| {
            actions.child(
                crate::chat_view::compact_icon_action(
                    SharedString::from(format!("companion-take:{take_id}")),
                    Icon::Maximize,
                    "Take with me",
                    theme::text_muted(),
                    true,
                    cx,
                    move |model, cx| model.take_companion_with_me(take_id.clone(), cx),
                )
                .reveal_action(group.clone()),
            )
        })
        .child(
            crate::chat_view::compact_icon_action(
                SharedString::from(format!("chat-archive:{archive_id}")),
                Icon::Archive,
                if archived {
                    "Restore conversation from the archive"
                } else {
                    "Archive conversation"
                },
                theme::text_muted(),
                true,
                cx,
                move |model, cx| {
                    model.mark_companion(
                        archive_id.clone(),
                        ConversationMark::Archived,
                        !archived,
                        cx,
                    )
                },
            )
            .reveal_action(group.clone()),
        )
        .into_any_element()
}

/// `text` with what the search found in it marked.
pub(crate) fn marked(text: &str, query: &str) -> StyledText {
    let mark = HighlightStyle {
        color: Some(theme::accent().into()),
        background_color: Some(theme::accent_soft().into()),
        font_weight: Some(theme::strong()),
        ..HighlightStyle::default()
    };
    StyledText::new(text.to_owned()).with_highlights(
        match_ranges(text, query)
            .into_iter()
            .map(|range| (range, mark)),
    )
}

/// The mark at the left of the open conversation.
fn open_mark() -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .top(px(9.0))
        .bottom(px(9.0))
        .w(px(2.5))
        .rounded_r(px(2.0))
        .bg(theme::accent())
}

/// A message a search found, with the words around it.
fn match_row(model: &AppModel, found: &MessageMatch, cx: &mut Context<AppModel>) -> AnyElement {
    let query = model.companion.query.as_str();
    // The open conversation keeps its mark; the ground stays plain, since the words found have it.
    let open = model.companion.selected.as_deref() == Some(found.conversation_id.as_str());
    let selector = format!("chat-search-result:{}", found.conversation_id);
    let conversation = found.conversation_id.clone();
    let message = found.message_id.clone();
    let today = Local::now().date_naive();
    div()
        .py(px(1.0))
        .child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .row_corners()
                .cursor_pointer()
                .relative()
                .when(open, |row| {
                    row.bg(theme::surface_raised()).child(open_mark())
                })
                .hover(|row| row.bg(theme::surface_hover()))
                .focus_row(theme::surface_hover())
                .on_click(cx.listener(move |model, _, _, cx| {
                    let index = model.companion.matches.as_ref().and_then(|matches| {
                        matches.iter().position(|item| {
                            item.conversation_id == conversation && item.message_id == message
                        })
                    });
                    if let Some(index) = index {
                        model.open_companion_match(index, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .line_height(px(18.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.8))
                                .font_weight(FontWeight::MEDIUM)
                                .child(marked(&found.title, query)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(when_label(&found.updated_at, today)),
                        ),
                )
                .when_some(found.excerpt.clone(), |row, excerpt| {
                    row.child(
                        div()
                            .mt(px(3.0))
                            .text_size(px(11.5))
                            .line_height(px(17.0))
                            .text_color(theme::text_muted())
                            .line_clamp(2)
                            .child(marked(&excerpt, query)),
                    )
                })
                .child(
                    div()
                        .mt(px(3.0))
                        .flex()
                        .child(project_tag(&found.project_name)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod appearance_tests {
    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};
    use gpui::{Entity, Render, TestAppContext, Window};

    struct ListPane(Entity<AppModel>);

    impl Render for ListPane {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0
                .update(cx, |m, cx| div().h(px(600.0)).child(column(m, cx)))
        }
    }

    #[gpui::test]
    fn appearance_new_conversation_button_stays_inside_column_in_all_profiles(
        cx: &mut TestAppContext,
    ) {
        let _guard = ThemeTestGuard::new();
        let (pane, visual) = cx.add_window_view(|_, cx| {
            let model = cx.new(|cx| {
                let mut m = AppModel::new_for_test(cx);
                crate::companion_demo::seed(&mut m, 0, cx);
                m
            });
            ListPane(model)
        });
        for profile in &PROFILES {
            profiles::set_active(Look {
                profile,
                mode: ThemeMode::Light,
            });
            pane.update(visual, |_, cx| cx.notify());
            visual.run_until_parked();
            let col = visual.debug_bounds("companion-list").unwrap();
            let btn = visual.debug_bounds("chat-new-conversation").unwrap();
            assert!(
                btn.right() <= col.right() - px(8.0),
                "{}: chat-new-conversation overflows companion-list ({btn:?} vs {col:?})",
                profile.id()
            );
        }
    }
}
