//! The run the developer is looking at, in the right panel (`N164`, `N181`, `UF9`): what it is and
//! how it goes on top, then the next step, the links, the files it holds and its agents.

use gpui::{AnyElement, App, Context, FontWeight, SharedString, div, prelude::*, px};

use super::blocks::{agent_title, model_label, role_color, state_ink};
use super::terminals_tab::model_chip;
use super::{
    ExecutionTabItem, GridTileKind, IMPLEMENTATION, PipelineTileEntry, PipelinesTab, TileUrgency,
};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, state_mark, text_tooltip};

/// What the panel shows: a pipeline and, when it has run, one of its runs.
pub(crate) struct ShownRun<'a> {
    pub(crate) tile: &'a PipelineTileEntry,
    pub(crate) run: Option<&'a ExecutionTabItem>,
}

/// The run behind the selection: the pipeline on screen, else the run selected in the sidebar.
pub(crate) fn shown_run<'a>(model: &'a AppModel, cx: &App) -> Option<ShownRun<'a>> {
    let state = &model.pipelines_v4;
    let selected = model.pulsations.read(cx).active_id();
    let tile = state
        .selected_pipeline_id()
        .and_then(|id| state.tile(id))
        .or_else(|| {
            state.tiles.iter().find(|tile| {
                tile.executions
                    .iter()
                    .any(|run| Some(run.execution_id.as_str()) == selected.as_deref())
            })
        })
        .or_else(|| state.tiles.iter().find(|tile| !tile.executions.is_empty()))?;
    if tile.kind == GridTileKind::ArchitectureDrawing {
        return None;
    }
    let wanted = state.shown_execution(&tile.id).or(selected);
    let run = tile
        .executions
        .iter()
        .find(|run| Some(run.execution_id.as_str()) == wanted.as_deref())
        .or_else(|| tile.executions.first());
    Some(ShownRun { tile, run })
}

pub(crate) fn state_text(urgency: TileUrgency) -> &'static str {
    match urgency {
        TileUrgency::NeedsYou => "needs you",
        TileUrgency::Failed => "failed",
        TileUrgency::Running => "running",
        TileUrgency::WaitingQuota => "waiting for quota",
        TileUrgency::Done => "done",
        TileUrgency::Idle => "never ran",
    }
}

pub(crate) fn state_chip(text: impl Into<SharedString>, urgency: TileUrgency) -> AnyElement {
    let (ink, soft) = state_ink(urgency);
    div()
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .bg(soft)
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .text_color(theme::words(ink))
        .child(div().size(px(6.0)).rounded_full().bg(ink))
        .child(text.into())
        .into_any_element()
}

/// A titled block of the panel. Blocks are divided by a hairline, not boxed.
pub(crate) fn section(title: &'static str, tip: Option<&'static str>) -> gpui::Div {
    let title: SharedString = title.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(11.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title.clone())
                .when_some(tip, |row, tip| {
                    row.child(info_tip(format!("panel-{title}"), tip))
                }),
        )
}

fn quiet(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(px(12.5))
        .text_color(theme::text_subtle())
        .child(text.into())
        .into_any_element()
}

/// The head of the panel: which run this is, how it goes and what can be done with it.
pub(crate) fn header(
    model: &AppModel,
    shown: &ShownRun<'_>,
    toggle: AnyElement,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let ShownRun { tile, run } = shown;
    let urgency = run.map_or(TileUrgency::Idle, |run| run.urgency);
    let project = model.open_project_name(cx).unwrap_or_default();
    let looking = model.inspected_branch.clone();
    let branch = looking
        .clone()
        .or_else(|| model.active_branch_name(cx))
        .unwrap_or_default();
    let kind = match tile.kind {
        GridTileKind::DefaultPipeline if !tile.is_default_copy => "default pipeline",
        GridTileKind::DefaultPipeline => "your copy",
        _ => "your pipeline",
    };
    let place = [project.as_str(), branch.as_str(), kind]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let live = matches!(
        urgency,
        TileUrgency::Running | TileUrgency::NeedsYou | TileUrgency::WaitingQuota
    );
    let run_id = run.map(|run| run.execution_id.clone());
    // What "Ask the Companion" attaches: the run shown, by its name.
    let about = run.map(|run| {
        let name = run.title.as_deref().unwrap_or(&tile.title);
        (run.execution_id.clone(), format!("{name} {}", run.label))
    });
    // The history of the run links to what was asked about it (`N134`).
    let asked: Vec<(String, String)> = run_id
        .iter()
        .flat_map(|run| {
            model
                .companion
                .conversations
                .iter()
                .filter(move |conversation| {
                    conversation
                        .attachments
                        .iter()
                        .any(|attachment| &attachment.subject_id == run)
                })
        })
        .take(3)
        .map(|conversation| (conversation.id.clone(), conversation.title.clone()))
        .collect();
    let paused = run.is_some_and(|run| run.paused);
    let can_pause = live && tile.id != IMPLEMENTATION;
    let jump = |id: &'static str,
                glyph: Icon,
                text: &'static str,
                view: AppView,
                cx: &mut Context<AppModel>| {
        let tile = tile.id.clone();
        small_btn(
            id,
            text,
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, window, cx| model.jump_from_tile(&tile, view, window, cx),
        )
        .child(icon(glyph, px(12.0), theme::text_muted()))
        .flex_row_reverse()
    };
    div()
        .id("panel-run-header")
        .debug_selector(|| "panel-run-header".into())
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(11.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .h(px(16.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .child(place),
                )
                .child(div().mr(px(-6.0)).child(toggle)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(state_mark(
                    "panel-run-state",
                    super::canvas_view::state_of(urgency),
                    px(16.0),
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.0))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(run.map_or_else(
                            || tile.title.clone(),
                            |run| run.title.clone().unwrap_or_else(|| tile.title.clone()),
                        )),
                )
                .when_some(run.map(|run| run.label.clone()), |row, label| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(16.0))
                            .text_color(theme::text_subtle())
                            .child(label),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(state_chip(
                    run.map(|run| run.status_text.clone())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| {
                            if looking.is_some() {
                                "read-only".into()
                            } else {
                                state_text(urgency).into()
                            }
                        }),
                    urgency,
                ))
                .when_some(run.and_then(|run| run.elapsed.clone()), |row, elapsed| {
                    row.child(div().flex_shrink_0().child(elapsed))
                })
                .when_some(run.and_then(|run| run.trigger.clone()), |row, trigger| {
                    row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_subtle())
                            .child(trigger),
                    )
                }),
        )
        .child(
            div()
                .mt(px(2.0))
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .when_some(run_id.clone().filter(|_| can_pause), |row, id| {
                    row.child(small_btn(
                        "panel-run-pause",
                        if paused { "Resume" } else { "Pause" },
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        move |model, _, cx| model.toggle_pipeline_pause(&id, cx),
                    ))
                })
                .when_some(run_id.filter(|_| live), |row, id| {
                    row.child(
                        small_btn(
                            "panel-run-stop",
                            "Stop…",
                            ButtonVariant::Secondary,
                            true,
                            cx,
                            move |model, _, cx| model.ask_to_stop_run(&id, cx),
                        )
                        .text_color(theme::danger())
                        .border_color(theme::mix(
                            theme::danger(),
                            theme::border(),
                            0.5,
                        )),
                    )
                })
                .child(jump(
                    "panel-run-pulsations",
                    Icon::Activity,
                    "Pulsations",
                    AppView::Pulsations,
                    cx,
                ))
                .child(jump(
                    "panel-run-forge",
                    Icon::Hammer,
                    "Forge",
                    AppView::Forge,
                    cx,
                ))
                .child(small_btn(
                    "panel-run-companion",
                    "Ask the Companion",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, window, cx| {
                        model.ask_companion_about_run(about.clone(), window, cx)
                    },
                )),
        )
        .children(asked.into_iter().map(|(conversation, title)| {
            let selector = format!("panel-run-asked:{conversation}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|link| link.text_color(theme::text()))
                .focus_visible(|link| link.text_color(theme::accent()))
                .child(icon(Icon::Sparkles, px(12.0), theme::purple()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("Asked the Companion: {title}")),
                )
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.open_companion_chat(conversation.clone(), cx)
                }))
        }))
        .into_any_element()
}

struct Suggestion {
    text: String,
    action: Option<(&'static str, &'static str, NextAction)>,
    secondary: Option<(&'static str, &'static str, NextAction)>,
}

#[derive(Clone, Copy)]
enum NextAction {
    Terminal,
    Flow,
    EditCandidate,
    LookCloser,
    LargeTerminal,
    Rerun,
}

fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn suggestion(model: &AppModel, shown: &ShownRun<'_>, cx: &App) -> Suggestion {
    let ShownRun { tile, run } = shown;
    let away = model.pipelines_v4.selected_pipeline_id() != Some(tile.id.as_str())
        || model.pipelines_v4.active_tab != PipelinesTab::Canvas;
    let look = away.then_some((
        "panel-look-closer",
        "See it on the canvas",
        NextAction::LookCloser,
    ));
    let Some(run) = run else {
        return Suggestion {
            text: match &model.inspected_branch {
                Some(branch) => {
                    format!("This is the version of {branch}, to look at. Nothing runs from it.")
                }
                None => "This pipeline has not run yet.".into(),
            },
            action: None,
            secondary: look,
        };
    };
    let name = |id: &str| {
        tile.file
            .as_ref()
            .and_then(|file| file.agents.iter().find(|agent| agent.id.as_str() == id))
            .map_or_else(
                || super::blocks::readable_id(id),
                |agent| agent_title(agent).0,
            )
    };
    let in_state = |wanted: TileUrgency| -> Vec<String> {
        tile.file
            .iter()
            .flat_map(|file| &file.agents)
            .filter(|agent| {
                tile.node_runtime
                    .get(agent.id.as_str())
                    .is_some_and(|state| state.urgency == Some(wanted))
            })
            .map(|agent| agent.id.as_str().to_owned())
            .collect()
    };
    match run.urgency {
        TileUrgency::NeedsYou => {
            if tile.id == IMPLEMENTATION
                && let Some(candidate) = model.pipelines_v4.editable_candidate()
            {
                return Suggestion {
                    text: format!(
                        "{} could not pass its checks. {}",
                        super::blocks::readable_id(candidate.stage.as_db_value()),
                        if candidate.allow_retry {
                            "Edit the files yourself, or give it one more round."
                        } else {
                            "It has no rounds left: edit the files yourself."
                        }
                    ),
                    action: Some((
                        "panel-edit-approve",
                        "Edit and approve",
                        NextAction::EditCandidate,
                    )),
                    secondary: look,
                };
            }
            let waiting: Vec<String> = in_state(TileUrgency::NeedsYou)
                .iter()
                .map(|id| name(id))
                .collect();
            let step = crate::flow::next_steps(model, cx).into_iter().next();
            Suggestion {
                text: if waiting.is_empty() {
                    "This run waits for your decision.".into()
                } else {
                    format!("{} waits for your decision.", list(&waiting))
                },
                action: step.map(|_| ("panel-next-flow", "Review now", NextAction::Flow)),
                secondary: look,
            }
        }
        TileUrgency::Running => {
            let working = in_state(TileUrgency::Running);
            let next: Vec<String> = tile
                .file
                .iter()
                .flat_map(|file| &file.links)
                .filter(|link| working.iter().any(|id| id == link.from.as_str()))
                .filter(|link| !working.iter().any(|id| id == link.to.as_str()))
                .map(|link| name(link.to.as_str()))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let working: Vec<String> = working.iter().map(|id| name(id)).collect();
            Suggestion {
                text: match (working.is_empty(), next.is_empty()) {
                    (true, _) => "This run needs nothing from you now.".into(),
                    (false, true) => {
                        format!("This run needs nothing from you. {} is the last step.", list(&working))
                    }
                    (false, false) => format!(
                        "This run needs nothing from you. After {}, it is {}'s turn.",
                        list(&working),
                        list(&next)
                    ),
                },
                action: Some(("panel-open-terminal", "Open terminal", NextAction::Terminal)),
                secondary: look.or(Some((
                    "panel-large-terminal",
                    "Larger terminal",
                    NextAction::LargeTerminal,
                ))),
            }
        }
        TileUrgency::Failed => Suggestion {
            text: "The run stopped with a failure. Read the end of the terminal before you run it again."
                .into(),
            action: Some(("panel-open-terminal", "Open terminal", NextAction::Terminal)),
            secondary: (tile.id != IMPLEMENTATION)
                .then_some(("panel-rerun", "Run again", NextAction::Rerun))
                .or(look),
        },
        TileUrgency::WaitingQuota => Suggestion {
            text: "The account reached its limit. The run goes on by itself when the quota is back."
                .into(),
            action: None,
            secondary: look,
        },
        TileUrgency::Done => Suggestion {
            text: "It is done. The result and the changes stay in the history.".into(),
            action: (tile.id != IMPLEMENTATION)
                .then_some(("panel-rerun", "Run again", NextAction::Rerun)),
            secondary: look,
        },
        TileUrgency::Idle => Suggestion {
            text: "This run was cancelled.".into(),
            action: None,
            secondary: look,
        },
    }
}

fn next_step(model: &AppModel, shown: &ShownRun<'_>, cx: &mut Context<AppModel>) -> AnyElement {
    let suggestion = suggestion(model, shown, cx);
    let tile = shown.tile.id.clone();
    let run = shown.run.map(|run| run.execution_id.clone());
    let button = |(id, text, action): (&'static str, &'static str, NextAction),
                  variant: ButtonVariant,
                  cx: &mut Context<AppModel>| {
        let (tile, run) = (tile.clone(), run.clone());
        small_btn(
            id,
            text,
            variant,
            true,
            cx,
            move |model, window, cx| match action {
                NextAction::Terminal => model.show_run_terminal(&tile, window, cx),
                NextAction::Flow => {
                    if let Some(step) = crate::flow::next_steps(model, cx).into_iter().next() {
                        model.run_next_step(step.target, window, cx);
                    }
                }
                NextAction::EditCandidate => {
                    model.select_view(AppView::Agents, cx);
                    model.open_pipeline_in_v4(tile.clone(), run.clone(), cx);
                    model.open_staged_edit_approve_v4(cx);
                }
                NextAction::LookCloser => {
                    model.select_view(AppView::Agents, cx);
                    model.open_pipeline_in_v4(tile.clone(), run.clone(), cx);
                }
                NextAction::LargeTerminal => {
                    model.show_run_terminal(&tile, window, cx);
                    let body = AppModel::shell_body_height(window);
                    model.enlarge_agent_dock(body, cx);
                }
                NextAction::Rerun => {
                    if let Some(run) = &run {
                        model.rerun_pipeline(run, cx);
                    }
                }
            },
        )
    };
    section(
        "Next step",
        Some("The one thing worth doing now for this run."),
    )
    .debug_selector(|| "rail-next-step".into())
    .child(
        div()
            .p(px(10.0))
            .rounded(px(theme::RADIUS_CARD))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface_raised())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(18.0))
                    .text_color(theme::text())
                    .child(suggestion.text),
            )
            .when(
                suggestion.action.is_some() || suggestion.secondary.is_some(),
                |card| {
                    card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(
                                suggestion
                                    .action
                                    .map(|action| button(action, ButtonVariant::Primary, cx)),
                            )
                            .children(
                                suggestion
                                    .secondary
                                    .map(|action| button(action, ButtonVariant::Ghost, cx)),
                            ),
                    )
                },
            ),
    )
    .into_any_element()
}

/// The `Execution` tab of the shown run.
pub(crate) fn execution(
    model: &AppModel,
    shown: &ShownRun<'_>,
    after: Vec<AnyElement>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let tile = shown.tile;
    let links: Vec<(&'static str, String, String, String)> = model
        .pipelines_v4
        .inter_arrows
        .iter()
        .filter_map(|link| {
            let (other, sign) = if link.from_pipeline_id == tile.id {
                (&link.to_pipeline_id, "→")
            } else if link.to_pipeline_id == tile.id {
                (&link.from_pipeline_id, "←")
            } else {
                return None;
            };
            let sign = if link.bidirectional { "⇄" } else { sign };
            let title = model
                .pipelines_v4
                .tile(other)
                .map_or_else(|| other.clone(), |tile| tile.title.clone());
            Some((sign, other.clone(), title, link.label.clone()))
        })
        .collect();
    let has_links = !links.is_empty();
    let files: Vec<String> = shown
        .run
        .map(|run| run.files_held.clone())
        .unwrap_or_default();

    let row = |selector: String| {
        div()
            .id(SharedString::from(selector.clone()))
            .child(crate::steady::mark(selector.clone()))
            .debug_selector(move || selector.clone())
            .tab_index(0)
            .mx(px(-6.0))
            .px(px(6.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .row_corners()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.5))
            .cursor_pointer()
            .hover(|style| style.bg(theme::hover_bg()))
            .focus_visible(|style| style.bg(theme::accent_soft()))
    };

    let page = format!(
        "run:{}:{:?}",
        tile.id,
        shown.run.map(|run| &run.execution_id)
    );
    let content = div()
        .id("context-rail-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(next_step(model, shown, cx))
        .child(
            section(
                "Linked pipelines",
                Some("One pipeline starts another, or asks it something and waits. The arrows on the canvas show the same links."),
            )
            .gap(px(3.0))
            .children(links.into_iter().map(|(sign, id, title, label)| {
                let open = id.clone();
                row(format!("panel-link:{id}"))
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.select_view(AppView::Agents, cx);
                        model.open_pipeline_in_v4(open.clone(), None, cx);
                    }))
                    .child(
                        div()
                            .w(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme::accent())
                            .child(sign),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme::text())
                            .child(title),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(format!("· {label}")),
                    )
            }))
            .when(!has_links, |section| {
                section.child(quiet("None: this pipeline works on its own."))
            }),
        )
        .child(
            section(
                "Files this run holds",
                Some("While a run holds a file, another one that needs it waits."),
            )
            .gap(px(4.0))
            .children(files.iter().take(6).map(|path| {
                div()
                    .truncate()
                    .font_family(theme::code_font())
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(path.clone())
            }))
            .when(files.len() > 6, |section| {
                section.child(quiet(format!("and {} more", files.len() - 6)))
            })
            .when(files.is_empty(), |section| section.child(quiet("None."))),
        )
        .child(
            section(
                "Agents",
                Some("Click an agent to open its tab; the ones you opened before stay as small tabs."),
            )
            .gap(px(3.0))
            .children(tile.file.iter().flat_map(|file| &file.agents).map(|agent| {
                let id = agent.id.as_str().to_owned();
                let (name, role) = agent_title(agent);
                let run = tile.node_runtime.get(&id);
                let urgency = run.and_then(|run| run.urgency).unwrap_or(TileUrgency::Idle);
                let state = run
                    .map(|run| run.status_label.clone())
                    .filter(|label| !label.is_empty() && urgency != TileUrgency::Idle)
                    .unwrap_or_else(|| {
                        if tile.has_run() { "waits" } else { "no run" }.into()
                    });
                let (pipeline, open) = (tile.id.clone(), id.clone());
                row(format!("panel-agent:{id}"))
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.open_v4_agent_inspector(
                            pipeline.clone(),
                            open.clone(),
                            Some(window),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(8.0))
                            .rounded(px(3.0))
                            .bg(role_color(&id)),
                    )
                    .child(div().flex_shrink_0().text_color(theme::text()).child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .children(role),
                    )
                    .child(model_chip(&model_label(agent)))
                    .when(tile.has_run(), |row| row.child(state_chip(state, urgency)))
            }))
            .when(
                tile.file.as_ref().is_none_or(|file| file.agents.is_empty()),
                |section| section.child(quiet("No agent yet.")),
            ),
        )
        .children(after);
    crate::steady::steady("run-panel-steady", page, content).into_any_element()
}

/// The jumps from an agent's tab (`N186`): the same three the block offers.
pub(crate) fn agent_jumps(pipeline: &str, agent: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let jump = |id: &'static str,
                glyph: Icon,
                text: &'static str,
                tip: &'static str,
                view: Option<AppView>,
                cx: &mut Context<AppModel>| {
        let (pipeline, agent) = (pipeline.to_owned(), agent.to_owned());
        small_btn(
            id,
            text,
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, window, cx| model.jump_from_block(&pipeline, &agent, view, window, cx),
        )
        .tooltip(text_tooltip(tip))
        .child(icon(glyph, px(12.0), theme::text_muted()))
        .flex_row_reverse()
    };
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .child(jump(
            "agent-jump-logs",
            Icon::ScrollText,
            "Logs",
            "This agent's run in Logs",
            Some(AppView::Logs),
            cx,
        ))
        .child(jump(
            "agent-jump-terminal",
            Icon::Terminal,
            "Terminal",
            "This agent's terminal",
            None,
            cx,
        ))
        .child(jump(
            "agent-jump-observatory",
            Icon::Vault,
            "Observatory",
            "What it read in the Observatory",
            Some(AppView::Vault),
            cx,
        ))
        .into_any_element()
}
