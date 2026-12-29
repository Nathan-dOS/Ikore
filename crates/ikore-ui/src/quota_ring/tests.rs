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
use crate::appearance::profiles;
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
                for tone in [1.0, face::inner_tone(mode)] {
                    let ink = theme::mix(face::ink(profiles::active(), backend, at), ground, tone);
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
                    let (a, b) = (
                        face::ink(profiles::active(), one, at),
                        face::ink(profiles::active(), other, at),
                    );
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
                let ink = face::ink(profiles::active(), backend, at as f32);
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

/// Paints until the rings have come down to their first number. They go by the real clock.
fn at_rest(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let before = frames_asked();
        settle(model, visual);
        if frames_asked() == before {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "it never rests");
        std::thread::sleep(Duration::from_millis(20));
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

fn card(model: &Entity<AppModel>, visual: &mut VisualTestContext) -> Option<CliBackend> {
    model.read_with(visual, |model, _| model.quota.card)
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

/// What Nathan asked for after using it: the pointer alone opens nothing and moves nothing.
#[gpui::test]
fn passing_over_the_rings_opens_nothing_and_moves_nothing(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let (model, visual) = open(cx, demo(41.0));
    at_rest(&model, visual);
    let before = frames_asked();
    for _ in 0..2 {
        for backend in ["codex", "claude", "antigravity"] {
            let place = ring(visual, backend);
            hover(&model, visual, place);
            wait(&model, visual, 1_000);
            assert_eq!(card(&model, visual), None, "{backend} opened by itself");
        }
        hover(&model, visual, away());
    }
    assert_eq!(frames_asked(), before, "a ring moved under the pointer");
}

#[gpui::test]
fn a_click_opens_the_card_and_another_closes_it(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    let (claude, codex) = (ring(visual, "claude"), ring(visual, "codex"));
    let shown = Some(CliBackend::Claude);
    for _ in 0..2 {
        click(&model, visual, claude);
        assert_eq!(card(&model, visual), shown);
        // Nothing the pointer does by itself closes or changes it.
        hover(&model, visual, codex);
        wait(&model, visual, 1_000);
        hover(&model, visual, away());
        wait(&model, visual, 1_000);
        assert_eq!(card(&model, visual), shown);
        click(&model, visual, claude);
        assert_eq!(
            card(&model, visual),
            None,
            "the second click opened it again"
        );
    }
    // A click on another ring changes the card.
    click(&model, visual, claude);
    click(&model, visual, codex);
    assert_eq!(card(&model, visual), Some(CliBackend::Codex));
    // A click inside keeps it; one outside, or `Esc`, closes it.
    let sheet = visual.debug_bounds("quota-card").unwrap();
    click(&model, visual, sheet.center());
    assert_eq!(card(&model, visual), Some(CliBackend::Codex));
    click(&model, visual, away());
    assert_eq!(card(&model, visual), None);
    click(&model, visual, claude);
    visual.simulate_keystrokes("escape");
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);

    // The hand moves a little while it holds the button: it is still a click.
    visual.simulate_mouse_down(claude, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        claude + point(px(1.0), px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_up(claude, MouseButton::Left, Modifiers::default());
    settle(&model, visual);
    assert_eq!(card(&model, visual), shown);
    // A press that leaves the ring is no click: it closes like any press outside, and the next
    // click opens again.
    visual.simulate_mouse_down(claude, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(away(), MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(away(), MouseButton::Left, Modifiers::default());
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);
    click(&model, visual, claude);
    assert_eq!(card(&model, visual), shown);
}

#[gpui::test]
fn the_keyboard_opens_the_card_walks_in_it_and_comes_back(cx: &mut TestAppContext) {
    let (model, visual) = open(cx, demo(41.0));
    // The rings come before everything else in the window, so Enter tells when one is reached.
    let reached = (0..8).any(|_| {
        visual.update(|window, _| window.focus_next());
        settle(&model, visual);
        assert_eq!(card(&model, visual), None, "the focus alone opens nothing");
        press_enter(visual);
        settle(&model, visual);
        card(&model, visual).is_some()
    });
    assert!(reached, "no ring was reached with Tab");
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
    let before = card(&model, visual);
    visual.simulate_keystrokes("escape");
    settle(&model, visual);
    assert_eq!(card(&model, visual), None);
    // The focus went back to the ring: Enter opens the same card.
    press_enter(visual);
    settle(&model, visual);
    assert_eq!(card(&model, visual), before);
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
fn a_cli_that_lost_its_sign_in_keeps_its_ring_and_says_what_to_do(cx: &mut TestAppContext) {
    let quota = overview(vec![
        Example::silent(CliBackend::Codex, UnavailableReason::NoChannel),
        Example::silent(CliBackend::Claude, UnavailableReason::NotSignedIn),
        Example::silent(CliBackend::Antigravity, UnavailableReason::CliMissing),
    ]);
    let reading = Reading::new(&quota.backends[1], &Account::Main, Utc::now());
    assert_eq!(reading.centre(), Centre::Dot);
    assert!(reading.silence.unwrap().contains("`claude auth login`"));
    let (_, visual) = open(cx, quota);
    assert!(visual.debug_bounds("quota-ring:codex").is_some());
    assert!(visual.debug_bounds("quota-ring:claude").is_some());
    assert!(visual.debug_bounds("quota-ring:antigravity").is_none());
}

/// The rings come down once, with their first numbers; the bars of a card, each time it opens.
#[gpui::test]
fn the_movement_is_of_the_first_numbers_and_of_a_card_that_opens(cx: &mut TestAppContext) {
    let _guard = MotionTestGuard::new();
    crate::motion::set_qa_motion_override(Some(false));
    let start = frames_asked();
    let (model, visual) = open(cx, demo(41.0));
    assert!(frames_asked() > start, "the first numbers just appeared");
    at_rest(&model, visual);
    let claude = ring(visual, "claude");
    for time in ["first", "second"] {
        let before = frames_asked();
        click(&model, visual, claude);
        assert!(frames_asked() > before, "the {time} card did not move");
        at_rest(&model, visual);
        click(&model, visual, claude);
    }
    // The numbers went away and came back: the ring already had its first time.
    let quota = model.update(visual, |model, _| model.quota.overview.take());
    settle(&model, visual);
    let before = frames_asked();
    model.update(visual, |model, _| model.quota.overview = quota);
    settle(&model, visual);
    assert_eq!(frames_asked(), before, "a ring came down again");

    crate::motion::set_qa_motion_override(Some(true));
    click(&model, visual, claude);
    model.update(visual, |model, _| {
        model.quota.overview = Some(demo(20.0));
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
            model.open_quota_card(backend, cx);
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

fn hex_of(color: gpui::Rgba) -> u32 {
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(color.r) << 16) | (channel(color.g) << 8) | channel(color.b)
}

#[test]
fn quota_ring_face_meets_contrast_and_invariance_across_all_profiles() {
    use crate::appearance::profiles::{Look, PROFILES};
    use crate::appearance::surface_tests::contrast;
    use crate::theme::{ThemeMode, ThemeTestGuard};

    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            let p = look.palette();
            let canvas = gpui::rgb(p.canvas);
            let marker = gpui::rgb(p.marker);
            let surface = gpui::rgb(p.surface);
            let raised = gpui::rgb(p.raised);
            let lit = gpui::rgb(p.lit);
            let least = if mode == ThemeMode::Light { 3.15 } else { 3.1 };

            assert_eq!(
                face::ink(look, CliBackend::Codex, 0.0),
                gpui::rgb(p.text),
                "{}: Codex must match palette text",
                look.label()
            );
            assert_eq!(
                face::ink(look, CliBackend::Opencode, 0.0),
                gpui::rgb(p.text),
                "{}: Opencode must match palette text",
                look.label()
            );

            for backend in FACES {
                for slice in 0..=48 {
                    let at = slice as f32 * 100.0 / 48.0;
                    let ink = face::ink(look, backend, at);
                    let inner = theme::mix(ink, canvas, face::inner_tone(mode));
                    let slim = theme::mix(ink, raised, 0.8);

                    for (label, fg, bg) in [
                        ("outer on canvas", ink, canvas),
                        ("inner on canvas", inner, canvas),
                        ("outer on hover halo", ink, marker),
                        ("inner on hover halo", inner, marker),
                        ("card main on surface", ink, surface),
                        ("card main on raised", ink, raised),
                        ("card main on lit", ink, lit),
                        ("card slim on surface", slim, surface),
                        ("card slim on raised", slim, raised),
                        ("card slim on lit", slim, lit),
                    ] {
                        let ratio = contrast(fg, bg);
                        assert!(
                            ratio >= 3.0 && ratio >= least - 0.05,
                            "{} {backend:?} slice {slice} {label}: {ratio:.3} < {least}",
                            look.label()
                        );
                    }
                }
            }

            // No provider reads as failure danger at low quota in any look.
            let red = theme::danger();
            for backend in FACES {
                for at in 0..=30 {
                    let ink = face::ink(look, backend, at as f32);
                    let far = (ink.r - red.r).abs() + (ink.g - red.g).abs() + (ink.b - red.b).abs();
                    assert!(
                        far > 0.12,
                        "{} {backend:?} at {at}% reads too close to danger ({far:.3})",
                        look.label()
                    );
                }
            }
        }
    }

    // Ikore Default Dark and High Contrast Dark remain invariant (raw dark stops).
    for profile in [&PROFILES[0], &PROFILES[5]] {
        let look = Look {
            profile,
            mode: ThemeMode::Dark,
        };
        assert_eq!(
            hex_of(face::ink(look, CliBackend::Antigravity, 0.0)),
            0x3f8dfc,
            "{}: Antigravity slice 0 must stay raw",
            look.label()
        );
        assert_eq!(
            hex_of(face::ink(look, CliBackend::Gemini, 0.0)),
            0xb877da,
            "{}: Gemini slice 0 must stay raw",
            look.label()
        );
        assert_eq!(
            hex_of(face::ink(look, CliBackend::Claude, 0.0)),
            0xe07f5c,
            "{}: Claude must stay raw",
            look.label()
        );
    }

    // Industrial, Modern, Compact and Comfortable Dark lift low-contrast slices on hover/card.
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[1],
                mode: ThemeMode::Dark
            },
            CliBackend::Antigravity,
            0.0
        )),
        0x4590fc
    );
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[2],
                mode: ThemeMode::Dark
            },
            CliBackend::Antigravity,
            0.0
        )),
        0x4b94fc
    );
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[2],
                mode: ThemeMode::Dark
            },
            CliBackend::Gemini,
            0.0
        )),
        0xba7bdb
    );
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[3],
                mode: ThemeMode::Dark
            },
            CliBackend::Antigravity,
            5.0 * 100.0 / 48.0
        )),
        0x508ef6
    );
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[4],
                mode: ThemeMode::Dark
            },
            CliBackend::Antigravity,
            0.0
        )),
        0x5097fc
    );
    assert_eq!(
        hex_of(face::ink(
            Look {
                profile: &PROFILES[4],
                mode: ThemeMode::Dark
            },
            CliBackend::Gemini,
            0.0
        )),
        0xba7bdb
    );

    // Claude is included in light-mode firming across every profile.
    for (profile, expected) in PROFILES
        .iter()
        .zip([0xb2441a, 0xa53f18, 0xb2441a, 0xb2441a, 0xac4119, 0xb9461a])
    {
        let look = Look {
            profile,
            mode: ThemeMode::Light,
        };
        let actual = hex_of(face::ink(look, CliBackend::Claude, 0.0));
        assert_ne!(actual, 0xc4582f, "{}: Claude was not firmed", look.label());
        assert_eq!(
            actual,
            expected,
            "{}: Claude expected #{expected:06x}, got #{actual:06x}",
            look.label()
        );
    }
}

#[test]
fn quota_ring_profile_switching_in_both_orders_has_no_cache_pollution() {
    use crate::appearance::profiles::{Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    let _guard = ThemeTestGuard::new();
    let sample_slices = [0usize, 5, 12, 21, 36, 48];
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let measure = |index: usize| -> Vec<u32> {
            let look = Look {
                profile: &PROFILES[index],
                mode,
            };
            profiles::set_active(look);
            let mut out = Vec::new();
            for backend in FACES {
                for slice in sample_slices {
                    let at = slice as f32 * 100.0 / 48.0;
                    out.push(hex_of(face::ink(look, backend, at)));
                }
            }
            out
        };

        let forward: Vec<Vec<u32>> = (0..PROFILES.len()).map(&measure).collect();
        let mut reverse: Vec<Vec<u32>> = (0..PROFILES.len()).rev().map(&measure).collect();
        reverse.reverse();
        assert_eq!(
            forward, reverse,
            "switching profiles in reverse order polluted quota ink cache in {mode:?}"
        );
        for index in [0, 1, 5, 0, 4, 2, 3, 1, 5, 4] {
            assert_eq!(
                measure(index),
                forward[index],
                "interleaved switch polluted cache for {} in {mode:?}",
                PROFILES[index].id()
            );
        }
        // Profiles with distinct grounds must not share cached inks.
        assert_ne!(
            forward[0], forward[1],
            "Default and Industrial must differ in {mode:?}"
        );
        assert_ne!(
            forward[1], forward[5],
            "Industrial and High Contrast must differ in {mode:?}"
        );
    }
}

#[gpui::test]
fn quota_ring_threshold_counts_and_reduced_motion_hold_across_profiles(cx: &mut TestAppContext) {
    use crate::appearance::profiles::{Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    let _theme = ThemeTestGuard::new();
    let _motion = MotionTestGuard::new();
    for look in [
        Look {
            profile: &PROFILES[1],
            mode: ThemeMode::Light,
        },
        Look {
            profile: &PROFILES[5],
            mode: ThemeMode::Dark,
        },
    ] {
        profiles::set_active(look);
        assert_eq!(codex(30.0).centre(), Centre::Empty);
        assert_eq!(codex(29.9).centre(), Centre::Count("29".into()));

        let mut one = demo(41.0);
        one.backends
            .retain(|quota| quota.backend == CliBackend::Claude);
        let cases: [(QuotaOverview, &[&'static str]); 4] = [
            (overview(vec![]), &[]),
            (one, &["quota-ring:claude"]),
            (
                demo(29.9),
                &[
                    "quota-ring:codex",
                    "quota-ring:claude",
                    "quota-ring:antigravity",
                ],
            ),
            (
                five(),
                &[
                    "quota-ring:codex",
                    "quota-ring:claude",
                    "quota-ring:antigravity",
                    "quota-ring:opencode",
                    "quota-ring:gemini",
                ],
            ),
        ];
        for (quota, selectors) in cases {
            let mut cx = cx.clone();
            crate::motion::set_qa_motion_override(Some(true));
            let before = frames_asked();
            let (model, visual) = open(&mut cx, quota);
            assert_eq!(
                frames_asked(),
                before,
                "{}: reduced motion asked for frames on open",
                look.label()
            );
            assert_eq!(
                visual.debug_bounds("quota-rings").is_some(),
                !selectors.is_empty(),
                "{}",
                look.label()
            );
            for selector in selectors {
                assert!(
                    visual.debug_bounds(selector).is_some(),
                    "{}: missing {selector}",
                    look.label()
                );
            }
            if selectors.contains(&"quota-ring:claude") {
                let claude = ring(visual, "claude");
                click(&model, visual, claude);
                assert_eq!(card(&model, visual), Some(CliBackend::Claude));
                assert_eq!(
                    frames_asked(),
                    before,
                    "{}: reduced motion asked for frames on card open",
                    look.label()
                );
            }
        }
    }
}
