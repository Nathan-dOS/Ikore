// A UI consome temporariamente os DTOs de erro por valor do contrato compartilhado.
#![allow(clippy::result_large_err)]

mod agent_console;
mod agent_dock;
mod agent_dock_view;
mod agents;
mod agents_canvas;
mod agents_view;
mod animated_icon;
mod app_model;
mod appearance;
mod assets;
mod attestation_view;
mod canvas;
mod canvas_authoring_ui;
#[cfg(test)]
mod canvas_integration_tests;
mod canvas_view;
mod chat;
mod chat_questions;
mod chat_sessions;
mod chat_view;
mod checkpoint_review;
mod choices;
mod cli_connections;
mod coded_text;
mod command_palette;
mod companion_demo;
mod companion_dock;
mod companion_dock_view;
mod companion_flight;
mod companion_forge;
mod companion_hub;
mod companion_list;
mod companion_models;
mod companion_panel;
mod companion_reading;
mod component_tree;
mod composition_ui;
mod context_rail;
mod convergence_view;
mod errors;
mod fading_title;
mod failure_checkpoint;
mod file_tree;
mod flow;
mod forge;
mod forge_v4;
#[cfg(test)]
mod forge_v4_core_tests;
#[cfg(test)]
mod forge_v4_tests;
mod forge_view;
mod git_settings_ui;
mod hitl;
mod home_v4;
#[cfg(test)]
mod home_v4_core_tests;
#[cfg(test)]
mod home_v4_tests;
mod host_dialog;
pub use host_dialog::open_history_reader;
mod icons;
mod layers_view;
#[cfg(test)]
mod layout_tests;
mod learning_view;
mod lifecycle;
mod live_icon;
mod logs;
mod logs_v4;
#[cfg(test)]
mod logs_v4_tests;
mod mcp_settings;
mod motion;
mod native_editor;
mod needs_you;
#[cfg(test)]
mod needs_you_core_tests;
mod notes_v4;
mod notifications;
mod observatory_v4;
#[cfg(test)]
mod observatory_v4_tests;
mod performance;
mod performance_agent_dock;
mod performance_agents_canvas;
mod performance_appearance;
mod performance_companion;
mod performance_forge;
mod performance_home;
mod performance_logs;
mod performance_notes;
mod performance_observatory;
mod performance_pipelines_v4;
mod performance_pulsations;
mod performance_rail;
mod performance_review;
mod performance_shell;
mod performance_workspace;
mod pipeline_status;
mod pipelines_v4;
#[cfg(test)]
mod pipelines_v4_core_tests;
#[cfg(test)]
mod pipelines_v4_focus_tests;
#[cfg(test)]
mod pipelines_v4_tests;
mod projects_sidebar;
mod pulsations;
mod pulsations_v4;
#[cfg(test)]
mod pulsations_v4_tests;
mod pulsations_view;
mod quota_bar;
mod quota_ring;
#[cfg(test)]
mod rail_tests;
mod resolution;
mod resolution_view;
mod review_brief_view;
mod review_view;
mod run_changes;
mod scope_request_view;
mod screen_focus;
mod select_menu;
mod selectable_message;
mod session;
mod settings;
mod settings_appearance;
#[cfg(test)]
mod settings_appearance_tests;
mod settings_host;
mod settings_modal;
mod settings_models;
mod settings_pages;
mod settings_search;
mod settings_ui;
mod settings_view;
mod sheet;
mod shell;
mod shell_commands;
#[cfg(test)]
mod shell_v4_tests;
mod sizing;
mod sky;
mod sky_view;
mod split_pane;
mod steady;
#[cfg(test)]
mod test_support;
mod text_input;
mod theme;
pub mod time;
mod title_bar;
mod usage;
mod vault;
mod vault_view;
mod views;
mod visual_qa;
mod voice_ui;
mod widgets;
mod work_panel;
mod workspace;
mod workspace_v4;
#[cfg(test)]
mod workspace_v4_tests;
mod workspace_view;

pub use app_model::{AppModel, AppTab, AppView};
pub use assets::{HvcAssets, IkoreAssets};
pub use native_editor::NativeEditor;
pub use shell::open_main_window;

/// Waits for a choice of appearance that was being saved when the app closed.
pub fn finish_saving_appearance() {
    // A little more than SQLite waits for another writer.
    let limit = std::time::Duration::from_secs(6);
    if !appearance::service::finish_saving(limit) {
        eprintln!("The appearance was still being saved when the app closed.");
    }
}
