#![allow(
    clippy::unwrap_used,
    reason = "A test fails at once when a drawing or an element is missing"
)]
//! What a live icon promises: the same drawing at rest, enough movement, and nothing asked of the
//! window while it stands still. The rail around the icons is tested in `rail_tests.rs`.

use std::collections::{BTreeSet, HashSet};

use gpui::{AssetSource as _, Image, ImageFormat, TestAppContext};

use super::*;

const HZ: f32 = 120.0;
/// Side of the pictures the tests compare.
const SIDE: usize = 192;

/// The drawings the app showed before the icons came alive (`anim/<clip>/f00.svg` at `674a936`).
/// The Workspace is the one that was meant to change (`F28-C4-4F-5`).
const BEFORE: [(LiveIcon, &str); 25] = [
    (
        LiveIcon::Home,
        r#"<path d="M3 10 12 3l9 7v10H15v-7H9v7H3Z" />"#,
    ),
    (LiveIcon::NewWork, r#"<path d="M5 12h14M12 5v14" />"#),
    (
        LiveIcon::Projects,
        r#"<path d="M3 6h7l2 2h9v12H3zM5 6V4h6l2 2h6" />"#,
    ),
    (
        LiveIcon::Forge,
        r#"<path d="M3 6h18l-2 5h-4l-2 3v3h4v2H6v-2h4v-3L7 11H4Z M8 3h9" />"#,
    ),
    (
        LiveIcon::Pulsations,
        r#"<path d="M2 12h5l3-8 4 16 3-8h5" />"#,
    ),
    (
        LiveIcon::Observatory,
        r#"<path d="M10 5 6 15m3 2 8-3m-4-8 5 5M14 5a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM8 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0ZM21 13a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z" />"#,
    ),
    (
        LiveIcon::Pipelines,
        r#"<path d="M3 3h6v6H3z M15 3h6v6h-6z M15 15h6v6h-6z M9 6h6M6 9v5q0 4 4 4h5" />"#,
    ),
    (
        LiveIcon::Logs,
        r#"<path d="M4 5h16M4 12h10M4 19h12M18 10l3 2-3 2" />"#,
    ),
    (
        LiveIcon::Learning,
        r#"<path d="M2 5q5-2 10 1 5-3 10-1v14q-5-2-10 1-5-3-10-1zM12 6v14" />"#,
    ),
    (
        LiveIcon::Companion,
        r#"<path d="M10 3Q9 11 2 12q7 1 8 9 1-8 8-9-7-1-8-9ZM19 2v6m-3-3h6m-2 12v4m-2-2h4" />"#,
    ),
    (
        LiveIcon::Notes,
        r#"<path d="M5 3h14v12l-6 6H5z M13 21v-6h6M8 8h7m-7 4h4" />"#,
    ),
    (
        LiveIcon::Settings,
        r#"<circle cx="12" cy="12" r="3" /><path d="M12 2v3m0 14v3M4.93 4.93l2.12 2.12m9.9 9.9 2.12 2.12M2 12h3m14 0h3M4.93 19.07l2.12-2.12m9.9-9.9 2.12-2.12" />"#,
    ),
    (
        LiveIcon::Palette,
        r#"<path d="M8 4a3 3 0 1 0 0 6h8a3 3 0 1 0 0-6 3 3 0 0 0-3 3v10a3 3 0 1 0 3-3H8a3 3 0 1 0 3 3V7a3 3 0 0 0-3-3Z" />"#,
    ),
    (
        LiveIcon::Health,
        r#"<path d="M12 20S3 14.2 3 8.5A4.8 4.8 0 0 1 12 5.7a4.8 4.8 0 0 1 9 2.8C21 14.2 12 20 12 20Z" /><path d="M6.5 12h2.5l1.4-2.8 2.2 5.2 1.4-2.4h3.5" />"#,
    ),
    (
        LiveIcon::Bell,
        r#"<path d="M6 9a6 6 0 0 1 12 0v4.5l1.8 2.5H4.2L6 13.5Z" /><path d="M9.5 19a2.5 2.5 0 0 0 5 0" />"#,
    ),
    (
        LiveIcon::PanelOpen,
        r#"<path d="M3 4h18v16H3zM15 4v16m-5-5-3-3 3-3" />"#,
    ),
    (
        LiveIcon::PanelClose,
        r#"<path d="M3 4h18v16H3zM15 4v16M7 9l3 3-3 3" />"#,
    ),
    (
        LiveIcon::Repo,
        r#"<path d="M5 5q0-2 2-2h12v18H7q-2 0-2-2ZM5 19q0-2 2-2h12M9 7h5" />"#,
    ),
    (
        LiveIcon::Branch,
        r#"<path d="M6 3v12m0 0q0-4 6-4t6-4M9 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM21 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z" />"#,
    ),
    (LiveIcon::Play, r#"<path d="M6 3l14 9-14 9z" />"#),
    (
        LiveIcon::Info,
        r#"<path d="M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 11v5m0-9v.3" />"#,
    ),
    (
        LiveIcon::Bot,
        r#"<path d="M6 6h12q3 0 3 3v8q0 3-3 3H6q-3 0-3-3V9q0-3 3-3ZM12 6V2m-4 9v4m8-4v4M1 11v4m22-4v4" />"#,
    ),
    (LiveIcon::Terminal, r#"<path d="M4 5l7 7-7 7m9 0h7" />"#),
    (
        LiveIcon::Chip,
        r#"<path d="M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3m-6 14v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3" />"#,
    ),
    (
        LiveIcon::Eye,
        r#"<path d="M2 12q10-15 20 0-10 15-20 0ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z" />"#,
    ),
];

fn alpha(markup: &str, raster: &impl Fn(String) -> Vec<u8>) -> Vec<u8> {
    let svg = document(markup, 0.0).replacen(
        r#"width="24" height="24""#,
        &format!(r#"width="{SIDE}" height="{SIDE}""#),
        1,
    );
    raster(svg)
}

/// Turns an SVG into its opacity, pixel by pixel, with the renderer of the window.
fn rasterizer(cx: &mut TestAppContext) -> impl Fn(String) -> Vec<u8> {
    let renderer = cx.update(|cx| cx.svg_renderer());
    move |svg| {
        let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes())
            .to_image_data(renderer.clone())
            .unwrap();
        let pixels = image.as_bytes(0).unwrap().as_chunks::<4>().0;
        pixels.iter().map(|pixel| pixel[3]).collect()
    }
}

/// The pieces at `t` as one drawing. A piece that a clip cuts is left out, so the drawing is only
/// whole when nothing of it depends on a clip.
fn drawn(scene: &Scene, t: f32) -> String {
    scene
        .frame(t, Mat::UNIT)
        .zip(scene.pieces)
        .filter(|(frame, _)| {
            frame
                .clip
                .is_none_or(|[x0, y0, x1, y1]| x0 <= 0.0 && y0 <= 0.0 && x1 >= GRID && y1 >= GRID)
        })
        .map(|(frame, piece)| {
            let [a, b, c, d, e, f] = frame.matrix.0;
            format!(
                r#"<g transform="matrix({a} {b} {c} {d} {e} {f})" opacity="{}">{}</g>"#,
                frame.opacity, piece.svg
            )
        })
        .collect()
}

/// Pixels that are ink in one picture and paper in the other. The edge of a stroke that is drawn
/// in two pieces differs by a shade; that is not a difference in the drawing.
fn different(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .filter(|(a, b)| a.abs_diff(**b) > 96)
        .count()
}

#[gpui::test]
fn an_icon_at_rest_is_the_drawing_the_app_already_had(cx: &mut TestAppContext) {
    let raster = rasterizer(cx);
    for (icon, before) in BEFORE {
        assert_eq!(
            alpha(icon.scene().rest, &raster),
            alpha(before, &raster),
            "{icon:?} changed at rest"
        );
    }
    let changed: Vec<_> = LiveIcon::ALL
        .into_iter()
        .filter(|icon| !BEFORE.iter().any(|(before, _)| before == icon))
        .collect();
    assert_eq!(changed, [LiveIcon::Workspace]);
    assert_ne!(
        alpha(LiveIcon::Workspace.scene().rest, &raster),
        alpha(LiveIcon::Projects.scene().rest, &raster),
        "the Workspace repeats the folder of Projects"
    );
}

#[gpui::test]
fn every_icon_starts_and_ends_on_its_still_drawing(cx: &mut TestAppContext) {
    let raster = rasterizer(cx);
    for icon in LiveIcon::ALL {
        let scene = icon.scene();
        let rest = alpha(scene.rest, &raster);
        assert!(rest.iter().any(|a| *a > 0), "{icon:?} is blank");
        for t in [0.0, scene.duration_ms] {
            let frame = alpha(&drawn(scene, t), &raster);
            let pixels = different(&rest, &frame);
            assert!(
                pixels <= SIDE * SIDE / 1000,
                "{icon:?} is {pixels} pixels away from its drawing at {t} ms"
            );
        }
        // In between it is something else.
        let middle = alpha(&drawn(scene, scene.duration_ms * 0.4), &raster);
        assert!(different(&rest, &middle) > SIDE, "{icon:?} does not move");
    }
}

fn key(frame: &PieceFrame) -> String {
    format!(
        "{:.3?}|{:.3}|{:.2?}",
        frame.matrix.0, frame.opacity, frame.clip
    )
}

#[test]
fn every_rail_icon_has_the_movement_the_plan_asks_for() {
    for icon in LiveIcon::rail() {
        let scene = icon.scene();
        assert!(
            (650.0..=800.0).contains(&scene.duration_ms),
            "{icon:?} lasts {} ms",
            scene.duration_ms
        );
        let start: Vec<_> = scene.frame(0.0, Mat::UNIT).map(|f| key(&f)).collect();
        let mut positions = HashSet::new();
        let mut moving = BTreeSet::new();
        for step in 0..=(scene.duration_ms * HZ / 1000.0) as usize {
            let t = step as f32 * 1000.0 / HZ;
            let frame: Vec<_> = scene.frame(t, Mat::UNIT).map(|f| key(&f)).collect();
            for (index, piece) in scene.pieces.iter().enumerate() {
                if frame[index] != start[index] {
                    moving.insert(piece.name);
                }
            }
            positions.insert(frame);
        }
        let keys = scene
            .pieces
            .iter()
            .flat_map(|piece| {
                let m = piece.motion;
                [m.x, m.y, m.r, m.s, m.sx, m.sy, m.kx, m.ky]
            })
            .map(<[_]>::len)
            .max()
            .unwrap();
        println!(
            "{icon:?}: {} ms, {} positions, {} pieces moving, {keys} keys",
            scene.duration_ms,
            positions.len(),
            moving.len()
        );
        assert!(positions.len() >= 60, "{icon:?}: {}", positions.len());
        assert!(moving.len() >= 3, "{icon:?}: {moving:?}");
        assert!(keys >= 5, "{icon:?}: {keys} keys in its main piece");
        assert!(
            scene.pieces.iter().any(|piece| piece.born),
            "{icon:?} has no piece that only exists while it plays"
        );
    }
}

/// The icons around the rail move less, and never only as one block.
#[test]
fn every_other_icon_moves_at_least_two_pieces() {
    for icon in LiveIcon::ALL {
        let scene = icon.scene();
        assert!(
            (500.0..=800.0).contains(&scene.duration_ms),
            "{icon:?} lasts {} ms",
            scene.duration_ms
        );
        let start: Vec<_> = scene.frame(0.0, Mat::UNIT).map(|f| key(&f)).collect();
        let mut moving = BTreeSet::new();
        for step in 1..100 {
            let t = scene.duration_ms * step as f32 / 100.0;
            for (index, frame) in scene.frame(t, Mat::UNIT).enumerate() {
                if key(&frame) != start[index] {
                    moving.insert(scene.pieces[index].name);
                }
            }
        }
        assert!(moving.len() >= 2, "{icon:?}: {moving:?}");
    }
}

#[test]
fn tracks_run_forward_and_pieces_have_a_name_of_their_own() {
    for icon in LiveIcon::ALL {
        let scene = icon.scene();
        let mut names = HashSet::new();
        let group = Piece {
            name: "group",
            motion: scene.group,
            ..STILL
        };
        for piece in scene.pieces.iter().chain([&group]) {
            assert!(names.insert(piece.name), "{icon:?}: {} twice", piece.name);
            let m = piece.motion;
            let clip = piece.clip.unwrap_or(OPEN);
            for track in [
                m.x, m.y, m.r, m.s, m.sx, m.sy, m.kx, m.ky, m.o, clip.x0, clip.x1, clip.y0, clip.y1,
            ] {
                assert!(
                    track.is_sorted_by(|a, b| a.0 <= b.0),
                    "{icon:?}: {} goes back in time",
                    piece.name
                );
                assert!(
                    track.last().is_none_or(|key| key.0 <= scene.duration_ms),
                    "{icon:?}: {} is cut by the end",
                    piece.name
                );
            }
            if piece.born {
                for t in [0.0, scene.duration_ms] {
                    assert_eq!(at(m.o, t, 1.0), 0.0, "{icon:?}: {} stays", piece.name);
                }
            }
        }
    }
}

#[test]
fn a_press_adds_to_the_movement_in_course() {
    let scene = LiveIcon::Forge.scene();
    let press = scene.click.matrix(0.3);
    assert_ne!(press, Mat::UNIT);
    for (alone, pressed) in scene.frame(260.0, Mat::UNIT).zip(scene.frame(260.0, press)) {
        assert_eq!(pressed.matrix, press.then(alone.matrix));
        assert_eq!(pressed.opacity, alone.opacity);
    }
}

#[test]
fn a_matrix_on_the_window_moves_the_same_point_as_on_the_grid() {
    let motion = LiveIcon::Projects.scene().pieces[3].motion;
    let (origin, unit) = ((100.0, 40.0), 1.5);
    for t in [0.0, 120.0, 240.0, 600.0] {
        let grid = motion.matrix(t);
        let window = grid.on_device(origin, unit);
        for (x, y) in [(0.0, 0.0), (12.0, 20.0), (21.0, 3.0)] {
            let [a, b, c, d, e, f] = grid.0;
            let moved = (a * x + c * y + e, b * x + d * y + f);
            let there = window.apply(point(px(origin.0 + unit * x), px(origin.1 + unit * y)));
            assert!((f32::from(there.x) - origin.0 - unit * moved.0).abs() < 1e-3);
            assert!((f32::from(there.y) - origin.1 - unit * moved.1).abs() < 1e-3);
        }
    }
}

#[gpui::test]
fn every_piece_has_a_picture_and_stray_paths_have_none(cx: &mut TestAppContext) {
    let raster = rasterizer(cx);
    let assets = crate::assets::IkoreAssets;
    for icon in LiveIcon::ALL {
        let scene = icon.scene();
        let rest = assets.load(&format!("live/{}/rest.svg", scene.slug));
        assert!(rest.unwrap().is_some());
        for (index, piece) in scene.pieces.iter().enumerate() {
            let path = format!("live/{}/{index}@40+10.svg", scene.slug);
            let svg = assets.load(&path).unwrap().unwrap();
            let text = String::from_utf8(svg.to_vec()).unwrap();
            assert!(text.contains(r#"viewBox="-6 -6 36 36""#), "{text}");
            // The margin holds the whole piece: a wider picture shows no more of it.
            let ink = |svg: String| raster(svg).into_iter().map(u64::from).sum::<u64>();
            let (near, far) = (
                ink(document(piece.svg, 6.0)),
                ink(document(piece.svg, 16.0)),
            );
            assert!(near > 0, "{icon:?}: {} is blank", piece.name);
            assert_eq!(near, far, "{icon:?}: {} is cut", piece.name);
        }
    }
    for path in [
        "live/home/99@40+10.svg",
        "live/home/0@0+10.svg",
        "live/home/0.svg",
        "live/nothing/rest.svg",
        "live/home/rest.png",
    ] {
        assert!(assets.load(path).unwrap().is_none(), "{path}");
    }
}
