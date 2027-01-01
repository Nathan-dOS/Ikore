//! The Notes screen over the demonstration: the wall, its groups and filters, the page with Undo,
//! "Review new", the way to the Forge, the Home and the voice. The legacy layout tests of the first
//! Notes view live on here, each against the part that replaced it (`F28-C4-D07`).

use std::time::{Duration, Instant};

use gpui::{Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px, size};
use ikore_core::companion_notes::{NoteSource, NoteStatus, NoteTag};
use ikore_core::voice::{Dictation, Hotkey, RuntimeStatus, VoiceSettings, VoiceStatus};

use super::shots::Shot;
use super::{Group, NotesAction, PanelTab, Spoken, Verdict, content_lines, days_ago};
use crate::app_model::{AppModel, AppView};
use crate::motion::MotionTestGuard;

fn open(
    cx: &mut TestAppContext,
    width: f32,
    height: f32,
) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = AppModel::new_for_test(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.set_context_rail_collapsed(false, cx);
        // The dock at rest, as the screen is read.
        model.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        model.seed_notes_demo(false, cx);
        model.select_view(AppView::Notes, cx);
        model
    });
    visual.simulate_resize(size(px(width), px(height)));
    settle(&model, visual);
    (model, visual)
}

/// The columns of the wall come from the width of the frame before.
fn settle(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    for _ in 0..4 {
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
}

/// A removed secret is told in a word that fits; the words kept do not change.
#[gpui::test]
fn a_removed_secret_is_told_in_a_word(cx: &mut TestAppContext) {
    let told = super::readable;
    assert_eq!(
        told("TOKEN=<REDACTED_SECRET:KNOWN_API_TOKEN_1> and <REDACTED_SECRET:JWT_2>."),
        "TOKEN=[removed] and [removed]."
    );
    assert_eq!(told("cut <REDACTED_SECRET:KNO\u{2026}"), "cut [removed]");
    assert_eq!(told("nothing \u{e9} here"), "nothing \u{e9} here");
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| m.open_notes_shot(Shot::Capture, cx));
    settle(&model, visual);
    model.read_with(visual, |m, _| {
        let kept = m
            .notes
            .snapshot
            .notes
            .iter()
            .find(|note| note.raw_input.contains("<REDACTED_SECRET"))
            .expect("the capture");
        assert!(super::title_of(kept).contains("[removed]"));
    });
}

/// A failed reading says so, with a way to try again, instead of reading for ever.
#[gpui::test]
fn notes_that_cannot_be_read_say_so(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| m.open_notes_shot(Shot::Unread, cx));
    settle(&model, visual);
    assert!(there(visual, "notes-unread"));
    assert!(there(visual, "notes-read-again"));
    let kept = model.read_with(visual, |m, _| super::wall::rows(m, None));
    assert!(kept.contains(&super::wall::Row::Empty(super::wall::Empty::Unread)));
    // A reading that works takes its place.
    model.update(visual, |m, cx| {
        m.notes.error = None;
        m.seed_notes_demo(false, cx);
    });
    settle(&model, visual);
    let kept = model.read_with(visual, |m, _| super::wall::rows(m, None));
    assert!(
        kept.iter()
            .any(|row| matches!(row, super::wall::Row::Cards { .. }))
    );
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

fn there(visual: &mut VisualTestContext, selector: impl Into<String>) -> bool {
    visual.debug_bounds(leak(selector.into())).is_some()
}

fn click(model: &Entity<AppModel>, visual: &mut VisualTestContext, selector: impl Into<String>) {
    let selector = leak(selector.into());
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), Modifiers::default());
    settle(model, visual);
}

/// Cards hold buttons in their middle: a click on the title opens the note.
fn click_title(
    model: &Entity<AppModel>,
    visual: &mut VisualTestContext,
    selector: impl Into<String>,
) {
    let selector = leak(selector.into());
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    let title = gpui::point(place.left() + px(40.0), place.top() + px(16.0));
    visual.simulate_click(title, Modifiers::default());
    settle(model, visual);
}

fn press(model: &Entity<AppModel>, visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    settle(model, visual);
}

/// The demonstration's Scribe answers after a moment.
fn wait(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    visual.executor().advance_clock(Duration::from_secs(3));
    settle(model, visual);
}

fn reduced() -> MotionTestGuard {
    let guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    guard
}

fn read<T>(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    look: impl FnOnce(&AppModel) -> T,
) -> T {
    model.read_with(visual, |model, _| look(model))
}

fn open_note(model: &Entity<AppModel>, visual: &VisualTestContext) -> Option<String> {
    read(model, visual, |m| m.notes.open.clone())
}

#[test]
fn the_days_of_the_wall_follow_the_developers_calendar() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-25T12:00:00Z")
        .unwrap()
        .to_utc();
    let ago = |days: i64| (now - chrono::TimeDelta::days(days)).to_rfc3339();
    assert_eq!(days_ago(&ago(0), now), 0);
    assert_eq!(days_ago(&ago(1), now), 1);
    assert_eq!(days_ago(&ago(9), now), 9);
    assert_eq!(
        content_lines("### Problem\n- One\n* Two\n\n• Three"),
        ["### Problem", "One", "Two", "Three"]
    );
}

#[gpui::test]
fn the_wall_groups_every_project_by_time_and_folds_the_archived(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let groups = read(&model, visual, |m| {
        let now = m.notes.now();
        m.notes
            .snapshot
            .notes
            .iter()
            .map(|note| (note.id.clone(), Group::of(note, now)))
            .collect::<std::collections::HashMap<_, _>>()
    });
    for (id, group) in [
        ("n8", Group::Pinned),
        ("n1", Group::Today),
        ("n5", Group::Yesterday),
        ("n9", Group::ThisWeek),
        ("n13", Group::Earlier),
        ("n12", Group::Archived),
    ] {
        assert_eq!(groups[id], group, "{id}");
    }
    for id in ["n8", "n1"] {
        assert!(there(visual, format!("note-card:{id}")), "{id} on the wall");
    }
    let on_wall = |m: &AppModel| {
        m.notes
            .rows
            .iter()
            .filter_map(|row| match row {
                super::wall::Row::Cards { ids, .. } => Some(ids.clone()),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>()
    };
    let shown = read(&model, visual, on_wall);
    assert_eq!(shown.len(), 12, "all but the archived: {shown:?}");
    assert!(there(visual, "note-new:n1"), "a new note has its dot");
    // Every project is on one wall.
    let projects = read(&model, visual, |m| {
        m.notes
            .listed()
            .map(|note| note.project_id.clone())
            .collect::<std::collections::HashSet<_>>()
            .len()
    });
    assert_eq!(projects, 4);
    assert!(
        !shown.iter().any(|id| id == "n12"),
        "archived notes are folded"
    );
    model.update(visual, |m, cx| {
        m.notes_action(NotesAction::ToggleArchived, cx);
    });
    settle(&model, visual);
    model.update(visual, |m, cx| {
        m.notes.wall.scroll_to(gpui::ListOffset {
            item_ix: m.notes.rows.len() - 1,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    settle(&model, visual);
    assert!(there(visual, "note-card:n12"));
}

#[gpui::test]
fn the_filters_turn_on_and_off_at_their_chips_and_escape_clears_them(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let listed = |m: &AppModel| m.notes.listed().map(|n| n.id.clone()).collect::<Vec<_>>();
    click(&model, visual, "notes-tag-performance");
    assert_eq!(read(&model, visual, listed), ["n2", "n9"]);
    click(&model, visual, "notes-tag-performance");
    assert!(read(&model, visual, |m| m.notes.tag.is_none()));
    click(&model, visual, "notes-source-voice");
    assert!(read(&model, visual, |m| {
        m.notes.listed().all(|n| n.source_type == NoteSource::Voice)
    }));
    press(&model, visual, "escape");
    assert!(read(&model, visual, |m| !m.notes.filtering()));
    // A project from the top line filters the wall and takes the next capture.
    model.update(visual, |m, cx| {
        m.notes_action(NotesAction::SetProject(Some("proj-store".into())), cx);
    });
    settle(&model, visual);
    assert_eq!(read(&model, visual, listed), ["n5", "n10"]);
    assert_eq!(
        model.read_with(visual, |m, cx| m.capture_project(cx)),
        Some("proj-store".into())
    );
    assert!(there(visual, "notes-filter"));
    press(&model, visual, "escape");
    assert!(read(&model, visual, |m| m.notes.filter.is_none()));
}

#[gpui::test]
fn an_empty_notebook_and_no_match_say_what_to_do(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.notes.tag = Some(NoteTag::Docs);
        m.notes.source = Some(NoteSource::Voice);
        cx.notify();
    });
    settle(&model, visual);
    assert!(there(visual, "notes-no-matches"));
    press(&model, visual, "escape");
    assert!(read(&model, visual, |m| m.notes.listed().next().is_some()));
    model.update(visual, |m, cx| {
        let mut snapshot = m.notes.snapshot.clone();
        snapshot.notes.clear();
        m.take_notes(snapshot, cx);
    });
    settle(&model, visual);
    assert!(there(visual, "notes-empty"));
    assert!(there(visual, "notes-capture"), "the capture stays ready");
}

#[gpui::test]
fn the_capture_is_ready_on_entry_and_the_note_is_a_card_at_once(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| m.select_view(AppView::Home, cx));
    settle(&model, visual);
    model.update(visual, |m, cx| m.select_view(AppView::Notes, cx));
    settle(&model, visual);
    let token = "GITHUB_TOKEN=ghp_0123456789abcdefghijklmnopqrstuvwxyz";
    visual.simulate_input(&format!("the save button vanishes on light {token}"));
    press(&model, visual, "enter");
    let note = read(&model, visual, |m| {
        m.notes.snapshot.notes.first().cloned().unwrap()
    });
    assert_eq!(note.status, NoteStatus::Structuring);
    assert!(note.is_new);
    assert_eq!(note.raw_redactions, 1);
    assert!(!note.raw_input.contains("ghp_"), "the secret left first");
    assert!(there(visual, format!("note-card:{}", note.id)));
    assert_eq!(
        model.read_with(visual, |m, cx| m.notes.capture.read(cx).value().to_owned()),
        ""
    );
    assert!(model.read_with(visual, |m, _| m.current_notice().is_some()));
    wait(&model, visual);
    let ready = read(&model, visual, |m| m.notes.note(&note.id).cloned().unwrap());
    assert_eq!(ready.status, NoteStatus::Ready);
}

#[gpui::test]
fn opening_a_note_ends_its_dot_and_the_page_shows_the_words_kept(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click_title(&model, visual, "note-card:n1");
    assert_eq!(open_note(&model, visual).as_deref(), Some("n1"));
    for selector in [
        "notes-page",
        "note-title",
        "note-summary",
        "note-content",
        "note-raw-toggle",
        "note-pin",
        "note-archive",
        "note-start-feature",
        "note-delete",
        "notes-refine",
        "note-suggestions",
        "notes-panel",
        "topline-note",
    ] {
        assert!(there(visual, selector), "{selector}");
    }
    assert!(!read(&model, visual, |m| m
        .notes
        .note("n1")
        .unwrap()
        .is_new));
    assert!(!read(&model, visual, |m| m.notes.raw_open));
    click(&model, visual, "note-raw-toggle");
    assert!(there(visual, "note-raw"));
    press(&model, visual, "escape");
    assert_eq!(open_note(&model, visual), None);
}

#[gpui::test]
fn an_adjustment_lights_what_it_changed_and_undo_brings_it_back(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click_title(&model, visual, "note-card:n1");
    let before = read(&model, visual, |m| m.notes.note("n1").cloned().unwrap());
    click(&model, visual, "note-suggestion:0");
    assert!(there(visual, "note-rewriting"));
    assert!(there(visual, "note-cancel"));
    wait(&model, visual);
    let after = read(&model, visual, |m| m.notes.note("n1").cloned().unwrap());
    assert_ne!(after.content_markdown, before.content_markdown);
    assert!(read(&model, visual, |m| m.notes.changed.is_some()));
    click(&model, visual, "note-undo");
    let restored = read(&model, visual, |m| m.notes.note("n1").cloned().unwrap());
    assert_eq!(restored.summary, before.summary);
    assert_eq!(restored.content_markdown, before.content_markdown);
    assert!(there(visual, "note-undone"));
    assert!(
        read(&model, visual, |m| m.notes.history.last().unwrap().undone),
        "only once"
    );
}

#[gpui::test]
fn a_running_note_offers_cancel_holds_the_send_and_lights_the_rail(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 960.0, 640.0);
    model.update(visual, |m, cx| {
        m.open_note("n2", cx);
        m.notes
            .snapshot
            .running
            .insert("n2".into(), "turn-1".into());
        m.notes
            .refine
            .clone()
            .update(cx, |input, cx| input.set_value("Shorter", cx));
        cx.notify();
    });
    settle(&model, visual);
    assert!(model.read_with(visual, |m, cx| m.sidebar_badges(cx).notes_running) > 0);
    model.update(visual, |m, cx| m.notes_action(NotesAction::SendRefine, cx));
    assert_eq!(
        model.read_with(visual, |m, cx| m.notes.refine.read(cx).value().to_owned()),
        "Shorter",
        "nothing is sent while the Scribe works"
    );
}

#[gpui::test]
fn a_failed_note_explains_itself_and_offers_to_organize_again(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    assert!(there(visual, "note-retry:n4"), "on the card too");
    click_title(&model, visual, "note-card:n4");
    assert!(there(visual, "note-failed"));
    assert!(there(visual, "note-retry-structure"));
    assert!(read(&model, visual, |m| m
        .notes
        .note("n4")
        .unwrap()
        .summary
        .is_none()));
    click(&model, visual, "note-failure-detail");
    assert!(read(&model, visual, |m| m.notes.failure_open));
    click(&model, visual, "note-retry-structure");
    wait(&model, visual);
    assert_eq!(
        read(&model, visual, |m| m.notes.note("n4").unwrap().status),
        NoteStatus::Ready
    );
}

#[gpui::test]
fn deleting_takes_a_confirmation_and_navigation_disarms_it(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click_title(&model, visual, "note-card:n1");
    click(&model, visual, "note-delete");
    assert!(there(visual, "note-confirm-delete"));
    model.update(visual, |m, cx| m.select_view(AppView::Home, cx));
    model.update(visual, |m, cx| m.select_view(AppView::Notes, cx));
    settle(&model, visual);
    assert!(read(&model, visual, |m| m.notes.confirm_delete.is_none()));
    click(&model, visual, "note-delete");
    press(&model, visual, "escape");
    assert!(
        read(&model, visual, |m| m.notes.confirm_delete.is_none()),
        "Esc keeps the note"
    );
    assert_eq!(open_note(&model, visual).as_deref(), Some("n1"));
    click(&model, visual, "note-delete");
    click(&model, visual, "note-delete-yes");
    assert!(read(&model, visual, |m| m.notes.note("n1").is_none()));
    assert_eq!(open_note(&model, visual), None);
}

#[gpui::test]
fn the_card_actions_act_without_opening_the_note(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let card = visual.debug_bounds("note-card:n2").unwrap();
    visual.simulate_mouse_move(card.center(), None, Modifiers::default());
    settle(&model, visual);
    click(&model, visual, "note-pin:n2");
    assert!(read(&model, visual, |m| m.notes.note("n2").unwrap().pinned));
    assert_eq!(open_note(&model, visual), None);
}

#[gpui::test]
fn review_new_goes_one_at_a_time_and_late_arrivals_wait(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, "notes-review");
    assert!(there(visual, "notes-review-at:1-of-5"));
    assert_eq!(
        read(&model, visual, |m| m
            .notes
            .review
            .as_ref()
            .unwrap()
            .ids
            .clone()),
        ["n1", "n2", "n3", "n4", "n5"]
    );
    assert_eq!(
        read(&model, visual, |m| m.notes.selected.clone()),
        Some("n1".into()),
        "the panel follows the review"
    );
    // One that arrives during the review waits for the next one.
    model.update(visual, |m, cx| {
        super::demo::capture(
            m,
            "proj-store".into(),
            "just came in".into(),
            NoteSource::Voice,
            cx,
        );
    });
    settle(&model, visual);
    click(&model, visual, "notes-review-keep");
    assert!(there(visual, "notes-review-at:2-of-5"));
    click(&model, visual, "notes-review-pin");
    click(&model, visual, "notes-review-archive");
    click(&model, visual, "notes-review-delete");
    assert!(there(visual, "note-confirm-delete"));
    assert!(there(visual, "notes-review-at:4-of-5"), "asked first");
    click(&model, visual, "note-delete-yes");
    click(&model, visual, "notes-review-keep");
    assert!(there(visual, "notes-review-done"));
    let tally = read(&model, visual, |m| {
        m.notes.review.as_ref().unwrap().tally.clone()
    });
    assert_eq!(
        (tally.kept, tally.pinned, tally.archived, tally.deleted),
        (2, 1, 1, 1)
    );
    let (kept, pinned, archived, gone, new) = read(&model, visual, |m| {
        let note = |id: &str| m.notes.note(id);
        (
            !note("n1").unwrap().is_new,
            note("n2").unwrap().pinned,
            note("n3").unwrap().archived,
            note("n4").is_none(),
            m.notes.new_notes().len(),
        )
    });
    assert!(kept && pinned && archived && gone);
    assert_eq!(new, 1, "the late one is still new");
    click(&model, visual, "notes-review-back");
    assert!(read(&model, visual, |m| m.notes.review.is_none()));
}

#[gpui::test]
fn start_a_feature_opens_the_journey_with_the_note_as_the_first_words(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.seed_forge_demo(false, cx);
        m.select_view(AppView::Notes, cx);
    });
    settle(&model, visual);
    click_title(&model, visual, "note-card:n1");
    click(&model, visual, "note-start-feature");
    let (view, note, written) = model.read_with(visual, |m, cx| {
        (
            m.active_view(),
            m.forge_v4.journey.note.clone(),
            m.forge_v4
                .composer
                .as_ref()
                .map(|input| input.read(cx).value().to_owned())
                .unwrap_or_default(),
        )
    });
    assert_eq!(view, AppView::Forge);
    assert_eq!(note.as_deref(), Some("n1"));
    assert!(written.starts_with("The canvas zoom jumps"), "{written}");
    assert!(
        written.contains("- It happens with the trackpad"),
        "{written}"
    );
    assert!(!read(&model, visual, |m| m
        .notes
        .note("n1")
        .unwrap()
        .is_new));
    // A note that already became a feature offers its way there instead.
    model.update(visual, |m, cx| {
        m.select_view(AppView::Notes, cx);
        m.open_note("n10", cx);
    });
    settle(&model, visual);
    assert!(there(visual, "note-feature-box"));
    assert!(read(&model, visual, |m| {
        !crate::notes_v4::wall::can_start_feature(m, "n10")
    }));
}

/// The path of the recording in the README, from a loose idea to the Forge.
#[gpui::test]
fn a_loose_idea_is_organized_changed_and_taken_to_the_forge(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, "notes-capture");
    visual.simulate_input("a sound when a run needs me, a softer one when it ends well");
    press(&model, visual, "enter");
    let id = read(&model, visual, |m| m.notes.snapshot.notes[0].id.clone());
    let note =
        |visual: &VisualTestContext| read(&model, visual, |m| m.notes.note(&id).cloned().unwrap());
    assert_eq!(note(visual).status, NoteStatus::Structuring);
    wait(&model, visual);
    let organized = note(visual);
    assert_eq!(organized.status, NoteStatus::Ready);
    assert_eq!(
        organized.title.as_deref(),
        Some("A sound when a run needs me")
    );
    assert_eq!(organized.tags, [NoteTag::Feature, NoteTag::UiUx]);
    assert!(
        organized.raw_input.starts_with("a sound when"),
        "the words written stay"
    );
    click_title(&model, visual, format!("note-card:{id}"));
    click(&model, visual, "notes-refine");
    visual.simulate_input("only when I am in another window");
    press(&model, visual, "enter");
    wait(&model, visual);
    assert!(read(&model, visual, |m| m.notes.changed.is_some()));
    assert_eq!(
        content_lines(note(visual).content_markdown.as_deref().unwrap()),
        [
            "One sound when a run stops and waits for me.",
            "A softer one when a run ends well.",
            "Only when I am in another window.",
        ]
    );
    click(&model, visual, "note-start-feature");
    let (view, written) = model.read_with(visual, |m, cx| {
        let composer = m.forge_v4.composer.as_ref();
        (
            m.active_view(),
            composer
                .map(|input| input.read(cx).value().to_owned())
                .unwrap_or_default(),
        )
    });
    assert_eq!(view, AppView::Forge);
    assert!(
        written.starts_with("A sound when a run needs me"),
        "{written}"
    );
    assert!(
        written.ends_with("- Only when I am in another window."),
        "{written}"
    );
}

/// The screens of the demonstration are shown to people who read English.
#[gpui::test]
fn the_notes_of_the_demonstration_are_in_english(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| m.seed_notes_demo(true, cx));
    let notes = read(&model, visual, |m| m.notes.snapshot.notes.clone());
    assert!(notes.len() > 100, "the high volume too");
    for note in notes {
        let words = [
            Some(note.raw_input.clone()),
            note.title,
            note.summary,
            note.content_markdown,
        ];
        for words in words.into_iter().flatten() {
            assert!(words.is_ascii(), "{}: {words}", note.id);
        }
        if note.status == NoteStatus::Ready {
            assert_eq!(note.output_language.as_deref(), Some("en"), "{}", note.id);
        }
    }
}

#[gpui::test]
fn the_home_line_opens_the_review_and_escape_goes_back(cx: &mut TestAppContext) {
    let _motion = reduced();
    cx.update(crate::shell::register_navigation_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = AppModel::new_for_test(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.open_notes_shot(Shot::FromHome, cx);
        model.home_v4.arrived = None;
        model
    });
    // The line is under the queue: the window is tall enough to reach it.
    visual.simulate_resize(size(px(1440.0), px(1600.0)));
    settle(&model, visual);
    let line = read(&model, visual, |m| {
        m.home_v4
            .lines
            .iter()
            .find(|line| line.id.starts_with("ideas:"))
            .cloned()
            .expect("the ideas line")
    });
    assert_eq!(line.words, "5 new ideas wait for your review");
    click(&model, visual, format!("home-line:{}", line.id));
    click(&model, visual, format!("home-go:{}", line.id));
    assert_eq!(read(&model, visual, |m| m.active_view()), AppView::Notes);
    assert!(there(visual, "notes-review-layer"));
    press(&model, visual, "escape");
    assert_eq!(read(&model, visual, |m| m.active_view()), AppView::Home);
    assert!(read(&model, visual, |m| m.notes.review.is_none()));
}

fn voice(dictation: Dictation) -> VoiceStatus {
    VoiceStatus {
        runtime: RuntimeStatus {
            platform_supported: true,
            runtime_ready: true,
            model_ready: true,
        },
        runtime_version: "1.9.5".into(),
        model_name: "Whisper large-v3-turbo".into(),
        model_bytes: 1,
        setup: None,
        setup_error: None,
        settings: VoiceSettings {
            push_to_talk: true,
            hotkey: Hotkey::default(),
            ..VoiceSettings::default()
        },
        listening: true,
        hotkey_error: None,
        dictation,
    }
}

#[gpui::test]
fn the_voice_shows_in_the_status_bar_on_any_screen(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.apply_voice_status(voice(Dictation::Idle), cx);
        m.select_view(AppView::Home, cx);
    });
    settle(&model, visual);
    assert!(!there(visual, "status-voice"), "nothing was ever said");
    for dictation in [Dictation::Recording, Dictation::Transcribing] {
        model.update(visual, |m, cx| m.apply_voice_status(voice(dictation), cx));
        settle(&model, visual);
        assert!(there(visual, "status-voice"));
    }
    // A transcription in the making shows on the wall before it is stored.
    model.update(visual, |m, cx| m.select_view(AppView::Notes, cx));
    settle(&model, visual);
    assert!(there(visual, "note-card:transcribing"));
    model.update(visual, |m, cx| {
        m.apply_voice_status(
            voice(Dictation::Saved {
                project_id: crate::pipelines_v4::demo::PROJECT.into(),
                note_id: "n2".into(),
            }),
            cx,
        );
    });
    settle(&model, visual);
    assert_eq!(
        read(&model, visual, |m| m.notes.spoken.clone()),
        Some(Spoken::Organizing("n2".into()))
    );
    model.update(visual, |m, cx| {
        let before = std::collections::HashMap::from([("n2".to_owned(), "t".to_owned())]);
        m.report_finished_notes(&before, cx);
    });
    assert!(matches!(
        read(&model, visual, |m| m.notes.spoken.clone()),
        Some(Spoken::Saved(_))
    ));
    wait(&model, visual);
    assert_eq!(read(&model, visual, |m| m.notes.spoken.clone()), None);
}

#[gpui::test]
fn the_search_finds_every_field_and_opens_the_note(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.notes
            .search
            .clone()
            .update(cx, |input, cx| input.set_value("Ferro", cx));
    });
    settle(&model, visual);
    assert!(there(visual, "notes-found:0"));
    click(&model, visual, "notes-found:0");
    assert_eq!(open_note(&model, visual).as_deref(), Some("n11"));
    assert!(read(&model, visual, |m| m.notes.query.is_empty()));
}

#[gpui::test]
fn the_screen_fits_both_supported_windows(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 960.0, 640.0);
    for (width, height) in [(960.0, 640.0), (1440.0, 900.0)] {
        visual.simulate_resize(size(px(width), px(height)));
        model.update(visual, |m, cx| {
            m.notes.open = None;
            m.notes.review = None;
            cx.notify();
        });
        settle(&model, visual);
        let screen = visual.debug_bounds("notes-screen").unwrap();
        let inside = |visual: &mut VisualTestContext, selector: &'static str| {
            let bounds = visual
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector} at {width}"));
            assert!(
                bounds.left() >= screen.left() && bounds.right() <= screen.right() + px(1.0),
                "{selector} escaped at {width}: {bounds:?} in {screen:?}"
            );
        };
        inside(visual, "notes-capture");
        inside(visual, "notes-capture-save");
        inside(visual, "notes-tools");
        inside(visual, "note-card:n1");
        model.update(visual, |m, cx| m.open_note("n1", cx));
        settle(&model, visual);
        for selector in [
            "note-title",
            "note-summary",
            "note-delete",
            "notes-refine-send",
        ] {
            inside(visual, selector);
        }
        model.update(visual, |m, cx| m.start_review(cx));
        settle(&model, visual);
        inside(visual, "notes-review-head");
        inside(visual, "notes-review-card");
    }
}

#[gpui::test]
fn the_panel_shows_the_note_or_the_notebook_and_the_scribe(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    assert!(there(visual, "notes-panel"));
    click(&model, visual, "notes-tab:scribe");
    assert_eq!(
        read(&model, visual, |m| m.notes.panel_tab),
        PanelTab::Scribe
    );
    assert!(there(visual, "notes-add-agent"));
    click(&model, visual, "notes-tab:note");
    click_title(&model, visual, "note-card:n2");
    assert!(there(visual, "notes-panel-raw"));
    assert!(there(visual, "notes-view-logs"));
    assert!(there(visual, "notes-view-pipeline"));
}

#[gpui::test]
fn the_new_notes_light_the_rail_until_they_are_seen(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let badge = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, cx| m.sidebar_badges(cx).notes_running)
    };
    assert_eq!(badge(visual), 5);
    model.update(visual, |m, cx| {
        m.start_review(cx);
        for _ in 0..5 {
            m.notes_action(NotesAction::Decide(Verdict::Keep), cx);
        }
    });
    settle(&model, visual);
    assert_eq!(badge(visual), 0);
}

#[gpui::test]
fn every_capture_of_notes_draws(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    for shot in Shot::all() {
        model.update(visual, |m, cx| {
            m.notes = super::NotesUi::new(cx);
            m.open_notes_shot(shot, cx);
        });
        settle(&model, visual);
        if shot != Shot::FromHome && shot != Shot::Forge {
            assert!(there(visual, "notes-screen"), "{} draws", shot.id());
        }
    }
}

#[gpui::test]
fn notes_and_the_workspace_share_one_rule_for_the_sidebar(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.select_view(AppView::Home, cx);
        m.projects_sidebar.open = true;
        m.projects_sidebar.user_toggled = false;
    });
    for view in [AppView::Notes, AppView::Workspace, AppView::Notes] {
        model.update(visual, |m, cx| m.select_view(view, cx));
        assert!(
            !read(&model, visual, |m| m.projects_sidebar.open),
            "{view:?}"
        );
    }
    model.update(visual, |m, cx| m.select_view(AppView::Home, cx));
    assert!(
        read(&model, visual, |m| m.projects_sidebar.open),
        "as it was"
    );
}

#[gpui::test]
fn a_spoken_note_organized_before_the_reading_does_not_stay_organizing(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    model.update(visual, |m, cx| {
        m.notes.spoken = Some(Spoken::Organizing("n2".into()));
        let snapshot = m.notes.snapshot.clone();
        m.take_notes(snapshot, cx);
    });
    assert!(matches!(
        read(&model, visual, |m| m.notes.spoken.clone()),
        Some(Spoken::Saved(_))
    ));
}

#[gpui::test]
fn deleting_from_the_panel_during_a_review_counts_it_and_goes_on(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click(&model, visual, "notes-review");
    click(&model, visual, "notes-panel-delete");
    model.update(visual, |m, cx| {
        m.notes_action(NotesAction::ConfirmDelete, cx)
    });
    settle(&model, visual);
    let (at, deleted, gone) = read(&model, visual, |m| {
        let review = m.notes.review.as_ref().unwrap();
        (
            review.at,
            review.tally.deleted,
            m.notes.note("n1").is_none(),
        )
    });
    assert_eq!((at, deleted, gone), (1, 1, true));
    assert!(there(visual, "notes-review-at:2-of-5"));
}

#[gpui::test]
fn each_note_keeps_its_unsent_adjustment_and_the_box_follows_the_project(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    let written = |visual: &mut VisualTestContext| {
        model.read_with(visual, |m, cx| m.notes.refine.read(cx).value().to_owned())
    };
    model.update(visual, |m, cx| {
        m.open_note("n1", cx);
        m.notes
            .refine
            .clone()
            .update(cx, |input, cx| input.set_value("only for this one", cx));
        m.close_note(cx);
        m.open_note("n2", cx);
    });
    assert_eq!(written(visual), "");
    model.update(visual, |m, cx| {
        m.close_note(cx);
        m.open_note("n1", cx);
    });
    assert_eq!(written(visual), "only for this one");

    model.update(visual, |m, cx| {
        m.close_note(cx);
        m.filter_notes(Some("proj-store".into()), cx);
        m.filter_notes(None, cx);
    });
    let open = model.read_with(visual, |m, cx| m.open_project_id(cx));
    assert_eq!(
        model.read_with(visual, |m, cx| m.capture_project(cx)),
        open,
        "without a filter the box goes to the open project"
    );
}

#[gpui::test]
fn undo_stays_on_the_last_answered_adjustment_after_one_that_failed(cx: &mut TestAppContext) {
    let _motion = reduced();
    let (model, visual) = open(cx, 1440.0, 900.0);
    click_title(&model, visual, "note-card:n1");
    click(&model, visual, "note-suggestion:0");
    wait(&model, visual);
    model.update(visual, |m, cx| {
        let turns = m.notes.demo_history.get_mut("n1").unwrap();
        let mut failed = turns.last().unwrap().clone();
        failed.id = "n1:turn:failed".into();
        failed.status = "failed".into();
        failed.assistant_message = None;
        failed.previous = None;
        turns.push(failed);
        m.refresh_notes(cx);
    });
    settle(&model, visual);
    click(&model, visual, "note-undo");
    assert!(read(&model, visual, |m| m
        .notes
        .history
        .iter()
        .any(|turn| turn.undone)));
}

#[gpui::test]
fn a_home_of_one_project_reviews_the_new_notes_of_that_project(cx: &mut TestAppContext) {
    let _motion = reduced();
    cx.update(crate::shell::register_navigation_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = AppModel::new_for_test(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.open_notes_shot(Shot::FromHome, cx);
        model.home_v4.filter = Some("proj-docs".into());
        model
    });
    // The line is under the queue: the window is tall enough to reach it.
    visual.simulate_resize(size(px(1440.0), px(1600.0)));
    model.update(visual, |m, cx| {
        m.derive_home();
        cx.notify();
    });
    settle(&model, visual);
    let line = read(&model, visual, |m| {
        m.home_v4
            .lines
            .iter()
            .find(|line| line.id.starts_with("ideas:"))
            .cloned()
            .expect("the ideas line")
    });
    assert_eq!(line.words, "1 new idea waits for your review");
    click(&model, visual, format!("home-line:{}", line.id));
    click(&model, visual, format!("home-go:{}", line.id));
    assert_eq!(
        read(&model, visual, |m| m
            .notes
            .review
            .as_ref()
            .map(|r| r.ids.clone())),
        Some(vec!["n3".to_owned()])
    );
}

#[test]
fn the_note_is_whole_when_its_card_finishes_growing() {
    use super::page::unfold;
    use super::{CLOSES, GHOST_FADES, OPENS, Zoom};

    let stage = Bounds::new(point(px(90.0), px(80.0)), size(px(1100.0), px(800.0)));
    let card = Bounds::new(point(px(110.0), px(500.0)), size(px(283.0), px(140.0)));
    let since = Instant::now();
    let zoom = |back| Zoom {
        note: "n1".into(),
        from: card,
        since,
        back,
    };
    let near = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;

    let opening = zoom(false);
    let first = unfold(&opening, stage, since);
    assert!(near(first.place.size.width, card.size.width));
    assert_eq!(first.words, 0.0);
    // The words are all there while the card still grows, and stay to the end.
    let growing = unfold(&opening, stage, since + OPENS / 2);
    assert_eq!(growing.words, 1.0);
    assert!(growing.place.size.width < stage.size.width);
    let grown = unfold(&opening, stage, since + OPENS);
    assert!(near(grown.place.origin.x, px(0.0)) && near(grown.place.origin.y, px(0.0)));
    assert!(near(grown.place.size.width, stage.size.width) && near(grown.shift, px(0.0)));
    assert_eq!(grown.words, 1.0);
    assert!(grown.face < 0.01 && grown.outline < 0.01);

    let closing = zoom(true);
    // The words leave before the card gets small.
    let halfway = unfold(&closing, stage, since + CLOSES / 2);
    assert_eq!(halfway.words, 0.0);
    assert!(halfway.place.size.width > card.size.width);
    let folded = unfold(&closing, stage, since + CLOSES);
    assert!(near(folded.place.size.width, card.size.width));
    assert_eq!(folded.solid, 1.0);
    assert_eq!(
        unfold(&closing, stage, since + CLOSES + GHOST_FADES).solid,
        0.0
    );
}
