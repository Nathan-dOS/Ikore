#![allow(
    clippy::unwrap_used,
    reason = "Interface tests fail at once when an element is not on screen"
)]
//! The rings and their card in a window, and what each one says of a reading.

use std::time::Duration;

use chrono::Utc;
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
    size,
};
use ikore_core::quota::{QuotaOverview, UnavailableReason};
use ikore_core::terminals::CliBackend;

use super::face::{self, Stroke};
use super::gallery::{Example, demo, overview, situations};
use super::reading::{Account, Centre, Reading, short_span};
use super::*;
use crate::app_model::AppModel;
use crate::motion::MotionTestGuard;
use crate::theme;

const WEEK: u32 = 10_080;
const FIVE: u32 = 300;

fn read(example: Example) -> Reading {
    Reading::new(&example.quota(), &Account::Main, Utc::now())
}

fn codex(left: f64) -> Reading {
    read(Example::new(
        CliBackend::Codex,
        "Plus",
        &[(WEEK, left, 6_000)],
    ))
}

fn shown(reading: &Reading) -> Vec<(&str, Option<f64>)> {
    reading
        .rings()
        .iter()
        .map(|bar| (bar.name.as_str(), bar.left))
        .collect()
}

#[test]
fn the_rings_are_the_windows_the_account_reports() {
    let both = read(Example::new(
        CliBackend::Claude,
        "Max",
        &[(FIVE, 41.0, 130), (WEEK, 72.0, 4_560)],
    ));
    assert_eq!(shown(&both), [("Weekly", Some(72.0)), ("5h", Some(41.0))]);
    // A plan without 5 hours has one ring, and no line for them on the card.
    let week = codex(74.0);
    assert_eq!(shown(&week), [("Weekly", Some(74.0))]);
    assert_eq!(week.bars.len(), 1);
    // With three, the outer one is the tightest of the long ones; the card has them all.
    let three = read(Example::new(
        CliBackend::Claude,
        "Max",
        &[
            (43_200, 66.0, 17_280),
            (WEEK, 51.0, 4_560),
            (FIVE, 41.0, 130),
        ],
    ));
    assert_eq!(shown(&three), [("Weekly", Some(51.0)), ("5h", Some(41.0))]);
    assert_eq!(three.bars.len(), 3);
}

#[test]
fn the_centre_speaks_only_below_thirty_percent() {
    let centre = |left| codex(left).centre();
    assert_eq!(centre(100.0), Centre::Empty);
    assert_eq!(centre(30.0), Centre::Empty, "exactly 30% is no warning");
    assert_eq!(centre(29.9), Centre::Count("29".into()));
    assert_eq!(centre(1.0), Centre::Count("1".into()));
    assert_eq!(centre(0.4), Centre::Count("<1".into()));
    assert_eq!(centre(0.0), Centre::Clock);
    assert_eq!(codex(0.4).bars[0].words(), "under 1% left");
}

#[test]
fn what_the_ring_does_not_show_lights_a_dot() {
    let claude = |opus| {
        read(
            Example::new(CliBackend::Claude, "Max", &[(WEEK, 72.0, 4_560)])
                .models(&[("Opus", opus), ("Sonnet", 80.0)]),
        )
    };
    assert_eq!(claude(55.0).centre(), Centre::Empty);
    assert_eq!(claude(12.0).centre(), Centre::Dot);
    assert_eq!(shown(&claude(0.0)), [("Weekly", Some(72.0))]);

    // The other quota of Antigravity is over; the ring is the full one of Gemini.
    let agy = read(
        Example::new(
            CliBackend::Antigravity,
            "Pro",
            &[(WEEK, 100.0, 7_320), (FIVE, 100.0, 245)],
        )
        .other(&[(WEEK, 0.0, 6_720)]),
    );
    assert_eq!(shown(&agy), [("Weekly", Some(100.0)), ("5h", Some(100.0))]);
    assert_eq!(agy.centre(), Centre::Dot);
    assert_eq!(agy.others[0].0, "Claude and GPT");
    assert!(agy.others[0].1[0].is_over());
}

#[test]
fn a_window_that_turned_keeps_its_place_without_a_number() {
    let turned = read(Example::new(
        CliBackend::Claude,
        "Max",
        &[(WEEK, 72.0, 4_560), (FIVE, 3.0, -4)],
    ));
    assert_eq!(shown(&turned), [("Weekly", Some(72.0)), ("5h", None)]);
    assert_eq!(
        turned.centre(),
        Centre::Empty,
        "3% was of the window before"
    );
    let alone = read(Example::new(CliBackend::Codex, "", &[(WEEK, 3.0, -4)]));
    assert_eq!(shown(&alone), [("Weekly", None)]);
}

#[test]
fn an_extra_account_never_wears_the_number_of_the_main_one() {
    let main = Example::new(CliBackend::Claude, "Max", &[(WEEK, 72.0, 4_560)]).quota();
    let reading = Reading::new(&main, &Account::Extra("work".into()), Utc::now());
    assert!(reading.rings().is_empty() && reading.bars.is_empty());
    assert_eq!(reading.plan, None);
    assert!(reading.silence.unwrap().contains("“work”"));
    // Not knowing which account it is shows no number either.
    let unknown = Reading::new(&main, &Account::Unknown, Utc::now());
    assert!(unknown.rings().is_empty() && unknown.silence.is_some());
}

/// Every place that says a number of the open project asks whose it is.
#[gpui::test]
fn no_place_shows_the_number_of_the_main_account_to_a_project_of_another(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(72.0));
    let tightest = |visual: &mut VisualTestContext| {
        model.read_with(visual, |model, cx| {
            model.tightest_quota(cx).map(|(name, used, _)| (name, used))
        })
    };
    assert_eq!(
        tightest(visual),
        Some(("Antigravity · Claude and GPT".into(), 54.0))
    );
    model.update(visual, |model, _| {
        model.quota.overview = Some(demo(8.0));
    });
    assert_eq!(tightest(visual), Some(("Claude".into(), 92.0)));
    model.update(visual, |model, _| {
        model
            .quota
            .accounts
            .insert(CliBackend::Claude, "work".into());
    });
    assert_eq!(tightest(visual).unwrap().0, "Antigravity · Claude and GPT");
    model.update(visual, |model, _| model.quota.accounts_unknown = true);
    assert_eq!(tightest(visual), None);
}

/// The app that is measured is the real one, with the CLIs of whoever measures it.
#[gpui::test]
fn an_app_that_is_measured_reads_no_account(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let harness = ikore_test_support::CoreTestHarness::new();
    model.update(visual, |model, cx| {
        let backend = crate::settings::CoreSettingsBackend::new(harness.core());
        model.settings_backend = Some(std::sync::Arc::new(backend));
        model.quota.measured = true;
        model.quota.window_active = false;
        model.quota.overview = None;
        // The three ways a reading begins: the window, the clock and the hand.
        model.note_window_activation(true, cx);
        model.refresh_quota(false, cx);
        model.refresh_quota(true, cx);
        assert!(!model.quota.loading, "a measure asked for the quota");
        model.settings_backend = None;
    });
}

#[test]
fn antigravity_without_its_own_group_has_an_empty_ring() {
    let mut quota = Example::new(CliBackend::Antigravity, "Pro", &[])
        .other(&[(WEEK, 12.0, 6_720)])
        .quota();
    quota.model_limits.clear();
    let reading = Reading::new(&quota, &Account::Main, Utc::now());
    assert!(
        reading.rings().is_empty(),
        "the other quota is not the ring's"
    );
    assert_eq!(reading.others.len(), 1);
    assert_eq!(reading.centre(), Centre::Dot);
}

#[test]
fn spans_of_a_slim_row_are_short() {
    let span = |minutes| short_span(chrono::Duration::minutes(minutes));
    assert_eq!(span(4_560), "3 d");
    assert_eq!(span(130), "2 h");
    assert_eq!(span(40), "40 min");
    assert_eq!(span(-5), "0 min");
}

const FACES: [CliBackend; 5] = [
    CliBackend::Codex,
    CliBackend::Claude,
    CliBackend::Antigravity,
    CliBackend::Gemini,
    CliBackend::Opencode,
];

#[test]
fn each_provider_is_told_apart_by_its_bar_alone_and_stands_out_from_the_ground() {
    let before = theme::mode();
    for mode in [theme::ThemeMode::Dark, theme::ThemeMode::Light] {
        theme::set_mode(mode);
        let ground = theme::canvas();
        for backend in FACES {
            // From 100% down to 5%: the start of the bar is what always shows.
            for at in 0..=48 {
                let at = at as f32 * 100.0 / 48.0;
                for tone in [1.0, face::inner_tone()] {
                    let ink = theme::mix(face::ink(backend, at), ground, tone);
                    let contrast = face::contrast(ink, ground);
                    assert!(
                        contrast >= 3.0,
                        "{backend:?} at {at}% in {mode:?}: {contrast:.2}"
                    );
                }
            }
        }
        for (index, one) in FACES.into_iter().enumerate() {
            for other in FACES.into_iter().skip(index + 1) {
                let far = |at: f32| {
                    let (a, b) = (face::ink(one, at), face::ink(other, at));
                    (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs()
                };
                let texture = (face::stroke(one) == Stroke::Blocks)
                    != (face::stroke(other) == Stroke::Blocks);
                assert!(
                    texture || (0..=5).all(|at| far(at as f32) > 0.3),
                    "{one:?} and {other:?} look alike in {mode:?}"
                );
            }
        }
        // No bar is the red of a failure, however little is left.
        let red = theme::danger();
        for backend in FACES {
            for at in 0..=30 {
                let ink = face::ink(backend, at as f32);
                let far = (ink.r - red.r).abs() + (ink.g - red.g).abs() + (ink.b - red.b).abs();
                assert!(far > 0.12, "{backend:?} at {at}% reads as a failure");
            }
        }
    }
    theme::set_mode(before);
}

fn open(
    cx: &mut TestAppContext,
    quota: QuotaOverview,
) -> (Entity<AppModel>, &mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = crate::layout_tests::fixture(cx);
        model.quota.overview = Some(quota);
        model
    });
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    settle(&model, visual);
    (model, visual)
}

fn settle(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    for _ in 0..3 {
        model.update(visual, |_, cx| cx.notify());
        visual.run_until_parked();
    }
}

fn wait(model: &Entity<AppModel>, visual: &mut VisualTestContext, ms: u64) {
    visual
        .background_executor
        .advance_clock(Duration::from_millis(ms));
    settle(model, visual);
}

fn hover(model: &Entity<AppModel>, visual: &mut VisualTestContext, place: Point<Pixels>) {
    visual.simulate_mouse_move(place, None::<MouseButton>, Modifiers::default());
    settle(model, visual);
}

fn click(model: &Entity<AppModel>, visual: &mut VisualTestContext, place: Point<Pixels>) {
    hover(model, visual, place);
    visual.simulate_click(place, Modifiers::default());
    settle(model, visual);
}

fn ring(visual: &mut VisualTestContext, backend: &'static str) -> Point<Pixels> {
    let selector: &'static str = match backend {
        "codex" => "quota-ring:codex",
        "claude" => "quota-ring:claude",
        _ => "quota-ring:antigravity",
    };
    visual.debug_bounds(selector).unwrap().center()
}

fn card(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Option<(CliBackend, bool)> {
    model.read_with(visual, |model, _| {
        model.quota.card.map(|card| (card.backend, card.pinned))
    })
}

/// Down and up: a button that has the focus is pressed when the key goes up.
fn press_enter(visual: &mut VisualTestContext) {
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
}

fn away() -> Point<Pixels> {
    point(px(900.0), px(700.0))
}

#[gpui::test]
fn hovering_opens_the_card_and_the_way_to_it_keeps_it_open(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let claude = ring(visual, "claude");
    hover(&model, visual, claude);
    wait(&model, visual, 100);
    assert_eq!(
        card(&model, visual),
        None,
        "a pointer that passes opens nothing"
    );
    wait(&model, visual, 60);
    assert_eq!(card(&model, visual), Some((CliBackend::Claude, false)));

    // Between the ring and the card there is a gap: 200 ms are enough to cross it.
    let sheet = visual.debug_bounds("quota-card").unwrap();
    hover(&model, visual, point(claude.x, sheet.top() - px(2.0)));
    wait(&model, visual, 150);
    hover(&model, visual, sheet.center());
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), Some((CliBackend::Claude, false)));

    hover(&model, visual, away());
    wait(&model, visual, 150);
    assert!(card(&model, visual).is_some());
    wait(&model, visual, 60);
    assert_eq!(card(&model, visual), None);

    // From one ring to the next the card changes at once.
    hover(&model, visual, claude);
    wait(&model, visual, 160);
    let codex = ring(visual, "codex");
    hover(&model, visual, codex);
    assert_eq!(card(&model, visual), Some((CliBackend::Codex, false)));
}

/// A fast hand is on the ring in one message and on the card in the next, with nothing in between.
#[gpui::test]
fn a_jump_from_the_ring_to_the_card_or_to_another_ring_closes_nothing(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let (claude, codex) = (ring(visual, "claude"), ring(visual, "codex"));
    hover(&model, visual, claude);
    wait(&model, visual, 160);
    let sheet = visual.debug_bounds("quota-card").unwrap();
    hover(&model, visual, sheet.center());
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), Some((CliBackend::Claude, false)));
    hover(&model, visual, codex);
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), Some((CliBackend::Codex, false)));
    hover(&model, visual, claude);
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), Some((CliBackend::Claude, false)));
    // The same jump before any card is open does not cancel the one that is on its way.
    hover(&model, visual, away());
    wait(&model, visual, 1_000);
    hover(&model, visual, codex);
    hover(&model, visual, claude);
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), Some((CliBackend::Claude, false)));
    // `Esc` with the pointer on the card: the next card still closes by itself.
    let sheet = visual.debug_bounds("quota-card").unwrap();
    hover(&model, visual, sheet.center());
    visual.simulate_keystrokes("escape");
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);
    hover(&model, visual, codex);
    wait(&model, visual, 160);
    assert!(card(&model, visual).is_some());
    hover(&model, visual, away());
    wait(&model, visual, 210);
    assert_eq!(card(&model, visual), None);
}

#[gpui::test]
fn a_click_keeps_the_card_until_something_closes_it(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let (claude, codex) = (ring(visual, "claude"), ring(visual, "codex"));
    let kept = Some((CliBackend::Claude, true));
    click(&model, visual, claude);
    assert_eq!(card(&model, visual), kept);
    hover(&model, visual, away());
    wait(&model, visual, 1_000);
    assert_eq!(card(&model, visual), kept);
    // Passing over another ring changes nothing; clicking on it does.
    hover(&model, visual, codex);
    wait(&model, visual, 500);
    assert_eq!(card(&model, visual), kept);
    click(&model, visual, codex);
    assert_eq!(card(&model, visual), Some((CliBackend::Codex, true)));
    // The hand moves a little while it holds the button, and then stays: the next click closes.
    click(&model, visual, codex);
    assert_eq!(card(&model, visual), None);
    visual.simulate_mouse_down(claude, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        claude + point(px(1.0), px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_up(claude, MouseButton::Left, Modifiers::default());
    settle(&model, visual);
    assert_eq!(card(&model, visual), kept);
    visual.simulate_click(claude, Modifiers::default());
    settle(&model, visual);
    assert_eq!(
        card(&model, visual),
        None,
        "the second click opened it again"
    );
    click(&model, visual, codex);
    // Another click on the same ring, `Esc`, or a click outside close it.
    click(&model, visual, codex);
    assert_eq!(card(&model, visual), None);
    click(&model, visual, claude);
    visual.simulate_keystrokes("escape");
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);
    click(&model, visual, claude);
    click(&model, visual, away());
    wait(&model, visual, 300);
    assert_eq!(card(&model, visual), None);
}

#[gpui::test]
fn the_keyboard_opens_the_card_walks_in_it_and_comes_back(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let (model, visual) = open(cx, demo(41.0));
    // A ring that gets the focus of the keyboard answers as it does to the pointer.
    let before = frames_asked();
    let reached = (0..80).any(|_| {
        visual.update(|window, _| window.focus_next());
        settle(&model, visual);
        frames_asked() > before
    });
    assert!(reached, "no ring was reached with Tab");
    assert_eq!(card(&model, visual), None, "the focus alone opens nothing");
    press_enter(visual);
    settle(&model, visual);
    assert!(card(&model, visual).unwrap().1, "Enter keeps the card");
    let inside = visual.update(|window, cx| {
        let panel = model.read(cx).quota.panel.clone().unwrap();
        panel.contains_focused(window, cx)
    });
    assert!(inside, "Enter leaves the focus outside the card");
    // Tab goes on to the other buttons of the card.
    visual.update(|window, _| window.focus_next());
    settle(&model, visual);
    let inside = visual.update(|window, cx| {
        let panel = model.read(cx).quota.panel.clone().unwrap();
        panel.contains_focused(window, cx)
    });
    assert!(inside, "Tab leaves the card at once");
    let before = card(&model, visual).unwrap().0;
    visual.simulate_keystrokes("escape");
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);
    // The focus went back to the ring: Enter opens the same card.
    press_enter(visual);
    settle(&model, visual);
    assert_eq!(card(&model, visual), Some((before, true)));
}

#[gpui::test]
fn the_card_leads_to_the_connections(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let claude = ring(visual, "claude");
    click(&model, visual, claude);
    for selector in [
        "quota-card:claude:0",
        "quota-card:claude:1",
        "quota-card:claude:model:0",
        "quota-card:claude:model:1",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    let link = visual.debug_bounds("quota-connections").unwrap().center();
    click(&model, visual, link);
    assert_eq!(card(&model, visual), None);
    model.read_with(visual, |model, _| {
        assert!(model.settings_modal.open);
    });
}

/// Five signed-in CLIs, with the two the meter does not read yet.
fn five() -> QuotaOverview {
    let mut examples: Vec<Example> = situations()
        .into_iter()
        .filter(|(name, _, _)| {
            matches!(
                *name,
                "Codex" | "Claude" | "Antigravity" | "OpenCode, not read yet"
            )
        })
        .map(|(_, example, _)| example)
        .collect();
    examples.push(Example::new(CliBackend::Gemini, "", &[(WEEK, 88.0, 2_880)]));
    overview(examples)
}

#[gpui::test]
fn any_number_of_rings_fits_beside_the_readout_at_every_width(cx: &mut TestAppContext) {
    // A window for each: the bounds of a frame before are never cleared.
    let mut one = demo(41.0);
    one.backends
        .retain(|quota| quota.backend == CliBackend::Claude);
    let seen: [(QuotaOverview, &[&str]); 4] = [
        (overview(vec![]), &[]),
        (one, &["claude"]),
        (demo(41.0), &["codex", "claude", "antigravity"]),
        (
            five(),
            &["codex", "claude", "antigravity", "opencode", "gemini"],
        ),
    ];
    for (quota, names) in seen {
        let mut cx = cx.clone();
        let (model, visual) = open(&mut cx, quota);
        for (width, height) in [(960.0, 640.0), (1280.0, 800.0), (1440.0, 900.0)] {
            visual.simulate_resize(size(px(width), px(height)));
            settle(&model, visual);
            let header = visual.debug_bounds("header").unwrap();
            let rail = visual.debug_bounds("rail").unwrap();
            let context = visual.debug_bounds("header-context").unwrap();
            let health = visual.debug_bounds("header-health").unwrap();
            let settings = visual.debug_bounds("rail-settings").unwrap();
            assert!(settings.bottom() <= rail.bottom(), "Settings left the rail");
            assert!(context.right() <= health.left());
            assert!(health.right() <= px(width));
            let mut last = px(0.0);
            for (index, name) in names.iter().enumerate() {
                let selector = Box::leak(format!("quota-ring:{name}").into_boxed_str());
                let ring = visual
                    .debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{name} is missing at {width}"));
                assert!(ring.top() >= header.top() && ring.bottom() <= header.bottom());
                assert!(
                    ring.left() >= last && ring.right() <= context.left(),
                    "{name}"
                );
                if index == 0 {
                    // Over the icon of Home.
                    assert_eq!(ring.center().x, rail.center().x);
                }
                last = ring.right();
            }
        }
        assert_eq!(
            visual.debug_bounds("quota-rings").is_some(),
            !names.is_empty()
        );
    }
}

#[gpui::test]
fn a_cli_without_a_sign_in_has_no_ring(cx: &mut TestAppContext) {
    let quota = overview(vec![
        Example::silent(CliBackend::Codex, UnavailableReason::NotSignedIn),
        Example::silent(CliBackend::Claude, UnavailableReason::NoChannel),
        Example::silent(CliBackend::Antigravity, UnavailableReason::CliMissing),
    ]);
    let (_, visual) = open(cx, quota);
    assert!(visual.debug_bounds("quota-ring:codex").is_none());
    assert!(visual.debug_bounds("quota-ring:claude").is_some());
    assert!(visual.debug_bounds("quota-ring:antigravity").is_none());
}

#[gpui::test]
fn rings_at_rest_and_with_reduced_motion_ask_for_no_frame(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let (model, visual) = open(cx, demo(41.0));
    let before = frames_asked();
    settle(&model, visual);
    assert_eq!(frames_asked(), before, "rings at rest moved");

    // Looking at one brings it down from full; a new number slides.
    let claude = ring(visual, "claude");
    hover(&model, visual, claude);
    assert!(frames_asked() > before, "the ring did not answer");

    crate::motion::set_qa_motion_override(Some(true));
    settle(&model, visual);
    let before = frames_asked();
    for backend in ["codex", "claude", "antigravity"] {
        let place = ring(visual, backend);
        hover(&model, visual, place);
    }
    model.update(visual, |model, cx| {
        model.quota.overview = Some(demo(20.0));
        cx.notify();
    });
    settle(&model, visual);
    assert_eq!(frames_asked(), before, "reduced motion still moved");
}

#[gpui::test]
fn every_situation_opens_its_card_at_the_narrowest_window(cx: &mut TestAppContext) {
    for (name, example, account) in situations() {
        let mut cx = cx.clone();
        let quota = example.quota();
        let backend = quota.backend;
        let seen = QuotaOverview {
            backends: vec![quota],
            checked_at: Utc::now(),
            credential_collectors_off: None,
        };
        let (model, visual) = open(&mut cx, seen);
        visual.simulate_resize(size(px(960.0), px(640.0)));
        model.update(visual, |model, cx| {
            if let Some(account) = account {
                model.quota.accounts.insert(backend, account.into());
            }
            model.open_quota_card(backend, true, cx);
        });
        settle(&model, visual);
        let sheet = visual
            .debug_bounds("quota-card")
            .unwrap_or_else(|| panic!("{name} has no card"));
        assert!(
            sheet.left() >= px(0.0) && sheet.right() <= px(960.0) && sheet.bottom() <= px(640.0),
            "{name}: {sheet:?}"
        );
    }
}
