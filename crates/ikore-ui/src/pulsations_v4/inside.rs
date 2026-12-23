//! Inside one run (`N190`): the drawing of the version it used, with the state of every agent
//! at the moment of the replay. The blocks are small and in columns, so a whole pipeline is
//! read at once over the tabs.

use ikore_contracts::pipeline_file::{LinkKind, PipelineFileV1};

use super::history::{Ms, Run, State, agent_at, duration, first_start, last_end};
use super::lanes::ink_of;
use super::map::letters;
use super::pen::{Align, Ink, Pen};
use super::replay::{Comet, Course, paint_comet};
use crate::pipelines_v4::blocks::{
    action_title, agent_title, model_label, readable_id, role_color,
};
use crate::pipelines_v4::thumb::{faded, paint_grid};
use crate::pipelines_v4::world::{Camera, Point2, Rect, curve_direction};
use crate::theme;

const WIDTH: f32 = 132.0;
const HEIGHT: f32 = 64.0;
const GAP_X: f32 = 34.0;
const GAP_Y: f32 = 16.0;
const TOP: f32 = 54.0;
/// The bar of the replay under the drawing.
const REPLAY: f32 = 78.0;
const CLOSEST: f32 = 1.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) model: Option<String>,
    pub(crate) action: bool,
    pub(crate) rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tie {
    Forward,
    /// The work goes back to be fixed.
    Return,
    /// One agent asks another (`N72`).
    Question,
}

/// The blocks of a run and what goes from one to the other.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Drawing {
    pub(crate) blocks: Vec<Block>,
    pub(crate) ties: Vec<(usize, usize, Tie, Option<String>)>,
    pub(crate) size: Point2,
}

impl Drawing {
    /// The drawing of a run. `file` is the definition it used, when it is known: without it the
    /// agents that ran are drawn in the order they began.
    pub(crate) fn new(run: &Run, file: Option<&PipelineFileV1>) -> Self {
        let mut blocks: Vec<Block> = Vec::new();
        let mut ties = Vec::new();
        let on_roster = |id: &str| {
            run.data.roster.is_empty() || run.data.roster.iter().any(|known| known == id)
        };
        let place = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
        if let Some(file) = file {
            for agent in file
                .agents
                .iter()
                .filter(|agent| on_roster(agent.id.as_str()))
            {
                let (name, role) = agent_title(agent);
                blocks.push(Block {
                    id: agent.id.as_str().to_owned(),
                    name,
                    role: role.unwrap_or_else(|| readable_id(agent.id.as_str())),
                    model: Some(model_label(agent)),
                    action: false,
                    rect: place,
                });
            }
            for action in &file.actions {
                blocks.push(Block {
                    id: action.id.as_str().to_owned(),
                    name: action_title(action.action).0.to_owned(),
                    role: String::new(),
                    model: None,
                    action: true,
                    rect: place,
                });
            }
        }
        for agent in &run.data.agents {
            let known = blocks.iter_mut().find(|block| block.id == agent.agent_id);
            if let Some(block) = known {
                block.name.clone_from(&agent.name);
                if agent.model.is_some() {
                    block.model.clone_from(&agent.model);
                }
                continue;
            }
            blocks.push(Block {
                id: agent.agent_id.clone(),
                name: agent.name.clone(),
                role: readable_id(&agent.agent_id),
                model: agent.model.clone(),
                action: agent.action,
                rect: place,
            });
        }
        let at = |id: &str| blocks.iter().position(|block| block.id == id);
        if let Some(file) = file {
            for link in &file.links {
                let (Some(from), Some(to)) = (at(link.from.as_str()), at(link.to.as_str())) else {
                    continue;
                };
                let tie = match link.kind {
                    LinkKind::Forward => Tie::Forward,
                    LinkKind::ReviewerReturnsToAuthor => Tie::Return,
                };
                ties.push((from, to, tie, link.artifact.clone()));
            }
            for agent in &file.agents {
                for asked in &agent.permissions.consult_agents {
                    if let (Some(from), Some(to)) = (at(agent.id.as_str()), at(asked.as_str())) {
                        ties.push((from, to, Tie::Question, None));
                    }
                }
            }
        }
        // An agent no link reaches starts when another one ends: that is where it belongs.
        let tied = |index: usize| ties.iter().any(|tie| tie.0 == index || tie.1 == index);
        let mut guessed = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            let start = run.agent(&block.id).and_then(first_start);
            let Some(start) = start.filter(|_| !tied(index)) else {
                continue;
            };
            let before = blocks
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .filter_map(|(other, known)| {
                    let end = run.agent(&known.id).and_then(last_end)?;
                    (end <= start).then_some((end, other))
                })
                .max();
            if let Some((_, before)) = before {
                guessed.push((before, index, Tie::Forward, None));
            }
        }
        ties.extend(guessed);
        let mut drawing = Self {
            blocks,
            ties,
            size: [WIDTH, HEIGHT],
        };
        drawing.arrange();
        drawing
    }

    /// Columns by how far each block is from the start, rows in the order of the definition.
    fn arrange(&mut self) {
        let count = self.blocks.len();
        let mut depth = vec![0_usize; count];
        for _ in 0..count {
            for (from, to, tie, _) in &self.ties {
                if *tie == Tie::Forward && depth[*to] <= depth[*from] && depth[*from] + 1 < count {
                    depth[*to] = depth[*from] + 1;
                }
            }
        }
        let columns = depth.iter().max().map_or(1, |deepest| deepest + 1);
        let in_column = |column: usize| {
            (0..count).filter(move |_| true).filter({
                let depth = &depth;
                move |block| depth[*block] == column
            })
        };
        let most = (0..columns)
            .map(|column| in_column(column).count())
            .max()
            .unwrap_or(1)
            .max(1);
        let mut placed = Vec::with_capacity(count);
        for column in 0..columns {
            let own: Vec<usize> = in_column(column).collect();
            let first = (most - own.len()) as f32 * 0.5;
            for (row, block) in own.into_iter().enumerate() {
                let x = column as f32 * (WIDTH + GAP_X);
                let y = (first + row as f32) * (HEIGHT + GAP_Y);
                placed.push((block, Rect::new(x, y, WIDTH, HEIGHT)));
            }
        }
        for (block, rect) in placed {
            self.blocks[block].rect = rect;
        }
        self.size = [
            columns as f32 * (WIDTH + GAP_X) - GAP_X,
            most as f32 * (HEIGHT + GAP_Y) - GAP_Y,
        ];
    }

    /// The camera that shows it whole, over the tabs. `open` is the height left for it.
    pub(crate) fn camera(&self, width: f32, open: f32) -> Camera {
        let room = [width - 104.0, open - TOP - REPLAY - 18.0].map(|side| side.max(40.0));
        let k = (room[0] / self.size[0])
            .min(room[1] / self.size[1])
            .min(CLOSEST);
        Camera {
            x: (width - self.size[0] * k) * 0.5,
            y: TOP + (open - TOP - REPLAY - self.size[1] * k) * 0.5,
            k,
        }
    }

    pub(crate) fn hit(&self, camera: Camera, at: Point2) -> Option<&Block> {
        self.blocks
            .iter()
            .find(|block| camera.rect(block.rect).contains(at))
    }

    fn curve(&self, camera: Camera, from: usize, to: usize, tie: Tie) -> [Point2; 4] {
        let (a, b) = (
            camera.rect(self.blocks[from].rect),
            camera.rect(self.blocks[to].rect),
        );
        let k = camera.k;
        match tie {
            Tie::Forward if b.x > a.x => {
                let start = [a.right(), a.y + a.h * 0.5];
                let end = [b.x - 1.0, b.y + b.h * 0.5];
                let middle = (start[0] + end[0]) * 0.5;
                [start, [middle, start[1]], [middle, end[1]], end]
            }
            // Over the blocks for a question, under them for what goes back.
            Tie::Question => {
                let (start, end) = ([a.x + a.w * 0.42, a.y], [b.x + b.w * 0.58, b.y - 1.0]);
                let rise = 30.0 * k;
                [
                    start,
                    [start[0], start[1] - rise],
                    [end[0], end[1] - rise],
                    end,
                ]
            }
            _ => {
                let (start, end) = (
                    [a.x + a.w * 0.5, a.bottom()],
                    [b.x + b.w * 0.5, b.bottom() + 1.0],
                );
                let sag = 32.0 * k;
                [
                    start,
                    [start[0], start[1] + sag],
                    [end[0], end[1] + sag],
                    end,
                ]
            }
        }
    }
}

pub(crate) struct InsideLook<'a> {
    pub(crate) run: &'a Run,
    pub(crate) index: usize,
    pub(crate) at: Ms,
    pub(crate) now: Ms,
    pub(crate) selected: Option<&'a str>,
    pub(crate) hover: Option<&'a str>,
    pub(crate) comets: &'a [Comet],
    pub(crate) clock: std::time::Instant,
    pub(crate) beat: f32,
    pub(crate) size: Point2,
}

pub(crate) fn paint(pen: &mut Pen<'_>, drawing: &Drawing, camera: Camera, look: &InsideLook<'_>) {
    if pen.alpha <= 0.004 {
        return;
    }
    let area = Rect::new(0.0, 0.0, look.size[0], look.size[1]);
    if pen.alpha > 0.5 {
        let bounds = gpui::Bounds::new(
            gpui::point(gpui::px(pen.origin[0]), gpui::px(pen.origin[1])),
            gpui::size(gpui::px(look.size[0]), gpui::px(look.size[1])),
        );
        paint_grid(pen.window, bounds, camera);
    }
    pen.layer(area, |pen| {
        for (from, to, tie, label) in &drawing.ties {
            let (a, b) = (&drawing.blocks[*from], &drawing.blocks[*to]);
            let agent = look.run.agent(&a.id);
            let lit = match tie {
                Tie::Question => agent.is_some_and(|agent| {
                    use ikore_core::persistence_service::WaitFor;
                    agent
                        .waits
                        .iter()
                        .any(|wait| wait.wait == WaitFor::Call && wait.start_ms <= look.at)
                }),
                Tie::Return => agent.is_some_and(|agent| {
                    agent.turns.len() > 1 && agent_at(agent, look.at) != State::Idle
                }),
                Tie::Forward => agent.is_some_and(|agent| {
                    last_end(agent).is_some_and(|end| end <= look.at)
                        && agent_at(agent, look.at) != State::Failed
                }),
            };
            let color = match (tie, lit) {
                (Tie::Question, true) => theme::purple(),
                (Tie::Question, false) => faded(theme::purple(), 0.45),
                (_, true) => faded(theme::text(), 0.75),
                (_, false) => faded(theme::text_muted(), 0.4),
            };
            let curve = drawing.curve(camera, *from, *to, *tie);
            let dash = (*tie != Tie::Forward).then_some([4.0, 3.0]);
            pen.curve(curve, if lit { 1.6 } else { 1.1 }, color, dash);
            pen.head(curve[3], curve_direction(&curve, 1.0), 7.5, color);
            let near = look
                .hover
                .is_some_and(|hover| hover == a.id || hover == b.id);
            // The name of a link shows with the pointer on one of its ends (`F28-C4-4B-4`).
            let label = label.as_deref().filter(|_| near && *tie == Tie::Forward);
            if let Some(label) = label {
                let ink = Ink::new(10.5, theme::text()).mono();
                let middle = crate::pipelines_v4::world::curve_point(&curve, 0.5);
                pen.write(
                    label,
                    [middle[0], middle[1] - 7.0],
                    ink,
                    Align::Centre,
                    None,
                );
            }
            for comet in look.comets {
                let passes = matches!(
                    &comet.course,
                    Course::Handoff { run, agent } if *run == look.index && *agent == a.id
                );
                if passes && *tie == Tie::Forward {
                    paint_comet(pen, &curve, comet.part(look.clock));
                }
            }
        }
    });
    for block in &drawing.blocks {
        paint_block(pen, block, camera.rect(block.rect), look, 1.0);
    }
}

/// One agent: its name, what it is, how it is at the moment of the replay and for how long.
/// `words` is how much of the text shows, while the block still grows out of the map.
pub(crate) fn paint_block(
    pen: &mut Pen<'_>,
    block: &Block,
    rect: Rect,
    look: &InsideLook<'_>,
    words: f32,
) {
    let k = rect.w / WIDTH;
    let agent = look.run.agent(&block.id);
    let state = agent.map_or(State::Idle, |agent| agent_at(agent, look.at));
    let selected = look.selected == Some(block.id.as_str());
    let hovered = look.hover == Some(block.id.as_str());
    let radius = if block.action {
        rect.h * 0.38
    } else {
        10.0 * k
    };
    pen.layer(rect.inflated(8.0), |pen| {
        if state.live() {
            pen.outline(
                rect.inflated(3.0),
                radius + 3.0,
                3.0,
                faded(ink_of(state), 0.16 + 0.22 * look.beat),
            );
        } else if hovered {
            pen.outline(
                rect.inflated(3.0),
                radius + 3.0,
                1.2,
                faded(theme::accent(), 0.6),
            );
        }
        let edge = match state {
            _ if selected => theme::accent(),
            State::Idle => faded(theme::text_muted(), 0.5),
            State::Done => faded(theme::text(), 0.45),
            state => ink_of(state),
        };
        let width = if selected {
            2.0
        } else if matches!(state, State::Idle | State::Done) {
            1.1
        } else {
            1.6
        };
        pen.frame(
            rect,
            radius,
            theme::surface(),
            width,
            edge,
            state == State::Idle && !selected,
        );
        if words <= 0.02 || rect.w < 56.0 {
            return;
        }
        pen.through(words, |pen| {
            let quiet = state == State::Idle;
            let name = Ink::new(
                letters(12.5 * k).max(11.0),
                if quiet {
                    theme::text_muted()
                } else {
                    theme::text()
                },
            )
            .strong();
            if block.action {
                let at = [
                    rect.x + rect.w * 0.5,
                    rect.y + rect.h * 0.5 + name.size * 0.36,
                ];
                pen.write(&block.name, at, name, Align::Centre, Some(rect.w - 16.0));
                return;
            }
            // Three lines, so a whole pipeline is read at the size of a stage: who it is, what
            // it does and how it is. The model is in its tip and in the panel.
            let side = (11.0 * k).max(8.0);
            let line = |part: f32| rect.y + rect.h * part;
            let first = line(0.33);
            let square = (8.0 * k).max(6.5);
            pen.fill_round(
                Rect::new(
                    rect.x + side,
                    first - name.size * 0.36 - square * 0.5,
                    square,
                    square,
                ),
                2.0,
                role_color(&block.id),
            );
            let left = rect.x + side + square + 5.0;
            let small = letters(11.0 * k).max(10.0);
            let mut room = rect.right() - side - left;
            // A second turn is the news of a block: it goes on the right (`N220`).
            let turns = agent.map_or(0, |agent| {
                let began =
                    |turn: &&ikore_core::persistence_service::AgentTurn| turn.start_ms <= look.at;
                agent.turns.iter().filter(began).count()
            });
            if turns > 1 {
                let ink = Ink::new(small, theme::needs()).strong();
                let at = [rect.right() - side, first];
                room -= pen.write(&format!("↺ {turns}"), at, ink, Align::Right, None) + 6.0;
            }
            pen.write(&block.name, [left, first], name, Align::Left, Some(room));
            let wide = Some(rect.w - side * 2.0);
            if block.role != block.name {
                pen.write(
                    &block.role,
                    [rect.x + side, line(0.585)],
                    Ink::new(small, theme::text_subtle()),
                    Align::Left,
                    wide,
                );
            }
            let mut said = state.words().to_owned();
            let ink = Ink::new(small, theme::text());
            if let Some(agent) = agent.filter(|_| !quiet) {
                let end = last_end(agent).unwrap_or(look.now).min(look.at);
                // Who waits says for how long it has been waiting.
                let wait = |wait: &&ikore_core::persistence_service::AgentWait| {
                    wait.start_ms <= look.at && wait.end_ms.is_none_or(|end| end > look.at)
                };
                let waiting = agent.waits.iter().find(wait).filter(|_| state.waits());
                let start = waiting.map(|wait| wait.start_ms).or(first_start(agent));
                let end = if waiting.is_some() {
                    look.at.min(look.now)
                } else {
                    end
                };
                let took = duration(end - start.unwrap_or(end));
                let whole = format!("{said} · {took}");
                let short = took
                    .replace(" h", "h")
                    .replace(" min", "m")
                    .replace(" s", "s");
                said = if wide.is_none_or(|room| pen.measure(&whole, ink) <= room) {
                    whole
                } else {
                    format!("{said} · {short}")
                };
            }
            let color = match state {
                State::Idle => theme::text_subtle(),
                State::Done => theme::text_muted(),
                state => ink_of(state),
            };
            pen.write(
                &said,
                [rect.x + side, line(0.84)],
                Ink::new(small, color),
                Align::Left,
                wide,
            );
        });
    });
}
