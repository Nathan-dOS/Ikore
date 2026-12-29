//! The Sky of the prototype: the three projects of the demonstration, with their regions, a
//! repeatable set of notes and what their executions read. Nothing here is read from a disk, and
//! no model is called: even the load of a project only pretends to go on.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::Context;
use ikore_contracts::architecture::{
    CHARGE_ESTIMATE_SCHEMA_VERSION, ChargeCountsV1, ChargeEstimateV1, ChargeExclusionV1,
    ChargeSampleV1, ExclusionReason,
};
use ikore_core::orchestration::brownfield::BrownfieldConsentState;
use ikore_core::persistence_service::{
    ChargeBatchView, ChargeCommitView, ChargeStartOutcome, ChargeState, ChartStart, LogRun,
    LogRunStatus, OnboardingChoice, ProjectChargeView, SkyMark, SkyReader,
};
use ikore_core::sky_survey::{
    CodeExcerpt, NoteChange, NoteCommit, NoteRecord, SkyStanding, SkySurvey, SurveyFolder,
    SurveyLine, SurveyNote, SurveySource, SurveyStar,
};
use ikore_core::sky_ui::SkyStarState;

use super::backend::{ChargeAct, ChargeReading, ObservatoryBackend, Reply};
use super::chart::{Galaxy, Kind, Note, Reader};
use super::land::{Dice, hash};
use crate::app_model::AppModel;
pub(crate) use crate::pipelines_v4::demo::{PROJECT, RUN};
use crate::pulsations_v4::history::{DAY, HOUR, MINUTE, Ms};

pub(crate) const STORE: &str = "proj-store";
pub(crate) const DOCS: &str = "proj-docs";
/// The branch of the prototype where some notes are new and some changed.
pub(crate) const ZOOM: &str = "feat/canvas-zoom";
/// The notes of the first project, as the prototype shows them, and the most of it (`ADR-039`).
pub(crate) const NOTES: usize = 2_000;
pub(crate) const MANY_NOTES: usize = 10_000;
/// How long the agent at work takes with each note.
const READS_EVERY: Ms = 2_600;

/// A folder: its name, how much of the project it is and how much of it is charted.
type Area = (&'static str, u32, f32);

struct World {
    id: &'static str,
    name: &'static str,
    branch: &'static str,
    language: Language,
    /// The part of the notes of the first project it has.
    share: f32,
    regions: &'static [(&'static str, &'static [Area])],
}

#[derive(Clone, Copy, PartialEq)]
enum Language {
    Rust,
    TypeScript,
    Mdx,
}

const WORLDS: [World; 3] = [
    World {
        id: PROJECT,
        name: "ikore",
        branch: "main",
        language: Language::Rust,
        share: 1.0,
        regions: &[
            (
                "crates/ikore-core",
                &[
                    ("orchestration", 6, 0.72),
                    ("persistence", 5, 0.81),
                    ("llm", 4, 0.55),
                    ("git_tool", 3, 0.38),
                    ("custom_pipelines", 5, 0.64),
                    ("agent_runtime", 6, 0.58),
                    ("quota", 2, 0.77),
                    ("sky_host", 3, 0.21),
                ],
            ),
            (
                "crates/ikore-ui",
                &[
                    ("shell", 3, 0.44),
                    ("agents_canvas", 5, 0.52),
                    ("forge_view", 4, 0.33),
                    ("pulsations_view", 3, 0.41),
                    ("vault_view", 2, 0.18),
                    ("logs_view", 2, 0.29),
                    ("settings", 3, 0.36),
                    ("companion_dock", 3, 0.47),
                    ("work_panel", 3, 0.25),
                ],
            ),
            (
                "crates/ikore-sky",
                &[
                    ("observatory", 3, 0.66),
                    ("coordinates", 3, 0.71),
                    ("index", 2, 0.35),
                    ("search", 3, 0.49),
                    ("human_edits", 1, 0.6),
                ],
            ),
            (
                "crates/ikore-terminal",
                &[
                    ("pty", 3, 0.15),
                    ("cli_runtime", 3, 0.12),
                    ("process_tree", 3, 0.09),
                ],
            ),
            ("crates/ikore-contracts", &[("", 5, 0.83)]),
            ("crates/ikore-mcp", &[("", 4, 0.27)]),
            ("crates/ikore-editor", &[("", 4, 0.22)]),
            ("crates/ikore-voice", &[("", 3, 0.06)]),
            ("crates/ikore-text-policy", &[("", 2, 0.58)]),
        ],
    },
    World {
        id: STORE,
        name: "loja-api",
        branch: "develop",
        language: Language::TypeScript,
        share: 0.35,
        regions: &[
            ("src/orders", &[("cart", 6, 0.62), ("returns", 4, 0.3)]),
            ("src/payments", &[("cards", 5, 0.71), ("refunds", 4, 0.44)]),
            ("src/catalog", &[("", 7, 0.39)]),
            ("src/auth", &[("", 5, 0.8)]),
            ("src/shipping", &[("", 6, 0.25)]),
            ("src/notifications", &[("", 3, 0.1)]),
        ],
    },
    World {
        id: DOCS,
        name: "docs-site",
        branch: "main",
        language: Language::Mdx,
        share: 0.09,
        regions: &[
            ("content", &[("guides", 4, 0.5), ("reference", 4, 0.35)]),
            ("theme", &[("", 3, 0.2)]),
            ("build", &[("", 2, 0.6)]),
        ],
    },
];

/// The words the titles of an area are made of.
fn topics(area: &str) -> &'static [&'static str] {
    match area {
        "orchestration" => &["Execution", "Scheduler", "Stage", "Handoff", "Checkpoint"],
        "persistence" => &["SQLite", "Migration", "Journal", "Session", "Write"],
        "llm" => &["Router", "Provider", "Prompt", "Token", "Model"],
        "git_tool" => &["Branch", "Commit", "Worktree", "Diff", "Pull"],
        "custom_pipelines" => &["Pipeline", "Trigger", "Template", "Port", "Link"],
        "agent_runtime" => &["Agent", "Turn", "Tool call", "Context", "Mandate"],
        "quota" => &["Quota", "Account", "Overflow", "Wait", "Reset"],
        "sky_host" => &["Bridge", "Grant", "Token", "Event", "Generation"],
        "shell" => &["Window", "Rail", "Header", "Status bar", "Layout"],
        "agents_canvas" => &["Canvas", "Node", "Edge", "Bubble", "Zoom"],
        "forge_view" => &["Backlog", "Triage", "Wave", "Delivery", "Incubation"],
        "pulsations_view" => &["Pulsation", "Layer", "Report", "Attestation", "Review"],
        "vault_view" => &["Graph", "Note", "Backlink", "Preview", "Rename"],
        "logs_view" => &["Run", "Trace", "Event", "Metric", "Output"],
        "settings" => &["Setting", "Shortcut", "Model page", "Theme", "Sound"],
        "companion_dock" => &["Companion", "Conversation", "Card", "Window", "Answer"],
        "work_panel" => &["Panel", "Tab", "Files", "Search", "Diff"],
        "observatory" => &["Constellation", "Star", "Line", "Tombstone", "Section"],
        "coordinates" => &[
            "Coordinate",
            "Fingerprint",
            "Symbol",
            "Staleness",
            "Resolution",
        ],
        "index" => &["Index", "Embedding", "FTS", "Generation", "Vector"],
        "search" => &["Search", "Routing", "Expansion", "Rerank", "Coverage"],
        "human_edits" => &["Human edit", "Lint", "Notice", "Conflict", "English rule"],
        "pty" => &["PTY", "Resize", "Scrollback", "Input", "Output"],
        "cli_runtime" => &["CLI", "Adapter", "Hardening", "Spawn", "Exit"],
        "process_tree" => &["Process tree", "Kill", "Job object", "Orphan", "Signal"],
        "ikore-contracts" => &["Contract", "Envelope", "Schema", "Payload", "Version"],
        "ikore-mcp" => &["MCP bridge", "Frame", "Listener", "Busy", "Queue"],
        "ikore-editor" => &["Editor", "Buffer", "Cursor", "Highlight", "Save"],
        "ikore-voice" => &["Voice", "Transcript", "Push-to-talk", "Device"],
        "ikore-text-policy" => &["English policy", "Redaction", "Secret", "Mask", "Validator"],
        "cart" => &["Order", "Cart", "Checkout", "Invoice", "Total"],
        "returns" => &["Return", "RMA", "Restock", "Credit"],
        "cards" => &["Payment", "Capture", "Charge", "Card", "Ledger"],
        "refunds" => &["Refund", "Chargeback", "Dispute"],
        "catalog" => &["Product", "Variant", "Price", "Stock", "Category"],
        "auth" => &["Login", "Token", "Session", "Password", "MFA"],
        "shipping" => &["Shipment", "Carrier", "Label", "Tracking", "Rate"],
        "notifications" => &["Email", "Webhook", "Template", "SMS"],
        "guides" => &["Guide", "Tutorial", "Quickstart", "Example"],
        "reference" => &["API page", "Config", "CLI page", "Glossary"],
        "theme" => &["Theme", "Navbar", "Search box", "Dark mode"],
        _ => &["Build", "Deploy", "Link check", "Sitemap"],
    }
}

const ENDINGS: [&str; 41] = [
    "lifecycle",
    "store",
    "retry",
    "budget",
    "events",
    "cache",
    "limits",
    "handoff",
    "schema",
    "router",
    "watcher",
    "snapshot",
    "queue",
    "errors",
    "timeouts",
    "ordering",
    "ownership",
    "recovery",
    "locks",
    "reset window",
    "backoff",
    "metrics",
    "permissions",
    "scopes",
    "batching",
    "streaming",
    "parsing",
    "validation",
    "migration",
    "index",
    "layout",
    "focus",
    "selection",
    "notifications",
    "resume",
    "cancellation",
    "fallback",
    "audit trail",
    "defaults",
    "history",
    "warm start",
];
const DETAILS: [&str; 12] = [
    "on resume",
    "after restart",
    "per account",
    "per branch",
    "under load",
    "in tests",
    "for large repos",
    "on Windows",
    "with checkpoints",
    "across projects",
    "at startup",
    "on shutdown",
];
const VERBS: [&str; 12] = [
    "resume", "check", "apply", "open", "close", "schedule", "validate", "record", "flush",
    "reset", "route", "spawn",
];

fn choose<'a, T>(dice: &mut Dice, all: &'a [T]) -> &'a T {
    let place = (dice.roll() * all.len() as f32) as usize;
    &all[place.min(all.len() - 1)]
}

fn below(dice: &mut Dice, count: usize) -> usize {
    ((dice.roll() * count as f32) as usize).min(count.saturating_sub(1))
}

fn joined(text: &str, by: &str) -> String {
    text.to_lowercase()
        .split(|letter: char| !letter.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(by)
}

fn camel(text: &str) -> String {
    text.split(|letter: char| !letter.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let (first, rest) = word.split_at(1);
            format!("{}{rest}", first.to_uppercase())
        })
        .collect()
}

fn directory(kind: Kind) -> &'static str {
    match kind {
        Kind::Feature => "features",
        Kind::Component => "components",
        Kind::Contract => "contracts",
        Kind::TestSuite => "test-suites",
        Kind::Decision => "decisions",
        Kind::Hub => "hubs",
        Kind::Glossary => "glossary",
    }
}

/// The kinds of Star a note has, and how few and how many.
fn kinds(kind: Kind) -> (&'static [&'static str], usize, usize) {
    match kind {
        Kind::Feature => (
            &[
                "behavior",
                "behavior",
                "test",
                "contract",
                "invariant",
                "flow",
                "config",
                "data-model",
                "gotcha",
            ],
            4,
            10,
        ),
        Kind::Component => (
            &[
                "behavior",
                "behavior",
                "invariant",
                "config",
                "data-model",
                "flow",
                "test",
                "gotcha",
            ],
            3,
            9,
        ),
        Kind::Contract => (
            &[
                "contract",
                "contract",
                "invariant",
                "data-model",
                "test",
                "gotcha",
            ],
            3,
            7,
        ),
        Kind::TestSuite => (
            &["test", "test", "test", "behavior", "invariant", "gotcha"],
            4,
            12,
        ),
        Kind::Decision => (&["decision", "decision", "gotcha"], 2, 4),
        Kind::Hub => (&["flow", "glossary", "decision", "gotcha"], 3, 6),
        Kind::Glossary => (&["glossary", "glossary", "glossary", "decision"], 3, 8),
    }
}

fn sections(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Feature => &["Purpose", "Behavior", "Stars"],
        Kind::Component => &["Purpose", "Stars"],
        Kind::Contract => &["Scope", "Contract", "Stars"],
        Kind::TestSuite => &["Scope", "Tests"],
        Kind::Decision => &["Context", "Decision", "Consequences"],
        Kind::Hub => &["Purpose", "Map"],
        Kind::Glossary => &["Terms"],
    }
}

fn kind_of(dice: &mut Dice, area: &str, place: usize, count: usize) -> Kind {
    if place == 0 && count >= 14 {
        return Kind::Hub;
    }
    let roll = dice.roll();
    if area.contains("contract") {
        return match roll {
            r if r < 0.6 => Kind::Contract,
            r if r < 0.8 => Kind::Component,
            r if r < 0.94 => Kind::TestSuite,
            _ => Kind::Decision,
        };
    }
    match roll {
        r if r < 0.38 => Kind::Component,
        r if r < 0.62 => Kind::Feature,
        r if r < 0.74 => Kind::Contract,
        r if r < 0.91 => Kind::TestSuite,
        r if r < 0.97 => Kind::Decision,
        _ => Kind::Glossary,
    }
}

/// The names a Star uses for its code.
struct Names {
    call: String,
    type_name: String,
    constant: String,
    number: u32,
    path: String,
    symbol: Option<String>,
}

fn names(dice: &mut Dice, language: Language, region: &str, topic: &str, ending: &str) -> Names {
    let verb = *choose(dice, &VERBS);
    let number = *choose(dice, &[3, 5, 15, 30, 60, 120, 900, 4_096]);
    let type_name = camel(&format!("{topic} {ending}"));
    let constant = joined(&format!("{topic} {ending}"), "_").to_uppercase();
    let area = region.rsplit('/').next().unwrap_or(region);
    let (call, path, symbol) = match language {
        Language::Rust => {
            let call = joined(&format!("{verb} {topic}"), "_");
            let file = joined(ending, "_");
            let symbol = format!("{}::{file}::{call}", area.replace('-', "_"));
            (call, format!("{region}/{file}.rs"), Some(symbol))
        }
        Language::TypeScript => {
            let call = format!("{verb}{}", camel(topic));
            let path = format!("{region}/{}.ts", joined(ending, "-"));
            (call.clone(), path, Some(call))
        }
        Language::Mdx => (
            format!("render{}", camel(topic)),
            format!("{region}/{}.mdx", joined(topic, "-")),
            None,
        ),
    };
    Names {
        call,
        type_name,
        constant,
        number,
        path,
        symbol,
    }
}

fn sentence(dice: &mut Dice, kind: &str, topic: &str, ending: &str, names: &Names) -> String {
    let topic = topic.to_lowercase();
    let Names {
        call,
        type_name,
        constant,
        number,
        ..
    } = names;
    let title = {
        let (first, rest) = topic.split_at(1);
        format!("{}{rest}", first.to_uppercase())
    };
    let all: Vec<String> = match kind {
        "test" => vec![
            format!("The suite covers the {topic} {ending} at the exact boundary."),
            format!("A regression test pins the {topic} {ending} ordering."),
            format!("Tests drive the {topic} {ending} with a fake clock."),
        ],
        "contract" => vec![
            format!("{call}() returns an error instead of panicking on bad input."),
            format!("The {topic} {ending} payload carries a version field."),
            format!("{type_name} is serialized with stable field names."),
        ],
        "invariant" => vec![
            format!("A {topic} never outlives its owning execution."),
            format!("Only one writer holds the {topic} {ending} at a time."),
        ],
        "config" => vec![format!(
            "{constant} defaults to {number} and can be changed per project."
        )],
        "data-model" => vec![
            format!("{type_name} stores a hash, never the raw value."),
            format!("{type_name} keeps the branch next to every record."),
        ],
        "flow" => vec![
            format!("The {topic} {ending} runs before the next stage starts."),
            format!("A {topic} {ending} first checks the quota, then starts the CLI."),
        ],
        "decision" => vec![
            format!("We keep the {topic} {ending} in the app, not in the repository."),
            format!("The {topic} {ending} stays explicit; nothing retries on its own."),
        ],
        "gotcha" => vec![
            format!("Clock skew can make a fresh {topic} look expired."),
            format!("Windows paths break the {topic} {ending} if they are not normalized."),
        ],
        "glossary" => vec![
            format!("{title}: the unit the app tracks for {ending}."),
            format!("{title} {ending}: what the developer sees when a run waits."),
        ],
        _ => vec![
            format!("A {topic} {ending} resumes from the last checkpoint after a restart."),
            format!("The {topic} {ending} rejects work that arrives after cancellation."),
            format!("When the {topic} {ending} fails, the run pauses and waits for the developer."),
            format!("The {topic} {ending} keeps its order when two runs finish together."),
        ],
    };
    choose(dice, &all).clone()
}

/// What a Star looks for in the code.
fn literal(kind: &str, language: Language, names: &Names) -> String {
    let Names {
        call,
        type_name,
        constant,
        number,
        ..
    } = names;
    match (language, kind) {
        (Language::Mdx, _) => format!("<{type_name} />"),
        (Language::TypeScript, "behavior") => "if (run.isCancelled()) return pause(run);".into(),
        (Language::TypeScript, "test") => {
            format!("expect({call}(input).state).toBe(\"paused\");")
        }
        (Language::TypeScript, "contract") => {
            format!("export function {call}(input: {type_name}Input): Result<{type_name}>")
        }
        (Language::TypeScript, "invariant") => "assert(writers.size <= 1);".into(),
        (Language::TypeScript, "config") => format!("export const {constant} = {number};"),
        (Language::TypeScript, "data-model") => format!("export interface {type_name} {{"),
        (Language::TypeScript, "flow") => "await checkQuota(account);".into(),
        (Language::TypeScript, _) => "const now = clock.now() - SKEW_MS;".into(),
        (Language::Rust, "behavior") => {
            "if self.is_cancelled() { return Err(RunError::Cancelled); }".into()
        }
        (Language::Rust, "test") => "assert_eq!(run.state(), RunState::Paused);".into(),
        (Language::Rust, "contract") => {
            format!("pub fn {call}(&self, input: {type_name}Input) -> Result<{type_name}>")
        }
        (Language::Rust, "invariant") => "debug_assert!(self.writers.len() <= 1);".into(),
        (Language::Rust, "config") => format!("pub const {constant}: u64 = {number};"),
        (Language::Rust, "data-model") => format!("pub struct {type_name} {{"),
        (Language::Rust, "flow") => "self.check_quota(account).await?;".into(),
        (Language::Rust, _) => "let now = clock.now() - SKEW;".into(),
    }
}

/// How often the last runs moved the code of an area, which leaves its Stars behind.
fn hot(area: &str) -> f32 {
    match area {
        "quota" => 0.25,
        "agent_runtime" => 0.07,
        "search" => 0.06,
        "coordinates" => 0.03,
        "cards" => 0.09,
        _ => 0.002,
    }
}

fn region_path(world: &World, top: &str, area: &str) -> String {
    if area.is_empty() {
        top.to_owned()
    } else if world.language == Language::Rust {
        format!("{top}/src/{area}")
    } else {
        format!("{top}/{area}")
    }
}

/// The Stars and Lines of the notes before anything else is known of them.
struct Draft {
    notes: Vec<SurveyNote>,
    kinds: Vec<Kind>,
    /// The first note of each area, and of each region.
    areas: Vec<Vec<usize>>,
    regions: Vec<Vec<usize>>,
    home: Vec<(usize, usize)>,
}

fn note(
    world: &World,
    dice: &mut Dice,
    kind: Kind,
    title: String,
    (topic, ending): (&str, &str),
    (region, area, charted): (&str, &str, f32),
    id: String,
) -> SurveyNote {
    let (of, few, many) = kinds(kind);
    let count = few + (dice.roll() * (many - few) as f32).round() as usize;
    let words = matches!(kind, Kind::Decision | Kind::Glossary);
    let stale = if !words && dice.roll() < hot(area) {
        1 + usize::from(dice.roll() < 0.35)
    } else {
        0
    };
    let aside =
        usize::from(!words && matches!(area, "coordinates" | "cards") && dice.roll() < 0.04);
    let planned = if !words && dice.roll() < (1.0 - charted) * 0.35 {
        1 + below(dice, 2)
    } else {
        0
    };
    let mut stars: Vec<SurveyStar> = (0..count)
        .map(|place| {
            let star = *choose(dice, of);
            let names = names(dice, world.language, region, topic, ending);
            let points = !matches!(star, "decision" | "glossary");
            SurveyStar {
                id: format!("star_{}", spell(hash(&format!("{id}:{place}")))),
                kind: star.into(),
                text: sentence(dice, star, topic, ending, &names),
                heading: "Stars".into(),
                state: SkyStarState::Verified,
                base: Some(format!("{:08x}", hash(&format!("{id}:{place}:base")))),
                line: points.then(|| 14 + below(dice, 360) as u32),
                path: points.then(|| names.path.clone()),
                symbol: names.symbol.clone().filter(|_| points),
                renamed_to: None,
                lines: Vec::new(),
            }
        })
        .collect();
    let mut left: Vec<usize> = (0..count)
        .filter(|star| stars[*star].path.is_some())
        .collect();
    let mut mark = |dice: &mut Dice, count: usize, state: SkyStarState| {
        for _ in 0..count.min(left.len()) {
            let star = &mut stars[left.swap_remove(below(dice, left.len()))];
            star.state = state;
            star.line = None;
            match state {
                // The code it is about was renamed: the app knows the new name.
                SkyStarState::Stale if dice.roll() < 0.5 => {
                    star.renamed_to = star.symbol.as_ref().map(|name| format!("{name}_v2"));
                }
                SkyStarState::Pending => {
                    star.path = None;
                    star.symbol = None;
                }
                _ => {}
            }
        }
    };
    mark(dice, aside, SkyStarState::Quarantined);
    mark(dice, stale, SkyStarState::Stale);
    mark(dice, planned, SkyStarState::Pending);
    if dice.roll() < 0.12 {
        mark(dice, 1, SkyStarState::Unverified);
    }
    SurveyNote {
        path: format!("{}/{}.md", directory(kind), joined(&title, "-")),
        id,
        title,
        kind: kind.words().into(),
        region: Some(region.to_owned()),
        stars,
        change: NoteChange::Same,
    }
}

/// A number as the ids of the Sky are written.
fn spell(number: u32) -> String {
    const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut text = String::from("01J");
    for place in 0..7 {
        text.push(char::from(LETTERS[(number >> (place * 5)) as usize & 31]));
    }
    text
}

fn draft(world: &World, count: usize) -> Draft {
    let mut dice = Dice::of(&format!("{}:notes:{count}", world.id));
    let all: Vec<(usize, &str, Area)> = world
        .regions
        .iter()
        .enumerate()
        .flat_map(|(top, (path, areas))| areas.iter().map(move |area| (top, *path, *area)))
        .collect();
    let whole: f32 = all
        .iter()
        .map(|(_, _, (_, weight, charted))| *weight as f32 * (0.18 + charted))
        .sum();
    let mut used = std::collections::HashSet::new();
    let mut draft = Draft {
        notes: Vec::new(),
        kinds: Vec::new(),
        areas: vec![Vec::new(); all.len()],
        regions: vec![Vec::new(); world.regions.len()],
        home: Vec::new(),
    };
    for (index, (top, path, (area, weight, charted))) in all.iter().enumerate() {
        let region = region_path(world, path, area);
        let area = if area.is_empty() {
            path.rsplit('/').next().unwrap_or(path)
        } else {
            area
        };
        let share = *weight as f32 * (0.18 + charted) / whole;
        let many = ((count as f32 * share).round() as usize).max(1);
        for place in 0..many {
            let kind = kind_of(&mut dice, area, place, many);
            let (mut topic, mut ending, mut title) = ("", "", String::new());
            for turn in 0..24 {
                topic = choose(&mut dice, topics(area));
                ending = choose(&mut dice, &ENDINGS);
                title = format!("{topic} {ending}");
                if turn > 4 || used.contains(&title) {
                    title = format!("{title} {}", choose(&mut dice, &DETAILS));
                }
                if !used.contains(&title) {
                    break;
                }
            }
            if !used.insert(title.clone()) {
                title = format!("{title} {}", used.len());
                used.insert(title.clone());
            }
            let number = draft.notes.len();
            let id = format!("con_{}", spell(hash(&format!("{}:{number}", world.id))));
            draft.notes.push(note(
                world,
                &mut dice,
                kind,
                title,
                (topic, ending),
                (&region, area, *charted),
                id,
            ));
            draft.kinds.push(kind);
            draft.areas[index].push(number);
            draft.regions[*top].push(number);
            draft.home.push((index, *top));
        }
    }
    draft
}

fn line_kind(from: Kind, to: Kind) -> &'static str {
    match (from, to) {
        (_, Kind::TestSuite) => "tested-by",
        (_, Kind::Contract) => "contracts",
        (Kind::Decision, _) => "affects",
        _ => "link",
    }
}

/// The Lines: most of them stay near, and some go from one region to another.
fn lines(draft: &mut Draft, dice: &mut Dice) -> Vec<SurveyLine> {
    let all: Vec<usize> = (0..draft.notes.len()).collect();
    let mut lines = Vec::new();
    for from in 0..draft.notes.len() {
        let count = match draft.kinds[from] {
            Kind::Hub => 6 + below(dice, 9),
            Kind::Decision => 2 + below(dice, 3),
            _ => 1 + (dice.roll() * 2.6) as usize,
        };
        let (area, region) = draft.home[from];
        let mut own: Vec<(usize, &'static str)> = Vec::new();
        for _ in 0..count {
            let roll = dice.roll();
            let pool = if roll < 0.66 {
                &draft.areas[area]
            } else if roll < 0.9 {
                &draft.regions[region]
            } else {
                &all
            };
            let to = *choose(dice, pool);
            if to == from || own.iter().any(|(known, _)| *known == to) {
                continue;
            }
            let kind = line_kind(draft.kinds[from], draft.kinds[to]);
            own.push((to, kind));
            lines.push(SurveyLine {
                from: from as u32,
                to: to as u32,
                kind: kind.into(),
            });
        }
        for star in &mut draft.notes[from].stars {
            if !own.is_empty() && dice.roll() < 0.3 {
                let (to, kind) = *choose(dice, &own);
                star.lines.push((kind.to_owned(), to as u32));
            }
        }
    }
    lines
}

/// The public symbols of each folder, and how many have a Star.
fn folders(world: &World) -> Vec<SurveyFolder> {
    let mut all = Vec::new();
    for (path, areas) in world.regions {
        for (area, weight, charted) in *areas {
            let symbols = weight * 23 + hash(area) % 11;
            all.push(SurveyFolder {
                path: region_path(world, path, area),
                symbols,
                charted: (symbols as f32 * charted).round() as u32,
            });
        }
    }
    all
}

fn survey(world: &World, count: usize) -> SkySurvey {
    let mut draft = draft(world, count);
    let mut dice = Dice::of(&format!("{}:lines", world.id));
    let lines = lines(&mut draft, &mut dice);
    let folders = folders(world);
    let whole: u32 = folders.iter().map(|folder| folder.symbols).sum();
    let charted: u32 = folders.iter().map(|folder| folder.charted).sum();
    if world.id == PROJECT
        && let Some(note) = draft.areas[1].get(3)
    {
        // Names as long as people write them.
        draft.notes[*note].title =
            "Migration of the execution timeline to one append-only journal per project and \
             branch, with the old rows kept until the next release"
                .into();
    }
    SkySurvey {
        project_id: world.id.into(),
        branch: None,
        source: SurveySource::Index,
        revision: 1,
        indexing: false,
        coverage: Some(f64::from(charted) / f64::from(whole.max(1))),
        notes: draft.notes,
        lines,
        folders,
        gone: 0,
    }
}

/// The Sky of a branch, as Git keeps it: four notes are new, two changed and one is gone.
fn on_branch(world: &World, mut survey: SkySurvey, branch: &str) -> SkySurvey {
    survey.branch = Some(branch.to_owned());
    survey.source = SurveySource::Git;
    survey.coverage = None;
    if world.id != PROJECT || branch != ZOOM {
        return survey;
    }
    let mut dice = Dice::of(branch);
    let region = "crates/ikore-ui/src/agents_canvas";
    let here: Vec<usize> = (0..survey.notes.len())
        .filter(|note| survey.notes[*note].region.as_deref() == Some(region))
        .collect();
    for (title, topic, ending, kind) in [
        ("Canvas zoom levels", "Canvas", "limits", Kind::Feature),
        ("Zoom anchor", "Zoom", "focus", Kind::Component),
        ("Camera contract", "Canvas", "schema", Kind::Contract),
        ("Zoom shortcuts", "Zoom", "defaults", Kind::TestSuite),
    ] {
        let id = format!("con_{}", spell(hash(title)));
        let area = (region, "agents_canvas", 1.0);
        let mut new = note(
            world,
            &mut dice,
            kind,
            title.into(),
            (topic, ending),
            area,
            id,
        );
        new.change = NoteChange::New;
        for star in &mut new.stars {
            star.state = SkyStarState::Unverified;
            star.line = None;
        }
        let from = survey.notes.len() as u32;
        survey.notes.push(new);
        survey
            .lines
            .extend(here.iter().skip(1).take(2).map(|to| SurveyLine {
                from,
                to: *to as u32,
                kind: "link".into(),
            }));
    }
    for note in here.iter().take(2) {
        survey.notes[*note].change = NoteChange::Changed;
        for star in survey.notes[*note].stars.iter_mut().take(2) {
            star.state = SkyStarState::Unverified;
        }
    }
    survey.gone = 1;
    survey
}

/// An execution that read the Sky, in the demonstration.
struct Read {
    project: &'static str,
    execution: &'static str,
    title: &'static str,
    number: u64,
    pipeline: &'static str,
    /// Name, id and how many notes it read.
    agent: (&'static str, &'static str, usize),
    status: LogRunStatus,
    areas: &'static [&'static str],
    /// How long ago its last read was.
    ago: Ms,
}

const READS: [Read; 9] = [
    Read {
        project: PROJECT,
        execution: RUN,
        title: "Implementation",
        number: 43,
        pipeline: "implementation",
        agent: ("Lince", "tests", 60),
        status: LogRunStatus::Running,
        areas: &["quota", "agent_runtime", "orchestration"],
        ago: 1_200,
    },
    Read {
        project: PROJECT,
        execution: "exec-17",
        title: "Create feature",
        number: 17,
        pipeline: "create-feature",
        agent: ("Ambar", "feature-agent", 6),
        status: LogRunStatus::NeedsYou,
        areas: &["persistence", "orchestration"],
        ago: 21 * MINUTE,
    },
    Read {
        project: PROJECT,
        execution: "exec-3",
        title: "Self-improvement",
        number: 3,
        pipeline: "self-improvement",
        agent: ("Seixo", "reviewer", 5),
        status: LogRunStatus::NeedsYou,
        areas: &["coordinates", "observatory"],
        ago: 3 * HOUR,
    },
    Read {
        project: PROJECT,
        execution: "exec-41",
        title: "Implementation",
        number: 41,
        pipeline: "implementation",
        agent: ("Cobre", "code", 5),
        status: LogRunStatus::Done,
        areas: &["shell", "agents_canvas"],
        ago: DAY + 30 * MINUTE,
    },
    Read {
        project: PROJECT,
        execution: "exec-41",
        title: "Implementation",
        number: 41,
        pipeline: "implementation",
        agent: ("Bruma", "reviewer", 4),
        status: LogRunStatus::Done,
        areas: &["agents_canvas", "settings"],
        ago: DAY + 5 * MINUTE,
    },
    Read {
        project: STORE,
        execution: "exec-store-31",
        title: "PR review",
        number: 31,
        pipeline: "pr-review",
        agent: ("Trevo", "reviewer", 5),
        status: LogRunStatus::Quota,
        areas: &["cards", "refunds"],
        ago: 18 * MINUTE,
    },
    Read {
        project: STORE,
        execution: "exec-store-12",
        title: "Implementation",
        number: 12,
        pipeline: "implementation",
        agent: ("Breu", "reviewer", 4),
        status: LogRunStatus::NeedsYou,
        areas: &["cart"],
        ago: HOUR + 4 * MINUTE,
    },
    Read {
        project: DOCS,
        execution: "exec-docs-9",
        title: "Sync docs",
        number: 9,
        pipeline: "sync-docs",
        agent: ("Orvalho", "docs", 3),
        status: LogRunStatus::Running,
        areas: &["guides"],
        ago: 1_600,
    },
    Read {
        project: PROJECT,
        execution: "exec-4",
        title: "Security review",
        number: 4,
        pipeline: "security-review",
        agent: ("Areia", "reviewer", 4),
        status: LogRunStatus::Done,
        areas: &["git_tool", "llm"],
        ago: DAY + 41 * MINUTE,
    },
];

/// The notes an execution read: the ones with more Lines, and one that fell behind.
fn picks(survey: &SkySurvey, read: &Read) -> Vec<usize> {
    let mut ties = vec![0_u32; survey.notes.len()];
    for line in &survey.lines {
        ties[line.from as usize] += 1;
        ties[line.to as usize] += 1;
    }
    let mut pool: Vec<usize> = (0..survey.notes.len())
        .filter(|note| {
            let region = survey.notes[*note].region.as_deref().unwrap_or_default();
            let area = region.rsplit('/').next().unwrap_or(region);
            read.areas.contains(&area)
        })
        .collect();
    pool.sort_by_key(|note| (std::cmp::Reverse(ties[*note]), *note));
    let count = read.agent.2;
    let mut picks: Vec<usize> = pool.iter().step_by(2).take(count).copied().collect();
    let behind = |note: &usize| {
        let stars = &survey.notes[*note].stars;
        stars.iter().any(|star| star.state == SkyStarState::Stale)
    };
    if read.execution == RUN
        && !picks.iter().any(behind)
        && let Some(note) = pool.iter().copied().find(|note| behind(note))
    {
        picks.insert(3.min(picks.len()), note);
        picks.truncate(count);
    }
    picks
}

fn session(survey: &SkySurvey, read: &Read, now: Ms, reads: usize) -> SkyReader {
    let (agent, agent_id, _) = read.agent;
    let picks = picks(survey, read);
    let shown = reads.min(picks.len());
    let running = read.status == LogRunStatus::Running;
    let between = if running { READS_EVERY } else { 90_000 };
    let marks: Vec<SkyMark> = picks[..shown]
        .iter()
        .enumerate()
        .map(|(place, note)| {
            let note = &survey.notes[*note];
            SkyMark {
                constellation_id: note.id.clone(),
                stars: note
                    .stars
                    .iter()
                    .skip(place % 2)
                    .take(1 + place % 2)
                    .map(|star| star.id.clone())
                    .collect(),
                at_ms: now - read.ago - (shown - 1 - place) as Ms * between,
            }
        })
        .collect();
    SkyReader {
        last_step_ms: marks.last().map_or(0, |mark| mark.at_ms),
        run: LogRun {
            id: format!("{}:{agent_id}", read.execution),
            api: false,
            execution_id: Some(read.execution.into()),
            number: Some(read.number),
            pipeline_id: Some(read.pipeline.into()),
            pipeline: read.title.into(),
            branch: None,
            title: None,
            agent_id: agent_id.into(),
            agent: agent.into(),
            role: None,
            backend: None,
            model: None,
            provider: None,
            status: read.status,
            start_ms: now - read.ago - 12 * MINUTE,
            end_ms: (!running).then(|| now - read.ago),
            exit_code: None,
            error: None,
            tokens: None,
            turn_tokens: Vec::new(),
            cost_usd: None,
            summary: None,
            waits: Vec::new(),
            agent_run_id: None,
        },
        marks,
    }
}

/// The galaxies that were seen, by project and branch.
type Skies = HashMap<(String, Option<String>), Arc<Galaxy>>;

/// The demonstration on screen: the projects are made when they are first seen.
pub(crate) struct Demo {
    count: usize,
    /// The hour it opened, for what goes on.
    opened: Ms,
    /// Notes the agent at work already read.
    reads: usize,
    skies: RefCell<Skies>,
    surveys: RefCell<HashMap<String, SkySurvey>>,
}

impl Demo {
    pub(crate) fn new(count: usize, now: Ms) -> Self {
        Self {
            count,
            opened: now,
            reads: 9,
            skies: RefCell::default(),
            surveys: RefCell::default(),
        }
    }

    fn world(project: &str) -> Option<&'static World> {
        WORLDS.iter().find(|world| world.id == project)
    }

    /// What a survey of this project says, made when it is first asked for.
    fn with_survey<T>(&self, project: &str, read: impl FnOnce(&SkySurvey) -> T) -> Option<T> {
        let world = Self::world(project)?;
        let mut surveys = self.surveys.borrow_mut();
        let known = surveys.entry(project.to_owned()).or_insert_with(|| {
            let count = (self.count as f32 * world.share).round() as usize;
            survey(world, count.max(20))
        });
        Some(read(known))
    }

    /// How a project stands in the list of projects.
    pub(crate) fn standing(&self, project: &str, branches: &[String]) -> Option<SkyStanding> {
        let world = Self::world(project)?;
        self.with_survey(project, |survey| {
            let changed = |branch: &String| {
                let there = on_branch(world, survey.clone(), branch);
                let differ = |note: &&SurveyNote| note.change != NoteChange::Same;
                let notes = there.notes.iter().filter(differ).count() as u32;
                (branch.clone(), notes + there.gone)
            };
            SkyStanding::of(survey.coverage, branches.iter().map(changed).collect())
        })
    }

    fn sessions(&self, survey: &SkySurvey, now: Ms) -> Vec<SkyReader> {
        let mut all: Vec<SkyReader> = READS
            .iter()
            .filter(|read| read.project == survey.project_id)
            .map(|read| {
                let reads = if read.execution == RUN {
                    self.reads
                } else {
                    usize::MAX
                };
                session(survey, read, now, reads)
            })
            .collect();
        // The newest first, as the core answers.
        all.sort_by_key(|session| std::cmp::Reverse(session.run.start_ms));
        all
    }

    /// The galaxy of a project, on its branch or on the one looked at.
    pub(crate) fn galaxy(&self, project: &str, branch: Option<&str>) -> Option<Arc<Galaxy>> {
        let world = Self::world(project)?;
        let branch = branch.filter(|branch| *branch != world.branch);
        let place = (project.to_owned(), branch.map(str::to_owned));
        if let Some(known) = self.skies.borrow().get(&place) {
            return Some(known.clone());
        }
        let survey = self.with_survey(project, SkySurvey::clone)?;
        let sessions = self.sessions(&survey, self.opened);
        // The regions of a branch are the ones of the project: they are not made again.
        let before = branch.and_then(|_| self.galaxy(project, None));
        let survey = match branch {
            Some(branch) => on_branch(world, survey, branch),
            None => survey,
        };
        let charted = super::nav::chart(world.name, survey, sessions, None, before.as_deref());
        let galaxy = charted.galaxy;
        self.skies.borrow_mut().insert(place, galaxy.clone());
        Some(galaxy)
    }

    pub(crate) fn readers(&self, project: &str, now: Ms) -> Vec<Reader> {
        let sessions = self.with_survey(project, |survey| self.sessions(survey, now));
        super::chart::readers(sessions.unwrap_or_default())
    }

    /// The agent at work goes to its next note. True when it did.
    pub(crate) fn go_on(&mut self, now: Ms) -> bool {
        // One more at a time, as a real one does: it never takes back what it read.
        let reads = 9 + ((now - self.opened).max(0) / READS_EVERY) as usize;
        std::mem::replace(&mut self.reads, reads) != reads
    }

    pub(crate) fn record(&self, note: &Note) -> NoteRecord {
        let mut dice = Dice::of(&note.id);
        let folder = note.path.split('/').next().unwrap_or_default();
        let mut commits = vec![
            NoteCommit {
                at_ms: self.opened - below(&mut dice, 20) as Ms * HOUR - 9 * MINUTE,
                author: "Garoa".into(),
                subject: format!("docs(sky): Chart {}", note.title.to_lowercase()),
            },
            NoteCommit {
                at_ms: self.opened - (3 + below(&mut dice, 20) as Ms) * DAY,
                author: "Orvalho".into(),
                subject: format!("docs(sky): Add the {folder} of this area"),
            },
        ];
        if note.stale > 0 {
            commits.insert(
                0,
                NoteCommit {
                    at_ms: self.opened - 34 * MINUTE,
                    author: "Lince".into(),
                    subject: "refactor: Split the retry from the queue".into(),
                },
            );
        }
        let world = WORLDS
            .iter()
            .find(|world| {
                let path = note.stars.iter().find_map(|star| star.path.as_deref());
                path.is_some_and(|path| {
                    world
                        .regions
                        .iter()
                        .any(|(region, _)| path.starts_with(region))
                })
            })
            .unwrap_or(&WORLDS[0]);
        NoteRecord {
            sections: sections(note.kind)
                .iter()
                .map(|&name| name.to_owned())
                .collect(),
            fingerprints: note
                .stars
                .iter()
                .filter(|star| star.path.is_some())
                .map(|star| (star.id.clone(), literal_of(world.language, star)))
                .collect(),
            words: HashMap::new(),
            by_hand: note
                .stars
                .iter()
                .filter(|star| hash(&star.id).is_multiple_of(9))
                .map(|star| star.id.clone())
                .collect(),
            commits,
        }
    }

    pub(crate) fn code(&self, note: &Note, star: &SurveyStar) -> Option<CodeExcerpt> {
        let path = star.path.as_deref()?;
        let language = match path.rsplit('.').next() {
            Some("ts") => Language::TypeScript,
            Some("mdx") => Language::Mdx,
            _ => Language::Rust,
        };
        let there = star.line.is_some();
        let mut middle = literal_of(language, star);
        if !there {
            // The code moved on: the words are other.
            middle = middle
                .replacen("self.", "run.", 1)
                .replacen("pub ", "pub(crate) ", 1);
        }
        let (before, after): ([String; 2], [&str; 2]) = match language {
            Language::Rust => (
                [
                    "    let span = tracing::info_span!(\"run\", id = %run.id);".into(),
                    "    let _guard = span.enter();".into(),
                ],
                ["    self.events.emit(RunEvent::Checked)?;", "    Ok(())"],
            ),
            Language::TypeScript => (
                [
                    "  const span = tracer.startSpan(\"run\");".into(),
                    "  try {".into(),
                ],
                [
                    "    events.emit(\"checked\");",
                    "  } finally { span.end(); }",
                ],
            ),
            Language::Mdx => (
                ["---".into(), format!("title: {}", note.title)],
                ["---", ""],
            ),
        };
        let line = star.line.unwrap_or(41);
        let mut lines: Vec<String> = before.into();
        lines.push(format!("    {middle}"));
        lines.extend(after.map(str::to_owned));
        Some(CodeExcerpt {
            first: line.saturating_sub(2).max(1),
            lines,
            hit: there.then_some(line),
        })
    }
}

fn literal_of(language: Language, star: &SurveyStar) -> String {
    let symbol = star.symbol.as_deref().unwrap_or("page");
    let call = symbol.rsplit("::").next().unwrap_or(symbol).to_owned();
    let names = Names {
        type_name: camel(&call),
        constant: call.to_uppercase(),
        number: 30,
        call,
        path: String::new(),
        symbol: None,
    };
    literal(&star.kind, language, &names)
}

// ------------------------------------------------------------------ the load of a project

/// What the load of the first project would read, by the regions above.
pub(crate) fn counts() -> ChargeCountsV1 {
    let folders = folders(&WORLDS[0]);
    let public: u32 = folders.iter().map(|folder| folder.symbols).sum();
    let without: u32 = folders
        .iter()
        .map(|folder| folder.symbols - folder.charted)
        .sum();
    ChargeCountsV1 {
        eligible_files: 412,
        public_symbols: public,
        symbols_without_star: without,
        regions: folders.len() as u32,
        batches: without.div_ceil(12),
        passes: 1,
        symbols_per_batch: 12,
        excluded: vec![
            ChargeExclusionV1 {
                reason: ExclusionReason::UnsupportedLanguage,
                files: 38,
                examples: vec!["scripts/ci/pilot.sh".into(), "docs/assets/theme.css".into()],
            },
            ChargeExclusionV1 {
                reason: ExclusionReason::TooLarge,
                files: 2,
                examples: vec!["third_party/fonts/table.rs".into()],
            },
            ChargeExclusionV1 {
                reason: ExclusionReason::Ignored,
                files: 9,
                examples: vec!["target/".into(), ".env".into()],
            },
        ],
    }
}

fn estimate(sampled: bool) -> ChargeEstimateV1 {
    let counts = counts();
    let sample = ChargeSampleV1 {
        batches: 2,
        symbols: 24,
        duration_ms: 214_000,
        tokens: Some(41_800),
    };
    let mut left = counts.clone();
    left.symbols_without_star -= sample.symbols;
    ChargeEstimateV1 {
        schema_version: CHARGE_ESTIMATE_SCHEMA_VERSION,
        estimate: sampled.then(|| ChargeEstimateV1::project(&left, &sample)),
        sample: sampled.then_some(sample),
        counts,
    }
}

/// The places of a load a capture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Loading {
    Consent,
    Ready,
    Sample,
    Confirm,
    Stars,
    Quota,
    Paused,
}

/// What a project without a demonstration answers about its Sky.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sky {
    /// There is none yet.
    Nothing,
    /// It is still being read.
    Never,
    Fails,
}

/// The execution the quota holds in [`Loading::Quota`].
pub(crate) const HELD: &str = "exec-charge-31";

fn batch(seq: u32, phase: &str, state: &str) -> ChargeBatchView {
    ChargeBatchView {
        seq,
        phase: phase.into(),
        execution_id: format!("exec-charge-{seq}"),
        symbols: 12,
        state: state.into(),
        tokens: Some(20_900),
        duration_ms: Some(107_000),
    }
}

fn charge(state: ChargeState, batches: Vec<ChargeBatchView>) -> ProjectChargeView {
    ProjectChargeView {
        id: "charge-demo".into(),
        branch_ref: "refs/heads/main".into(),
        head_oid: "0".repeat(40),
        state,
        paused: false,
        pause_reason: None,
        may_exceed_quota: false,
        token_ceiling: None,
        estimate: estimate(state != ChargeState::Sampling),
        note: None,
        batches,
        commits: Vec::new(),
    }
}

fn commit(layer: u8) -> ChargeCommitView {
    ChargeCommitView {
        layer,
        commit_sha: Some("a1b2c3d".into()),
        branch_ref: "refs/heads/main".into(),
        files: 31,
    }
}

/// Answers the buttons of the demonstration without a core, a CLI or a model.
pub(crate) struct DemoBackend {
    state: Mutex<ChargeReading>,
    /// Each reading takes the load a little further, as a real one would go on.
    goes_on: bool,
    sky: Sky,
    /// The checkout is not on the main branch, which a load warns about first (`N264`).
    aside: Option<&'static str>,
    /// How charted its project is, in the list of projects. A Sky with nothing was not measured.
    charted: Option<f64>,
}

fn done<T: Send + 'static>(value: T) -> Reply<T> {
    Box::pin(async move { Ok(value) })
}

impl DemoBackend {
    pub(crate) fn new(loading: Loading, goes_on: bool) -> Self {
        let charge = match loading {
            Loading::Consent | Loading::Ready => None,
            Loading::Sample => Some(charge(
                ChargeState::Sampling,
                vec![
                    batch(0, "sample", "completed"),
                    batch(1, "sample", "running"),
                ],
            )),
            Loading::Confirm => Some(charge(ChargeState::AwaitingConfirmation, Vec::new())),
            Loading::Stars | Loading::Quota | Loading::Paused => {
                let mut charge = charge(
                    ChargeState::Layer2,
                    (0..31)
                        .map(|seq| batch(seq, "layer_2", "completed"))
                        .collect(),
                );
                charge.commits.push(commit(1));
                charge.batches.push(batch(31, "layer_2", "running"));
                if loading == Loading::Paused {
                    charge.paused = true;
                    charge.pause_reason =
                        Some("Your files have changes that are not committed.".into());
                }
                Some(charge)
            }
        };
        Self {
            state: Mutex::new(ChargeReading {
                consent: if loading == Loading::Consent {
                    BrownfieldConsentState::NotDecided
                } else {
                    BrownfieldConsentState::Granted
                },
                count: Some(estimate(false)),
                charge,
            }),
            goes_on,
            sky: Sky::Nothing,
            aside: None,
            charted: None,
        }
    }

    pub(crate) fn with(self, sky: Sky) -> Self {
        Self { sky, ..self }
    }

    #[cfg(test)]
    pub(crate) fn aside(self, branch: &'static str) -> Self {
        Self {
            aside: Some(branch),
            ..self
        }
    }

    #[cfg(test)]
    pub(crate) fn charted(self, part: f64) -> Self {
        Self {
            charted: Some(part),
            ..self
        }
    }

    fn change(&self, change: impl FnOnce(&mut ChargeReading)) {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// One step of a load that only pretends.
fn go_on(charge: &mut ProjectChargeView) {
    if charge.paused {
        return;
    }
    let count = charge.batches.len() as u32;
    match charge.state {
        ChargeState::Sampling if count < 2 => {
            charge.batches.push(batch(count, "sample", "completed"));
        }
        ChargeState::Sampling => {
            charge.state = ChargeState::AwaitingConfirmation;
            charge.estimate = estimate(true);
        }
        ChargeState::Layer1 => {
            charge.commits.push(commit(1));
            charge.state = ChargeState::Layer2;
            charge.batches.clear();
        }
        ChargeState::Layer2 => {
            let left = charge.estimate.estimate.as_ref();
            let left = left.map_or(0, |rest| rest.remaining_symbols);
            if count * 12 >= left {
                charge.commits.push(commit(2));
                charge.state = ChargeState::Layer3;
                charge.batches.clear();
            } else {
                let more = (count..count + 9).map(|seq| batch(seq, "layer_2", "completed"));
                charge.batches.extend(more);
            }
        }
        ChargeState::Layer3 => {
            charge.commits.push(commit(3));
            charge.state = ChargeState::Layer4;
        }
        ChargeState::Layer4 | ChargeState::Review => {
            charge.commits.push(commit(4));
            charge.state = ChargeState::Done;
        }
        ChargeState::AwaitingConfirmation | ChargeState::Done | ChargeState::Stopped => {}
    }
}

impl ObservatoryBackend for DemoBackend {
    fn survey(&self, project: String, branch: Option<String>) -> Reply<SkySurvey> {
        match self.sky {
            Sky::Nothing => done(SkySurvey {
                project_id: project,
                branch,
                ..Default::default()
            }),
            Sky::Never => Box::pin(std::future::pending()),
            Sky::Fails => Box::pin(async {
                Err("The index of this project is held by another window of the app.".into())
            }),
        }
    }

    fn standing(
        &self,
        project: String,
        branches: Vec<String>,
        _: Option<SkyStanding>,
    ) -> Reply<SkyStanding> {
        if project != PROJECT {
            // The folder of the project is not there any more.
            return Box::pin(async { Err("The project could not be read.".into()) });
        }
        let notes = u32::from(self.charted.is_some());
        let changed = branches.into_iter().map(|branch| (branch, notes));
        done(SkyStanding::of(self.charted, changed.collect()))
    }

    fn reading(&self, _: String, _: String) -> Reply<Vec<SkyReader>> {
        done(Vec::new())
    }

    fn record(&self, _: String, _: String, _: Option<String>) -> Reply<NoteRecord> {
        done(NoteRecord::default())
    }

    fn code(
        &self,
        _: String,
        _: String,
        _: Option<u32>,
        _: Option<String>,
    ) -> Reply<Option<CodeExcerpt>> {
        done(None)
    }

    fn charge(&self, _: String) -> Reply<ChargeReading> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let reading = state.clone();
        if self.goes_on
            && let Some(charge) = &mut state.charge
        {
            go_on(charge);
        }
        done(reading)
    }

    fn start_charge(&self, _: String, accept_branch: bool) -> Reply<ChargeStartOutcome> {
        if let Some(branch) = self.aside.filter(|_| !accept_branch) {
            return done(ChargeStartOutcome::NeedsBranchConfirmation {
                branch: branch.into(),
                main: "main".into(),
            });
        }
        self.change(|state| {
            state.consent = BrownfieldConsentState::Granted;
            state.charge = Some(charge(ChargeState::Sampling, Vec::new()));
        });
        done(ChargeStartOutcome::Started {
            charge_id: "charge-demo".into(),
            estimate: estimate(false),
        })
    }

    fn choose(
        &self,
        project: String,
        choice: OnboardingChoice,
        accept_branch: bool,
    ) -> Reply<Option<ChargeStartOutcome>> {
        if self.aside.is_none() || accept_branch {
            self.change(|state| {
                state.consent = if choice == OnboardingChoice::DoNotMap {
                    BrownfieldConsentState::Declined
                } else {
                    BrownfieldConsentState::Granted
                };
            });
        }
        if choice != OnboardingChoice::WholeProjectNow {
            return done(None);
        }
        let started = self.start_charge(project, accept_branch);
        Box::pin(async move { started.await.map(Some) })
    }

    fn act_on_charge(&self, _: String, act: ChargeAct) -> Reply<()> {
        self.change(|state| {
            let Some(charge) = &mut state.charge else {
                return;
            };
            match act {
                ChargeAct::Confirm => {
                    charge.state = ChargeState::Layer1;
                    charge.batches.clear();
                }
                ChargeAct::Pause => {
                    charge.paused = true;
                    charge.pause_reason = Some("You paused it.".into());
                }
                ChargeAct::Resume => charge.paused = false,
                ChargeAct::Stop => charge.state = ChargeState::Stopped,
                ChargeAct::Limits {
                    may_exceed_quota,
                    token_ceiling,
                } => {
                    charge.may_exceed_quota = may_exceed_quota;
                    charge.token_ceiling = token_ceiling;
                }
            }
        });
        done(())
    }

    fn chart(&self, _: String) -> Reply<ChartStart> {
        done(ChartStart::Started {
            execution_id: "exec-chart-demo".into(),
            symbols: 12,
        })
    }

    fn repair(&self, _: String, _: String) -> Reply<Option<String>> {
        done(Some("exec-repair-demo".into()))
    }
}

/// What the files of a Sky wait for, some of each.
pub(crate) fn waits() -> ikore_core::sky_ui::SkyProjectOverview {
    use ikore_core::sky_ui::{
        SkyBlockedJournalTargetView, SkyBlockedJournalView, SkyCoverageView, SkyHumanEditAction,
        SkyHumanEditNoticeView, SkyProjectOverview, SkyPublicationReceiptView,
    };
    SkyProjectOverview {
        project_id: PROJECT.into(),
        revision: 1,
        is_indexing: false,
        is_git_repo: true,
        current_branch: Some("main".into()),
        coverage: SkyCoverageView {
            overall_fraction: Some(0.5),
            ui_label: "Sky: 50% charted".into(),
            by_region: Vec::new(),
            guidance_message: String::new(),
        },
        constellations: Vec::new(),
        blocked_journals: vec![SkyBlockedJournalView {
            scope_label: "Project".into(),
            is_nebula: false,
            observatory_root: "observatory".into(),
            tx_id: "tx-demo".into(),
            operation_kind: None,
            phase: None,
            blocked_reason: "A file changed on the disk after a write that was interrupted.".into(),
            can_restore_previous: true,
            targets: vec![SkyBlockedJournalTargetView {
                display_path: "features/quota-reset-window.md".into(),
                disk_state_label: "changed by something else".into(),
                is_third_revision: true,
            }],
        }],
        unbound_receipts: vec![SkyPublicationReceiptView {
            publication_id: "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".into(),
            branch_ref: "main".into(),
            paths: vec!["observatory/features/quota-reset-window.md".into()],
        }],
        human_edit_notices: vec![SkyHumanEditNoticeView {
            notice_id: 1,
            constellation_path: "contracts/envelope-schema.md".into(),
            workspace_relative_path: "observatory/contracts/envelope-schema.md".into(),
            affected_stars: vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".into()],
            plain_english_summary: "The line that links this Star to the code appears more than \
                                    once in the file, so Ikore can't tell which one."
                .into(),
            include_first_time_orientation_card: false,
            orientation_card_text: None,
            actions: vec![
                SkyHumanEditAction::OpenFile,
                SkyHumanEditAction::FixWithCompanion,
                SkyHumanEditAction::Revert,
            ],
            editor_error_lines: vec![16],
            persistent_red_banner: false,
            auto_opened_file: false,
            incident_revision_hash: "a".repeat(64),
            primary_star_id: Some("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".into()),
            primary_error_code: Some("fp_not_unique".into()),
        }],
        head_watcher_notices: Vec::new(),
        git_import_reports: Vec::new(),
        constellation_conflicts: Vec::new(),
        star_metadata_conflicts: Vec::new(),
        duplicate_star_ids: Vec::new(),
    }
}

impl AppModel {
    /// The Sky of the prototype on the screen, over the demonstration project.
    pub(crate) fn seed_observatory_demo(
        &mut self,
        count: usize,
        loading: Loading,
        cx: &mut Context<Self>,
    ) {
        let now = self.observatory_v4.now();
        let goes_on = self.observatory_v4.fixed_now.is_none();
        let state = &mut self.observatory_v4;
        state.demo = Some(Demo::new(count, now));
        state.backend = Some(Arc::new(DemoBackend::new(loading, goes_on)));
        state.project_id = None;
        state.galaxy = None;
        state.loaded = true;
        state.charge = Default::default();
        self.own_observatory(cx);
        self.read_charge(cx);
        cx.notify();
    }
}
