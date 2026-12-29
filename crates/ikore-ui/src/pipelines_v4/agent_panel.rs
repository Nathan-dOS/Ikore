//! One agent in the right panel (`N161`, `N174`, `4B` §4.1): who it is and what it may do, what it
//! receives, its instructions and the developer's personal skills.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use ikore_contracts::pipeline_file::{AgentBlockV1, AgentCheckpointV1, PathScopeV1};
use ikore_core::pipeline_files::NodeEditStart;
use ikore_core::terminals::{
    CliBackend, PermissionCapability, PermissionGuarantee, adapter_permission_guarantee,
};

use super::blocks::{agent_title, model_label, readable_id, state_ink};
use super::run_panel::{agent_jumps, section, state_chip};
use super::{
    AgentInputSourceView, AgentInstructionsEditor, GridTileKind, IMPLEMENTATION, PersonalSkill,
    PipelineTileEntry, PipelinesZoom, TileUrgency, agent_input_sources,
    check_instructions_utf8_limits,
};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, switch, text_tooltip};

/// Models offered before the list says how many more there are.
const MODELS_SHOWN: usize = 8;

/// The tab of the agent in front, or a hint when none is open.
pub(crate) fn agent_tab(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let page = div()
        .id("work-agent-inspector")
        .debug_selector(|| "work-agent-inspector".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col();
    let Some(open) = model.work_panel.active_agent() else {
        return page
            .child(hint("Click a block of a pipeline to see its agent here."))
            .into_any_element();
    };
    let found = open
        .key
        .strip_prefix("v4:")
        .and_then(|key| key.rsplit_once(':'))
        .and_then(|(pipeline, agent)| {
            let tile = model.pipelines_v4.tile(pipeline)?;
            let block = tile
                .file
                .as_ref()?
                .agents
                .iter()
                .find(|block| block.id.as_str() == agent)?;
            Some((tile, block))
        });
    let Some((tile, block)) = found else {
        return page
            .child(
                section("Agent", None)
                    .child(field("Name", text(open.label.clone())))
                    .child(field("Role", text(open.role.clone())))
                    .child(field("Model", text(open.model.clone())))
                    .child(field("Now", text(open.status.clone()))),
            )
            .when(!open.summary.is_empty(), |page| {
                page.child(hint(open.summary.clone()))
            })
            .into_any_element();
    };
    let editor = model
        .pipelines_v4
        .instructions_editor
        .as_ref()
        .filter(|editor| editor.pipeline_id == tile.id && editor.agent_id == block.id.as_str());
    let editable = tile.is_editable() && model.inspected_branch.is_none();
    let shown = format!("agent:{}:{}", tile.id, block.id.as_str());
    let content = page
        .child(identity(model, tile, block, editor, editable, cx))
        .child(section("Go to", None).child(agent_jumps(&tile.id, block.id.as_str(), cx)))
        .children(now(tile, block))
        .child(permissions(tile, block, editable, cx))
        .children(receives(
            tile.file
                .as_ref()
                .map(|file| agent_input_sources(file, block.id.as_str()))
                .unwrap_or_default(),
        ))
        .child(match editor {
            Some(editor) if editable => instructions(model, tile, editor, cx),
            _ => method(tile, block, model.inspected_branch.is_some()),
        })
        // The Companion button floats over the end of the panel.
        .child(div().flex_shrink_0().h(px(56.0)));
    crate::steady::steady("agent-panel-steady", shown, content).into_any_element()
}

fn hint(text: impl Into<SharedString>) -> AnyElement {
    div()
        .px(px(14.0))
        .py(px(12.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

fn text(text: impl Into<SharedString>) -> AnyElement {
    div()
        .min_w_0()
        .text_color(theme::text())
        .child(text.into())
        .into_any_element()
}

fn field(label: &'static str, value: AnyElement) -> gpui::Div {
    div()
        .flex()
        .gap(px(8.0))
        .text_size(px(12.5))
        .child(
            div()
                .flex_shrink_0()
                .w(px(76.0))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn scope_text(scope: &PathScopeV1, none: &str) -> String {
    let parts: Vec<String> = scope
        .folders
        .iter()
        .cloned()
        .chain(
            scope
                .extensions
                .iter()
                .map(|extension| format!("*.{extension}")),
        )
        .collect();
    if parts.is_empty() {
        none.to_owned()
    } else {
        parts.join(", ")
    }
}

fn identity(
    model: &AppModel,
    tile: &PipelineTileEntry,
    block: &AgentBlockV1,
    editor: Option<&AgentInstructionsEditor>,
    editable: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (name, role) = agent_title(block);
    let step = &block.agent;
    let runs_as = match (step.transport, step.backend.as_deref()) {
        (ikore_contracts::custom_pipeline::StepTransport::Cli, Some(backend)) => {
            format!("{} CLI", readable_id(backend))
        }
        (ikore_contracts::custom_pipeline::StepTransport::Cli, None) => "Default CLI".to_owned(),
        (ikore_contracts::custom_pipeline::StepTransport::Api, _) => "API".to_owned(),
    };
    let note = if tile.fixed {
        Some("Part of the app. Its models are in Settings, and the rest cannot be changed here.")
    } else if tile.kind == GridTileKind::DefaultPipeline && !tile.is_default_copy {
        Some("Default pipeline: the first change makes a copy that is yours.")
    } else {
        None
    };
    let mut block_section = section("Agent", None);
    if let Some(note) = note {
        block_section = block_section.child(
            div()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface_raised())
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(note),
        );
    }
    let renamed = editor.filter(|_| editable).map(|editor| {
        let typed = editor.name_input.read(cx).value().trim().to_owned();
        (
            editor.name_input.clone(),
            !typed.is_empty() && typed != name,
        )
    });
    block_section = match renamed {
        Some((input, changed)) => block_section.child(
            field("Name", input.into_any_element())
                .items_center()
                .when(changed, |row| {
                    row.child(small_btn(
                        "work-agent-rename",
                        "Rename",
                        ButtonVariant::Primary,
                        true,
                        cx,
                        |model, _, cx| model.rename_agent_in_panel(cx),
                    ))
                }),
        ),
        None => block_section.child(field("Name", text(name))),
    };
    block_section
        .child(field(
            "Role",
            text(role.unwrap_or_else(|| readable_id(block.id.as_str()))),
        ))
        .child(field("Pipeline", text(tile.title.clone())))
        .child(model_field(model, tile, block, editor, editable, cx))
        .child(field("Runs as", text(runs_as)))
        .into_any_element()
}

/// The model, and the list to choose another from while it is open.
fn model_field(
    model: &AppModel,
    tile: &PipelineTileEntry,
    block: &AgentBlockV1,
    editor: Option<&AgentInstructionsEditor>,
    editable: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let current = model_label(block);
    let open = editor.is_some_and(|editor| editor.model_list_open);
    let is_cli = block.agent.transport == ikore_contracts::custom_pipeline::StepTransport::Cli;
    let row = field(
        "Model",
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(theme::code_font())
                    .text_size(px(12.0))
                    .text_color(theme::text())
                    .child(current),
            )
            .when(editable && editor.is_some() && is_cli, |row| {
                row.child(small_btn(
                    "work-agent-model",
                    if open { "Close" } else { "Change" },
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| model.toggle_agent_model_list(cx),
                ))
            })
            .into_any_element(),
    )
    .items_center();
    if !open || !editable {
        return row.into_any_element();
    }
    let models = model.models_for_agent(block, cx);
    let more = models.len().saturating_sub(MODELS_SHOWN);
    let list = div()
        .debug_selector(|| "work-agent-models".into())
        .p(px(4.0))
        .rounded(px(8.0))
        .control_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .when(models.is_empty(), |list| {
            list.child(hint("Reading the models this CLI offers…"))
        })
        .children(
            models
                .into_iter()
                .take(MODELS_SHOWN)
                .map(|(backend, name)| {
                    let selected = block.agent.backend.as_deref() == Some(backend.as_str())
                        && block.agent.model.as_deref() == Some(name.as_str());
                    let choice = (tile.id.clone(), block.id.as_str().to_owned());
                    let chosen = (backend.clone(), name.clone());
                    div()
                        .id(SharedString::from(format!(
                            "work-agent-model:{backend}:{name}"
                        )))
                        .tab_index(0)
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .control_corners()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .hover(|row| row.bg(theme::surface_hover()))
                        .focus_row(theme::accent_soft())
                        .on_click(cx.listener(move |model, _, _, cx| {
                            let (backend, name) = chosen.clone();
                            model.change_agent_in_file(&choice.0, &choice.1, cx, |agent| {
                                agent.agent.backend = Some(backend);
                                agent.agent.model = Some(name);
                                agent.agent.model_profile = None;
                            });
                            model.toggle_agent_model_list(cx);
                        }))
                        .child(div().min_w_0().truncate().child(name))
                        .child(if selected {
                            icon(Icon::Check, px(12.0), theme::success()).into_any_element()
                        } else {
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(backend)
                                .into_any_element()
                        })
                }),
        )
        .when(more > 0, |list| {
            list.child(hint(format!(
                "{more} more in the Settings of the project's models."
            )))
        });
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(row)
        .child(list)
        .into_any_element()
}

/// How the agent goes in the run on screen.
fn now(tile: &PipelineTileEntry, block: &AgentBlockV1) -> Option<AnyElement> {
    let run = tile.node_runtime.get(block.id.as_str())?;
    let urgency = run.urgency.unwrap_or(TileUrgency::Idle);
    if run.status_label.is_empty() && run.summary.is_empty() {
        return None;
    }
    let round = super::loop_round_chip(run.loop_round, run.loop_max);
    let label = if run.status_label.is_empty() {
        "waits its turn".to_owned()
    } else {
        run.status_label.clone()
    };
    Some(
        section("Now", None)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(state_chip(label, urgency))
                    .when_some(round, |row, round| {
                        row.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(state_ink(TileUrgency::Running).0)
                                .child(round),
                        )
                    }),
            )
            .when(!run.summary.is_empty(), |now| {
                now.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme::text())
                        .child(run.summary.clone()),
                )
            })
            .into_any_element(),
    )
}

/// What the agent may do, and whether the app itself holds it to that (`N53`).
fn permissions(
    tile: &PipelineTileEntry,
    block: &AgentBlockV1,
    editable: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let permissions = &block.permissions;
    let backend = block.agent.backend.as_deref().and_then(CliBackend::parse);
    let mark = |capability: PermissionCapability| {
        let backend = backend?;
        Some(adapter_permission_guarantee(backend, capability) == PermissionGuarantee::Enforced)
    };
    let commands = match permissions.run_commands.len() {
        0 => "none".to_owned(),
        1 => permissions.run_commands[0].executable.clone(),
        many => format!("{many} commands"),
    };
    let asks = permissions
        .consult_agents
        .iter()
        .map(|agent| readable_id(agent.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let sky = permissions.sky.as_ref().map_or("no", |grant| {
        if grant.search_types.is_empty() && !grant.read_star {
            "no"
        } else {
            "yes"
        }
    });
    let said = |label: &'static str, value: String, held: Option<bool>| {
        permission_row(label, held).child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme::text_muted())
                .child(value),
        )
    };
    let flag = |id: &'static str,
                label: &'static str,
                on: bool,
                held: Option<bool>,
                set: fn(&mut AgentBlockV1, bool)| {
        let target = (tile.id.clone(), block.id.as_str().to_owned());
        permission_row(label, held)
            .id(id)
            .debug_selector(move || id.into())
            .when(editable, |row| {
                row.tab_index(0)
                    .cursor_pointer()
                    .focus_row(theme::accent_soft())
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.change_agent_in_file(&target.0, &target.1, cx, |agent| {
                            set(agent, !on);
                        });
                    }))
            })
            .child(switch(on, editable))
    };
    let ask_developer = flag(
        "work-agent-ask-developer",
        "Ask you while it works",
        permissions.ask_developer,
        None,
        |agent, on| agent.permissions.ask_developer = on,
    );
    let internet = flag(
        "work-agent-internet",
        "Use the internet",
        permissions.internet,
        mark(PermissionCapability::Internet),
        |agent, on| agent.permissions.internet = on,
    );
    let subagents = flag(
        "work-agent-subagents",
        "Start subagents of its CLI",
        block.allow_cli_subagents,
        mark(PermissionCapability::ForbidSubagents),
        |agent, on| agent.allow_cli_subagents = on,
    );
    let checkpoint = flag(
        "work-agent-checkpoint",
        "Wait for your review at the end",
        block.checkpoint.is_some(),
        None,
        |agent, on| agent.checkpoint = on.then(AgentCheckpointV1::default),
    );
    section(
        "Permissions",
        Some("G: the app holds the agent to it. P: it is only asked for in the prompt."),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .child(said(
                "Read files",
                scope_text(&permissions.read_files, "whole project"),
                mark(PermissionCapability::ReadFiles),
            ))
            .child(said(
                "Write files",
                scope_text(&permissions.write_files, "none"),
                mark(PermissionCapability::WriteFiles),
            ))
            .child(said(
                "Run commands",
                commands,
                mark(PermissionCapability::RunCommands),
            ))
            .child(said("Search the Sky", sky.to_owned(), None))
            .when(!asks.is_empty(), |list| {
                list.child(said("Ask other agents", asks, None))
            })
            .child(ask_developer)
            .child(internet)
            .child(subagents)
            .child(checkpoint),
    )
    .into_any_element()
}

fn permission_row(label: &'static str, held: Option<bool>) -> gpui::Div {
    div()
        .min_h(px(30.0))
        .when(!crate::appearance::profiles::active().is_v4(), |row| {
            row.py(px(2.0))
        })
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .child(
            div()
                .flex_1()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_color(theme::text())
                .child(label),
        )
        .when_some(held, |row, held| {
            let (letter, ink) = if held {
                ("G", theme::success())
            } else {
                ("P", theme::warning())
            };
            row.child(
                div()
                    .flex_shrink_0()
                    .size(px(16.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme::mix(ink, theme::border(), 0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::words(ink))
                    .child(letter),
            )
        })
}

/// What arrives with each run, and what is kept from the agent (`N71`).
fn receives(sources: Vec<AgentInputSourceView>) -> Option<AnyElement> {
    if sources.is_empty() {
        return None;
    }
    Some(
        section(
            "Receives in each run",
            Some("What a run is about arrives here. The instructions below stay the same."),
        )
        .debug_selector(|| "work-agent-incoming-inputs".into())
        .children(sources.into_iter().enumerate().map(|(index, source)| {
            div()
                .id(("work-agent-input", index))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .tooltip(text_tooltip(source.note))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::code_font())
                        .text_size(px(12.0))
                        .text_color(if source.visible {
                            theme::text()
                        } else {
                            theme::text_subtle()
                        })
                        .child(source.artifact_name),
                )
                .child(div().flex_shrink_0().text_color(theme::text_muted()).child(
                    if source.visible {
                        format!("from {}", source.source_label)
                    } else {
                        "hidden from it".to_owned()
                    },
                ))
        }))
        .into_any_element(),
    )
}

/// The instructions of an agent that cannot be edited here.
fn method(tile: &PipelineTileEntry, block: &AgentBlockV1, on_other_branch: bool) -> AnyElement {
    let title = if tile.fixed {
        "What it does"
    } else {
        "Instructions"
    };
    section(title, None)
        .child(
            div()
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(block.instructions.clone()),
        )
        .when(on_other_branch && !tile.fixed, |method| {
            method.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child("Read-only: this is the version of another branch."),
            )
        })
        .into_any_element()
}

fn note(text: impl Into<SharedString>, ink: gpui::Rgba) -> gpui::Div {
    div()
        .min_w_0()
        .text_size(px(12.0))
        .text_color(theme::words(ink))
        .child(text.into())
}

/// The instructions editor, its actions and the two drawers of the personal skills.
fn instructions(
    model: &AppModel,
    tile: &PipelineTileEntry,
    editor: &AgentInstructionsEditor,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let draft = editor.input.read(cx).value().to_string();
    let dirty = draft != editor.original_text;
    let size = match &editor.cached_size_check {
        Some((text, size)) if *text == draft => size.clone(),
        _ => check_instructions_utf8_limits(&draft, tile.file.as_ref(), &editor.agent_id),
    };
    let too_long = size.error.is_some();
    let near_limit = size.instructions_bytes * 10 >= size.max_instructions_bytes * 8
        || size.full_yaml_bytes * 10 >= size.max_yaml_bytes * 8;
    let skills = model.pipelines_v4.skills_chest.skills.len();
    let mut body = section(
        "Instructions",
        Some("How this step always works. What each run is about arrives with the run, so keep it out of here."),
    )
    .debug_selector(|| "work-agent-instructions-section".into())
    .children(live_edit(model, tile, editor, cx))
    .child(
        div()
            .debug_selector(|| "work-agent-instructions-input".into())
            .child(editor.input.clone()),
    )
    .when(near_limit, |body| {
        body.child(note(
            format!(
                "{} of {} KB used, {} of {} KB in the whole file",
                size.instructions_bytes.div_ceil(1024),
                size.max_instructions_bytes / 1024,
                size.full_yaml_bytes.div_ceil(1024),
                size.max_yaml_bytes / 1024
            ),
            if too_long {
                theme::danger()
            } else {
                theme::text_subtle()
            },
        ))
    })
    .when_some(size.error, |body, error| {
        body.child(
            note(error, theme::danger())
                .debug_selector(|| "work-agent-instructions-limit-err".into()),
        )
    })
    .when_some(editor.feedback.clone(), |body, (text, failed)| {
        body.child(
            note(
                text,
                if failed {
                    theme::danger()
                } else {
                    theme::success()
                },
            )
            .debug_selector(|| "work-agent-instructions-feedback".into()),
        )
    })
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(small_btn(
                "work-agent-instructions-save",
                "Save",
                ButtonVariant::Primary,
                dirty && !too_long,
                cx,
                |model, _, cx| {
                    let _ = model.save_v4_agent_instructions(false, cx);
                },
            ))
            .child(small_btn(
                "work-agent-instructions-cancel",
                "Cancel",
                ButtonVariant::Secondary,
                dirty,
                cx,
                |model, _, cx| model.cancel_instructions_v4(cx),
            ))
            .when(!editor.undo_stack.is_empty(), |row| {
                row.child(small_btn(
                    "work-agent-instructions-undo",
                    "Undo",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        let _ = model.undo_instructions_v4(cx);
                    },
                ))
            }),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(small_btn(
                "work-agent-skills-toggle",
                match skills {
                    0 => "Skills".to_owned(),
                    count => format!("Skills · {count}"),
                },
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| {
                    if let Some(editor) = model.pipelines_v4.instructions_editor.as_mut() {
                        editor.skills_drawer_open = !editor.skills_drawer_open;
                        editor.save_skill_open = false;
                    }
                    cx.notify();
                },
            ))
            .child(small_btn(
                "work-agent-save-skill-toggle",
                "Save as skill",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| {
                    if let Some(editor) = model.pipelines_v4.instructions_editor.as_mut() {
                        editor.save_skill_open = !editor.save_skill_open;
                        editor.skills_drawer_open = false;
                    }
                    cx.notify();
                },
            ))
            .child(info_tip(
                "work-agent-skills",
                "Your skills are pieces of text you keep on this computer. Inserting one copies it, and it never reaches the project by itself.",
            )),
    );
    if editor.save_skill_open {
        body = body.child(save_skill(editor, cx));
    }
    if editor.skills_drawer_open {
        body = body.child(skills_drawer(model, editor, cx));
    }
    if tile.id == IMPLEMENTATION && model.pipelines_v4.editable_candidate().is_some() {
        body = body.child(div().pt(px(4.0)).flex().child(small_btn(
            "work-agent-edit-approve",
            "Edit and approve its files",
            ButtonVariant::Primary,
            true,
            cx,
            |model, _, cx| model.open_staged_edit_approve_v4(cx),
        )));
    }
    if tile.is_default_copy && model.inspected_branch.is_none() {
        let id = tile.id.clone();
        body = body.child(div().flex().child(small_btn(
            "work-agent-restore-default",
            "Restore the default pipeline",
            ButtonVariant::Ghost,
            true,
            cx,
            move |model, _, cx| model.ask_to_restore_default(&id, cx),
        )));
    }
    body.into_any_element()
}

/// Whether a save also reaches the run on screen (`N8`, `N9`). A run is only held while the
/// developer asks for it.
fn live_edit(
    model: &AppModel,
    tile: &PipelineTileEntry,
    editor: &AgentInstructionsEditor,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let (text, ink) = match &editor.live_edit_scope {
        Some(NodeEditStart::ThisExecution) => (
            "This run waits for you and uses what you save.",
            theme::accent(),
        ),
        Some(NodeEditStart::OnlyOnRerun { running: true }) => (
            "The agent already works, so the change counts from the next run.",
            theme::warning(),
        ),
        Some(NodeEditStart::OnlyOnRerun { running: false }) => (
            "The agent already finished, so the change counts from the next run.",
            theme::text_muted(),
        ),
        Some(NodeEditStart::Refused { .. }) => {
            ("This run cannot take changes any more.", theme::danger())
        }
        None => {
            let running = matches!(
                &model.pipelines_v4.zoom,
                PipelinesZoom::InsidePipeline { pipeline_id, execution_id: Some(run) }
                    if *pipeline_id == tile.id
                        && tile.executions.iter().any(|shown| {
                            shown.execution_id == *run
                                && matches!(
                                    shown.urgency,
                                    TileUrgency::Running
                                        | TileUrgency::NeedsYou
                                        | TileUrgency::WaitingQuota
                                )
                        })
            );
            return (running && model.pipelines_core().is_some()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(note("Saving changes the next runs.", theme::text_muted()).flex_1())
                    .child(small_btn(
                        "work-agent-begin-live-edit",
                        "Change this run too",
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| model.begin_live_node_edit_v4(cx),
                    ))
                    .into_any_element()
            });
        }
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(note(text, ink).flex_1())
            .when(editor.live_edit_execution_id.is_some(), |row| {
                row.child(small_btn(
                    "work-agent-cancel-live-edit",
                    "Let it go on",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| model.cancel_live_node_edit_v4(cx),
                ))
            })
            .into_any_element(),
    )
}

fn drawer(id: &'static str) -> gpui::Div {
    div()
        .debug_selector(move || id.into())
        .p(px(10.0))
        .rounded(px(8.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap(px(8.0))
}

fn save_skill(editor: &AgentInstructionsEditor, cx: &mut Context<AppModel>) -> AnyElement {
    let what = if editor.input.read(cx).has_selection() {
        "Keeps the text you selected, on this computer only."
    } else {
        "Keeps all of these instructions, on this computer only."
    };
    drawer("work-agent-save-skill-box")
        .child(note(what, theme::text_muted()))
        .child(editor.skill_name_input.clone())
        .child(div().flex().child(small_btn(
            "work-agent-save-skill-confirm",
            "Save skill",
            ButtonVariant::Primary,
            true,
            cx,
            |model, _, cx| {
                let _ = model.save_skill_from_instructions_v4(cx);
            },
        )))
        .into_any_element()
}

fn skills_drawer(
    model: &AppModel,
    editor: &AgentInstructionsEditor,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let query = editor.skill_search_input.read(cx).value().to_string();
    let chest = &model.pipelines_v4.skills_chest;
    let found: Vec<PersonalSkill> = chest.search(&query).into_iter().cloned().collect();
    let empty = match (chest.skills.is_empty(), found.is_empty()) {
        (true, _) => Some("No skill yet. Select a piece of the instructions and save it as one."),
        (false, true) => Some("No skill matches the search."),
        _ => None,
    };
    drawer("work-agent-skills-drawer")
        .when(chest.skills.len() > 3, |drawer| {
            drawer.child(editor.skill_search_input.clone())
        })
        .children(empty.map(|empty| note(empty, theme::text_muted())))
        .children(
            found
                .into_iter()
                .map(|skill| skill_card(editor, skill, cx))
                .collect::<Vec<_>>(),
        )
        .into_any_element()
}

fn skill_card(
    editor: &AgentInstructionsEditor,
    skill: PersonalSkill,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let editing = editor.editing_skill_id.as_deref() == Some(skill.id.as_str());
    let deleting = editor.confirm_delete_skill_id.as_deref() == Some(skill.id.as_str());
    let selector = format!("skills-chest-row:{}", skill.id);
    let id = skill.id.clone();
    let card = div()
        .debug_selector(move || selector.clone())
        .p(px(9.0))
        .rounded(px(7.0))
        .card_corners()
        .border_1()
        .border_color(if deleting {
            theme::danger()
        } else {
            theme::border()
        })
        .frame()
        .bg(theme::surface())
        .flex()
        .flex_col()
        .gap(px(6.0));
    if editing {
        return card
            .child(editor.edit_skill_name_input.clone())
            .child(editor.editing_skill_body.clone())
            .child(div().flex().child(small_btn(
                format!("skill-edit:{id}"),
                "Done",
                ButtonVariant::Primary,
                true,
                cx,
                move |model, _, cx| model.finish_skill_edit(&id, cx),
            )))
            .into_any_element();
    }
    let card = card
        .child(
            div()
                .truncate()
                .text_size(px(12.5))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(skill.name.clone()),
        )
        .child(
            div()
                .line_clamp(2)
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(skill.body.split_whitespace().collect::<Vec<_>>().join(" ")),
        );
    if deleting {
        return card
            .child(note(
                "Delete this skill? Text already inserted stays.",
                theme::danger(),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(small_btn(
                        format!("skill-del-cancel:{id}"),
                        "Keep",
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| model.ask_to_delete_skill(None, cx),
                    ))
                    .child(small_btn(
                        format!("skill-del-confirm:{id}"),
                        "Delete",
                        ButtonVariant::Danger,
                        true,
                        cx,
                        move |model, _, cx| {
                            let _ = model.delete_skill_v4(&id, cx);
                            model.ask_to_delete_skill(None, cx);
                        },
                    )),
            )
            .into_any_element();
    }
    let (insert, remove) = (id.clone(), id.clone());
    card.child(
        div()
            .flex()
            .gap(px(4.0))
            .child(small_btn(
                format!("skill-insert:{id}"),
                if editor.input.read(cx).has_selection() {
                    "Replace selection"
                } else {
                    "Insert"
                },
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| {
                    let _ = model.insert_skill_into_instructions_v4(&insert, cx);
                },
            ))
            .child(small_btn(
                format!("skill-edit:{id}"),
                "Edit",
                ButtonVariant::Ghost,
                true,
                cx,
                move |model, _, cx| model.start_skill_edit(&skill, cx),
            ))
            .child(small_btn(
                format!("skill-delete:{id}"),
                "Delete",
                ButtonVariant::Ghost,
                true,
                cx,
                move |model, _, cx| model.ask_to_delete_skill(Some(remove.clone()), cx),
            )),
    )
    .into_any_element()
}

impl AppModel {
    /// Changes one agent and writes its pipeline.
    pub(crate) fn change_agent_in_file(
        &mut self,
        pipeline_id: &str,
        agent_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut AgentBlockV1),
    ) {
        let Some(mut file) = self
            .pipelines_v4
            .tile(pipeline_id)
            .filter(|tile| tile.is_editable())
            .and_then(|tile| tile.file.clone())
        else {
            return;
        };
        let Some(agent) = file
            .agents
            .iter_mut()
            .find(|agent| agent.id.as_str() == agent_id)
        else {
            return;
        };
        change(agent);
        if self.save_pipeline_file(pipeline_id, file, cx) {
            self.recompute_v4_preflight(cx);
        }
    }

    pub(crate) fn rename_agent_in_panel(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.pipelines_v4.instructions_editor.as_ref() else {
            return;
        };
        let name = editor.name_input.read(cx).value().trim().to_owned();
        let (pipeline, agent) = (editor.pipeline_id.clone(), editor.agent_id.clone());
        if name.is_empty() {
            return;
        }
        self.change_agent_in_file(&pipeline, &agent, cx, |agent| {
            agent.display_name = Some(name.clone());
        });
        self.work_panel.rename_active_agent(name);
        cx.notify();
    }

    pub(crate) fn toggle_agent_model_list(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() else {
            return;
        };
        editor.model_list_open = !editor.model_list_open;
        let (pipeline, agent) = (editor.pipeline_id.clone(), editor.agent_id.clone());
        let backend = self
            .pipelines_v4
            .tile(&pipeline)
            .and_then(|tile| tile.file.as_ref())
            .and_then(|file| file.agents.iter().find(|a| a.id.as_str() == agent))
            .and_then(|agent| CliBackend::parse(agent.agent.backend.as_deref()?));
        if let Some(backend) = backend
            && self.pipelines_core().is_some()
            && self.pipelines_v4.allowed_models.is_empty()
            && !self.agents.read(cx).model_catalogs.contains_key(&backend)
        {
            self.load_cli_model_catalog(backend, false, cx);
        }
        cx.notify();
    }

    /// The models the project allows (`N38`); without a list, the ones the agent's CLI offers.
    fn models_for_agent(&self, agent: &AgentBlockV1, cx: &gpui::App) -> Vec<(String, String)> {
        if !self.pipelines_v4.allowed_models.is_empty() {
            return self.pipelines_v4.allowed_models.clone();
        }
        let current = agent
            .agent
            .backend
            .clone()
            .zip(agent.agent.model.clone())
            .into_iter();
        let Some(backend) = agent.agent.backend.as_deref().and_then(CliBackend::parse) else {
            return current.collect();
        };
        let offered = self
            .agents
            .read(cx)
            .model_catalogs
            .get(&backend)
            .map(|catalog| {
                catalog
                    .models
                    .iter()
                    .filter_map(|model| model.model_id.clone())
                    .map(|model| (backend.as_str().to_owned(), model))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut models: Vec<(String, String)> = current.collect();
        models.extend(offered);
        models.dedup();
        models
    }

    fn start_skill_edit(&mut self, skill: &PersonalSkill, cx: &mut Context<Self>) {
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
            editor.editing_skill_id = Some(skill.id.clone());
            editor.confirm_delete_skill_id = None;
            editor.edit_skill_name_input.update(cx, |input, cx| {
                input.set_value(skill.name.clone(), cx);
            });
            editor.editing_skill_body.update(cx, |input, cx| {
                input.set_value(skill.body.clone(), cx);
            });
        }
        cx.notify();
    }

    fn finish_skill_edit(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() else {
            return;
        };
        editor.editing_skill_id = None;
        let name = editor.edit_skill_name_input.read(cx).value().to_string();
        let body = editor.editing_skill_body.read(cx).value().to_string();
        let _ = self.rename_skill_v4(id, name, cx);
        let _ = self.edit_skill_body_v4(id, body, cx);
        cx.notify();
    }

    fn ask_to_delete_skill(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
            editor.confirm_delete_skill_id = id;
        }
        cx.notify();
    }
}
