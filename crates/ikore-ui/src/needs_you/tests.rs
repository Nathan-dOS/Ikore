use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_core::persistence_service::{FeatureAsk, Held};

use super::demo::{BIG, LOOP, QUESTION, SMALL, architecture_items, items};
use super::words::{held_text, listed_files, title};
use super::*;
use crate::widgets::ButtonVariant;

fn screen(
    cx: &mut TestAppContext,
    list: Vec<NeedsYouItem>,
) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = crate::layout_tests::fixture(cx);
        model.needs_you.seed(list);
        // The Home has the queue itself, and no card over it (`home_v4_tests.rs`).
        model.select_view(AppView::Vault, cx);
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

/// Draws the frames the card asked for: it scrolls by what was drawn the frame before.
fn settle(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    for _ in 0..3 {
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
}

fn lit(model: &Entity<AppModel>, visual: &VisualTestContext) -> Option<String> {
    model.read_with(visual, |m, _| m.needs_you.lit.clone())
}

fn ids(model: &Entity<AppModel>, visual: &VisualTestContext) -> Vec<String> {
    model.read_with(visual, |m, _| {
        m.needs_you.waiting().map(|item| item.id.clone()).collect()
    })
}

/// Everything that can wait, in every variation the core sends.
fn every_need() -> Vec<NeedsYouItem> {
    use ikore_core::orchestration::decisions::{PendingDecision, PendingDecisionAction as A};
    let mut all = items();
    all.extend(architecture_items());
    let mut gave_up = all[3].clone();
    if let Need::Quota(quota) = &mut gave_up.need {
        quota.gave_up = true;
    }
    all.push(gave_up);
    use PendingDecisionKind as K;
    for (kind, actions) in [
        (K::ArtifactReview, vec![A::Approve, A::Reject]),
        (K::Clarification, vec![A::AnswerQuestions]),
        (K::PathConfirmation, vec![A::OpenFullReview]),
        (
            K::StageFailure,
            vec![A::RequestRevision, A::Retry, A::ContinueAnyway, A::Abort],
        ),
        (K::StageFailure, vec![A::Abort]),
        (K::ScopeRequest, vec![A::GrantScope, A::Retry, A::Abort]),
        (K::CliFallback, vec![A::OpenAgents]),
        (
            K::VerificationError,
            vec![A::RetryVerifier, A::SkipVerifier, A::Abort],
        ),
        (K::ForgeQuestions, vec![A::OpenForge]),
        (K::DescriptionReview, vec![A::OpenFullReview]),
        (K::BaseReview, vec![A::OpenReconciliation]),
        (K::Delivery, vec![A::OpenDelivery]),
    ] {
        all.push(NeedsYouItem {
            need: Need::Decision(Box::new(PendingDecision {
                id: "d".into(),
                project_id: "p".into(),
                kind,
                source_id: "s".into(),
                pulsation_id: None,
                checkpoint_id: Some("c".into()),
                feature_id: None,
                input_revision: None,
                state_version: 1,
                stage: Some("CODE".into()),
                title: "Export the report".into(),
                description: "Why it waits.".into(),
                actions,
                question_set: None,
                forge_questions: None,
            })),
            ..all[0].clone()
        });
    }
    for reason in ["budget", "publication_conflict"] {
        all.push(NeedsYouItem {
            run: None,
            need: Need::CreationStopped {
                creation_id: "c".into(),
                feature_id: "f".into(),
                title: "Offline mode".into(),
                reason: reason.into(),
            },
            ..all[0].clone()
        });
    }
    all.push(NeedsYouItem {
        run: None,
        need: Need::Feature {
            ask: FeatureAsk::SavePatterns,
            feature_id: "f".into(),
            title: "Login".into(),
            subject: "c".into(),
        },
        ..all[0].clone()
    });
    all
}

/// `Enter` never stops, drops or skips anything, whatever waits (`UF7`, `N166`), and everything
/// that does asks first.
#[test]
fn enter_never_takes_something_that_cannot_be_taken_back() {
    let harmful = |act: &Act| {
        matches!(
            act,
            Act::Stop
                | Act::Verifier { retry: false }
                | Act::Card(CardAnswer::ChangeRule)
                | Act::Stage(
                    ikore_core::persistence_service::StageFailureDecision::Abort
                        | ikore_core::persistence_service::StageFailureDecision::ContinueAnyway
                )
        )
    };
    for item in every_need() {
        let choices = choices(&item);
        assert!(!choices.is_empty(), "{}: nothing to answer", title(&item));
        if let Some(enter) = enter_choice(&choices) {
            assert!(!harmful(&enter.act), "{}: Enter is {enter:?}", title(&item));
        }
        for choice in &choices {
            assert_eq!(
                harmful(&choice.act),
                choice.confirm.is_some(),
                "{}: {choice:?}",
                title(&item)
            );
            // No shortcut is written on an answer (`N195`).
            assert!(!choice.label.contains(['(', ')']), "{choice:?}");
            if let Some(confirm) = &choice.confirm {
                assert_eq!(confirm.no, "Not now");
                assert!(confirm.question.contains('?'));
            }
        }
        assert!(
            choices
                .iter()
                .filter(|choice| choice.variant == ButtonVariant::Primary)
                .count()
                <= 1,
            "{}: one suggestion",
            title(&item)
        );
    }
}

#[test]
fn counts_are_written_in_the_right_number() {
    let held = |files, runs: &[u64]| {
        held_text(&Held {
            files,
            runs: runs.to_vec(),
        })
    };
    let lines = |lines| words::count(lines, "line", "lines");
    assert_eq!(
        [lines(1), lines(200), lines(4_812), lines(1_000_000)],
        ["1 line", "200 lines", "4,812 lines", "1,000,000 lines"]
    );
    assert_eq!(held(0, &[]), None);
    assert_eq!(held(1, &[]).as_deref(), Some("holds 1 file"));
    assert_eq!(
        held(3, &[45, 46]).as_deref(),
        Some("holds 3 files that #45 and #46 wait for")
    );
    assert_eq!(
        held(1, &[5]).as_deref(),
        Some("holds 1 file that #5 waits for")
    );
    for item in every_need() {
        let words = [
            Some(title(&item)),
            words::summary(&item),
            Some(words::place(&item)),
        ];
        for text in words.into_iter().flatten() {
            assert!(!text.contains("(s)"), "{text}");
        }
    }
    let Need::Review { size, .. } = &items()[0].need else {
        panic!();
    };
    let (shown, more) = listed_files(size);
    assert_eq!((shown.len(), more), (3, Some((11, 286, 105))));
}

/// The counter opens the card over the screen; `Ctrl+J` walks it, `Esc` gives it back to the
/// counter, which glows because something still waits (`N163`, `N166`).
#[gpui::test]
fn the_counter_opens_the_card_and_ctrl_j_walks_it(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    let view = model.read_with(visual, |m, _| m.active_view());
    assert_eq!(
        model.read_with(visual, |m, cx| m.total_needs_you_count(cx)),
        5
    );
    let counter = visual.debug_bounds("header-needs-you").unwrap();
    visual.simulate_click(counter.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    let card = visual.debug_bounds("needs-card").unwrap();
    assert!(card.right() <= px(1440.0) && card.top() >= counter.bottom());
    assert_eq!(lit(&model, visual).as_deref(), Some(BIG));
    press(visual, "ctrl-j");
    assert_eq!(lit(&model, visual).as_deref(), Some(SMALL));
    press(visual, "down");
    assert_eq!(lit(&model, visual).as_deref(), Some(QUESTION));
    press(visual, "up up up");
    assert_eq!(lit(&model, visual).as_deref(), Some(LOOP), "it goes round");
    press(visual, "escape");
    model.read_with(visual, |m, _| {
        assert!(!m.needs_you.open && m.needs_you.glow.is_some());
        assert_eq!(m.active_view(), view, "the screen under it never changed");
    });
    // The counter closes what it opened.
    for open in [true, false] {
        visual.simulate_click(counter.center(), gpui::Modifiers::default());
        visual.run_until_parked();
        assert_eq!(model.read_with(visual, |m, _| m.needs_you.open), open);
    }
}

/// A question is answered with its digit, or with `Enter` for the recommended one, and the next
/// thing is lit.
#[gpui::test]
fn a_question_is_answered_by_keyboard(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| m.open_needs_you(Some(QUESTION.into()), cx));
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("need-option:checkpoint:demo-ask:0")
            .is_some()
    );
    press(visual, "9");
    assert_eq!(ids(&model, visual).len(), 5, "there is no ninth option");
    press(visual, "2");
    assert!(!ids(&model, visual).contains(&QUESTION.to_owned()));
    model.read_with(visual, |m, _| {
        assert_eq!(
            m.needs_you.receipt.as_ref().map(gpui::SharedString::as_ref),
            Some("Answered “In a TOML file of each project” · ikore · Create feature #17")
        );
        assert_eq!(m.needs_you.lit.as_deref(), Some("quota:demo"));
    });
    // The recommended one, on a fresh list.
    model.update(visual, |m, cx| {
        m.needs_you.seed(items());
        m.open_needs_you(Some(QUESTION.into()), cx);
    });
    visual.run_until_parked();
    press(visual, "enter");
    assert!(model.read_with(visual, |m, _| {
        m.needs_you
            .receipt
            .as_ref()
            .map(gpui::SharedString::as_ref)
            .is_some_and(|text| text.contains("ikore.db"))
    }));
}

/// "Stop" asks, with the keyboard on the safe answer: `Enter` keeps it going (`UF7`).
#[gpui::test]
fn stopping_asks_first_and_enter_does_not_stop(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| m.open_needs_you(Some(LOOP.into()), cx));
    settle(&model, visual);
    let stop = visual
        .debug_bounds("need-act:checkpoint:demo-loop:stop")
        .unwrap();
    visual.simulate_click(stop.center(), gpui::Modifiers::default());
    settle(&model, visual);
    assert!(visual.debug_bounds("needs-confirm").is_some());
    visual.update(|window, cx| {
        assert!(model.read(cx).needs_you.safe_focus.is_focused(window));
    });
    press(visual, "enter");
    settle(&model, visual);
    assert!(model.read_with(visual, |m, _| m.needs_you.asking.is_none()));
    assert_eq!(ids(&model, visual).len(), 5, "nothing was stopped");
    // `Esc` leaves the question, not the card.
    let stop = visual
        .debug_bounds("need-act:checkpoint:demo-loop:stop")
        .unwrap();
    visual.simulate_click(stop.center(), gpui::Modifiers::default());
    settle(&model, visual);
    press(visual, "escape");
    settle(&model, visual);
    assert!(model.read_with(visual, |m, _| m.needs_you.open
        && m.needs_you.asking.is_none()));
    let stop = visual
        .debug_bounds("need-act:checkpoint:demo-loop:stop")
        .unwrap();
    visual.simulate_click(stop.center(), gpui::Modifiers::default());
    settle(&model, visual);
    let yes = visual.debug_bounds("needs-confirm-yes").unwrap();
    visual.simulate_click(yes.center(), gpui::Modifiers::default());
    settle(&model, visual);
    assert!(!ids(&model, visual).contains(&LOOP.to_owned()));
}

/// A note is written in the card; digits and arrows are text there, and an empty one goes
/// nowhere.
#[gpui::test]
fn an_adjustment_is_written_in_the_card(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| m.open_needs_you(Some(SMALL.into()), cx));
    visual.run_until_parked();
    let adjust = visual
        .debug_bounds("need-act:checkpoint:demo-small:adjust")
        .unwrap();
    visual.simulate_click(adjust.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    press(visual, "enter");
    assert_eq!(ids(&model, visual).len(), 5, "an empty note is not sent");
    visual.simulate_input("Use 2 columns");
    visual.run_until_parked();
    model.read_with(visual, |m, cx| {
        let draft = m.needs_you.draft.as_ref().unwrap();
        assert_eq!(draft.input.read(cx).value(), "Use 2 columns");
    });
    press(visual, "enter");
    assert!(!ids(&model, visual).contains(&SMALL.to_owned()));
}

/// Several wait and one is answered somewhere else: the list follows, the card says so and
/// keeps its place on what is left (`N117`, `N167`).
#[gpui::test]
fn an_answer_from_somewhere_else_takes_it_off_the_card(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| m.open_needs_you(Some(QUESTION.into()), cx));
    visual.run_until_parked();
    let write = visual
        .debug_bounds("need-act:checkpoint:demo-ask:answer")
        .unwrap();
    visual.simulate_click(write.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    model.update(visual, |m, cx| {
        let rest = items()
            .into_iter()
            .filter(|item| item.id != QUESTION)
            .collect();
        m.take_needs(rest, Vec::new(), true, cx);
    });
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert!(m.needs_you.open && m.needs_you.draft.is_none());
        assert_eq!(m.needs_you.lit.as_deref(), Some(BIG));
        assert!(
            m.needs_you
                .receipt
                .as_ref()
                .map(gpui::SharedString::as_ref)
                .unwrap()
                .starts_with("Answered somewhere else at ")
        );
    });
    // Another one goes away while a different one is lit: nothing is said about it.
    model.update(visual, |m, cx| {
        m.needs_you.receipt = None;
        let rest = items().into_iter().take(1).collect();
        m.take_needs(rest, Vec::new(), true, cx);
    });
    visual.run_until_parked();
    model.read_with(visual, |m, _| {
        assert_eq!(m.needs_you.lit.as_deref(), Some(BIG));
        assert!(m.needs_you.receipt.is_none());
    });
}

/// A wait for quota the developer accepted leaves the counter, and comes back if its hour does.
#[gpui::test]
fn an_accepted_quota_wait_leaves_the_counter(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| {
        m.open_needs_you(Some("quota:demo".into()), cx)
    });
    visual.run_until_parked();
    press(visual, "enter");
    assert!(!ids(&model, visual).contains(&"quota:demo".to_owned()));
    assert_eq!(model.read_with(visual, |m, _| m.needs_you.count()), 4);
    model.update(visual, |m, cx| {
        let again = items()
            .into_iter()
            .map(|mut item| {
                if item.id == "quota:demo" {
                    item.id = "quota:demo:later".into();
                }
                item
            })
            .collect();
        m.take_needs(again, Vec::new(), true, cx);
    });
    assert_eq!(model.read_with(visual, |m, _| m.needs_you.count()), 5);
}

/// The five cards of the architecture show and take their answers (`I97`). The decisions the
/// app saw come one at a time.
#[gpui::test]
fn the_cards_of_the_architecture_are_answered_in_the_card(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, architecture_items());
    model.update(visual, |m, cx| m.open_needs_you(None, cx));
    visual.run_until_parked();
    for id in [
        "observed:demo",
        "architecture:manual",
        "architecture:expired",
        "feature:analysis",
        "feature:plan",
    ] {
        assert!(
            visual.debug_bounds(format!("need:{id}").leak()).is_some(),
            "{id}"
        );
    }
    for (id, slug) in [
        ("observed:demo", "exceptions"),
        ("architecture:manual", "accept"),
        ("architecture:expired", "extend"),
        ("feature:analysis", "leave"),
        ("feature:plan", "leave"),
    ] {
        let before = ids(&model, visual).len();
        model.update(visual, |m, cx| {
            m.needs_you.lit = Some(id.into());
            cx.notify();
        });
        visual.run_until_parked();
        let button = visual
            .debug_bounds(format!("need-act:{id}:{slug}").leak())
            .unwrap_or_else(|| panic!("{id}:{slug}"));
        visual.simulate_click(button.center(), gpui::Modifiers::default());
        visual.run_until_parked();
        assert_eq!(ids(&model, visual).len(), before - 1, "{id}");
    }
    assert!(visual.debug_bounds("needs-nothing").is_some());
}

/// The card fits the smallest window the app opens in, and stays above 380 px.
#[gpui::test]
fn the_card_fits_a_small_window(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    visual.simulate_resize(size(px(960.0), px(640.0)));
    model.update(visual, |m, cx| m.open_needs_you(None, cx));
    visual.run_until_parked();
    let card = visual.debug_bounds("needs-card").unwrap();
    assert!(card.left() >= px(0.0) && card.right() <= px(960.0));
    assert!(card.bottom() <= px(640.0));
    assert!(card.size.width >= px(380.0));
}

fn event(kind: ActivityKind, silent: bool, at: chrono::DateTime<chrono::Utc>) -> ActivityEvent {
    ActivityEvent {
        kind,
        project_id: "p".into(),
        project_name: "loja-api".into(),
        execution_id: None,
        checkpoint_id: None,
        silent,
        text: format!("`Login` {kind:?}"),
        at: at.to_rfc3339(),
    }
}

/// What happens is heard once, by what matters most, unless it is silent, from before the
/// window opened, or turned off (`N116`, `I36`). A long wait is written, never heard.
#[gpui::test]
fn what_happens_is_heard_once_and_only_when_it_should(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, Vec::new());
    let later = chrono::Utc::now() + chrono::Duration::seconds(5);
    let past = chrono::Utc::now() - chrono::Duration::hours(1);
    let tell = |visual: &mut VisualTestContext, events: Vec<ActivityEvent>| -> Vec<AppSound> {
        model.update(visual, |m, cx| {
            m.take_needs(Vec::new(), events, false, cx);
            std::mem::take(&mut m.needs_you.played)
        })
    };
    use ActivityKind::{
        CheckpointCreated, CheckpointWaiting, ExecutionCompleted, Handoff, ScheduleStarted,
    };
    assert_eq!(
        tell(
            visual,
            vec![
                event(Handoff, false, later),
                event(ExecutionCompleted, false, later),
                event(CheckpointCreated, false, later),
            ]
        ),
        [AppSound::Checkpoint]
    );
    assert!(tell(visual, vec![event(ExecutionCompleted, true, later)]).is_empty());
    assert!(tell(visual, vec![event(ExecutionCompleted, false, past)]).is_empty());
    model.update(visual, |m, _| m.notifications.queue.mark_read());
    assert!(
        tell(
            visual,
            vec![
                event(CheckpointWaiting, false, later),
                event(ScheduleStarted, false, later),
            ]
        )
        .is_empty()
    );
    // Both came up on screen, named by their project.
    model.read_with(visual, |m, _| {
        let notice = m.notifications.queue.current().unwrap();
        assert_eq!(notice.message, "loja-api · Login CheckpointWaiting");
        assert_eq!(m.notifications.queue.unread(), 2);
    });
    model.update(visual, |m, _| m.needs_you.sounds.checkpoint = false);
    assert_eq!(
        tell(
            visual,
            vec![
                event(CheckpointCreated, false, later),
                event(ExecutionCompleted, false, later),
            ]
        ),
        [AppSound::Finished],
        "one turned off does not hide the next"
    );
    model.update(visual, |m, _| m.needs_you.sounds.enabled = false);
    assert!(tell(visual, vec![event(CheckpointCreated, false, later)]).is_empty());
}

/// The counter grows when something arrives, and the Companion stays closed (`N242`).
#[gpui::test]
fn something_new_glows_on_the_counter_and_opens_nothing(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items().into_iter().skip(1).collect());
    model.update(visual, |m, cx| {
        m.needs_you.glow = None;
        m.take_needs(items(), Vec::new(), true, cx);
        assert!(m.needs_you.glow.is_some());
        assert!(m.needs_you.is_fresh(BIG));
        assert!(!m.needs_you.open && !m.companion_dock.open);
    });
}

/// What the developer wrote survives `Ctrl+J`, a click on another entry, `Esc` and closing the
/// card, and comes back where it was written.
#[gpui::test]
fn a_text_not_sent_is_never_lost(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    let write = |visual: &mut VisualTestContext| {
        model.update(visual, |m, cx| {
            if !m.needs_you.open {
                m.open_needs_you(Some(SMALL.into()), cx);
            }
            m.light_need(SMALL, cx);
        });
        settle(&model, visual);
        let adjust = visual
            .debug_bounds("need-act:checkpoint:demo-small:adjust")
            .unwrap();
        visual.simulate_click(adjust.center(), gpui::Modifiers::default());
        settle(&model, visual);
    };
    let text = |visual: &VisualTestContext| {
        model.read_with(visual, |m, cx| {
            m.needs_you
                .draft
                .as_ref()
                .map(|draft| draft.input.read(cx).value().to_owned())
        })
    };
    write(visual);
    visual.simulate_input("Ten lines of thought");
    visual.run_until_parked();
    press(visual, "ctrl-j");
    assert_eq!(text(visual), None);
    write(visual);
    assert_eq!(text(visual).as_deref(), Some("Ten lines of thought"));
    press(visual, "escape escape");
    assert!(!model.read_with(visual, |m, _| m.needs_you.open));
    write(visual);
    assert_eq!(text(visual).as_deref(), Some("Ten lines of thought"));
    press(visual, "enter");
    assert!(!ids(&model, visual).contains(&SMALL.to_owned()));
    assert!(model.read_with(visual, |m, _| {
        m.needs_you.kept(SMALL, "adjustment").is_none()
    }));
}

/// A key held down answers one thing, not every one that takes its place.
#[gpui::test]
fn holding_enter_answers_once(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    model.update(visual, |m, cx| m.open_needs_you(Some(SMALL.into()), cx));
    visual.run_until_parked();
    let enter = |held| gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: held,
    };
    visual.simulate_event(enter(false));
    for _ in 0..5 {
        visual.simulate_event(enter(true));
    }
    visual.run_until_parked();
    assert_eq!(ids(&model, visual).len(), 4);
}

/// `Ctrl+Enter` runs the next step of a screen, never of one the card or a review covers.
#[gpui::test]
fn the_screen_under_the_card_takes_no_shortcut(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, items());
    let place = |visual: &VisualTestContext| {
        model.read_with(visual, |m, _| (m.active_view(), m.forge.new_open))
    };
    let before = place(visual);
    model.update(visual, |m, cx| m.open_needs_you(None, cx));
    visual.run_until_parked();
    press(visual, "ctrl-enter");
    assert_eq!(place(visual), before);
    model.update(visual, |m, cx| m.open_need_review(BIG, cx));
    visual.run_until_parked();
    press(visual, "ctrl-enter");
    assert_eq!(place(visual), before);
    assert!(model.read_with(visual, |m, _| m.checkpoint_review.is_some()));
}

/// The plan of a feature is answered in the Forge: a plain approval would skip its checks.
#[test]
fn a_checkpoint_of_create_feature_is_not_approved_from_the_card() {
    for index in [0, 1, 4] {
        let item = NeedsYouItem {
            creation_of: Some("feature".into()),
            ..items()[index].clone()
        };
        let choices = choices(&item);
        assert!(choices.iter().any(|choice| choice.act == Act::Open));
        assert!(
            !choices
                .iter()
                .any(|choice| matches!(choice.act, Act::Approve | Act::Review | Act::Write(_))),
            "{choices:?}"
        );
    }
}

/// A decision of another project opens its project, and the visit has a way back.
#[gpui::test]
fn a_decision_of_another_project_is_visited(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, Vec::new());
    model.update(visual, |m, cx| {
        crate::visual_qa::seed_offline_shell_fixture(m, cx);
        m.select_view(AppView::Agents, cx);
    });
    visual.run_until_parked();
    let base = every_need()
        .into_iter()
        .find_map(|item| match item.need {
            Need::Decision(ref decision) if decision.kind == PendingDecisionKind::BaseReview => {
                let mut item = item.clone();
                item.project_id = "proj-store".into();
                if let Need::Decision(decision) = &mut item.need {
                    decision.project_id = "proj-store".into();
                }
                Some(item)
            }
            _ => None,
        })
        .unwrap();
    let id = base.id.clone();
    let here = model.read_with(visual, |m, cx| m.open_project_id(cx));
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.needs_you.seed(vec![base]);
            m.go_to_need(&id, window, cx);
        });
    });
    visual.run_until_parked();
    model.read_with(visual, |m, cx| {
        assert_eq!(m.open_project_id(cx).as_deref(), Some("proj-store"));
        assert_eq!(m.active_view(), AppView::Pulsations);
        assert!(m.visit.is_some());
    });
    press(visual, "escape");
    model.read_with(visual, |m, cx| {
        assert_eq!(m.open_project_id(cx), here);
        assert_eq!(m.active_view(), AppView::Agents);
        assert!(m.visit.is_none());
    });
}

/// With nothing waiting, `Ctrl+J` says so: it used to run the next step of the project, which in
/// a new one opens the dialog of a new feature.
#[gpui::test]
fn the_key_says_that_nothing_waits_and_starts_nothing(cx: &mut TestAppContext) {
    let (model, visual) = screen(cx, Vec::new());
    let view = model.read_with(visual, |m, _| m.active_view());
    press(visual, "ctrl-j");
    assert!(visual.debug_bounds("needs-nothing").is_some());
    model.update(visual, |m, cx| {
        m.push_header_notice(HeaderNoticeKind::Notice, "Something happened.", cx);
    });
    settle(&model, visual);
    assert!(
        visual.debug_bounds("notification-toast").is_none(),
        "a notice waits for the card, which is in its place"
    );
    model.read_with(visual, |m, _| {
        assert!(m.needs_you.open && !m.forge.new_open);
        assert_eq!(m.active_view(), view);
    });
    press(visual, "escape");
    assert!(!model.read_with(visual, |m, _| m.needs_you.open));
    settle(&model, visual);
    assert!(visual.debug_bounds("notification-toast").is_some());
}

#[gpui::test]
fn appearance_decisions_keep_their_anchor_and_keyboard_order(cx: &mut TestAppContext) {
    let _theme = crate::theme::ThemeTestGuard::new();
    let _motion = crate::motion::MotionTestGuard::new();
    let (model, visual) = screen(cx, items());
    visual.simulate_resize(size(px(1280.), px(800.)));
    for reduced in [false, true] {
        crate::motion::set_qa_motion_override(Some(reduced));
        for profile in &crate::appearance::profiles::PROFILES {
            for mode in [
                crate::theme::ThemeMode::Dark,
                crate::theme::ThemeMode::Light,
            ] {
                let look = crate::appearance::profiles::Look { profile, mode };
                visual.update(|_, cx| crate::appearance::service::show_for_qa(look, cx));
                settle(&model, visual);
                let counter = visual.debug_bounds("header-needs-you").unwrap();
                visual.simulate_click(counter.center(), gpui::Modifiers::none());
                settle(&model, visual);
                let card = visual.debug_bounds("needs-card").unwrap();
                let list = visual.debug_bounds("needs-list").unwrap();
                assert!(card.left() >= px(0.) && card.right() <= px(1280.));
                assert!(card.top() >= counter.bottom() && card.bottom() <= px(800.));
                assert!(list.top() >= card.top() && list.bottom() <= card.bottom());
                assert_eq!(lit(&model, visual).as_deref(), Some(BIG));
                press(visual, "ctrl-j down");
                assert_eq!(lit(&model, visual).as_deref(), Some(QUESTION));
                press(visual, "escape");
                assert!(!model.read_with(visual, |m, _| m.needs_you.open));
            }
        }
    }
}
