//! The sample of a profile in Settings: a run, its log and its diff, always with the same words
//! and sizes, so what differs is the look. Everything here takes the [`Look`] it draws: nothing
//! asks `theme`, whose answers are of the look in use.

use gpui::{
    AnyElement, App, ClickEvent, Div, Rgba, SharedString, StyledText, TextRun, UnderlineStyle,
    Window, div, font, prelude::*, px, rgb,
};
use ikore_core::llm::AgentRole;
use ikore_core::terminals::CliBackend;

use super::geometry::outline;
use super::profiles::{Ink, Look, agent_place};
use crate::icons::Icon;

/// What the sample shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Scene {
    #[default]
    Runs,
    Logs,
    Diff,
}

impl Scene {
    pub(crate) const ALL: [Self; 3] = [Self::Runs, Self::Logs, Self::Diff];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Runs => "Runs",
            Self::Logs => "Logs",
            Self::Diff => "Diff",
        }
    }

    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Runs => "runs",
            Self::Logs => "logs",
            Self::Diff => "diff",
        }
    }

    pub(crate) fn icon(self) -> Icon {
        match self {
            Self::Runs => Icon::Workflow,
            Self::Logs => Icon::Terminal,
            Self::Diff => Icon::GitCompare,
        }
    }

    /// Where the button of the sample leads.
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Runs => Self::Logs,
            Self::Logs => Self::Diff,
            Self::Diff => Self::Runs,
        }
    }

    fn next_label(self) -> &'static str {
        match self.next() {
            Self::Runs => "View runs",
            Self::Logs => "View logs",
            Self::Diff => "View diff",
        }
    }

    fn screen(self) -> &'static str {
        match self {
            Self::Runs => "Pipelines",
            Self::Logs => "Logs",
            Self::Diff => "Workspace",
        }
    }
}

/// The brush of one look, and whether the window is a low one: the sample then takes less air
/// between its lines, and no other size.
#[derive(Clone, Copy)]
struct Pen(Look, bool);

impl Pen {
    /// `tall`, or `low` in a low window.
    fn air(self, tall: f32, low: f32) -> gpui::Pixels {
        px(if self.1 { low } else { tall })
    }

    fn icon(self, icon: Icon, color: Rgba) -> gpui::Svg {
        crate::widgets::icon(icon, px(14.0), color)
    }

    fn text(self) -> Rgba {
        rgb(self.0.palette().text)
    }

    fn muted(self) -> Rgba {
        rgb(self.0.palette().muted)
    }

    fn subtle(self) -> Rgba {
        rgb(self.0.palette().subtle)
    }

    /// A box with the divider of the profile around it.
    fn boxed(self, element: Div, radius: f32) -> Div {
        let shape = self.0.profile.shape;
        outline(
            element,
            rgb(self.0.palette().divider),
            shape.divider,
            radius,
        )
    }

    /// The line above a row. Past one pixel it grows into the row, and moves nothing.
    fn ruled(self, row: Div) -> Div {
        let color = rgb(self.0.palette().divider);
        let more = self.0.profile.shape.divider - 1.0;
        row.relative()
            .border_t_1()
            .border_color(color)
            .when(more > 0.0, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(more))
                        .bg(color),
                )
            })
    }

    fn code(self, words: impl IntoElement) -> Div {
        div()
            .whitespace_nowrap()
            .font_family(self.0.profile.typography.code)
            .child(words)
    }

    fn agent(self, role: AgentRole) -> Div {
        let (mark, word, _) = self.0.palette().agents[agent_place(role)];
        let name = match role {
            AgentRole::TaskSpecifier => "Task specifier",
            AgentRole::BackendAgent => "Backend",
            AgentRole::TestAgent => "Tests",
            _ => "Integrator",
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.0))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(8.0))
                    .rounded(px(2.0))
                    .bg(rgb(mark)),
            )
            .child(div().whitespace_nowrap().text_color(rgb(word)).child(name))
    }

    /// A state says itself by its colour, its drawing and its word.
    fn state(self, label: &'static str, icon: Icon, ink: Ink, soft: u32) -> Div {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .min_w(px(82.0))
            .h(px(21.0))
            .px(px(9.0))
            .rounded_full()
            .bg(rgb(soft))
            .text_size(px(12.0))
            .whitespace_nowrap()
            .text_color(rgb(ink.word))
            .child(self.icon(icon, rgb(ink.mark)))
            .child(label)
    }
}

/// Between the edge of the card and its words.
const CARD_SIDE: f32 = 15.0;

/// `next` is what the button of the sample does.
pub(crate) fn sample(
    look: Look,
    scene: Scene,
    low: bool,
    next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let pen = Pen(look, low);
    let (palette, shape, letters) = (look.palette(), look.profile.shape, look.profile.typography);
    let body = match scene {
        Scene::Runs => runs(pen),
        Scene::Logs => logs(pen),
        Scene::Diff => diff(pen),
    };
    let card = pen
        .boxed(div(), shape.card_radius)
        .debug_selector(|| "appearance-sample-card".into())
        .bg(rgb(palette.surface))
        .shadow(look.card_shadow())
        .px(px(CARD_SIDE))
        .pt(pen.air(13.0, 7.0))
        .pb(pen.air(11.0, 7.0))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(17.0))
                .line_height(px(22.0))
                .font_weight(letters.strong)
                .child("Remember filters per branch"),
        )
        .child(about(pen, scene))
        .child(body)
        .child(tail(pen, scene, next));
    let sample = div()
        .debug_selector(|| "appearance-sample".into())
        .w_full()
        .bg(rgb(palette.canvas))
        .px(px(15.0))
        .py(pen.air(13.0, 7.0))
        .flex()
        .flex_col()
        .gap(pen.air(10.0, 5.0))
        .font_family(letters.interface)
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(pen.text())
        .child(place(pen, scene))
        .child(card);
    pen.boxed(sample, shape.card_radius).into_any_element()
}

/// Where the sample is in the app, and the quota rings.
fn place(pen: Pen, scene: Scene) -> Div {
    let quiet = |icon| pen.icon(icon, pen.muted());
    let ring = |backend, left: &[f32]| {
        crate::quota_ring::Ring::new(
            SharedString::from(format!("appearance-ring-{backend:?}")),
            backend,
            left.to_vec(),
            false,
        )
        .side(21.0)
        .look(pen.0)
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(21.0))
        .text_size(px(11.0))
        .text_color(pen.muted())
        .child(quiet(Icon::Folder))
        .child("ikore")
        .child(quiet(Icon::ChevronRight))
        .child(quiet(Icon::GitBranch))
        .child("main")
        .child(quiet(Icon::ChevronRight))
        .child(
            div()
                .font_weight(pen.0.profile.typography.strong)
                .text_color(pen.text())
                .child(scene.screen()),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .gap(px(5.0))
                .child(ring(CliBackend::Codex, &[68.0]))
                .child(ring(CliBackend::Claude, &[72.0, 54.0]))
                .child(ring(CliBackend::Antigravity, &[82.0, 66.0]))
                .child(ring(CliBackend::Gemini, &[58.0, 37.0])),
        )
}

/// The file, the branch and the commit.
fn about(pen: Pen, scene: Scene) -> Div {
    let palette = pen.0.palette();
    div()
        .mt(pen.air(5.0, 2.0))
        .mb(pen.air(10.0, 5.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_color(pen.muted())
        .child(pen.code("src/logs/filters.rs"))
        .when(scene == Scene::Diff, |line| {
            line.child(
                pen.code(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(div().text_color(rgb(palette.success)).child("+1"))
                        .child(div().text_color(rgb(palette.danger)).child("\u{2212}1")),
                )
                .text_size(px(11.0))
                .font_weight(pen.0.profile.typography.strong),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(pen.icon(Icon::GitBranch, pen.muted()))
                .child("feature/log-filters"),
        )
        .child(pen.code("a18f0d2").text_size(px(11.0)))
}

fn runs(pen: Pen) -> Div {
    let palette = pen.0.palette();
    let one = |color| Ink {
        mark: color,
        word: color,
    };
    let rows = [
        (
            Icon::CircleHelp,
            "Keep filters of deleted branches?",
            AgentRole::TaskSpecifier,
            pen.state(
                "Needs you",
                Icon::CircleHelp,
                palette.needs,
                palette.needs_soft,
            ),
            "02m 10s",
        ),
        (
            Icon::Terminal,
            "filters_by_branch",
            AgentRole::BackendAgent,
            pen.state(
                "Running",
                Icon::Activity,
                one(palette.running),
                palette.running_soft,
            ),
            "04m 32s",
        ),
        (
            Icon::CheckCircle,
            "restore_last_filter",
            AgentRole::TestAgent,
            pen.state(
                "Passed",
                Icon::Check,
                one(palette.success),
                palette.success_soft,
            ),
            "01m 16s",
        ),
        (
            Icon::XCircle,
            "reject_empty_branch",
            AgentRole::Integrator,
            pen.state("Failed", Icon::X, one(palette.danger), palette.danger_soft),
            "00m 08s",
        ),
    ];
    let list = rows
        .into_iter()
        .enumerate()
        .map(|(at, (icon, title, agent, state, took))| {
            let asks = at == 0;
            let ink = if asks {
                rgb(palette.needs.mark)
            } else {
                pen.muted()
            };
            let name = if asks {
                div().child(title)
            } else {
                pen.code(title)
            };
            let row = div()
                .h(pen.air(34.0, 28.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                // What waits for a decision hangs from an orange line, inside the same list.
                .when(asks, |row| {
                    row.child(
                        div()
                            .absolute()
                            .left(px(-CARD_SIDE))
                            .top(px(5.0))
                            .bottom(px(5.0))
                            .w(px(3.0))
                            .rounded_r(px(2.0))
                            .bg(rgb(palette.needs.mark)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(pen.icon(icon, ink))
                        .child(
                            name.min_w_0()
                                .truncate()
                                .font_weight(pen.0.profile.typography.strong),
                        ),
                )
                .child(div().w(px(108.0)).flex_shrink_0().child(pen.agent(agent)))
                .child(div().w(px(104.0)).flex_shrink_0().flex().child(state))
                .child(
                    div()
                        .w(px(54.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(11.0))
                        .text_color(pen.muted())
                        .child(took),
                );
            pen.ruled(row)
        });
    div().flex().flex_col().children(list)
}

/// The ground of a log and of a source. The contour goes on last, over the lines.
fn page(pen: Pen, lines: impl IntoIterator<Item = Div>) -> Div {
    let page = div()
        .bg(rgb(pen.0.palette().raised))
        .py(pen.air(9.0, 4.0))
        .flex()
        .flex_col()
        .children(lines);
    pen.boxed(page, pen.0.profile.shape.control_radius)
}

fn logs(pen: Pen) -> Div {
    let palette = pen.0.palette();
    let lines = [
        (
            "14:08:23.041",
            AgentRole::BackendAgent,
            "cargo test filters_by_branch",
            palette.text,
        ),
        (
            "14:08:23.119",
            AgentRole::TestAgent,
            "running 18 tests",
            palette.running,
        ),
        (
            "14:08:23.204",
            AgentRole::TestAgent,
            "warning: unused variable `id`",
            palette.warning.word,
        ),
        (
            "14:08:23.327",
            AgentRole::TestAgent,
            "error[E0308] \u{b7} mismatched types",
            palette.danger,
        ),
        (
            "14:08:23.331",
            AgentRole::Integrator,
            "src/logs/filters.rs:42:11",
            palette.muted,
        ),
        (
            "14:08:24.018",
            AgentRole::TaskSpecifier,
            "Keep filters of deleted branches?",
            palette.needs.word,
        ),
    ];
    page(
        pen,
        lines.map(|(at, agent, words, ink)| {
            div()
                .h(pen.air(19.0, 16.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    pen.code(at)
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(pen.subtle()),
                )
                .child(div().w(px(92.0)).flex_shrink_0().child(pen.agent(agent)))
                .child(
                    pen.code(words)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(ink)),
                )
        }),
    )
}

/// A piece of the source, and what it is.
#[derive(Clone, Copy)]
enum Piece {
    Plain,
    Punct,
    Comment,
    Keyword,
    Kind,
    Text,
    Number,
    Function,
    Property,
    Attribute,
}

/// Its number, whether it came in or went out, and its pieces.
type Line = (&'static str, char, &'static [(&'static str, Piece)]);

const SOURCE: [Line; 6] = {
    use Piece::{
        Attribute, Comment, Function, Keyword, Kind, Number, Plain, Property, Punct, Text,
    };
    [
        (
            "40",
            ' ',
            &[("// Keep the last filter of each branch", Comment)],
        ),
        ("41", ' ', &[("#[must_use]", Attribute)]),
        (
            "42",
            ' ',
            &[
                ("fn", Keyword),
                (" ", Plain),
                ("filters_by_branch", Function),
                ("(", Punct),
                ("id", Plain),
                (": ", Punct),
                ("u32", Kind),
                (") -> ", Punct),
                ("Filter", Kind),
                (" {", Punct),
            ],
        ),
        (
            "43",
            '-',
            &[
                ("  if", Keyword),
                (" id == ", Plain),
                ("0", Number),
                (" { ", Punct),
                ("return", Keyword),
                (" Filter", Kind),
                ("::", Punct),
                ("named", Function),
                ("(", Punct),
                ("\"all\"", Text),
                (");", Punct),
            ],
        ),
        (
            "43",
            '+',
            &[
                ("  if", Keyword),
                (" ", Plain),
                ("id != ", Plain),
                ("0", Number),
                (" { ", Punct),
                ("return", Keyword),
                (" self", Plain),
                (".", Punct),
                ("last", Property),
                (".", Punct),
                ("get", Function),
                ("(", Punct),
                ("id", Plain),
                (");", Punct),
            ],
        ),
        (
            "44",
            ' ',
            &[
                ("  let", Keyword),
                (" id = old_id", Plain),
                (".", Punct),
                ("unwrap_or", Function),
                ("(", Punct),
                ("0", Number),
                (");", Punct),
            ],
        ),
    ]
};
/// The pieces of the line that came in which are chosen: `id != 0`.
const PICKED: std::ops::Range<usize> = 2..4;

fn diff(pen: Pen) -> Div {
    let palette = pen.0.palette();
    let code = palette.code;
    let ink = |piece| match piece {
        Piece::Plain => palette.text,
        Piece::Punct => palette.muted,
        Piece::Comment => palette.subtle,
        Piece::Keyword => code.keyword,
        Piece::Kind => code.kind,
        Piece::Text => code.text,
        Piece::Number => code.number,
        Piece::Function => code.function,
        Piece::Property => code.property,
        Piece::Attribute => code.attribute,
    };
    page(
        pen,
        SOURCE.map(|(number, sign, pieces)| {
            let text: String = pieces.iter().map(|(words, _)| *words).collect();
            let runs = pieces
                .iter()
                .enumerate()
                .map(|(at, (words, piece))| {
                    let picked = sign == '+' && PICKED.contains(&at);
                    TextRun {
                        len: words.len(),
                        font: font(pen.0.profile.typography.code),
                        color: rgb(ink(*piece)).into(),
                        background_color: picked.then(|| rgb(palette.picked).into()),
                        // The ground of the line leaves little for the one of the words.
                        underline: picked.then(|| UnderlineStyle {
                            thickness: px(2.0),
                            color: Some(rgb(palette.accent).into()),
                            wavy: false,
                        }),
                        strikethrough: None,
                    }
                })
                .collect();
            let (ground, sign, tone) = match sign {
                '+' => (Some(palette.added), "+", palette.success),
                '-' => (Some(palette.removed), "\u{2212}", palette.danger),
                _ => (None, "", palette.text),
            };
            let agent = palette.agents[agent_place(AgentRole::BackendAgent)].0;
            div()
                .relative()
                .h(pen.air(19.0, 16.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .when_some(ground, |line, ground| line.bg(rgb(ground)))
                // Whose line it is.
                .when(sign == "+", |line| {
                    line.child(
                        div()
                            .absolute()
                            .left(px(8.0))
                            .top_0()
                            .bottom_0()
                            .w(px(3.0))
                            .rounded(px(2.0))
                            .bg(rgb(agent)),
                    )
                })
                .child(
                    pen.code(number)
                        .w(px(20.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(pen.subtle()),
                )
                .child(
                    pen.code(sign)
                        .w(px(8.0))
                        .flex_shrink_0()
                        .font_weight(pen.0.profile.typography.strong)
                        .text_color(rgb(tone)),
                )
                .child(
                    pen.code(StyledText::new(text).with_runs(runs))
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden(),
                )
        }),
    )
}

/// How long it took, and the main action.
fn tail(
    pen: Pen,
    scene: Scene,
    next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let (palette, shape) = (pen.0.palette(), pen.0.profile.shape);
    let on = rgb(palette.on_accent);
    let line = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(11.0))
        .text_color(pen.muted())
        .child(pen.icon(Icon::Clock, pen.muted()))
        .child("04m 32s \u{b7} 18 tests")
        .child(div().flex_1())
        .child(
            div()
                .id("appearance-sample-next")
                .debug_selector(|| "appearance-sample-next".into())
                .tab_index(0)
                .h(px(29.0))
                .px(px(13.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .rounded(px(shape.control_radius))
                .border_2()
                .border_color(rgb(palette.accent))
                .bg(rgb(palette.accent))
                .text_size(px(12.0))
                .font_weight(pen.0.profile.typography.strong)
                .text_color(on)
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(rgb(palette.accent_hover))
                        .border_color(rgb(palette.accent_hover))
                })
                .active(|style| style.opacity(0.8))
                .focus_visible(|style| style.border_color(on))
                .on_click(next)
                .child(scene.next_label())
                .child(pen.icon(Icon::ArrowRight, on)),
        );
    match scene {
        // The line under the last run.
        Scene::Runs => pen.ruled(line.pt(pen.air(11.0, 5.0))),
        _ => line.pt(pen.air(12.0, 6.0)),
    }
}
