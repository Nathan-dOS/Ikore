//! A week of logs that no core wrote: the one of the prototype (`Prototipo-v4-Logs`), for the
//! demonstration, the captures and the latency gate. Deterministic for a given moment, and in the
//! same shape the host reads, so it goes through the same code as a real project.

use std::collections::HashMap;

use ikore_core::host::timeline::TimelineEventKind;
use ikore_core::persistence_service::{
    LogEvent, LogFrame, LogRun, LogRunDetail, LogRunStatus, LogStep, LogTokens, LogWait,
    LogsReading, WaitFor,
};
use ikore_core::terminals::{ActionStatus, ToolKind};
use serde_json::json;

use super::data::file_name;
use crate::pulsations_v4::history::{DAY, HOUR, MINUTE, Ms, SECOND};

/// Runs and events of the prototype's high volume.
pub(crate) const MANY_RUNS: usize = 793;
pub(crate) const MANY_EVENTS: usize = 5_660;

/// The run of the failing tests of `Lince`, which the captures open.
pub(crate) const FAILED: &str = "lince-38-2";
/// The run of `Ferro` that goes on.
pub(crate) const LIVE: &str = "ferro-43";
/// The run of `Bruma` that waits for the review.
pub(crate) const WAITING: &str = "bruma-42";

/// An agent of the demonstration.
#[derive(Clone, Copy)]
struct Who {
    name: &'static str,
    role: &'static str,
    cli: &'static str,
    model: &'static str,
}

const fn who(
    name: &'static str,
    role: &'static str,
    cli: &'static str,
    model: &'static str,
) -> Who {
    Who {
        name,
        role,
        cli,
        model,
    }
}

const RIO: Who = who("Rio", "intake_router", "claude", "haiku");
const NUVEM: Who = who("Nuvem", "task_specifier", "claude", "opus");
const FERRO: Who = who("Ferro", "backend_agent", "claude", "sonnet");
const LINCE: Who = who("Lince", "test_agent", "codex", "codex");
const VIDRO: Who = who("Vidro", "test_agent", "claude", "sonnet");
const BRUMA: Who = who("Bruma", "integrator", "claude", "opus");
const PRISMA: Who = who("Prisma", "visualizer", "claude", "haiku");
const IRIS: Who = who("Iris", "test_agent", "claude", "sonnet");
const CEDRO: Who = who("Cedro", "integrator", "claude", "opus");
const TURMALINA: Who = who("Turmalina", "integrator", "codex", "codex");
const OPALA: Who = who("Opala", "documentation_reconciler", "claude", "haiku");
const LUME: Who = who("Lume", "notes_scribe", "claude", "haiku");
const HERA: Who = who("Hera", "backend_agent", "claude", "sonnet");
const VEREDA: Who = who("Vereda", "notes_scribe", "claude", "sonnet");
const QUARTZO: Who = who("Quartzo", "documentation_reconciler", "claude", "sonnet");
const FAROL: Who = who("Farol", "integrator", "claude", "haiku");
const SALVIA: Who = who("Salvia", "documentation_reconciler", "claude", "sonnet");
const ECO: Who = who("Eco", "integrator", "claude", "haiku");
const PENDULO: Who = who("Pendulo", "learning_agent", "claude", "haiku");
const AMBER: Who = who("Amber", "feature_agent", "claude", "opus");
const CORAL: Who = who("Coral", "visualizer", "claude", "haiku");
const AREIA: Who = who("Areia", "documentation_reconciler", "gemini", "gemini");
const FAGULHA: Who = who("Fagulha", "test_agent", "gemini", "gemini");

/// The tokens a model spends in a minute of work, in thousands.
fn rate(model: &str) -> u64 {
    match model {
        "opus" => 22,
        "sonnet" => 16,
        "haiku" => 7,
        "codex" => 18,
        _ => 15,
    }
}

/// A repeatable spread of numbers.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x2545_F491_4F6C_DD1D)
    }

    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

const FILES_MAIN: [&str; 6] = [
    "crates/ikore-ui/src/projects_sidebar.rs",
    "crates/ikore-ui/src/theme.rs",
    "crates/ikore-ui/src/pulsations_view.rs",
    "crates/ikore-ui/src/status_bar.rs",
    "crates/ikore-core/src/pipeline/run.rs",
    "crates/ikore-ui/src/logs_v4/view.rs",
];
const FILES_ZOOM: [&str; 4] = [
    "crates/ikore-ui/src/canvas/zoom.rs",
    "crates/ikore-ui/src/canvas/camera.rs",
    "crates/ikore-ui/src/canvas/mod.rs",
    "crates/ikore-ui/tests/canvas_zoom.rs",
];
const FILES_QUOTA: [&str; 3] = [
    "crates/ikore-core/src/quota.rs",
    "crates/ikore-core/src/retry.rs",
    "crates/ikore-core/tests/quota_retry.rs",
];
const ZOOM: &str = "feat/canvas-zoom";
const QUOTA_BRANCH: &str = "fix/quota-retry";

fn files_of(branch: &str) -> &'static [&'static str] {
    match branch {
        ZOOM => &FILES_ZOOM,
        QUOTA_BRANCH => &FILES_QUOTA,
        _ => &FILES_MAIN,
    }
}

const SKY: [&str; 6] = [
    "Canvas zoom levels",
    "Camera and world coordinates",
    "Projects sidebar ordering",
    "Theme tokens and state colors",
    "Quota retry policy",
    "Pipeline contracts",
];

/// One execution: its identity and when its work starts.
#[derive(Clone)]
struct Exec {
    id: String,
    number: u64,
    pipeline: &'static str,
    pipeline_id: &'static str,
    branch: &'static str,
    title: &'static str,
}

/// What a run has to do, beyond its role.
#[derive(Clone, Copy, Default)]
struct Twist {
    fail: Option<usize>,
    refuse: bool,
    slow: bool,
    compact: bool,
    api_error: bool,
    quota: bool,
    /// One thing after another goes wrong, and it still delivers.
    rough: bool,
}

#[derive(Default)]
struct Maker {
    runs: Vec<LogRun>,
    events: Vec<LogEvent>,
    order: HashMap<String, (u64, u32)>,
}

impl Maker {
    fn next(&mut self, run: &str) -> u64 {
        let entry = self.order.entry(run.to_owned()).or_default();
        entry.0 += 1;
        entry.0
    }

    fn ordinal(&mut self, run: &str) -> u32 {
        let entry = self.order.entry(run.to_owned()).or_default();
        entry.1 += 1;
        entry.1
    }

    fn say(&mut self, run: &str, at: Ms, kind: TimelineEventKind, text: impl Into<String>) {
        let order = self.next(run);
        self.events.push(LogEvent {
            run_id: run.to_owned(),
            at_ms: at,
            order,
            kind,
            text: text.into(),
            step: None,
            excerpt: None,
            source: None,
            data: None,
        });
    }

    fn host(
        &mut self,
        run: &str,
        at: Ms,
        kind: TimelineEventKind,
        text: &str,
        data: serde_json::Value,
    ) {
        self.say(run, at, kind, text);
        if let Some(event) = self.events.last_mut() {
            event.source = Some("host_permissions".into());
            event.data = Some(data);
        }
    }

    /// A use of a tool and what came back.
    #[allow(clippy::too_many_arguments)]
    fn tool(
        &mut self,
        run: &str,
        at: Ms,
        span: Ms,
        tool: ToolKind,
        name: &str,
        target: &str,
        output: &str,
        exit: Option<i32>,
    ) {
        let ordinal = self.ordinal(run);
        let order = self.next(run);
        self.events.push(LogEvent {
            run_id: run.to_owned(),
            at_ms: at,
            order,
            kind: match tool {
                ToolKind::Shell => TimelineEventKind::CommandRun,
                ToolKind::Write | ToolKind::Edit => TimelineEventKind::FileChange,
                ToolKind::Mcp => TimelineEventKind::SkyMcp,
                ToolKind::Task => TimelineEventKind::Subagent,
                _ => TimelineEventKind::ToolUse,
            },
            text: format!("{name} · {target}"),
            step: Some(LogStep::Call {
                ordinal,
                tool,
                name: name.to_owned(),
            }),
            excerpt: None,
            source: None,
            data: None,
        });
        if span < 0 {
            return;
        }
        let failed = exit.is_some_and(|code| code != 0);
        let order = self.next(run);
        self.events.push(LogEvent {
            run_id: run.to_owned(),
            at_ms: at + span,
            order,
            kind: if failed {
                TimelineEventKind::Error
            } else {
                TimelineEventKind::ToolResult
            },
            text: output.to_owned(),
            step: Some(LogStep::Result {
                ordinal,
                status: if failed {
                    ActionStatus::Error
                } else {
                    ActionStatus::Ok
                },
                exit_code: exit,
                lines: Some(output.lines().count().max(1) as u32),
                bytes: Some(output.len() as u64),
                duration_ms: Some(span as u64),
            }),
            excerpt: failed.then(|| {
                let from = output.len().saturating_sub(4_000);
                let from = (from..output.len())
                    .find(|at| output.is_char_boundary(*at))
                    .unwrap_or(output.len());
                output[from..].to_owned()
            }),
            source: None,
            data: None,
        });
    }
}

/// The output of a test run of `total` tests with some of them failing.
pub(crate) fn test_output(total: usize, failing: usize, dice_seed: u64) -> String {
    const NAMES: [&str; 4] = ["zoom_limits", "wheel_delta", "pinch_center", "fit_to_frame"];
    const MODULES: [&str; 8] = [
        "canvas::camera",
        "canvas::zoom",
        "pulsations::lanes",
        "projects_sidebar",
        "theme",
        "logs_v4",
        "status_bar",
        "forge::waves",
    ];
    let mut dice = Dice::new(dice_seed);
    let mut lines = vec![
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 38.12s".to_owned(),
        "────────────".to_owned(),
        " Nextest run ID 6b1d with nextest profile: default".to_owned(),
        format!("    Starting {total} tests across 9 binaries"),
    ];
    let every = total / (failing + 1).max(1);
    let mut failed = 0;
    for index in 0..total {
        if failed < failing && index == every * (failed + 1) {
            let name = NAMES[failed % NAMES.len()];
            lines.push(format!(
                "        FAIL [   0.0{}s] ikore-ui canvas::zoom::tests::{name}",
                17 + failed
            ));
            lines.push(format!(
                "  thread 'canvas::zoom::tests::{name}' panicked at crates/ikore-ui/src/canvas/zoom.rs:{}:9:",
                84 + failed * 7
            ));
            lines.push("  assertion `left == right` failed".into());
            lines.push("    left: 0.25".into());
            lines.push("   right: 0.5".into());
            failed += 1;
        }
        let module = MODULES[dice.roll(MODULES.len() as u64) as usize];
        lines.push(format!(
            "        PASS [   0.0{}s] ikore-ui {module}::tests::case_{}",
            10 + dice.roll(80),
            dice.roll(9_000)
        ));
    }
    lines.push("────────────".into());
    let passed = total - failing;
    lines.push(if failing == 0 {
        format!("     Summary [  41.204s] {total} tests run: {passed} passed, 0 skipped")
    } else {
        format!(
            "     Summary [  41.204s] {total} tests run: {passed} passed, {failing} failed, 0 skipped"
        )
    });
    for name in NAMES.iter().take(failing) {
        lines.push(format!(
            "        FAIL [   0.017s] ikore-ui canvas::zoom::tests::{name}"
        ));
    }
    if failing > 0 {
        lines.push("error: test run failed".into());
    }
    lines.join("\n")
}

fn code_of(file: &str) -> &'static str {
    if file.contains("zoom") {
        "pub struct Zoom {\n    pub level: f32,\n    pub min: f32,\n    pub max: f32,\n}\n\nimpl Zoom {\n    pub fn clamp(&self, v: f32) -> f32 {\n        v.clamp(self.min, self.max)\n    }\n}"
    } else if file.contains("camera") || file.contains("canvas") {
        "pub fn zoom_to(&mut self, factor: f32, center: Point<Pixels>) {\n    let before = self.to_world(center);\n    self.zoom.level = self.zoom.clamp(self.zoom.level * factor);\n    let after = self.to_world(center);\n    self.offset += before - after;\n}"
    } else if file.contains("sidebar") {
        "fn render_rows(&self, cx: &mut Context<Self>) -> impl IntoElement {\n    let rows = self.rows_by_attention();\n    v_flex().children(rows.into_iter().map(|r| self.row(r, cx)))\n}"
    } else if file.contains("theme") {
        "pub fn running() -> Hsla { rgb(0x73b7ff).into() }\npub fn needs() -> Hsla { rgb(0xff9f5a).into() }\npub fn danger() -> Hsla { rgb(0xff7b72).into() }"
    } else {
        "pub struct LanesView {\n    lanes: Vec<Lane>,\n    window: TimeWindow,\n    replay: ReplayClock,\n}"
    }
}

fn diff_of(file: &str) -> String {
    if file.contains("zoom") {
        " pub struct Zoom {\n     pub level: f32,\n-    pub min: f32,\n+    pub min: f32, // never below half\n     pub max: f32,\n-        v.clamp(self.min, self.max)\n+        v.clamp(self.min.max(0.5), self.max)".into()
    } else {
        " fn render_rows(&self) {\n-    let rows = self.rows();\n+    let rows = self.rows_by_attention();\n+    let rows = rows.into_iter().filter(Row::visible);\n }".into()
    }
}

const COMPILE_ERROR: &str = "    Checking ikore-ui v0.1.0 (crates/ikore-ui)
error[E0308]: mismatched types
  --> crates/ikore-ui/src/canvas/zoom.rs:9:30
   |
 9 |         v.clamp(self.min.max(HALF), self.max)
   |                              ^^^^ expected `f32`, found `f64`
error: could not compile `ikore-ui` (lib) due to 1 previous error";

/// A step of the round that goes wrong.
enum Rough {
    Says(&'static str),
    Reads(&'static str),
    Edits(&'static str),
    Asks(&'static str),
    /// A command, what it printed and how it ended.
    Runs(&'static str, String, i32),
    Refused(&'static str),
    Overloaded,
    Compacted,
    Delivers(&'static str),
}

impl Maker {
    /// The round the tests sent back to its author: the code does not compile, the tests fail
    /// twice, a command is refused, the provider is overloaded and the context gets compacted. A
    /// run played back is worth watching when more than one thing happens in it.
    fn rough_round(&mut self, run: &str, start: Ms, end: Ms) {
        use Rough::*;
        let [zoom, camera, ..] = FILES_ZOOM;
        let (check, tests) = ("cargo check -p ikore-ui", "cargo nextest run zoom");
        let checked = "    Checking ikore-ui v0.1.0 (crates/ikore-ui)\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 27.40s";
        let suite = |failing: usize| test_output(24, failing, start as u64 + failing as u64);
        // Each one with its part of the run, in hundredths.
        let steps = [
            (
                4,
                Says("Three tests came back broken. I will read them and the zoom."),
            ),
            (2, Reads("tests.json")),
            (2, Asks(SKY[0])),
            (2, Reads(zoom)),
            (3, Says("The lower limit lets the zoom go under half.")),
            (3, Edits(zoom)),
            (8, Runs(check, COMPILE_ERROR.into(), 101)),
            (3, Says("The limit is an f32, and I gave it an f64.")),
            (3, Edits(zoom)),
            (8, Runs(check, checked.into(), 0)),
            (12, Runs(tests, suite(2), 100)),
            (2, Refused("cargo clean")),
            (3, Says("Two still fail: the wheel moves the center.")),
            (2, Reads(camera)),
            (3, Edits(camera)),
            (3, Overloaded),
            (12, Runs(tests, suite(1), 100)),
            (2, Compacted),
            (
                3,
                Says("One is left: the limit has to be there before the zoom."),
            ),
            (3, Edits(camera)),
            (12, Runs(tests, suite(0), 0)),
            (2, Delivers("patch-notes.md")),
            (
                1,
                Says("The zoom tests pass: 2 files, with no change to a contract."),
            ),
        ];
        let room = (end - start).max(MINUTE);
        let mut at = start + 2 * SECOND;
        for (part, step) in steps {
            let span = room * part / 100;
            let mut tool = |tool, name, span, target, output: &str, exit| {
                self.tool(run, at, span, tool, name, target, output, exit);
            };
            match step {
                Reads(file) => tool(ToolKind::Read, "Read", 350, file, code_of(file), None),
                Edits(file) => tool(ToolKind::Edit, "Edit", 700, file, &diff_of(file), None),
                Asks(note) => tool(ToolKind::Mcp, "mcp:ikore.search_sky", 900, "", note, None),
                Runs(line, said, exit) => {
                    tool(ToolKind::Shell, "Bash", span, line, &said, Some(exit));
                }
                Says(text) => self.say(run, at, TimelineEventKind::AssistantMessage, text),
                Overloaded => self.say(
                    run,
                    at,
                    TimelineEventKind::Error,
                    "API error 529: overloaded, tried again in 8 s",
                ),
                Delivers(file) => self.say(
                    run,
                    at,
                    TimelineEventKind::Artifact,
                    format!("Delivered {file}"),
                ),
                Refused(line) => self.host(
                    run,
                    at,
                    TimelineEventKind::PermissionRefusal,
                    &format!("Permission refused: {line}"),
                    json!({ "action": line }),
                ),
                Compacted => self.host(
                    run,
                    at,
                    TimelineEventKind::Compaction,
                    "Context compacted",
                    json!({}),
                ),
            }
            at += span;
        }
    }

    /// The steps one agent takes in a run, spread between its start and its end.
    #[allow(clippy::too_many_arguments)]
    fn work(
        &mut self,
        dice: &mut Dice,
        who: Who,
        run: &str,
        branch: &str,
        start: Ms,
        end: Ms,
        open: bool,
        twist: Twist,
    ) {
        let files = files_of(branch);
        let a = files[dice.roll(files.len() as u64) as usize];
        let b = files[(dice.roll(files.len() as u64) as usize + 1) % files.len()];
        let room = (end - start).max(30 * SECOND);
        let mut at = start + 2 * SECOND;
        let mut step = |part: u64| {
            let span = room * part as Ms / 100;
            let now = at;
            at += span.max(SECOND);
            (now, span.max(SECOND))
        };
        let message = |maker: &mut Self, at: Ms, text: &str| {
            maker.say(run, at, TimelineEventKind::AssistantMessage, text);
        };
        match who.role {
            "intake_router" => {
                let (t, _) = step(20);
                message(
                    self,
                    t,
                    "I will classify the request and see what the Sky knows of the area.",
                );
                let (t, _) = step(12);
                self.tool(
                    run,
                    t,
                    900,
                    ToolKind::Mcp,
                    "mcp:ikore.search_sky",
                    "",
                    SKY[0],
                    None,
                );
                let (t, _) = step(8);
                self.tool(
                    run,
                    t,
                    300,
                    ToolKind::Read,
                    "Read",
                    "request",
                    "1 line",
                    None,
                );
                let (t, _) = step(30);
                message(
                    self,
                    t,
                    "It is a change to the interface and it needs a test.",
                );
                let (t, _) = step(10);
                self.say(
                    run,
                    t,
                    TimelineEventKind::Artifact,
                    "Delivered request.json",
                );
            }
            "task_specifier" => {
                let (t, _) = step(10);
                message(
                    self,
                    t,
                    "I will read the request and the files of the area before planning.",
                );
                for (index, file) in [a, b].into_iter().enumerate() {
                    let (t, _) = step(6);
                    let code = code_of(file);
                    self.tool(run, t, 400, ToolKind::Read, "Read", file, code, None);
                    if index == 0 {
                        let (t, _) = step(6);
                        let notes = format!("{}\n{}", SKY[2], SKY[5]);
                        self.tool(
                            run,
                            t,
                            1_200,
                            ToolKind::Mcp,
                            "mcp:ikore.search_sky",
                            "",
                            &notes,
                            None,
                        );
                    }
                }
                let (t, _) = step(10);
                self.tool(
                    run,
                    t,
                    500,
                    ToolKind::Search,
                    "Grep",
                    "\"fn render\"",
                    "4 matches",
                    None,
                );
                if twist.refuse {
                    let (t, _) = step(4);
                    self.host(
                        run,
                        t,
                        TimelineEventKind::PermissionRefusal,
                        "Permission refused: web search",
                        json!({"action": "web search (docs.rs)"}),
                    );
                }
                let (t, _) = step(35);
                message(self, t, "The plan has 4 tasks and none changes a contract.");
                let (t, _) = step(8);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered plan.json");
            }
            "backend_agent" if twist.rough => self.rough_round(run, start, end),
            "backend_agent" if who.name == "Hera" => {
                let (t, _) = step(5);
                self.tool(
                    run,
                    t,
                    400,
                    ToolKind::Read,
                    "Read",
                    "hook output",
                    "3 lines",
                    None,
                );
                let (t, _) = step(20);
                message(
                    self,
                    t,
                    "The hook failed on cargo fmt; I will format without skipping it.",
                );
                let (t, span) = step(25);
                self.tool(
                    run,
                    t,
                    span,
                    ToolKind::Shell,
                    "Bash",
                    "cargo fmt --all",
                    "",
                    Some(0),
                );
                let (t, span) = step(20);
                self.tool(
                    run,
                    t,
                    span,
                    ToolKind::Shell,
                    "Bash",
                    "cargo fmt --all -- --check",
                    "",
                    Some(0),
                );
                let (t, _) = step(10);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered the fix");
            }
            "backend_agent" => {
                let (t, _) = step(4);
                message(self, t, "I will read the plan and the files it names.");
                for file in ["plan.json", a, b] {
                    let (t, _) = step(2);
                    let code = if file == "plan.json" {
                        "4 tasks"
                    } else {
                        code_of(file)
                    };
                    self.tool(run, t, 350, ToolKind::Read, "Read", file, code, None);
                }
                let (t, _) = step(3);
                self.tool(
                    run,
                    t,
                    600,
                    ToolKind::Search,
                    "Grep",
                    "\"zoom_to|render_rows\"",
                    "6 matches",
                    None,
                );
                let (t, _) = step(10);
                message(
                    self,
                    t,
                    "I will change the order and the colours and adjust the test.",
                );
                for file in [a, b] {
                    let (t, _) = step(5);
                    let diff = diff_of(file);
                    self.tool(run, t, 700, ToolKind::Edit, "Edit", file, &diff, None);
                }
                let (t, span) = step(if twist.slow { 34 } else { 12 });
                let span = if twist.slow {
                    span.max(95 * SECOND)
                } else {
                    span.min(70 * SECOND)
                };
                let checked = format!(
                    "    Checking ikore-ui v0.1.0 (crates/ikore-ui)\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in {}.21s",
                    span / SECOND
                );
                if open {
                    self.tool(
                        run,
                        t,
                        -1,
                        ToolKind::Shell,
                        "Bash",
                        "cargo check -p ikore-ui",
                        "",
                        None,
                    );
                    return;
                }
                self.tool(
                    run,
                    t,
                    span,
                    ToolKind::Shell,
                    "Bash",
                    "cargo check -p ikore-ui",
                    &checked,
                    Some(0),
                );
                if twist.refuse {
                    let (t, _) = step(2);
                    self.host(
                        run,
                        t,
                        TimelineEventKind::PermissionRefusal,
                        "Permission refused: cargo clean",
                        json!({"action": "cargo clean"}),
                    );
                }
                if twist.api_error {
                    let (t, _) = step(3);
                    self.say(
                        run,
                        t,
                        TimelineEventKind::Error,
                        "API error 529: overloaded, tried again in 8 s",
                    );
                }
                if twist.compact {
                    let (t, _) = step(3);
                    self.host(
                        run,
                        t,
                        TimelineEventKind::Compaction,
                        "Context compacted",
                        json!({}),
                    );
                }
                let (t, _) = step(4);
                message(self, t, "It compiles. I will format it before delivering.");
                let (t, _) = step(3);
                self.tool(
                    run,
                    t,
                    2_000,
                    ToolKind::Shell,
                    "Bash",
                    "cargo fmt --all",
                    "",
                    Some(0),
                );
                let (t, _) = step(3);
                self.say(
                    run,
                    t,
                    TimelineEventKind::Artifact,
                    "Delivered patch-notes.md",
                );
                let (t, _) = step(3);
                message(self, t, "Done: 2 files, with no change to a contract.");
            }
            "test_agent" if who.name == "Lince" => {
                let (t, _) = step(3);
                message(self, t, "I will run the suite of what changed.");
                let (t, _) = step(2);
                self.tool(
                    run,
                    t,
                    300,
                    ToolKind::Read,
                    "Read",
                    "patch-notes.md",
                    "64 lines",
                    None,
                );
                let failing = twist.fail.unwrap_or(0);
                let total = 4_812;
                let output = test_output(total, failing, start as u64);
                let (t, span) = step(75);
                self.tool(
                    run,
                    t,
                    span.max(100 * SECOND),
                    ToolKind::Shell,
                    "Bash",
                    "cargo test-ui",
                    &output,
                    Some(if failing > 0 { 100 } else { 0 }),
                );
                let (t, _) = step(8);
                let words = if failing > 0 {
                    format!("{failing} tests of canvas_zoom broke.")
                } else {
                    "4,812 tests, all of them passed.".to_owned()
                };
                message(self, t, &words);
                let (t, _) = step(4);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered tests.json");
            }
            "test_agent" => {
                let zoom = who.name == "Iris";
                let commands: &[&str] = if zoom {
                    &["qa-visual zoom --frames 240"]
                } else {
                    &[
                        "qa-visual capture --screens 14",
                        "qa-visual compare --baseline main",
                    ]
                };
                for command in commands {
                    let (t, span) = step(30);
                    let output = "14 screens captured\n0 differences above the 0.5% threshold";
                    self.tool(
                        run,
                        t,
                        span,
                        ToolKind::Shell,
                        "Bash",
                        command,
                        output,
                        Some(0),
                    );
                }
                let (t, _) = step(20);
                message(self, t, "No visual difference above the limit.");
                let (t, _) = step(8);
                self.say(
                    run,
                    t,
                    TimelineEventKind::Artifact,
                    "Delivered captures.zip",
                );
            }
            "integrator" if who.name == "Bruma" => {
                let (t, _) = step(4);
                self.tool(
                    run,
                    t,
                    900,
                    ToolKind::Shell,
                    "Bash",
                    "git diff --stat",
                    "2 files changed",
                    Some(0),
                );
                for file in [a, "tests.json", "report.md"] {
                    let (t, _) = step(5);
                    self.tool(run, t, 350, ToolKind::Read, "Read", file, "84 lines", None);
                }
                let (t, _) = step(30);
                message(self, t, "Reviewed: approved, with no remarks.");
                let (t, _) = step(8);
                self.say(
                    run,
                    t,
                    TimelineEventKind::Artifact,
                    "Delivered verdict.json",
                );
            }
            "integrator" if who.name == "Eco" => {
                let (t, span) = step(40);
                self.tool(
                    run,
                    t,
                    span,
                    ToolKind::Shell,
                    "Bash",
                    "lychee docs/",
                    "12 links checked: 12 ok",
                    Some(0),
                );
                let (t, _) = step(30);
                message(self, t, "Links and tone: fine.");
            }
            "integrator" => {
                let (t, _) = step(8);
                self.tool(
                    run,
                    t,
                    900,
                    ToolKind::Shell,
                    "Bash",
                    "git diff --stat",
                    "2 files changed",
                    Some(0),
                );
                let (t, _) = step(20);
                self.tool(
                    run,
                    t,
                    500,
                    ToolKind::Search,
                    "Grep",
                    "\"api_key|secret|token\"",
                    "0 matches",
                    None,
                );
                let (t, _) = step(20);
                self.tool(run, t, 350, ToolKind::Read, "Read", a, code_of(a), None);
                let (t, _) = step(30);
                message(self, t, "No security finding in the diff.");
                let (t, _) = step(10);
                self.say(
                    run,
                    t,
                    TimelineEventKind::Artifact,
                    "Delivered findings.json",
                );
            }
            "documentation_reconciler" => {
                let (t, _) = step(10);
                self.tool(
                    run,
                    t,
                    900,
                    ToolKind::Mcp,
                    "mcp:ikore.search_sky",
                    "",
                    SKY[3],
                    None,
                );
                for note in ["lanes", "replay", "grid"] {
                    let (t, _) = step(12);
                    let target = format!(".hvc/observatory/stars/{note}.yaml");
                    self.tool(
                        run,
                        t,
                        700,
                        ToolKind::Edit,
                        "Edit",
                        &target,
                        "+ behavior: …\n- behavior: …",
                        None,
                    );
                }
                let (t, _) = step(25);
                message(self, t, "I rewrote the notes that were behind the code.");
                let (t, _) = step(8);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered stars.json");
            }
            "feature_agent" => {
                let (t, _) = step(15);
                message(
                    self,
                    t,
                    "Let us write the feature together. First, what does it need to do?",
                );
                let (t, _) = step(8);
                self.tool(
                    run,
                    t,
                    900,
                    ToolKind::Mcp,
                    "mcp:ikore.search_sky",
                    "",
                    SKY[1],
                    None,
                );
                let (t, _) = step(35);
                self.say(
                    run,
                    t,
                    TimelineEventKind::DeveloperReply,
                    "Me, in a spreadsheet.",
                );
                let (t, _) = step(30);
                message(self, t, "I wrote the feature with your decisions.");
                let (t, _) = step(8);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered feature.md");
            }
            _ => {
                let (t, _) = step(20);
                self.tool(run, t, 350, ToolKind::Read, "Read", a, code_of(a), None);
                let (t, _) = step(40);
                message(self, t, "Summary written.");
                let (t, _) = step(20);
                self.say(run, t, TimelineEventKind::Artifact, "Delivered summary.md");
            }
        }
    }

    /// One run of an agent in an execution.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        dice: &mut Dice,
        id: &str,
        who: Who,
        exec: &Exec,
        start: Ms,
        end: Option<Ms>,
        status: LogRunStatus,
        now: Ms,
        twist: Twist,
    ) {
        let finish = end.unwrap_or(now);
        let failed = twist.fail.is_some();
        self.work(
            dice,
            who,
            id,
            exec.branch,
            start,
            finish,
            end.is_none() && status == LogRunStatus::Running,
            twist,
        );
        let minutes = ((finish - start).max(MINUTE) / MINUTE) as u64;
        let total = rate(who.model) * minutes * 1_000;
        let turns = self
            .events
            .iter()
            .filter(|event| event.run_id == id && event.kind == TimelineEventKind::AssistantMessage)
            .count()
            .clamp(1, 8);
        let turn_tokens = (0..turns)
            .map(|turn| Some(total / turns as u64 * (7 + (turn as u64 % 3)) / 8))
            .collect();
        let mut waits = Vec::new();
        if status == LogRunStatus::NeedsYou {
            waits.push(LogWait {
                start_ms: finish - (finish - start) / 6,
                end_ms: None,
                wait: WaitFor::Review,
            });
        }
        if twist.quota {
            waits.push(LogWait {
                start_ms: start + (finish - start) / 3,
                end_ms: Some(start + (finish - start) / 2),
                wait: WaitFor::Quota,
            });
        }
        self.runs.push(LogRun {
            id: id.to_owned(),
            api: false,
            execution_id: Some(exec.id.clone()),
            number: Some(exec.number),
            pipeline_id: Some(exec.pipeline_id.to_owned()),
            pipeline: exec.pipeline.to_owned(),
            branch: Some(exec.branch.to_owned()),
            title: Some(exec.title.to_owned()),
            agent_id: who.name.to_ascii_lowercase(),
            agent: who.name.to_owned(),
            role: Some(who.role.to_owned()),
            backend: Some(who.cli.to_owned()),
            model: Some(who.model.to_owned()),
            provider: None,
            status: if failed && status == LogRunStatus::Done {
                LogRunStatus::Failed
            } else {
                status
            },
            start_ms: start,
            end_ms: end,
            exit_code: failed.then_some(100),
            error: failed.then(|| "3 tests of canvas_zoom broke (again)".to_owned()),
            tokens: Some(LogTokens {
                input: total * 9 / 10,
                output: total / 10,
                total,
                partial: false,
            }),
            turn_tokens,
            cost_usd: None,
            summary: None,
            waits,
            agent_run_id: Some(format!("agent-{id}")),
        });
    }
}

/// The executions a week of the project has.
struct Week<'a> {
    maker: &'a mut Maker,
    dice: Dice,
    now: Ms,
    numbers: HashMap<&'static str, u64>,
}

impl Week<'_> {
    fn exec(&mut self, pipeline: &'static str, branch: &'static str, title: &'static str) -> Exec {
        let pipeline_id = match pipeline {
            "Implementation" => "implementation",
            "Commit" => "commit",
            "Star repair" => "star-repair",
            "Docs sync" => "docs-sync",
            "Security review" => "security-review",
            "Create feature" => "create-feature",
            "Learning" => "learning",
            "PR" => "pr",
            _ => "nightly-tests",
        };
        let number = self.numbers.entry(pipeline_id).or_insert(0);
        *number += 1;
        Exec {
            id: format!("exec-{pipeline_id}-{number}"),
            number: *number,
            pipeline,
            pipeline_id,
            branch,
            title,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn one(
        &mut self,
        id: String,
        who: Who,
        exec: &Exec,
        start: Ms,
        minutes: Ms,
        twist: Twist,
    ) -> Ms {
        let end = start + minutes * MINUTE;
        self.maker.run(
            &mut self.dice,
            &id,
            who,
            exec,
            start,
            Some(end),
            LogRunStatus::Done,
            self.now,
            twist,
        );
        end + 2 * SECOND
    }

    /// The whole chain of an implementation, one agent after the other.
    fn implementation(&mut self, start: Ms, branch: &'static str, spec: Spec) {
        let exec = self.exec("Implementation", branch, "Settle the sidebar order");
        let n = exec.number;
        let tag = |name: &str| format!("{}-{n}", name.to_ascii_lowercase());
        let mut at = self.one(tag("Rio"), RIO, &exec, start, 2, Twist::default());
        at = self.one(
            tag("Nuvem"),
            NUVEM,
            &exec,
            at,
            5,
            Twist {
                refuse: spec.refuse_web,
                ..Twist::default()
            },
        );
        at = self.one(
            tag("Ferro"),
            FERRO,
            &exec,
            at,
            9,
            Twist {
                slow: spec.slow,
                compact: spec.compact,
                refuse: spec.refuse_clean,
                api_error: spec.api_error,
                ..Twist::default()
            },
        );
        let twice = spec.fail.is_some();
        let suffix = if twice { "-1" } else { "" };
        at = self.one(
            format!("lince-{n}{suffix}"),
            LINCE,
            &exec,
            at,
            4,
            Twist {
                fail: spec.fail,
                ..Twist::default()
            },
        );
        if let Some(failing) = spec.fail {
            // The default reaction sends the work back to the author and the suite runs again.
            at = self.one(
                format!("ferro-{n}-2"),
                FERRO,
                &exec,
                at,
                6,
                Twist {
                    rough: spec.rough,
                    ..Twist::default()
                },
            );
            self.one(
                format!("lince-{n}-2"),
                LINCE,
                &exec,
                at,
                4,
                Twist {
                    fail: Some(failing),
                    ..Twist::default()
                },
            );
            return;
        }
        self.one(tag("Vidro"), VIDRO, &exec, at, 4, Twist::default());
        if branch == ZOOM {
            self.one(tag("Iris"), IRIS, &exec, at, 3, Twist::default());
        }
        at = self.one(tag("Bruma"), BRUMA, &exec, at + MINUTE, 4, Twist::default());
        at = self.one(tag("Prisma"), PRISMA, &exec, at, 1, Twist::default());
        let security = self.exec("Security review", branch, "Settle the sidebar order");
        let s = security.number;
        let after = self.one(
            format!("cedro-{s}"),
            CEDRO,
            &security,
            at,
            3,
            Twist::default(),
        );
        let after = self.one(
            format!("turmalina-{s}"),
            TURMALINA,
            &security,
            after,
            3,
            Twist {
                quota: spec.quota,
                ..Twist::default()
            },
        );
        self.one(
            format!("opala-{s}"),
            OPALA,
            &security,
            after,
            1,
            Twist::default(),
        );
        if spec.learn {
            let learning = self.exec("Learning", branch, "Keep the lessons");
            let l = learning.number;
            self.one(
                format!("pendulo-{l}"),
                PENDULO,
                &learning,
                after,
                1,
                Twist::default(),
            );
        }
    }

    fn commit(&mut self, start: Ms, branch: &'static str, hook: bool) {
        let exec = self.exec("Commit", branch, "Commit the change");
        let n = exec.number;
        let at = self.one(format!("lume-{n}"), LUME, &exec, start, 1, Twist::default());
        if hook {
            self.one(format!("hera-{n}"), HERA, &exec, at, 3, Twist::default());
        }
        let pr = self.exec("PR", branch, "Open the pull request");
        let p = pr.number;
        self.one(
            format!("vereda-{p}"),
            VEREDA,
            &pr,
            at + MINUTE,
            1,
            Twist::default(),
        );
    }

    fn feature(&mut self, start: Ms, branch: &'static str) {
        let exec = self.exec("Create feature", branch, "Write the feature");
        let n = exec.number;
        let at = self.one(
            format!("amber-{n}"),
            AMBER,
            &exec,
            start,
            14,
            Twist::default(),
        );
        self.one(format!("coral-{n}"), CORAL, &exec, at, 1, Twist::default());
    }

    fn repair(&mut self, start: Ms, branch: &'static str, docs: bool) {
        let exec = self.exec("Star repair", branch, "Repair what is behind the code");
        let n = exec.number;
        let at = self.one(
            format!("quartzo-{n}"),
            QUARTZO,
            &exec,
            start,
            5,
            Twist::default(),
        );
        self.one(format!("farol-{n}"), FAROL, &exec, at, 1, Twist::default());
        if docs {
            let sync = self.exec("Docs sync", branch, "Bring the docs up to date");
            let d = sync.number;
            let at = self.one(
                format!("salvia-{d}"),
                SALVIA,
                &sync,
                at,
                2,
                Twist::default(),
            );
            self.one(format!("eco-{d}"), ECO, &sync, at, 1, Twist::default());
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Spec {
    fail: Option<usize>,
    refuse_web: bool,
    refuse_clean: bool,
    slow: bool,
    compact: bool,
    api_error: bool,
    quota: bool,
    learn: bool,
    /// The round after the failure goes wrong too.
    rough: bool,
}

/// The moment `hour:minute` of the day `back` days before `now`, in the clock of the machine.
fn on_day(now: Ms, back: Ms, hour: Ms, minute: Ms) -> Ms {
    let midnight = crate::pulsations_v4::timeline::midnight(
        chrono::DateTime::from_timestamp_millis(now - back * DAY)
            .unwrap_or_default()
            .with_timezone(&chrono::Local)
            .date_naive(),
        now - back * DAY,
    );
    midnight + hour * HOUR + minute * MINUTE
}

/// The last seven days of the project, and what goes on now.
pub(crate) fn reading(now: Ms, many: bool) -> LogsReading {
    let mut maker = Maker::default();
    let mut week = Week {
        maker: &mut maker,
        dice: Dice::new(7),
        now,
        numbers: HashMap::from([
            ("implementation", 27),
            ("commit", 40),
            ("star-repair", 2),
            ("docs-sync", 1),
            ("security-review", 3),
            ("create-feature", 14),
            ("learning", 14),
            ("pr", 8),
        ]),
    };
    // Days before today, the oldest first.
    let slow = Spec {
        slow: true,
        compact: true,
        ..Spec::default()
    };
    let s = |f: fn(&mut Spec)| {
        let mut spec = slow;
        f(&mut spec);
        spec
    };
    week.implementation(on_day(now, 6, 10, 5), "main", s(|x| x.learn = true));
    week.feature(on_day(now, 6, 15, 2), ZOOM);
    week.implementation(on_day(now, 6, 15, 40), ZOOM, slow);
    week.commit(on_day(now, 6, 18, 20), ZOOM, false);
    week.implementation(on_day(now, 5, 9, 50), "main", s(|x| x.quota = true));
    week.implementation(
        on_day(now, 5, 14, 20),
        QUOTA_BRANCH,
        s(|x| x.refuse_clean = true),
    );
    week.commit(on_day(now, 5, 18, 0), "main", false);
    week.repair(on_day(now, 5, 18, 30), "main", true);
    week.implementation(on_day(now, 4, 11, 10), ZOOM, s(|x| x.fail = Some(3)));
    week.commit(on_day(now, 4, 12, 30), ZOOM, false);
    week.implementation(on_day(now, 4, 16, 30), "main", s(|x| x.learn = true));
    week.implementation(on_day(now, 3, 10, 0), ZOOM, s(|x| x.fail = Some(2)));
    week.feature(on_day(now, 3, 12, 55), "main");
    week.implementation(on_day(now, 3, 14, 0), "main", s(|x| x.refuse_clean = true));
    week.repair(on_day(now, 3, 17, 0), "main", true);
    week.implementation(on_day(now, 2, 9, 30), ZOOM, s(|x| x.fail = Some(4)));
    week.implementation(
        on_day(now, 2, 15, 10),
        QUOTA_BRANCH,
        s(|x| x.refuse_web = true),
    );
    week.commit(on_day(now, 2, 17, 45), "main", true);
    let rough = s(|x| {
        x.fail = Some(3);
        x.rough = true;
    });
    week.implementation(on_day(now, 1, 10, 20), ZOOM, rough);
    week.commit(on_day(now, 1, 11, 40), QUOTA_BRANCH, false);
    week.implementation(on_day(now, 1, 14, 0), "main", s(|x| x.learn = true));
    week.repair(on_day(now, 1, 16, 0), "main", false);
    week.implementation(on_day(now, 1, 17, 30), ZOOM, s(|x| x.refuse_clean = true));

    // Today.
    week.implementation(now - 205 * MINUTE, "main", s(|x| x.api_error = true));
    week.commit(now - 131 * MINUTE, "main", false);
    week.feature(now - 86 * MINUTE, "main");
    let waiting = week.exec("Implementation", "main", "Pulsations as lanes of pulses");
    let numbered = waiting.number;
    let at = week.one(
        format!("rio-{numbered}"),
        RIO,
        &waiting,
        now - 66 * MINUTE,
        2,
        Twist::default(),
    );
    let at = week.one(
        format!("ferro-{numbered}"),
        FERRO,
        &waiting,
        at,
        11,
        Twist::default(),
    );
    let at = week.one(
        format!("lince-{numbered}"),
        LINCE,
        &waiting,
        at,
        4,
        Twist::default(),
    );
    week.maker.run(
        &mut week.dice,
        WAITING,
        BRUMA,
        &waiting,
        at,
        None,
        LogRunStatus::NeedsYou,
        now,
        Twist::default(),
    );
    let repair = week.exec("Star repair", "main", "Repair what is behind the code");
    week.maker.run(
        &mut week.dice,
        "quartzo-7",
        QUARTZO,
        &repair,
        now - 9 * MINUTE,
        None,
        LogRunStatus::Running,
        now,
        Twist::default(),
    );
    let live = week.exec("Implementation", "main", "Settle the sidebar order");
    week.one(
        format!("rio-{}", live.number),
        RIO,
        &live,
        now - 16 * MINUTE,
        2,
        Twist::default(),
    );
    week.maker.run(
        &mut week.dice,
        LIVE,
        FERRO,
        &live,
        now - 9 * MINUTE,
        None,
        LogRunStatus::Running,
        now,
        Twist {
            compact: true,
            ..Twist::default()
        },
    );
    if many {
        fill(&mut week, now);
    }
    let mut events = std::mem::take(&mut maker.events);
    events.sort_by_key(|event| (event.at_ms, event.order));
    let mut runs = std::mem::take(&mut maker.runs);
    runs.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then_with(|| a.id.cmp(&b.id)));
    LogsReading {
        runs,
        events,
        truncated: false,
    }
}

/// The busy week: nights of tests and more work by day, up to the volume of the prototype.
fn fill(week: &mut Week<'_>, now: Ms) {
    let mut back = 6;
    let mut round = 0_u64;
    while week.maker.runs.len() + 12 < MANY_RUNS {
        let branch = [("main"), ("main"), ZOOM, QUOTA_BRANCH][(round % 4) as usize];
        let hour = 6 + (round % 14) as Ms;
        let start = on_day(now, back, hour, (round * 7 % 55) as Ms);
        if start < now - 30 * MINUTE {
            match round % 5 {
                0 => week.implementation(start, branch, Spec::default()),
                1 => week.commit(start, branch, round.is_multiple_of(3)),
                2 => week.repair(start, branch, round.is_multiple_of(2)),
                _ => {
                    let exec = week.exec("Nightly tests", branch, "Run the whole suite");
                    let n = exec.number;
                    let at = week.one(
                        format!("fagulha-{n}"),
                        FAGULHA,
                        &exec,
                        start,
                        2,
                        Twist::default(),
                    );
                    week.one(format!("areia-{n}"), AREIA, &exec, at, 1, Twist::default());
                }
            }
        }
        round += 1;
        back = if back == 1 { 6 } else { back - 1 };
    }
    while week.maker.runs.len() < MANY_RUNS {
        let exec = week.exec("Nightly tests", "main", "Run the whole suite");
        let n = exec.number;
        week.one(
            format!("areia-{n}"),
            AREIA,
            &exec,
            on_day(now, 1 + (n as Ms % 5), 3, n as Ms % 50),
            1,
            Twist::default(),
        );
    }
    // One output past five thousand lines, on the newest failing run.
    let big = week
        .maker
        .events
        .iter()
        .position(|event| event.run_id == FAILED && event.text.contains("tests across 9 binaries"))
        .or_else(|| {
            week.maker
                .events
                .iter()
                .position(|event| event.text.contains("tests across 9 binaries"))
        });
    if let Some(at) = big {
        let text = test_output(5_400, 3, 11);
        let event = &mut week.maker.events[at];
        event.excerpt = Some(text[text.len() - 3_000..].to_owned());
        event.text = text;
    }
    trim_to(week.maker, MANY_EVENTS, now);
}

/// Brings the number of blocks to `target`, adding or taking reads, which change no pattern.
fn trim_to(maker: &mut Maker, target: usize, now: Ms) {
    let blocks = |maker: &Maker| {
        maker
            .events
            .iter()
            .filter(|event| !matches!(event.step, Some(LogStep::Result { .. })))
            .count()
    };
    let mut have = blocks(maker);
    let ids: Vec<(String, Ms, Ms)> = maker
        .runs
        .iter()
        .map(|run| (run.id.clone(), run.start_ms, run.end_ms.unwrap_or(now)))
        .collect();
    let mut index = 0;
    while have < target && !ids.is_empty() {
        let (id, start, end) = &ids[index % ids.len()];
        let at = start + (end - start) / 3 + (index % 7) as Ms * SECOND;
        maker.tool(
            id,
            at.min(*end),
            300,
            ToolKind::Read,
            "Read",
            FILES_MAIN[index % FILES_MAIN.len()],
            "42 lines",
            None,
        );
        have += 1;
        index += 1;
    }
    while have > target {
        let Some(at) = maker.events.iter().rposition(|event| {
            matches!(
                &event.step,
                Some(LogStep::Call {
                    tool: ToolKind::Read,
                    ..
                })
            )
        }) else {
            break;
        };
        let (run, ordinal) = match &maker.events[at] {
            LogEvent {
                run_id,
                step: Some(LogStep::Call { ordinal, .. }),
                ..
            } => (run_id.clone(), *ordinal),
            _ => break,
        };
        maker.events.remove(at);
        maker.events.retain(|event| {
            !(event.run_id == run
                && matches!(event.step, Some(LogStep::Result { ordinal: o, .. }) if o == ordinal))
        });
        have -= 1;
    }
}

/// What the app asked of the CLI for this run.
pub(crate) fn prompt(run: &LogRun) -> String {
    let role = run.role.as_deref().unwrap_or("agent").replace('_', " ");
    let scope = match run.role.as_deref() {
        Some("backend_agent") => "crates/ikore-ui/**",
        Some("documentation_reconciler") => "docs/**, .hvc/observatory/**",
        _ => "nothing (read only)",
    };
    [
        format!(
            "You are {}, the {role} agent of the {} pipeline (execution #{}, branch {}).",
            run.agent,
            run.pipeline,
            run.number.unwrap_or(1),
            run.branch.as_deref().unwrap_or("main")
        ),
        String::new(),
        format!(
            "Task: {}.",
            run.title.as_deref().unwrap_or("the step of the role")
        ),
        "Inputs: the request of the developer and the outputs of the agents before you.".into(),
        String::new(),
        "Contract:".into(),
        format!("  - write only in: {scope}"),
        "  - allowed commands: cargo check, cargo fmt, cargo test".into(),
        "  - Sky: search allowed, up to 12 queries".into(),
        "  - internet: no".into(),
        String::new(),
        "Limits: 30 min, 60 turns, 1,000k tokens.".into(),
        "When you finish, deliver the result in the agreed format.".into(),
        String::new(),
        "— context of the Sky —".into(),
        "  • Projects sidebar ordering".into(),
        "  • Theme tokens and state colors".into(),
    ]
    .join("\n")
}

/// The run read whole, as the host keeps it.
pub(crate) fn detail(reading: &LogsReading, run_id: &str) -> LogRunDetail {
    let Some(run) = reading.runs.iter().find(|run| run.id == run_id) else {
        return LogRunDetail {
            run_id: run_id.to_owned(),
            ..Default::default()
        };
    };
    LogRunDetail {
        run_id: run_id.to_owned(),
        events: reading
            .events
            .iter()
            .filter(|event| event.run_id == run_id)
            .cloned()
            .collect(),
        prompt: Some(prompt(run)),
        recorded: true,
    }
}

/// The raw output of a demonstration run, piece by piece, as the CLI would have printed it.
pub(crate) fn recording(reading: &LogsReading, run_id: &str) -> Vec<LogFrame> {
    let Some(run) = reading.runs.iter().find(|run| run.id == run_id) else {
        return Vec::new();
    };
    let mut frames = Vec::new();
    let mut put = |at: Ms, text: String, error: bool| {
        frames.push(LogFrame {
            elapsed_ms: (at - run.start_ms).max(0) as u64,
            error_stream: error,
            text,
        });
    };
    let cli = run.backend.as_deref().unwrap_or("cli");
    put(
        run.start_ms,
        format!(
            "\u{1b}[36m▸ ikore starts {cli} ({}) for {}\u{1b}[0m\r\n",
            run.model.as_deref().unwrap_or("default"),
            run.agent
        ),
        false,
    );
    let results: HashMap<u32, &LogEvent> = reading
        .events
        .iter()
        .filter(|event| event.run_id == run_id)
        .filter_map(|event| match event.step {
            Some(LogStep::Result { ordinal, .. }) => Some((ordinal, event)),
            _ => None,
        })
        .collect();
    for event in reading.events.iter().filter(|event| event.run_id == run_id) {
        match &event.step {
            Some(LogStep::Call {
                ordinal,
                tool,
                name,
            }) => {
                let target = event.text.split_once(" · ").map_or("", |(_, t)| t);
                let line = match tool {
                    ToolKind::Shell => format!("$ {target}\r\n"),
                    ToolKind::Read => format!("● Read {target}\r\n"),
                    ToolKind::Edit | ToolKind::Write => format!("● Edit {target}\r\n"),
                    _ => format!("● {name} {}\r\n", file_name(target)),
                };
                put(event.at_ms, line, false);
                let Some(result) = results.get(ordinal) else {
                    continue;
                };
                let lines: Vec<&str> = result.text.lines().collect();
                let shown: usize = if *tool == ToolKind::Shell {
                    lines.len()
                } else {
                    0
                };
                let span = (result.at_ms - event.at_ms).max(1);
                // Long outputs come in pieces, as a CLI writes them.
                for (piece, chunk) in lines[..shown].chunks(shown.div_ceil(40).max(1)).enumerate() {
                    let at = event.at_ms + span * piece as Ms / 40;
                    let text = chunk.iter().fold(String::new(), |mut out, line| {
                        let tone = match super::data::tone_of(line) {
                            super::data::Tone::Bad => "\u{1b}[31m",
                            super::data::Tone::Good => "\u{1b}[32m",
                            super::data::Tone::Warn => "\u{1b}[33m",
                            super::data::Tone::Muted => "\u{1b}[90m",
                            _ => "",
                        };
                        out.push_str(tone);
                        out.push_str(line);
                        out.push_str("\u{1b}[0m\r\n");
                        out
                    });
                    put(at, text, false);
                }
                match result.step {
                    Some(LogStep::Result {
                        exit_code: Some(code),
                        ..
                    }) if code != 0 => put(
                        result.at_ms,
                        format!("\u{1b}[31mexit {code}\u{1b}[0m\r\n"),
                        true,
                    ),
                    _ if *tool != ToolKind::Shell => put(
                        result.at_ms,
                        format!(
                            "\u{1b}[90m  └ {}\u{1b}[0m\r\n",
                            super::data::counted(lines.len().max(1) as u64, "line", "lines")
                        ),
                        false,
                    ),
                    _ => {}
                }
            }
            Some(_) => {}
            None => {
                let line = match event.kind {
                    TimelineEventKind::AssistantMessage => format!("● {}\r\n", event.text),
                    TimelineEventKind::DeveloperReply => {
                        format!("\u{1b}[36m› you: {}\u{1b}[0m\r\n", event.text)
                    }
                    TimelineEventKind::Artifact => {
                        format!("\u{1b}[32m✓ {}\u{1b}[0m\r\n", event.text)
                    }
                    _ => format!("\u{1b}[33m! {}\u{1b}[0m\r\n", event.text),
                };
                put(event.at_ms, line, false);
            }
        }
    }
    frames.sort_by_key(|frame| frame.elapsed_ms);
    frames
}
