//! Feature 28 Sublayer 4B UI unit & GPUI integration tests (`Subcamada-4B` §6, `02-4B.md` §6).
//!
//! Covers:
//! - Unified `Pipelines` overview grid (`N303`, `R2`, `R3`, `N182`, `N184`, `N172`)
//! - 2-level zoom flight & `Esc` zoom-out + breadcrumb sub-item (`N175`, `N304`)
//! - 3-level agent blocks + accumulable right-panel tabs (`N161`, `N174`)
//! - Multiline `Instructions` editor acceptance (UTF-8, Cancel, byte limit without truncation,
//!   default copy + Restore, `WouldReformat` `F28-Q56`)
//! - Personal Skills Chest acceptance (clean profile, save selection/full, search, insert/replace,
//!   Undo, edit/rename/delete without touching inserted copy)
//! - Simultaneous `Terminals` tab & bottom dock pipeline filtering (`N164`)
//! - Per-owner `Resources` tab (zero grand total `N119`, `ResourceView` drop `I39`, safe cancel `UF7`)
//! - `F28-Q58` staged candidate `Edit and approve` flow (0 model calls)
//! - `ADR-039` 4B scale fixture (`15 pipelines / 120 blocks`).

use std::time::Instant;

use gpui::{VisualTestContext, px, size};
use ikore_contracts::validation::MAX_TEXT_BYTES;
use ikore_core::terminals::TerminalRunStatus;

use crate::agent_console::follow::Priority;
use crate::agents::AgentIdentifier;
use crate::app_model::{AppModel, AppView};
use crate::pipelines_v4::{PipelinesTab, PipelinesZoom, TileUrgency, WouldReformatPrompt};
use crate::work_panel::WorkPanelTab;

fn test_window(cx: &mut gpui::TestAppContext) -> (gpui::Entity<AppModel>, &mut VisualTestContext) {
    let (entity, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
    visual.simulate_resize(size(px(1440.0), px(900.0)));
    (entity, visual)
}

#[gpui::test]
fn overview_renders_n303_tiles_architecture_drawing_and_zooms_cleanly(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            crate::visual_qa::seed_offline_shell_fixture(m, cx);
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
        });
    });
    visual.run_until_parked();

    // Overview grid, architecture drawing tile, and legend render cleanly.
    assert!(visual.debug_bounds("agents-panel").is_some());
    assert!(visual.debug_bounds("pipelines-v4-overview").is_some());
    assert!(
        visual
            .debug_bounds("pipeline-tile:implementation")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("pipeline-tile:drawing:architecture")
            .is_some()
    );
    assert!(visual.debug_bounds("pipelines-v4-legend").is_some());

    // Open Architecture Drawing -> native drawing canvas opens inside Pipelines (`N184`).
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.open_pipeline_in_v4("drawing:architecture".into(), None, 1200.0, cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("pipelines-v4-drawing").is_some());

    // Esc zooms out to Overview (`N175`), NOT out of Pipelines.
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            assert!(m.handle_shell_escape(window, cx));
            assert_eq!(m.active_view(), AppView::Agents);
            assert_eq!(m.pipelines_v4.zoom, PipelinesZoom::Overview);
        });
    });
}

#[gpui::test]
fn zoom_into_pipeline_opens_accumulable_agent_tabs_and_updates_breadcrumb(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            crate::visual_qa::seed_offline_shell_fixture(m, cx);
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.open_pipeline_in_v4("implementation".into(), Some("exec-43".into()), 1200.0, cx);
            m.pipelines_v4.flight = None;
            m.open_v4_agent_inspector("implementation".into(), "coder".into(), Some(window), cx);
            m.open_v4_agent_inspector("implementation".into(), "tests".into(), Some(window), cx);
        });
    });
    visual.run_until_parked();

    assert!(visual.debug_bounds("pipelines-v4-inside").is_some());
    assert!(
        visual
            .debug_bounds("pipeline-node:implementation:coder")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("pipeline-node:implementation:tests")
            .is_some()
    );
    assert!(visual.debug_bounds("topline-sub-item").is_some());
    assert!(
        visual
            .debug_bounds("work-agent-instructions-section")
            .is_some()
    );
    assert!(visual.debug_bounds("work-agent-incoming-inputs").is_some());

    // Both clicked agents accumulated as separate tabs in the right work panel (`N174`).
    visual.update(|_, cx| {
        let m = model.read(cx);
        assert_eq!(m.work_panel.tab, WorkPanelTab::Agent);
        assert!(
            m.work_panel
                .agent_tabs
                .iter()
                .any(|t| t.key == "v4:implementation:coder")
        );
        assert!(
            m.work_panel
                .agent_tabs
                .iter()
                .any(|t| t.key == "v4:implementation:tests")
        );
    });
}

#[gpui::test]
fn instructions_editor_acceptance_utf8_cancel_limit_default_restore_and_q56(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.open_pipeline_in_v4("implementation".into(), None, 1200.0, cx);
            m.open_v4_agent_inspector("implementation".into(), "coder".into(), Some(window), cx);
        });
    });

    // 1. Multiline UTF-8 with multi-byte accents & Markdown saves cleanly & marks default copy.
    let utf8_markdown = "## Technical guide (caf\u{00E9} / na\u{00EF}ve / revis\u{00E3}o)\nKeep public contracts intact.\n- Preserve minimal diff.\n";
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            let input = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .clone();
            input.update(cx, |inp, cx| inp.set_value(utf8_markdown, cx));
            assert!(m.save_v4_agent_instructions(false, cx));
            let tile = m.pipelines_v4.tile("implementation").unwrap();
            assert!(
                tile.is_default_copy,
                "editing default must mark project copy"
            );
            let saved = tile
                .file
                .as_ref()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.id.as_str() == "coder")
                .unwrap()
                .instructions
                .clone();
            assert_eq!(saved, utf8_markdown);
        });
    });

    // 2. Cancel reverts unsaved changes without touching saved instructions.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            let input = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .clone();
            input.update(cx, |inp, cx| inp.set_value("Temporary unsaved text", cx));
            m.cancel_instructions_v4(cx);
            assert_eq!(input.read(cx).value(), utf8_markdown);
        });
    });

    // 3. Exceeding MAX_TEXT_BYTES explains excess and NEVER truncates the draft (`4B` §4.1).
    let oversized = "\u{00E9}".repeat((MAX_TEXT_BYTES / 2) + 20);
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            let input = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .clone();
            input.update(cx, |inp, cx| inp.set_value(oversized.clone(), cx));
            assert!(!m.save_v4_agent_instructions(false, cx));
            assert_eq!(
                input.read(cx).value(),
                oversized,
                "draft must NEVER be truncated when over UTF-8 byte ceiling"
            );
            let fb = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .feedback
                .as_ref()
                .unwrap();
            assert!(fb.1 && fb.0.contains("not truncated"));
        });
    });

    // 4. Restore default reverts copy back to the intact built-in default (`4B` §4.1).
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.restore_default_pipeline_v4("implementation", cx);
            let tile = m.pipelines_v4.tile("implementation").unwrap();
            assert!(!tile.is_default_copy);
            let restored = tile
                .file
                .as_ref()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.id.as_str() == "coder")
                .unwrap()
                .instructions
                .clone();
            assert_ne!(restored, utf8_markdown);
            assert!(restored.contains("Implement the approved plan"));
        });
    });

    // 5. `F28-Q56` WouldReformat preview renders and Cancel preserves original untouched.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.pipelines_v4.would_reformat = Some(WouldReformatPrompt {
                pipeline_id: "implementation".into(),
                original_yaml: "# hand comment\nschemaVersion: 1\n".into(),
                reformatted_yaml: "schemaVersion: 1\nname: Implementation\n".into(),
                reason: "File contains custom formatting.".into(),
                pending_generic: None,
            });
            cx.notify();
        });
    });
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("pipelines-would-reformat-banner")
            .is_some()
    );
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.cancel_would_reformat_v4(cx);
            assert!(m.pipelines_v4.would_reformat.is_none());
        });
    });
}

#[gpui::test]
fn skills_chest_acceptance_clean_profile_selection_insert_replace_undo_and_independence(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            // Clean profile: `include_sample_skills = false` -> empty chest.
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            assert!(m.pipelines_v4.skills_chest.skills.is_empty());
            m.select_view(AppView::Agents, cx);
            m.open_pipeline_in_v4("implementation".into(), None, 1200.0, cx);
            m.open_v4_agent_inspector("implementation".into(), "coder".into(), Some(window), cx);
        });
    });

    // 1. Select part of Instructions and save selection as a personal skill.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            let (input, skill_name) = {
                let ed = m.pipelines_v4.instructions_editor.as_ref().unwrap();
                (ed.input.clone(), ed.skill_name_input.clone())
            };
            input.update(cx, |inp, cx| {
                inp.set_value("Prefix. CHECK_SECURITY_INVARIANTS. Suffix.", cx);
                inp.set_selection_utf8(8..33, cx);
            });
            skill_name.update(cx, |inp, cx| inp.set_value("Security guard", cx));
            m.save_skill_from_instructions_v4(cx).unwrap();
            assert_eq!(m.pipelines_v4.skills_chest.skills.len(), 1);
            assert_eq!(
                m.pipelines_v4.skills_chest.skills[0].body,
                "CHECK_SECURITY_INVARIANTS"
            );
        });
    });

    // 2. Switch to another agent (`reviewer`), search skill, insert & replace selection, then Undo.
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.open_v4_agent_inspector("implementation".into(), "reviewer".into(), Some(window), cx);
            let skill_id = m.pipelines_v4.skills_chest.search("security")[0].id.clone();
            let input = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .clone();
            input.update(cx, |inp, cx| {
                inp.set_value("Review TODO_PLACEHOLDER carefully.", cx);
                inp.set_selection_utf8(7..23, cx);
            });
            assert!(m.insert_skill_into_instructions_v4(&skill_id, cx));
            assert_eq!(
                input.read(cx).value(),
                "Review CHECK_SECURITY_INVARIANTS carefully."
            );

            // Undo reverts replacement cleanly.
            assert!(m.undo_instructions_v4(cx));
            assert_eq!(input.read(cx).value(), "Review TODO_PLACEHOLDER carefully.");

            // Insert again and save to reviewer block.
            input.update(cx, |inp, cx| inp.set_selection_utf8(7..23, cx));
            assert!(m.insert_skill_into_instructions_v4(&skill_id, cx));
            assert!(m.save_v4_agent_instructions(false, cx));

            // 3. Rename, edit body, and delete skill from chest -> inserted copy stays untouched!
            assert!(m.rename_skill_v4(&skill_id, "Renamed guard".into(), cx));
            assert!(m.edit_skill_body_v4(&skill_id, "COMPLETELY_DIFFERENT".into(), cx));
            assert!(m.delete_skill_v4(&skill_id, cx));
            assert!(m.pipelines_v4.skills_chest.skills.is_empty());

            let reviewer_instructions = m
                .pipelines_v4
                .tile("implementation")
                .unwrap()
                .file
                .as_ref()
                .unwrap()
                .agents
                .iter()
                .find(|a| a.id.as_str() == "reviewer")
                .unwrap()
                .instructions
                .clone();
            assert_eq!(
                reviewer_instructions,
                "Review CHECK_SECURITY_INVARIANTS carefully."
            );
        });
    });
}

#[gpui::test]
fn terminals_tab_and_bottom_dock_pipeline_filtering_n164(cx: &mut gpui::TestAppContext) {
    let (model, visual) = test_window(cx);
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.select_pipelines_tab(PipelinesTab::Terminals, cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("pipelines-terminals-tab").is_some());
    assert!(visual.debug_bounds("terminal-tile:run-42-fixer").is_some());
    assert!(visual.debug_bounds("terminal-tile:run-43-coder").is_some());

    // Filter by urgency (`Failed`) -> only failed tile matches.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.pipelines_v4.terminals_filter = Some(TileUrgency::Failed);
            cx.notify();
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("terminal-tile:run-41-audit").is_some());

    // Switch back to Canvas, zoom into `implementation`, and open bottom dock with 2 pipelines ->
    // dock filters strictly to `implementation` (`N164`).
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.select_pipelines_tab(PipelinesTab::Canvas, cx);
            m.open_pipeline_in_v4("implementation".into(), Some("exec-43".into()), 1200.0, cx);
            m.pipelines_v4.flight = None;
            let impl_agent = AgentIdentifier::PipelineStep {
                pipeline_id: "implementation".into(),
                step_id: "coder".into(),
            };
            let other_agent = AgentIdentifier::PipelineStep {
                pipeline_id: "bugfix".into(),
                step_id: "fixer".into(),
            };
            let now = Instant::now();
            m.agent_dock.note_run(
                impl_agent.clone(),
                "run-impl-coder",
                TerminalRunStatus::Running,
                Priority::Pipeline,
                now,
            );
            m.agent_dock.note_run(
                other_agent,
                "run-bugfix-fixer",
                TerminalRunStatus::Running,
                Priority::Pipeline,
                now,
            );
            m.agent_dock.mode = Some(crate::agent_dock::DockMode::Expanded);
            m.pin_agent_dock(impl_agent, cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("agent-dock-pipeline-filter").is_some());
    assert!(visual.debug_bounds("agent-dock-all-terminals").is_some());
    assert!(
        visual
            .debug_bounds("agent-dock-tab:pipeline:implementation/coder")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("agent-dock-tab:pipeline:bugfix/fixer")
            .is_none(),
        "dock must show only agents of the selected pipeline (`N164`)"
    );
}

#[gpui::test]
fn resources_tab_per_owner_safe_confirm_and_view_guard_drop_i39_uf7(cx: &mut gpui::TestAppContext) {
    let (model, visual) = test_window(cx);
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.select_pipelines_tab(PipelinesTab::Resources, cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("pipelines-resources-tab").is_some());
    assert!(
        visual
            .debug_bounds("resource-owner:exec-42:fixer")
            .is_some()
    );
    assert!(visual.debug_bounds("resource-owner:owner:app").is_some());
    assert!(visual.debug_bounds("resource-owner:owner:ollama").is_some());

    // Request cancel -> safe confirmation banner (`UF7`), then confirm -> stops owner cleanly.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.request_resource_action_confirm(
                "exec-42:fixer".into(),
                "Bugfix #42 · Fixer".into(),
                Some("exec-42".into()),
                None,
                None,
                crate::pipelines_v4::ResourceConfirmKind::CancelRun,
                cx,
            );
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("resources-confirm-banner").is_some());
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.confirm_resource_action(cx);
            assert!(
                !m.pipelines_v4
                    .resource_snapshot
                    .as_ref()
                    .unwrap()
                    .light
                    .owners
                    .iter()
                    .any(|o| o.owner_id == "exec-42:fixer")
            );
            // Leaving Resources tab drops `ResourceView` subscriber immediately (`I39`).
            m.select_pipelines_tab(PipelinesTab::Canvas, cx);
            assert!(m.pipelines_v4.resource_view_guard.is_none());
        });
    });
}

#[gpui::test]
fn q58_staged_edit_approve_and_scale_fixture_15_pipelines_120_blocks(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.open_pipeline_in_v4("implementation".into(), Some("exec-43".into()), 1200.0, cx);
            m.pipelines_v4.flight = None;
            m.open_staged_edit_approve_v4(cx);
        });
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("pipelines-q58-editor").is_some());

    // Failing check refuses approval and keeps edits; fixing passes with 0 model calls.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            assert!(!m.submit_staged_edit_approve_v4(cx));
            assert!(m.pipelines_v4.staged_edit_approve.is_some());
            let ed = m
                .pipelines_v4
                .staged_edit_approve
                .as_ref()
                .unwrap()
                .editor
                .clone();
            ed.update(cx, |inp, cx| {
                inp.set_value(
                    "pub fn refresh_token(exp_secs: u64) -> bool {\n    exp_secs >= 60\n}\n",
                    cx,
                );
            });
            assert!(m.submit_staged_edit_approve_v4(cx));
            assert!(m.pipelines_v4.staged_edit_approve.is_none());
        });
    });

    // Verify ADR-039 4B scale fixture builds 15 pipelines × 8 blocks = 120 blocks cleanly.
    visual.update(|_, cx| {
        model.update(cx, |m, cx| {
            assert_eq!(crate::performance_pipelines_v4::apply(m, 0, cx), 3);
            assert_eq!(m.pipelines_v4.tiles.len(), 15);
            let total_blocks: usize = m
                .pipelines_v4
                .tiles
                .iter()
                .filter_map(|t| t.file.as_ref())
                .map(|f| f.agents.len())
                .sum();
            assert_eq!(total_blocks, 120);
            assert_eq!(crate::performance_pipelines_v4::apply(m, 25, cx), 3);
            assert!(matches!(
                m.pipelines_v4.zoom,
                PipelinesZoom::InsidePipeline { .. }
            ));
            assert_eq!(crate::performance_pipelines_v4::apply(m, 75, cx), 3);
            assert_eq!(m.pipelines_v4.zoom, PipelinesZoom::Overview);
        });
    });
}

#[gpui::test]
fn adversarial_remediation_draft_preservation_visibility_and_new_pipeline(
    cx: &mut gpui::TestAppContext,
) {
    let (model, visual) = test_window(cx);
    visual.update(|window, cx| {
        model.update(cx, |m, cx| {
            m.seed_pipelines_v4_prototype_fixture(false, cx);
            m.select_view(AppView::Agents, cx);
            m.open_pipeline_in_v4("implementation".into(), None, 1200.0, cx);
            m.pipelines_v4.flight = None;

            // H4: Non-delivery, non-hidden agent (`coder`) still sees pipeline input as visible (`N3`, `N71`),
            // while `hiddenFrom` agent (`docs`) sees it as hidden.
            let file = m
                .pipelines_v4
                .tile("implementation")
                .unwrap()
                .file
                .as_ref()
                .unwrap();
            let coder_inputs = crate::pipelines_v4::agent_input_sources(file, "coder");
            assert!(
                coder_inputs
                    .iter()
                    .any(|s| s.source_label == "Pipeline input" && s.visible),
                "non-hidden downstream agent must see Pipeline input as visible"
            );
            let docs_inputs = crate::pipelines_v4::agent_input_sources(file, "docs");
            assert!(
                docs_inputs
                    .iter()
                    .any(|s| s.source_label == "Pipeline input" && !s.visible),
                "hiddenFrom agent must mark Pipeline input as hidden"
            );

            // M2: Unsaved draft in `coder` survives switching to `tests` and back via accumulated tabs.
            m.open_v4_agent_inspector("implementation".into(), "coder".into(), Some(window), cx);
            let coder_input = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .clone();
            coder_input.update(cx, |inp, cx| {
                inp.set_value("Unsaved coder draft across tab switch", cx);
            });
            m.open_v4_agent_inspector("implementation".into(), "tests".into(), Some(window), cx);
            m.focus_work_panel_agent_tab("v4:implementation:coder", window, cx);
            let restored_draft = m
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .to_string();
            assert_eq!(restored_draft, "Unsaved coder draft across tab switch");

            // M3: Empty skill body edits are rejected.
            let sk = m
                .pipelines_v4
                .skills_chest
                .save_skill("Guard".into(), "Keep scope small.".into())
                .unwrap();
            assert!(!m.edit_skill_body_v4(&sk.id, "   \n  ".into(), cx));

            // M5: + Pipeline creates a valid custom pipeline and zooms straight into it.
            let before = m.pipelines_v4.tiles.len();
            m.create_new_v4_pipeline(cx);
            assert_eq!(m.pipelines_v4.tiles.len(), before + 1);
            assert_eq!(
                m.pipelines_v4.selected_pipeline_id(),
                Some("custom-pipeline-1")
            );
        });
    });
}
