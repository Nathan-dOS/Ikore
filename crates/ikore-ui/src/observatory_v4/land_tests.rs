#![allow(
    clippy::unwrap_used,
    reason = "A fixture that is wrong fails the test at once"
)]

use super::*;

fn folder(path: &str, symbols: u32, charted: u32) -> SurveyFolder {
    SurveyFolder {
        path: path.into(),
        symbols,
        charted,
    }
}

/// A workspace of crates, as this app is.
fn workspace() -> Vec<SurveyFolder> {
    vec![
        folder("crates/core/src", 40, 20),
        folder("crates/core/src/orchestration", 300, 210),
        folder("crates/core/src/persistence", 260, 200),
        folder("crates/core/src/persistence/rows", 40, 10),
        folder("crates/core/tests", 20, 0),
        folder("crates/ui/src/shell", 200, 90),
        folder("crates/ui/src/canvas", 180, 95),
        folder("crates/voice/src", 12, 1),
    ]
}

fn land(folders: &[SurveyFolder]) -> Land {
    let groups = groups(folders, &[], "shop");
    let plan = Plan::new(&groups);
    Land::new(&groups, plan)
}

#[test]
fn the_regions_are_the_folders_a_developer_would_name() {
    let groups = groups(&workspace(), &["docs/adr"], "shop");
    let names: Vec<&str> = groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["core", "ui", "voice", "docs"]);
    let core: Vec<&str> = groups[0]
        .leaves
        .iter()
        .map(|leaf| leaf.name.as_str())
        .collect();
    // `src` says nothing: what is right in it is the crate itself, and a folder inside another
    // counts for the one outside.
    assert_eq!(core, ["core", "orchestration", "persistence", "tests"]);
    let persistence = &groups[0].leaves[2];
    assert_eq!((persistence.symbols, persistence.charted), (300.0, 210.0));
    // Nobody measured a folder that only a note speaks of.
    assert_eq!(groups[3].leaves[0].symbols, 0.0);
}

#[test]
fn a_project_with_too_many_folders_joins_the_smallest() {
    let folders: Vec<SurveyFolder> = (0..60)
        .map(|index| folder(&format!("src/part{index:02}/deep"), 100 - index, 10))
        .collect();
    let groups = groups(&folders, &[], "shop");
    assert_eq!(
        groups.len(),
        MOST_TOPS,
        "sixty regions would be sixty names"
    );
    let last = &groups[MOST_TOPS - 1];
    assert_eq!(last.name, "47 smaller folders");
    assert_eq!(last.leaves.len(), MOST_LEAVES);
    let symbols: f32 = groups
        .iter()
        .flat_map(|group| &group.leaves)
        .map(|leaf| leaf.symbols)
        .sum();
    let whole: f32 = folders.iter().map(|folder| folder.symbols as f32).sum();
    assert_eq!(symbols, whole);
}

#[test]
fn a_project_with_nothing_still_has_a_sky() {
    let land = land(&[]);
    assert_eq!(land.tops.len(), 1);
    assert_eq!(land.tops[0].name, "shop");
    assert!(land.leaf_of("anywhere/at/all.rs").is_some());
}

#[test]
fn every_region_has_a_part_of_the_sky_and_its_name_is_inside() {
    let land = land(&workspace());
    // One crate has most of the code of the three, so it is opened: each part has a region.
    assert_eq!(land.tops.len(), 6);
    for leaf in &land.leaves {
        assert!(!leaf.cells.is_empty(), "{} has no room", leaf.name);
    }
    for top in &land.tops {
        let [x, y] = top.label;
        let (u, v) = (x / land.size[0] * 2.0 - 1.0, y / land.size[1] * 2.0 - 1.0);
        assert!(u * u + v * v < 1.0, "{} is out of the Sky", top.name);
    }
    // The oval never touches the frame: its rim would look cut.
    let columns = land.columns;
    let edge = |cell: &usize| cell.is_multiple_of(columns) || cell % columns == columns - 1;
    assert!(
        (0..land.owner.len())
            .filter(edge)
            .all(|cell| land.owner[cell] < 0)
    );
}

#[test]
fn a_note_stays_where_it_is_when_others_come() {
    let land = land(&workspace());
    let leaf = land
        .leaf_of("crates/core/src/orchestration/queue.rs")
        .unwrap();
    assert_eq!(land.leaves[leaf].name, "orchestration");
    let here = land.place_in(leaf, "con_1");
    assert_eq!(land.owner_at(here), Some(leaf));
    assert_eq!(land.place_in(leaf, "con_1"), here);
    assert_ne!(land.place_in(leaf, "con_2"), here);
}

#[test]
fn a_new_folder_moves_only_its_neighbours() {
    let before = land(&workspace());
    let mut folders = workspace();
    folders.push(folder("crates/core/src/quota", 90, 60));
    // More code in a folder that was there, too: the places do not follow the size of the code.
    folders[1].symbols = 900;
    let groups = groups(&folders, &[], "shop");
    let after = Land::new(&groups, before.plan.following(&groups));

    let site = |land: &Land, path: &str| {
        let mut all = land.plan.leaves.iter();
        all.find(|(_, site)| site.path == path).unwrap().1.clone()
    };
    for path in ["crates/ui/src/shell", "crates/ui/src/canvas"] {
        assert_eq!(site(&before, path), site(&after, path), "{path}");
    }
    assert_eq!(
        before.plan.leaves.len() + 1,
        after.plan.leaves.len(),
        "the new folder has a place"
    );
    // A note of a region nobody touched does not move at all.
    let old = before.leaf_of("crates/ui/src/shell").unwrap();
    let new = after.leaf_of("crates/ui/src/shell").unwrap();
    assert_eq!(before.place_in(old, "con_7"), after.place_in(new, "con_7"));
}

#[test]
fn the_places_are_kept_between_two_openings() {
    let plan = land(&workspace()).plan;
    let text = plan.to_text();
    assert_eq!(Plan::from_text(&text), Some(plan.clone()));
    let groups = groups(&workspace(), &[], "shop");
    assert_eq!(plan.following(&groups), plan);
    for broken in [
        "",
        "{}",
        r#"{"v":2}"#,
        r#"{"v":1,"size":[0,0],"tops":[],"leaves":[]}"#,
    ] {
        assert_eq!(Plan::from_text(broken), None, "{broken}");
    }
}

#[test]
fn a_region_with_stars_shines_more_than_a_dark_one() {
    let bright = land(&[folder("src/a", 200, 200)]);
    let dark = land(&[folder("src/a", 200, 0)]);
    let light = |land: &Land| -> u64 {
        let picture = Pictures::new(land, 0.1).light;
        let bytes = picture.as_bytes(0).unwrap();
        bytes.iter().skip(3).step_by(4).map(|a| u64::from(*a)).sum()
    };
    assert!(light(&bright) > light(&dark) * 3);
}

#[test]
fn the_sky_thins_out_around_its_edge_instead_of_ending() {
    let land = land(&workspace());
    let reach = |at: Point2| {
        let x = at[0] / land.size[0] * 2.0 - 1.0;
        let y = at[1] / land.size[1] * 2.0 - 1.0;
        x.hypot(y)
    };
    // How much dust there is on a ring, on average.
    let ring = |from: f32, to: f32| {
        let within = (0..land.owner.len())
            .filter(|cell| land.owner[*cell] >= 0)
            .map(|cell| {
                let x = (cell % land.columns) as f32 * CELL + CELL * 0.5;
                let y = (cell / land.columns) as f32 * CELL + CELL * 0.5;
                ([x, y], land.thick[cell])
            });
        let all: Vec<f32> = within
            .chain(land.past.iter().map(|(at, _, left)| (*at, *left)))
            .filter(|(at, _)| (from..to).contains(&reach(*at)))
            .map(|(_, left)| left)
            .collect();
        all.iter().sum::<f32>() / all.len().max(1) as f32
    };
    let rings = [0.0, 0.6, 0.75, 0.85, 0.95, 1.05, 1.15];
    let dust: Vec<f32> = rings
        .windows(2)
        .map(|pair| ring(pair[0], pair[1]))
        .collect();
    assert!(dust[0] > 0.99, "{dust:?}");
    assert!(
        dust.windows(2).all(|pair| pair[1] < pair[0] + 0.01),
        "less and less: {dust:?}"
    );
    assert!(
        dust.windows(2).all(|pair| pair[0] - pair[1] < 0.45),
        "and never at once: {dust:?}"
    );
    assert!(land.past.iter().all(|(at, _, _)| reach(*at) < 1.35));

    // The borders of the regions are gone by the time they get there.
    let strongest = |from: f32| {
        land.borders
            .iter()
            .flatten()
            .filter(|(at, _)| reach(*at) > from)
            .map(|(_, strength)| *strength)
            .fold(0.0, f32::max)
    };
    assert!(strongest(0.0) == 1.0 && strongest(0.99) < 0.35);
}
