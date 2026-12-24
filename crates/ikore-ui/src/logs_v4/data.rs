//! What the `Logs` screen shows, worked out from what the host read (`N207`): the runs, their
//! blocks, the patterns that put like events together, and the numbers of the histogram. Pure:
//! nothing here draws, waits or calls a model.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ikore_core::host::timeline::TimelineEventKind;
use ikore_core::persistence_service::{
    LogEvent, LogRun, LogRunStatus, LogStep, LogsReading, WaitFor,
};
use ikore_core::terminals::{ActionStatus, ToolKind};
use serde_json::{Value, json};

use crate::pulsations_v4::history::{DAY, HOUR, MINUTE, Ms, SECOND, duration};
use crate::pulsations_v4::timeline::clock;

/// The window of the explorer (`R34`).
pub(crate) const WEEK: Ms = 7 * DAY;
/// A `cargo` command this long is a warning (`R35`).
const SLOW_COMMAND: Ms = 80 * SECOND;
/// Output longer than this is folded to its start, its failures and its end (`R41`).
pub(crate) const BIG_OUTPUT: usize = 60;
const HEAD_LINES: usize = 4;
const TAIL_LINES: usize = 6;
const FAILURE_LINES: usize = 40;

/// How bad an event is, the worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) enum Level {
    #[default]
    Info,
    Wait,
    Warn,
    Quota,
    Refused,
    Error,
}

impl Level {
    pub(crate) const ALL: [Self; 6] = [
        Self::Info,
        Self::Wait,
        Self::Warn,
        Self::Quota,
        Self::Refused,
        Self::Error,
    ];

    /// What `Problems` shows (`R34`): waiting for you is not a problem (`R35`).
    pub(crate) fn is_problem(self) -> bool {
        matches!(self, Self::Error | Self::Refused | Self::Quota | Self::Warn)
    }

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Wait => "waiting",
            Self::Warn => "warning",
            Self::Quota => "quota",
            Self::Refused => "refused",
            Self::Error => "error",
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// The five tracks of the tape (`R37`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Track {
    #[default]
    Talk,
    Tools,
    Commands,
    Files,
    Sky,
}

impl Track {
    pub(crate) const ALL: [Self; 5] = [
        Self::Talk,
        Self::Tools,
        Self::Commands,
        Self::Files,
        Self::Sky,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Talk => "conversation",
            Self::Tools => "tools",
            Self::Commands => "commands",
            Self::Files => "files",
            Self::Sky => "Sky and MCP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Kind {
    #[default]
    Message,
    Request,
    Answer,
    Read,
    Search,
    Subagent,
    Web,
    Plan,
    Tool,
    Edit,
    Delivered,
    Command,
    Output,
    Refused,
    Sky,
    Mcp,
    Compaction,
    ApiError,
    Error,
    Notice,
    Quota,
    Wait,
}

impl Kind {
    pub(crate) fn track(self) -> Track {
        match self {
            Self::Read | Self::Search | Self::Subagent | Self::Web | Self::Plan | Self::Tool => {
                Track::Tools
            }
            Self::Edit | Self::Delivered => Track::Files,
            Self::Command | Self::Output | Self::Refused => Track::Commands,
            Self::Sky | Self::Mcp => Track::Sky,
            _ => Track::Talk,
        }
    }

    /// The name over the panel of a block.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Message => "Message",
            Self::Request => "Request of the app",
            Self::Answer => "You",
            Self::Read => "Read",
            Self::Search => "Code search",
            Self::Subagent => "Subagent",
            Self::Web => "Web",
            Self::Plan => "Plan",
            Self::Tool => "Tool",
            Self::Edit => "File",
            Self::Delivered => "Delivery",
            Self::Command => "Command",
            Self::Output => "Output",
            Self::Refused => "Permission",
            Self::Sky => "Sky",
            Self::Mcp => "MCP",
            Self::Compaction => "Compaction",
            Self::ApiError => "API error",
            Self::Error => "Error",
            Self::Notice => "Notice",
            Self::Quota => "Quota",
            Self::Wait => "Waiting",
        }
    }
}

/// The colour of a line of output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tone {
    #[default]
    Plain,
    Muted,
    Good,
    Bad,
    Warn,
    Prompt,
    /// The line a diff added.
    Added,
    /// The line a diff removed.
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

impl Line {
    pub(crate) fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// What a block shows when it is open.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum Body {
    #[default]
    None,
    Text(String),
    /// Code, output or a list, in the letters of a terminal.
    Lines(Vec<Line>),
    /// Output too long to show: what matters of it, and all of it for the panel (`R41`).
    Big(Big),
    Refused {
        why: String,
        advice: String,
    },
    Wait {
        open: bool,
    },
    /// What the Sky answered with.
    Notes(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Big {
    pub(crate) head: Vec<Line>,
    /// Lines left out between the head and the failures or the tail.
    pub(crate) skipped: usize,
    pub(crate) failures: Vec<Line>,
    pub(crate) tail: Vec<Line>,
    /// Shared with the list that draws only what is on screen.
    pub(crate) all: Arc<Vec<Line>>,
}

impl Big {
    /// The lines the block shows, with a gap where lines were left out.
    pub(crate) fn shown(&self) -> Vec<Line> {
        let mut lines = self.head.clone();
        if self.skipped > 0 {
            lines.push(Line::new(
                format!("… {} lines not shown …", grouped(self.skipped as u64)),
                Tone::Muted,
            ));
        }
        lines.extend(self.failures.iter().cloned());
        lines.extend(self.tail.iter().cloned());
        lines
    }
}

/// One thing a run did.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Block {
    pub(crate) kind: Kind,
    pub(crate) level: Level,
    pub(crate) at: Ms,
    pub(crate) span: Ms,
    pub(crate) title: String,
    /// Small words beside the title.
    pub(crate) sub: Option<String>,
    /// What stands at the right of the line.
    pub(crate) meta: String,
    pub(crate) body: Body,
    /// What was asked of the tool, as JSON.
    pub(crate) input: Option<String>,
    /// The events behind it, in the app's format.
    pub(crate) raw: String,
    pub(crate) exit: Option<i32>,
    /// The turn it belongs to, the first being 1.
    pub(crate) turn: u32,
    /// Files it read or wrote.
    pub(crate) files: Vec<String>,
    /// What changes in like events is written as `{}`.
    pub(crate) pattern: Option<(String, Vec<String>)>,
    /// Stable inside its run.
    pub(crate) key: u64,
}

impl Block {
    /// Errors, refusals, quota and open waits come open (`R39`).
    pub(crate) fn opens_by_itself(&self) -> bool {
        match self.level {
            Level::Error | Level::Refused => true,
            // A wait or a quota opens only while it goes on.
            Level::Quota | Level::Wait => self.meta == "waiting",
            _ => false,
        }
    }

    pub(crate) fn has_body(&self) -> bool {
        !matches!(self.body, Body::None)
    }

    /// A call with no result yet, or a wait nobody ended: in a live run it goes on now.
    pub(crate) fn goes_on(&self) -> bool {
        matches!(self.meta.as_str(), "running" | "waiting")
    }

    /// Whether the text of the search is in what the line says.
    pub(crate) fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || has(&self.title, query)
            || has(&self.meta, query)
            || self.files.iter().any(|file| has(file, query))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Turn {
    pub(crate) number: u32,
    pub(crate) start: Ms,
    pub(crate) end: Ms,
    /// `None` when the CLI did not say.
    pub(crate) tokens: Option<u64>,
}

/// One log: the run of an agent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Run {
    pub(crate) data: LogRun,
    pub(crate) blocks: Vec<Block>,
    pub(crate) turns: Vec<Turn>,
    /// Which run of the same agent in the same execution this is, from 1, and of how many.
    pub(crate) attempt: u32,
    pub(crate) of: u32,
    /// The whole content was read.
    pub(crate) whole: bool,
}

impl Run {
    pub(crate) fn cli(&self) -> String {
        if self.data.api {
            return "API".into();
        }
        self.data
            .backend
            .clone()
            .unwrap_or_else(|| "terminal".into())
    }

    pub(crate) fn model(&self) -> String {
        self.data
            .model
            .clone()
            .or_else(|| self.data.provider.clone())
            .unwrap_or_else(|| "default model".into())
    }

    /// `Implementation #38`; a session on its own is named after where it came from.
    pub(crate) fn execution(&self) -> String {
        match self.data.number {
            Some(number) => format!("{} #{number}", self.data.pipeline),
            None => self.data.pipeline.clone(),
        }
    }

    /// `Implementation #38 · run 2 of 2` (`R33`, `N220`).
    pub(crate) fn label(&self) -> String {
        if self.of > 1 {
            format!("{} · run {} of {}", self.execution(), self.attempt, self.of)
        } else {
            self.execution()
        }
    }

    pub(crate) fn title(&self) -> String {
        format!("{} · {}", self.data.agent, self.label())
    }

    /// Still going at `now`.
    pub(crate) fn live(&self) -> bool {
        self.data.end_ms.is_none()
            && matches!(
                self.data.status,
                LogRunStatus::Running
                    | LogRunStatus::Queued
                    | LogRunStatus::NeedsYou
                    | LogRunStatus::Quota
            )
    }

    /// Where the run ends on the tape.
    pub(crate) fn end(&self, now: Ms) -> Ms {
        match self.data.end_ms {
            Some(end) => end.max(self.data.start_ms),
            None if self.live() => now.max(self.data.start_ms),
            None => self
                .blocks
                .last()
                .map_or(self.data.start_ms, |block| block.at + block.span),
        }
    }

    pub(crate) fn lasted(&self, now: Ms) -> Ms {
        (self.end(now) - self.data.start_ms).max(0)
    }

    /// Where a turn ends: the last one of a live run goes on while a step of it does.
    pub(crate) fn turn_end(&self, turn: &Turn, now: Ms) -> Ms {
        let goes_on = self.live()
            && self.turns.last().map(|last| last.number) == Some(turn.number)
            && self
                .blocks
                .iter()
                .any(|block| block.turn == turn.number && block.goes_on());
        if goes_on { now } else { turn.end.min(now) }
    }

    /// Whether a step still runs, or still waits for someone, in a run that goes on.
    pub(crate) fn going(&self, block: &Block) -> bool {
        self.live() && block.goes_on()
    }

    /// How long a step has taken: what still goes on in a live run lasts until now.
    pub(crate) fn span_of(&self, block: &Block, now: Ms) -> Ms {
        if !self.live() {
            return block.span;
        }
        let passed = (now - block.at).max(0);
        if self.going(block) {
            passed
        } else {
            block.span.min(passed)
        }
    }

    /// Where the time went: what took the longest, each thing once with all of its time.
    pub(crate) fn longest(&self, now: Ms) -> Vec<(String, Ms, Level)> {
        let mut steps: Vec<(String, Ms, Level)> = Vec::new();
        let mut known: HashMap<&str, usize> = HashMap::new();
        for block in self.blocks.iter().filter(|b| b.kind != Kind::Request) {
            let words = match block.kind {
                Kind::Message => "thinking and writing",
                _ => block.title.as_str(),
            };
            let span = self.span_of(block, now);
            if let Some(step) = known.get(words).and_then(|at| steps.get_mut(*at)) {
                step.1 += span;
                step.2 = step.2.max(block.level);
            } else {
                known.insert(words, steps.len());
                steps.push((words.to_owned(), span, block.level));
            }
        }
        steps.sort_by_key(|step| std::cmp::Reverse(step.1));
        steps.truncate(4);
        steps
    }

    pub(crate) fn tokens(&self) -> Option<u64> {
        self.data.tokens.map(|tokens| tokens.total)
    }

    /// The last thing it said or did, for the lists.
    pub(crate) fn doing(&self) -> String {
        self.blocks
            .iter()
            .rev()
            .find(|block| block.kind != Kind::Request)
            .map_or_else(|| "starting".into(), |block| block.title.clone())
    }
}

/// Where an event of the explorer is: the run and the block in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Spot {
    pub(crate) run: usize,
    pub(crate) block: usize,
}

/// Everything that was read, in the shape the screen uses.
#[derive(Debug, Clone, Default)]
pub(crate) struct Book {
    /// The oldest first.
    pub(crate) runs: Vec<Run>,
    by_id: HashMap<String, usize>,
    /// Every block of every run, the newest first.
    pub(crate) events: Vec<Spot>,
    pub(crate) truncated: bool,
}

impl Book {
    pub(crate) fn new(reading: &LogsReading) -> Self {
        let mut by_run: HashMap<&str, Vec<&LogEvent>> = HashMap::new();
        for event in &reading.events {
            by_run.entry(&event.run_id).or_default().push(event);
        }
        let mut runs: Vec<Run> = reading
            .runs
            .iter()
            .map(|data| {
                let events = by_run.remove(data.id.as_str()).unwrap_or_default();
                let blocks = blocks_of(data, &events, None, false);
                Run {
                    turns: Vec::new(),
                    data: data.clone(),
                    blocks,
                    attempt: 1,
                    of: 1,
                    whole: false,
                }
            })
            .collect();
        for run in &mut runs {
            run.turns = turns_of(&run.data, &mut run.blocks);
        }
        number_attempts(&mut runs);
        let mut book = Self {
            by_id: runs
                .iter()
                .enumerate()
                .map(|(index, run)| (run.data.id.clone(), index))
                .collect(),
            runs,
            events: Vec::new(),
            truncated: reading.truncated,
        };
        book.index_events();
        book
    }

    pub(crate) fn index_events(&mut self) {
        let mut events: Vec<(Ms, Spot)> = self
            .runs
            .iter()
            .enumerate()
            .flat_map(|(run, of)| {
                of.blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, block)| block.kind != Kind::Request)
                    .map(move |(block, at)| (at.at, Spot { run, block }))
            })
            .collect();
        events.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.run.cmp(&a.1.run)));
        self.events = events.into_iter().map(|(_, spot)| spot).collect();
    }

    pub(crate) fn run(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub(crate) fn block(&self, spot: Spot) -> Option<&Block> {
        self.runs.get(spot.run)?.blocks.get(spot.block)
    }

    /// Replaces the blocks of a run with the ones of its whole content.
    pub(crate) fn fill(
        &mut self,
        id: &str,
        events: &[LogEvent],
        prompt: Option<&str>,
    ) -> Option<usize> {
        let index = self.run(id)?;
        let run = &mut self.runs[index];
        let events: Vec<&LogEvent> = events.iter().collect();
        run.blocks = blocks_of(&run.data, &events, prompt, true);
        run.turns = turns_of(&run.data, &mut run.blocks);
        run.whole = true;
        self.index_events();
        Some(index)
    }

    /// The runs of one agent, the oldest first: the strip at the top of a run (`R43`).
    pub(crate) fn of_agent(&self, agent_id: &str) -> Vec<usize> {
        self.runs
            .iter()
            .enumerate()
            .filter(|(_, run)| run.data.agent_id == agent_id)
            .map(|(index, _)| index)
            .collect()
    }

    /// The run of an execution to open: of the agent working in it now, or of the last that did
    /// (`R42`).
    pub(crate) fn of_execution(&self, execution: &str) -> Option<usize> {
        let mine = || {
            self.runs
                .iter()
                .enumerate()
                .filter(|(_, run)| run.data.execution_id.as_deref() == Some(execution))
        };
        mine()
            .rfind(|(_, run)| run.live())
            .or_else(|| mine().max_by_key(|(_, run)| run.data.end_ms.unwrap_or(run.data.start_ms)))
            .map(|(index, _)| index)
    }

    #[cfg(test)]
    pub(crate) fn problems(&self) -> usize {
        self.events
            .iter()
            .filter(|spot| {
                self.block(**spot)
                    .is_some_and(|block| block.level.is_problem())
            })
            .count()
    }

    pub(crate) fn live_runs(&self) -> Vec<usize> {
        self.runs
            .iter()
            .enumerate()
            .filter(|(_, run)| run.live())
            .map(|(index, _)| index)
            .rev()
            .collect()
    }
}

/// `run 2 of 3`: the runs of one agent in one execution, in order (`N220`).
fn number_attempts(runs: &mut [Run]) {
    let mut seen: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (index, run) in runs.iter().enumerate() {
        if let Some(execution) = &run.data.execution_id {
            seen.entry((execution.clone(), run.data.agent_id.clone()))
                .or_default()
                .push(index);
        }
    }
    for indices in seen.into_values() {
        let of = indices.len() as u32;
        for (attempt, index) in indices.into_iter().enumerate() {
            runs[index].attempt = attempt as u32 + 1;
            runs[index].of = of;
        }
    }
}

/// A turn begins with the request and with each thing said after the tools (`R37`).
fn turns_of(data: &LogRun, blocks: &mut [Block]) -> Vec<Turn> {
    let talks = |kind: Kind| matches!(kind, Kind::Message | Kind::Answer);
    let mut turns: Vec<Turn> = Vec::new();
    let mut tools_since = false;
    for block in blocks.iter_mut() {
        let starts = turns.is_empty() || (talks(block.kind) && tools_since);
        if starts {
            tools_since = false;
            turns.push(Turn {
                number: turns.len() as u32 + 1,
                start: block.at,
                end: block.at,
                tokens: None,
            });
        }
        tools_since |= !talks(block.kind) && block.kind != Kind::Request;
        let Some(turn) = turns.last_mut() else {
            continue;
        };
        block.turn = turn.number;
        turn.end = turn.end.max(block.at + block.span);
    }
    for turn in &mut turns {
        turn.tokens = data
            .turn_tokens
            .get(turn.number as usize - 1)
            .copied()
            .flatten();
    }
    turns
}

// ------------------------------------------------------------------ events to blocks

/// The part of a call after the name of its tool.
fn target_of<'a>(summary: &'a str, name: &str) -> &'a str {
    summary
        .strip_prefix(name)
        .map(|rest| rest.trim_start())
        .and_then(|rest| rest.strip_prefix('·'))
        .map_or_else(
            || summary.split_once(" · ").map_or("", |(_, target)| target),
            str::trim,
        )
}

pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// `4,812`.
pub(crate) fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `1 failure`, `4 failures`.
pub(crate) fn counted(number: u64, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        grouped(number),
        if number == 1 { one } else { many }
    )
}

/// The colour a line of output deserves.
pub(crate) fn tone_of(line: &str) -> Tone {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with("FAIL")
        || lower.starts_with("error")
        || lower.starts_with("assertion")
        || lower.starts_with("panicked")
        || lower.contains("' panicked at ")
        || lower.starts_with("left:")
        || lower.starts_with("right:")
        || trimmed.starts_with('✗')
    {
        Tone::Bad
    } else if lower.starts_with("warning") {
        Tone::Warn
    } else if trimmed.starts_with("PASS")
        || trimmed.starts_with('✓')
        || lower.starts_with("finished")
    {
        Tone::Good
    } else if trimmed.starts_with("────")
        || trimmed.starts_with("Compiling")
        || trimmed.starts_with("Checking")
        || trimmed.starts_with("Running")
    {
        Tone::Muted
    } else {
        Tone::Plain
    }
}

fn lines_of(text: &str) -> Vec<Line> {
    text.lines()
        .map(|line| Line::new(line, tone_of(line)))
        .collect()
}

/// The start, the failures and the end of a long output (`R41`).
pub(crate) fn fold(all: Vec<Line>) -> Body {
    if all.len() <= BIG_OUTPUT {
        return Body::Lines(all);
    }
    let head: Vec<Line> = all[..HEAD_LINES].to_vec();
    let tail_from = all.len() - TAIL_LINES;
    let failures: Vec<Line> = all[HEAD_LINES..tail_from]
        .iter()
        .filter(|line| line.tone == Tone::Bad)
        .take(FAILURE_LINES)
        .cloned()
        .collect();
    let skipped = all.len() - HEAD_LINES - TAIL_LINES - failures.len();
    Body::Big(Big {
        head,
        skipped,
        failures,
        tail: all[tail_from..].to_vec(),
        all: Arc::new(all),
    })
}

/// How many tests of a run failed, from the summary a test runner prints.
pub(crate) fn failed_tests(output: &str) -> Option<u64> {
    let number_before = |line: &str, word: &str| {
        let at = line.find(word)?;
        line[..at]
            .split_whitespace()
            .last()
            .and_then(|number| number.parse::<u64>().ok())
    };
    output.lines().rev().find_map(|line| {
        let summary = line.contains("tests run:") || line.contains("test result:");
        summary
            .then(|| number_before(line, " failed"))
            .flatten()
            .filter(|failed| *failed > 0)
    })
}

/// Digits become `{}`, each with its value.
fn template(text: &str) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut values = Vec::new();
    let mut number = String::new();
    let flush = |number: &mut String, out: &mut String, values: &mut Vec<String>| {
        if !number.is_empty() {
            values.push(std::mem::take(number));
            out.push_str("{}");
        }
    };
    for letter in text.chars() {
        if letter.is_ascii_digit() {
            number.push(letter);
        } else {
            flush(&mut number, &mut out, &mut values);
            out.push(letter);
        }
    }
    flush(&mut number, &mut out, &mut values);
    (out, values)
}

/// The first two words of a command: what like commands share.
fn command_head(command: &str) -> String {
    command
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

fn pattern_of(block: &Block, cli: &str, output: &str) -> Option<(String, Vec<String>)> {
    let one = |text: &str, value: String| Some((text.to_owned(), vec![value]));
    match block.kind {
        Kind::Command if block.level == Level::Error => {
            let head = command_head(&block.title);
            match failed_tests(output) {
                Some(failed) => {
                    Some(("{}: {} tests failed".into(), vec![head, failed.to_string()]))
                }
                None => Some((
                    "{} exited with {}".into(),
                    vec![head, block.exit.unwrap_or(1).to_string()],
                )),
            }
        }
        Kind::Command if block.level == Level::Warn => Some((
            "slow command: {} took {}".into(),
            vec![command_head(&block.title), duration(block.span)],
        )),
        Kind::Command => one("{}: ok", command_head(&block.title)),
        Kind::Refused => one(
            "permission refused: {}",
            block
                .title
                .strip_prefix("Permission refused: ")
                .unwrap_or(&block.title)
                .to_owned(),
        ),
        Kind::Quota => one(
            "{} account quota ran out; the CLI came back by itself",
            cli.to_owned(),
        ),
        Kind::Compaction => Some(("context compacted to fit".into(), Vec::new())),
        Kind::ApiError | Kind::Error | Kind::Notice => Some(template(&block.title)),
        Kind::Read => one("read {}", file_name(block.files.first()?).to_owned()),
        Kind::Edit => one("edited {}", file_name(block.files.first()?).to_owned()),
        Kind::Sky => Some(("searched the Sky".into(), Vec::new())),
        Kind::Delivered => one(
            "delivered {}",
            block.title.trim_start_matches("Delivered ").to_owned(),
        ),
        _ => None,
    }
}

fn raw_of(events: &[&LogEvent]) -> String {
    let list: Vec<Value> = events
        .iter()
        .map(|event| {
            json!({
                "type": event.kind,
                "at": event.at_ms,
                "text": clip(&event.text, 2_000),
                "step": event.step,
                "source": event.source,
                "data": event.data,
            })
        })
        .collect();
    let value = if list.len() == 1 {
        list.into_iter().next().unwrap_or_default()
    } else {
        Value::Array(list)
    };
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

fn first_line(text: &str) -> String {
    clip(
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default(),
        240,
    )
}

fn call_block(
    call: &LogEvent,
    result: Option<&LogEvent>,
    tool: ToolKind,
    name: &str,
    full: bool,
) -> Block {
    let summary = first_line(&call.text);
    let target = target_of(&summary, name).to_owned();
    let (kind, title) = match tool {
        ToolKind::Shell => (Kind::Command, target.clone()),
        ToolKind::Read | ToolKind::List => (Kind::Read, format!("Read {target}")),
        ToolKind::Search => (Kind::Search, format!("Searched {target} in the code")),
        ToolKind::Write | ToolKind::Edit => (Kind::Edit, format!("Edited {}", file_name(&target))),
        ToolKind::Web => (Kind::Web, format!("Web: {target}")),
        ToolKind::Plan => (Kind::Plan, "Updated its plan".to_owned()),
        ToolKind::Task => (Kind::Subagent, format!("Subagent: {target}")),
        ToolKind::Mcp => {
            let sky = name.contains("sky") || name.starts_with("mcp:ikore.");
            let tool = name.trim_start_matches("mcp:");
            if sky {
                (Kind::Sky, sky_words(tool))
            } else {
                (Kind::Mcp, format!("MCP: {tool}"))
            }
        }
        ToolKind::Other => (Kind::Tool, name.to_owned()),
    };
    let title = if title.trim().is_empty() || title.ends_with(' ') {
        name.to_owned()
    } else {
        title
    };
    let files = match tool {
        ToolKind::Read | ToolKind::Write | ToolKind::Edit if !target.is_empty() => {
            vec![target.clone()]
        }
        _ => Vec::new(),
    };

    let (mut status, mut exit, mut lines, mut took) = (None, None, None, None);
    if let Some(LogStep::Result {
        status: how,
        exit_code,
        lines: count,
        duration_ms,
        ..
    }) = result.and_then(|result| result.step.as_ref())
    {
        status = Some(*how);
        exit = *exit_code;
        lines = *count;
        took = duration_ms.and_then(|ms| Ms::try_from(ms).ok());
    }
    let span = took
        .or_else(|| result.map(|result| (result.at_ms - call.at_ms).max(0)))
        .unwrap_or(0);
    let failed = matches!(status, Some(ActionStatus::Error)) || exit.is_some_and(|code| code != 0);
    let level = match status {
        Some(ActionStatus::Denied) => Level::Refused,
        _ if failed => Level::Error,
        _ if kind == Kind::Command && span > SLOW_COMMAND && title.starts_with("cargo") => {
            Level::Warn
        }
        _ => Level::Info,
    };

    let output = result.map_or("", |result| {
        result.excerpt.as_deref().unwrap_or(&result.text)
    });
    let failures = failed_tests(output);
    let mut meta = Vec::new();
    if result.is_none() {
        meta.push("running".to_owned());
    }
    if kind == Kind::Command && result.is_some() {
        meta.push(duration(span));
        if let Some(code) = exit {
            meta.push(format!("exit {code}"));
        }
        if let Some(failed) = failures {
            meta.push(counted(failed, "failure", "failures"));
        }
    } else if let Some(lines) = lines {
        meta.push(counted(u64::from(lines), "line", "lines"));
    }

    let body = match result {
        Some(result) if full && !result.text.trim().is_empty() => {
            let all = lines_of(&result.text);
            match kind {
                Kind::Edit => fold(diff_of(all)),
                Kind::Sky => Body::Notes(sky_notes(&result.text)),
                _ => fold(all),
            }
        }
        _ if full && result.is_none() => Body::Lines(vec![Line::new("…", Tone::Muted)]),
        _ => Body::None,
    };
    let events: Vec<&LogEvent> = std::iter::once(call).chain(result).collect();
    let input = serde_json::to_string_pretty(&json!({
        "tool": name,
        "target": target,
    }))
    .ok();
    let mut block = Block {
        kind,
        level,
        at: call.at_ms,
        span,
        title,
        sub: None,
        meta: meta.join(" · "),
        body,
        input,
        raw: if full { raw_of(&events) } else { String::new() },
        exit,
        turn: 1,
        files,
        pattern: None,
        key: match &call.step {
            Some(LogStep::Call { ordinal, .. }) => u64::from(*ordinal),
            _ => call.order,
        },
    };
    if level == Level::Refused {
        block.body = Body::Refused {
            why: "the CLI's permission rules did not allow it".into(),
            advice: ADVICE.into(),
        };
    }
    block
}

/// Notes a block lists at most.
const SKY_NOTES: usize = 8;

/// What an answer of the Sky brought: each Star in its own words, with its note. The host may cut
/// a long answer, and some CLIs keep it as text inside their own JSON.
fn sky_notes(text: &str) -> Vec<String> {
    fn collect(value: &Value, notes: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                let of = |key: &str| fields.get(key).and_then(Value::as_str);
                if let (Some(_), Some(text)) = (of("constellationId"), of("text")) {
                    let note = of("constellation").filter(|note| !note.is_empty());
                    let note =
                        note.map_or_else(|| text.to_owned(), |note| format!("{note}: {text}"));
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                    return;
                }
                fields.values().for_each(|value| collect(value, notes));
            }
            Value::Array(items) => items.iter().for_each(|item| collect(item, notes)),
            Value::String(inside) if inside.trim_start().starts_with(['{', '[']) => {
                if let Ok(value) = serde_json::from_str(inside) {
                    collect(&value, notes);
                }
            }
            _ => {}
        }
    }
    let mut notes = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        collect(&value, &mut notes);
    }
    if notes.is_empty() {
        let stars = text.matches("constellationId").count();
        if stars > 0 {
            return vec![counted(stars as u64, "Star", "Stars")];
        }
        notes = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
    }
    notes.truncate(SKY_NOTES);
    notes
}

/// What a tool of the Sky did, in words: its name is the app's, not the developer's.
fn sky_words(tool: &str) -> String {
    match tool.trim_start_matches("ikore.") {
        "search" | "search_sky" => "Searched the Sky".to_owned(),
        "read_star" => "Read a Star".to_owned(),
        other => format!("Sky: {}", other.replace('_', " ")),
    }
}

const ADVICE: &str =
    "If the agent needs it, say so in its instructions, or allow the action in its permissions.";

/// Lines of a diff keep their sign as their colour.
fn diff_of(mut lines: Vec<Line>) -> Vec<Line> {
    for line in &mut lines {
        if line.text.starts_with('+') {
            line.tone = Tone::Added;
        } else if line.text.starts_with('-') {
            line.tone = Tone::Removed;
        }
    }
    lines
}

/// Where an event of the app, or a frame with no tool, becomes a block.
fn plain_block(event: &LogEvent, full: bool) -> Option<Block> {
    use TimelineEventKind as E;
    let text = first_line(&event.text);
    let data = event.data.as_ref();
    let host = event.source.is_some();
    let lower = text.to_ascii_lowercase();
    let (kind, level, title) = match event.kind {
        E::AssistantMessage => (Kind::Message, Level::Info, text.clone()),
        E::DeveloperReply => (Kind::Answer, Level::Info, text.clone()),
        E::PermissionRefusal => {
            let action = data
                .and_then(|data| data["action"].as_str())
                .unwrap_or(&text);
            (
                Kind::Refused,
                Level::Refused,
                format!("Permission refused: {action}"),
            )
        }
        E::Compaction => (Kind::Compaction, Level::Warn, "Context compacted".into()),
        E::Subagent if host => (Kind::Subagent, Level::Info, text.clone()),
        E::FallbackSwitch => (Kind::Notice, Level::Warn, text.clone()),
        // The answer a provider call was read into is a document, not a line of words.
        E::Artifact if event.source.as_deref() == Some("host_provider_trace") => {
            (Kind::Notice, Level::Info, "Tool trace of the call".into())
        }
        E::Artifact if event.source.as_deref() == Some("host_provider") => (
            Kind::Delivered,
            Level::Info,
            "Delivered the structured output".into(),
        ),
        E::Artifact => (Kind::Delivered, Level::Info, text.clone()),
        E::Error if lower.contains("api") => (Kind::ApiError, Level::Warn, text.clone()),
        E::Error => (Kind::Error, Level::Error, text.clone()),
        E::Warning if lower.contains("compact") => {
            (Kind::Compaction, Level::Warn, "Context compacted".into())
        }
        E::Warning => (Kind::Notice, Level::Warn, text.clone()),
        E::AgentRenamed => (Kind::Notice, Level::Info, text.clone()),
        E::CommandRun if !host => (Kind::Output, Level::Info, text.clone()),
        _ => return None,
    };
    if title.trim().is_empty() {
        return None;
    }
    let body = match kind {
        Kind::Message | Kind::Answer if full && event.text.trim().lines().count() > 1 => {
            Body::Text(event.text.trim().to_owned())
        }
        Kind::Refused => Body::Refused {
            why: "the agent is not allowed to do this".into(),
            advice: ADVICE.into(),
        },
        Kind::Compaction => Body::Text(
            "The CLI summed up the conversation to fit its context. The app only records it."
                .into(),
        ),
        Kind::Output if full => fold(lines_of(&event.text)),
        Kind::Delivered if full && event.source.as_deref() == Some("host_provider") => {
            let pretty = serde_json::from_str::<Value>(&event.text)
                .ok()
                .and_then(|value| serde_json::to_string_pretty(&value).ok());
            fold(lines_of(pretty.as_deref().unwrap_or(&event.text)))
        }
        Kind::Error | Kind::ApiError | Kind::Notice if full => {
            Body::Text(event.text.trim().to_owned())
        }
        _ => Body::None,
    };
    let title = if kind == Kind::Output {
        clip(&title, 120)
    } else {
        title
    };
    Some(Block {
        kind,
        level,
        at: event.at_ms,
        span: 0,
        title,
        sub: None,
        meta: String::new(),
        body,
        input: None,
        raw: if full {
            raw_of(&[event])
        } else {
            String::new()
        },
        exit: None,
        turn: 1,
        files: Vec::new(),
        pattern: None,
        key: event.order | (1 << 62),
    })
}

/// Whether `text` has `query`, which is in lowercase.
fn has(text: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if !query.is_ascii() {
        return text.to_lowercase().contains(query);
    }
    let query = query.as_bytes();
    text.as_bytes()
        .windows(query.len())
        .any(|part| part.eq_ignore_ascii_case(query))
}

/// What the run itself says went wrong, when no step of it did: a call to a provider, or a CLI
/// that failed without a word. It shows among the problems, and a cancelled run says why.
fn verdict_block(data: &LogRun, blocks: &[Block]) -> Option<Block> {
    if blocks.iter().any(|block| block.level == Level::Error) {
        return None;
    }
    let failed = data.status == LogRunStatus::Failed;
    let why = match (&data.error, data.exit_code) {
        (Some(error), _) => error.clone(),
        (None, Some(code)) if failed && code != 0 => format!("exited with {code}"),
        (None, _) if failed => "no reason was kept".into(),
        _ => return None,
    };
    let (level, kind, title) = if data.status == LogRunStatus::Cancelled {
        (Level::Info, Kind::Notice, format!("Cancelled: {why}"))
    } else if data.api {
        (Level::Error, Kind::Error, format!("Call failed: {why}"))
    } else {
        (Level::Error, Kind::Error, format!("Run failed: {why}"))
    };
    Some(Block {
        kind,
        level,
        at: data.end_ms.unwrap_or(data.start_ms).max(data.start_ms),
        span: 0,
        title,
        sub: None,
        meta: String::new(),
        body: Body::Text(why),
        input: None,
        raw: String::new(),
        exit: data.exit_code,
        turn: 1,
        files: Vec::new(),
        pattern: None,
        key: 1 << 60,
    })
}

/// The waits and the quota of an agent are blocks of its run.
fn wait_blocks(data: &LogRun) -> Vec<Block> {
    data.waits
        .iter()
        .enumerate()
        .map(|(index, wait)| {
            let quota = wait.wait == WaitFor::Quota;
            let open = wait.end_ms.is_none();
            let end = wait.end_ms.unwrap_or(wait.start_ms);
            let cli = data.backend.as_deref().unwrap_or("the");
            let reason = match wait.wait {
                WaitFor::Review => "your review at the checkpoint",
                WaitFor::Answer => "your answer",
                WaitFor::Quota => "the quota",
                WaitFor::Call => "another agent",
            };
            let (title, meta) = if quota {
                (
                    format!("The {cli} account quota ran out"),
                    if open {
                        "waiting".to_owned()
                    } else {
                        format!("the CLI came back by itself at {}", clock(end))
                    },
                )
            } else {
                (
                    format!("Waiting for {reason}"),
                    if open {
                        "waiting".to_owned()
                    } else {
                        duration(end - wait.start_ms)
                    },
                )
            };
            Block {
                kind: if quota { Kind::Quota } else { Kind::Wait },
                level: if quota { Level::Quota } else { Level::Wait },
                at: wait.start_ms,
                span: (end - wait.start_ms).max(0),
                title,
                sub: None,
                meta,
                body: if quota {
                    Body::Text(
                        if open {
                            "The CLI keeps its session and goes on from the same point when the \
                             quota is back. Nothing is lost."
                        } else {
                            "The CLI kept its session and went on from the same point. Nothing was \
                             lost."
                        }
                        .into(),
                    )
                } else {
                    Body::Wait { open }
                },
                input: None,
                raw: serde_json::to_string_pretty(&json!({
                    "type": "wait",
                    "for": wait.wait,
                    "from": wait.start_ms,
                    "to": wait.end_ms,
                }))
                .unwrap_or_default(),
                exit: None,
                turn: 1,
                files: Vec::new(),
                pattern: None,
                key: (1 << 61) | index as u64,
            }
        })
        .collect()
}

/// The request the app sent: the first block of a whole run.
fn request_block(data: &LogRun, prompt: &str) -> Block {
    let lines: Vec<Line> = prompt
        .lines()
        .map(|line| Line::new(line, Tone::Plain))
        .collect();
    let count = lines.len() as u64;
    Block {
        kind: Kind::Request,
        level: Level::Info,
        at: data.start_ms,
        span: 0,
        title: "Request of the app".into(),
        sub: Some("role, task, contract and limits".into()),
        meta: counted(count, "line", "lines"),
        body: fold(lines),
        input: serde_json::to_string_pretty(&json!({
            "cli": data.backend,
            "model": data.model,
        }))
        .ok(),
        raw: prompt.to_owned(),
        exit: None,
        turn: 1,
        files: Vec::new(),
        pattern: None,
        key: 0,
    }
}

/// What a run did, in order: each use of a tool with its result, what was said and what the app
/// recorded.
pub(crate) fn blocks_of(
    data: &LogRun,
    events: &[&LogEvent],
    prompt: Option<&str>,
    full: bool,
) -> Vec<Block> {
    let mut results: BTreeMap<u32, &LogEvent> = BTreeMap::new();
    for event in events {
        if let Some(LogStep::Result { ordinal, .. }) = event.step {
            results.entry(ordinal).or_insert(event);
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    if let Some(prompt) = prompt {
        blocks.push(request_block(data, prompt));
    }
    for event in events {
        match &event.step {
            Some(LogStep::Call {
                ordinal,
                tool,
                name,
            }) => {
                let result = results.remove(ordinal);
                blocks.push(call_block(event, result, *tool, name, full));
            }
            // A result goes with its call; one with no call stands on its own.
            Some(LogStep::Result { ordinal, .. }) => {
                if results
                    .get(ordinal)
                    .is_some_and(|result| result.order == event.order)
                    && !events.iter().any(|other| {
                        matches!(&other.step, Some(LogStep::Call { ordinal: o, .. }) if o == ordinal)
                    })
                {
                    results.remove(ordinal);
                    blocks.push(call_block(event, Some(event), ToolKind::Other, "tool", full));
                }
            }
            Some(LogStep::Withheld) => {
                if let Some(mut block) = plain_block(event, full) {
                    block.kind = Kind::Notice;
                    blocks.push(block);
                }
            }
            None => {
                if let Some(block) = plain_block(event, full) {
                    // Lines of one process in a row are one block of output.
                    if block.kind == Kind::Output
                        && let Some(last) = blocks.last_mut()
                        && last.kind == Kind::Output
                    {
                        last.span = block.at - last.at;
                        if let (Body::Lines(all), Body::Lines(more)) =
                            (&mut last.body, &block.body)
                        {
                            all.extend(more.iter().cloned());
                        }
                        continue;
                    }
                    blocks.push(block);
                }
            }
        }
    }
    blocks.extend(wait_blocks(data));
    if let Some(block) = verdict_block(data, &blocks) {
        blocks.push(block);
    }
    blocks.sort_by_key(|block| (block.at, block.key));
    let cli = data.backend.clone().unwrap_or_else(|| "provider".into());
    let ended = data.end_ms;
    for block in &mut blocks {
        let output = match &block.body {
            Body::Lines(lines) => lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            Body::Big(big) => big
                .tail
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        let excerpt = events
            .iter()
            .filter(|event| event.at_ms >= block.at)
            .find_map(|event| match &event.step {
                Some(LogStep::Result { ordinal, .. }) if u64::from(*ordinal) == block.key => {
                    event.excerpt.clone()
                }
                _ => None,
            });
        let text = excerpt.unwrap_or(output);
        block.pattern = pattern_of(block, &cli, &text);
        // Nothing ran past the end of its run.
        if let Some(end) = ended
            && block.meta == "running"
        {
            block.meta = "no result".into();
            block.span = (end - block.at).max(0);
        }
    }
    // A message lasts until the next thing begins.
    let starts: Vec<Ms> = blocks.iter().map(|block| block.at).collect();
    let total = blocks.len();
    for (index, block) in blocks.iter_mut().enumerate() {
        if matches!(block.kind, Kind::Message | Kind::Answer) && index + 1 < total {
            block.span = (starts[index + 1] - block.at).max(0);
        }
    }
    blocks
}

// ------------------------------------------------------------------ explorer

/// Which events `Problems` and `Everything` show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Scope {
    #[default]
    Problems,
    Everything,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Facet {
    Kind,
    Agent,
    Pipeline,
    Cli,
}

impl Facet {
    pub(crate) const ALL: [Self; 4] = [Self::Kind, Self::Agent, Self::Pipeline, Self::Cli];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Kind => "Type",
            Self::Agent => "Agent",
            Self::Pipeline => "Pipeline",
            Self::Cli => "CLI",
        }
    }
}

/// What the explorer is looking at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filters {
    pub(crate) scope: Scope,
    pub(crate) branch: Option<String>,
    pub(crate) chosen: Vec<(Facet, String)>,
    /// A stretch of the histogram.
    pub(crate) range: Option<(Ms, Ms)>,
    /// Lower case.
    pub(crate) query: String,
}

impl Filters {
    pub(crate) fn is_clear(&self) -> bool {
        self.branch.is_none()
            && self.chosen.is_empty()
            && self.range.is_none()
            && self.query.is_empty()
    }

    pub(crate) fn toggle(&mut self, facet: Facet, value: &str) {
        let found = self
            .chosen
            .iter()
            .position(|(of, chosen)| *of == facet && chosen == value);
        match found {
            Some(index) => {
                self.chosen.remove(index);
            }
            None => self.chosen.push((facet, value.to_owned())),
        }
    }

    pub(crate) fn has(&self, facet: Facet, value: &str) -> bool {
        self.chosen
            .iter()
            .any(|(of, chosen)| *of == facet && chosen == value)
    }
}

/// The value of an event on a facet.
pub(crate) fn facet_value(run: &Run, block: &Block, facet: Facet) -> String {
    match facet {
        Facet::Kind => block.level.words().to_owned(),
        Facet::Agent => run.data.agent.clone(),
        Facet::Pipeline => run.data.pipeline.clone(),
        Facet::Cli => run.cli(),
    }
}

/// Whether an event passes, leaving out the facet `but` and, when asked, the stretch of time.
pub(crate) fn passes(
    book: &Book,
    spot: Spot,
    filters: &Filters,
    but: Option<Facet>,
    ranged: bool,
) -> bool {
    let run = &book.runs[spot.run];
    let block = &run.blocks[spot.block];
    if filters.scope == Scope::Problems && !block.level.is_problem() {
        return false;
    }
    if filters
        .branch
        .as_ref()
        .is_some_and(|branch| run.data.branch.as_ref() != Some(branch))
    {
        return false;
    }
    for facet in Facet::ALL {
        if Some(facet) == but {
            continue;
        }
        let mut chosen = filters
            .chosen
            .iter()
            .filter(|(of, _)| *of == facet)
            .peekable();
        if chosen.peek().is_some() {
            let value = facet_value(run, block, facet);
            if !chosen.any(|(_, chosen)| *chosen == value) {
                return false;
            }
        }
    }
    if ranged
        && let Some((from, to)) = filters.range
        && !(from..=to).contains(&block.at)
    {
        return false;
    }
    let query = filters.query.as_str();
    query.is_empty()
        || block.matches(query)
        || has(&run.data.agent, query)
        || has(&run.execution(), query)
}

/// The events the explorer shows, the newest first.
pub(crate) fn filtered(book: &Book, filters: &Filters) -> Vec<Spot> {
    book.events
        .iter()
        .copied()
        .filter(|spot| passes(book, *spot, filters, None, true))
        .collect()
}

/// The values of a facet with how many events each would show, the most first.
pub(crate) fn facet_counts(book: &Book, filters: &Filters, facet: Facet) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for spot in &book.events {
        if passes(book, *spot, filters, Some(facet), true) {
            let run = &book.runs[spot.run];
            let value = facet_value(run, &run.blocks[spot.block], facet);
            *counts.entry(value).or_default() += 1;
        }
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

/// Like events as one (`N207`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pattern {
    pub(crate) key: String,
    pub(crate) template: String,
    pub(crate) level: Level,
    /// The newest first.
    pub(crate) events: Vec<Spot>,
    /// For each `{}`, its values and how often each appears.
    pub(crate) values: Vec<BTreeMap<String, usize>>,
    pub(crate) agents: Vec<String>,
    pub(crate) branches: Vec<String>,
    pub(crate) executions: usize,
}

impl Pattern {
    /// What stands in one `{}`: a value, a range of numbers, or the most common and how many more.
    pub(crate) fn value(&self, slot: usize) -> (String, bool) {
        let Some(values) = self.values.get(slot).filter(|values| !values.is_empty()) else {
            return ("?".into(), false);
        };
        if values.len() == 1 {
            let value = values.keys().next().cloned().unwrap_or_default();
            return (value, false);
        }
        let numbers: Option<Vec<u64>> = values.keys().map(|value| value.parse().ok()).collect();
        if let Some(numbers) = numbers {
            let (low, high) = numbers
                .iter()
                .fold((u64::MAX, 0), |(low, high), &n| (low.min(n), high.max(n)));
            return (format!("{low}–{high}"), true);
        }
        let mut ordered: Vec<_> = values.iter().collect();
        ordered.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        (format!("{} +{}", ordered[0].0, ordered.len() - 1), true)
    }

    /// The pattern as one line, for the panel.
    pub(crate) fn plain(&self) -> String {
        let mut parts = self.template.split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for (slot, part) in parts.enumerate() {
            out.push_str(&self.value(slot).0);
            out.push_str(part);
        }
        out
    }
}

/// The patterns of some events, the gravest first, then the most frequent, then the latest.
pub(crate) fn patterns(book: &Book, events: &[Spot]) -> Vec<Pattern> {
    let mut found: HashMap<String, Pattern> = HashMap::new();
    let mut executions: HashMap<String, Vec<String>> = HashMap::new();
    for spot in events {
        let run = &book.runs[spot.run];
        let block = &run.blocks[spot.block];
        let Some((template, values)) = &block.pattern else {
            continue;
        };
        let key = format!("{template}|{}", block.level.words());
        let pattern = found.entry(key.clone()).or_insert_with(|| Pattern {
            key: key.clone(),
            template: template.clone(),
            level: block.level,
            events: Vec::new(),
            values: vec![BTreeMap::new(); values.len()],
            agents: Vec::new(),
            branches: Vec::new(),
            executions: 0,
        });
        pattern.events.push(*spot);
        for (slot, value) in values.iter().enumerate() {
            if let Some(counts) = pattern.values.get_mut(slot) {
                *counts.entry(value.clone()).or_default() += 1;
            }
        }
        if !pattern.agents.contains(&run.data.agent) {
            pattern.agents.push(run.data.agent.clone());
        }
        if let Some(branch) = &run.data.branch
            && !pattern.branches.contains(branch)
        {
            pattern.branches.push(branch.clone());
        }
        let seen = executions.entry(key).or_default();
        let execution = run
            .data
            .execution_id
            .clone()
            .unwrap_or_else(|| run.data.id.clone());
        if !seen.contains(&execution) {
            seen.push(execution);
            pattern.executions = seen.len();
        }
    }
    let mut patterns: Vec<Pattern> = found.into_values().collect();
    let latest = |pattern: &Pattern| {
        pattern
            .events
            .first()
            .and_then(|spot| book.block(*spot))
            .map_or(0, |block| block.at)
    };
    patterns.sort_by(|a, b| {
        b.level
            .cmp(&a.level)
            .then_with(|| b.events.len().cmp(&a.events.len()))
            .then_with(|| latest(b).cmp(&latest(a)))
            .then_with(|| a.key.cmp(&b.key))
    });
    patterns
}

/// One hour of the histogram: how many events of each level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Bucket {
    pub(crate) counts: [u32; 6],
}

impl Bucket {
    pub(crate) fn total(&self) -> u32 {
        self.counts.iter().sum()
    }
}

/// The events of the last seven days by hour, ignoring the stretch chosen on it.
pub(crate) fn histogram(book: &Book, filters: &Filters, now: Ms) -> (Ms, Vec<Bucket>) {
    let from = now - WEEK;
    let mut buckets = vec![Bucket::default(); (WEEK / HOUR) as usize];
    for spot in &book.events {
        let block = &book.runs[spot.run].blocks[spot.block];
        if block.at < from || !passes(book, *spot, filters, None, false) {
            continue;
        }
        let index = (((block.at - from) / HOUR) as usize).min(buckets.len() - 1);
        buckets[index].counts[block.level.index()] += 1;
    }
    (from, buckets)
}

/// `2 min 4 s` for short spans, `1 h 26 min` for long ones: the clock of the run bar.
pub(crate) fn elapsed(span: Ms) -> String {
    let span = span.max(0);
    if span < MINUTE {
        format!("{} s", span / SECOND)
    } else if span < HOUR {
        let (minutes, seconds) = (span / MINUTE, (span % MINUTE) / SECOND);
        if seconds == 0 {
            format!("{minutes} min")
        } else {
            format!("{minutes} min {seconds} s")
        }
    } else {
        duration(span)
    }
}

#[cfg(test)]
#[path = "data_tests.rs"]
mod tests;
