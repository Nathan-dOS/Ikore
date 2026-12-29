//! The demonstration of the Workspace: the files, agents and runs of the approved prototype
//! (`Prototipo-v4-Workspace.html`), answered without a database, Git or an agent.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ikore_core::sky_survey::{NoteRecord, SkySurvey, SurveyNote, SurveyStar};
use ikore_core::sky_ui::SkyStarState;
use ikore_core::workspace_reading::{
    AgentTouch, AgentsInFiles, BranchFiles, Change, FileCommit, FileHolder, GitStanding,
    LineWriter, NoteProblem, ProjectEntry, ProjectFile, SaveRefusal,
};

use super::backend::{ReadingBackend, Reply, Saved, TextHit};
use super::{ExtraRoot, FileKey, Listing, Root};

pub(crate) const PROJECT: &str = "ikore-demo";
pub(crate) const ROOT: &str = "C:/offline-fixture/ikore";
/// Files the large volume adds (`ADR-039`, 12,000 and more).
pub(crate) const MANY_FILES: usize = 12_000;

const MINUTE: i64 = 60_000;

/// What Ferro still has to write in `lanes.rs`.
pub(crate) const FERRO_LINES: [&str; 14] = [
    "",
    "/// Draws the replay cursor: a thin line with the time label on top.",
    "pub fn draw_replay_cursor(window: &mut Window, bounds: Bounds<Pixels>, x: f32, label: &str) {",
    "    let top = bounds.origin.y;",
    "    let bottom = bounds.origin.y + bounds.size.height;",
    "    let at = bounds.origin.x + px(x);",
    "    let mut path = PathBuilder::stroke(px(1.0));",
    "    path.move_to(point(at, top));",
    "    path.line_to(point(at, bottom));",
    "    if let Ok(path) = path.build() {",
    "        window.paint_path(path, theme::replay_cursor());",
    "    }",
    "    window.paint_text(label, chip.center(), theme::text());",
    "}",
];

pub(crate) const LANES: &str = "crates/ikore-ui/src/pulsations/lanes.rs";
pub(crate) const CAMERA: &str = "crates/ikore-ui/src/canvas/camera.rs";
pub(crate) const ZOOM_NOTE: &str = "observatory/components/canvas-zoom.md";

const LANES_HEAD: &str = "//! Lanes of the pulsations view: one row per execution, steps placed by their\n//! links and not by their start time.\n\nuse gpui::{point, px, Bounds, PathBuilder, Pixels, Window};\n\nuse crate::theme;\n\npub const LANE_HEIGHT: f32 = 28.0;\n\npub struct Lane {\n    pub execution: ExecutionId,\n    pub top: f32,\n    pub steps: Vec<PulseStep>,\n}\n\npub fn layout_lanes(executions: &[Execution]) -> Vec<Lane> {\n    let mut lanes = Vec::with_capacity(executions.len());\n    for (index, execution) in executions.iter().enumerate() {\n        lanes.push(Lane {\n            execution: execution.id,\n            top: index as f32 * LANE_HEIGHT,\n            steps: stair_steps(&execution.links),\n        });\n    }\n    lanes\n}\n\npub fn lane_at(lanes: &[Lane], y: f32) -> Option<&Lane> {\n    lanes.iter().find(|lane| y >= lane.top && y < lane.top + LANE_HEIGHT)\n}\n";

const CAMERA_RS: &str = "//! The canvas camera: where the board is and how far it is zoomed.\n//! A fly moves the camera to a far target in three beats: zoom out, slide, zoom in.\n\nuse gpui::{point, Pixels, Point};\n\nuse super::zoom::{ZoomLevel, MAX_ZOOM};\n\n/// Longest fly, in milliseconds. Longer flights felt slow in review.\npub const MAX_FLY_MS: f32 = 900.0;\n\n#[derive(Clone, Debug)]\npub struct Camera {\n    pub center: Point<f32>,\n    pub zoom: ZoomLevel,\n    fly: Option<Fly>,\n}\n\n#[derive(Clone, Debug)]\nstruct Fly {\n    from: (Point<f32>, f32),\n    to: (Point<f32>, f32),\n    elapsed_ms: f32,\n    duration_ms: f32,\n}\n\nimpl Camera {\n    pub fn new() -> Self {\n        Self { center: point(0.0, 0.0), zoom: ZoomLevel::default(), fly: None }\n    }\n\n    pub fn screen_to_world(&self, screen: Point<Pixels>) -> Point<f32> {\n        self.center + screen.map(|p| p.0 / self.zoom.0)\n    }\n\n    pub fn zoom_to(&mut self, target: Point<f32>, level: f32) {\n        let distance = (target - self.center).magnitude();\n        let duration = fly_duration(distance);\n        self.fly = Some(Fly {\n            from: (self.center, self.zoom.0),\n            to: (target, level.min(MAX_ZOOM)),\n            elapsed_ms: 0.0,\n            duration_ms: duration,\n        });\n    }\n}\n\nfn fly_duration(distance: f32) -> f32 {\n    (200.0 + distance * 0.4).min(MAX_FLY_MS)\n}\n";

const ZOOM_RS: &str = "//! Zoom of the canvas: levels, limits and the point under the cursor.\n\npub const MIN_ZOOM: f32 = 0.1;\npub const MAX_ZOOM: f32 = 4.0;\n\n#[derive(Clone, Copy, Debug)]\npub struct ZoomLevel(pub f32);\n\nimpl ZoomLevel {\n    pub fn clamp(self) -> Self {\n        ZoomLevel(self.0.clamp(MIN_ZOOM, MAX_ZOOM))\n    }\n}\n\npub fn zoom_at_cursor(camera: &mut Camera, cursor: Point<Pixels>, delta: f32) {\n    let anchor = camera.screen_to_world(cursor);\n    camera.zoom = ZoomLevel(camera.zoom.0 * delta).clamp();\n    camera.keep_under_cursor(anchor, cursor);\n}\n";

const ZOOM_TEST: &str = "use ikore_ui::canvas::camera::Camera;\nuse ikore_ui::canvas::zoom::{zoom_at_cursor, ZoomLevel, MAX_ZOOM, MIN_ZOOM};\n\n#[test]\nfn the_point_under_the_cursor_stays() {\n    let mut camera = Camera::new();\n    let cursor = point(px(120.0), px(80.0));\n    let before = camera.screen_to_world(cursor);\n    zoom_at_cursor(&mut camera, cursor, 1.5);\n    assert_eq!(camera.screen_to_world(cursor), before);\n}\n\n#[test]\nfn zoom_stays_inside_its_limits() {\n    assert_eq!(ZoomLevel(9.0).clamp().0, MAX_ZOOM);\n    assert_eq!(ZoomLevel(0.0).clamp().0, MIN_ZOOM);\n}\n";

const THEME_HEAD: &str = "//! Colors of the app, dark and light.\n\nuse gpui::{rgb, Rgba};\n\npub fn surface() -> Rgba {\n    rgb(0x0d1117)\n}\n\npub fn text() -> Rgba {\n    rgb(0xe6ebf1)\n}\n";
const THEME_NOW: &str = "//! Colors of the app, dark and light.\n\nuse gpui::{rgb, Rgba};\n\npub fn surface() -> Rgba {\n    rgb(0x0d1117)\n}\n\npub fn text() -> Rgba {\n    rgb(0xe6ebf1)\n}\n\npub fn replay_cursor() -> Rgba {\n    rgb(0x22d3ee)\n}\n";

const PV_HEAD: &str = "//! The pulsations view: lanes, replay and the trail.\n\npub fn render_lanes(state: &PulsationsState) -> impl IntoElement {\n    div().children(state.lanes.iter().map(lane_row))\n}\n";
const PV_NOW: &str = "//! The pulsations view: lanes, replay and the trail.\n\npub fn render_lanes(state: &PulsationsState) -> impl IntoElement {\n    div().children(state.lanes.iter().map(lane_row))\n}\n\npub fn render_replay(state: &PulsationsState) -> impl IntoElement {\n    canvas(|_, _, _| {}, move |bounds, _, window, _| {\n        draw_replay_cursor(window, bounds, state.cursor, &state.label);\n    })\n}\n";

const README: &str = "# Ikore\n\n> [!NOTE]\n> Ikore is a native Windows agentic environment (ADE), written in Rust with GPUI.\n\nIkore joins agents of several CLIs (Claude Code, Codex and Antigravity) in pipelines you draw on a canvas. Every execution is recorded: **Pulsations** tells the chain, **Logs** shows the technical side and the **Workspace** shows the files.\n\n![The canvas of the app](assets/screens/canvas-zoom.png)\n\n## How a feature moves\n\n```mermaid\nflowchart LR\n  I[Idea] --> F{Forge}\n  F -->|tasks| P([Pipeline])\n  P --> D[(History)]\n  P --> W[Workspace]\n```\n\n## Where to read\n\n| Part | Where |\n|---|---|\n| Canvas | [the canvas guide](docs/canvas-guide.md) |\n| Pulsations | [pulsations](docs/pulsations.md) |\n| The camera | `crates/ikore-ui/src/canvas/camera.rs` |\n\n- [x] Pipelines on a canvas\n- [x] The Sky of a repository\n- [ ] A browser of the project\n";

const GUIDE: &str = "# The canvas guide\n\n## Moving\n\nDrag the board with the middle button. The wheel zooms and keeps the point under the cursor.\n\n## Zoom levels\n\n| Level | What you see |\n|---:|---|\n| 0.1 | every pipeline |\n| 1.0 | the blocks |\n| 4.0 | one block, its words |\n\n> [!TIP]\n> A far target flies: zoom out, slide, zoom in.\n\nSee [the camera](../crates/ikore-ui/src/canvas/camera.rs).\n";

const PULSES_HEAD: &str = "# Pulsations\n\nOne lane per execution. Steps sit by their links, not by their start time.\n\n## Replay\n\nDrag the cursor to see a moment again.\n";
const PULSES_NOW: &str = "# Pulsations\n\nOne lane per execution. Steps sit by their links, not by their start time.\n\n## Replay\n\nDrag the cursor to see a moment again. The cursor shows the time on top, and the steps after it fade.\n\n## Trail\n\nEvery pulse draws as a stair, one step per link.\n";

const CARGO: &str = "[workspace]\nresolver = \"3\"\nmembers = [\n    \"crates/ikore-ui\",\n    \"crates/ikore-core\",\n    \"crates/ikore-runtime\",\n]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[profile.release]\nlto = true\ncodegen-units = 1\n";

const UI_CARGO: &str = "[package]\nname = \"ikore-ui\"\nversion.workspace = true\n\n[dependencies]\ngpui.workspace = true\nikore-core.workspace = true\n";

const TOOLCHAIN: &str =
    "[toolchain]\nchannel = \"1.98.0\"\ncomponents = [\"rustfmt\", \"clippy\"]\n";

const CI: &str = "name: CI\non:\n  pull_request:\n    branches: [main]\njobs:\n  test:\n    runs-on: windows-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: cargo nextest run --workspace\n  lint:\n    runs-on: windows-latest\n    steps:\n      - run: cargo clippy --workspace -- -D warnings\n";

const API: &str = "openapi: 3.1.0\ninfo:\n  title: GitHub REST, the part the PR pipeline uses\n  version: \"2022-11-28\"\n  description: Only the endpoints Ikore calls. The whole API is at docs.github.com.\nservers:\n  - url: https://api.github.com\npaths:\n  /repos/{owner}/{repo}/pulls:\n    post:\n      tags: [pulls]\n      summary: Open a pull request\n      operationId: pulls/create\n      parameters:\n        - name: owner\n          in: path\n          required: true\n          schema:\n            type: string\n        - name: repo\n          in: path\n          required: true\n          schema:\n            type: string\n      requestBody:\n        content:\n          application/json:\n            schema:\n              type: object\n              required: [title, head, base]\n              properties:\n                title:\n                  type: string\n                head:\n                  type: string\n                  description: The branch with the changes.\n                base:\n                  type: string\n                  description: The branch they go to.\n                draft:\n                  type: boolean\n      responses:\n        \"201\":\n          description: The pull request that opened.\n        \"422\":\n          description: The validation failed.\n  /repos/{owner}/{repo}/pulls/{number}:\n    get:\n      tags: [pulls]\n      summary: Read a pull request\n      operationId: pulls/get\n      responses:\n        \"200\":\n          description: The pull request.\n  /repos/{owner}/{repo}/commits/{ref}/check-runs:\n    get:\n      tags: [checks]\n      summary: The checks of a commit\n      operationId: checks/list-for-ref\n      responses:\n        \"200\":\n          description: The check runs.\n";

const SCHEMA: &str = "{\n  \"$schema\": \"https://json-schema.org/draft/2020-12/schema\",\n  \"title\": \"Test plan\",\n  \"type\": \"object\",\n  \"required\": [\"suite\", \"cases\"],\n  \"properties\": {\n    \"suite\": {\"type\": \"string\", \"description\": \"The name of the suite.\"},\n    \"cases\": {\n      \"type\": \"array\",\n      \"items\": {\n        \"type\": \"object\",\n        \"required\": [\"name\"],\n        \"properties\": {\n          \"name\": {\"type\": \"string\"},\n          \"level\": {\"enum\": [\"unit\", \"integration\", \"smoke\"]},\n          \"seconds\": {\"type\": \"number\", \"description\": \"Time it takes.\"}\n        }\n      }\n    }\n  }\n}\n";

const CSV: &str = "screen,scenario,p50_ms,p95_ms,p99_ms,frames,limit_ms,result\nPipelines,canvas with 40 nodes,6.1,9.8,12.4,2400,16.7,ok\nPipelines,camera fly,7.4,12.9,15.8,2400,16.7,ok\nPipelines,canvas with 300 nodes,9.6,15.1,18.3,2400,16.7,failed\nPulsations,lanes with 200 pulses,8.2,13.5,16.1,2400,16.7,ok\nPulsations,live replay,9.0,15.2,19.4,2400,16.7,failed\nPulsations,map with 60 runs,6.6,10.7,13.0,2400,16.7,ok\nLogs,tape with 5 tracks,5.2,8.1,10.3,2400,16.7,ok\nLogs,blocks with 3000 rows,6.8,11.0,14.2,2400,16.7,ok\nObservatory,sky with 1000 notes,7.9,12.2,15.0,2400,16.7,ok\nObservatory,sky with 10000 notes,11.4,18.9,24.6,2400,16.7,failed\nWorkspace,tree with 12000 files,4.1,6.3,8.0,2400,16.7,ok\nWorkspace,markdown with Mermaid,5.5,9.4,12.1,2400,16.7,ok\nHome,many runs,4.4,6.9,8.8,2400,16.7,ok\n";

const ENV: &str = "# Only on this machine. Never goes to Git.\nIKORE_LOG=info\nIKORE_DATA_DIR=%LOCALAPPDATA%\\Ikore\nANTHROPIC_API_KEY=sk-ant-demo-000000000000\nOPENAI_API_KEY=sk-demo-000000000000\nGITHUB_TOKEN=ghp_demo000000000000\nSKY_EMBEDDINGS=local\n";

/// What the notebook of the demonstration read from `frame-times.csv`: screen and P95.
const P95: [(&str, f32); 7] = [
    ("Home", 6.9),
    ("Workspace", 9.4),
    ("Logs", 11.0),
    ("Pulsations", 13.5),
    ("Observatory", 12.2),
    ("Pipelines", 15.1),
    ("Sky, 10,000 notes", 18.9),
];

fn notebook() -> String {
    let table: String = P95
        .iter()
        .map(|(screen, ms)| format!("{screen:<20}{ms:>5.1}\\n"))
        .collect();
    let chart = base64(&frame_chart());
    let words = "# Frame budget\\n\\nHow long each screen takes, from `bench/frame-times.csv`. \
                 The limit is 16.7 ms, 60 frames a second.";
    let read = "import pandas as pd\\n\\nframes = pd.read_csv('../bench/frame-times.csv')\\n\
                frames.groupby('screen')['p95_ms'].max().sort_values()";
    let drawn = "ax = frames.plot.barh(x='scenario', y='p95_ms', legend=False)\\n\
                 ax.axvline(16.7, color='red', linestyle='--')";
    format!(
        r#"{{"cells":[
{{"cell_type":"markdown","source":["{words}"]}},
{{"cell_type":"code","execution_count":1,"source":["{read}"],"outputs":[{{"data":{{"text/plain":["{table}"]}}}}]}},
{{"cell_type":"code","execution_count":2,"source":["{drawn}"],"outputs":[{{"data":{{"image/png":"{chart}"}}}}]}}
],"nbformat":4}}
"#
    )
}

/// The chart of the notebook: a bar for each screen and the limit across them.
fn frame_chart() -> Vec<u8> {
    let (w, h) = (1120u32, 330u32);
    let mut picture = image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 0]));
    let mut fill = |x: u32, y: u32, bw: u32, bh: u32, color: [u8; 4]| {
        for py in y..(y + bh).min(h) {
            for px in x..(x + bw).min(w) {
                picture.put_pixel(px, py, image::Rgba(color));
            }
        }
    };
    let across = |ms: f32| (ms / 21.0 * (w - 40) as f32) as u32;
    for (at, (_, ms)) in P95.iter().enumerate() {
        let ink = if *ms > 16.7 {
            [255, 123, 114, 220]
        } else {
            [96, 160, 232, 220]
        };
        fill(0, 10 + at as u32 * 44, across(*ms), 28, ink);
    }
    for step in 0..h / 16 {
        fill(across(16.7), step * 16, 3, 9, [255, 123, 114, 255]);
    }
    let mut bytes = Vec::new();
    let _ = picture.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    );
    bytes
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let group = [
            part[0],
            *part.get(1).unwrap_or(&0),
            *part.get(2).unwrap_or(&0),
        ];
        let bits = u32::from(group[0]) << 16 | u32::from(group[1]) << 8 | u32::from(group[2]);
        for at in 0..4 {
            out.push(if at <= part.len() {
                LETTERS[(bits >> (18 - 6 * at) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

const PREVIEW_HTML: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>Ikore · documentation preview</title>\n</head>\n<body>\n  <header>\n    <h1>Ikore</h1>\n    <nav><a href=\"#start\">Start</a> · <a href=\"#screens\">Screens</a></nav>\n  </header>\n</body>\n</html>\n";

const LOGO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"240\" height=\"240\" viewBox=\"0 0 24 24\"><rect x=\"3\" y=\"3\" width=\"18\" height=\"18\" rx=\"5\" fill=\"#22d3ee\"/><path d=\"M8 8h8M12 8v8M9 16h6\" stroke=\"#07090d\" stroke-width=\"2\" fill=\"none\"/></svg>\n";

const LOG: &str = "2026-12-03 09:14:02 INFO ikore::app started, version 0.1.0 (windows x64)\n2026-12-03 09:14:02 INFO ikore_core::history opened ikore.db (schema V79)\n2026-12-03 09:14:03 DEBUG ikore_sky::index index loaded, 1042 notes\n2026-12-03 09:14:08 INFO ikore_runtime: run started: Implementation #43 · Ferro\n2026-12-03 09:15:10 DEBUG ikore_runtime::cli claude-code session resumed (turn 3)\n2026-12-03 09:15:40 WARN ikore_runtime::quota claude account at 92%; back at 15:00\n2026-12-03 09:16:02 INFO ikore_core::exchange patch-notes.md delivered: Ferro to Lince\n2026-12-03 09:16:12 ERROR ikore_ui::frame over budget: 24.6 ms in observatory\n2026-12-03 09:16:13 INFO ikore_ui::frame degraded the Lines beyond 900 notes\n2026-12-03 09:17:48 ERROR ikore_runtime: Lince: cargo nextest exited with 100 (3 failed)\n2026-12-03 09:18:30 INFO ikore_core::links star-repair #7 started by the Commit pipeline\n2026-12-03 09:18:52 WARN ikore_sky::repair star-repair #6: the literal is not unique (attempt 2)\n2026-12-03 09:19:02 DEBUG ikore_core::git status refreshed\n";

const DRAWING: &str = "{\"schema_version\":1,\"background_mode\":\"dark\",\"show_grid\":true,\"elements\":[{\"shape\":\"rectangle\",\"x\":40,\"y\":40,\"width\":180,\"height\":62,\"label\":\"ikore-ui\\nthe screens, in GPUI\",\"stroke_color\":\"accent\"},{\"shape\":\"rectangle\",\"x\":300,\"y\":40,\"width\":180,\"height\":62,\"label\":\"ikore-core\\npipelines and history\"},{\"shape\":\"rectangle\",\"x\":560,\"y\":40,\"width\":190,\"height\":62,\"label\":\"ikore-runtime\\nCLIs and quotas\"},{\"shape\":\"ellipse\",\"x\":40,\"y\":190,\"width\":180,\"height\":62,\"label\":\"ikore.db\"},{\"shape\":\"rectangle\",\"x\":300,\"y\":190,\"width\":180,\"height\":62,\"label\":\"ikore-sky\\nObservatory and search\",\"stroke_color\":\"purple\"},{\"shape\":\"arrow\",\"x\":220,\"y\":71,\"width\":80,\"height\":0,\"label\":\"commands\"},{\"shape\":\"arrow\",\"x\":480,\"y\":71,\"width\":80,\"height\":0,\"label\":\"runs\"},{\"shape\":\"arrow\",\"x\":390,\"y\":102,\"width\":0,\"height\":88,\"label\":\"Stars\"},{\"shape\":\"arrow\",\"x\":300,\"y\":90,\"width\":-90,\"height\":110,\"label\":\"events\"},{\"shape\":\"text\",\"x\":40,\"y\":300,\"width\":420,\"height\":24,\"label\":\"The Observatory never goes into the copy the CLIs receive.\"}]}\n";

fn zoom_note() -> String {
    "---\ntype: component\nid: con_01JE0CZ3M8Q1R4T7V0X2Z5B8D1\ntitle: Canvas zoom\nregion: crates/ikore-ui/src/canvas\n---\n\n## Purpose\n\nThe canvas zoom moves the camera between the whole board and a single node. It keeps the point under the cursor fixed, and it flies to far targets.\n\n## Stars\n\n> [!star] star_01JE0PV3A6D9G2K5N8R1V4H8J9 · behavior\n> Wheel zoom keeps the point under the cursor fixed.\n> coordinates: crates/ikore-ui/src/canvas/zoom.rs::zoom_at_cursor \"let anchor = camera.screen_to_world(cursor);\"\n\n> [!star] star_01JE0CZ6C3D4E5F6G7H8J9K0M1 · invariant\n> Zoom stays between 0.1 and 4.0.\n> coordinates: crates/ikore-ui/src/canvas/zoom.rs::ZoomLevel::clamp\n> tested-by:: [[canvas-zoom-tests]]\n\n> [!star] star_01JE0QR8F1J4N7Q0T3X6A9D2G5 · flow\n> A fly to a far node zooms out, slides, and zooms in. The duration grows with the distance.\n> coordinates: crates/ikore-ui/src/canvas/camera.rs::Camera::zoom_to \"let duration = fly_duration(distance);\"\n\n> [!star] star_01JE0WX2K5M8P1S4V7Y0B3E6H9 · gotcha\n> Trackpad pinch on Windows arrives as wheel events with the control key.\n\n## Human notes\n\nThe fly felt slow past 900 ms in review.\n".to_owned()
}

fn pulses_note() -> String {
    "---\ntype: component\nid: con_01JE0D7Y2P5R8T1W4Z7C0F3H6K\ntitle: Pulsations view\nregion: crates/ikore-ui/src\n---\n\n## Purpose\n\nThe pulsations view tells each execution as a lane of steps.\n\n## Stars\n\n> [!star] star_01JE0R4T7W0Z3C6F9J2M5P8S1V · behavior\n> Lanes follow pipeline links, not start times.\n> coordinates: crates/ikore-ui/src/pulsations/lanes.rs::layout_lanes\n\n> [!star] star_01JE0S8V1Y4B7E0H3K6N9Q2T5X · behavior\n> Each pulse draws as a staircase, one step per link.\n> coordinates: crates/ikore-ui/src/pulsations/lanes.rs::lane_at\n\n> [!star] star_01JE0T2X5Z8C1F4J7M0P3S6V9Y · flow\n> The replay draws the cursor and fades the steps after it.\n> coordinates: crates/ikore-ui/src/pulsations_view.rs::render_replay\n".to_owned()
}

const HUB: &str = "---\ntype: hub\nid: con_01JE0A1B2C3D4E5F6G7H8J9K0M\ntitle: Ikore\nregion: .\n---\n\n## Purpose\n\nA native agentic environment for Windows.\n\n## Map\n\n- [[canvas-zoom]]\n- [[pulsations-view]]\n";

const ADR_013: &str = "---\nstatus: accepted\n---\n# ADR-013 · Text written by agents is in English\n\n## Decision\n\nEverything agents write into a repository is in English, the notes of the Observatory included.\n";
const ADR_044: &str = "---\nstatus: accepted\n---\n# ADR-044 · The Sky: Stars and the host search\n\n## Context\n\nAgents search the knowledge of a repository through the host, never by reading the whole tree.\n\n## Decision\n\nA Star points at code by a symbol and a literal, and the host checks it.\n\n```mermaid\nsequenceDiagram\n  participant A as Agent\n  participant H as Host\n  participant S as Sky\n  A->>H: search \"zoom limits\"\n  H->>S: query\n  S-->>H: Stars\n  H-->>A: answer with Coordinates\n```\n";
const F30: &str = "# Feature 30 · Nebula\n\nDocumentation in its own repository, read by the app and never written by it.\n";
const WIKI_HOME: &str = "# Home\n\nThe wiki of Ikore. Start with [[Canvas]] or [[Pulsations]].\n";
const WIKI_CANVAS: &str = "# Canvas\n\nThe canvas keeps pipelines. See [[Home]].\n";
const WIKI_PULSES: &str = "# Pulsations\n\nOne lane per execution.\n";
const WIKI_SIDEBAR: &str = "- [[Home]]\n- [[Canvas]]\n- [[Pulsations]]\n";

/// A schematic picture of the canvas, painted here so the demonstration has a real image.
pub(crate) fn canvas_picture(later: bool) -> Vec<u8> {
    let (w, h) = (960u32, 600u32);
    let mut picture = image::RgbaImage::from_pixel(w, h, image::Rgba([13, 17, 23, 255]));
    let mut fill = |x: u32, y: u32, bw: u32, bh: u32, color: [u8; 4]| {
        for py in y..(y + bh).min(h) {
            for px in x..(x + bw).min(w) {
                picture.put_pixel(px, py, image::Rgba(color));
            }
        }
    };
    let line = [44, 54, 67, 255];
    fill(0, 0, w, 36, [21, 27, 35, 255]);
    fill(0, 36, 56, h - 36, [7, 9, 13, 255]);
    for at in 0..7 {
        fill(20, 70 + at * 34, 16, 16, line);
    }
    let frame = |fill: &mut dyn FnMut(u32, u32, u32, u32, [u8; 4]), x, y, bw, bh, ink| {
        fill(x, y, bw, 2, ink);
        fill(x, y + bh - 2, bw, 2, ink);
        fill(x, y, 2, bh, ink);
        fill(x + bw - 2, y, 2, bh, ink);
    };
    frame(&mut fill, 108, 90, 390, 230, [115, 183, 255, 255]);
    frame(&mut fill, 540, 90, 250, 160, line);
    frame(&mut fill, 108, 360, 270, 140, line);
    frame(&mut fill, 410, 360, 230, 140, line);
    for (x, y, ink) in [
        (140, 130, [74, 222, 128, 255]),
        (140, 214, [167, 139, 250, 255]),
        (266, 172, [115, 183, 255, 255]),
        (378, 130, [255, 179, 92, 255]),
        (378, 214, [255, 179, 92, 255]),
        (572, 130, [34, 211, 238, 255]),
        (660, 184, [34, 211, 238, 255]),
        (140, 410, [167, 139, 250, 255]),
        (444, 410, [34, 211, 238, 255]),
    ] {
        fill(x, y, 100, 36, [28, 35, 45, 255]);
        fill(x + 8, y + 13, 10, 10, ink);
        fill(x + 26, y + 16, 56, 4, [154, 165, 180, 255]);
    }
    if later {
        fill(560, 300, 230, 40, [58, 36, 20, 255]);
        fill(576, 318, 180, 4, [255, 159, 90, 255]);
    }
    let mut bytes = Vec::new();
    let _ = picture.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    );
    bytes
}

/// A ZIP of stored files, written here.
fn archive(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut central = Vec::new();
    let put16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_le_bytes());
    let put32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    for (name, content) in files {
        let offset = zip.len() as u32;
        let size = content.len() as u32;
        let _ = zip.write_all(b"PK\x03\x04");
        for v in [20, 0, 0, 0, 0] {
            put16(&mut zip, v);
        }
        put32(&mut zip, 0);
        put32(&mut zip, size);
        put32(&mut zip, size);
        put16(&mut zip, name.len() as u16);
        put16(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(content);
        central.extend_from_slice(b"PK\x01\x02");
        for v in [20, 20, 0, 0, 0, 0] {
            put16(&mut central, v);
        }
        put32(&mut central, 0);
        put32(&mut central, size);
        put32(&mut central, size);
        put16(&mut central, name.len() as u16);
        for _ in 0..4 {
            put16(&mut central, 0);
        }
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let start = zip.len() as u32;
    let length = central.len() as u32;
    zip.extend(central);
    zip.extend_from_slice(b"PK\x05\x06");
    for v in [0, 0, files.len() as u16, files.len() as u16] {
        put16(&mut zip, v);
    }
    put32(&mut zip, length);
    put32(&mut zip, start);
    put16(&mut zip, 0);
    zip
}

fn frame_file(path: &str) -> Vec<u8> {
    let n: usize = path
        .rsplit('_')
        .next()
        .and_then(|tail| tail.trim_end_matches(".json").parse().ok())
        .unwrap_or(0);
    format!(
        "{{\n  \"frame\": {n},\n  \"t_ms\": {:.1},\n  \"layout_ms\": {:.2},\n  \"paint_ms\": {:.2},\n  \"nodes\": {}\n}}\n",
        n as f32 * 16.6,
        1.0 + (n % 7) as f32 * 0.3,
        2.0 + (n % 11) as f32 * 0.4,
        300 + n % 40
    )
    .into_bytes()
}

pub(crate) struct DemoBackend {
    files: HashMap<String, Vec<u8>>,
    nebula: HashMap<String, Vec<u8>>,
    wiki: HashMap<String, Vec<u8>>,
    many: bool,
    /// How many of Ferro's lines are written; a tick writes one more.
    pub(crate) written: Arc<Mutex<usize>>,
    /// Whether the agents go on writing.
    pub(crate) live: bool,
    /// Ferro writes a line each time its file is read.
    by_hand: bool,
    now: i64,
    /// What was saved in this opening: the next read gives it back, as a disk would.
    saved: Mutex<HashMap<String, Vec<u8>>>,
}

impl DemoBackend {
    pub(crate) fn new(many: bool, live: bool, written: usize, now: i64) -> Self {
        let mut files: HashMap<String, Vec<u8>> = [
            ("README.md", README.to_owned()),
            (".env", ENV.to_owned()),
            (".gitignore", "target/\nlogs/\n.env\n*.db\n".to_owned()),
            ("Cargo.toml", CARGO.to_owned()),
            ("rust-toolchain.toml", TOOLCHAIN.to_owned()),
            (".github/workflows/ci.yml", CI.to_owned()),
            (".ikore/drawings/architecture.ikore-canvas.json", DRAWING.to_owned()),
            ("bench/frame-times.csv", CSV.to_owned()),
            ("crates/ikore-ui/Cargo.toml", UI_CARGO.to_owned()),
            (CAMERA, CAMERA_RS.to_owned()),
            ("crates/ikore-ui/src/canvas/zoom.rs", ZOOM_RS.to_owned()),
            (
                "crates/ikore-ui/src/canvas/mod.rs",
                "pub mod camera;\npub mod zoom;\n".to_owned(),
            ),
            (LANES, LANES_HEAD.to_owned()),
            ("crates/ikore-ui/src/theme.rs", THEME_NOW.to_owned()),
            ("crates/ikore-ui/src/pulsations_view.rs", PV_NOW.to_owned()),
            ("crates/ikore-ui/tests/canvas_zoom.rs", ZOOM_TEST.to_owned()),
            (
                "crates/ikore-runtime/src/quota.rs",
                "pub struct Quota {\n    pub used: f32,\n}\n".to_owned(),
            ),
            (
                "crates/ikore-runtime/src/retry.rs",
                "/// Waits out a quota before trying again.\npub fn retry_after(seconds: u64) {\n    let _ = seconds;\n}\n"
                    .to_owned(),
            ),
            (
                "crates/ikore-core/src/exchange.rs",
                "//! What agents say to each other.\npub struct Exchange;\n".to_owned(),
            ),
            ("docs/canvas-guide.md", GUIDE.to_owned()),
            ("docs/pulsations.md", PULSES_NOW.to_owned()),
            ("docs/api/github-checks.yaml", API.to_owned()),
            ("docs/schemas/test-plan.schema.json", SCHEMA.to_owned()),
            ("docs/preview/index.html", PREVIEW_HTML.to_owned()),
            ("assets/brand/logo.svg", LOGO_SVG.to_owned()),
            ("notebooks/frame-budget.ipynb", notebook()),
            ("observatory/hub.md", HUB.to_owned()),
            (
                "observatory/glossary.md",
                "---\ntype: glossary\nid: con_01JE0F4G5H6J7K8M9N0P1Q2R3S\ntitle: Glossary\nregion: .\n---\n\n## Terms\n\nPulsation: the chain of runs of one request.\n"
                    .to_owned(),
            ),
            (ZOOM_NOTE, zoom_note()),
            ("observatory/components/pulsations-view.md", pulses_note()),
            ("observatory/sky.toml", "version = 1\n".to_owned()),
            ("logs/ikore-2026-12-03.log", LOG.to_owned()),
        ]
        .into_iter()
        .map(|(path, content)| (path.to_owned(), content.into_bytes()))
        .collect();
        files.insert(
            "assets/screens/canvas-zoom.png".into(),
            canvas_picture(true),
        );
        files.insert("assets/brand/icon-256.png".into(), canvas_picture(false));
        files.insert(
            "assets/fonts/CascadiaCode.woff2".into(),
            b"wOF2\0\x01\0\0\0\0\0\0".to_vec(),
        );
        files.insert(
            "assets/demo/camera-fly.mp4".into(),
            include_bytes!("../../assets/demo/camera-fly.mp4").to_vec(),
        );
        files.insert(
            "assets/demo/release-notes.mp3".into(),
            include_bytes!("../../assets/demo/release-notes.mp3").to_vec(),
        );
        files.insert("docs/manual.pdf".into(), super::demo_files::document());
        files.insert(
            "docs/presentation-v4.pptx".into(),
            super::demo_files::presentation(),
        );
        // The font Windows brings, when it does.
        if let Ok(font) = std::fs::read("C:/Windows/Fonts/consola.ttf") {
            files.insert("assets/fonts/consola.ttf".into(), font);
        }
        files.insert("docs/onboarding.docx".into(), super::demo_files::word());
        files.insert("bench/budget.xlsx".into(), super::demo_files::workbook());
        files.insert(
            "bench/runs.db".into(),
            b"SQLite format 3\0the demonstration".to_vec(),
        );
        files.insert(
            "bench/events.jsonl".into(),
            super::demo_files::EVENTS.as_bytes().to_vec(),
        );
        files.insert(
            "captures/vidro-2026-12-03.zip".into(),
            archive(&[
                ("home.png", canvas_picture(false)),
                ("pipelines.png", canvas_picture(true)),
                (
                    "notes.txt",
                    b"Captures of the Vidro, by the visual driver.\n".to_vec(),
                ),
            ]),
        );
        files.insert("target/debug/ikore.exe".into(), {
            let mut bytes = b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0".to_vec();
            bytes.resize(512, 0);
            bytes
        });
        let nebula: HashMap<String, Vec<u8>> = [
            (
                "02-Architecture/ADRs/ADR-013-english-only-agent-artifacts.md",
                ADR_013,
            ),
            (
                "02-Architecture/ADRs/ADR-044-sky-stars-and-host-search.md",
                ADR_044,
            ),
            ("01-Product/Features/30-nebula.md", F30),
            (
                "03-Engineering/plan-feature-28.md",
                "# Plan of Feature 28\n\nThe layers of the feature.\n",
            ),
        ]
        .into_iter()
        .map(|(path, content)| (path.to_owned(), content.as_bytes().to_vec()))
        .collect();
        let wiki: HashMap<String, Vec<u8>> = [
            ("Home.md", WIKI_HOME),
            ("Canvas.md", WIKI_CANVAS),
            ("Pulsations.md", WIKI_PULSES),
            ("_Sidebar.md", WIKI_SIDEBAR),
        ]
        .into_iter()
        .map(|(path, content)| (path.to_owned(), content.as_bytes().to_vec()))
        .collect();
        Self {
            files,
            nebula,
            wiki,
            many,
            written: Arc::new(Mutex::new(written)),
            live,
            by_hand: false,
            now,
            saved: Mutex::default(),
        }
    }

    /// For the demonstration opened by hand: Ferro writes a line each time its file is read, so
    /// the writing shows whenever the developer is looking.
    pub(crate) fn writes_while_read(mut self) -> Self {
        self.by_hand = true;
        self
    }

    /// Adds a file a shot needs.
    pub(crate) fn add(&mut self, path: &str, content: Vec<u8>) {
        self.files.insert(path.to_owned(), content);
    }

    fn lanes_text(&self) -> String {
        let written = *self.written.lock().unwrap_or_else(|p| p.into_inner());
        let mut text = LANES_HEAD.to_owned();
        for line in FERRO_LINES.iter().take(written) {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    fn bytes(&self, key: &FileKey) -> Option<Vec<u8>> {
        if key.root == Root::Project
            && let Some(saved) = self
                .saved
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key.path)
        {
            return Some(saved.clone());
        }
        match key.root {
            Root::Project if key.path == LANES => Some(self.lanes_text().into_bytes()),
            Root::Project => self.files.get(&key.path).cloned().or_else(|| {
                key.path
                    .starts_with("bench/frames/")
                    .then(|| frame_file(&key.path))
            }),
            Root::Nebula => self.nebula.get(&key.path).cloned(),
            Root::Wiki => self.wiki.get(&key.path).cloned(),
        }
    }

    fn entries(&self) -> Vec<ProjectEntry> {
        let mut entries: Vec<ProjectEntry> = self
            .files
            .keys()
            .filter(|path| !path.starts_with("logs/") && !path.starts_with("target/"))
            .map(|path| ProjectEntry {
                path: path.clone(),
                folder: false,
                ignored: path == ".env",
            })
            .collect();
        for folder in ["logs", "target"] {
            entries.push(ProjectEntry {
                path: folder.into(),
                folder: true,
                ignored: true,
            });
        }
        if self.many {
            entries.extend((0..MANY_FILES).map(|at| ProjectEntry {
                path: format!("bench/frames/part_{:02}/frame_{at:05}.json", at / 500),
                folder: false,
                ignored: false,
            }));
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries
    }

    fn head_of(&self, path: &str) -> Option<Vec<u8>> {
        let text = match path {
            LANES => LANES_HEAD,
            "crates/ikore-ui/src/theme.rs" => THEME_HEAD,
            "crates/ikore-ui/src/pulsations_view.rs" => PV_HEAD,
            "docs/pulsations.md" => PULSES_HEAD,
            "assets/screens/canvas-zoom.png" => return Some(canvas_picture(false)),
            _ => return self.files.get(path).cloned(),
        };
        Some(text.as_bytes().to_vec())
    }

    fn branch_version(&self, branch: &str, path: &str) -> Option<Vec<u8>> {
        if branch != "feat/canvas-zoom" {
            return self.head_of(path);
        }
        match path {
            CAMERA => Some(
                CAMERA_RS
                    .replace("MAX_FLY_MS: f32 = 900.0", "MAX_FLY_MS: f32 = 700.0")
                    .replace("200.0 + distance * 0.4", "160.0 + distance * 0.3")
                    .into_bytes(),
            ),
            "crates/ikore-ui/src/canvas/zoom.rs" => Some(
                ZOOM_RS
                    .replace("MAX_ZOOM: f32 = 4.0", "MAX_ZOOM: f32 = 5.0")
                    .into_bytes(),
            ),
            "crates/ikore-ui/src/canvas/inertia.rs" => Some(
                b"//! The board keeps moving a little after a drag.\npub fn inertia(speed: f32) -> f32 {\n    speed * 0.92\n}\n"
                    .to_vec(),
            ),
            "assets/screens/canvas-zoom.png" => Some(canvas_picture(false)),
            _ => self.head_of(path),
        }
    }

    fn agents_now(&self) -> AgentsInFiles {
        let holder = |path: &str, agent: &str, execution: &str, since: i64, last: i64| FileHolder {
            path: path.into(),
            agent: agent.into(),
            execution: execution.into(),
            since_ms: self.now - since,
            last_write_ms: self.now - last,
        };
        let written = *self.written.lock().unwrap_or_else(|p| p.into_inner());
        let writing = if written < FERRO_LINES.len() {
            2_000
        } else {
            90_000
        };
        // The ids the other demonstrations give them, so each has one colour in every screen.
        let role = |agent: &str| match agent {
            "Ferro" => "code",
            "Lince" => "tests",
            "Vidro" => "visual-tests",
            "Bruma" => "reviewer",
            "Quartzo" => "repairer",
            _ => "docs-writer",
        };
        let touch = |agent: &str, path: &str, execution: &str, ago: i64| AgentTouch {
            agent: agent.into(),
            agent_id: role(agent).into(),
            path: path.into(),
            execution: execution.into(),
            at_ms: self.now - ago,
        };
        AgentsInFiles {
            holders: vec![
                holder(LANES, "Ferro", "Implementation #43", 16 * MINUTE, writing),
                holder(
                    "crates/ikore-ui/src/pulsations_view.rs",
                    "Ferro",
                    "Implementation #43",
                    14 * MINUTE,
                    9 * MINUTE,
                ),
                holder(
                    "crates/ikore-ui/src/theme.rs",
                    "Ferro",
                    "Implementation #43",
                    12 * MINUTE,
                    6 * MINUTE,
                ),
                holder(
                    "observatory/components/pulsations-view.md",
                    "Quartzo",
                    "star-repair #7",
                    4 * MINUTE,
                    40_000,
                ),
            ],
            touches: vec![
                touch("Ferro", LANES, "Implementation #43", writing),
                touch(
                    "Quartzo",
                    "observatory/components/pulsations-view.md",
                    "star-repair #7",
                    40_000,
                ),
                touch(
                    "Ferro",
                    "crates/ikore-ui/src/theme.rs",
                    "Implementation #43",
                    6 * MINUTE,
                ),
                touch("Sálvia", "docs/pulsations.md", "Commit #12", 30 * MINUTE),
                touch("Ferro", CAMERA, "Implementation #38", 2 * 24 * 60 * MINUTE),
                touch("Bruma", CAMERA, "Implementation #31", 6 * 24 * 60 * MINUTE),
                touch(
                    "Lince",
                    "crates/ikore-ui/tests/canvas_zoom.rs",
                    "Implementation #43",
                    3 * MINUTE,
                ),
                touch(
                    "Vidro",
                    "captures/vidro-2026-12-03.zip",
                    "Implementation #42",
                    3 * 60 * MINUTE,
                ),
            ],
        }
    }

    fn survey(&self) -> SkySurvey {
        let star = |id: &str, kind: &str, text: &str, path: &str, symbol: &str, state| SurveyStar {
            id: id.into(),
            kind: kind.into(),
            text: text.into(),
            heading: "Stars".into(),
            state,
            base: None,
            path: (!path.is_empty()).then(|| path.to_owned()),
            symbol: (!symbol.is_empty()).then(|| symbol.to_owned()),
            line: None,
            renamed_to: None,
            lines: Vec::new(),
        };
        let zoom = "crates/ikore-ui/src/canvas/zoom.rs";
        let note = |path: &str, id: &str, title: &str, stars: Vec<SurveyStar>| SurveyNote {
            id: id.into(),
            title: title.into(),
            kind: "component".into(),
            path: path.into(),
            region: None,
            stars,
            change: Default::default(),
        };
        SkySurvey {
            project_id: PROJECT.into(),
            branch: Some("main".into()),
            coverage: Some(0.63),
            notes: vec![
                note(
                    "components/canvas-zoom.md",
                    "con_01JE0CZ3M8Q1R4T7V0X2Z5B8D1",
                    "Canvas zoom",
                    vec![
                        star(
                            "star_01JE0PV3A6D9G2K5N8R1V4H8J9",
                            "behavior",
                            "Wheel zoom keeps the point under the cursor fixed.",
                            zoom,
                            "zoom_at_cursor",
                            SkyStarState::Verified,
                        ),
                        star(
                            "star_01JE0CZ6C3D4E5F6G7H8J9K0M1",
                            "invariant",
                            "Zoom stays between 0.1 and 4.0.",
                            zoom,
                            "ZoomLevel::clamp",
                            SkyStarState::Verified,
                        ),
                        star(
                            "star_01JE0QR8F1J4N7Q0T3X6A9D2G5",
                            "flow",
                            "A fly to a far node zooms out, slides, and zooms in.",
                            CAMERA,
                            "Camera::zoom_to",
                            SkyStarState::Verified,
                        ),
                        star(
                            "star_01JE0WX2K5M8P1S4V7Y0B3E6H9",
                            "gotcha",
                            "Trackpad pinch on Windows arrives as wheel events with the control key.",
                            "",
                            "",
                            SkyStarState::Pending,
                        ),
                    ],
                ),
                note(
                    "components/pulsations-view.md",
                    "con_01JE0D7Y2P5R8T1W4Z7C0F3H6K",
                    "Pulsations view",
                    vec![
                        star(
                            "star_01JE0R4T7W0Z3C6F9J2M5P8S1V",
                            "behavior",
                            "Lanes follow pipeline links, not start times.",
                            LANES,
                            "layout_lanes",
                            SkyStarState::Verified,
                        ),
                        star(
                            "star_01JE0S8V1Y4B7E0H3K6N9Q2T5X",
                            "behavior",
                            "Each pulse draws as a staircase, one step per link.",
                            LANES,
                            "lane_at",
                            SkyStarState::Stale,
                        ),
                        star(
                            "star_01JE0T2X5Z8C1F4J7M0P3S6V9Y",
                            "flow",
                            "The replay draws the cursor and fades the steps after it.",
                            "crates/ikore-ui/src/pulsations_view.rs",
                            "render_replay",
                            SkyStarState::Stale,
                        ),
                    ],
                ),
            ],
            ..Default::default()
        }
    }
}

fn ready<T: Send + 'static>(value: Result<T, String>) -> Reply<T> {
    Box::pin(std::future::ready(value))
}

impl ReadingBackend for DemoBackend {
    fn listing(&self, _root: PathBuf) -> Reply<Listing> {
        let changes: BTreeMap<String, Change> = [
            (LANES, Change::Modified),
            ("crates/ikore-ui/src/theme.rs", Change::Modified),
            ("crates/ikore-ui/src/pulsations_view.rs", Change::Modified),
            ("docs/pulsations.md", Change::Modified),
            ("assets/screens/canvas-zoom.png", Change::Modified),
            ("captures/vidro-2026-12-03.zip", Change::Untracked),
        ]
        .into_iter()
        .map(|(path, change)| (path.to_owned(), change))
        .collect();
        let mut nebula: Vec<String> = self.nebula.keys().cloned().collect();
        nebula.sort();
        ready(Ok(Listing {
            entries: Arc::new(self.entries()),
            truncated: false,
            git: GitStanding {
                repository: true,
                branch: Some("main".into()),
                head: Some("c4d8e01".into()),
                changes,
                branches: vec!["feat/canvas-zoom".into(), "fix/quota-retry".into()],
            },
            roots: vec![
                ExtraRoot {
                    root: Root::Nebula,
                    title: "cerebro-hvc".into(),
                    files: nebula,
                },
                ExtraRoot {
                    root: Root::Wiki,
                    title: "ikore.wiki".into(),
                    files: vec![
                        "Home.md".into(),
                        "Canvas.md".into(),
                        "Pulsations.md".into(),
                        "_Sidebar.md".into(),
                    ],
                },
            ],
        }))
    }

    fn folder(&self, _root: PathBuf, path: String) -> Reply<Vec<ProjectEntry>> {
        let prefix = format!("{path}/");
        let mut entries: Vec<ProjectEntry> = Vec::new();
        for file in self.files.keys().filter(|file| file.starts_with(&prefix)) {
            let rest = &file[prefix.len()..];
            let (name, folder) = match rest.split_once('/') {
                Some((name, _)) => (name, true),
                None => (rest, false),
            };
            let entry = ProjectEntry {
                path: format!("{prefix}{name}"),
                folder,
                ignored: true,
            };
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        ready(Ok(entries))
    }

    fn read(&self, _root: PathBuf, key: FileKey, branch: Option<String>) -> Reply<ProjectFile> {
        if self.by_hand && key.path == LANES {
            let mut written = self.written.lock().unwrap_or_else(|p| p.into_inner());
            *written = (*written + 1).min(FERRO_LINES.len());
        }
        let bytes = match &branch {
            Some(branch) if key.root == Root::Project => self.branch_version(branch, &key.path),
            _ => self.bytes(&key),
        };
        ready(match bytes {
            Some(bytes) => Ok(ProjectFile {
                size: bytes.len() as u64,
                modified_ms: self.now - 3 * 60 * MINUTE,
                revision: format!("{}-{}", bytes.len(), key.path),
                bytes,
            }),
            None => Err("This file is not in the demonstration.".into()),
        })
    }

    fn tables(
        &self,
        _root: PathBuf,
        _key: FileKey,
    ) -> Reply<ikore_core::workspace_reading::DatabaseFile> {
        ready(Ok(ikore_core::workspace_reading::DatabaseFile {
            tables: super::demo_files::tables(),
            pending: false,
        }))
    }

    fn at(&self, _root: PathBuf, revision: String, path: String) -> Reply<Option<Vec<u8>>> {
        let content = match revision.strip_prefix("refs/heads/") {
            Some(branch) => self.branch_version(branch, &path),
            None => self.head_of(&path),
        };
        let content = if revision.ends_with("~1") {
            content.map(|bytes| {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let kept: Vec<&str> = text
                    .lines()
                    .take(text.lines().count().saturating_sub(4))
                    .collect();
                format!("{}\n", kept.join("\n")).into_bytes()
            })
        } else {
            content
        };
        ready(Ok(content))
    }

    fn branch_files(&self, _root: PathBuf, branch: String) -> Reply<BranchFiles> {
        let mut files: Vec<String> = self
            .files
            .keys()
            .filter(|path| !path.starts_with("target/") && !path.starts_with("logs/"))
            .cloned()
            .collect();
        let mut differs = BTreeMap::new();
        if branch == "feat/canvas-zoom" {
            files.push("crates/ikore-ui/src/canvas/inertia.rs".into());
            differs.insert(CAMERA.to_owned(), Change::Modified);
            differs.insert(
                "crates/ikore-ui/src/canvas/zoom.rs".into(),
                Change::Modified,
            );
            differs.insert(
                "crates/ikore-ui/src/canvas/inertia.rs".into(),
                Change::Added,
            );
            differs.insert("assets/screens/canvas-zoom.png".into(), Change::Modified);
        }
        ready(Ok(BranchFiles { files, differs }))
    }

    fn history(&self, _root: PathBuf, _project: String, path: String) -> Reply<Vec<FileCommit>> {
        let commit = |sha: &str, subject: &str, ago: i64, agents: &[&str]| FileCommit {
            sha: sha.into(),
            subject: subject.into(),
            at_ms: self.now - ago,
            author: "you".into(),
            agents: agents.iter().map(|a| (*a).to_owned()).collect(),
        };
        let day = 24 * 60 * MINUTE;
        let commits = if path.ends_with(".rs") {
            vec![
                commit(
                    "c4d8e01",
                    "feat(ui): replay in the pulsations view",
                    day,
                    &["Ferro", "Bruma"],
                ),
                commit(
                    "9a1b7c2",
                    "refactor(ui): lanes by links",
                    4 * day,
                    &["Ferro"],
                ),
                commit("0a1b2c3", "chore: initial import", 20 * day, &[]),
            ]
        } else {
            vec![
                commit("7e3f9d0", "docs: where to read", 2 * day, &["Sálvia"]),
                commit("0a1b2c3", "chore: initial import", 20 * day, &[]),
            ]
        };
        ready(Ok(commits))
    }

    fn agents(&self, _project: String) -> Reply<AgentsInFiles> {
        if self.live {
            let mut written = self.written.lock().unwrap_or_else(|p| p.into_inner());
            if *written < FERRO_LINES.len() {
                *written += 1;
            }
        }
        ready(Ok(self.agents_now()))
    }

    fn authors(
        &self,
        _project: String,
        path: String,
        text: String,
    ) -> Reply<Option<Vec<LineWriter>>> {
        let lines = text.split_inclusive('\n').count();
        let agent = |name: &str, ago: i64| LineWriter::Agent {
            name: name.into(),
            at_ms: self.now - ago,
        };
        let day = 24 * 60 * MINUTE;
        let authors = match path.as_str() {
            LANES => (0..lines)
                .map(|at| {
                    if at >= LANES_HEAD.lines().count() {
                        agent("Ferro", 2 * MINUTE)
                    } else if at < 16 {
                        agent("Ferro", 4 * day)
                    } else {
                        LineWriter::Developer
                    }
                })
                .collect(),
            CAMERA => (0..lines)
                .map(|at| match at {
                    0..=10 => LineWriter::Developer,
                    11..=34 => agent("Bruma", 6 * day),
                    35..=48 => agent("Ferro", 2 * day),
                    _ => LineWriter::Before,
                })
                .collect(),
            _ => return ready(Ok(None)),
        };
        ready(Ok(Some(authors)))
    }

    fn sky(&self, _project: String, _branch: Option<String>) -> Reply<SkySurvey> {
        ready(Ok(self.survey()))
    }

    fn note(&self, _project: String, note: String, _branch: Option<String>) -> Reply<NoteRecord> {
        let mut record = NoteRecord::default();
        if note == "con_01JE0CZ3M8Q1R4T7V0X2Z5B8D1" {
            record
                .by_hand
                .insert("star_01JE0CZ6C3D4E5F6G7H8J9K0M1".into());
        }
        ready(Ok(record))
    }

    fn save(
        &self,
        _root: PathBuf,
        _project: String,
        path: String,
        _revision: String,
        content: String,
    ) -> Reply<Saved> {
        if self
            .agents_now()
            .holders
            .iter()
            .any(|holder| holder.path == path)
        {
            return ready(Ok(Err(SaveRefusal::Held("Implementation #43".into()))));
        }
        // The revision `read` will give these bytes, so that no one seems to have written since.
        let revision = format!("{}-{path}", content.len());
        self.saved
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path, content.into_bytes());
        ready(Ok(Ok(revision)))
    }

    fn check_note(&self, _root: PathBuf, path: String, content: String) -> Reply<Vec<NoteProblem>> {
        // The real validator; the demonstration has no code on disk to check Coordinates in.
        let problems =
            ikore_core::workspace_reading::check_note(&std::env::temp_dir(), &path, &content);
        ready(Ok(problems
            .into_iter()
            .filter(|problem| {
                !problem.code.contains("coordinates") && !problem.code.contains("line_target")
            })
            .collect()))
    }

    fn search(&self, _root: PathBuf, files: Vec<String>, query: String) -> Reply<Vec<TextHit>> {
        let needle = query.to_lowercase();
        let mut hits = Vec::new();
        for path in files {
            if path.starts_with("bench/frames/") {
                continue;
            }
            // The same bytes a read gives, so a file being written is searched as it is.
            let Some(bytes) = self.bytes(&FileKey::project(&path)) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            for (at, line) in text.lines().enumerate() {
                if line.to_lowercase().contains(&needle) {
                    hits.push(TextHit {
                        path: path.clone(),
                        line: at + 1,
                        text: line.trim().to_owned(),
                    });
                }
            }
        }
        ready(Ok(hits))
    }

    fn externally(&self, _root: PathBuf, _key: FileKey) -> Option<PathBuf> {
        None
    }
}

/// The visits the demonstration developer made, for `Your most used`.
pub(crate) fn visits(now: i64) -> HashMap<String, Vec<i64>> {
    let many = |count: usize, ago: i64| {
        (0..count)
            .map(|at| now - ago - at as i64 * MINUTE)
            .collect()
    };
    [
        ("README.md", many(9, 30 * MINUTE)),
        (CAMERA, many(7, 20 * MINUTE)),
        ("crates/ikore-ui/src/theme.rs", many(6, 60 * MINUTE)),
        (ZOOM_NOTE, many(5, 40 * MINUTE)),
        ("docs/canvas-guide.md", many(4, 3 * 60 * MINUTE)),
        (
            "crates/ikore-ui/src/canvas/zoom.rs",
            many(3, 5 * 60 * MINUTE),
        ),
    ]
    .into_iter()
    .map(|(path, visits)| (path.to_owned(), visits))
    .collect()
}
