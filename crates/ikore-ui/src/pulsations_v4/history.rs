//! The runs of a project as pulses (`N203`, `N204`), and everything the screen asks about a
//! moment of them: who worked, what waited, how high the pulse was. The replay (`N202`) is only
//! this, read at another time: it starts nothing and calls no model (`R27`).

use std::collections::{BTreeMap, HashMap, HashSet};

use ikore_core::persistence_service::{
    AgentHistory, IMPLEMENTATION_PIPELINE, PulseHistory, RunHistory, RunLinkKind, SessionStatus,
    TurnEnd, WaitFor,
};

/// Milliseconds since the epoch.
pub(crate) type Ms = i64;
pub(crate) const SECOND: Ms = 1_000;
pub(crate) const MINUTE: Ms = 60 * SECOND;
pub(crate) const HOUR: Ms = 60 * MINUTE;
pub(crate) const DAY: Ms = 24 * HOUR;

/// Agents that start this close to a delivery started because of it.
const TOGETHER: Ms = 2 * SECOND;
/// The most runs the grid compares (`R28`).
pub(crate) const GRID_RUNS: usize = 14;
/// How many of the last runs a pattern is looked for in.
const PATTERN_RUNS: usize = 10;

/// The state of a run or an agent at a moment, the most urgent first (`N165`, `R23`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum State {
    NeedsYou,
    WaitingQuota,
    Running,
    /// Asked another agent or pipeline and waits for the answer, without a place (`N72`).
    Asking,
    Queued,
    Failed,
    Cancelled,
    Done,
    /// It had not begun.
    Idle,
}

impl State {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::WaitingQuota => "waiting for quota",
            Self::Running => "running",
            Self::Asking => "waiting for an answer",
            Self::Queued => "in the queue",
            Self::Failed => "failed",
            Self::Cancelled => "stopped",
            Self::Done => "finished",
            Self::Idle => "not yet",
        }
    }

    /// Something moves while it is in this state.
    pub(crate) fn live(self) -> bool {
        matches!(
            self,
            Self::NeedsYou | Self::WaitingQuota | Self::Running | Self::Asking
        )
    }

    /// It stands still until something arrives: a decision, the quota or an answer.
    pub(crate) fn waits(self) -> bool {
        self.live() && self != Self::Running
    }

    fn of_turn(end: TurnEnd) -> Self {
        match end {
            TurnEnd::Running => Self::Running,
            TurnEnd::Done => Self::Done,
            TurnEnd::Failed => Self::Failed,
            TurnEnd::Cancelled => Self::Cancelled,
        }
    }

    fn of_wait(wait: WaitFor) -> Self {
        match wait {
            WaitFor::Review | WaitFor::Answer => Self::NeedsYou,
            WaitFor::Quota => Self::WaitingQuota,
            WaitFor::Call => Self::Asking,
        }
    }

    fn of_status(status: SessionStatus) -> Self {
        match status {
            SessionStatus::NeedsYou => Self::NeedsYou,
            SessionStatus::Failed | SessionStatus::Unconfirmed => Self::Failed,
            SessionStatus::Running => Self::Running,
            SessionStatus::WaitingQuota => Self::WaitingQuota,
            SessionStatus::Queued | SessionStatus::Idle => Self::Queued,
            SessionStatus::Cancelled => Self::Cancelled,
            SessionStatus::Completed => Self::Done,
        }
    }
}

/// What the screen knows of a pipeline: its lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lane {
    pub(crate) id: String,
    pub(crate) name: String,
    /// What starts it, in a word or two.
    pub(crate) trigger: String,
    /// Its agents, in the order of the definition: id and name.
    pub(crate) agents: Vec<(String, String)>,
}

/// One run with its place in the pulse it belongs to.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub(crate) data: RunHistory,
    pub(crate) lane: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
    pub(crate) pulse: usize,
    /// Its place in the pulse, from 1.
    pub(crate) order: usize,
    /// When the pulse goes up, and to what: one step for each agent that began (`R22`).
    steps: Vec<(Ms, u32)>,
    /// When the host was asked: from here on its word counts.
    read_ms: Ms,
}

/// Everything one trigger caused (`N203`): a run and, in a chain, those it started.
#[derive(Debug, Clone)]
pub(crate) struct Pulse {
    pub(crate) root: usize,
    /// In the order they began.
    pub(crate) runs: Vec<usize>,
    pub(crate) start: Ms,
    pub(crate) end: Option<Ms>,
    pub(crate) state: State,
}

/// A connection between two lanes, seen in the runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct LaneLink {
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// It goes and comes back with an answer.
    pub(crate) both: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Pulses {
    pub(crate) lanes: Vec<Lane>,
    pub(crate) runs: Vec<Run>,
    /// The oldest first.
    pub(crate) pulses: Vec<Pulse>,
    /// There are older runs than the ones read.
    pub(crate) truncated: bool,
}

// ------------------------------------------------------------------ one agent

pub(crate) fn first_start(agent: &AgentHistory) -> Option<Ms> {
    let turn = agent.turns.first().map(|turn| turn.start_ms);
    let wait = agent.waits.first().map(|wait| wait.start_ms);
    match (turn, wait) {
        (Some(turn), Some(wait)) => Some(turn.min(wait)),
        (turn, wait) => turn.or(wait),
    }
}

/// When the last turn of an agent ended; `None` while one goes on.
pub(crate) fn last_end(agent: &AgentHistory) -> Option<Ms> {
    agent.turns.last().and_then(|turn| turn.end_ms)
}

/// The state of an agent at `t`: what the replay paints (`N202`).
pub(crate) fn agent_at(agent: &AgentHistory, t: Ms) -> State {
    let within = |start: Ms, end: Option<Ms>| t >= start && end.is_none_or(|end| t < end);
    if let Some(wait) = agent
        .waits
        .iter()
        .find(|wait| within(wait.start_ms, wait.end_ms))
    {
        return State::of_wait(wait.wait);
    }
    let mut last = State::Idle;
    for turn in &agent.turns {
        if within(turn.start_ms, turn.end_ms) {
            return State::Running;
        }
        if turn.end_ms.is_some_and(|end| t >= end) {
            last = State::of_turn(turn.end);
        }
    }
    last
}

/// How long an agent really worked: its turns without what it waited inside them.
pub(crate) fn worked(agent: &AgentHistory, now: Ms) -> Ms {
    let turns: Ms = agent
        .turns
        .iter()
        .map(|turn| turn.end_ms.unwrap_or(now) - turn.start_ms)
        .sum();
    let inside: Ms = agent
        .waits
        .iter()
        .flat_map(|wait| {
            let end = wait.end_ms.unwrap_or(now);
            agent.turns.iter().map(move |turn| {
                (end.min(turn.end_ms.unwrap_or(now)) - wait.start_ms.max(turn.start_ms)).max(0)
            })
        })
        .sum();
    (turns - inside).max(0)
}

// ------------------------------------------------------------------ one run

impl Run {
    pub(crate) fn label(&self) -> String {
        format!("{} #{}", self.data.pipeline_name, self.data.number)
    }

    /// The agent a question went to: the only one its run has.
    pub(crate) fn answers(&self) -> Option<&str> {
        self.agents().next().map(|agent| agent.name.as_str())
    }

    pub(crate) fn end_or(&self, now: Ms) -> Ms {
        self.data.end_ms.unwrap_or(now).max(self.data.start_ms)
    }

    /// The agents that took a turn, in the order they began, without the app's own nodes.
    pub(crate) fn agents(&self) -> impl Iterator<Item = &AgentHistory> {
        self.data.agents.iter().filter(|agent| !agent.action)
    }

    pub(crate) fn agent(&self, id: &str) -> Option<&AgentHistory> {
        self.data.agents.iter().find(|agent| agent.agent_id == id)
    }

    pub(crate) fn steps(&self) -> &[(Ms, u32)] {
        &self.steps
    }

    /// How many agents took part: the final height of the pulse.
    pub(crate) fn height(&self) -> u32 {
        self.steps.last().map_or(0, |(_, height)| *height)
    }

    pub(crate) fn height_at(&self, t: Ms) -> u32 {
        self.steps
            .iter()
            .take_while(|(at, _)| *at <= t)
            .last()
            .map_or(0, |(_, height)| *height)
    }

    pub(crate) fn state_at(&self, t: Ms) -> State {
        if t < self.data.start_ms {
            return State::Idle;
        }
        if self.data.end_ms.is_some_and(|end| t >= end) {
            return State::of_status(self.data.status);
        }
        // A pause, a queue or a wait that no agent shows: only the host knows it, and only now.
        let told = self.state();
        if self.data.end_ms.is_none() && t >= self.read_ms && told != State::Running {
            return told;
        }
        let began = |agent: &&AgentHistory| first_start(agent).is_some_and(|first| first <= t);
        if !self.data.agents.iter().any(|agent| began(&agent)) {
            return State::Queued;
        }
        self.data
            .agents
            .iter()
            .map(|agent| agent_at(agent, t))
            .filter(|state| state.live())
            .min()
            // Between one agent and the next the run goes on.
            .unwrap_or(State::Running)
    }

    /// Its state now: what the host says, which may be a pause no agent shows.
    pub(crate) fn state(&self) -> State {
        State::of_status(self.data.status)
    }

    pub(crate) fn tokens(&self) -> Option<u64> {
        let known: Vec<u64> = self.data.agents.iter().filter_map(|a| a.tokens).collect();
        (!known.is_empty()).then(|| known.iter().sum())
    }

    /// Who started it, in words.
    pub(crate) fn trigger_words(&self) -> &'static str {
        match self.data.trigger_kind.as_str() {
            "manual" => "you",
            "app_action" => "a button of the app",
            "rerun" => "you, run again",
            "schedule" => "a schedule",
            _ => "an event",
        }
    }
}

/// How many rounds of an agent began until a moment. A turn that goes on after an answer or the
/// quota is the same round: the agent only gave its place back while it waited (`N72`).
pub(crate) fn rounds(agent: &AgentHistory, until: Ms) -> usize {
    let goes_on = |index: usize| {
        let Some(before) = index.checked_sub(1).map(|before| &agent.turns[before]) else {
            return false;
        };
        let left = before.end_ms.unwrap_or(before.start_ms);
        let back = agent.turns[index].start_ms;
        agent.waits.iter().any(|wait| {
            wait.wait != WaitFor::Review
                && (left - TOGETHER..=back).contains(&wait.start_ms)
                && wait.end_ms.is_none_or(|end| end <= back + TOGETHER)
        })
    };
    (0..agent.turns.len())
        .filter(|index| agent.turns[*index].start_ms <= until && !goes_on(*index))
        .count()
}

fn steps_of(run: &RunHistory) -> Vec<(Ms, u32)> {
    // A second round of an agent stays inside its own step (`N213`): only its first turn counts.
    let mut starts: Vec<Ms> = run
        .agents
        .iter()
        .filter(|agent| !agent.action)
        .filter_map(first_start)
        .collect();
    starts.sort_unstable();
    let mut steps: Vec<(Ms, u32)> = Vec::new();
    for (index, start) in starts.into_iter().enumerate() {
        let height = u32::try_from(index + 1).unwrap_or(u32::MAX);
        match steps.last_mut() {
            Some(last) if last.0 == start => last.1 = height,
            _ => steps.push((start, height)),
        }
    }
    steps
}

// ------------------------------------------------------------------ the pulses

impl Pulses {
    /// Joins the runs in pulses. `known` are the pipelines the project has now, in the order of
    /// their connections; one that is gone keeps the lane its runs need.
    pub(crate) fn new(history: PulseHistory, known: Vec<Lane>) -> Self {
        let truncated = history.truncated;
        let mut lanes = known;
        let mut runs: Vec<Run> = Vec::with_capacity(history.runs.len());
        for data in history.runs {
            let found = lanes.iter().position(|lane| lane.id == data.pipeline_id);
            let lane = found.unwrap_or_else(|| {
                lanes.push(Lane {
                    id: data.pipeline_id.clone(),
                    name: data.pipeline_name.clone(),
                    trigger: String::new(),
                    agents: Vec::new(),
                });
                lanes.len() - 1
            });
            for agent in data.agents.iter().filter(|agent| !agent.action) {
                let known = &mut lanes[lane].agents;
                if !known.iter().any(|(id, _)| *id == agent.agent_id) {
                    known.push((agent.agent_id.clone(), agent.name.clone()));
                }
            }
            runs.push(Run {
                steps: steps_of(&data),
                data,
                lane,
                parent: None,
                children: Vec::new(),
                pulse: 0,
                order: 0,
                read_ms: Ms::MAX,
            });
        }
        let index: HashMap<String, usize> = runs
            .iter()
            .enumerate()
            .map(|(index, run)| (run.data.id.clone(), index))
            .collect();
        for child in 0..runs.len() {
            let parent = runs[child]
                .data
                .origin
                .as_ref()
                .and_then(|origin| index.get(&origin.run_id).copied())
                .filter(|parent| *parent != child);
            if let Some(parent) = parent
                && !reaches(&runs, parent, child)
            {
                runs[child].parent = Some(parent);
                runs[parent].children.push(child);
            }
        }
        let mut found = Self {
            lanes,
            runs,
            pulses: Vec::new(),
            truncated,
        };
        found.join();
        found
    }

    /// When the host was asked for these runs.
    pub(crate) fn read_at(mut self, now: Ms) -> Self {
        for run in &mut self.runs {
            run.read_ms = now;
        }
        self
    }

    fn join(&mut self) {
        for root in 0..self.runs.len() {
            if self.runs[root].parent.is_some() {
                continue;
            }
            let mut members = vec![root];
            let mut next = 0;
            while next < members.len() {
                members.extend(self.runs[members[next]].children.iter().copied());
                next += 1;
            }
            members.sort_by_key(|run| {
                let data = &self.runs[*run].data;
                let first = data.agents.iter().filter_map(first_start).min();
                (first.unwrap_or(data.start_ms), data.start_ms, *run)
            });
            let ends: Vec<Option<Ms>> = members
                .iter()
                .map(|run| self.runs[*run].data.end_ms)
                .collect();
            let start = members.iter().map(|run| self.runs[*run].data.start_ms);
            let states = members.iter().map(|run| self.runs[*run].state());
            let pulse = Pulse {
                root,
                start: start.min().unwrap_or_default(),
                end: ends
                    .iter()
                    .all(Option::is_some)
                    .then(|| ends.iter().flatten().copied().max())
                    .flatten(),
                state: states.min().unwrap_or(State::Done),
                runs: members,
            };
            for (order, run) in pulse.runs.iter().enumerate() {
                self.runs[*run].pulse = self.pulses.len();
                self.runs[*run].order = order + 1;
            }
            self.pulses.push(pulse);
        }
        self.pulses.sort_by_key(|pulse| (pulse.start, pulse.root));
        for (index, pulse) in self.pulses.iter().enumerate() {
            for run in &pulse.runs {
                self.runs[*run].pulse = index;
            }
        }
    }

    pub(crate) fn run_by_id(&self, id: &str) -> Option<usize> {
        self.runs.iter().position(|run| run.data.id == id)
    }

    pub(crate) fn pulse_of(&self, run: usize) -> &Pulse {
        &self.pulses[self.runs[run].pulse]
    }

    pub(crate) fn lane_by_id(&self, id: &str) -> Option<usize> {
        self.lanes.iter().position(|lane| lane.id == id)
    }

    pub(crate) fn runs_of_lane(&self, lane: usize) -> impl DoubleEndedIterator<Item = &Run> {
        self.runs.iter().filter(move |run| run.lane == lane)
    }

    /// The name of a pulse is that of the run that began it (`R26`).
    pub(crate) fn pulse_label(&self, pulse: &Pulse) -> String {
        self.runs[pulse.root].label()
    }

    pub(crate) fn branch_of<'a>(&'a self, pulse: &Pulse) -> Option<&'a str> {
        pulse
            .runs
            .iter()
            .find_map(|run| self.runs[*run].data.branch.as_deref())
    }

    pub(crate) fn tokens_of(&self, pulse: &Pulse) -> Option<u64> {
        let known: Vec<u64> = pulse
            .runs
            .iter()
            .filter_map(|run| self.runs[*run].tokens())
            .collect();
        (!known.is_empty()).then(|| known.iter().sum())
    }

    pub(crate) fn start(&self) -> Option<Ms> {
        self.runs.iter().map(|run| run.data.start_ms).min()
    }

    /// Every connection seen between two lanes, once.
    pub(crate) fn links(&self) -> Vec<LaneLink> {
        let mut links: Vec<LaneLink> = Vec::new();
        for run in &self.runs {
            let Some(parent) = run.parent else {
                continue;
            };
            let from = self.runs[parent].lane;
            if from == run.lane {
                continue;
            }
            let both = run
                .data
                .origin
                .as_ref()
                .is_some_and(|origin| origin.kind == RunLinkKind::Call);
            match links
                .iter_mut()
                .find(|link| link.from == from && link.to == run.lane)
            {
                Some(link) => link.both |= both,
                None => links.push(LaneLink {
                    from,
                    to: run.lane,
                    both,
                }),
            }
        }
        links.sort_unstable();
        links
    }

    /// The branches something ran on, the most used first.
    pub(crate) fn branches(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for pulse in &self.pulses {
            if let Some(branch) = self.branch_of(pulse) {
                *counts.entry(branch).or_default() += 1;
            }
        }
        let mut branches: Vec<_> = counts
            .into_iter()
            .map(|(branch, count)| (branch.to_owned(), count))
            .collect();
        branches.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        branches
    }
}

/// Whether `target` is `from` or one of those it came from: a chain never closes on itself.
fn reaches(runs: &[Run], from: usize, target: usize) -> bool {
    let mut at = Some(from);
    let mut seen = HashSet::new();
    while let Some(run) = at {
        if run == target || !seen.insert(run) {
            return true;
        }
        at = runs[run].parent;
    }
    false
}

/// Puts the lanes in the order of their connections (`R24`): what a pipeline starts comes right
/// under it, and `Implementation` keeps its place near the top.
pub(crate) fn order_lanes(lanes: &mut Vec<Lane>, links: &[(String, String)]) {
    let position = |id: &str| lanes.iter().position(|lane| lane.id == id);
    let mut under: Vec<Vec<usize>> = vec![Vec::new(); lanes.len()];
    let mut has_source = vec![false; lanes.len()];
    for (from, to) in links {
        if let (Some(from), Some(to)) = (position(from), position(to))
            && from != to
        {
            under[from].push(to);
            has_source[to] = true;
        }
    }
    let mut order: Vec<usize> = Vec::with_capacity(lanes.len());
    let mut roots: Vec<usize> = (0..lanes.len()).filter(|lane| !has_source[*lane]).collect();
    // Chains first, those that start nothing after them.
    roots.sort_by_key(|lane| (under[*lane].is_empty(), *lane));
    let rest = 0..lanes.len();
    for start in roots.into_iter().chain(rest) {
        let mut open = vec![start];
        while let Some(lane) = open.pop() {
            if order.contains(&lane) {
                continue;
            }
            order.push(lane);
            open.extend(under[lane].iter().rev());
        }
    }
    let mut kept: Vec<Option<Lane>> = std::mem::take(lanes).into_iter().map(Some).collect();
    lanes.extend(order.into_iter().filter_map(|lane| kept[lane].take()));
}

// ------------------------------------------------------------------ what happened

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MomentKind {
    Began,
    Queued,
    Delivered,
    Checkpoint,
    Question,
    /// The developer decided or answered.
    You,
    QuotaOut,
    QuotaBack,
    Asked,
    Answered,
    Committed,
    Failed,
    Stopped,
    LinkFired,
    Ended,
}

impl MomentKind {
    /// The marks above the bar of the replay (`N202`).
    pub(crate) fn marked(self) -> bool {
        matches!(
            self,
            Self::Checkpoint
                | Self::Question
                | Self::You
                | Self::QuotaOut
                | Self::Committed
                | Self::Failed
        )
    }
}

/// Something that happened in a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Moment {
    pub(crate) at: Ms,
    pub(crate) run: usize,
    pub(crate) kind: MomentKind,
    /// The agent it is about.
    pub(crate) agent: Option<String>,
    /// The run it started or that answered.
    pub(crate) other: Option<usize>,
    pub(crate) text: String,
}

fn names(list: &[&str]) -> String {
    match list {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl Pulses {
    /// The story of a run, in order: what the `History` tab writes and the replay stops at.
    pub(crate) fn story(&self, index: usize) -> Vec<Moment> {
        let run = &self.runs[index];
        let data = &run.data;
        let mut story = Vec::new();
        let mut push = |at: Ms, kind: MomentKind, agent: Option<&AgentHistory>, text: String| {
            story.push(Moment {
                at,
                run: index,
                kind,
                agent: agent.map(|agent| agent.agent_id.clone()),
                other: None,
                text,
            });
        };
        let begun = match (&data.origin, run.parent) {
            (Some(origin), Some(parent)) => {
                let from = self.runs[parent].label();
                let who = origin
                    .agent_id
                    .as_deref()
                    .and_then(|id| self.runs[parent].agent(id));
                match (origin.kind, who) {
                    (RunLinkKind::Consultation, Some(who)) => {
                        format!("{} of {from} asked a question", who.name)
                    }
                    (RunLinkKind::Call, Some(who)) => format!("Called by {} of {from}", who.name),
                    _ => format!("Started by {from}"),
                }
            }
            _ => format!("Started by {}", run.trigger_words()),
        };
        push(data.start_ms, MomentKind::Began, None, begun);
        let first = data.agents.iter().filter_map(first_start).min();
        if let Some(first) = first.filter(|first| first - data.start_ms > MINUTE) {
            push(
                data.start_ms + 1,
                MomentKind::Queued,
                None,
                "Waited in the queue for a place".into(),
            );
            push(first, MomentKind::Began, None, "Left the queue".into());
        }
        for agent in &data.agents {
            let name = &agent.name;
            let turns = agent.turns.len();
            let whole = rounds(agent, Ms::MAX);
            for (index, turn) in agent.turns.iter().enumerate() {
                let Some(end) = turn.end_ms else {
                    push(
                        turn.start_ms,
                        MomentKind::Began,
                        Some(agent),
                        match &agent.summary {
                            Some(summary) => format!("{name} began: {summary}"),
                            None => format!("{name} began"),
                        },
                    );
                    continue;
                };
                // It gave its place back to wait: the line of the wait tells it.
                let paused = agent.waits.iter().any(|wait| {
                    wait.wait != WaitFor::Review && (wait.start_ms - end).abs() <= TOGETHER
                });
                if paused {
                    continue;
                }
                let last = index + 1 == turns;
                let ordinal = if whole > 1 {
                    format!(" (round {} of {whole})", rounds(agent, turn.start_ms))
                } else {
                    String::new()
                };
                match turn.end {
                    TurnEnd::Failed => push(
                        end,
                        MomentKind::Failed,
                        Some(agent),
                        match agent.error.as_ref().filter(|_| last) {
                            Some(error) => format!("{name} failed{ordinal}: {error}"),
                            None => format!("{name} failed{ordinal}"),
                        },
                    ),
                    TurnEnd::Cancelled => push(
                        end,
                        MomentKind::Stopped,
                        Some(agent),
                        format!("{name} stopped{ordinal}"),
                    ),
                    TurnEnd::Running | TurnEnd::Done => {
                        // The ones that began with what it handed on belong to the same line.
                        let next: Vec<&str> = data
                            .agents
                            .iter()
                            .filter(|other| other.agent_id != agent.agent_id && !other.action)
                            .filter(|other| {
                                other
                                    .turns
                                    .iter()
                                    .any(|next| (0..=TOGETHER).contains(&(next.start_ms - end)))
                            })
                            .map(|other| other.name.as_str())
                            .collect();
                        let handed = if agent.action {
                            format!("{name}: done")
                        } else if agent.artifacts.is_empty() || !last {
                            format!("{name} finished{ordinal}")
                        } else {
                            let artifacts: Vec<&str> =
                                agent.artifacts.iter().map(String::as_str).collect();
                            format!("{name} handed on {}{ordinal}", names(&artifacts))
                        };
                        let text = if next.is_empty() {
                            handed
                        } else {
                            format!("{handed}; {} began", names(&next))
                        };
                        let commit = agent.action && agent.agent_id.contains("commit");
                        push(
                            end,
                            if commit {
                                MomentKind::Committed
                            } else {
                                MomentKind::Delivered
                            },
                            Some(agent),
                            text,
                        );
                    }
                }
            }
            for wait in &agent.waits {
                let (from, arrived, to, gone) = match wait.wait {
                    WaitFor::Review => (
                        MomentKind::Checkpoint,
                        format!("{name} reached its checkpoint and called you"),
                        MomentKind::You,
                        format!("You decided the checkpoint of {name}"),
                    ),
                    WaitFor::Answer => (
                        MomentKind::Question,
                        format!("{name} asked you a question"),
                        MomentKind::You,
                        format!("You answered {name}"),
                    ),
                    WaitFor::Quota => (
                        MomentKind::QuotaOut,
                        format!("{name} stopped: the quota of the account ran out"),
                        MomentKind::QuotaBack,
                        format!("The quota came back and {name} went on"),
                    ),
                    WaitFor::Call => (
                        MomentKind::Asked,
                        format!("{name} asked and freed its place"),
                        MomentKind::Answered,
                        format!("The answer reached {name}"),
                    ),
                };
                push(wait.start_ms, from, Some(agent), arrived);
                // A run that stopped while it waited had no decision.
                if let Some(end) = wait
                    .end_ms
                    .filter(|end| data.end_ms != Some(*end) || run.state() == State::Done)
                {
                    push(end, to, Some(agent), gone);
                }
            }
        }
        if let Some(end) = data.end_ms {
            let (kind, text) = match run.state() {
                State::Failed => (
                    MomentKind::Failed,
                    match &data.error {
                        Some(error) => format!("The run failed: {error}"),
                        None => "The run failed".to_owned(),
                    },
                ),
                State::Cancelled => (
                    MomentKind::Stopped,
                    "You stopped the run; the files stayed as they were".to_owned(),
                ),
                _ => (MomentKind::Ended, "The run finished".to_owned()),
            };
            push(end, kind, None, text);
        }
        for child in &run.children {
            let other = &self.runs[*child];
            let Some(origin) = &other.data.origin else {
                continue;
            };
            let text = match (origin.kind, other.answers()) {
                (RunLinkKind::Consultation, Some(who)) => format!("The question went to {who}"),
                (RunLinkKind::Consultation, None) => {
                    format!("The question went to {}", other.label())
                }
                (RunLinkKind::Call, _) => format!("It called {}", other.label()),
                (RunLinkKind::Emit, _) => format!("It started {}", other.label()),
            };
            story.push(Moment {
                at: origin.fired_ms,
                run: index,
                kind: MomentKind::LinkFired,
                agent: origin.agent_id.clone(),
                other: Some(*child),
                text,
            });
        }
        story.sort_by_key(|moment| moment.at);
        story
    }

    /// Every moment of a pulse, in order.
    pub(crate) fn pulse_story(&self, pulse: &Pulse) -> Vec<Moment> {
        let mut story: Vec<Moment> = pulse.runs.iter().flat_map(|run| self.story(*run)).collect();
        story.sort_by_key(|moment| (moment.at, moment.run));
        story
    }

    /// Who does what at `t`, a line for each run that is going on.
    pub(crate) fn lines_at(&self, pulse: &Pulse, t: Ms) -> Vec<(State, String)> {
        pulse
            .runs
            .iter()
            .map(|run| &self.runs[*run])
            .filter(|run| {
                run.state_at(t) != State::Idle && run.data.end_ms.is_none_or(|end| t < end)
            })
            .map(|run| {
                let state = run.state_at(t);
                let busy: Vec<String> = run
                    .agents()
                    .filter_map(|agent| {
                        let does = match agent_at(agent, t) {
                            State::NeedsYou => "waits for you",
                            State::WaitingQuota => "waits for the quota",
                            State::Asking => "waits for an answer",
                            State::Running => "works",
                            _ => return None,
                        };
                        Some(format!("{} {does}", agent.name))
                    })
                    .collect();
                let what = if busy.is_empty() {
                    state.words().to_owned()
                } else {
                    busy.join("; ")
                };
                // A pulse of one run already has its name over the line.
                let line = if pulse.runs.len() == 1 {
                    what
                } else {
                    format!("{}: {what}", run.label())
                };
                (state, line)
            })
            .collect()
    }
}

// ------------------------------------------------------------------ where the time went

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Spent {
    pub(crate) label: String,
    pub(crate) time: Ms,
    /// Nobody worked: something was waited for.
    pub(crate) waiting: bool,
}

impl Pulses {
    /// The four that took the longest in a pulse, work and waits apart.
    pub(crate) fn where_time_went(&self, pulse: &Pulse, now: Ms) -> Vec<Spent> {
        let mut spent = Vec::new();
        for agent in pulse.runs.iter().flat_map(|run| self.runs[*run].agents()) {
            let time = worked(agent, now);
            if time > 0 {
                spent.push(Spent {
                    label: agent.name.clone(),
                    time,
                    waiting: false,
                });
            }
            for (waits, what) in [
                (&[WaitFor::Review, WaitFor::Answer][..], "waiting for you"),
                (&[WaitFor::Quota][..], "waiting for quota"),
            ] {
                let time: Ms = agent
                    .waits
                    .iter()
                    .filter(|wait| waits.contains(&wait.wait))
                    .map(|wait| wait.end_ms.unwrap_or(now) - wait.start_ms)
                    .sum();
                if time > 0 {
                    spent.push(Spent {
                        label: format!("{} {what}", agent.name),
                        time,
                        waiting: true,
                    });
                }
            }
        }
        spent.sort_by(|a, b| b.time.cmp(&a.time).then(a.label.cmp(&b.label)));
        spent.truncate(4);
        spent
    }
}

// ------------------------------------------------------------------ the trace

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TraceRow {
    pub(crate) run: usize,
    /// The agent, by its place in the run; `None` is the run itself.
    pub(crate) agent: Option<usize>,
    pub(crate) depth: usize,
}

impl Pulses {
    /// A row for each run and each agent, further in the later it was started (`R29`).
    pub(crate) fn trace_rows(&self, pulse: &Pulse, folded: &HashSet<String>) -> Vec<TraceRow> {
        let mut rows = Vec::new();
        self.trace_into(pulse.root, 0, folded, &mut rows);
        rows
    }

    fn trace_into(
        &self,
        index: usize,
        depth: usize,
        folded: &HashSet<String>,
        rows: &mut Vec<TraceRow>,
    ) {
        let run = &self.runs[index];
        rows.push(TraceRow {
            run: index,
            agent: None,
            depth,
        });
        if !folded.contains(&run.data.id) {
            let own = run.data.agents.iter().enumerate();
            rows.extend(
                own.filter(|(_, agent)| !agent.action)
                    .map(|(agent, _)| TraceRow {
                        run: index,
                        agent: Some(agent),
                        depth: depth + 1,
                    }),
            );
        }
        let mut children = run.children.clone();
        children.sort_by_key(|child| self.runs[*child].order);
        for child in children {
            self.trace_into(child, depth + 1, folded, rows);
        }
    }
}

// ------------------------------------------------------------------ the grid

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cell {
    /// The definition of that run did not have this agent.
    Absent,
    /// The run ended before its turn.
    NotReached,
    Ran {
        state: State,
        turns: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GridRow {
    pub(crate) agent: String,
    pub(crate) name: String,
    pub(crate) cells: Vec<Cell>,
    /// Of the last runs it took part in, how many it failed.
    pub(crate) failed: usize,
    pub(crate) ran: usize,
    pub(crate) average: Option<Ms>,
    /// The branches it failed on.
    failed_on: Vec<String>,
    /// The only branch whose pipeline has it.
    pub(crate) only_on: Option<String>,
}

/// What repeats in the last runs, found by counting and never by a model (`R28`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pattern {
    pub(crate) name: String,
    pub(crate) failed: usize,
    pub(crate) of: usize,
    /// Every failure was on this branch.
    pub(crate) branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grid {
    pub(crate) lane: usize,
    /// The runs, the oldest first.
    pub(crate) runs: Vec<usize>,
    pub(crate) rows: Vec<GridRow>,
    pub(crate) pattern: Option<Pattern>,
}

impl Pulses {
    pub(crate) fn grid(&self, lane: usize, columns: usize, now: Ms) -> Grid {
        // A question to one agent runs that agent alone: it says nothing about the pipeline.
        let mut runs: Vec<usize> = (0..self.runs.len())
            .filter(|run| {
                let run = &self.runs[*run];
                let origin = run.data.origin.as_ref();
                run.lane == lane
                    && origin.is_none_or(|origin| origin.kind != RunLinkKind::Consultation)
            })
            .collect();
        let columns = columns.clamp(1, GRID_RUNS);
        runs.drain(..runs.len().saturating_sub(columns));
        let recent = &runs[runs.len().saturating_sub(PATTERN_RUNS)..];
        let rows: Vec<GridRow> = self.lanes[lane]
            .agents
            .iter()
            .filter(|(id, _)| runs.iter().any(|run| self.has_agent(*run, id)))
            .map(|(id, name)| {
                let cells = runs.iter().map(|run| self.cell(*run, id, now)).collect();
                let part: Vec<&Run> = recent
                    .iter()
                    .map(|run| &self.runs[*run])
                    .filter(|run| run.agent(id).is_some_and(|agent| !agent.turns.is_empty()))
                    .collect();
                let failures: Vec<&&Run> = part
                    .iter()
                    .filter(|run| {
                        run.agent(id).is_some_and(|agent| {
                            agent.turns.iter().any(|turn| turn.end == TurnEnd::Failed)
                        })
                    })
                    .collect();
                let mut failed_on: Vec<String> = failures
                    .iter()
                    .filter_map(|run| run.data.branch.clone())
                    .collect();
                failed_on.sort_unstable();
                failed_on.dedup();
                let done: Vec<Ms> = part
                    .iter()
                    .filter_map(|run| run.agent(id))
                    .filter(|agent| last_end(agent).is_some())
                    .map(|agent| worked(agent, now))
                    .collect();
                GridRow {
                    agent: id.clone(),
                    name: name.clone(),
                    cells,
                    failed: failures.len(),
                    ran: part.len(),
                    average: (!done.is_empty())
                        .then(|| done.iter().sum::<Ms>() / Ms::try_from(done.len()).unwrap_or(1)),
                    failed_on,
                    only_on: self.only_branch(&runs, id),
                }
            })
            .collect();
        let pattern = rows
            .iter()
            .filter(|row| row.failed > 0)
            // The first of those that failed the most, in the order of the pipeline.
            .rev()
            .max_by_key(|row| row.failed)
            .map(|row| Pattern {
                name: row.name.clone(),
                failed: row.failed,
                of: recent.len(),
                branch: match &row.failed_on[..] {
                    [only] => Some(only.clone()),
                    _ => None,
                },
            });
        Grid {
            lane,
            runs,
            rows,
            pattern,
        }
    }

    fn has_agent(&self, run: usize, agent: &str) -> bool {
        let run = &self.runs[run];
        run.data.roster.iter().any(|id| id == agent) || run.agent(agent).is_some()
    }

    fn cell(&self, run: usize, agent: &str, now: Ms) -> Cell {
        if !self.has_agent(run, agent) {
            return Cell::Absent;
        }
        match self.runs[run].agent(agent) {
            Some(found) if first_start(found).is_some() => Cell::Ran {
                state: agent_at(found, now),
                turns: rounds(found, Ms::MAX),
            },
            _ => Cell::NotReached,
        }
    }

    /// The branch an agent belongs to, when the pipeline of the others does not have it.
    fn only_branch(&self, runs: &[usize], agent: &str) -> Option<String> {
        let (with, without): (Vec<usize>, Vec<usize>) = runs
            .iter()
            .copied()
            .partition(|run| self.has_agent(*run, agent));
        let branch = self.runs[*with.first()?].data.branch.as_deref()?;
        let same = |run: &usize| self.runs[*run].data.branch.as_deref() == Some(branch);
        (!without.is_empty() && with.iter().all(same) && !without.iter().any(same))
            .then(|| branch.to_owned())
    }
}

// ------------------------------------------------------------------ search and filters

/// What the lanes leave lit (`N196`, `R32`): it never changes the branch of the project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) branch: Option<String>,
    pub(crate) states: Vec<State>,
    pub(crate) query: String,
}

impl Filter {
    pub(crate) fn is_empty(&self) -> bool {
        self.branch.is_none() && self.states.is_empty() && self.query.trim().is_empty()
    }
}

impl Pulses {
    pub(crate) fn passes(&self, pulse: &Pulse, filter: &Filter) -> bool {
        filter
            .branch
            .as_deref()
            .is_none_or(|branch| self.branch_of(pulse) == Some(branch))
            && (filter.states.is_empty() || filter.states.contains(&pulse.state))
            && (filter.query.trim().is_empty() || self.found(pulse, &filter.query).is_some())
    }

    /// Why a pulse answers a search: a run, an agent, an artifact, what it is about or a branch.
    pub(crate) fn found(&self, pulse: &Pulse, query: &str) -> Option<String> {
        let query = query.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&query);
        pulse
            .runs
            .iter()
            .map(|run| &self.runs[*run])
            .find_map(|run| {
                let label = run.label();
                if has(&label) {
                    return Some(label);
                }
                if let Some(agent) = run.agents().find(|agent| has(&agent.name)) {
                    return Some(format!("{} in {label}", agent.name));
                }
                if let Some(title) = run.data.title.as_ref().filter(|title| has(title)) {
                    return Some(title.clone());
                }
                let artifact = run
                    .agents()
                    .flat_map(|agent| &agent.artifacts)
                    .find(|name| has(name));
                if let Some(artifact) = artifact {
                    return Some(format!("{artifact} in {label}"));
                }
                run.data.branch.clone().filter(|branch| has(branch))
            })
    }

    /// The pulse before or after another one, among those the filter leaves (`R31`).
    pub(crate) fn neighbour(&self, pulse: usize, step: isize, filter: &Filter) -> Option<usize> {
        let mut at = pulse;
        loop {
            at = at.checked_add_signed(step)?;
            if self.passes(self.pulses.get(at)?, filter) {
                return Some(at);
            }
        }
    }
}

/// `4 min`, `2 h 05 min`, `12 s`.
pub(crate) fn duration(time: Ms) -> String {
    let time = time.max(0);
    if time < MINUTE {
        return format!("{} s", (time / SECOND).max(1));
    }
    let minutes = (time + MINUTE / 2) / MINUTE;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) if hours < 48 => format!("{hours} h"),
        (hours, minutes) if hours < 48 => format!("{hours} h {minutes} min"),
        (hours, _) => format!("{} days", hours / 24),
    }
}

/// `310k tokens`; a run no CLI measured says so.
pub(crate) fn tokens(count: Option<u64>) -> String {
    match count {
        None => "tokens not measured".into(),
        Some(count) if count >= 1_000_000 => {
            format!(
                "{}.{}M tokens",
                count / 1_000_000,
                count % 1_000_000 / 100_000
            )
        }
        Some(count) if count >= 1_000 => format!("{}k tokens", (count + 500) / 1_000),
        Some(1) => "1 token".into(),
        Some(count) => format!("{count} tokens"),
    }
}

pub(crate) fn is_implementation(lane: &Lane) -> bool {
    lane.id == IMPLEMENTATION_PIPELINE
}
