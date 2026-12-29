//! What each waiting thing says and which answers it takes (`N163`, `N166`, `N218`, `I97`).
//! Pure: the card, the keyboard and the tests read the same list.

use ikore_contracts::architecture::RuleBand;
use ikore_core::orchestration::decisions::{
    PendingDecision, PendingDecisionAction, PendingDecisionKind,
};
use ikore_core::persistence_service::{
    CardAnswer, CardKind, ChangedFile, FeatureAsk, Held, Need, NeedsYouItem, ProposalAnswer,
    QuotaWait, ReviewSize, StageFailureDecision,
};

use crate::time::clock_label;
use crate::widgets::{ButtonVariant, StateMark};

/// Days an exception goes on when the developer extends it from the card.
pub(crate) const EXTENSION_DAYS: i64 = 30;

/// What the developer writes before the answer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writing {
    /// The general note of "Request adjustment" (`N121`).
    Adjustment,
    /// An answer in the developer's own words (`N47`).
    Answer,
    /// The agent's result, edited (`N48`).
    Result,
    /// The text of a decision the app saw in the code.
    Decision,
}

impl Writing {
    /// The name its unsent text is kept under.
    pub(crate) fn field(self) -> &'static str {
        match self {
            Self::Adjustment => "adjustment",
            Self::Answer => "answer",
            Self::Result => "result",
            Self::Decision => "decision",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Act {
    /// The suggestion of a question, by its position.
    Choose(usize),
    Approve,
    /// The whole change on a page of its own.
    Review,
    Write(Writing),
    MoreRound,
    Stop,
    /// The run without quota tries again now.
    TryNow,
    /// The developer saw it and lets it wait.
    LetItWait,
    /// Goes where the thing lives.
    Open,
    Stage(StageFailureDecision),
    Verifier {
        retry: bool,
    },
    Card(CardAnswer),
    Proposal(ProposalAnswer),
    LeaveFeature,
    MoreBudget,
}

/// A question before an act that cannot be taken back. The safe answer has the focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Confirm {
    pub(crate) question: String,
    pub(crate) yes: &'static str,
    pub(crate) no: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Choice {
    pub(crate) slug: &'static str,
    pub(crate) label: String,
    pub(crate) act: Act,
    pub(crate) variant: ButtonVariant,
    pub(crate) confirm: Option<Confirm>,
}

impl Choice {
    fn new(slug: &'static str, label: impl Into<String>, act: Act, variant: ButtonVariant) -> Self {
        Self {
            slug,
            label: label.into(),
            act,
            variant,
            confirm: None,
        }
    }

    fn first(slug: &'static str, label: impl Into<String>, act: Act) -> Self {
        Self::new(slug, label, act, ButtonVariant::Primary)
    }

    fn other(slug: &'static str, label: impl Into<String>, act: Act) -> Self {
        Self::new(slug, label, act, ButtonVariant::Secondary)
    }

    fn asks(mut self, question: String, yes: &'static str, no: &'static str) -> Self {
        self.confirm = Some(Confirm { question, yes, no });
        self
    }
}

pub(crate) fn mark(item: &NeedsYouItem) -> StateMark {
    match &item.need {
        Need::Quota(quota) if quota.gave_up => StateMark::Failed,
        Need::Quota(_) => StateMark::WaitingQuota,
        Need::LoopExhausted { .. } | Need::CreationStopped { .. } => StateMark::Failed,
        Need::Decision(decision) => match decision.kind {
            PendingDecisionKind::StageFailure
            | PendingDecisionKind::VerificationError
            | PendingDecisionKind::CliFallback => StateMark::Failed,
            _ => StateMark::NeedsYou,
        },
        _ => StateMark::NeedsYou,
    }
}

pub(crate) fn count(count: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(count), if count == 1 { one } else { many })
}

/// `4,812`.
fn number(value: usize) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// `holds 3 files that #45 and #46 wait for`.
pub(crate) fn held_text(held: &Held) -> Option<String> {
    let runs: Vec<String> = held
        .runs
        .iter()
        .map(|number| format!("#{number}"))
        .collect();
    let who = match runs.as_slice() {
        [] => None,
        [one] => Some(format!("{one} waits")),
        [rest @ .., last] => Some(format!("{} and {last} wait", rest.join(", "))),
    };
    match (held.files, who) {
        (0, None) => None,
        (0, Some(who)) => Some(format!("{who} for it")),
        (files, None) => Some(format!("holds {}", count(files, "file", "files"))),
        (files, Some(who)) => Some(format!(
            "holds {} that {who} for",
            count(files, "file", "files")
        )),
    }
}

pub(crate) fn size_text(size: &ReviewSize) -> String {
    let mut text = format!(
        "{} · +{} −{}",
        count(size.files.len(), "file", "files"),
        size.added,
        size.removed
    );
    let large = size.files.iter().filter(|file| file.uncounted).count();
    if large > 0 {
        text.push_str(&format!(
            " · {} too large to count",
            if large == size.files.len() {
                "all".to_owned()
            } else {
                large.to_string()
            }
        ));
    }
    text
}

/// The files a card lists, and what it leaves out.
pub(crate) fn listed_files(size: &ReviewSize) -> (&[ChangedFile], Option<(usize, usize, usize)>) {
    const SHOWN: usize = 3;
    // One line more is shown rather than hidden behind "and 1 more".
    if size.files.len() <= SHOWN + 1 {
        return (&size.files, None);
    }
    let (shown, rest) = size.files.split_at(SHOWN);
    let sum = rest.iter().fold((0, 0), |sum, file| {
        (sum.0 + file.added, sum.1 + file.removed)
    });
    (shown, Some((rest.len(), sum.0, sum.1)))
}

/// The provider as people write it.
pub(crate) fn provider(backend: &str) -> String {
    let mut letters = backend.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn agent(item: &NeedsYouItem) -> &str {
    item.agent.as_deref().unwrap_or("The agent")
}

/// `Implementation #43`: the run that waits, or what the thing is about.
pub(crate) fn place(item: &NeedsYouItem) -> String {
    match (&item.run, &item.need) {
        (Some(run), _) if run.pipeline_id.is_some() => format!("{} #{}", run.name, run.number),
        (Some(run), _) => format!("Implementation #{}", run.number),
        (None, Need::Decision(decision)) => match decision.kind {
            PendingDecisionKind::BaseReview => "Project base".into(),
            _ => "Forge".into(),
        },
        (None, Need::Feature { .. } | Need::CreationStopped { .. }) => "Forge".into(),
        (None, _) => "Architecture".into(),
    }
}

fn decision_title(decision: &PendingDecision) -> String {
    let stage = decision
        .stage
        .as_deref()
        .map(|stage| crate::pipelines_v4::blocks::readable_id(&stage.to_ascii_lowercase()))
        .unwrap_or_else(|| "The stage".into());
    let name = &decision.title;
    match decision.kind {
        PendingDecisionKind::ArtifactReview => {
            format!("{stage} finished and waits for your review")
        }
        PendingDecisionKind::Clarification => format!("{stage} has questions about {name}"),
        PendingDecisionKind::PathConfirmation => format!("Confirm where {name} goes"),
        PendingDecisionKind::StageFailure => format!("{stage} failed on {name}"),
        PendingDecisionKind::ScopeRequest => format!("{stage} asks for more files"),
        PendingDecisionKind::CliFallback => format!("{stage} lost its CLI and needs another model"),
        PendingDecisionKind::VerificationError => format!("A check of {stage} could not run"),
        PendingDecisionKind::ForgeQuestions => format!("{name} waits for your answers"),
        PendingDecisionKind::DescriptionReview => format!("Confirm the description of {name}"),
        PendingDecisionKind::BaseReview => "The project base needs your review".into(),
        PendingDecisionKind::Delivery => format!("{name} is ready for your final review"),
    }
}

pub(crate) fn title(item: &NeedsYouItem) -> String {
    match &item.need {
        Need::Question { checkpoint, .. } => {
            let prompt = checkpoint
                .question
                .as_ref()
                .map(|question| question.prompt.trim())
                .unwrap_or_default();
            format!("{} asks: {}", agent(item), prompt)
        }
        Need::Review { .. } => format!("{} finished and waits for your review", agent(item)),
        Need::LoopExhausted { checkpoint, .. } => format!(
            "{} still fails after {}",
            agent(item),
            count(checkpoint.rounds as usize, "round", "rounds")
        ),
        Need::Quota(quota) if quota.gave_up => format!(
            "{} could not go on without {} quota",
            place(item),
            provider(&quota.backend)
        ),
        Need::Quota(quota) => {
            format!(
                "{} waits for {} quota",
                place(item),
                provider(&quota.backend)
            )
        }
        Need::Decision(decision) => decision_title(decision),
        Need::ObservedDecision { proposal, .. } => {
            format!("Is this a rule? {}", proposal.decision.title)
        }
        Need::Architecture { card, .. } => match card.kind {
            CardKind::ManualException => match &card.path {
                Some(path) => format!("A rule got an exception in {path}"),
                None => "A change by hand broke a rule".into(),
            },
            CardKind::ExceptionExpired => match &card.path {
                Some(path) => format!("The exception of {path} ended"),
                None => "An exception to a rule ended".into(),
            },
            CardKind::UpdatePortrait => "The structure changed a lot since its portrait".into(),
            CardKind::PortraitPart => match &card.part {
                Some(part) => format!("{part} is charted and can get its portrait"),
                None => "A part is charted and can get its portrait".into(),
            },
        },
        Need::Feature { ask, title, .. } => match ask {
            FeatureAsk::ReviewPlan => format!("Review the plan of {title}?"),
            FeatureAsk::FullAnalysis => format!("{title} broke a rule before the full analysis"),
            FeatureAsk::SavePatterns => format!("Save the patterns of {title} as rules?"),
        },
        Need::CreationStopped { title, reason, .. } => match reason.as_str() {
            "budget" => format!("The creation of {title} spent its budget"),
            _ => format!("{title} could not be published"),
        },
    }
}

fn quota_text(quota: &QuotaWait) -> String {
    let account = format!("Account {}", quota.account);
    if quota.gave_up {
        return format!("{account} · the app stopped trying by itself");
    }
    match quota.until.as_deref().and_then(clock_label) {
        Some(time) => format!("{account} is at 100% · goes on by itself at {time}"),
        None => format!("{account} is at 100% · the provider did not say when it is back"),
    }
}

/// One quiet line under the title: what is needed to decide.
pub(crate) fn summary(item: &NeedsYouItem) -> Option<String> {
    let text = match &item.need {
        Need::Question {
            position, total, ..
        } => (*total > 1).then(|| format!("Question {} of {total}", position + 1)),
        Need::Review { checkpoint, size } => {
            let mut parts = Vec::new();
            if !size.files.is_empty() {
                parts.push(size_text(size));
            }
            if checkpoint.rounds > 0 {
                parts.push(format!(
                    "passed after {}",
                    count(checkpoint.rounds as usize, "round", "rounds")
                ));
            }
            (!parts.is_empty()).then(|| parts.join(" · "))
        }
        Need::LoopExhausted { failure, .. } => failure
            .reason
            .clone()
            .or_else(|| Some("The pipeline paused.".into())),
        Need::Quota(quota) => Some(quota_text(quota)),
        Need::Decision(decision) => decision
            .description
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned),
        Need::ObservedDecision { proposal, left, .. } => {
            let decision = &proposal.decision;
            let mut text = format!(
                "{}\n{}",
                decision.statement,
                count(decision.cases as usize, "case", "cases")
            );
            if !decision.exceptions.is_empty() {
                text.push_str(&format!(
                    ", {}",
                    count(decision.exceptions.len(), "exception", "exceptions")
                ));
            }
            if *left > 1 {
                text.push_str(&format!(" · {} more after this one", left - 1));
            }
            Some(text)
        }
        Need::Architecture { card, rule } => match card.kind {
            CardKind::ManualException | CardKind::ExceptionExpired => rule.clone(),
            CardKind::UpdatePortrait => card
                .detail
                .get("changes")
                .and_then(|changes| changes.as_array())
                .map(|changes| {
                    changes
                        .iter()
                        .filter_map(|change| change.as_str())
                        .collect::<Vec<_>>()
                        .join(" · ")
                }),
            CardKind::PortraitPart => None,
        },
        Need::Feature { ask, .. } => Some(
            match ask {
                FeatureAsk::ReviewPlan => "It was planned under a rule that changed since.",
                FeatureAsk::FullAnalysis => {
                    "You chose to break it at once. The comparison of alternatives, cost and risk is still to be read."
                }
                FeatureAsk::SavePatterns => {
                    "It is the first feature here: what it settled can guide the next ones."
                }
            }
            .into(),
        ),
        Need::CreationStopped { reason, .. } => Some(
            match reason.as_str() {
                "budget" => "It paused before the next step. Nothing was lost.",
                _ => "The files changed while it was being written.",
            }
            .into(),
        ),
    };
    text.filter(|text| !text.trim().is_empty())
}

fn stop(item: &NeedsYouItem) -> Choice {
    let mut question = format!("Stop {}?", place(item));
    if item.held.files > 0 {
        question.push_str(&format!(
            " It lets go of {}.",
            count(item.held.files, "file", "files")
        ));
    }
    question.push_str(" The files stay as they are.");
    Choice::new("stop", "Stop", Act::Stop, ButtonVariant::Danger)
        .asks(question, "Stop it", "Not now")
}

fn stage_choices(decision: &PendingDecision) -> Vec<Choice> {
    let mut choices = Vec::new();
    let has = |action| decision.actions.contains(&action);
    if has(PendingDecisionAction::GrantScope) {
        choices.push(Choice::first("open", "See what it asks for", Act::Open));
    }
    if has(PendingDecisionAction::Retry) {
        choices.push(Choice::first(
            "retry",
            "Try again",
            Act::Stage(StageFailureDecision::RetryStage),
        ));
    }
    if has(PendingDecisionAction::RequestRevision) {
        choices.push(Choice::first(
            "return",
            "Give it back to the agent",
            Act::Stage(StageFailureDecision::RequestRevision),
        ));
    }
    if !has(PendingDecisionAction::GrantScope) {
        choices.push(Choice::other("open", "Open the failure", Act::Open));
    }
    if has(PendingDecisionAction::ContinueAnyway) {
        choices.push(
            Choice::other(
                "anyway",
                "Go on anyway",
                Act::Stage(StageFailureDecision::ContinueAnyway),
            )
            .asks(
                "Go on with a check that failed?".into(),
                "Go on anyway",
                "Not now",
            ),
        );
    }
    // Only one of them is the suggestion.
    for choice in choices.iter_mut().skip(1) {
        choice.variant = ButtonVariant::Secondary;
    }
    if let Some(first) = choices.first_mut() {
        first.variant = ButtonVariant::Primary;
    }
    choices
}

fn decision_choices(item: &NeedsYouItem, decision: &PendingDecision) -> Vec<Choice> {
    match decision.kind {
        PendingDecisionKind::ArtifactReview => vec![
            Choice::first("review", "Open the review", Act::Open),
            Choice::other(
                "adjust",
                "Request adjustment",
                Act::Write(Writing::Adjustment),
            ),
        ],
        PendingDecisionKind::StageFailure | PendingDecisionKind::ScopeRequest => {
            let mut choices = stage_choices(decision);
            if decision.actions.contains(&PendingDecisionAction::Abort) {
                choices.push(stop(item));
            }
            choices
        }
        PendingDecisionKind::VerificationError => vec![
            Choice::first(
                "verify",
                "Run the check again",
                Act::Verifier { retry: true },
            ),
            Choice::other("skip", "Go on without it", Act::Verifier { retry: false }).asks(
                "Go on without this check? The delivery will say it was not verified.".into(),
                "Go on without it",
                "Not now",
            ),
            Choice::other("open", "Open the review", Act::Open),
        ],
        PendingDecisionKind::CliFallback => {
            vec![Choice::first("open", "Choose a model", Act::Open)]
        }
        PendingDecisionKind::Clarification | PendingDecisionKind::ForgeQuestions => {
            vec![Choice::first("open", "Open the questions", Act::Open)]
        }
        PendingDecisionKind::PathConfirmation => {
            vec![Choice::first("open", "See the files", Act::Open)]
        }
        PendingDecisionKind::DescriptionReview => {
            vec![Choice::first("open", "Read the description", Act::Open)]
        }
        PendingDecisionKind::BaseReview => {
            vec![Choice::first("open", "Open the reconciliation", Act::Open)]
        }
        PendingDecisionKind::Delivery => {
            vec![Choice::first("open", "Open the delivery", Act::Open)]
        }
    }
}

/// Every answer the thing takes, the suggested one first. A question's suggestions come as
/// [`Act::Choose`], in the order the agent gave them, with the recommended one first (`N47`).
pub(crate) fn choices(item: &NeedsYouItem) -> Vec<Choice> {
    match &item.need {
        Need::Question { checkpoint, .. } => {
            let mut choices: Vec<Choice> = checkpoint
                .question
                .iter()
                .flat_map(|question| &question.options)
                .enumerate()
                .map(|(index, option)| Choice {
                    variant: if option.recommended && index == 0 {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    ..Choice::other("option", option.label.clone(), Act::Choose(index))
                })
                .collect();
            choices.push(Choice {
                variant: if choices.is_empty() {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                },
                ..Choice::other(
                    "answer",
                    "Answer in your words",
                    Act::Write(Writing::Answer),
                )
            });
            choices
        }
        // The plan and the assessment of a feature have checks of their own, in the Forge.
        Need::Review { .. } if item.creation_of.is_some() => {
            vec![Choice::first("open", "Open it in the Forge", Act::Open)]
        }
        Need::Review { size, .. } if size.is_big() => vec![
            Choice::first("review", "Open the review", Act::Review),
            Choice::other(
                "adjust",
                "Request adjustment",
                Act::Write(Writing::Adjustment),
            ),
        ],
        Need::Review { .. } => vec![
            Choice::first("approve", "Approve", Act::Approve),
            Choice::other(
                "adjust",
                "Request adjustment",
                Act::Write(Writing::Adjustment),
            ),
            Choice::other("review", "Open the review", Act::Review),
        ],
        Need::LoopExhausted { .. } if item.creation_of.is_some() => vec![
            Choice::first("round", "One more round", Act::MoreRound),
            Choice::other("open", "Open it in the Forge", Act::Open),
            stop(item),
        ],
        Need::LoopExhausted { .. } => vec![
            Choice::first("round", "One more round", Act::MoreRound),
            Choice::other("edit", "Edit and approve", Act::Write(Writing::Result)),
            stop(item),
        ],
        Need::Quota(quota) if quota.gave_up => {
            vec![Choice::first("try", "Try again", Act::TryNow), stop(item)]
        }
        Need::Quota(quota) => vec![
            Choice::first(
                "wait",
                match quota.until.as_deref().and_then(clock_label) {
                    Some(time) => format!("Wait until {time}"),
                    None => "Let it wait".into(),
                },
                Act::LetItWait,
            ),
            Choice::other("try", "Try now", Act::TryNow),
            stop(item),
        ],
        Need::Decision(decision) => decision_choices(item, decision),
        Need::ObservedDecision { proposal, .. } => {
            let mut choices = if proposal.divergence {
                vec![
                    Choice::other(
                        "document",
                        "The document is right",
                        Act::Proposal(ProposalAnswer::DocumentWins),
                    ),
                    Choice::other(
                        "code",
                        "The code is right",
                        Act::Proposal(ProposalAnswer::CodeWins),
                    ),
                    Choice::other("neither", "Neither", Act::Proposal(ProposalAnswer::Neither)),
                ]
            } else {
                let mut choices = match proposal.band {
                    RuleBand::NearRule => vec![
                        Choice::first(
                            "exceptions",
                            "A rule, with these exceptions",
                            Act::Proposal(ProposalAnswer::AcceptWithExceptions),
                        ),
                        Choice::other(
                            "debt",
                            "A rule, the rest is debt",
                            Act::Proposal(ProposalAnswer::AcceptAsDebt),
                        ),
                    ],
                    _ => vec![Choice::first(
                        "accept",
                        "It is a rule",
                        Act::Proposal(ProposalAnswer::Accept),
                    )],
                };
                choices.push(Choice::other(
                    "refuse",
                    "It is chance",
                    Act::Proposal(ProposalAnswer::Refuse),
                ));
                choices
            };
            choices.push(Choice {
                variant: ButtonVariant::Ghost,
                ..Choice::other("adjust", "Adjust the text", Act::Write(Writing::Decision))
            });
            choices
        }
        Need::Architecture { card, .. } => match card.kind {
            CardKind::ManualException => vec![
                Choice::first("fix", "I will fix the code", Act::Card(CardAnswer::FixCode)),
                Choice::other(
                    "accept",
                    "Accept the exception",
                    Act::Card(CardAnswer::AcceptException {
                        until: None,
                        condition: None,
                    }),
                ),
                Choice::other(
                    "rule",
                    "The rule changed",
                    Act::Card(CardAnswer::ChangeRule),
                )
                .asks(
                    "The app stops checking this rule everywhere. Go on?".into(),
                    "Stop checking it",
                    "Not now",
                ),
            ],
            CardKind::ExceptionExpired => vec![
                Choice::first("fix", "I will fix the code", Act::Card(CardAnswer::FixCode)),
                Choice::other(
                    "extend",
                    format!("Extend {EXTENSION_DAYS} days"),
                    // The date is worked out when it is sent.
                    Act::Card(CardAnswer::RenewException {
                        until: String::new(),
                    }),
                ),
                Choice::other(
                    "end",
                    "End the exception",
                    Act::Card(CardAnswer::RemoveException),
                ),
            ],
            CardKind::UpdatePortrait | CardKind::PortraitPart => vec![
                Choice::first(
                    "portrait",
                    if card.kind == CardKind::UpdatePortrait {
                        "Update the portrait"
                    } else {
                        "Make its portrait"
                    },
                    Act::Card(CardAnswer::Portrait),
                ),
                Choice::other("dismiss", "Not now", Act::Card(CardAnswer::Dismiss)),
            ],
        },
        Need::Feature { ask, .. } => {
            let (open, leave) = match ask {
                FeatureAsk::ReviewPlan => ("Review the plan", "Keep it as it is"),
                FeatureAsk::FullAnalysis => ("Open the analysis", "Leave it as it is"),
                FeatureAsk::SavePatterns => ("See the patterns", "Not now"),
            };
            vec![
                Choice::first("open", open, Act::Open),
                Choice::other("leave", leave, Act::LeaveFeature),
            ]
        }
        Need::CreationStopped { reason, .. } if reason == "budget" => vec![
            Choice::first("open", "Go on in the Forge", Act::Open),
            Choice::other("budget", "Give it more budget", Act::MoreBudget),
        ],
        Need::CreationStopped { .. } => {
            vec![Choice::first("open", "Open it in the Forge", Act::Open)]
        }
    }
}

/// What `Enter` does: the suggested answer, never one that stops or drops something (`UF7`).
pub(crate) fn enter_choice(choices: &[Choice]) -> Option<&Choice> {
    choices
        .iter()
        .find(|choice| choice.variant == ButtonVariant::Primary && choice.confirm.is_none())
}

/// What the receipt says after an answer went through.
pub(crate) fn receipt(item: &NeedsYouItem, choice: &Choice) -> String {
    let what = match &choice.act {
        Act::Choose(_) => format!("Answered “{}”", choice.label),
        Act::Approve => "Approved".into(),
        Act::Write(Writing::Adjustment) => "Adjustment requested".into(),
        Act::Write(Writing::Answer) => "Answered".into(),
        Act::Write(Writing::Result) => "Approved with your edit".into(),
        Act::Write(Writing::Decision) => "Text changed".into(),
        Act::MoreRound => "One more round started".into(),
        Act::Stop => "Stopped".into(),
        Act::TryNow => "Trying again".into(),
        Act::LetItWait => "It waits".into(),
        _ => choice.label.clone(),
    };
    format!("{what} · {} · {}", item.project_name, place(item))
}
