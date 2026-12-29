//! The second set: the icons around the rail, with two or three pieces each (F28 4F, section 4.3).
//! Drawn for Ikore; each still drawing is the one the icon already had.

use super::Ease::{In, Lin, Out, Soft, Spring};
use super::{Clip, Motion, OPEN, Piece, REST, STILL, Scene};
use crate::animated_icon::ClickEffect;

/// The knot makes half a turn, and its loops light up one after the other.
pub(super) static PALETTE: Scene = Scene {
    slug: "palette",
    rest: r#"<path d="M8 4a3 3 0 1 0 0 6h8a3 3 0 1 0 0-6 3 3 0 0 0-3 3v10a3 3 0 1 0 3-3H8a3 3 0 1 0 3 3V7a3 3 0 0 0-3-3Z"/>"#,
    duration_ms: 620.,
    click: ClickEffect::TactilePop,
    group: Motion {
        r: &[(0., 0., Soft), (80., -12., Out), (400., 194., Soft), (520., 176., Soft), (620., 180., Soft)],
        s: &[(0., 1., Soft), (80., 0.9, Out), (300., 1.08, Soft), (480., 0.98, Soft), (620., 1., Soft)],
        ..REST
    },
    pieces: &[
        Piece {
            name: "knot",
            svg: r#"<path d="M8 4a3 3 0 1 0 0 6h8a3 3 0 1 0 0-6 3 3 0 0 0-3 3v10a3 3 0 1 0 3-3H8a3 3 0 1 0 3 3V7a3 3 0 0 0-3-3Z"/>"#,
            ..STILL
        },
        Piece {
            name: "lights 1",
            svg: r#"<path d="M8 5.6a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 1 0 0-2.8zM16 15.6a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 1 0 0-2.8z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion { o: &[(0., 0., Soft), (120., 0., Soft), (200., 1., Out), (300., 1., Soft), (430., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "lights 2",
            svg: r#"<path d="M16 5.6a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 1 0 0-2.8zM8 15.6a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 1 0 0-2.8z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion { o: &[(0., 0., Soft), (240., 0., Soft), (320., 1., Out), (420., 1., Soft), (560., 0., Soft)], ..REST },
            ..STILL
        },
    ],
};

/// The heart beats twice, and the beat writes itself behind a dot.
pub(super) static HEALTH: Scene = Scene {
    slug: "health",
    rest: r#"<path d="M12 20S3 14.2 3 8.5A4.8 4.8 0 0 1 12 5.7a4.8 4.8 0 0 1 9 2.8C21 14.2 12 20 12 20Z"/><path d="M6.5 12h2.5l1.4-2.8 2.2 5.2 1.4-2.4h3.5"/>"#,
    duration_ms: 680.,
    click: ClickEffect::PulseRipple,
    group: REST,
    pieces: &[
        Piece {
            name: "heart",
            svg: r#"<path d="M12 20S3 14.2 3 8.5A4.8 4.8 0 0 1 12 5.7a4.8 4.8 0 0 1 9 2.8C21 14.2 12 20 12 20Z"/>"#,
            motion: Motion {
                pivot: (12., 13.),
                s: &[(0., 1., Soft), (70., 0.93, Out), (170., 1.13, Out), (270., 0.97, Soft), (370., 1.09, Out), (490., 0.99, Soft), (600., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "trail",
            svg: r#"<path d="M6.5 12h2.5l1.4-2.8 2.2 5.2 1.4-2.4h3.5"/>"#,
            motion: Motion { o: &[(0., 1., Soft), (60., 0.2, Soft), (430., 0.2, Soft), (470., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "beat",
            svg: r#"<path d="M6.5 12h2.5l1.4-2.8 2.2 5.2 1.4-2.4h3.5"/>"#,
            clip: Some(Clip { x1: &[(0., -6., Soft), (60., 5.4, Soft), (440., 18.6, Lin), (460., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "dot",
            svg: r#"<circle cx="0" cy="0" r="1.7" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(60., 6.5, Soft), (440., 17.5, Lin)],
                y: &[(60., 12., Soft), (146., 12., Lin), (195., 9.2, Lin), (271., 14.4, Lin), (319., 12., Lin), (440., 12., Lin)],
                s: &[(60., 0.5, Soft), (110., 1., Out), (440., 1., Soft), (520., 0., In)],
                o: &[(0., 0., Soft), (60., 0., Soft), (75., 1., Soft), (490., 1., Soft), (520., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The bell swings and calms down, the clapper follows it late, and the sound leaves both sides.
pub(super) static BELL: Scene = Scene {
    slug: "bell",
    rest: r#"<path d="M6 9a6 6 0 0 1 12 0v4.5l1.8 2.5H4.2L6 13.5Z"/><path d="M9.5 19a2.5 2.5 0 0 0 5 0"/>"#,
    duration_ms: 720.,
    click: ClickEffect::RingConfirm,
    group: REST,
    pieces: &[
        Piece {
            name: "bell",
            svg: r#"<path d="M6 9a6 6 0 0 1 12 0v4.5l1.8 2.5H4.2L6 13.5Z"/>"#,
            motion: Motion {
                pivot: (12., 3.),
                r: &[(0., 0., Soft), (90., 17., Out), (220., -14., Soft), (350., 10., Soft), (470., -6., Soft), (590., 3., Soft), (700., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "clapper",
            svg: r#"<path d="M9.5 19a2.5 2.5 0 0 0 5 0"/>"#,
            motion: Motion {
                pivot: (12., 3.),
                r: &[(0., 0., Soft), (40., 0., Soft), (140., 22., Out), (280., -18., Soft), (410., 12., Soft), (530., -7., Soft), (640., 3., Soft), (720., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "left wave",
            svg: r#"<path d="M3.2 9.4A9 9 0 0 1 5.4 3.6"/>"#,
            born: true,
            motion: Motion {
                x: &[(200., 1.4, Soft), (420., -1., Out)],
                o: &[(0., 0., Soft), (200., 0., Soft), (250., 0.9, Soft), (320., 0.8, Soft), (420., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "right wave",
            svg: r#"<path d="M20.8 9.4A9 9 0 0 0 18.6 3.6"/>"#,
            born: true,
            motion: Motion {
                x: &[(70., -1.4, Soft), (290., 1., Out)],
                o: &[(0., 0., Soft), (70., 0., Soft), (120., 0.9, Soft), (190., 0.8, Soft), (290., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The side of the panel slides out, fills for a moment, and the arrow pushes it.
pub(super) static PANEL_OPEN: Scene = Scene {
    slug: "panel-open",
    rest: r#"<path d="M3 4h18v16H3zM15 4v16m-5-5-3-3 3-3"/>"#,
    duration_ms: 560.,
    click: ClickEffect::NudgeLeft,
    group: REST,
    pieces: &[
        Piece { name: "frame", svg: r#"<path d="M3 4h18v16H3z"/>"#, ..STILL },
        Piece {
            name: "side",
            svg: r#"<path d="M15 4v16"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (90., 1.4, Out), (260., -2.4, Soft), (390., 0.7, Soft), (500., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "arrow",
            svg: r#"<path d="M10 15l-3-3 3-3"/>"#,
            motion: Motion {
                x: &[(0., 0., Soft), (60., 1.2, Out), (220., -2., Out), (350., 0.6, Soft), (460., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "sheet",
            svg: r#"<path d="M16.4 5.4h3.2v13.2h-3.2z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (19.6, 12.),
                sx: &[(120., 0.2, Soft), (270., 1.5, Out), (390., 1., Soft)],
                o: &[(0., 0., Soft), (120., 0., Soft), (200., 0.55, Soft), (340., 0.5, Soft), (500., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The arrow pushes the side of the panel out of the way.
pub(super) static PANEL_CLOSE: Scene = Scene {
    slug: "panel-close",
    rest: r#"<path d="M3 4h18v16H3zM15 4v16M7 9l3 3-3 3"/>"#,
    duration_ms: 560.,
    click: ClickEffect::NudgeRight,
    group: REST,
    pieces: &[
        Piece { name: "frame", svg: r#"<path d="M3 4h18v16H3z"/>"#, ..STILL },
        Piece {
            name: "side",
            svg: r#"<path d="M15 4v16"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (110., -1., Out), (280., 3., Soft), (410., -0.7, Soft), (520., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "arrow",
            svg: r#"<path d="M7 9l3 3-3 3"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (60., -1.2, Out), (220., 2.2, Out), (350., -0.6, Soft), (460., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "sheet",
            svg: r#"<path d="M16.4 5.4h3.2v13.2h-3.2z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (19.6, 12.),
                sx: &[(60., 1., Soft), (300., 0.2, In)],
                o: &[(0., 0., Soft), (60., 0.5, Soft), (200., 0.5, Soft), (300., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The book leans, its pages lift, and its title is written again.
pub(super) static REPO: Scene = Scene {
    slug: "repo",
    rest: r#"<path d="M5 5q0-2 2-2h12v18H7q-2 0-2-2ZM5 19q0-2 2-2h12M9 7h5"/>"#,
    duration_ms: 640.,
    click: ClickEffect::TactilePop,
    group: Motion { pivot: (12., 21.), r: &[(0., 0., Soft), (110., -6., Out), (330., 4., Soft), (470., -1.5, Soft), (600., 0., Soft)], ..REST },
    pieces: &[
        Piece { name: "cover", svg: r#"<path d="M5 5q0-2 2-2h12v18H7q-2 0-2-2Z"/>"#, ..STILL },
        Piece {
            name: "pages",
            svg: r#"<path d="M5 19q0-2 2-2h12"/>"#,
            motion: Motion { y: &[(0., 0., Soft), (80., 0.6, Out), (230., -2., Out), (380., 0.5, Soft), (500., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "old title",
            svg: r#"<path d="M9 7h5"/>"#,
            motion: Motion { o: &[(0., 1., Soft), (90., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "title",
            svg: r#"<path d="M9 7h5"/>"#,
            motion: Motion { o: &[(0., 0., Soft), (199., 0., Soft), (200., 1., Soft)], ..REST },
            clip: Some(Clip { x1: &[(0., 6., Soft), (200., 7.6, Soft), (400., 15., Lin), (420., 32., Soft)], ..OPEN }),
            ..STILL
        },
    ],
};

/// A dot leaves the trunk, runs along the new branch, and the far node answers.
pub(super) static BRANCH: Scene = Scene {
    slug: "branch",
    rest: r#"<path d="M6 3v12m0 0q0-4 6-4t6-4M9 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM21 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"/>"#,
    duration_ms: 660.,
    click: ClickEffect::NudgeRight,
    group: REST,
    pieces: &[
        Piece { name: "trunk", svg: r#"<path d="M6 3v12"/>"#, ..STILL },
        Piece {
            name: "branch",
            svg: r#"<path d="M6 15q0-4 6-4t6-4"/>"#,
            motion: Motion { o: &[(0., 1., Soft), (90., 0.35, Soft), (330., 0.35, Soft), (430., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "near node",
            svg: r#"<path d="M9 18a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"/>"#,
            motion: Motion { pivot: (6., 18.), s: &[(0., 1., Soft), (70., 0.8, Out), (180., 1.2, Out), (290., 0.95, Soft), (380., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "far node",
            svg: r#"<path d="M21 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"/>"#,
            motion: Motion { pivot: (18., 5.), s: &[(0., 1., Soft), (330., 1., Soft), (375., 0.82, Out), (470., 1.26, Out), (570., 0.94, Soft), (660., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "dot",
            svg: r#"<circle cx="0" cy="0" r="1.8" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(100., 6., Soft), (150., 7., Lin), (215., 12., Lin), (290., 17., Lin), (330., 18., Lin)],
                y: &[(100., 15., Soft), (150., 12.4, Lin), (215., 11., Lin), (290., 9.4, Lin), (330., 7.4, Lin)],
                o: &[(0., 0., Soft), (100., 0., Soft), (115., 1., Soft), (325., 1., Soft), (345., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The triangle draws back, shoots forward and leaves two lines of speed behind it.
pub(super) static PLAY: Scene = Scene {
    slug: "play",
    rest: r#"<path d="M6 3l14 9-14 9z"/>"#,
    duration_ms: 520.,
    click: ClickEffect::NudgeRight,
    group: REST,
    pieces: &[
        Piece {
            name: "triangle",
            svg: r#"<path d="M6 3l14 9-14 9z"/>"#,
            motion: Motion {
                pivot: (6., 12.),
                x: &[(0., 0., Soft), (90., -1.8, Out), (230., 3., Out), (360., -0.6, Soft), (480., 0., Soft)],
                sx: &[(0., 1., Soft), (90., 0.88, Out), (230., 1.08, Out), (360., 0.98, Soft), (480., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "speed 1",
            svg: r#"<path d="M1 8.5h4"/>"#,
            born: true,
            motion: Motion {
                x: &[(130., 3., Soft), (330., -1.6, Out)],
                o: &[(0., 0., Soft), (130., 0., Soft), (165., 0.9, Soft), (240., 0.8, Soft), (330., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "speed 2",
            svg: r#"<path d="M0 15.5h5"/>"#,
            born: true,
            motion: Motion {
                x: &[(170., 3., Soft), (380., -1.8, Out)],
                o: &[(0., 0., Soft), (170., 0., Soft), (205., 0.9, Soft), (290., 0.8, Soft), (380., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The point of the i jumps and lands on its stem, and the circle answers.
pub(super) static INFO: Scene = Scene {
    slug: "info",
    rest: r#"<path d="M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 11v5m0-9v.3"/>"#,
    duration_ms: 560.,
    click: ClickEffect::RingConfirm,
    group: REST,
    pieces: &[
        Piece {
            name: "circle",
            svg: r#"<path d="M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0"/>"#,
            motion: Motion { s: &[(0., 1., Soft), (250., 1., Soft), (330., 1.07, Out), (440., 0.98, Soft), (540., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "stem",
            svg: r#"<path d="M12 11v5"/>"#,
            motion: Motion { pivot: (12., 16.), sy: &[(0., 1., Soft), (80., 0.8, Out), (180., 1.15, Out), (270., 0.78, In), (370., 1.1, Soft), (480., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "point",
            svg: r#"<path d="M12 7v.3"/>"#,
            motion: Motion { y: &[(0., 0., Soft), (70., 0.8, Out), (180., -2.4, Out), (270., 1.2, In), (370., -0.5, Soft), (470., 0., Soft)], ..REST },
            ..STILL
        },
    ],
};

/// The robot nods and blinks, its antenna sways, and the tip lights up.
pub(super) static BOT: Scene = Scene {
    slug: "bot",
    rest: r#"<path d="M6 6h12q3 0 3 3v8q0 3-3 3H6q-3 0-3-3V9q0-3 3-3ZM12 6V2m-4 9v4m8-4v4M1 11v4m22-4v4"/>"#,
    duration_ms: 680.,
    click: ClickEffect::TactilePop,
    group: Motion {
        pivot: (12., 20.),
        r: &[(0., 0., Soft), (120., -5., Out), (330., 5., Soft), (490., -2., Soft), (620., 0., Soft)],
        ..REST
    },
    pieces: &[
        Piece { name: "head", svg: r#"<path d="M6 6h12q3 0 3 3v8q0 3-3 3H6q-3 0-3-3V9q0-3 3-3ZM1 11v4m22-4v4"/>"#, ..STILL },
        Piece {
            name: "antenna",
            svg: r#"<path d="M12 6V2"/>"#,
            motion: Motion { pivot: (12., 6.), r: &[(0., 0., Soft), (120., 20., Out), (290., -22., Soft), (430., 13., Soft), (560., -5., Soft), (660., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "eyes",
            svg: r#"<path d="M8 11v4m8-4v4"/>"#,
            motion: Motion {
                pivot: (12., 13.),
                sy: &[(0., 1., Soft), (150., 1., Soft), (200., 0.1, In), (260., 1.1, Out), (330., 1., Soft), (400., 0.1, In), (460., 1.1, Out), (540., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "light",
            svg: r#"<circle cx="12" cy="1.6" r="1.9" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (12., 6.),
                r: &[(0., 0., Soft), (120., 20., Out), (290., -22., Soft), (430., 13., Soft), (560., -5., Soft), (660., 0., Soft)],
                o: &[(0., 0., Soft), (100., 0., Soft), (170., 1., Soft), (400., 1., Soft), (560., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The prompt pushes, the line is typed again, and a cursor blinks where it ends.
pub(super) static TERMINAL: Scene = Scene {
    slug: "terminal",
    rest: r#"<path d="M4 5l7 7-7 7m9 0h7"/>"#,
    duration_ms: 680.,
    click: ClickEffect::NudgeRight,
    group: REST,
    pieces: &[
        Piece {
            name: "prompt",
            svg: r#"<path d="M4 5l7 7-7 7"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (80., -1.4, Out), (210., 2.2, Out), (330., -0.6, Soft), (440., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "old line",
            svg: r#"<path d="M13 19h7"/>"#,
            motion: Motion { o: &[(0., 1., Soft), (110., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "line",
            svg: r#"<path d="M13 19h7"/>"#,
            motion: Motion { o: &[(0., 0., Soft), (199., 0., Soft), (200., 1., Soft)], ..REST },
            clip: Some(Clip { x1: &[(0., 10., Soft), (200., 11.6, Soft), (400., 21., Lin), (420., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "cursor",
            svg: r#"<path d="M0 14.6h2.2v5.2H0z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 17.),
                x: &[(200., 12.6, Soft), (400., 20.6, Lin)],
                o: &[(0., 0., Soft), (199., 0., Soft), (200., 1., Soft), (460., 1., Soft), (461., 0., Soft), (530., 0., Soft), (531., 1., Soft), (620., 1., Soft), (621., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The core lights up, and its pins answer on one side after the other.
pub(super) static CHIP: Scene = Scene {
    slug: "chip",
    rest: r#"<path d="M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3m-6 14v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3"/>"#,
    duration_ms: 720.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece { name: "board", svg: r#"<path d="M5 5h14v14H5z"/>"#, ..STILL },
        Piece {
            name: "core",
            svg: r#"<path d="M9 9h6v6H9z"/>"#,
            motion: Motion { s: &[(0., 1., Soft), (80., 0.72, Out), (210., 1.22, Out), (330., 0.93, Soft), (440., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "light",
            svg: r#"<path d="M10.2 10.2h3.6v3.6h-3.6z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion { s: &[(90., 0.3, Soft), (210., 1.2, Out), (420., 0.9, Soft)], o: &[(0., 0., Soft), (90., 0., Soft), (150., 1., Soft), (300., 0.8, Soft), (460., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "top pins",
            svg: r#"<path d="M9 2v3m6-3v3"/>"#,
            motion: Motion { y: &[(0., 0., Soft), (180., 0., Soft), (270., -1.8, Out), (370., 0.4, Soft), (450., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "right pins",
            svg: r#"<path d="M19 9h3m-3 6h3"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (260., 0., Soft), (350., 1.8, Out), (450., -0.4, Soft), (530., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "bottom pins",
            svg: r#"<path d="M9 19v3m6-3v3"/>"#,
            motion: Motion { y: &[(0., 0., Soft), (340., 0., Soft), (430., 1.8, Out), (530., -0.4, Soft), (610., 0., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "left pins",
            svg: r#"<path d="M2 9h3m-3 6h3"/>"#,
            motion: Motion { x: &[(0., 0., Soft), (420., 0., Soft), (510., -1.8, Out), (610., 0.4, Soft), (700., 0., Soft)], ..REST },
            ..STILL
        },
    ],
};

/// The eye looks to one side and the other, blinks, and a glint stays for a moment.
pub(super) static EYE: Scene = Scene {
    slug: "eye",
    rest: r#"<path d="M2 12q10-15 20 0-10 15-20 0ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"/>"#,
    duration_ms: 720.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "lids",
            svg: r#"<path d="M2 12q10-15 20 0-10 15-20 0Z"/>"#,
            motion: Motion { sy: &[(0., 1., Soft), (400., 1., Soft), (460., 0.6, In), (550., 1.08, Out), (640., 0.99, Soft), (720., 1., Soft)], ..REST },
            ..STILL
        },
        Piece {
            name: "iris",
            svg: r#"<path d="M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"/>"#,
            motion: Motion {
                x: &[(0., 0., Soft), (120., -3., Out), (210., -3., Soft), (340., 3., Out), (410., 3., Soft), (540., 0., Spring)],
                sy: &[(0., 1., Soft), (400., 1., Soft), (460., 0.6, In), (550., 1.05, Out), (640., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "glint",
            svg: r#"<circle cx="12" cy="12" r="1.3" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                x: &[(0., 0., Soft), (120., -3., Out), (210., -3., Soft), (340., 3., Out), (410., 3., Soft), (540., 0., Spring)],
                s: &[(60., 0.3, Soft), (160., 1.2, Out), (560., 1., Soft), (680., 0.2, In)],
                o: &[(0., 0., Soft), (60., 0., Soft), (110., 1., Soft), (590., 1., Soft), (680., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};
