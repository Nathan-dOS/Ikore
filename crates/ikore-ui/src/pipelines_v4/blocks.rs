//! The blocks of a pipeline seen up close (`N160`, `N161`): each block scales with the camera,
//! says who works, what it does and how it is going, and offers the three jumps (`N186`).

use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, Render, SharedString, Window, div,
    prelude::*, px,
};
use ikore_contracts::custom_pipeline::StepTransport;
use ikore_contracts::pipeline_file::{ActionNodeKind, AgentBlockV1, LinkKind, PipelineFileV1};
use ikore_core::llm::AgentRole;
use ikore_core::terminals::{
    CliBackend, PermissionCapability, PermissionGuarantee, adapter_permission_guarantee,
};

use super::thumb::faded;
use super::world::{ACTION_HEIGHT, AGENT_HEIGHT, GraphNode, Rect};
use super::{NodeRuntimeView, ParallelKind, PipelineTileEntry, TileUrgency, loop_round_chip};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{icon, text_tooltip};

/// How a state reads on chips, tabs and tiles: one word, one colour, one soft fill.
pub(crate) fn state_ink(urgency: TileUrgency) -> (gpui::Rgba, gpui::Rgba) {
    match urgency {
        TileUrgency::NeedsYou => (theme::needs(), theme::needs_soft()),
        TileUrgency::Failed => (theme::danger(), theme::danger_soft()),
        TileUrgency::Running => (theme::running(), theme::running_soft()),
        TileUrgency::WaitingQuota => (theme::warning(), theme::warning_soft()),
        TileUrgency::Done => (theme::success(), theme::success_soft()),
        TileUrgency::Idle => (theme::text_muted(), theme::surface_raised()),
    }
}

/// `patch-notes` becomes `Patch notes`: ids are written for files, not for people.
pub(crate) fn readable_id(id: &str) -> String {
    let words = id.replace(['-', '_'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => words,
    }
}

/// The agent's name and, when it says something the name does not, its role.
pub(crate) fn agent_title(agent: &AgentBlockV1) -> (String, Option<String>) {
    let role = readable_id(agent.id.as_str());
    match agent.display_name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            let same = name.eq_ignore_ascii_case(&role);
            (name.to_owned(), (!same).then_some(role))
        }
        _ => (role, None),
    }
}

pub(crate) fn action_title(kind: ActionNodeKind) -> (&'static str, &'static str) {
    match kind {
        ActionNodeKind::Commit => ("Commit", "Commits in your name, with your hooks"),
        ActionNodeKind::PullRequest => ("Open PR", "Opens the pull request from this branch"),
        ActionNodeKind::WaitChecks => ("Wait for checks", "Reads the PR checks until they finish"),
    }
}

/// The colour of a role, read from what the agent is called in the definition.
pub(crate) fn role_color(id: &str) -> gpui::Rgba {
    theme::agent_color(role_of(id))
}

pub(crate) fn role_of(id: &str) -> AgentRole {
    let id = id.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| id.contains(word));
    if has(&["intake", "triage", "router"]) {
        AgentRole::IntakeRouter
    } else if has(&["spec", "plan", "architect"]) {
        AgentRole::TaskSpecifier
    } else if has(&["contract", "reader", "judge"]) {
        AgentRole::ContractAgent
    } else if has(&["visual", "present"]) {
        AgentRole::Visualizer
    } else if has(&["test", "repro", "verif", "check"]) {
        AgentRole::TestAgent
    } else if has(&["review", "integrat", "audit", "secur"]) {
        AgentRole::Integrator
    } else if has(&["learn", "analy", "improve"]) {
        AgentRole::LearningAgent
    } else if has(&["feature", "discover"]) {
        AgentRole::FeatureAgent
    } else if has(&["writ", "message", "summary", "note", "scribe"]) {
        AgentRole::NotesScribe
    } else {
        AgentRole::BackendAgent
    }
}

/// The model as people say it; the CLI's name when the definition leaves the model open.
pub(crate) fn model_label(agent: &AgentBlockV1) -> String {
    let step = &agent.agent;
    step.model
        .as_deref()
        .or(step.model_profile.as_deref())
        .or(step.backend.as_deref())
        .map(|model| model.trim_start_matches("claude-").replace('_', " "))
        .unwrap_or_else(|| "project default".into())
}

/// Whether the app itself holds the agent to its permissions, or part of them is only asked for
/// in the prompt (`N53`). Read from the adapter that would run it.
pub(crate) fn prompt_only_rules(agent: &AgentBlockV1) -> Vec<&'static str> {
    if agent.agent.transport != StepTransport::Cli {
        return Vec::new();
    }
    let Some(backend) = agent.agent.backend.as_deref().and_then(CliBackend::parse) else {
        return Vec::new();
    };
    let permissions = &agent.permissions;
    let mut rules = Vec::new();
    let mut ask = |capability: PermissionCapability, rule: &'static str| {
        if adapter_permission_guarantee(backend, capability) == PermissionGuarantee::PromptRequested
        {
            rules.push(rule);
        }
    };
    ask(PermissionCapability::WriteFiles, "Where it may write");
    ask(
        PermissionCapability::RunCommands,
        "Which commands it may run",
    );
    if !permissions.internet {
        ask(PermissionCapability::Internet, "No internet access");
    }
    if !agent.allow_cli_subagents {
        ask(PermissionCapability::ForbidSubagents, "No subagents");
    }
    rules
}

struct Mark {
    text: &'static str,
    ink: gpui::Rgba,
    dashed: bool,
    tip: SharedString,
}

fn marks(
    agent: &AgentBlockV1,
    run: Option<&NodeRuntimeView>,
    node: &GraphNode,
    parallel: ParallelKind,
) -> Vec<Mark> {
    let mut marks = Vec::new();
    let asked = prompt_only_rules(agent);
    marks.push(if asked.is_empty() {
        Mark {
            text: "G",
            ink: theme::success(),
            dashed: false,
            tip: "The app guarantees this agent's permissions".into(),
        }
    } else {
        Mark {
            text: "P",
            ink: theme::warning(),
            dashed: false,
            tip: format!(
                "Only asked for in the prompt: {}",
                asked.join(", ").to_lowercase()
            )
            .into(),
        }
    });
    if node.cross_project {
        marks.push(Mark {
            text: "↗",
            ink: theme::warning(),
            dashed: false,
            tip: run
                .and_then(|run| run.cross_project_source.as_deref())
                .map_or_else(
                    || "Receives content of another project".into(),
                    |project| format!("Reads the project {project}").into(),
                ),
        });
    }
    if agent.checkpoint.is_some() {
        marks.push(Mark {
            text: "✓?",
            ink: theme::text_muted(),
            dashed: false,
            tip: "Waits for your review when it finishes".into(),
        });
    }
    if let Some(rounds) = agent.loop_config.as_ref().filter(|l| l.enabled) {
        marks.push(Mark {
            text: "↺",
            ink: theme::running(),
            dashed: false,
            tip: format!(
                "When a check fails, the work comes back to this agent, up to {} times",
                rounds.max_auto_rounds
            )
            .into(),
        });
    }
    if parallel != ParallelKind::Sequential {
        marks.push(Mark {
            text: "∥",
            ink: if parallel == ParallelKind::WillRunInParallel {
                theme::text()
            } else {
                theme::text_muted()
            },
            dashed: parallel == ParallelKind::MayRunInParallel,
            tip: parallel.tooltip().into(),
        });
    }
    if node.branch_only {
        marks.push(Mark {
            text: "new",
            ink: theme::needs(),
            dashed: false,
            tip: "This agent only exists on this branch".into(),
        });
    }
    marks
}

/// What a block says while it has nothing of its own to tell.
fn quiet_state(has_run: bool, read_only: bool) -> &'static str {
    match (has_run, read_only) {
        (_, true) => "definition",
        (true, false) => "waits its turn",
        (false, false) => "no run yet",
    }
}

/// The size of the text of a block, in half pixels. While the camera flies, a size of its own for
/// every frame would have every letter drawn again: it takes one size per pixel, from the half
/// pixels most blocks rest at, so landing draws no new letters.
pub(crate) fn type_size(size: f32, flying: bool) -> gpui::Pixels {
    let size = size.max(1.0);
    px(if flying {
        size.floor() + 0.5
    } else {
        (size * 2.0).round() * 0.5
    })
}

/// Everything about where and how a block is drawn this frame.
pub(crate) struct BlockFrame {
    pub(crate) rect: Rect,
    pub(crate) scale: f32,
    pub(crate) opacity: f32,
    /// `0..1`, the breath of a block that is working.
    pub(crate) pulse: f32,
    pub(crate) selected: bool,
    pub(crate) dragging: bool,
    pub(crate) read_only: bool,
    /// The camera is on its way.
    pub(crate) flying: bool,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn agent_block(
    tile: &PipelineTileEntry,
    agent: &AgentBlockV1,
    node: &GraphNode,
    parallel: ParallelKind,
    overlap: Option<&str>,
    frame: &BlockFrame,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let s = |value: f32| px(value * frame.scale);
    let t = |value: f32| type_size(value * frame.scale, frame.flying);
    let run = tile.node_runtime.get(&node.id);
    let has_run = tile.has_run();
    let urgency = run.and_then(|run| run.urgency).unwrap_or(TileUrgency::Idle);
    let (ink, soft) = state_ink(urgency);
    let state = run
        .map(|run| run.status_label.as_str())
        .filter(|label| !label.is_empty() && urgency != TileUrgency::Idle)
        .unwrap_or_else(|| quiet_state(has_run, frame.read_only))
        .to_owned();
    let summary = run
        .map(|run| run.summary.clone())
        .filter(|summary| !summary.is_empty())
        .unwrap_or_else(|| first_sentence(&agent.instructions));
    let (name, role) = agent_title(agent);
    let role_missing = role.is_none();
    let round = run.and_then(|run| loop_round_chip(run.loop_round, run.loop_max));
    let has_round = round.is_some();
    let working = matches!(urgency, TileUrgency::Running | TileUrgency::NeedsYou);
    let border = if overlap.is_some() || urgency == TileUrgency::Failed {
        theme::danger()
    } else if frame.selected {
        theme::accent()
    } else if working {
        ink
    } else if node.branch_only {
        theme::needs()
    } else {
        theme::border_strong()
    };
    let id = node.id.clone();
    let pipeline = tile.id.clone();
    let selector = format!("pipeline-node:{pipeline}:{id}");
    let group = SharedString::from(selector.clone());
    // The card is written when the pointer rests on the block, not on every frame.
    let card = (cx.weak_entity(), pipeline.clone(), id.clone());
    let conflict = overlap.map(str::to_owned);

    let press = (pipeline.clone(), id.clone(), [node.rect.x, node.rect.y]);
    let open = (pipeline.clone(), id.clone());
    let look = crate::appearance::profiles::active();
    let v4 = look.is_v4();
    let divider = look.profile.shape.divider;
    let pad_x = (11.0 * frame.scale).max(1.0);
    let pad_y = (9.0 * frame.scale).max(1.0);
    let focus_border = if !v4 && border == theme::accent() {
        theme::text()
    } else {
        theme::accent()
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .absolute()
        .left(px(frame.rect.x))
        .top(px(frame.rect.y))
        .w(px(frame.rect.w))
        .h(px(AGENT_HEIGHT * frame.scale))
        .opacity(frame.opacity)
        .rounded(s(crate::appearance::geometry::card_radius(10.0)))
        .border(px(if v4 { 1.0 } else { divider }))
        .border_color(border)
        .bg(theme::surface())
        .when(frame.dragging, |block| {
            block.shadow(theme::card_shadow()).cursor_grabbing()
        })
        .when(!frame.dragging, |block| block.cursor_pointer())
        .when(working && !frame.dragging, |block| {
            block.shadow(vec![gpui::BoxShadow {
                color: faded(ink, 0.10 + 0.25 * frame.pulse).into(),
                offset: gpui::point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0 + 2.5 * frame.pulse),
            }])
        })
        .when(!working && !frame.selected, |block| {
            block.hover(|style| style.border_color(theme::text_muted()))
        })
        .px(px(if v4 {
            pad_x
        } else {
            (pad_x + 1.0 - divider).max(0.0)
        }))
        .py(px(if v4 {
            pad_y
        } else {
            (pad_y + 1.0 - divider).max(0.0)
        }))
        .flex()
        .flex_col()
        .tab_index(0)
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(focus_border)
                    .px(px((pad_x - 1.0).max(0.0)))
                    .py(px((pad_y - 1.0).max(0.0)))
            }
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (pipeline, id, origin) = press.clone();
                model.begin_block_drag(pipeline, id, origin, event.position);
            }),
        )
        .on_click(cx.listener(move |model, _, window, cx| {
            if model.canvas_press_moved() {
                return;
            }
            let (pipeline, id) = open.clone();
            model.open_v4_agent_inspector(pipeline, id, Some(window), cx);
        }))
        .tooltip(move |_, cx| {
            let (model, pipeline, id) = &card;
            let card = model
                .upgrade()
                .and_then(|model| {
                    let model = model.read(cx);
                    let state = &model.pipelines_v4;
                    let tile = state.tile(pipeline)?;
                    let file = tile.file.as_ref()?;
                    let agent = file.agents.iter().find(|agent| agent.id.as_str() == id)?;
                    let shown = state.shown_execution(pipeline);
                    let held = tile
                        .executions
                        .iter()
                        .find(|run| Some(&run.execution_id) == shown.as_ref())
                        .map_or(&[][..], |run| &run.files_held);
                    let role = model.dock_agent_of(pipeline, id);
                    let newest = crate::agent_dock_view::agent_runs(model, &role, cx)
                        .into_iter()
                        .next();
                    let spent = newest
                        .as_ref()
                        .and_then(crate::agent_console::view::run_duration_ms)
                        .map(|ms| ms / 60_000);
                    let run = tile.node_runtime.get(id);
                    // Read when the card shows, so it is never older than the pointer.
                    let tokens = match (model.pipelines_core(), &newest) {
                        (Some(core), Some(newest)) => {
                            core.persistence().tokens_of_terminal_run(&newest.id)
                        }
                        _ => run.and_then(|run| run.demo_tokens),
                    };
                    let work = AgentWork {
                        run,
                        conflict: conflict.as_deref(),
                        spent_minutes: spent,
                        tokens,
                        held,
                    };
                    Some(BlockCard::new(file, agent, &work))
                })
                .unwrap_or_default();
            cx.new(|_| card).into()
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(s(7.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(s(9.0))
                        .rounded(s(3.0))
                        .bg(role_color(&node.id)),
                )
                .child(
                    div()
                        .flex_shrink()
                        .min_w_0()
                        .truncate()
                        .text_size(t(13.5))
                        .line_height(s(18.0))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(name),
                )
                .when_some(role, |row, role| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(t(12.0))
                            .line_height(s(18.0))
                            .text_color(theme::text_muted())
                            .child(role),
                    )
                })
                .when(role_missing, |row| row.child(div().flex_1()))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(s(3.0))
                        .children(
                            marks(agent, run, node, parallel)
                                .into_iter()
                                .map(|mark| mark_chip(&tile.id, &node.id, mark, frame)),
                        ),
                ),
        )
        .child(
            div()
                .mt(s(6.0))
                .h(s(32.0))
                .overflow_hidden()
                .line_clamp(2)
                .text_size(t(12.0))
                .line_height(s(16.0))
                .text_color(theme::text_muted())
                .child(summary),
        )
        .child(
            div()
                .mt_auto()
                .flex()
                .items_center()
                .gap(s(6.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .h(s(19.0))
                        .px(s(8.0))
                        .rounded_full()
                        .bg(soft)
                        .flex()
                        .items_center()
                        .gap(s(5.0))
                        .text_size(t(11.5))
                        .text_color(theme::words(ink))
                        .child(div().size(s(6.0)).rounded_full().bg(ink))
                        .child(state),
                )
                .when_some(round, |row, round| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .h(s(18.0))
                            .px(s(6.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme::mix(theme::running(), theme::border(), 0.5))
                            .flex()
                            .items_center()
                            .font_family(theme::code_font())
                            .text_size(t(10.5))
                            .text_color(theme::running())
                            .child(round),
                    )
                })
                // The round takes the place of the model; the card and the panel have both.
                .when(!has_round, |row| {
                    row.child(div().flex_1()).child(
                        div()
                            .min_w_0()
                            .max_w(s(96.0))
                            .px(s(4.0))
                            .rounded(s(4.0))
                            .border_1()
                            .border_color(theme::border())
                            .frame()
                            .truncate()
                            .font_family(theme::code_font())
                            .text_size(t(10.5))
                            .line_height(s(16.0))
                            .text_color(theme::text_subtle())
                            .child(model_label(agent)),
                    )
                }),
        )
        .child(jumps(&tile.id, &node.id, group, frame.selected, cx))
        .into_any_element()
}

fn first_sentence(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    match line.split_once(". ") {
        Some((first, _)) => format!("{first}."),
        None => line.to_owned(),
    }
}

fn mark_chip(tile: &str, block: &str, mark: Mark, frame: &BlockFrame) -> AnyElement {
    let scale = frame.scale;
    let s = |value: f32| px(value * scale);
    let t = |value: f32| type_size(value * scale, frame.flying);
    div()
        .id(SharedString::from(format!(
            "block-mark:{tile}:{block}:{}",
            mark.text
        )))
        .flex_shrink_0()
        .h(s(16.0))
        .px(s(4.0))
        .rounded(s(4.0))
        .border_1()
        .border_color(theme::mix(mark.ink, theme::border(), 0.42))
        .when(mark.dashed, |chip| chip.border_dashed())
        .flex()
        .items_center()
        .font_family(if mark.text.is_ascii() {
            theme::code_font()
        } else {
            theme::ui_font()
        })
        .text_size(t(10.0))
        .text_color(theme::words(mark.ink))
        .tooltip(text_tooltip(mark.tip))
        .map(|chip| {
            // The UI font has no parallel sign: two bars say it.
            if mark.text == "∥" {
                let bar = || div().w(s(1.6)).h(s(8.0)).rounded(s(1.0)).bg(mark.ink);
                chip.gap(s(2.4)).child(bar()).child(bar())
            } else {
                chip.child(mark.text)
            }
        })
        .into_any_element()
}

/// The three jumps that leave with this agent (`N186`, `N189`), over the top edge of the block.
fn jumps(
    pipeline: &str,
    block: &str,
    group: SharedString,
    selected: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let jump = |name: &'static str,
                glyph: Icon,
                tip: &'static str,
                view: Option<AppView>,
                cx: &mut Context<AppModel>| {
        let selector = format!("node-jump-{name}:{block}");
        let (pipeline, block) = (pipeline.to_owned(), block.to_owned());
        let look = crate::appearance::profiles::active();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .size(px(24.0))
            .rounded(px(7.0))
            .control_corners()
            .border(px(if look.is_v4() {
                1.0
            } else {
                look.profile.shape.outline
            }))
            .border_color(theme::border_strong())
            .bg(theme::surface())
            .shadow(theme::card_shadow())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent()))
            .when(
                selected && !crate::appearance::profiles::active().is_v4(),
                |s| {
                    s.tab_index(0)
                        .focus_visible(|style| style.border_2().border_color(theme::accent()))
                },
            )
            .tooltip(text_tooltip(tip))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |model, _, window, cx| {
                cx.stop_propagation();
                model.jump_from_block(&pipeline, &block, view, window, cx);
            }))
            .child(icon(glyph, px(13.0), theme::text_muted()))
    };
    div()
        .absolute()
        .top(px(-21.0))
        .right(px(8.0))
        .flex()
        .gap(px(3.0))
        .when(!selected, |row| {
            row.invisible()
                .group_hover(group.clone(), |style| style.visible())
        })
        .child(jump(
            "logs",
            Icon::ScrollText,
            "See this run in Logs",
            Some(AppView::Logs),
            cx,
        ))
        .child(jump(
            "term",
            Icon::Terminal,
            "See this agent's terminal",
            None,
            cx,
        ))
        .child(jump(
            "obs",
            Icon::Vault,
            "See what it read in the Observatory",
            Some(AppView::Vault),
            cx,
        ))
        .into_any_element()
}

pub(crate) fn action_block(
    tile: &PipelineTileEntry,
    kind: ActionNodeKind,
    node: &GraphNode,
    frame: &BlockFrame,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let s = |value: f32| px(value * frame.scale);
    let t = |value: f32| type_size(value * frame.scale, frame.flying);
    let (name, summary) = action_title(kind);
    let run = tile.node_runtime.get(&node.id);
    let urgency = run.and_then(|run| run.urgency).unwrap_or(TileUrgency::Idle);
    let (ink, _) = state_ink(urgency);
    let state = run
        .map(|run| run.status_label.clone())
        .filter(|label| !label.is_empty() && urgency != TileUrgency::Idle);
    let summary = run
        .map(|run| run.summary.clone())
        .filter(|summary| !summary.is_empty())
        .unwrap_or_else(|| summary.to_owned());
    let selector = format!("pipeline-action:{}:{}", tile.id, node.id);
    let press = (tile.id.clone(), node.id.clone(), [node.rect.x, node.rect.y]);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(frame.rect.x))
        .top(px(frame.rect.y))
        .w(px(frame.rect.w))
        .h(px(ACTION_HEIGHT * frame.scale))
        .opacity(frame.opacity)
        .rounded(s(crate::appearance::geometry::card_radius(10.0)))
        .border_1()
        .border_dashed()
        .border_color(if urgency == TileUrgency::Idle {
            theme::border_strong()
        } else {
            ink
        })
        .bg(theme::surface_raised())
        .cursor_pointer()
        .px(s(11.0))
        .py(s(9.0))
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (pipeline, id, origin) = press.clone();
                model.begin_block_drag(pipeline, id, origin, event.position);
            }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(s(7.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(s(9.0))
                        .rounded(s(3.0))
                        .bg(theme::text_muted()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(t(13.5))
                        .line_height(s(18.0))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(name),
                ),
        )
        .child(
            div()
                .mt(s(5.0))
                .truncate()
                .text_size(t(12.0))
                .line_height(s(16.0))
                .text_color(theme::text_muted())
                .child(summary),
        )
        .child(
            div()
                .mt_auto()
                .text_size(t(11.0))
                .line_height(s(14.0))
                .text_color(if state.is_some() {
                    theme::words(ink)
                } else {
                    theme::text_subtle()
                })
                .child(match state {
                    Some(state) => format!("runs in the app · {state}"),
                    None => "runs in the app".to_owned(),
                }),
        )
        .into_any_element()
}

/// What the run on screen says about one agent.
struct AgentWork<'a> {
    run: Option<&'a NodeRuntimeView>,
    /// Another agent would write the same files.
    conflict: Option<&'a str>,
    spent_minutes: Option<u64>,
    tokens: Option<u64>,
    /// Files the run holds until it ends (`N35`).
    held: &'a [String],
}

/// Level 2 of a block: what resting the pointer on it tells (`N161`).
#[derive(Default)]
pub(crate) struct BlockCard {
    title: SharedString,
    subtitle: SharedString,
    rows: Vec<(&'static str, SharedString, gpui::Rgba)>,
}

impl BlockCard {
    fn new(file: &PipelineFileV1, agent: &AgentBlockV1, work: &AgentWork<'_>) -> Self {
        let run = work.run;
        let id = agent.id.as_str();
        let name_of = |id: &str| {
            file.agents
                .iter()
                .find(|other| other.id.as_str() == id)
                .map_or_else(|| readable_id(id), |other| agent_title(other).0)
        };
        let handoffs = |incoming: bool| {
            file.links
                .iter()
                .filter(|link| link.kind == LinkKind::Forward)
                .filter_map(|link| {
                    let (own, other) = if incoming {
                        (&link.to, &link.from)
                    } else {
                        (&link.from, &link.to)
                    };
                    (own.as_str() == id).then(|| {
                        let artifact = link.artifact.as_deref().unwrap_or("its result");
                        let way = if incoming { "from" } else { "to" };
                        format!("{artifact} {way} {}", name_of(other.as_str()))
                    })
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let muted = theme::text_muted();
        let mut rows: Vec<(&'static str, SharedString, gpui::Rgba)> = Vec::new();
        if let Some(reason) = work.conflict {
            rows.push(("Conflict", reason.to_owned().into(), theme::danger()));
        }
        let mut receives = handoffs(true);
        if file.input.delivery.iter().any(|entry| entry.as_str() == id) {
            receives = if receives.is_empty() {
                "the request that starts the pipeline".into()
            } else {
                format!("the request that starts the pipeline, {receives}")
            };
        }
        if !receives.is_empty() {
            rows.push(("Receives", receives.into(), muted));
        }
        let sends = handoffs(false);
        if !sends.is_empty() {
            rows.push(("Sends", sends.into(), muted));
        }
        let folders = &agent.permissions.write_files.folders;
        rows.push((
            "Writes to",
            if folders.is_empty() {
                "nothing: it only reads".into()
            } else {
                folders.join(", ").into()
            },
            muted,
        ));
        if !agent.permissions.run_commands.is_empty() {
            let commands = agent
                .permissions
                .run_commands
                .iter()
                .map(|command| {
                    std::iter::once(command.executable.as_str())
                        .chain(command.args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
                .join(", ");
            rows.push(("Commands", commands.into(), muted));
        }
        let used = [
            work.spent_minutes.map(|minutes| match minutes {
                0 => "under a minute".to_owned(),
                minutes => format!("{minutes} min"),
            }),
            work.tokens.map(|tokens| {
                let count = crate::shell::compact_count(tokens).replace(".0", "");
                format!("{count} tokens")
            }),
        ];
        let limits = [
            agent
                .limits
                .max_duration_secs
                .map(|seconds| format!("{} min", seconds.div_ceil(60))),
            agent.limits.max_turns.map(|turns| format!("{turns} turns")),
        ];
        for (name, parts) in [("Used", used), ("Limits", limits)] {
            let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            if !text.is_empty() {
                rows.push((name, text.into(), muted));
            }
        }
        let holds: Vec<&str> = work
            .held
            .iter()
            .map(String::as_str)
            .filter(|path| {
                folders
                    .iter()
                    .any(|folder| path.starts_with(folder.as_str()))
            })
            .collect();
        if !holds.is_empty() {
            let mut text = holds.iter().take(3).copied().collect::<Vec<_>>().join(", ");
            if holds.len() > 3 {
                text.push_str(&format!(" and {} more", holds.len() - 3));
            }
            rows.push(("Holds", text.into(), muted));
        }
        if let Some(run) = run.filter(|run| !run.sky_searches.is_empty()) {
            let count = run.sky_searches.len();
            rows.push((
                "Sky",
                if count == 1 {
                    "1 search".into()
                } else {
                    format!("{count} searches").into()
                },
                muted,
            ));
        }
        let asked = prompt_only_rules(agent);
        rows.push(if asked.is_empty() {
            ("Rules", "the app guarantees them".into(), theme::success())
        } else {
            (
                "Rules",
                format!(
                    "only asked for in the prompt: {}",
                    asked.join(", ").to_lowercase()
                )
                .into(),
                theme::warning(),
            )
        });
        let (name, role) = agent_title(agent);
        let mut subtitle = role.unwrap_or_default();
        if !subtitle.is_empty() {
            subtitle.push_str(" · ");
        }
        subtitle.push_str(&model_label(agent));
        if let Some(prior) = run.and_then(|run| run.prior_name.as_deref()) {
            subtitle.push_str(&format!(" · was {prior}"));
        }
        Self {
            title: name.into(),
            subtitle: subtitle.into(),
            rows,
        }
    }
}

impl Render for BlockCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "pipeline-block-card".into())
            .w(px(330.0))
            .p(px(12.0))
            .rounded(px(theme::RADIUS_CARD))
            .card_corners()
            .border_1()
            .border_color(theme::border_strong())
            .frame()
            .bg(theme::surface())
            .shadow(theme::floating_shadow())
            .font_family(theme::ui_font())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(7.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(self.subtitle.clone()),
                    ),
            )
            .children(self.rows.iter().map(|(name, value, ink)| {
                div()
                    .flex()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .child(
                        div()
                            .w(px(68.0))
                            .flex_shrink_0()
                            .text_color(theme::text_subtle())
                            .child(*name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme::words(*ink))
                            .child(value.clone()),
                    )
            }))
    }
}
