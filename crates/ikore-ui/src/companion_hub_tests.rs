use chrono::{Duration as Days, Local};
use gpui::TestAppContext;
use ikore_core::companion_dock::CompanionFrame;
use ikore_core::companion_reach::{Attachment, AttachmentKind, ConversationSummary};

use super::*;
use crate::companion_dock::{CompanionDockUi, MAX_BUBBLES};

fn days_ago(days: i64) -> String {
    (Local::now() - Days::days(days)).to_rfc3339()
}

fn attachment(kind: AttachmentKind) -> Attachment {
    Attachment {
        kind,
        subject_id: "run".into(),
        project_id: "p1".into(),
        label: "Ferro \u{b7} Implementation #31".into(),
        need_id: None,
        attached_at: days_ago(0),
        resolved_at: None,
    }
}

fn summary(id: &str, project: &str, updated_at: String) -> ConversationSummary {
    ConversationSummary {
        id: id.into(),
        project_id: project.into(),
        project_name: project.into(),
        title: id.into(),
        created_at: updated_at.clone(),
        updated_at,
        pinned: false,
        archived: false,
        attachments: Vec::new(),
        read_projects: Vec::new(),
        unread: false,
        replying: false,
        messages: 1,
    }
}

fn ids(rows: &[ListRow]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            ListRow::Group { group, count } => format!("{} {count}", group.label()),
            ListRow::Conversation(id) => id.clone(),
            ListRow::Match(index) => format!("match {index}"),
            ListRow::Empty(text) => (*text).into(),
        })
        .collect()
}

#[test]
fn the_list_groups_by_time_with_the_pinned_first_and_the_archive_folded() {
    let mut pinned = summary("pinned", "p1", days_ago(30));
    pinned.pinned = true;
    let mut archived = summary("archived", "p1", days_ago(0));
    archived.archived = true;
    let conversations = vec![
        summary("earlier", "p2", days_ago(20)),
        summary("yesterday", "p1", days_ago(1)),
        pinned,
        summary("today", "p2", days_ago(0)),
        archived,
        summary("week", "p1", days_ago(3)),
    ];
    let today = Local::now().date_naive();
    let rows = list_rows(&conversations, AttachmentFilter::All, None, false, today);
    assert_eq!(
        ids(&rows),
        [
            "Pinned 1",
            "pinned",
            "Today 1",
            "today",
            "Yesterday 1",
            "yesterday",
            "This week 1",
            "week",
            "Earlier 1",
            "earlier",
            "Archived 1",
        ]
    );
    let open = list_rows(&conversations, AttachmentFilter::All, None, true, today);
    assert_eq!(ids(&open).last().map(String::as_str), Some("archived"));
    let one_project = list_rows(
        &conversations,
        AttachmentFilter::All,
        Some("p2"),
        false,
        today,
    );
    assert_eq!(
        ids(&one_project),
        ["Today 1", "today", "Earlier 1", "earlier"]
    );
}

#[test]
fn the_filters_follow_what_is_attached() {
    let kinds = [
        (AttachmentKind::Run, AttachmentFilter::Run),
        (AttachmentKind::Agent, AttachmentFilter::Agent),
        (AttachmentKind::Checkpoint, AttachmentFilter::Checkpoint),
        (AttachmentKind::Question, AttachmentFilter::Checkpoint),
        (AttachmentKind::Alert, AttachmentFilter::Alert),
    ];
    for (kind, filter) in kinds {
        let attached = [attachment(kind)];
        for other in AttachmentFilter::ALL_FILTERS {
            let takes = other == filter || other == AttachmentFilter::All;
            assert_eq!(other.takes(&attached), takes, "{kind:?} under {other:?}");
        }
    }
    assert!(AttachmentFilter::None.takes(&[]));
    assert!(!AttachmentFilter::Run.takes(&[]));
}

#[test]
fn the_time_of_a_row_is_the_clock_today_and_the_day_before() {
    let today = Local::now().date_naive();
    assert!(when_label(&days_ago(0), today).contains(':'));
    assert_eq!(when_label(&days_ago(1), today), "yesterday");
    assert!(!when_label(&days_ago(3), today).contains(':'));
    assert_eq!(when_label("not a date", today), "");
}

fn dock_with(ids: &[&str]) -> CompanionDockUi {
    let mut dock = CompanionDockUi::default();
    for id in ids {
        dock.open_topic(format!("chat:{id}"), Some((*id).into()), None);
    }
    dock
}

fn keys(dock: &CompanionDockUi) -> Vec<&str> {
    dock.windows.iter().map(|item| item.key.as_str()).collect()
}

#[test]
fn a_fifth_bubble_sends_the_oldest_one_that_waits_for_nothing_back_to_the_tab() {
    let mut dock = dock_with(&["a", "b", "c", "d"]);
    assert_eq!(dock.windows.len(), MAX_BUBBLES);
    // The fifth: "a" is the oldest, not shown and not replying.
    let returned = dock.open_topic("chat:e".into(), Some("e".into()), None);
    assert_eq!(returned.len(), 1);
    assert_eq!(returned[0].key, "chat:a");
    assert_eq!(keys(&dock), ["chat:b", "chat:c", "chat:d", "chat:e"]);
    assert_eq!(dock.active.as_deref(), Some("chat:e"));
    // A reply on the way keeps its bubble; the next one goes instead.
    let mut dock = dock_with(&["a", "b", "c", "d"]);
    dock.windows.push(crate::companion_dock::DockWindow {
        key: "chat:e".into(),
        conversation_id: Some("e".into()),
        decision_id: None,
        minimized: false,
    });
    let returned = dock.keep_room(&["a".into()]);
    assert_eq!(returned[0].key, "chat:b");
}

#[test]
fn a_second_window_opens_only_when_a_bubble_is_pulled_out_and_never_a_third() {
    let mut dock = dock_with(&["a", "b", "c"]);
    assert_eq!(dock.visible_windows(1440.0).len(), 1, "one window");
    let frame = CompanionFrame {
        right: 400,
        bottom: 76,
        width: 384,
        height: 460,
    };
    assert!(dock.pull_out("chat:a", frame));
    let shown = dock
        .visible_windows(1440.0)
        .iter()
        .map(|item| item.key.clone())
        .collect::<Vec<_>>();
    assert_eq!(shown, ["chat:c", "chat:a"]);
    assert!(!dock.pull_out("chat:b", frame), "two windows at most");
    // A narrow window shows only the first.
    assert_eq!(dock.visible_windows(800.0).len(), 1);
    // The shown bubble pulled out leaves another one shown.
    let mut dock = dock_with(&["a", "b"]);
    assert!(dock.pull_out("chat:b", frame));
    assert_eq!(dock.active.as_deref(), Some("chat:a"));
    dock.dock_second();
    assert_eq!(dock.active.as_deref(), Some("chat:b"));
    assert!(dock.second.is_none());
    // A lone conversation has nothing to leave behind.
    let mut dock = dock_with(&["a"]);
    assert!(!dock.pull_out("chat:a", frame));
}

#[test]
fn closing_and_minimizing_keep_the_others_and_reply_bubbles() {
    let mut dock = dock_with(&["a", "b", "c"]);
    dock.minimize("chat:c");
    assert!(dock.collapsed);
    assert!(dock.visible_windows(1440.0).is_empty());
    dock.open_topic("chat:b".into(), Some("b".into()), None);
    assert!(!dock.collapsed);
    assert_eq!(dock.active.as_deref(), Some("chat:b"));
    assert_eq!(
        keys(&dock),
        ["chat:a", "chat:b", "chat:c"],
        "a bubble keeps its place"
    );
    dock.close("chat:b");
    assert_eq!(dock.active.as_deref(), Some("chat:a"));
    dock.close("chat:a");
    dock.close("chat:c");
    assert!(!dock.open && dock.windows.is_empty());
}

#[gpui::test]
fn the_composer_of_a_conversation_is_in_one_surface_at_a_time(cx: &mut TestAppContext) {
    let (model, visual) = cx.add_window_view(|_, cx| {
        let model = crate::layout_tests::fixture(cx);
        model.chat.update(cx, |chat, _| {
            chat.project_id = Some("layout-project".into());
            chat.conversations = vec![conversation("one", "Why did Ferro stop?")];
        });
        model
    });
    visual.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    model.update(visual, |model, cx| {
        model.select_view(crate::app_model::AppView::Chat, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("chat-composer").is_some());
    assert!(visual.debug_bounds("dock-composer-one").is_none());
    model.update(visual, |model, cx| {
        model.take_companion_with_me("one".into(), cx)
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("companion-away").is_some());
    assert!(visual.debug_bounds("chat-composer").is_none());
    assert!(visual.debug_bounds("dock-composer-one").is_some());
    model.update(visual, |model, cx| {
        model.bring_companion_to_tab("one".into(), cx)
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("chat-composer").is_some());
    assert!(model.read_with(visual, |model, _| !model.floating("one")));
}

#[gpui::test]
fn a_reply_nobody_saw_marks_the_conversation_and_opening_it_clears(cx: &mut TestAppContext) {
    let model = cx.new(|cx| {
        let model = crate::layout_tests::fixture(cx);
        model.chat.update(cx, |chat, _| {
            chat.project_id = Some("layout-project".into());
            chat.conversations = vec![conversation("one", "One"), conversation("two", "Two")];
        });
        model
    });
    model.update(cx, |model, cx| {
        model.refresh_companion(cx);
        model.note_companion_reply("two", cx);
        assert!(model.companion.summary("two").unwrap().unread);
        model.show_companion_conversation("two".into(), cx);
        model.mark_companion_seen("two", cx);
        assert!(!model.companion.summary("two").unwrap().unread);
    });
}

fn conversation(id: &str, title: &str) -> ikore_core::chat_service::ChatConversation {
    use ikore_core::chat_service::{ChatConversation, ChatTransportKind};
    ChatConversation {
        id: id.into(),
        project_id: "layout-project".into(),
        connection_id: Some("fixture".into()),
        provider_id: "openai".into(),
        model_id: "fixture-model".into(),
        transport: ChatTransportKind::Api,
        cli_backend: None,
        model_profile: None,
        model_source: ikore_core::terminals::CliModelSelectionSource::Default,
        title: title.into(),
        connection_available: true,
        created_at: days_ago(0),
        updated_at: days_ago(0),
    }
}

/// The demonstration open on the Companion tab, scrolled to the end of the conversation.
fn demo_tab(
    cx: &mut TestAppContext,
    set_up: impl FnOnce(&mut AppModel, &mut gpui::Context<AppModel>),
) -> (gpui::Entity<AppModel>, &mut gpui::VisualTestContext) {
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    // Opening the tab reads the project's conversations; the demonstration goes on top.
    model.update(visual, |model, cx| model.select_view(AppView::Chat, cx));
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        crate::companion_demo::seed(model, 0, cx);
        set_up(model, cx);
        cx.notify();
    });
    visual.run_until_parked();
    let scroll = visual.debug_bounds("chat-messages-scroll").unwrap();
    visual.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-10_000.0))),
        ..Default::default()
    });
    visual.run_until_parked();
    (model, visual)
}

/// A shortcut in a conversation is the app's own button, with the same confirmation (`I49`,
/// `N45`).
#[gpui::test]
fn a_shortcut_asks_for_the_same_confirmation_as_the_card(cx: &mut TestAppContext) {
    let (model, visual) = demo_tab(cx, |_, _| {});
    assert!(
        visual
            .debug_bounds("need-act:quota:ferro:companion")
            .is_none()
    );
    let stop = visual.debug_bounds("need-act:quota:ferro:stop").unwrap();
    visual.simulate_click(stop.center(), Default::default());
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        let asking = model.needs_you.asking.as_ref().expect("Stop asks first");
        assert_eq!(asking.item, "quota:ferro");
        assert!(asking.choice.confirm.is_some());
    });
    // The question is under the card: the column goes to it.
    let scroll = visual.debug_bounds("chat-messages-scroll").unwrap();
    let card = visual
        .debug_bounds("companion-shortcut:quota:ferro")
        .unwrap();
    assert!(
        card.bottom() <= scroll.bottom(),
        "the question {card:?} is below {scroll:?}"
    );
}

/// The history of a run links to what was asked about it, and the link opens it (`N134`,
/// `I49`).
#[gpui::test]
fn a_run_links_to_what_was_asked_about_it(cx: &mut TestAppContext) {
    let (model, visual) = demo_tab(cx, |_, _| {});
    model.update(visual, |model, cx| {
        model.seed_pipelines_demo(false, cx);
        model.select_view(AppView::Agents, cx);
        model.set_context_rail_collapsed(false, cx);
        model.open_pipeline_in_v4(
            crate::pipelines_v4::IMPLEMENTATION.into(),
            Some(crate::pipelines_v4::demo::RUN.into()),
            cx,
        );
    });
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        let run = crate::pipelines_v4::run_panel::shown_run(model, cx)
            .and_then(|shown| shown.run.map(|run| run.execution_id.clone()))
            .expect("the demonstration shows a run");
        let asked = model
            .companion
            .conversations
            .iter_mut()
            .find(|item| item.id == crate::companion_demo::FIRST)
            .expect("the first conversation");
        asked.attachments[0].subject_id = run;
        cx.notify();
    });
    visual.run_until_parked();
    let link = visual
        .debug_bounds("panel-run-asked:companion-ferro")
        .expect("the run links to the conversation");
    visual.simulate_click(link.center(), Default::default());
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert!(model.floating(crate::companion_demo::FIRST));
    });
}

/// What goes to a provider is said once, and accepting it holds for every conversation
/// (`ADR-030`, `N135`).
#[gpui::test]
fn the_provider_notice_is_read_once_for_every_conversation(cx: &mut TestAppContext) {
    // The notice comes before the first message of a conversation.
    let (model, visual) = demo_tab(cx, |model, cx| {
        model.companion.settings.disclosed = false;
        model.chat.update(cx, |chat, _| {
            chat.messages_by_conversation
                .remove(crate::companion_demo::FIRST);
        });
    });
    let accept = visual.debug_bounds("chat-acknowledge-disclosure").unwrap();
    visual.simulate_click(accept.center(), Default::default());
    visual.run_until_parked();
    assert!(model.read_with(visual, |model, _| model.companion.settings.disclosed));
}

/// Without the right panel the minimized bar rests above the canvas's zoom controls.
#[gpui::test]
fn the_minimized_bar_leaves_the_zoom_of_the_canvas_in_reach(cx: &mut TestAppContext) {
    let (model, visual) = demo_tab(cx, |_, _| {});
    visual.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    model.update(visual, |model, cx| {
        model.seed_pipelines_demo(false, cx);
        model.select_view(AppView::Agents, cx);
        model.set_context_rail_collapsed(true, cx);
        model.open_pipeline_in_v4(
            crate::pipelines_v4::IMPLEMENTATION.into(),
            Some(crate::pipelines_v4::demo::RUN.into()),
            cx,
        );
        crate::companion_demo::float(model, &[crate::companion_demo::FIRST], cx);
        model.companion_dock.collapsed = true;
        cx.notify();
    });
    visual.run_until_parked();
    let bar = visual.debug_bounds("dock-launcher").expect("the bar");
    let zoom = visual.debug_bounds("pipelines-zoom-box").expect("the zoom");
    assert!(
        bar.bottom() <= zoom.top() || bar.left() >= zoom.right(),
        "{bar:?} covers {zoom:?}"
    );
}

/// A bubble pulled out into a smaller window of its own shows the end of its conversation.
#[gpui::test]
fn a_window_pulled_out_opens_at_the_end(cx: &mut TestAppContext) {
    use crate::companion_demo::{FIRST, SECOND, float, pull_out};
    let (model, visual) = demo_tab(cx, |_, _| {});
    model.update(visual, |model, cx| {
        model.select_view(AppView::Agents, cx);
        float(model, &[FIRST, SECOND], cx);
        cx.notify();
    });
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        pull_out(model, FIRST);
        cx.notify();
    });
    visual.run_until_parked();
    let field = visual
        .debug_bounds("dock-composer-companion-ferro")
        .expect("the field of the window");
    let shortcut = visual
        .debug_bounds("companion-shortcut:quota:ferro")
        .expect("the shortcut");
    assert!(
        shortcut.bottom() <= field.top(),
        "the end {shortcut:?} is below the field {field:?}"
    );
}

/// The place a reply cites opens the run in `Pulsations`, also when the list of projects no
/// longer shows it, and the conversation comes along.
#[gpui::test]
fn a_cited_run_opens_in_pulsations_however_old_it_is(cx: &mut TestAppContext) {
    let (model, visual) = demo_tab(cx, |_, _| {});
    model.update(visual, |model, cx| {
        let project = model.open_project_id(cx).unwrap();
        let listed = model.projects_sidebar.projects.iter();
        assert!(
            listed
                .flat_map(|entry| &entry.sessions)
                .all(|session| session.id != "an-old-run")
        );
        model.open_companion_evidence(EvidenceKind::Pulsation, project, "an-old-run".into(), cx);
        assert_eq!(model.active_view(), AppView::Pulsations);
        let wanted = model.pulsations_v4.wanted.as_ref();
        assert_eq!(wanted.map(|(run, _)| run.as_str()), Some("an-old-run"));
        assert!(model.companion_dock.open, "the conversation comes along");
    });
}

/// A row keeps the margin of the list at both sides, so the chosen one reads as a card.
#[gpui::test]
fn the_rows_of_the_list_keep_its_margin(cx: &mut TestAppContext) {
    let (_, visual) = demo_tab(cx, |_, _| {});
    let list = visual.debug_bounds("companion-list").unwrap();
    let selector = format!("chat-conversation:{}", crate::companion_demo::FIRST);
    let row = visual
        .debug_bounds(Box::leak(selector.into_boxed_str()))
        .unwrap();
    assert!(
        row.left() >= list.left() + gpui::px(6.0),
        "{row:?} in {list:?}"
    );
    assert!(
        row.right() <= list.right() - gpui::px(6.0),
        "{row:?} in {list:?}"
    );
}

#[test]
fn a_new_conversation_never_takes_the_list_back_to_its_top() {
    let mut hub = CompanionHub {
        conversations: (0..12)
            .map(|index| summary(&format!("old-{index}"), "p1", days_ago(20 + index)))
            .collect(),
        ..Default::default()
    };
    hub.lay_out();
    let seen = |hub: &CompanionHub| hub.rows[hub.list.logical_scroll_top().item_ix].clone();
    hub.list.scroll_to(gpui::ListOffset {
        item_ix: 7,
        offset_in_item: gpui::px(4.0),
    });
    let before = seen(&hub);
    hub.conversations
        .insert(0, summary("new", "p1", days_ago(0)));
    hub.lay_out();
    assert_eq!(seen(&hub), before);
    assert_eq!(hub.list.logical_scroll_top().offset_in_item, gpui::px(4.0));
}
