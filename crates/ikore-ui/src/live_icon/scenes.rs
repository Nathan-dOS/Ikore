//! The timelines, scene by scene. Ported number by number from the approved prototype
//! (`Prototipo-v4-Icones-e-Cota.html`), so this file keeps one track per line.

use super::Ease::{In, Lin, Out, Soft, Spring};
use super::{Clip, Motion, OPEN, Piece, REST, STILL, Scene};
use crate::animated_icon::ClickEffect;

/// The roof jumps, the door opens, a light goes on inside, and the house squashes when the roof lands.
pub(super) static HOME: Scene = Scene {
    slug: "home",
    rest: r#"<path d="M3 10 12 3l9 7v10H15v-7H9v7H3Z"/>"#,
    duration_ms: 760.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "house",
            svg: r#"<path d="M3 10v10h6v-7h6v7h6V10"/>"#,
            motion: Motion {
                pivot: (12., 20.),
                sx: &[(0., 1., Soft), (340., 1., Soft), (415., 1.06, Out), (520., 0.975, Soft), (640., 1.01, Soft), (760., 1., Soft)],
                sy: &[(0., 1., Soft), (80., 0.96, Out), (200., 1.04, Out), (340., 1., Soft), (415., 0.84, Out), (520., 1.06, Soft), (620., 0.985, Soft), (760., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "roof",
            svg: r#"<path d="M3 10 12 3l9 7"/>"#,
            motion: Motion {
                pivot: (12., 9.),
                y: &[(0., 0., Soft), (80., 0.8, Out), (235., -4.6, Out), (270., -4.6, Soft), (405., 1.7, In), (520., -0.8, Soft), (630., 0.25, Soft), (760., 0., Soft)],
                r: &[(0., 0., Soft), (80., 0., Soft), (240., -9., Out), (405., 3., In), (520., -1.2, Soft), (650., 0.4, Soft), (760., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "door",
            svg: r#"<path d="M9 13l4.6 1.8v6.5L9 20"/>"#,
            born: true,
            motion: Motion {
                pivot: (9., 16.),
                sx: &[(130., 0., Soft), (310., 1., Spring), (520., 1., Soft), (680., 0., In)],
                o: &[(0., 0., Soft), (130., 0., Soft), (160., 1., Soft), (650., 1., Soft), (680., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "light",
            svg: r#"<path d="M10 14h4v6h-4z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                o: &[(0., 0., Soft), (200., 0., Soft), (300., 0.55, Out), (360., 0.4, Soft), (430., 0.6, Soft), (520., 0.5, Soft), (640., 0., In)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The plus turns past the point, its arms stretch one at a time, and four sparks leave the tips.
pub(super) static NEW_WORK: Scene = Scene {
    slug: "new-work",
    rest: r#"<path d="M5 12h14M12 5v14"/>"#,
    duration_ms: 700.,
    click: ClickEffect::TwistSnap,
    group: Motion {
        r: &[(0., 0., Soft), (80., -14., Out), (330., 106., Soft), (460., 82., Soft), (580., 93., Soft), (700., 90., Soft)],
        s: &[(0., 1., Soft), (80., 0.9, Out), (300., 1.06, Soft), (460., 1., Soft), (700., 1., Soft)],
        ..REST
    },
    pieces: &[
        Piece {
            name: "arm 1",
            svg: r#"<path d="M5 12h14"/>"#,
            motion: Motion {
                sx: &[(0., 1., Soft), (110., 0.84, Out), (270., 1.3, Out), (400., 0.9, Soft), (520., 1.05, Soft), (620., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "arm 2",
            svg: r#"<path d="M12 5v14"/>"#,
            motion: Motion {
                sy: &[(0., 1., Soft), (80., 1., Soft), (180., 0.84, Out), (360., 1.3, Out), (490., 0.9, Soft), (600., 1.05, Soft), (700., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 1",
            svg: r#"<path d="M12 2.4V.6"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (12., 3.),
                x: &[(300., 0., Soft), (530., 0., Out)],
                y: &[(300., 2.2, Soft), (530., -1.9, Out)],
                s: &[(300., 0.5, Soft), (390., 1.1, Out), (530., 0.3, In)],
                o: &[(0., 0., Soft), (300., 0., Soft), (330., 1., Soft), (430., 1., Soft), (530., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 2",
            svg: r#"<path d="M21.6 12h1.8"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (21., 12.),
                x: &[(334., -2.2, Soft), (564., 1.9, Out)],
                y: &[(334., 0., Soft), (564., 0., Out)],
                s: &[(334., 0.5, Soft), (424., 1.1, Out), (564., 0.3, In)],
                o: &[(0., 0., Soft), (334., 0., Soft), (364., 1., Soft), (464., 1., Soft), (564., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 3",
            svg: r#"<path d="M12 21.6v1.8"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (12., 21.),
                x: &[(368., 0., Soft), (598., 0., Out)],
                y: &[(368., -2.2, Soft), (598., 1.9, Out)],
                s: &[(368., 0.5, Soft), (458., 1.1, Out), (598., 0.3, In)],
                o: &[(0., 0., Soft), (368., 0., Soft), (398., 1., Soft), (498., 1., Soft), (598., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 4",
            svg: r#"<path d="M2.4 12H.6"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (3., 12.),
                x: &[(402., 2.2, Soft), (632., -1.9, Out)],
                y: &[(402., 0., Soft), (632., 0., Out)],
                s: &[(402., 0.5, Soft), (492., 1.1, Out), (632., 0.3, In)],
                o: &[(0., 0., Soft), (402., 0., Soft), (432., 1., Soft), (532., 1., Soft), (632., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The front of the folder opens, two sheets rise one after the other, sink, and the folder closes with a bounce.
pub(super) static PROJECTS: Scene = Scene {
    slug: "projects",
    rest: r#"<path d="M3 6h7l2 2h9v12H3zM5 6V4h6l2 2h6"/>"#,
    duration_ms: 780.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "back",
            svg: r#"<path d="M5 6V4h6l2 2h6"/>"#,
            motion: Motion {
                pivot: (12., 6.),
                y: &[(0., 0., Soft), (90., 0.5, Out), (230., -0.7, Out), (540., -0.7, Soft), (650., 0.5, In), (780., 0., Spring)],
                o: &[(0., 1., Soft), (170., 0.3, Soft), (540., 0.3, Soft), (650., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "sheet 1",
            svg: r#"<path d="M5.8 13V1.4h5.4V13M7.8 4.6h1.4"/>"#,
            born: true,
            motion: Motion {
                y: &[(0., 11., Soft), (130., 11., Soft), (330., 0., Spring), (500., 0.3, Soft), (640., 11., In)],
                r: &[(130., 0., Soft), (330., -4., Out), (500., -2., Soft), (640., 0., Soft)],
                o: &[(0., 0., Soft), (120., 0., Soft), (130., 1., Soft), (640., 1., Soft), (650., 0., Soft)],
                ..REST
            },
            clip: Some(Clip { y1: &[(0., 6., Soft), (230., 9.2, Out), (520., 9.2, Soft), (650., 5., In)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "sheet 2",
            svg: r#"<path d="M13.4 14V3.2h5.4V14M15.4 6.4h1.4"/>"#,
            born: true,
            motion: Motion {
                y: &[(0., 11., Soft), (215., 11., Soft), (415., 0., Spring), (540., 0.3, Soft), (670., 11., In)],
                r: &[(215., 0., Soft), (415., 5., Out), (540., 3., Soft), (670., 0., Soft)],
                o: &[(0., 0., Soft), (205., 0., Soft), (215., 1., Soft), (665., 1., Soft), (675., 0., Soft)],
                ..REST
            },
            clip: Some(Clip { y1: &[(0., 7., Soft), (230., 10.6, Out), (530., 10.6, Soft), (670., 7., In)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "front",
            svg: r#"<path d="M3 6h7l2 2h9v12H3z"/>"#,
            motion: Motion {
                pivot: (12., 20.),
                sy: &[(0., 1., Soft), (70., 1.04, Out), (240., 0.74, Out), (380., 0.77, Soft), (520., 0.75, Soft), (645., 1.07, In), (715., 0.97, Soft), (780., 1., Soft)],
                kx: &[(0., 0., Soft), (70., 0.03, Out), (240., -0.2, Out), (520., -0.19, Soft), (645., 0.05, In), (715., -0.02, Soft), (780., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// A hammer comes in from the right and strikes twice; the anvil sinks, and the sparks fly further the second time.
pub(super) static FORGE: Scene = Scene {
    slug: "forge",
    rest: r#"<path d="M3 6h18l-2 5h-4l-2 3v3h4v2H6v-2h4v-3L7 11H4Z M8 3h9"/>"#,
    duration_ms: 800.,
    click: ClickEffect::StrikeConfirm,
    group: REST,
    pieces: &[
        Piece {
            name: "anvil",
            svg: r#"<path d="M3 6h18l-2 5h-4l-2 3v3h4v2H6v-2h4v-3L7 11H4Z"/>"#,
            motion: Motion {
                pivot: (12., 19.5),
                y: &[(0., 0., Soft), (250., 0., Soft), (290., 0.5, Out), (420., 0., Soft), (545., 0., Soft), (585., 1., Out), (700., 0., Soft)],
                sx: &[(0., 1., Soft), (545., 1., Soft), (585., 1.05, Out), (690., 0.985, Soft), (800., 1., Soft)],
                sy: &[(0., 1., Soft), (250., 1., Soft), (290., 0.94, Out), (400., 1.015, Soft), (470., 1., Soft), (545., 1., Soft), (585., 0.86, Out), (680., 1.05, Soft), (750., 0.99, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "hot piece",
            svg: r#"<path d="M8 3h9"/>"#,
            motion: Motion {
                pivot: (12.5, 3.),
                y: &[(0., 0., Soft), (250., 0., Soft), (285., 1.3, Out), (380., -0.5, Soft), (450., 0., Soft), (545., 0., Soft), (580., 2.4, Out), (670., -1.3, Out), (750., 0.3, In), (800., 0., Soft)],
                sx: &[(0., 1., Soft), (250., 1., Soft), (285., 1.14, Out), (420., 1., Soft), (545., 1., Soft), (580., 1.3, Out), (690., 0.95, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "hammer",
            svg: r#"<path d="M9.9 -2.3h5a.7.7 0 0 1 .7.7V1a.7.7 0 0 1-.7.7h-5a.7.7 0 0 1-.7-.7v-2.6a.7.7 0 0 1 .7-.7z" fill="currentColor" stroke="none"/><path d="M15.6-.3h7.2"/>"#,
            born: true,
            motion: Motion {
                pivot: (23., 0.4),
                x: &[(0., 7., Soft), (150., 0., Out), (620., 0., Soft), (780., 7., In)],
                r: &[(0., 16., Soft), (150., 20., Out), (250., 0., In), (335., 14., Out), (450., 22., Soft), (545., 0., In), (625., 11., Out), (780., 17., In)],
                o: &[(0., 0., Soft), (90., 1., Soft), (680., 1., Soft), (780., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 1",
            svg: r#"<path d="M7.6 1.4 6.1.5"/>"#,
            born: true,
            motion: Motion {
                pivot: (7.5, 1.6),
                x: &[(250., 0., Soft), (440., -2.2, Out)],
                y: &[(250., 0., Soft), (440., -1.364, Out)],
                s: &[(250., 0.5, Soft), (300., 1.1, Out), (440., 0.35, In)],
                o: &[(0., 0., Soft), (250., 0., Soft), (265., 1., Soft), (360., 1., Soft), (440., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 2",
            svg: r#"<path d="M17.4 1.3l1.4-1"/>"#,
            born: true,
            motion: Motion {
                pivot: (17.5, 1.6),
                x: &[(250., 0., Soft), (440., 2.2, Out)],
                y: &[(250., 0., Soft), (440., -1.54, Out)],
                s: &[(250., 0.5, Soft), (300., 1.1, Out), (440., 0.35, In)],
                o: &[(0., 0., Soft), (250., 0., Soft), (265., 1., Soft), (360., 1., Soft), (440., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 3",
            svg: r#"<path d="M8 .7 6.9-.6"/>"#,
            born: true,
            motion: Motion {
                pivot: (7.5, 1.6),
                x: &[(545., 0., Soft), (735., -4.4, Out)],
                y: &[(545., 0., Soft), (735., -4.18, Out)],
                s: &[(545., 0.5, Soft), (595., 1.1, Out), (735., 0.35, In)],
                o: &[(0., 0., Soft), (545., 0., Soft), (560., 1., Soft), (655., 1., Soft), (735., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 4",
            svg: r#"<path d="M6.9 2.4 5.2 2"/>"#,
            born: true,
            motion: Motion {
                pivot: (7.5, 1.6),
                x: &[(545., 0., Soft), (735., -4., Out)],
                y: &[(545., 0., Soft), (735., -0.8, Out)],
                s: &[(545., 0.5, Soft), (595., 1.1, Out), (735., 0.35, In)],
                o: &[(0., 0., Soft), (545., 0., Soft), (560., 1., Soft), (655., 1., Soft), (735., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 5",
            svg: r#"<path d="M18 2.5l1.7-.4"/>"#,
            born: true,
            motion: Motion {
                pivot: (17.5, 1.6),
                x: &[(545., 0., Soft), (735., 4., Out)],
                y: &[(545., 0., Soft), (735., -1., Out)],
                s: &[(545., 0.5, Soft), (595., 1.1, Out), (735., 0.35, In)],
                o: &[(0., 0., Soft), (545., 0., Soft), (560., 1., Soft), (655., 1., Soft), (735., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spark 6",
            svg: r#"<path d="M17 .8l1.1-1.3"/>"#,
            born: true,
            motion: Motion {
                pivot: (17.5, 1.6),
                x: &[(545., 0., Soft), (735., 4.2, Out)],
                y: &[(545., 0., Soft), (735., -3.99, Out)],
                s: &[(545., 0.5, Soft), (595., 1.1, Out), (735., 0.35, In)],
                o: &[(0., 0., Soft), (545., 0., Soft), (560., 1., Soft), (655., 1., Soft), (735., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The trace writes itself behind a dot of light; its peak stretches, and a second, smaller beat follows.
pub(super) static PULSATIONS: Scene = Scene {
    slug: "pulsations",
    rest: r#"<path d="M2 12h5l3-8 4 16 3-8h5"/>"#,
    duration_ms: 740.,
    click: ClickEffect::PulseRipple,
    group: REST,
    pieces: &[
        Piece {
            name: "trail",
            svg: r#"<path d="M2 12h5l3-8 4 16 3-8h5"/>"#,
            motion: Motion {
                o: &[(0., 1., Soft), (70., 0.2, Soft), (380., 0.2, Soft), (430., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "trace",
            svg: r#"<path d="M2 12h5l3-8 4 16 3-8h5"/>"#,
            motion: Motion {
                sy: &[(0., 1., Soft), (330., 1., Soft), (450., 1.27, Out), (535., 0.84, Soft), (620., 1.13, Soft), (685., 0.96, Soft), (740., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., -6., Soft), (40., 1., Soft), (400., 22.6, Lin), (420., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "dot",
            svg: r#"<circle cx="0" cy="0" r="2" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(40., 2., Soft), (400., 22., Lin)],
                y: &[(40., 12., Soft), (130., 12., Soft), (184., 4., Lin), (256., 20., Lin), (310., 12., Lin), (400., 12., Soft)],
                s: &[(40., 0.4, Soft), (110., 1., Out), (400., 1., Soft), (470., 0., In)],
                o: &[(0., 0., Soft), (40., 0., Soft), (55., 1., Soft), (440., 1., Soft), (470., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "wave",
            svg: r#"<circle cx="22" cy="12" r="3"/>"#,
            born: true,
            motion: Motion {
                pivot: (22., 12.),
                s: &[(390., 0.3, Soft), (640., 1.25, Out)],
                o: &[(0., 0., Soft), (390., 0., Soft), (410., 0.9, Soft), (500., 0.6, Soft), (640., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The stars blink in sequence, each line leaves one and reaches the next, the constellation turns and comes back, and a shooting star crosses.
pub(super) static OBSERVATORY: Scene = Scene {
    slug: "observatory",
    rest: r#"<path d="M10 5 6 15m3 2 8-3m-4-8 5 5M14 5a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM8 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0ZM21 13a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z"/>"#,
    duration_ms: 800.,
    click: ClickEffect::TwistSnap,
    group: Motion {
        r: &[(0., 0., Soft), (110., -5., Out), (460., 15., Soft), (610., -5., Soft), (720., 1.6, Soft), (800., 0., Soft)],
        ..REST
    },
    pieces: &[
        Piece {
            name: "line 1",
            svg: r#"<path d="M13 6l5 5"/>"#,
            motion: Motion {
                pivot: (13., 6.),
                s: &[(0., 1., Soft), (90., 0., In), (150., 0., Soft), (275., 1., Out)],
                o: &[(0., 1., Soft), (80., 1., Soft), (90., 0., Soft), (150., 0., Soft), (155., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "line 2",
            svg: r#"<path d="M9 17l8-3"/>"#,
            motion: Motion {
                pivot: (17., 14.),
                s: &[(0., 1., Soft), (110., 0., In), (270., 0., Soft), (400., 1., Out)],
                o: &[(0., 1., Soft), (100., 1., Soft), (110., 0., Soft), (270., 0., Soft), (275., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "line 3",
            svg: r#"<path d="M10 5 6 15"/>"#,
            motion: Motion {
                pivot: (6., 15.),
                s: &[(0., 1., Soft), (130., 0., In), (390., 0., Soft), (520., 1., Out)],
                o: &[(0., 1., Soft), (120., 1., Soft), (130., 0., Soft), (390., 0., Soft), (395., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "star 1",
            svg: r#"<circle cx="12" cy="5" r="2"/>"#,
            motion: Motion {
                pivot: (12., 5.),
                s: &[(0., 1., Soft), (20., 1., Soft), (110., 0.5, Soft), (215., 1.34, Out), (320., 0.9, Soft), (430., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "glow 1",
            svg: r#"<circle cx="12" cy="5" r="2" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (12., 5.),
                s: &[(110., 0.3, Soft), (215., 1.3, Out), (380., 0.5, Soft)],
                o: &[(0., 0., Soft), (110., 0., Soft), (180., 1., Soft), (240., 0.9, Soft), (390., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "star 2",
            svg: r#"<circle cx="19" cy="13" r="2"/>"#,
            motion: Motion {
                pivot: (19., 13.),
                s: &[(0., 1., Soft), (150., 1., Soft), (240., 0.5, Soft), (345., 1.34, Out), (450., 0.9, Soft), (560., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "glow 2",
            svg: r#"<circle cx="19" cy="13" r="2" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (19., 13.),
                s: &[(240., 0.3, Soft), (345., 1.3, Out), (510., 0.5, Soft)],
                o: &[(0., 0., Soft), (240., 0., Soft), (310., 1., Soft), (370., 0.9, Soft), (520., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "star 3",
            svg: r#"<circle cx="5.5" cy="17" r="2.5"/>"#,
            motion: Motion {
                pivot: (5.5, 17.),
                s: &[(0., 1., Soft), (280., 1., Soft), (370., 0.5, Soft), (475., 1.34, Out), (580., 0.9, Soft), (690., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "glow 3",
            svg: r#"<circle cx="5.5" cy="17" r="2.5" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (5.5, 17.),
                s: &[(370., 0.3, Soft), (475., 1.3, Out), (640., 0.5, Soft)],
                o: &[(0., 0., Soft), (370., 0., Soft), (440., 1., Soft), (500., 0.9, Soft), (650., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "shooting star",
            svg: r#"<path d="M0 0l3.6-3"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(430., 6.6, Soft), (690., -3.4, Lin)],
                y: &[(430., -2.6, Soft), (690., 5.8, Lin)],
                s: &[(430., 0.3, Soft), (540., 1.15, Out), (690., 0.3, In)],
                o: &[(0., 0., Soft), (430., 0., Soft), (480., 1., Soft), (610., 1., Soft), (690., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// Block 1 pulses and lets a dot go; it runs to block 2, another goes down the curve, and block 3 answers with a spring.
pub(super) static PIPELINES: Scene = Scene {
    slug: "pipelines",
    rest: r#"<path d="M3 3h6v6H3z M15 3h6v6h-6z M15 15h6v6h-6z M9 6h6M6 9v5q0 4 4 4h5"/>"#,
    duration_ms: 800.,
    click: ClickEffect::PulseRipple,
    group: REST,
    pieces: &[
        Piece {
            name: "link 1",
            svg: r#"<path d="M9 6h6"/>"#,
            motion: Motion {
                o: &[(0., 1., Soft), (100., 0.35, Soft), (250., 0.35, Soft), (330., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "link 2",
            svg: r#"<path d="M6 9v5q0 4 4 4h5"/>"#,
            motion: Motion {
                o: &[(0., 1., Soft), (100., 0.35, Soft), (540., 0.35, Soft), (630., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "block 1",
            svg: r#"<path d="M3 3h6v6H3z"/>"#,
            motion: Motion {
                pivot: (6., 6.),
                s: &[(0., 1., Soft), (75., 0.76, Out), (175., 1.2, Out), (270., 0.94, Soft), (360., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "block 2",
            svg: r#"<path d="M15 3h6v6h-6z"/>"#,
            motion: Motion {
                pivot: (18., 6.),
                s: &[(0., 1., Soft), (245., 1., Soft), (285., 0.8, Out), (385., 1.26, Out), (480., 0.93, Soft), (570., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "block 3",
            svg: r#"<path d="M15 15h6v6h-6z"/>"#,
            motion: Motion {
                pivot: (18., 18.),
                r: &[(0., 0., Soft), (530., 0., Soft), (650., 8., Out), (725., -4., Soft), (800., 0., Soft)],
                s: &[(0., 1., Soft), (530., 1., Soft), (570., 0.74, Out), (650., 1.28, Out), (725., 0.92, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "light 1",
            svg: r#"<path d="M4.4 4.4h3.2v3.2h-3.2z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (6., 6.),
                s: &[(60., 0.3, Soft), (150., 1.15, Out), (290., 0.8, Soft)],
                o: &[(0., 0., Soft), (60., 0., Soft), (100., 1., Soft), (170., 1., Soft), (295., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "light 2",
            svg: r#"<path d="M16.4 4.4h3.2v3.2h-3.2z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (18., 6.),
                s: &[(270., 0.3, Soft), (360., 1.15, Out), (500., 0.8, Soft)],
                o: &[(0., 0., Soft), (270., 0., Soft), (310., 1., Soft), (380., 1., Soft), (505., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "light 3",
            svg: r#"<path d="M16.4 16.4h3.2v3.2h-3.2z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (18., 18.),
                s: &[(555., 0.3, Soft), (645., 1.15, Out), (785., 0.8, Soft)],
                o: &[(0., 0., Soft), (555., 0., Soft), (595., 1., Soft), (665., 1., Soft), (790., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "dot 1",
            svg: r#"<circle cx="0" cy="0" r="1.9" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(130., 9., Soft), (265., 15., Soft)],
                y: &[(0., 6., Soft)],
                o: &[(0., 0., Soft), (130., 0., Soft), (140., 1., Soft), (255., 1., Soft), (270., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "dot 2",
            svg: r#"<circle cx="0" cy="0" r="1.9" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(290., 6., Soft), (385., 6., Soft), (430., 7., Lin), (475., 10., Lin), (555., 15., Out)],
                y: &[(290., 9., Soft), (385., 14., In), (430., 17., Lin), (475., 18., Lin), (555., 18., Soft)],
                o: &[(0., 0., Soft), (290., 0., Soft), (300., 1., Soft), (545., 1., Soft), (560., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// Each old line rises and goes when the new one is typed in its place; the arrow pushes, and the cursor blinks at the end.
pub(super) static LOGS: Scene = Scene {
    slug: "logs",
    rest: r#"<path d="M4 5h16M4 12h10M4 19h12M18 10l3 2-3 2"/>"#,
    duration_ms: 760.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "old line 1",
            svg: r#"<path d="M4 5h16"/>"#,
            motion: Motion {
                y: &[(0., 0., Soft), (0., 0., Soft), (95., -4., In)],
                o: &[(0., 1., Soft), (0., 1., Soft), (95., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "old line 2",
            svg: r#"<path d="M4 12h10"/>"#,
            motion: Motion {
                y: &[(0., 0., Soft), (105., 0., Soft), (200., -4., In)],
                o: &[(0., 1., Soft), (105., 1., Soft), (200., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "old line 3",
            svg: r#"<path d="M4 19h12"/>"#,
            motion: Motion {
                y: &[(0., 0., Soft), (210., 0., Soft), (305., -4., In)],
                o: &[(0., 1., Soft), (210., 1., Soft), (305., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "line 1",
            svg: r#"<path d="M4 5h16"/>"#,
            motion: Motion {
                o: &[(0., 0., Soft), (99., 0., Soft), (100., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., 2., Soft), (100., 2.6, Soft), (235., 20.4, Lin), (255., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "line 2",
            svg: r#"<path d="M4 12h10"/>"#,
            motion: Motion {
                o: &[(0., 0., Soft), (234., 0., Soft), (235., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., 2., Soft), (235., 2.6, Soft), (345., 14.4, Lin), (365., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "line 3",
            svg: r#"<path d="M4 19h12"/>"#,
            motion: Motion {
                o: &[(0., 0., Soft), (344., 0., Soft), (345., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., 2., Soft), (345., 2.6, Soft), (480., 16.4, Lin), (500., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "arrow",
            svg: r#"<path d="M18 10l3 2-3 2"/>"#,
            motion: Motion {
                pivot: (18., 12.),
                x: &[(0., 0., Soft), (110., -1.4, Out), (235., 2.2, Out), (310., -0.6, Soft), (345., -0.6, Soft), (430., 2.4, Out), (520., -0.7, Soft), (600., 0.5, Soft), (700., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "cursor",
            svg: r#"<path d="M0-2.4h2.3v4.8H0z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (0., 0.),
                x: &[(100., 3.6, Soft), (235., 20.2, Lin), (236., 3.6, Soft), (345., 14.2, Lin), (346., 3.6, Soft), (480., 17.4, Lin)],
                y: &[(100., 5., Soft), (235., 5., Soft), (236., 12., Soft), (345., 12., Soft), (346., 19., Soft)],
                o: &[(0., 0., Soft), (99., 0., Soft), (100., 1., Soft), (550., 1., Soft), (551., 0., Soft), (615., 0., Soft), (616., 1., Soft), (695., 1., Soft), (696., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// Two pages turn in sequence, the covers breathe, and a bookmark falls between the sheets.
pub(super) static LEARNING: Scene = Scene {
    slug: "learning",
    rest: r#"<path d="M2 5q5-2 10 1 5-3 10-1v14q-5-2-10 1-5-3-10-1zM12 6v14"/>"#,
    duration_ms: 800.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "left cover",
            svg: r#"<path d="M12 6Q7 3 2 5v14Q7 17 12 20"/>"#,
            motion: Motion {
                pivot: (12., 13.),
                sx: &[(0., 1., Soft), (130., 0.93, Soft), (370., 1.07, Soft), (540., 0.96, Soft), (680., 1.01, Soft), (800., 1., Soft)],
                ky: &[(0., 0., Soft), (130., 0.05, Soft), (370., -0.05, Soft), (560., 0.02, Soft), (800., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "right cover",
            svg: r#"<path d="M12 6Q17 3 22 5v14Q17 17 12 20"/>"#,
            motion: Motion {
                pivot: (12., 13.),
                sx: &[(0., 1., Soft), (70., 1.05, Soft), (260., 0.93, Soft), (460., 1.05, Soft), (620., 0.98, Soft), (800., 1., Soft)],
                ky: &[(0., 0., Soft), (70., 0.04, Soft), (260., -0.05, Soft), (460., 0.03, Soft), (660., -0.01, Soft), (800., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "spine",
            svg: r#"<path d="M12 6v14"/>"#,
            motion: Motion {
                pivot: (12., 20.),
                sy: &[(0., 1., Soft), (160., 0.95, Soft), (360., 1.05, Soft), (560., 0.98, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "page 1",
            svg: r#"<path d="M12 6Q17 3 22 5v14Q17 17 12 20"/>"#,
            born: true,
            motion: Motion {
                pivot: (12., 13.),
                sx: &[(50., 0.98, Soft), (370., -0.98, Soft)],
                ky: &[(50., 0., Soft), (210., -0.36, Out), (370., 0., In)],
                o: &[(0., 0., Soft), (50., 0., Soft), (70., 1., Soft), (350., 1., Soft), (370., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "page 2",
            svg: r#"<path d="M12 6Q17 3 22 5v14Q17 17 12 20"/>"#,
            born: true,
            motion: Motion {
                pivot: (12., 13.),
                sx: &[(215., 0.98, Soft), (535., -0.98, Soft)],
                ky: &[(215., 0., Soft), (375., -0.36, Out), (535., 0., In)],
                o: &[(0., 0., Soft), (215., 0., Soft), (235., 1., Soft), (515., 1., Soft), (535., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "bookmark",
            svg: r#"<path d="M15.2 4h3.4v8.2l-1.7-1.6-1.7 1.6z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (17., 4.),
                y: &[(470., -8., Soft), (600., 0.8, In), (660., -0.9, Out), (715., 0.2, In), (800., 0.2, Soft)],
                o: &[(0., 0., Soft), (470., 0., Soft), (530., 1., Soft), (720., 1., Soft), (800., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The large star makes half a turn and breathes, the two small ones blink in turns, and a third comes and goes.
pub(super) static COMPANION: Scene = Scene {
    slug: "companion",
    rest: r#"<path d="M10 3Q9 11 2 12q7 1 8 9 1-8 8-9-7-1-8-9ZM19 2v6m-3-3h6m-2 12v4m-2-2h4"/>"#,
    duration_ms: 780.,
    click: ClickEffect::PulseRipple,
    group: REST,
    pieces: &[
        Piece {
            name: "large star",
            svg: r#"<path d="M10 3Q9 11 2 12q7 1 8 9 1-8 8-9-7-1-8-9Z"/>"#,
            motion: Motion {
                pivot: (10., 12.),
                r: &[(0., 0., Soft), (90., -16., Out), (430., 198., Soft), (570., 173., Soft), (690., 183., Soft), (780., 180., Soft)],
                s: &[(0., 1., Soft), (90., 0.82, Out), (300., 1.14, Out), (460., 0.93, Soft), (620., 1.04, Soft), (780., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "small star 1",
            svg: r#"<path d="M19 2v6m-3-3h6"/>"#,
            motion: Motion {
                pivot: (19., 5.),
                r: &[(0., 0., Soft), (110., 0., Soft), (360., 90., Out)],
                s: &[(0., 1., Soft), (110., 0.2, Soft), (240., 1.45, Out), (360., 0.55, Soft), (480., 1.15, Out), (600., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "small star 2",
            svg: r#"<path d="M20 17v4m-2-2h4"/>"#,
            motion: Motion {
                pivot: (20., 19.),
                r: &[(0., 0., Soft), (340., 0., Soft), (600., -90., Out)],
                s: &[(0., 1., Soft), (230., 1., Soft), (340., 0.2, Soft), (470., 1.7, Out), (600., 0.6, Soft), (700., 1.1, Soft), (780., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "third star",
            svg: r#"<path d="M3.6.4Q3.3 3.3.4 3.6q2.9.3 3.2 3.2.3-2.9 3.2-3.2Q3.9 3.3 3.6.4z" fill="currentColor" stroke="none"/>"#,
            born: true,
            motion: Motion {
                pivot: (3.6, 3.6),
                r: &[(280., -50., Soft), (680., 50., Lin)],
                s: &[(280., 0., Soft), (420., 1.25, Out), (510., 0.85, Soft), (570., 1., Soft), (680., 0., In)],
                o: &[(0., 0., Soft), (280., 0., Soft), (290., 1., Soft), (670., 1., Soft), (680., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The lines go, a pencil comes in and writes both again, the folded corner lifts, and the sheet leans and comes back.
pub(super) static NOTES: Scene = Scene {
    slug: "notes",
    rest: r#"<path d="M5 3h14v12l-6 6H5z M13 21v-6h6M8 8h7m-7 4h4"/>"#,
    duration_ms: 800.,
    click: ClickEffect::TactilePop,
    group: Motion {
        pivot: (12., 13.),
        r: &[(0., 0., Soft), (150., -6., Out), (330., -4., Soft), (520., -5., Soft), (650., 5., Soft), (735., -1.6, Soft), (800., 0., Soft)],
        ..REST
    },
    pieces: &[
        Piece {
            name: "sheet",
            svg: r#"<path d="M19 15V3H5v18h8l6-6"/>"#,
            motion: Motion {
                pivot: (12., 13.),
                s: &[(0., 1., Soft), (150., 0.97, Soft), (650., 1.03, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "corner",
            svg: r#"<path d="M13 21v-6h6"/>"#,
            motion: Motion {
                pivot: (16., 18.),
                axis: 45.,
                sx: &[(0., 1., Soft), (440., 1., Soft), (560., 1.38, Out), (660., 0.7, Soft), (735., 1.1, Soft), (800., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "old lines",
            svg: r#"<path d="M8 8h7m-7 4h4"/>"#,
            motion: Motion {
                o: &[(0., 1., Soft), (90., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "line 1",
            svg: r#"<path d="M8 8h7"/>"#,
            motion: Motion {
                o: &[(0., 0., Soft), (169., 0., Soft), (170., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., 5., Soft), (170., 6.6, Soft), (335., 15.4, Lin), (360., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "line 2",
            svg: r#"<path d="M8 12h4"/>"#,
            motion: Motion {
                o: &[(0., 0., Soft), (399., 0., Soft), (400., 1., Soft)],
                ..REST
            },
            clip: Some(Clip { x1: &[(0., 5., Soft), (400., 6.6, Soft), (505., 12.4, Lin), (530., 32., Soft)], ..OPEN }),
            ..STILL
        },
        Piece {
            name: "pencil",
            svg: r#"<path d="M0 9l1.1-3.7 6.4-6.4a.9.9 0 0 1 1.3 0l1.3 1.3a.9.9 0 0 1 0 1.3L3.7 7.9z" fill="currentColor" stroke="none"/>"#,
            born: true,
            free: true,
            motion: Motion {
                pivot: (0., 9.),
                x: &[(30., 19., Soft), (170., 8.2, Out), (335., 15.2, Lin), (400., 8.2, Soft), (505., 12.4, Lin), (650., 21., In)],
                y: &[(30., -8., Soft), (170., -0.8, Out), (335., -1.4, Soft), (365., -0.4, Soft), (400., 3.2, Soft), (505., 3., Soft), (650., -9., In)],
                r: &[(170., 0., Soft), (210., 9., Soft), (250., -7., Soft), (290., 8., Soft), (335., 0., Soft), (400., 0., Soft), (435., 8., Soft), (470., -6., Soft), (505., 0., Soft)],
                o: &[(0., 0., Soft), (30., 0., Soft), (100., 1., Soft), (570., 1., Soft), (650., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The folder opens; the two angles leave it and move apart, a cursor blinks between them, and all goes back in.
pub(super) static WORKSPACE: Scene = Scene {
    slug: "workspace",
    rest: r#"<path d="M3 5h7l2 2.5h9V20H3zM9.7 11.3 7 14l2.7 2.7M14.3 11.3 17 14l-2.7 2.7"/>"#,
    duration_ms: 780.,
    click: ClickEffect::TactilePop,
    group: REST,
    pieces: &[
        Piece {
            name: "folder",
            svg: r#"<path d="M3 5h7l2 2.5h9V20H3z"/>"#,
            motion: Motion {
                pivot: (12., 20.),
                sy: &[(0., 1., Soft), (70., 1.05, Out), (235., 0.62, Out), (380., 0.66, Soft), (540., 0.63, Soft), (660., 1.08, In), (725., 0.97, Soft), (780., 1., Soft)],
                kx: &[(0., 0., Soft), (70., 0.03, Out), (235., -0.17, Out), (540., -0.16, Soft), (660., 0.05, In), (725., -0.02, Soft), (780., 0., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "left angle",
            svg: r#"<path d="M9.7 11.3 7 14l2.7 2.7"/>"#,
            motion: Motion {
                pivot: (8.4, 14.),
                x: &[(0., 0., Soft), (90., 1., Out), (290., -3.8, Spring), (540., -3.2, Soft), (665., 0., In)],
                y: &[(0., 0., Soft), (90., 0.8, Out), (290., -10.4, Spring), (540., -10.2, Soft), (665., 0.7, In), (780., 0., Spring)],
                s: &[(0., 1., Soft), (90., 0.9, Soft), (290., 1.15, Out), (540., 1.1, Soft), (665., 0.92, In), (780., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "right angle",
            svg: r#"<path d="M14.3 11.3 17 14l-2.7 2.7"/>"#,
            motion: Motion {
                pivot: (15.6, 14.),
                x: &[(0., 0., Soft), (130., -1., Out), (340., 3.8, Spring), (560., 3.2, Soft), (685., 0., In)],
                y: &[(0., 0., Soft), (130., 0.8, Out), (340., -10.4, Spring), (560., -10.2, Soft), (685., 0.7, In), (780., 0., Out)],
                s: &[(0., 1., Soft), (130., 0.9, Soft), (340., 1.15, Out), (560., 1.1, Soft), (685., 0.92, In), (780., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "cursor",
            svg: r#"<path d="M12 .8v5.6"/>"#,
            born: true,
            motion: Motion {
                pivot: (12., 3.6),
                sy: &[(270., 0.6, Soft), (330., 1.1, Out), (380., 1., Soft)],
                o: &[(0., 0., Soft), (269., 0., Soft), (270., 1., Soft), (365., 1., Soft), (366., 0., Soft), (430., 0., Soft), (431., 1., Soft), (530., 1., Soft), (570., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

/// The gear turns past the point, its teeth stretch in a wave, the core contracts, and a glint runs along the edge.
pub(super) static SETTINGS: Scene = Scene {
    slug: "settings",
    rest: r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3m0 14v3M4.93 4.93l2.12 2.12m9.9 9.9 2.12 2.12M2 12h3m14 0h3M4.93 19.07l2.12-2.12m9.9-9.9 2.12-2.12"/>"#,
    duration_ms: 800.,
    click: ClickEffect::TwistSnap,
    group: Motion {
        r: &[(0., 0., Soft), (90., -9., Out), (430., 55., Soft), (570., 40., Soft), (690., 47., Soft), (800., 45., Soft)],
        ..REST
    },
    pieces: &[
        Piece {
            name: "core",
            svg: r#"<circle cx="12" cy="12" r="3"/>"#,
            motion: Motion {
                s: &[(0., 1., Soft), (130., 0.62, Out), (330., 1.26, Out), (480., 0.9, Soft), (620., 1.04, Soft), (760., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 1",
            svg: r#"<path d="M12.00 5.00L12.00 2.00"/>"#,
            motion: Motion {
                pivot: (12., 5.),
                axis: -90.,
                sx: &[(0., 1., Soft), (50., 1., Soft), (120., 0.66, Out), (230., 1.4, Out), (340., 0.9, Soft), (430., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 2",
            svg: r#"<path d="M16.95 7.05L19.07 4.93"/>"#,
            motion: Motion {
                pivot: (16.9497, 7.0503),
                axis: -45.,
                sx: &[(0., 1., Soft), (96., 1., Soft), (166., 0.66, Out), (276., 1.4, Out), (386., 0.9, Soft), (476., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 3",
            svg: r#"<path d="M19.00 12.00L22.00 12.00"/>"#,
            motion: Motion {
                pivot: (19., 12.),
                axis: 0.,
                sx: &[(0., 1., Soft), (142., 1., Soft), (212., 0.66, Out), (322., 1.4, Out), (432., 0.9, Soft), (522., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 4",
            svg: r#"<path d="M16.95 16.95L19.07 19.07"/>"#,
            motion: Motion {
                pivot: (16.9497, 16.9497),
                axis: 45.,
                sx: &[(0., 1., Soft), (188., 1., Soft), (258., 0.66, Out), (368., 1.4, Out), (478., 0.9, Soft), (568., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 5",
            svg: r#"<path d="M12.00 19.00L12.00 22.00"/>"#,
            motion: Motion {
                pivot: (12., 19.),
                axis: 90.,
                sx: &[(0., 1., Soft), (234., 1., Soft), (304., 0.66, Out), (414., 1.4, Out), (524., 0.9, Soft), (614., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 6",
            svg: r#"<path d="M7.05 16.95L4.93 19.07"/>"#,
            motion: Motion {
                pivot: (7.0503, 16.9497),
                axis: 135.,
                sx: &[(0., 1., Soft), (280., 1., Soft), (350., 0.66, Out), (460., 1.4, Out), (570., 0.9, Soft), (660., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 7",
            svg: r#"<path d="M5.00 12.00L2.00 12.00"/>"#,
            motion: Motion {
                pivot: (5., 12.),
                axis: 180.,
                sx: &[(0., 1., Soft), (326., 1., Soft), (396., 0.66, Out), (506., 1.4, Out), (616., 0.9, Soft), (706., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "tooth 8",
            svg: r#"<path d="M7.05 7.05L4.93 4.93"/>"#,
            motion: Motion {
                pivot: (7.0503, 7.0503),
                axis: 225.,
                sx: &[(0., 1., Soft), (372., 1., Soft), (442., 0.66, Out), (552., 1.4, Out), (662., 0.9, Soft), (752., 1., Soft)],
                ..REST
            },
            ..STILL
        },
        Piece {
            name: "glint",
            svg: r#"<path d="M12-.9A12.9 12.9 0 0 1 21.6 3.4"/>"#,
            born: true,
            free: true,
            motion: Motion {
                r: &[(90., -60., Soft), (620., 300., Soft)],
                o: &[(0., 0., Soft), (90., 0., Soft), (190., 0.95, Soft), (470., 0.95, Soft), (620., 0., Soft)],
                ..REST
            },
            ..STILL
        },
    ],
};

