//! What the Home says of every project, worked out from what ran. No model writes any of it
//! (`N133`): the sentences of what happened, the numbers of the week and the next thing to
//! expect all come from the times the host recorded.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use chrono::NaiveDate;
use ikore_core::persistence_service::{
    DayUsage, IMPLEMENTATION_PIPELINE, NeedsYouItem, RunFiles, RunLinkKind, SessionStatus, WaitFor,
};

use crate::needs_you::words::{self, count, mark};
use crate::pulsations_v4::history::{DAY, MINUTE, Ms, Pulse, Pulses, Run, State, rounds, worked};
use crate::pulsations_v4::timeline::{clock, local};
use crate::widgets::StateMark;

pub(crate) const DAYS: usize = 7;
/// Lines of one kind before the rest is only counted.
const LINES: usize = 4;
/// Runs of a pipeline that stopped for the developer, before the next one can be expected.
const ENOUGH: usize = 2;
/// Names a chart of bars shows.
const BARS: usize = 6;

/// One project, as the Home knows it.
#[derive(Debug, Clone)]
pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) branch: Option<String>,
    pub(crate) pulses: Rc<Pulses>,
    /// Shared: the screen holds a project for each thing that is drawn of it.
    pub(crate) files: Rc<HashMap<String, RunFiles>>,
}

/// A question between agents is a run for the host, and only a step for the developer.
pub(super) fn counts(run: &Run) -> bool {
    run.data
        .origin
        .as_ref()
        .is_none_or(|origin| origin.kind != RunLinkKind::Consultation)
}

fn failed(run: &Run) -> bool {
    run.state() == State::Failed
}

impl Project {
    pub(crate) fn runs(&self) -> impl DoubleEndedIterator<Item = &Run> {
        self.pulses.runs.iter().filter(|run| counts(run))
    }

    /// How many run now, wait for the developer and wait for quota.
    pub(crate) fn now(&self) -> [usize; 3] {
        let mut seen = [0; 3];
        for run in self.runs().filter(|run| run.data.end_ms.is_none()) {
            match run.state() {
                State::Running | State::Asking => seen[0] += 1,
                State::NeedsYou => seen[1] += 1,
                State::WaitingQuota => seen[2] += 1,
                _ => {}
            }
        }
        seen
    }
}

// ------------------------------------------------------------------ since you left

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    /// The notes nobody opened yet.
    Ideas,
    Delivered,
    Failed,
    Finished,
    Changed,
}

impl Group {
    pub(crate) const ALL: [Self; 5] = [
        Self::Ideas,
        Self::Delivered,
        Self::Failed,
        Self::Finished,
        Self::Changed,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Ideas => "Ideas",
            Self::Delivered => "Delivered",
            Self::Failed => "Failed",
            Self::Finished => "Finished",
            Self::Changed => "Changed",
        }
    }
}

/// Where a line leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Aim {
    /// The new notes, one at a time (`R125`).
    Ideas,
    /// The thing is in the queue of this very screen.
    Queue(String),
    Run {
        project: String,
        run: String,
    },
    /// Everything that ran of a project.
    Lanes(String),
    /// It tells about several projects at once, and no screen has them all.
    Nowhere,
    File {
        project: String,
        path: String,
    },
}

impl Aim {
    pub(crate) fn words(&self) -> &'static str {
        match self {
            Self::Queue(_) => "Open in the queue",
            Self::Ideas => "Review new",
            Self::Run { .. } | Self::Lanes(_) => "Pulsations",
            Self::File { .. } => "Workspace",
            Self::Nowhere => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    /// The same thing keeps its id from one reading to the next: that is how it stays seen.
    pub(crate) id: String,
    pub(crate) group: Group,
    /// Id and name. `None` when it is about more than one.
    pub(crate) project: Option<(String, String)>,
    pub(crate) run: Option<String>,
    pub(crate) words: String,
    pub(crate) aim: Aim,
}

/// The files a run changed, by their names.
fn file_words(files: &RunFiles) -> String {
    let name = |path: &String| path.rsplit('/').next().unwrap_or(path).to_owned();
    match files.paths.as_slice() {
        [] => count(files.count, "file", "files"),
        [one] if files.count == 1 => name(one),
        [one, two] if files.count == 2 => format!("{} and {}", name(one), name(two)),
        [one, ..] => format!(
            "{} and {}",
            name(one),
            count(files.count - 1, "more file", "more files")
        ),
    }
}

/// The wait for quota a run came out of by itself.
fn quota_stretch(run: &Run) -> Option<(Ms, Ms)> {
    run.data
        .agents
        .iter()
        .flat_map(|agent| &agent.waits)
        .filter(|wait| wait.wait == WaitFor::Quota)
        .find_map(|wait| {
            let end = wait.end_ms?;
            (end - wait.start_ms >= MINUTE).then_some((wait.start_ms, end))
        })
}

/// Who failed, and what it said.
fn failure_words(run: &Run) -> String {
    if run.data.status == SessionStatus::Unconfirmed {
        return format!("{} was cut short when the app closed", run.label());
    }
    let who = run.agents().filter(|agent| agent.error.is_some()).last();
    match who.and_then(|agent| Some((&agent.name, agent.error.as_ref()?))) {
        Some((name, error)) => format!("{} failed in {name}: {error}", run.label()),
        None => format!("{} failed", run.label()),
    }
}

/// How many turns the agent that came back the most took.
fn most_rounds(run: &Run) -> usize {
    run.agents()
        .map(|agent| rounds(agent, Ms::MAX))
        .max()
        .unwrap_or_default()
}

/// What happened after `since`, in short sentences (`R75`).
pub(crate) fn tell(projects: &[&Project], needs: &[&NeedsYouItem], since: Ms) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut ended: Vec<(&Project, &Run, Ms)> = projects
        .iter()
        .flat_map(|project| project.runs().map(move |run| (*project, run)))
        .filter_map(|(project, run)| Some((project, run, run.data.end_ms?)))
        .filter(|(_, _, end)| *end >= since)
        .collect();
    // The newest first.
    ended.sort_by_key(|(project, run, end)| (-*end, project.id.clone(), run.data.id.clone()));
    let about = |project: &Project| Some((project.id.clone(), project.name.clone()));
    let line = |kind: &str, group, project: &Project, run: &Run, words, aim: Option<Aim>| Line {
        id: format!("{kind}:{}", run.data.id),
        group,
        project: about(project),
        run: Some(run.data.id.clone()),
        words,
        aim: aim.unwrap_or_else(|| Aim::Run {
            project: project.id.clone(),
            run: run.data.id.clone(),
        }),
    };
    // The one project that all of these are of.
    let only = |runs: &[(&Project, &Run)]| {
        let (first, _) = runs.first()?;
        let same = runs.iter().all(|(project, _)| project.id == first.id);
        same.then(|| (first.id.clone(), first.name.clone()))
    };
    let lanes = |project: &Option<(String, String)>| match project {
        Some((id, _)) => Aim::Lanes(id.clone()),
        None => Aim::Nowhere,
    };
    // What is beyond the lines of a kind is only counted. The newest one is part of its name: a
    // line that was seen is another one when something joins it.
    let rest = |group, runs: &[(&Project, &Run)], one: &str, many: &str| {
        let left = runs.get(LINES..).filter(|left| !left.is_empty())?;
        let project = only(left);
        Some(Line {
            id: format!("rest:{}:{}", Group::words(group), runs[0].1.data.id),
            group,
            aim: lanes(&project),
            project,
            run: None,
            words: format!("and {}", count(left.len(), one, many)),
        })
    };

    let done = |run: &Run| run.state() == State::Done;
    let implements = |run: &Run| run.data.pipeline_id == IMPLEMENTATION_PIPELINE;
    let delivered: Vec<_> = ended
        .iter()
        .filter(|(_, run, _)| done(run) && implements(run))
        .map(|(project, run, _)| (*project, *run))
        .collect();
    for (project, run) in delivered.iter().take(LINES) {
        let what = run.data.title.as_deref().unwrap_or("its change");
        let after = match most_rounds(run) {
            0 | 1 => String::new(),
            rounds => format!(", after {rounds} rounds"),
        };
        let words = format!("{} delivered {what}{after}", run.label());
        lines.push(line("run", Group::Delivered, project, run, words, None));
    }
    lines.extend(rest(
        Group::Delivered,
        &delivered,
        "more delivery",
        "more deliveries",
    ));

    // What failed and still waits is in the queue, where it is answered.
    let started = |item: &NeedsYouItem| item.since.as_deref().and_then(moment);
    for item in needs {
        if mark(item) != StateMark::Failed || started(item).is_none_or(|at| at < since) {
            continue;
        }
        lines.push(Line {
            id: item.id.clone(),
            group: Group::Failed,
            project: Some((item.project_id.clone(), item.project_name.clone())),
            run: item.run.as_ref().map(|run| run.execution_id.clone()),
            words: format!("{} · it waits in your queue", words::title(item)),
            aim: Aim::Queue(item.id.clone()),
        });
    }
    let broken: Vec<_> = ended
        .iter()
        .filter(|(_, run, _)| failed(run))
        .map(|(project, run, _)| (*project, *run))
        .collect();
    for (project, run) in broken.iter().take(LINES) {
        let words = failure_words(run);
        lines.push(line("run", Group::Failed, project, run, words, None));
    }
    lines.extend(rest(
        Group::Failed,
        &broken,
        "more failure",
        "more failures",
    ));

    // One line for all that ended well, and one for each run that got over the quota alone.
    let waited: Vec<_> = ended
        .iter()
        .filter(|(_, run, _)| done(run) && !implements(run))
        .filter_map(|(project, run, _)| Some((*project, *run, quota_stretch(run)?)))
        .take(LINES)
        .collect();
    let others: Vec<_> = ended
        .iter()
        .filter(|(_, run, _)| done(run) && !implements(run))
        .filter(|(_, run, _)| {
            !waited
                .iter()
                .any(|(_, known, _)| std::ptr::eq(*known, *run))
        })
        .map(|(project, run, _)| (*project, *run))
        .collect();
    if !others.is_empty() {
        let mut where_from: Vec<&str> = others.iter().map(|(from, _)| &*from.id).collect();
        where_from.sort_unstable();
        where_from.dedup();
        let one = only(&others);
        let what = if delivered.is_empty() && waited.is_empty() {
            count(others.len(), "run", "runs")
        } else {
            count(others.len(), "other run", "other runs")
        };
        let place = match one {
            Some(_) => String::new(),
            None => format!(" in {} projects", where_from.len()),
        };
        lines.push(Line {
            id: format!("finished:{}", others[0].1.data.id),
            group: Group::Finished,
            aim: lanes(&one),
            project: one,
            run: None,
            words: format!("{what} finished{place}"),
        });
    }
    for (project, run, (from, to)) in waited {
        let words = format!(
            "{} waited for quota from {} to {} and finished by itself",
            run.label(),
            clock(from),
            clock(to)
        );
        lines.push(line("run", Group::Finished, project, run, words, None));
    }

    // A delivery already says what it changed; here is what the other runs touched.
    let changed: Vec<_> = ended
        .iter()
        .filter(|(_, run, _)| !implements(run))
        .filter_map(|(project, run, _)| Some((*project, *run, project.files.get(&run.data.id)?)))
        .collect();
    for (project, run, files) in changed.iter().take(LINES) {
        let words = format!("{} changed {}", run.label(), file_words(files));
        let aim = files.paths.first().map(|path| Aim::File {
            project: project.id.clone(),
            path: path.clone(),
        });
        lines.push(line("files", Group::Changed, project, run, words, aim));
    }
    let touched: Vec<_> = changed.iter().map(|(from, run, _)| (*from, *run)).collect();
    lines.extend(rest(
        Group::Changed,
        &touched,
        "more run changed files",
        "more runs changed files",
    ));
    lines
}

pub(crate) fn moment(text: &str) -> Option<Ms> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

// ------------------------------------------------------------------ the week

/// Seven days in numbers. A day without any run has no typical pulsation and no rework.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Week {
    pub(crate) days: Vec<NaiveDate>,
    pub(crate) input: Vec<i64>,
    pub(crate) output: Vec<i64>,
    pub(crate) runs: Vec<usize>,
    pub(crate) failed: Vec<usize>,
    pub(crate) typical: Vec<Option<Ms>>,
    pub(crate) rework: Vec<Option<f32>>,
    pub(crate) typical_all: Option<Ms>,
    /// Part of the runs that came back to an agent, this week and the one before.
    pub(crate) rework_all: Option<f32>,
    pub(crate) rework_before: Option<f32>,
    /// Who failed, and how many times.
    pub(crate) failures: Vec<(String, usize)>,
    /// Part of the tokens of each model, in percent.
    pub(crate) models: Vec<(String, f32)>,
    /// How long each agent works in a run, on average.
    pub(crate) agents: Vec<(String, Ms)>,
}

impl Week {
    /// The same days with nothing in them.
    pub(crate) fn empty(days: &[NaiveDate]) -> Self {
        Self {
            days: days.to_vec(),
            input: vec![0; days.len()],
            output: vec![0; days.len()],
            runs: vec![0; days.len()],
            failed: vec![0; days.len()],
            typical: vec![None; days.len()],
            rework: vec![None; days.len()],
            ..Default::default()
        }
    }

    pub(crate) fn tokens(&self) -> i64 {
        self.input.iter().chain(&self.output).sum()
    }

    pub(crate) fn all_runs(&self) -> usize {
        self.runs.iter().sum()
    }

    pub(crate) fn all_failed(&self) -> usize {
        self.failed.iter().sum()
    }
}

fn median(values: &mut [Ms]) -> Option<Ms> {
    values.sort_unstable();
    match values.len() {
        0 => None,
        many if many % 2 == 1 => Some(values[many / 2]),
        many => Some((values[many / 2 - 1] + values[many / 2]) / 2),
    }
}

/// How long a pulsation took without the time it stood still for the developer: a review that
/// waited a night does not make a pulsation long.
fn took(pulses: &Pulses, pulse: &Pulse) -> Option<Ms> {
    let end = pulse.end?;
    let mut waits: Vec<(Ms, Ms)> = pulse
        .runs
        .iter()
        .flat_map(|run| &pulses.runs[*run].data.agents)
        .flat_map(|agent| &agent.waits)
        .filter(|wait| matches!(wait.wait, WaitFor::Review | WaitFor::Answer))
        .map(|wait| (wait.start_ms, wait.end_ms.unwrap_or(end).min(end)))
        .collect();
    waits.sort_unstable();
    let (mut still, mut reached) = (0, Ms::MIN);
    for (from, to) in waits {
        let from = from.max(reached);
        still += (to - from).max(0);
        reached = reached.max(to);
    }
    Some((end - pulse.start - still).max(0))
}

/// The tasks that needed another round or an adjustment of the developer (`R76`).
fn reworked(run: &Run) -> bool {
    most_rounds(run) > 1
}

fn share(runs: &[&Run]) -> Option<f32> {
    let again = runs.iter().filter(|run| reworked(run)).count();
    (!runs.is_empty()).then(|| again as f32 / runs.len() as f32)
}

/// The largest first, and the ones left out as one.
fn largest(all: HashMap<String, i64>) -> Vec<(String, i64)> {
    let mut all: Vec<_> = all.into_iter().filter(|(_, value)| *value > 0).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if all.len() > BARS {
        let left = all.split_off(BARS - 1);
        all.push(("Others".into(), left.iter().map(|(_, value)| value).sum()));
    }
    all
}

/// The days of the week that ends today, the oldest first.
pub(crate) fn last_days(now: Ms) -> Vec<NaiveDate> {
    let today = local(now).date_naive();
    (0..DAYS)
        .rev()
        .filter_map(|back| today.checked_sub_days(chrono::Days::new(back as u64)))
        .collect()
}

pub(crate) fn week(projects: &[&Project], usage: &[&DayUsage], now: Ms) -> Week {
    let today = local(now).date_naive();
    let days = last_days(now);
    let place = |at: Ms| {
        let day = local(at).date_naive();
        days.iter().position(|known| *known == day)
    };
    let mut week = Week::empty(&days);

    let mut models: HashMap<String, i64> = HashMap::new();
    for used in usage {
        let Some(day) = days.iter().position(|day| day.to_string() == used.day) else {
            continue;
        };
        week.input[day] += used.input;
        // What a provider only gives as a total is not lost.
        week.output[day] += used.output.max(used.total - used.input);
        *models.entry(used.model.clone()).or_default() += used.total;
    }
    let all: i64 = models.values().sum();
    week.models = largest(models)
        .into_iter()
        .map(|(name, tokens)| (name, tokens as f32 / all.max(1) as f32 * 100.0))
        .collect();

    let ended = |run: &&Run| {
        run.data.end_ms.is_some() && matches!(run.state(), State::Done | State::Failed)
    };
    let mut by_day: Vec<Vec<&Run>> = vec![Vec::new(); days.len()];
    let mut before: Vec<&Run> = Vec::new();
    let mut failures: HashMap<String, i64> = HashMap::new();
    let mut agents: BTreeMap<&str, (Ms, Ms)> = BTreeMap::new();
    let first = days.first().copied().unwrap_or(today);
    for run in projects
        .iter()
        .flat_map(|project| project.runs())
        .filter(ended)
    {
        let end = run.data.end_ms.unwrap_or_default();
        let Some(day) = place(end) else {
            let back = first - local(end).date_naive();
            if (1..=DAYS as i64).contains(&back.num_days()) {
                before.push(run);
            }
            continue;
        };
        week.runs[day] += 1;
        by_day[day].push(run);
        if failed(run) {
            week.failed[day] += 1;
            let who = run.agents().filter(|agent| agent.error.is_some()).last();
            let who = who.map_or(&run.data.pipeline_name, |agent| &agent.name);
            *failures.entry(who.clone()).or_default() += 1;
        }
        for agent in run.agents() {
            let time = agents.entry(&agent.name).or_default();
            time.0 += worked(agent, end);
            time.1 += 1;
        }
    }
    week.failures = largest(failures)
        .into_iter()
        .map(|(name, times)| (name, times.max(0) as usize))
        .collect();
    let mut agents: Vec<(String, Ms)> = agents
        .into_iter()
        .map(|(name, (time, runs))| (name.to_owned(), time / runs.max(1)))
        .filter(|(_, time)| *time > 0)
        .collect();
    agents.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    agents.truncate(BARS);
    week.agents = agents;

    let mut lengths: Vec<Vec<Ms>> = vec![Vec::new(); days.len()];
    for project in projects {
        for pulse in &project.pulses.pulses {
            if let Some(day) = pulse.end.and_then(place)
                && pulse.state == State::Done
                && let Some(time) = took(&project.pulses, pulse)
            {
                lengths[day].push(time);
            }
        }
    }
    let mut whole: Vec<Ms> = lengths.iter().flatten().copied().collect();
    week.typical_all = median(&mut whole);
    week.typical = lengths.iter_mut().map(|day| median(day)).collect();
    week.rework = by_day.iter().map(|day| share(day)).collect();
    week.rework_all = share(&by_day.concat());
    // Without every run of the week before, there is nothing to compare with.
    let whole = projects.iter().all(|project| !project.pulses.truncated);
    week.rework_before = share(&before).filter(|_| whole);
    week
}

/// `1.2M`, `84k`, `640`.
pub(crate) fn compact(value: i64) -> String {
    crate::shell::compact_count(value.max(0) as u64)
}

// ------------------------------------------------------------------ what comes next

/// The run that should stop for the developer first, and in how long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Expected {
    pub(crate) project: String,
    pub(crate) label: String,
    /// `None` when it took longer than the others already.
    pub(crate) left: Option<Ms>,
}

/// Looks at when the other runs of the same pipeline stopped for the developer.
pub(crate) fn expected(projects: &[&Project], now: Ms) -> Option<Expected> {
    let stopped = |run: &Run| {
        let waits = run.data.agents.iter().flat_map(|agent| &agent.waits);
        let first = waits
            .filter(|wait| matches!(wait.wait, WaitFor::Review | WaitFor::Answer))
            .map(|wait| wait.start_ms)
            .min()?;
        (first > run.data.start_ms).then(|| first - run.data.start_ms)
    };
    projects
        .iter()
        .flat_map(|project| project.runs().map(move |run| (*project, run)))
        .filter(|(_, run)| run.data.end_ms.is_none() && run.state() == State::Running)
        .filter_map(|(project, run)| {
            let mut known: Vec<Ms> = project
                .runs()
                .filter(|other| other.lane == run.lane && other.data.id != run.data.id)
                .filter_map(stopped)
                .collect();
            if known.len() < ENOUGH || stopped(run).is_some() {
                return None;
            }
            let left = median(&mut known)? - (now - run.data.start_ms);
            Some((left, project, run))
        })
        .min_by_key(|(left, _, run)| (*left, run.data.id.clone()))
        .map(|(left, project, run)| Expected {
            project: project.name.clone(),
            label: run.label(),
            left: (left >= MINUTE).then_some(left),
        })
}

// ------------------------------------------------------------------ the search

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Project(String),
    Need(String),
    Run { project: String, run: String },
}

/// Projects, what waits and runs, by name, agent, title or number (`QH2`).
pub(crate) fn search(projects: &[Project], needs: &[&NeedsYouItem], query: &str) -> Vec<Found> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let has = |text: &str| text.to_lowercase().contains(&query);
    let mut found: Vec<Found> = projects
        .iter()
        .filter(|project| has(&project.name))
        .take(3)
        .map(|project| Found::Project(project.id.clone()))
        .collect();
    found.extend(
        needs
            .iter()
            .filter(|item| has(&words::title(item)) || has(&words::place(item)))
            .take(4)
            .map(|item| Found::Need(item.id.clone())),
    );
    let mut runs: Vec<(&Project, &Run)> = projects
        .iter()
        .flat_map(|project| project.runs().map(move |run| (project, run)))
        .filter(|(_, run)| {
            has(&run.label())
                || run.data.title.as_deref().is_some_and(has)
                || run.agents().any(|agent| has(&agent.name))
        })
        .collect();
    runs.sort_by_key(|(_, run)| -run.data.start_ms);
    found.extend(runs.into_iter().take(6).map(|(project, run)| Found::Run {
        project: project.id.clone(),
        run: run.data.id.clone(),
    }));
    found
}

/// `Since yesterday at 19:02`, or since the day it was.
pub(crate) fn since_words(since: Ms, now: Ms) -> String {
    use crate::pulsations_v4::timeline::day_name;
    format!("Since {} at {}", day_name(since, now), clock(since))
}

/// The farthest the Home reads: the week, and the one before to compare with.
pub(crate) const REACH: Ms = 2 * DAYS as Ms * DAY;
