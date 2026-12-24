//! Where a creation stands (`N249`, `N257`): the six steps, who works on it, what is missing and
//! what each card of the plan says. Worked out from what the core read; nothing here draws.

use ikore_contracts::architecture::RuleChecker;
use ikore_contracts::forge::{
    ArchitectureBaseV1, ArchitectureViewV1, CheckSeverityV1, DependencyDirectionV1, FitMarkV1,
    PlanReviewVerdictV1, PlanTaskKindV1, RecommendationV1, RuptureAnalysisV1, RuptureDecisionV1,
    TaskFitV1,
};
use ikore_core::persistence_service::{CardDecision, CreationReading, CreationStep};

use super::desk::Desk;
use crate::needs_you::words::count;

pub(crate) const NAMES: [&str; 6] = [
    "Conversation",
    "Plan",
    "Assessment",
    "Dependencies",
    "Wave",
    "Ready",
];
pub(crate) const CONVERSATION: usize = 0;
pub(crate) const PLAN: usize = 1;
pub(crate) const ASSESSMENT: usize = 2;
pub(crate) const DEPENDENCIES: usize = 3;
pub(crate) const WAVE: usize = 4;
pub(crate) const READY: usize = 5;

/// Agents of the journey, by the id the core gives them.
pub(crate) const AMBER: &str = "amber";
pub(crate) const COMPASS: &str = "compass";
pub(crate) const PRUMO: &str = "prumo";
pub(crate) const SEXTANT: &str = "sextant";

pub(crate) fn step_index(step: CreationStep) -> usize {
    match step {
        CreationStep::Conversation | CreationStep::Archived | CreationStep::Stopped => CONVERSATION,
        CreationStep::Plan => PLAN,
        CreationStep::Assessment => ASSESSMENT,
        CreationStep::Dependencies => DEPENDENCIES,
        CreationStep::Wave => WAVE,
        CreationStep::Ready | CreationStep::Done => READY,
    }
}

/// Why a creation does not go on by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Halt {
    /// The plan, or another delivery, still fails after the automatic rounds (`N218`).
    Rounds,
    /// It spent its balance (`N255`).
    Balance,
    /// The approved plan could not be written to disk.
    Publication,
    /// The developer paused it.
    Paused,
    /// The app closed, or broke, while an agent worked.
    Interrupted,
}

/// Where a creation stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Standing {
    pub(crate) step: usize,
    pub(crate) done: [bool; 6],
    /// The agent that works, or that is next in line.
    pub(crate) working: Option<String>,
    pub(crate) halt: Option<Halt>,
    pub(crate) stopped: bool,
}

impl Standing {
    pub(crate) fn of(read: &CreationReading) -> Self {
        let view = &read.view;
        let stopped = matches!(view.step, CreationStep::Stopped | CreationStep::Archived);
        let step = if stopped {
            // It stays where it was: what was delivered says how far it went.
            if view.assessment.is_some() {
                ASSESSMENT
            } else if view.plan.is_some() {
                PLAN
            } else {
                CONVERSATION
            }
        } else {
            step_index(view.step)
        };
        let halt = match view.pause_reason.as_deref() {
            Some("budget") => Some(Halt::Balance),
            Some("publication_conflict" | "publication_pending") => Some(Halt::Publication),
            _ if read.pause.is_some() => Some(Halt::Rounds),
            _ if read.status == "interrupted" => Some(Halt::Interrupted),
            _ if read.status == "paused" && read.question.is_none() && !read.waits_for_review => {
                Some(Halt::Paused)
            }
            _ => None,
        };
        let agent = read
            .agents
            .iter()
            .find(|agent| agent.status == "running")
            .or_else(|| read.agents.iter().find(|agent| agent.status == "waiting"));
        let waits_for_you =
            read.question.is_some() || read.waits_for_review || halt.is_some() || stopped;
        let working = agent
            .filter(|_| !waits_for_you && step <= ASSESSMENT)
            .map(|agent| agent.name.clone());
        let mut done = [false; 6];
        for passed in done.iter_mut().take(step) {
            *passed = true;
        }
        if view.step == CreationStep::Done {
            done = [true; 6];
        }
        Self {
            step,
            done,
            working,
            halt,
            stopped,
        }
    }

    pub(crate) fn words(&self) -> String {
        if self.stopped {
            return "stopped".into();
        }
        match (&self.working, self.halt) {
            (_, Some(Halt::Rounds)) => "paused after the automatic rounds".into(),
            (_, Some(Halt::Balance)) => "spent its balance".into(),
            (_, Some(Halt::Publication)) => "could not write the plan".into(),
            (_, Some(Halt::Paused)) => "paused".into(),
            (_, Some(Halt::Interrupted)) => "stopped in the middle".into(),
            (Some(name), None) => format!("{name} is working"),
            (None, None) => "waits for you".into(),
        }
    }
}

/// An assessment that could be approved as it is: the purple dot says the agent settled the step
/// with confidence, and the developer only checks it (`R62`).
pub(crate) fn settled_by_agent(read: &CreationReading, desk: &Desk) -> [bool; 6] {
    let view = &read.view;
    let mut sure = [false; 6];
    let Some((_, assessment)) = &view.assessment else {
        return sure;
    };
    sure[ASSESSMENT] = assessment.recommendation == RecommendationV1::Approve
        && assessment.ice.confidence >= 3
        && open_conflicts(read) == 0;
    sure[DEPENDENCIES] = assessment.dependencies.is_empty();
    // With Now full, or behind a feature that is not delivered, there is nothing to weigh.
    let waits = assessment.dependencies.iter().any(|link| {
        link.direction == DependencyDirectionV1::Waits
            && link.confidence >= 4
            && desk.card(&link.feature_id).is_some()
    });
    sure[WAVE] = waits || desk.in_now() >= desk.limit;
    sure
}

/// Why an agent does not go on: what its rounds failed on, or the error that stopped it. The core
/// keeps some reasons as a word of its own, which the title of the bar already says.
pub(crate) fn trouble(read: &CreationReading) -> (Vec<String>, bool) {
    let lines = read
        .pause
        .as_ref()
        .map(|pause| pause.lines.clone())
        .unwrap_or_default();
    if !lines.is_empty() {
        return (lines, false);
    }
    let said = read
        .view
        .pause_reason
        .iter()
        .chain(read.pause.iter().filter_map(|pause| pause.reason.as_ref()))
        .filter(|reason| reason.contains(' '))
        .chain(read.agents.iter().filter_map(|agent| agent.error.as_ref()))
        .next();
    (said.cloned().into_iter().collect(), said.is_some())
}

// ------------------------------------------------------------------ architecture

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConflictState {
    Open,
    /// The alternative is being written, or compared.
    Analysing,
    /// The analysis is ready: the developer decides.
    Analysed,
    Broken,
    NotAConflict,
}

pub(crate) fn conflict_state(analysis: &RuptureAnalysisV1) -> ConflictState {
    match analysis.state.as_str() {
        "planning" | "comparing" => ConflictState::Analysing,
        "review" => ConflictState::Analysed,
        "decided" => ConflictState::Broken,
        "not_conflict" => ConflictState::NotAConflict,
        _ => ConflictState::Open,
    }
}

pub(crate) fn architecture(read: &CreationReading) -> Option<&ArchitectureViewV1> {
    read.view.architecture.as_ref()
}

pub(crate) fn conflicts(read: &CreationReading) -> &[RuptureAnalysisV1] {
    architecture(read)
        .map(|architecture| architecture.ruptures.as_slice())
        .unwrap_or_default()
}

pub(crate) fn open_conflicts(read: &CreationReading) -> usize {
    conflicts(read)
        .iter()
        .filter(|analysis| {
            !matches!(
                conflict_state(analysis),
                ConflictState::Broken | ConflictState::NotAConflict
            )
        })
        .count()
}

pub(crate) fn rule_statement(read: &CreationReading, rule: &str) -> String {
    architecture(read)
        .and_then(|architecture| {
            let rules = &architecture.context.rules;
            rules.iter().find(|known| known.id == rule)
        })
        // The names of the code come between backticks, as Sky writes them.
        .map(|rule| rule.statement.replace('`', ""))
        .unwrap_or_default()
}

pub(crate) fn checked_by_agent(read: &CreationReading, rule: &str) -> bool {
    architecture(read)
        .and_then(|architecture| {
            let rules = &architecture.context.rules;
            rules.iter().find(|known| known.id == rule)
        })
        .is_some_and(|rule| rule.checker == RuleChecker::Agent)
}

/// `2026-12-23T…` as `Dec 23`, or nothing when it is not a date.
pub(crate) fn short_date(text: &str) -> Option<String> {
    let date = chrono::NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()?;
    Some(date.format("%b %-d").to_string())
}

/// What the app compares the plan with (`N280`): the three cases, in one line.
pub(crate) fn base_words(architecture: &ArchitectureViewV1) -> String {
    let context = &architecture.context;
    match context.base {
        ArchitectureBaseV1::A => {
            let rules = count(context.rules.len(), "accepted rule", "accepted rules");
            match context.portrait_revision.as_deref().and_then(short_date) {
                Some(day) => format!("{rules} · portrait of {day}"),
                None => rules,
            }
        }
        ArchitectureBaseV1::B => "Stars only, no rules · compared with seen patterns".into(),
        ArchitectureBaseV1::C => "no Sky · compared with seen patterns in the touched parts".into(),
    }
}

pub(crate) fn has_rules(architecture: &ArchitectureViewV1) -> bool {
    architecture.context.base == ArchitectureBaseV1::A && !architecture.context.rules.is_empty()
}

/// The mark of a task (`N278`). A break already decided is an exception, not an alarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mark {
    Fits,
    Extends,
    Breaks(String),
    Excepted { rule: String, how: &'static str },
    ToCheck(String),
}

pub(crate) fn decision_words(decision: &RuptureDecisionV1) -> &'static str {
    match decision {
        RuptureDecisionV1::ChangeRule { .. } => "rule changed",
        RuptureDecisionV1::Exception { .. } => "exception",
        RuptureDecisionV1::TemporaryException { .. } => "temporary exception",
    }
}

/// How the break of a rule was approved, if it was.
pub(crate) fn approved_break<'a>(
    read: &'a CreationReading,
    rule: &str,
) -> Option<&'a ikore_contracts::forge::ApproveRuptureV1> {
    let analysis = conflicts(read).iter().find(|a| a.rule_id == rule)?;
    if conflict_state(analysis) != ConflictState::Broken {
        return None;
    }
    read.ruptures.get(rule)?.request.as_ref()
}

pub(crate) fn marks(read: &CreationReading, fit: &TaskFitV1) -> Vec<Mark> {
    let mut marks: Vec<Mark> = fit
        .broken_rules
        .iter()
        .map(|rule| match approved_break(read, rule) {
            Some(request) => Mark::Excepted {
                rule: rule.clone(),
                how: decision_words(&request.decision),
            },
            None => Mark::Breaks(rule.clone()),
        })
        .collect();
    if marks.is_empty() {
        marks.push(match fit.mark {
            FitMarkV1::Extends => Mark::Extends,
            _ => Mark::Fits,
        });
    }
    let decided = |rule: &str| {
        conflicts(read)
            .iter()
            .any(|a| a.rule_id == rule && conflict_state(a) == ConflictState::NotAConflict)
    };
    marks.extend(
        fit.to_check
            .iter()
            .filter(|rule| !decided(rule))
            .map(|rule| Mark::ToCheck(rule.clone())),
    );
    marks
}

/// "3 fit · 1 extends · 1 breaks R-07 · new dependency: ikore-ui → rusqlite".
pub(crate) fn fit_words(read: &CreationReading) -> String {
    let Some(architecture) = architecture(read) else {
        return String::new();
    };
    if architecture.fits.is_empty() {
        return "no tasks yet".into();
    }
    let of = |mark: FitMarkV1| {
        architecture
            .fits
            .iter()
            .filter(|fit| fit.mark == mark)
            .count()
    };
    let mut parts = Vec::new();
    let fits = of(FitMarkV1::Fits);
    if fits > 0 {
        parts.push(count(fits, "fits", "fit"));
    }
    let extends = of(FitMarkV1::Extends);
    if extends > 0 {
        parts.push(count(extends, "extends", "extend"));
    }
    let breaking: Vec<&TaskFitV1> = architecture
        .fits
        .iter()
        .filter(|fit| !fit.broken_rules.is_empty())
        .collect();
    if !breaking.is_empty() {
        let mut rules: Vec<&str> = breaking
            .iter()
            .flat_map(|fit| fit.broken_rules.iter().map(String::as_str))
            .collect();
        rules.sort_unstable();
        rules.dedup();
        parts.push(format!(
            "{} {}",
            count(breaking.len(), "breaks", "break"),
            rules.join(" and ")
        ));
        let new = breaking.iter().flat_map(|fit| &fit.dependencies).next();
        if let Some(new) = new {
            parts.push(format!("new dependency: {} → {}", new.from, new.to));
        }
    }
    parts.join(" · ")
}

// ------------------------------------------------------------------ the plan

pub(crate) fn plan_kind_words(kind: PlanTaskKindV1) -> &'static str {
    match kind {
        PlanTaskKindV1::Bug => "bug",
        PlanTaskKindV1::Adjustment => "adjustment",
        PlanTaskKindV1::Improvement => "improvement",
        PlanTaskKindV1::Refactor => "refactor",
        PlanTaskKindV1::Feature => "feature",
        PlanTaskKindV1::Foundation => "foundation",
    }
}

/// What the developer answered of the plan on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Answers {
    pub(crate) criteria: usize,
    pub(crate) tasks: usize,
    pub(crate) accepted_criteria: usize,
    pub(crate) accepted_tasks: usize,
    /// Cards with something to change: they ask for another plan.
    pub(crate) changes: usize,
}

impl Answers {
    pub(crate) fn of(read: &CreationReading) -> Self {
        let Some((_, plan)) = &read.view.plan else {
            return Self::default();
        };
        let decision = |id: &str| read.plan_cards.get(id).map(|card| card.decision);
        let accepted = |ids: Vec<&str>| {
            ids.into_iter()
                .filter(|id| decision(id) == Some(CardDecision::Accept))
                .count()
        };
        Self {
            criteria: plan.criteria.len(),
            tasks: plan.tasks.len(),
            accepted_criteria: accepted(plan.criteria.iter().map(|c| c.id.as_str()).collect()),
            accepted_tasks: accepted(plan.tasks.iter().map(|t| t.id.as_str()).collect()),
            changes: read
                .plan_cards
                .values()
                .filter(|card| card.decision != CardDecision::Accept)
                .count(),
        }
    }

    pub(crate) fn open(&self) -> usize {
        (self.criteria + self.tasks)
            .saturating_sub(self.accepted_criteria + self.accepted_tasks + self.changes)
    }
}

/// The points Prumo raised that are about no card.
pub(crate) fn general_caveats(read: &CreationReading) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some((_, review)) = &read.view.plan_review {
        let known = |id: &str| {
            read.view.plan.as_ref().is_some_and(|(_, plan)| {
                plan.criteria.iter().any(|c| c.id == id) || plan.tasks.iter().any(|t| t.id == id)
            })
        };
        for finding in &review.findings {
            if finding.verdict != PlanReviewVerdictV1::Ok && !known(&finding.target_id) {
                lines.push(finding.reason.clone());
            }
        }
    }
    for finding in &read.view.plan_findings {
        if finding.severity != CheckSeverityV1::Medium {
            lines.push(finding.message.clone());
        }
    }
    lines
}

// ------------------------------------------------------------------ what is missing

/// What still has to happen before the feature can be created, in the order of the journey.
pub(crate) fn missing(read: &CreationReading) -> Vec<&'static str> {
    let standing = Standing::of(read);
    let mut missing = Vec::new();
    if !standing.done[CONVERSATION] {
        missing.push("finish the conversation");
    }
    if !standing.done[PLAN] {
        missing.push("answer the plan");
    }
    if open_conflicts(read) > 0 {
        missing.push("decide the architecture conflict");
    }
    if !read.flagged_assumptions.is_empty() {
        missing.push("settle the flagged assumption");
    }
    if read
        .view
        .checklist_flags
        .values()
        .any(|(flagged, _)| *flagged)
    {
        missing.push("settle the flagged check");
    }
    if read.view.approved_versions.is_none() {
        missing.push("approve the assessment");
    }
    if !standing.done[DEPENDENCIES] {
        missing.push("check the dependencies");
    }
    if !standing.done[WAVE] {
        missing.push("choose the wave");
    }
    missing
}

/// Why an approval waits, in words for a button that is off.
pub(crate) fn approval_blocked(read: &CreationReading) -> Option<String> {
    let conflicts = open_conflicts(read);
    if conflicts > 0 {
        return Some(format!(
            "Decide {} first.",
            count(
                conflicts,
                "the architecture conflict",
                "architecture conflicts"
            )
            .trim_start_matches("1 ")
        ));
    }
    if !read.flagged_assumptions.is_empty() {
        return Some(
            "A flagged assumption holds the approval: answer it in the conversation.".into(),
        );
    }
    if read
        .view
        .checklist_flags
        .values()
        .any(|(flagged, _)| *flagged)
    {
        return Some("A flagged check of the plan holds the approval.".into());
    }
    (!read.waits_for_review).then(|| "The assessment is not ready yet.".into())
}

/// The links the developer accepted, as `(feature, prerequisite)`.
pub(crate) fn accepted_links(read: &CreationReading) -> Vec<(String, String)> {
    let me = &read.view.feature_id;
    read.dependency_cards
        .iter()
        .filter(|(_, card)| card.decision == CardDecision::Accept)
        .filter_map(|(key, _)| match key.split_once(':')? {
            ("waits", other) => Some((me.clone(), other.to_owned())),
            ("frees", other) => Some((other.to_owned(), me.clone())),
            _ => None,
        })
        .collect()
}
