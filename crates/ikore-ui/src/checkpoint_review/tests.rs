use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_core::mediated_writes::{Author, ExecutionFile};

use super::lines::{Body, GUARD_LINES, excerpt, line_of_note, rows};
use super::*;
use crate::app_model::AppView;
use crate::needs_you::demo::{BIG, items};

fn agent() -> Author {
    Author::Agent {
        id: "code".into(),
        name: "Cobre".into(),
        version: "v3".into(),
    }
}

fn change(before: &str, after: &str, authors: Vec<Author>) -> FileDiff {
    FileDiff::new(ExecutionFile {
        path: "src/a.rs".into(),
        before: Some(before.into()),
        after: Some(after.into()),
        authors: Some(authors),
    })
}

fn note(start: u32, end: u32, excerpt: &str, sent: bool) -> CheckpointNoteView {
    CheckpointNoteView {
        id: format!("{start}-{end}-{sent}"),
        agent_version: "v3".into(),
        path: "src/a.rs".into(),
        line_start: start,
        line_end: end,
        excerpt: excerpt.into(),
        comment: "Why?".into(),
        sent,
        batch_id: None,
    }
}

/// Each line has the number of its file and its last author; a row of the same author names
/// them once (`N122`, `I42`).
#[test]
fn lines_say_who_wrote_them_last() {
    let file = change(
        "one\ntwo\nthree\n",
        "one\n2\nmine\n3\n",
        vec![Author::Before, agent(), Author::Developer, agent()],
    );
    let shown: Vec<(Side, u32, &str, &Author, bool)> = file
        .lines()
        .iter()
        .filter_map(|line| match line {
            Line::Code {
                side,
                number,
                text,
                author,
                names,
            } => Some((
                *side,
                *number,
                text.as_str(),
                &file.authors[*author],
                *names,
            )),
            Line::Gap(_) => None,
        })
        .collect();
    assert_eq!(
        shown,
        [
            (Side::Context, 1, "one", &Author::Before, true),
            (Side::Removed, 2, "two", &Author::Before, false),
            (Side::Removed, 3, "three", &Author::Before, false),
            (Side::Added, 2, "2", &agent(), true),
            (Side::Added, 3, "mine", &Author::Developer, true),
            (Side::Added, 4, "3", &agent(), true),
        ]
    );
    assert_eq!((file.added, file.removed), (3, 2));
}

/// A huge change is not worked out until the developer asks (`OV11`).
#[test]
fn a_huge_change_waits_for_the_developer() {
    let long: String = (0..=GUARD_LINES).map(|n| format!("line {n}\n")).collect();
    let mut file = change("", &long, vec![agent(); GUARD_LINES + 1]);
    assert_eq!(file.body, Body::Guarded(Some(GUARD_LINES + 1)));
    assert!(file.lines().is_empty());
    file.open();
    assert_eq!(file.lines().len(), GUARD_LINES + 1);
    // Beyond what a comparison takes, its size is not known either.
    let enormous: String = (0..9_000).map(|n| format!("line {n}\n")).collect();
    assert_eq!(change("", &enormous, Vec::new()).body, Body::Guarded(None));
}

/// A note stands under its line; one already sent whose line changed is history.
#[test]
fn a_note_stands_under_its_line_while_the_line_is_there() {
    let file = change(
        "a\nb\nc\n",
        "a\nB\nc\n",
        vec![Author::Before, agent(), Author::Before],
    );
    let unsent = note(2, 2, "B", false);
    let sent = note(2, 2, "B", true);
    let gone = note(2, 2, "the old text", true);
    assert!(line_of_note(&file, &unsent).is_some());
    assert!(line_of_note(&file, &sent).is_some());
    assert!(line_of_note(&file, &gone).is_none());
    let drawn = rows(&file, &[unsent, gone], None, None);
    assert_eq!(
        drawn,
        [
            Row::Line(0),
            Row::Line(1),
            Row::Line(2),
            Row::Note(0),
            Row::Line(3)
        ]
    );
    let target = Target {
        path: "src/a.rs".into(),
        start: 1,
        end: 2,
    };
    assert_eq!(excerpt(&file, &target), "a\nB");
}

fn screen(cx: &mut TestAppContext) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = crate::layout_tests::fixture(cx);
        crate::visual_qa::seed_offline_shell_fixture(&mut model, cx);
        model.select_view(AppView::Agents, cx);
        model
    });
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    visual.run_until_parked();
    (model, visual)
}

fn press(visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    visual.run_until_parked();
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), gpui::Modifiers::default());
    visual.run_until_parked();
}

/// GPUI keeps the names of what left the screen: the state says whether the page is up.
fn gone(model: &Entity<AppModel>, visual: &VisualTestContext) -> bool {
    model.read_with(visual, |m, _| m.checkpoint_review.is_none())
}

fn read<T>(
    model: &Entity<AppModel>,
    visual: &VisualTestContext,
    of: impl FnOnce(&CheckpointReview) -> T,
) -> T {
    model.read_with(visual, |m, _| of(m.checkpoint_review.as_ref().unwrap()))
}

/// Journey 1: a checkpoint of another project is reviewed over this one, and `Esc` finds the
/// zoom, the selection and the panel exactly where they were (`N163`, `UF8`).
#[gpui::test]
fn a_visit_comes_back_to_the_exact_place(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| {
        m.open_pipeline_in_v4("implementation".into(), Some("exec-43".into()), cx);
        m.pipelines_v4.finish_flight();
    });
    visual.run_until_parked();
    model.update(visual, |m, cx| {
        m.zoom_pipelines_canvas(1.3, None, cx);
        m.pipelines_v4.stage.camera.x += 37.0;
    });
    visual.run_until_parked();
    let place = |visual: &VisualTestContext| {
        model.read_with(visual, |m, cx| {
            (
                m.active_view(),
                m.open_project_id(cx),
                m.pipelines_v4.zoom.clone(),
                m.pipelines_v4.stage.camera,
                m.work_panel.tab,
                m.projects_sidebar.open,
            )
        })
    };
    let before = place(visual);
    press(visual, "ctrl-j enter");
    assert!(!model.read_with(visual, |m, _| m.needs_you.open));
    assert!(visual.debug_bounds("checkpoint-review").is_some());
    assert!(
        visual.debug_bounds("review-visiting").is_some(),
        "the page says it is another project"
    );
    assert_eq!(place(visual), before, "nothing under the page moved");
    press(visual, "escape");
    assert!(gone(&model, visual));
    assert_eq!(place(visual), before);
    visual.update(|window, cx| {
        assert!(window.focused(cx).is_some(), "the keyboard went back");
    });
}

/// Journey 4: notes by keyboard on the lines, edited and taken back, and one batch for all.
#[gpui::test]
fn notes_are_left_by_keyboard_and_go_in_one_batch(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    assert_eq!(read(&model, visual, CheckpointReview::unsent), 1);
    press(visual, "down down n");
    assert!(visual.debug_bounds("review-note-draft").is_some());
    // `n` and the arrows are text while a note is written.
    visual.simulate_input("not now");
    press(visual, "enter");
    assert_eq!(read(&model, visual, CheckpointReview::unsent), 2);
    read(&model, visual, |review| {
        let note = review.notes.last().unwrap();
        assert_eq!((note.line_start, note.line_end), (2, 2));
        assert_eq!(note.excerpt, "use crate::session::Store;");
        assert_eq!(note.comment, "not now");
    });
    // The same line opens the note it has; a range takes several lines.
    press(visual, "n");
    assert!(read(&model, visual, |review| {
        review
            .draft
            .as_ref()
            .is_some_and(|draft| draft.note.is_some())
    }));
    press(visual, "escape");
    press(visual, "down shift-down shift-down n");
    read(&model, visual, |review| {
        let target = &review.draft.as_ref().unwrap().target;
        assert!(target.end > target.start, "{target:?}");
    });
    press(visual, "escape");
    // A note that was sent and is edited has to be sent again.
    model.update(visual, |m, cx| {
        let review = m.checkpoint_review.as_mut().unwrap();
        let id = review.notes[0].id.clone();
        review.notes[0].sent = true;
        m.edit_review_note(&id, cx);
        let input = m
            .checkpoint_review
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .input
            .clone();
        input.update(cx, |input, cx| input.set_value("From the settings.", cx));
        m.save_review_note(cx);
        let review = m.checkpoint_review.as_ref().unwrap();
        assert!(!review.notes[0].sent);
        assert_eq!(review.notes[0].comment, "From the settings.");
    });
    visual.run_until_parked();
    click(visual, "review-adjust");
    assert!(gone(&model, visual));
    assert!(model.read_with(visual, |m, _| m.needs_you.item(BIG).is_none()));
}

/// Approving with notes nobody received asks first, on the safe answer; so does stopping.
#[gpui::test]
fn approving_over_notes_and_stopping_ask_first(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    for button in ["review-approve", "review-stop"] {
        click(visual, button);
        assert!(visual.debug_bounds("review-confirm").is_some(), "{button}");
        visual.update(|window, cx| {
            let review = model.read(cx).checkpoint_review.as_ref().unwrap();
            assert!(review.safe_focus.is_focused(window));
        });
        press(visual, "enter");
        assert!(
            read(&model, visual, |review| review.asking.is_none()),
            "{button}"
        );
    }
    click(visual, "review-approve");
    click(visual, "review-confirm-yes");
    assert!(gone(&model, visual));
}

/// The presentation of the Visualizer joins below and moves nothing: the diff, the scroll and
/// the note being written stay (`I58`).
#[gpui::test]
fn the_presentation_joins_without_moving_the_page(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    let mut list = items();
    let mut waiting = list.clone();
    if let Need::Review { checkpoint, .. } = &mut waiting[0].need {
        checkpoint.agent_tree = None;
        checkpoint.visualizer_state = "running".into();
    }
    model.update(visual, |m, cx| {
        m.needs_you.seed(waiting);
        m.open_need_review(BIG, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("review-writing").is_some());
    assert!(
        visual.debug_bounds("review-approve").is_some(),
        "it can be answered before the presentation"
    );
    press(visual, "down n");
    visual.simulate_input("half a note");
    visual.run_until_parked();
    let spots = |visual: &mut VisualTestContext| {
        [
            "review-file:0",
            "review-line:0",
            "review-note-draft",
            "review-bar",
        ]
        .map(|selector| visual.debug_bounds(selector).unwrap())
    };
    let before = spots(visual);
    model.update(visual, |m, cx| {
        m.take_needs(std::mem::take(&mut list), Vec::new(), true, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("tree-written:review-agent").is_some());
    assert_eq!(spots(visual), before);
    read(&model, visual, |review| {
        assert!(review.draft.is_some() && review.cursor.is_some());
    });
}

/// Someone else answers while the page is open: it can be read, not answered twice (`N117`).
#[gpui::test]
fn a_review_answered_somewhere_else_closes_its_answers(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    model.update(visual, |m, cx| {
        let rest = items().into_iter().skip(1).collect();
        m.take_needs(rest, Vec::new(), true, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("review-closed").is_some());
    assert!(!read(&model, visual, CheckpointReview::can_answer));
    press(visual, "down n");
    assert!(read(&model, visual, |review| review.draft.is_none()));
    click(visual, "review-close");
    assert!(gone(&model, visual));
}

/// A large file keeps its place until it is asked for, and then opens.
#[gpui::test]
fn a_large_file_opens_when_asked(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    let long: String = (0..4_000).map(|n| format!("line {n}\n")).collect();
    model.update(visual, |m, cx| {
        let review = m.checkpoint_review.as_mut().unwrap();
        review.files[1] = change("", &long, vec![agent(); 4_000]);
        m.select_review_file(1, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("review-guard").is_some());
    click(visual, "review-guard-open");
    assert_eq!(read(&model, visual, |review| review.rows.len()), 4_000);
    // Only what is on screen is drawn.
    assert!(visual.debug_bounds("review-line:3999").is_none());
}

/// Going to another screen by hand takes the page away: it never covers a place it is not about.
#[gpui::test]
fn navigating_leaves_the_review(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    press(visual, "ctrl-6");
    model.read_with(visual, |m, _| {
        assert_eq!(m.active_view(), AppView::Logs);
        assert!(m.checkpoint_review.is_none());
    });
}

fn general(model: &Entity<AppModel>, visual: &VisualTestContext) -> String {
    model.read_with(visual, |m, cx| {
        let review = m.checkpoint_review.as_ref().unwrap();
        review.general.read(cx).value().to_owned()
    })
}

/// Closing the page, going to another review or to another file loses nothing that was written.
#[gpui::test]
fn the_page_keeps_what_was_written_on_it(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    let set = |visual: &mut VisualTestContext, text: &str| {
        model.update(visual, |m, cx| {
            let input = m.checkpoint_review.as_ref().unwrap().general.clone();
            input.update(cx, |input, cx| input.set_value(text, cx));
        });
        visual.run_until_parked();
    };
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    set(visual, "Good direction");
    // A note still open is kept when another file is opened.
    press(visual, "down n");
    visual.simulate_input("half a note");
    visual.run_until_parked();
    model.update(visual, |m, cx| m.select_review_file(2, cx));
    visual.run_until_parked();
    read(&model, visual, |review| {
        assert!(review.draft.is_none());
        assert_eq!(review.notes.last().unwrap().comment, "half a note");
    });
    // The edited result comes back too.
    click(visual, "review-edit");
    model.update(visual, |m, cx| {
        let input = m
            .checkpoint_review
            .as_ref()
            .unwrap()
            .result
            .clone()
            .unwrap();
        input.update(cx, |input, cx| input.set_value("My version", cx));
    });
    visual.run_until_parked();
    press(visual, "escape");
    assert!(read(&model, visual, |review| review.result.is_none()));
    model.update(visual, |m, cx| {
        m.open_need_review(crate::needs_you::demo::SMALL, cx);
    });
    visual.run_until_parked();
    assert_eq!(general(&model, visual), "");
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    assert_eq!(general(&model, visual), "Good direction");
    click(visual, "review-edit");
    model.read_with(visual, |m, cx| {
        let result = m
            .checkpoint_review
            .as_ref()
            .unwrap()
            .result
            .clone()
            .unwrap();
        assert_eq!(result.read(cx).value(), "My version");
    });
}

/// A general note is something the agent would never get: approving asks about it too.
#[gpui::test]
fn approving_over_a_general_note_asks_first(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| {
        m.open_need_review(BIG, cx);
        let review = m.checkpoint_review.as_mut().unwrap();
        review.notes.clear();
        let input = review.general.clone();
        input.update(cx, |input, cx| input.set_value("Wait", cx));
    });
    visual.run_until_parked();
    click(visual, "review-approve");
    assert_eq!(
        read(&model, visual, |review| review.asking),
        Some(ReviewAsk::ApproveWithNotes)
    );
}

/// An unsent note emptied by keyboard is taken back.
#[gpui::test]
fn an_emptied_note_is_taken_back(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    press(visual, "down n");
    visual.simulate_input("x");
    press(visual, "enter n");
    assert_eq!(read(&model, visual, CheckpointReview::unsent), 2);
    press(visual, "backspace enter");
    assert_eq!(read(&model, visual, CheckpointReview::unsent), 1);
}

/// It only looked answered: when the checkpoint is back on the list, the page answers again.
#[gpui::test]
fn a_review_that_comes_back_can_be_answered(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx);
    model.update(visual, |m, cx| {
        m.open_need_review(BIG, cx);
        m.take_needs(Vec::new(), Vec::new(), true, cx);
        assert!(m.checkpoint_review.as_ref().unwrap().closed.is_some());
        m.take_needs(items(), Vec::new(), true, cx);
        assert!(m.checkpoint_review.as_ref().unwrap().can_answer());
    });
}

#[gpui::test]
fn appearance_review_has_room_for_a_wrapped_title_and_the_reply(cx: &mut TestAppContext) {
    let _theme = crate::theme::ThemeTestGuard::new();
    let _motion = crate::motion::MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(true));
    let (model, visual) = screen(cx);
    visual.simulate_resize(size(px(1280.), px(800.)));
    press(visual, "ctrl-j enter");
    for profile in &crate::appearance::profiles::PROFILES {
        for mode in [
            crate::theme::ThemeMode::Dark,
            crate::theme::ThemeMode::Light,
        ] {
            let look = crate::appearance::profiles::Look { profile, mode };
            visual.update(|_, cx| crate::appearance::service::show_for_qa(look, cx));
            model.update(visual, |_, cx| cx.notify());
            visual.run_until_parked();
            let side = visual.debug_bounds("review-side").unwrap();
            let title = visual.debug_bounds("review-title").unwrap();
            let text = visual.debug_bounds("review-summary").unwrap();
            let buttons = visual.debug_bounds("review-bar").unwrap();
            assert_eq!(side.size.width, px(316.));
            assert!(title.left() >= side.left() && title.right() <= side.right());
            assert!(
                title.size.height >= px(21.) && title.bottom() <= text.top(),
                "{title:?} {text:?}"
            );
            assert!(text.bottom() <= buttons.top() && buttons.bottom() <= px(800.));
        }
    }
    press(visual, "escape");
    assert!(gone(&model, visual));
}
