#![allow(
    clippy::unwrap_used,
    reason = "A fixture that is wrong fails the test at once"
)]

use ikore_core::sky_survey::{SurveyFolder, SurveyLine, SurveyNote};

use super::super::land::{Plan, groups};
use super::*;

fn star(id: &str, kind: &str, state: SkyStarState, path: Option<&str>) -> SurveyStar {
    SurveyStar {
        id: id.into(),
        kind: kind.into(),
        text: format!("What {id} says."),
        heading: "Stars".into(),
        state,
        base: None,
        path: path.map(str::to_owned),
        symbol: None,
        line: None,
        renamed_to: None,
        lines: Vec::new(),
    }
}

fn note(id: &str, kind: &str, region: Option<&str>, stars: Vec<SurveyStar>) -> SurveyNote {
    SurveyNote {
        id: id.into(),
        title: format!("Note {id}"),
        kind: kind.into(),
        path: format!("{id}.md"),
        region: region.map(str::to_owned),
        stars,
        change: NoteChange::Same,
    }
}

fn galaxy(notes: Vec<SurveyNote>, lines: Vec<SurveyLine>, reads: &[(&str, f32)]) -> Galaxy {
    let folders = ["src/orders", "src/payments"].map(|path| SurveyFolder {
        path: path.into(),
        symbols: 40,
        charted: 20,
    });
    let groups = groups(&folders, &[], "shop");
    let land = Arc::new(Land::new(&groups, Plan::new(&groups)));
    let pictures = Pictures::new(&land, 0.02);
    let reads = reads
        .iter()
        .map(|(id, count)| ((*id).to_owned(), *count))
        .collect();
    let survey = SkySurvey {
        project_id: "p".into(),
        notes,
        lines,
        ..Default::default()
    };
    Galaxy::chart("shop", survey, &reads, land, pictures)
}

fn line(from: u32, to: u32) -> SurveyLine {
    SurveyLine {
        from,
        to,
        kind: "link".into(),
    }
}

fn plain(id: &str) -> SurveyNote {
    note(id, "component", Some("src/orders"), Vec::new())
}

#[test]
fn a_note_lives_in_the_region_it_says_or_where_its_stars_point() {
    let there = |path| star("s", "behavior", SkyStarState::Verified, Some(path));
    let galaxy = galaxy(
        vec![
            note("said", "component", Some("src/payments/"), Vec::new()),
            note(
                "shown",
                "feature",
                None,
                vec![
                    there("src/payments/card.rs"),
                    there("src/payments/tax.rs"),
                    there("src/orders/cart.rs"),
                ],
            ),
        ],
        Vec::new(),
        &[],
    );
    let region = |id: &str| {
        let note = &galaxy.notes[galaxy.find(id).unwrap()];
        galaxy.land.leaves[note.leaf].name.clone()
    };
    assert_eq!(region("said"), "payments");
    assert_eq!(region("shown"), "payments");
}

#[test]
fn the_notes_that_matter_shine_more() {
    let mut notes: Vec<SurveyNote> = (0..6).map(|index| plain(&format!("n{index}"))).collect();
    notes.push(note("center", "hub", Some("src/orders"), Vec::new()));
    let lines = (1..6).map(|other| line(0, other)).collect();
    let quiet = galaxy(notes.clone(), lines, &[]);
    let light = |galaxy: &Galaxy, id: &str| galaxy.notes[galaxy.find(id).unwrap()].light;
    assert_eq!(light(&quiet, "center"), 1.0);
    assert!(light(&quiet, "n0") > light(&quiet, "n1"));
    assert_eq!(quiet.notes[quiet.find("center").unwrap()].rank, 0.0);
    // What agents read counts as well.
    let read = galaxy(notes, Vec::new(), &[("n3", 12.0), ("n4", 1.0)]);
    assert!(light(&read, "n3") > light(&read, "n4"));
    assert!(light(&read, "n4") > light(&read, "n5"));
    // Every note has a place of its own by its light.
    let mut ranks: Vec<f32> = read.notes.iter().map(|note| note.rank).collect();
    ranks.sort_by(f32::total_cmp);
    ranks.dedup();
    assert_eq!(ranks.len(), read.notes.len());
}

#[test]
fn a_line_is_seen_from_both_ends_and_what_needs_repair_comes_first() {
    let with = |id: &str, states: &[SkyStarState]| {
        let stars = states
            .iter()
            .enumerate()
            .map(|(index, state)| star(&format!("{id}-{index}"), "test", *state, None))
            .collect();
        note(id, "component", Some("src/orders"), stars)
    };
    use SkyStarState::{Pending, Quarantined, Stale, Verified};
    let galaxy = galaxy(
        vec![
            with("fine", &[Verified, Pending]),
            with("one", &[Stale]),
            with("two", &[Stale, Quarantined, Verified]),
            with("three", &[Stale]),
        ],
        vec![line(0, 1)],
        &[],
    );
    assert!(galaxy.notes[0].ties[0].out && !galaxy.notes[1].ties[0].out);
    // The one with more to repair comes first.
    assert_eq!(galaxy.broken[0], 2);
    assert_eq!(galaxy.broken.len(), 3);
    assert_eq!(galaxy.worst_folder(), Some(("orders", 3)));
    assert_eq!((galaxy.stars, galaxy.notes[0].pending), (7, 1));
}

#[test]
fn a_figure_is_always_the_same_and_a_new_star_moves_only_its_arm() {
    let of = |kinds: &[&str]| {
        let stars = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| star(&index.to_string(), kind, SkyStarState::Verified, None))
            .collect();
        let galaxy = galaxy(vec![note("a", "component", None, stars)], Vec::new(), &[]);
        Figure::of(&galaxy.notes[0])
    };
    let figure = of(&["behavior", "behavior", "test", "gotcha"]);
    assert_eq!(figure, of(&["behavior", "behavior", "test", "gotcha"]));
    let grown = of(&["behavior", "behavior", "test", "gotcha", "gotcha"]);
    assert_eq!(figure.dots[0].from, grown.dots[0].from);
    assert_eq!(figure.dots[2].from, grown.dots[2].from);
    // An arm for each kind, and each Star hangs from the one before it.
    let hangs: Vec<Option<usize>> = figure.dots.iter().map(|dot| dot.parent).collect();
    assert_eq!(hangs, [None, Some(0), None, None]);
}

#[test]
fn a_note_with_many_stars_still_has_a_figure_that_can_be_read() {
    let stars = (0..60)
        .map(|index| star(&index.to_string(), "behavior", SkyStarState::Verified, None))
        .collect();
    let galaxy = galaxy(vec![note("a", "component", None, stars)], Vec::new(), &[]);
    let figure = Figure::of(&galaxy.notes[0]);
    assert!(figure.reach < STEP * 16.0, "{}", figure.reach);
    let mut turns: Vec<usize> = figure.dots.iter().map(|dot| dot.turn).collect();
    turns.sort_unstable();
    assert_eq!(turns, (0..60).collect::<Vec<_>>());
    for (index, a) in figure.dots.iter().enumerate() {
        for b in &figure.dots[index + 1..] {
            let away = (a.from[0] - b.from[0]).hypot(a.from[1] - b.from[1]);
            assert!(away > STEP * 0.4, "two Stars are on each other: {away}");
        }
    }
}

#[test]
fn the_percentage_never_says_everything_before_it_is() {
    assert_eq!(percent(0.999), "99%");
    assert_eq!(percent(1.0), "100%");
    assert_eq!(percent(0.46), "46%");
    assert_eq!(percent(0.0), "0%");
}
