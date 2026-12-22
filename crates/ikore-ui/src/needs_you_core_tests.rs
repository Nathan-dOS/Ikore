//! "Needs you" and the review on a real core in a temporary folder: journeys 1, 3 and 4 of
//! `N170`, with what the database says after each answer.
//!
//! The worker is stopped first and the pipelines have no provider: nothing here can call a model.

use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_contracts::component_tree::{ComponentTreeV1, TreeProvenance};
use ikore_core::persistence_service::{
    CheckpointDecision, EnsureProjectForWorkspaceRequest, Need, PersistenceService,
};
use ikore_test_support::CoreTestHarness;
use ikore_test_support::waiting_checkpoint::{
    WaitingCheckpoint, Write, question_batch, visualizer_wrote, waits_for_quota,
};

use crate::app_model::{AppModel, AppView};
use crate::checkpoint_review::CheckpointReview;

struct Screen<'a> {
    harness: CoreTestHarness,
    here: String,
    there: String,
    model: Entity<AppModel>,
    visual: &'a mut VisualTestContext,
}

const BEFORE: &str = "use store;\n\nfn login() {\n    check(pass)\n}\n";
const AGENT: &str = "use store;\n\nfn login() {\n    argon2::verify(pass)\n}\n";
const YOURS: &str = "use store;\n\nfn login() {\n    argon2::verify(pass)\n    log(user)\n}\n";

impl<'a> Screen<'a> {
    /// `ikore` is open; `shop` has a login to review and a run without quota.
    fn open(cx: &'a mut TestAppContext) -> Self {
        cx.update(crate::shell::register_navigation_keybindings);
        cx.update(crate::text_input::register_text_input_keybindings);
        let harness = CoreTestHarness::new();
        let core = harness.core();
        core.runtime_handle().block_on(core.shutdown());
        let shop = harness.data_dir().join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        let project = |path: &std::path::Path, name: &str| {
            core.persistence()
                .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                    workspace_path: path.to_string_lossy().into(),
                    preferred_name: Some(name.into()),
                })
                .unwrap()
                .project
                .id
        };
        let there = project(&shop, "shop");
        let here = project(harness.workspace_dir(), "ikore");
        WaitingCheckpoint {
            project: &there,
            run: "login",
            kind: "agent_review",
            question: None,
            writes: &[
                Write {
                    agent: Some("Cobre"),
                    path: "src/login.rs",
                    before: Some(BEFORE),
                    after: Some(AGENT),
                },
                Write {
                    agent: None,
                    path: "src/login.rs",
                    before: Some(AGENT),
                    after: Some(YOURS),
                },
            ],
            since: "2026-12-22T10:00:00Z",
        }
        .insert(&harness);
        WaitingCheckpoint {
            project: &here,
            run: "asks",
            kind: "question",
            question: Some(serde_json::json!({
                "prompt": "Change the contract now?",
                "options": [{"label": "Wait", "recommended": true}, {"label": "Now"}],
            })),
            writes: &[],
            since: "2026-12-22T11:00:00Z",
        }
        .insert(&harness);
        let root = harness.workspace_dir().to_string_lossy().into_owned();
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(here.clone().into());
                workspace.root_path = Some(root.into());
            });
            m.core = Some(core);
            m.select_view(AppView::Agents, cx);
            m.refresh_needs_you(cx);
        });
        let mut screen = Self {
            harness,
            here,
            there,
            model,
            visual,
        };
        screen.wait("what waits is read", |m| m.needs_you.loaded);
        screen
    }

    fn persistence(&self) -> PersistenceService {
        self.harness.core().persistence().clone()
    }

    fn wait(&mut self, what: &str, done: impl Fn(&AppModel) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.visual.run_until_parked();
            if self.model.read_with(self.visual, |m, _| done(m)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn click(&mut self, selector: &'static str) {
        let place = self
            .visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is not on screen"));
        self.visual
            .simulate_click(place.center(), gpui::Modifiers::default());
        self.visual.run_until_parked();
    }

    fn state(&self, checkpoint: &str) -> String {
        self.persistence()
            .pipeline_checkpoint(checkpoint)
            .unwrap()
            .unwrap()
            .state
    }

    fn review<T>(&self, of: impl FnOnce(&CheckpointReview) -> T) -> T {
        self.model.read_with(self.visual, |m, _| {
            of(m.checkpoint_review.as_ref().unwrap())
        })
    }

    fn refresh(&mut self) {
        self.model
            .update(self.visual, |m, cx| m.refresh_needs_you(cx));
    }
}

/// Journey 1: from `ikore`, the checkpoint of `shop` is reviewed and approved, with the screen of
/// `ikore` where it was. The question of `ikore` is answered from the same card.
#[gpui::test]
fn a_checkpoint_of_another_project_is_approved_without_leaving_this_one(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    assert_eq!(
        screen
            .model
            .read_with(screen.visual, |m, cx| m.total_needs_you_count(cx)),
        2
    );
    screen.press("ctrl-j");
    let first = screen
        .model
        .read_with(screen.visual, |m, _| m.needs_you.lit.clone());
    assert_eq!(first.as_deref(), Some("checkpoint:login-cp"), "the oldest");
    screen.click("need-act:checkpoint:login-cp:review");
    screen.wait("the change is read", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| !review.loading)
    });
    // The one line the developer wrote is theirs, the other is the agent's.
    screen.review(|review| {
        let file = review.file().unwrap();
        assert_eq!((file.added, file.removed), (2, 1));
        let names: Vec<String> = file
            .authors
            .iter()
            .map(crate::checkpoint_review::lines::author_name)
            .collect();
        assert_eq!(names, ["before the run", "Cobre", "you"]);
    });
    assert_eq!(
        screen
            .model
            .read_with(screen.visual, |m, cx| m.open_project_id(cx)),
        Some(screen.here.clone())
    );
    screen.click("review-approve");
    screen.wait("the page leaves", |m| m.checkpoint_review.is_none());
    assert_eq!(screen.state("login-cp"), "approved");
    screen.press("ctrl-j");
    screen.press("1");
    screen.wait("the answer goes", |m| m.needs_you.count() == 0);
    assert_eq!(screen.state("asks-cp"), "answered");
    screen.model.read_with(screen.visual, |m, _| {
        assert_eq!(m.active_view(), AppView::Agents);
    });
}

/// Journey 3: a run without quota waits in the card; the developer lets it wait, and that is
/// remembered after the app opens again.
#[gpui::test]
fn a_wait_for_quota_is_accepted_and_stays_accepted(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    waits_for_quota(
        &screen.harness,
        &screen.there,
        "login",
        "2026-12-22T15:00:00+00:00",
    );
    screen.refresh();
    let quota = "quota:login:2026-12-22T15:00:00+00:00";
    screen.wait("the wait is read", |m| m.needs_you.item(quota).is_some());
    screen.model.update(screen.visual, |m, cx| {
        m.open_needs_you(Some(quota.into()), cx);
    });
    screen.visual.run_until_parked();
    screen.press("enter");
    assert_eq!(
        screen
            .model
            .read_with(screen.visual, |m, _| m.needs_you.count()),
        2
    );
    let kept = screen
        .persistence()
        .get_ui_preference("ui.needs_you.quota_seen")
        .unwrap()
        .unwrap();
    assert!(kept.contains(quota));
    // Asked to try now, the run is due at once and leaves the hands of the developer.
    screen.persistence().retry_quota_wait("login").unwrap();
    assert!(
        screen.persistence().list_quota_wait_states(None).unwrap()[0]
            .next_attempt_at
            .is_some()
    );
}

/// Journey 4: a note left by keyboard is kept at once, and "Request adjustment" sends it with
/// the general one in a single batch with file, line, text and comment (`N121`, `I41`).
#[gpui::test]
fn line_notes_and_the_general_one_go_to_the_agent_in_one_batch(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    screen.model.update(screen.visual, |m, cx| {
        m.open_need_review("checkpoint:login-cp", cx);
    });
    screen.wait("the change is read", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| !review.loading)
    });
    // Past the context, to the line of the agent.
    screen.press("down down down down n");
    screen.visual.simulate_input("Say why it failed.");
    screen.press("enter");
    let persistence = screen.persistence();
    screen.wait("the note is written", |_| {
        persistence.checkpoint_notes("login-cp").unwrap().len() == 1
    });
    let notes = persistence.checkpoint_notes("login-cp").unwrap();
    assert_eq!(
        (notes[0].line_start, notes[0].excerpt.trim(), notes[0].sent),
        (4, "argon2::verify(pass)", false)
    );
    screen.model.update(screen.visual, |m, cx| {
        let general = m.checkpoint_review.as_ref().unwrap().general.clone();
        general.update(cx, |input, cx| input.set_value("Good direction.", cx));
    });
    screen.visual.run_until_parked();
    screen.click("review-adjust");
    screen.wait("the page leaves", |m| m.checkpoint_review.is_none());
    assert_eq!(screen.state("login-cp"), "adjusting");
    let notes = screen.persistence().checkpoint_notes("login-cp").unwrap();
    assert!(notes[0].sent && notes[0].batch_id.is_some());
    // Editing it later marks it to be sent again.
    screen
        .persistence()
        .edit_checkpoint_note(&notes[0].id, "Say which part failed.")
        .unwrap();
    assert!(!screen.persistence().checkpoint_notes("login-cp").unwrap()[0].sent);
}

/// The first answer wins: one given somewhere else closes the page, and an answer that crosses
/// it on the way is refused with the reason (`N117`, `N167`).
#[gpui::test]
fn the_first_answer_wins_wherever_it_is_given(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    screen.model.update(screen.visual, |m, cx| {
        m.open_need_review("checkpoint:login-cp", cx);
    });
    screen.wait("the change is read", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| !review.loading)
    });
    screen
        .persistence()
        .resolve_pipeline_checkpoint("login-cp", CheckpointDecision::Approve, "phone")
        .unwrap();
    screen.click("review-stop");
    screen.click("review-confirm-yes");
    screen.wait("the refusal arrives", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| review.error.is_some())
    });
    assert_eq!(screen.state("login-cp"), "approved", "it was not stopped");
    screen.refresh();
    screen.wait("the page closes its answers", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| review.closed.is_some())
    });
}

/// The host's card answers at once; the presentation of the Visualizer joins when it arrives,
/// and what does not arrive is never waited for (`I58`, `N228`).
#[gpui::test]
fn the_presentation_of_the_visualizer_joins_an_open_review(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    screen.model.update(screen.visual, |m, cx| {
        m.open_need_review("checkpoint:login-cp", cx);
    });
    screen.wait("the change is read", |m| {
        m.checkpoint_review
            .as_ref()
            .is_some_and(|review| !review.loading)
    });
    assert!(screen.visual.debug_bounds("review-approve").is_some());
    assert!(
        screen
            .visual
            .debug_bounds("tree-written:review-agent")
            .is_none()
    );
    let tree = ComponentTreeV1 {
        provenance: TreeProvenance::AgentWritten,
        ..crate::needs_you::demo::every_component()
    };
    visualizer_wrote(&screen.harness, "login-cp", &tree);
    screen.refresh();
    screen.wait("the presentation is read", |m| {
        matches!(
            m.needs_you.item("checkpoint:login-cp").map(|item| &item.need),
            Some(Need::Review { checkpoint, .. }) if checkpoint.agent_tree.is_some()
        )
    });
    assert!(
        screen
            .visual
            .debug_bounds("tree-written:review-agent")
            .is_some()
    );
}

/// The questions of one batch come one after the other under the keyboard, and the agent goes on
/// only after the last (`R70`).
#[gpui::test]
fn the_questions_of_a_batch_are_answered_one_after_the_other(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx);
    question_batch(&screen.harness, "asks-cp", &["First?", "Second?", "Third?"]);
    screen.refresh();
    let place = |m: &AppModel| match m
        .needs_you
        .item("checkpoint:asks-cp")
        .map(|item| &item.need)
    {
        Some(Need::Question {
            position, total, ..
        }) => Some((*position, *total)),
        _ => None,
    };
    screen.wait("the batch is read", |m| place(m) == Some((0, 3)));
    screen.model.update(screen.visual, |m, cx| {
        m.open_needs_you(Some("checkpoint:asks-cp".into()), cx);
    });
    screen.visual.run_until_parked();
    for next in 1..3 {
        screen.press("1");
        screen.wait("the next question", |m| place(m) == Some((next, 3)));
        screen.model.read_with(screen.visual, |m, _| {
            assert_eq!(m.needs_you.lit.as_deref(), Some("checkpoint:asks-cp"));
        });
    }
    screen.press("1");
    screen.wait("the batch is over", |m| place(m).is_none());
    assert_eq!(screen.state("asks-cp"), "answered");
}
