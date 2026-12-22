//! `ADR-039` 4B scale benchmark scenario (`pipelines-v4-scale`):
//! Exercises the unified `Pipelines` screen with 15 pipelines / ~120 agent blocks,
//! `N303`/`R146` icon thumbnails, inter-pipeline overlay arrows, and animated zoom flights
//! completely offline with zero network/model traffic.

use std::collections::HashMap;
use std::time::Instant;

use gpui::Context;
use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{AgentBlockV1, AgentLinkV1, AgentPermissionsV1, LinkKind};
use ikore_core::pipeline_files::registry::{DefinitionState, DefinitionStorage};

use crate::app_model::{AppModel, AppView};
use crate::pipelines_v4::{
    GridTileKind, InterPipelineArrow, NodeRuntimeView, PipelineTileEntry, PipelinesLocalLayout,
    PipelinesTab, TileUrgency, build_simple_pipeline_file,
};

fn build_scale_tiles() -> (
    Vec<PipelineTileEntry>,
    Vec<InterPipelineArrow>,
    PipelinesLocalLayout,
) {
    let mut tiles = Vec::with_capacity(15);
    let mut arrows = Vec::new();
    let mut layout = PipelinesLocalLayout::default();

    for p in 0..15 {
        let pid = format!("bench-pipeline-{p:02}");
        let mut agents = Vec::with_capacity(8);
        let mut links = Vec::with_capacity(7);
        let mut rt = HashMap::new();
        for a in 0..8 {
            let aid = format!("step-{a}");
            layout.set_node_pos(
                &pid,
                &aid,
                [40.0 + (a % 4) as f32 * 240.0, 60.0 + (a / 4) as f32 * 180.0],
            );
            agents.push(AgentBlockV1 {
                id: AgentId::try_from(aid.clone()).expect("valid benchmark agent id"),
                display_name: Some(format!("Agent {a}")),
                instructions: format!("Benchmark instructions for {pid}/{aid}."),
                agent: StepAgent {
                    transport: StepTransport::Cli,
                    backend: Some("codex".into()),
                    model: Some("gpt-5.4".into()),
                    model_profile: None,
                    thinking_level: "medium".into(),
                    api_route_id: None,
                },
                permissions: AgentPermissionsV1::default(),
                limits: Default::default(),
                loop_config: None,
                fallback: Default::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: (a == 3 || a == 7).then(Default::default),
                calls: Vec::new(),
            });
            if a > 0 {
                links.push(AgentLinkV1 {
                    from: AgentId::try_from(format!("step-{}", a - 1))
                        .expect("valid benchmark agent id"),
                    to: AgentId::try_from(aid.clone()).expect("valid benchmark agent id"),
                    kind: LinkKind::Forward,
                    artifact: Some("artifact".into()),
                });
            }
            rt.insert(
                aid,
                NodeRuntimeView {
                    status_label: if a == 2 { "running" } else { "ready" }.into(),
                    urgency: Some(if a == 2 {
                        TileUrgency::Running
                    } else {
                        TileUrgency::Done
                    }),
                    summary: "Benchmark runtime summary.".into(),
                    ..Default::default()
                },
            );
        }
        let file = build_simple_pipeline_file(
            &format!("Pipeline {p:02}"),
            agents,
            links,
            Vec::new(),
            vec![AgentId::try_from("step-0".to_string()).expect("valid benchmark agent id")],
            Vec::new(),
        );
        tiles.push(PipelineTileEntry {
            id: pid.clone(),
            title: format!("Pipeline {p:02}"),
            kind: if p < 4 {
                GridTileKind::DefaultPipeline
            } else {
                GridTileKind::UserPipeline
            },
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: format!("sha-{p}"),
            urgency: match p % 4 {
                0 => TileUrgency::NeedsYou,
                1 => TileUrgency::Running,
                2 => TileUrgency::Done,
                _ => TileUrgency::Idle,
            },
            header_badge: format!("run #{p}"),
            changed_on_branch: p % 3 == 0,
            is_default_copy: false,
            file: Some(file),
            problems: Vec::new(),
            node_runtime: rt,
            executions: Vec::new(),
            drawing_preview: Vec::new(),
        });
        if p > 0 && p % 3 == 0 {
            arrows.push(InterPipelineArrow {
                from_pipeline_id: format!("bench-pipeline-{:02}", p - 1),
                to_pipeline_id: pid,
                label: "handoff".into(),
                bidirectional: false,
            });
        }
    }

    (tiles, arrows, layout)
}

/// Seeds 15 pipelines × 8 agents (= 120 agent blocks) on frame 0 and exercises
/// overview updates + animated zoom flights every 25 frames (3 updates/frame).
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let (tiles, arrows, layout) = build_scale_tiles();
        model.pipelines_v4.tiles = tiles;
        model.pipelines_v4.inter_arrows = arrows;
        model.pipelines_v4.layout = layout;
        model.pipelines_v4.active_tab = PipelinesTab::Canvas;
        model.projects_sidebar.open = true;
        model.set_context_rail_collapsed(false, cx);
        model.select_view(AppView::Agents, cx);
    }

    let mut updated = 0usize;
    for offset in 0..3 {
        let idx = ((frame as usize) + offset) % model.pipelines_v4.tiles.len().max(1);
        if let Some(tile) = model.pipelines_v4.tiles.get_mut(idx) {
            tile.header_badge = format!("running · f{frame}");
            updated += 1;
        }
    }

    // Exercise 620ms zoom-in and 560ms zoom-out flights smoothly across frames (`N175`).
    if frame == 25 {
        model.pipelines_v4.zoom_into_pipeline(
            "bench-pipeline-01".into(),
            None,
            1200.0,
            Instant::now(),
        );
    } else if frame == 75 {
        model
            .pipelines_v4
            .zoom_out_to_overview(1200.0, Instant::now());
    } else if frame == 105 {
        model.pipelines_v4.zoom_into_pipeline(
            "bench-pipeline-04".into(),
            None,
            1200.0,
            Instant::now(),
        );
    }

    updated
}
