#![allow(
    clippy::unwrap_used,
    reason = "A fixture that is wrong fails the test at once"
)]

use gpui::{point, px, size};

use super::demo::{Demo, PROJECT, RUN, STORE, ZOOM};
use super::*;

/// The noon of the prototype.
const NOON: Ms = 1_797_000_000_000;

fn sky(project: &str, branch: Option<&str>) -> ObservatoryV4 {
    let demo = Demo::new(400, NOON);
    let mut state = ObservatoryV4 {
        project_id: Some(project.to_owned()),
        galaxy: demo.galaxy(project, branch),
        branch: branch.map(str::to_owned),
        readers: Rc::new(demo.readers(project, NOON)),
        demo: Some(demo),
        fixed_now: Some(NOON),
        ..Default::default()
    };
    state.bounds.set(Bounds {
        origin: point(px(0.0), px(0.0)),
        size: size(px(1_000.0), px(700.0)),
    });
    let galaxy = state.galaxy.clone().unwrap();
    state
        .pilot
        .hold(Camera::whole(galaxy.land.size, state.screen()));
    state.look_up(state.clock);
    state
}

/// Lets time pass until everything that moves is over.
fn rest(state: &mut ObservatoryV4, from: Instant) -> Instant {
    let mut at = from;
    for _ in 0..600 {
        at += Duration::from_millis(16);
        if !state.advance(at) {
            break;
        }
    }
    at
}

#[test]
fn from_far_away_only_the_brightest_show_and_getting_closer_shows_more() {
    assert!(faintest(10_000, 1.0) < 0.05);
    assert!(faintest(10_000, 2.0) > faintest(10_000, 1.0) * 3.9);
    assert_eq!(faintest(200, 1.0), 1.2);
    assert_eq!(shown(0.1, 0.5), 1.0);
    assert_eq!(shown(0.6, 0.5), 0.0);
    assert!(shown(0.45, 0.5) > 0.0 && shown(0.45, 0.5) < 1.0);
}

#[test]
fn a_full_sky_draws_as_much_as_a_small_one() {
    for count in [400, 3_000] {
        let demo = Demo::new(count, NOON);
        let mut state = sky(PROJECT, None);
        state.galaxy = demo.galaxy(PROJECT, None);
        state.look_up(state.clock);
        assert!(state.seen.len() < 460, "{count}: {}", state.seen.len());
    }
}

#[test]
fn the_animations_give_way_only_when_the_sky_is_full() {
    let easy = Ease::of(300);
    assert_eq!((easy.time, easy.growing), (1.0, MOST_LINES));
    let full = Ease::of(4_000);
    assert!(full.time < 0.35 && full.growing < 200 && full.halos < easy.halos);
}

#[test]
fn a_note_opens_and_gives_the_very_same_place_back() {
    motion::set_app_reduced_motion(false);
    let mut state = sky(PROJECT, None);
    let start = Instant::now();
    state.zoom_by(1.7, Some([620.0, 210.0]));
    let mut at = rest(&mut state, start);
    let place = state.pilot.camera;

    state.open(3, at);
    assert_eq!(state.open_note(), Some(3));
    assert_eq!(state.panel_tab, PanelTab::Note);
    at = rest(&mut state, at);
    let galaxy = state.galaxy.clone().unwrap();
    let near = state.pilot.camera;
    assert!((near.at[0] - galaxy.notes[3].at[0]).abs() < 0.5);
    assert!(near.k > place.k);
    // From a note to the one it is tied to, the way back is still the first place.
    let tied = galaxy.notes[3].ties[0].note;
    state.open(tied, at);
    at = rest(&mut state, at);
    assert_eq!(state.open_note(), Some(tied));

    state.leave_note(at, true);
    rest(&mut state, at);
    assert!(state.focus.is_none());
    let back = state.pilot.camera;
    assert!(
        (back.at[0] - place.at[0]).abs() < 0.01,
        "{back:?} {place:?}"
    );
    assert!((back.at[1] - place.at[1]).abs() < 0.01);
    assert!((back.k - place.k).abs() < 0.0001);
}

#[test]
fn going_far_from_a_note_ends_the_focus() {
    let mut state = sky(PROJECT, None);
    let mut at = Instant::now();
    state.open(5, at);
    at = rest(&mut state, at);
    state.zoom_by(0.2, None);
    rest(&mut state, at);
    assert!(state.focus.is_none());
    assert_eq!(state.panel_tab, PanelTab::Sky);
}

#[test]
fn what_asks_for_someone_shows_from_any_distance() {
    let state = sky(PROJECT, None);
    let galaxy = state.galaxy.clone().unwrap();
    assert!(!galaxy.broken.is_empty());
    for note in &galaxy.broken {
        assert!(
            state.seen.iter().any(|seen| seen.note == *note),
            "{}",
            galaxy.notes[*note].title
        );
    }
}

#[test]
fn what_an_execution_read_keeps_its_order_and_dims_the_rest() {
    let mut state = sky(PROJECT, None);
    state.read_with(RUN, Instant::now());
    let reading = state.reading.clone().unwrap();
    let galaxy = state.galaxy.clone().unwrap();
    let reader = state.reader().unwrap();
    let marks: Vec<&str> = reader.marks.iter().map(|mark| mark.note.as_str()).collect();
    let notes: Vec<&str> = reading
        .notes
        .iter()
        .map(|note| galaxy.notes[*note].id.as_str())
        .collect();
    assert_eq!(marks, notes);
    let other = (0..galaxy.notes.len())
        .find(|note| !reading.set.contains(note))
        .unwrap();
    assert_eq!(state.dim(reading.notes[0], 0.0), 1.0);
    assert!(state.dim(other, 0.0) < 0.25);
    // The agent has the last one in front.
    assert_eq!(state.live()[0].0, *reading.notes.last().unwrap());
}

#[test]
fn a_new_reading_of_the_same_sky_keeps_what_is_open() {
    let mut state = sky(PROJECT, None);
    let at = Instant::now();
    state.open(9, at);
    state.choose_star(Some(1), at);
    let galaxy = state.galaxy.clone().unwrap();
    let (note, star) = (
        galaxy.notes[9].id.clone(),
        galaxy.notes[9].stars[1].id.clone(),
    );
    state.show(Demo::new(400, NOON).galaxy(PROJECT, None).unwrap());
    let now = state.galaxy.clone().unwrap();
    let open = &now.notes[state.open_note().unwrap()];
    assert_eq!(open.id, note);
    assert_eq!(open.stars[state.star.unwrap()].id, star);
    assert_eq!(state.panel_tab, PanelTab::Star);
    // Another project is another Sky.
    state.show(Demo::new(400, NOON).galaxy(STORE, None).unwrap());
    assert!(state.focus.is_none() && state.star.is_none());
    assert_eq!(state.panel_tab, PanelTab::Sky);
}

#[test]
fn another_branch_shows_what_is_new_and_what_changed() {
    let state = sky(PROJECT, Some(ZOOM));
    let galaxy = state.galaxy.clone().unwrap();
    let count = |change| {
        let notes = galaxy.notes.iter();
        notes.filter(|note| note.change == change).count()
    };
    assert_eq!((count(NoteChange::New), count(NoteChange::Changed)), (4, 2));
    assert_eq!(galaxy.gone, 1);
    // Nobody measured it, and no agent of this branch reads it.
    assert_eq!(galaxy.charted(), None);
    assert!(state.live().is_empty());
    for (place, note) in galaxy.notes.iter().enumerate() {
        if note.change != NoteChange::Same {
            assert!(state.seen.iter().any(|seen| seen.note == place));
        }
    }
}

#[test]
fn the_search_finds_regions_first_and_dims_the_rest() {
    let mut state = sky(PROJECT, None);
    state.look_for("quota");
    assert!(matches!(state.search.results[0], Found::Region(_)));
    assert!(!state.search.hits.is_empty());
    let galaxy = state.galaxy.clone().unwrap();
    let other = (0..galaxy.notes.len())
        .find(|note| !state.search.hits.contains(note))
        .unwrap();
    assert!(state.dim(other, 0.0) < 0.2);
    state.look_for("nothing is called this");
    assert!(state.search.results.is_empty() && state.search.open);
    state.look_for("");
    assert_eq!(state.dim(other, 0.0), 1.0);
}

#[test]
fn the_pointer_finds_the_notes_and_the_stars_of_the_one_that_is_open() {
    let mut state = sky(PROJECT, None);
    let galaxy = state.galaxy.clone().unwrap();
    let screen = state.screen();
    let bright = state.seen.iter().map(|seen| seen.note).next().unwrap();
    let place = state
        .pilot
        .camera
        .to_screen(galaxy.notes[bright].at, screen);
    assert!(matches!(state.hit(place), Some(Hover::Note(_))));

    let at = Instant::now();
    state.open(bright, at);
    rest(&mut state, at);
    let focus = state.focus.clone().unwrap();
    let middle = galaxy.notes[bright].at;
    let dot = focus.figure.dots[0].from;
    let place = state
        .pilot
        .camera
        .to_screen([middle[0] + dot[0], middle[1] + dot[1]], screen);
    assert_eq!(state.hit(place), Some(Hover::Star(0)));
}

#[test]
fn nothing_of_the_sky_that_left_is_under_the_pointer() {
    let mut state = sky(PROJECT, None);
    state.labels.borrow_mut().push(Label {
        area: [0.0, 0.0, 1_000.0, 700.0],
        names: Hover::Region(RegionId::Top(99)),
    });
    state.record = Some((String::from("con"), NoteRecord::default()));
    let there = state.demo.as_ref().unwrap().galaxy(PROJECT, Some(ZOOM));
    state.show(there.unwrap());
    // Its notes and its names are only known again once it is drawn.
    assert_eq!(state.hit([500.0, 350.0]), None);
    assert!(state.seen.is_empty());
    // And a note says something else on another branch.
    assert!(state.record.is_none());
}

#[test]
fn a_reading_that_is_gone_is_let_go() {
    let mut state = sky(PROJECT, None);
    state.read_with(RUN, Instant::now());
    assert!(state.reading.is_some());
    state.readers = Rc::default();
    state.show(Demo::new(60, NOON).galaxy(PROJECT, None).unwrap());
    assert!(
        state.reading.is_none(),
        "its places were of the Sky that left"
    );
}

#[test]
fn the_row_of_a_project_never_takes_the_numbers_of_another_branch() {
    let mut state = ObservatoryV4::default();
    state.show(Demo::new(60, NOON).galaxy(PROJECT, None).unwrap());
    assert!(state.charted_of(PROJECT).is_some());
    assert_eq!(state.charted_of(STORE), None);
    // An indexed branch has numbers of its own.
    state.branch = Some("release".into());
    assert_eq!(state.charted_of(PROJECT), None);
}

#[test]
fn observatory_sky_stays_night_and_panel_cards_follow_profile_corners() {
    use gpui::{Refineable, Style, Styled};

    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::appearance::surface_tests::contrast;
    use crate::theme::{ThemeMode, ThemeTestGuard, night};

    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            // The Sky remains night in both Dark and Light across every profile.
            assert_eq!(night::ground(), gpui::rgb(0x03050b), "{}", look.label());
            assert_eq!(night::plate(), gpui::rgba(0x090d_15ee), "{}", look.label());
            let plate = gpui::rgb(0x090d15);
            for primary in [
                night::text(),
                night::title(),
                night::amber_text(),
                night::trail_text(),
            ] {
                assert!(
                    contrast(primary, night::ground()) >= 7.0,
                    "{}: primary sky label contrast too low on ground",
                    look.label()
                );
                assert!(
                    contrast(primary, plate) >= 7.0,
                    "{}: primary sky label contrast too low on plate",
                    look.label()
                );
            }
            for secondary in [
                night::text_soft(),
                night::text_muted(),
                night::text_code(),
                night::amber(),
                night::live(),
                night::name(),
                night::about(),
            ] {
                assert!(
                    contrast(secondary, night::ground()) >= 4.5,
                    "{}: sky label contrast too low on ground",
                    look.label()
                );
                assert!(
                    contrast(secondary, plate) >= 4.5,
                    "{}: sky label contrast too low on plate",
                    look.label()
                );
            }

            // Overlaid panel cards follow profile card corners.
            let mut card = panel::next_card();
            let mut style = Style::default();
            style.refine(card.style());
            assert_eq!(
                style.corner_radii.top_left,
                px(profile.shape.card_radius).into(),
                "{}: next_card must follow profile card_radius",
                look.label()
            );
        }
    }
}
