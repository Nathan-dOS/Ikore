use crate::{
    AppModel, AppView,
    text_input::{NativeTextInput, Submit},
};
use gpui::{AppContext, Context, Entity, Subscription};
use ikore_core::feature_forge::{
    AcceptanceCriterion, ApproveAndStartRequest, CreateFeatureRequest,
    CreatePulsationFromTasksRequest, CreateTasksRequest, DependencyOrigin, Feature,
    FeatureEvaluation, FeatureForgeService, FeatureStartPreview, FeatureState, FeatureTurn,
    ForgeNavigation, ForgeSnapshot, ForgeViewSnapshot, TaskDraft, TaskKind, TaskSelection,
    TaskService, TurnKind, Wave, WorkTask, failure_actions,
};
use std::collections::{HashMap, HashSet};

/// Sections of the merged Forge view (Tasks/Backlog + Feature Forge, see the UI flow plan Part 1.1).
/// `Backlog` is UI-only and never persisted through `ForgeNavigation`; the other five map onto the
/// `0..=4` index the core still validates in `FeatureForgeService::save_navigation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForgeSection {
    Backlog,
    Incubation,
    Triage,
    Dependencies,
    Waves,
    Delivery,
}

impl ForgeSection {
    pub(crate) const ALL: [Self; 6] = [
        Self::Backlog,
        Self::Incubation,
        Self::Triage,
        Self::Dependencies,
        Self::Waves,
        Self::Delivery,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Incubation => "incubation",
            Self::Triage => "triage",
            Self::Dependencies => "dependencies",
            Self::Waves => "waves",
            Self::Delivery => "delivery",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Backlog => "Backlog",
            Self::Incubation => "Incubation",
            Self::Triage => "Triage",
            Self::Dependencies => "Dependencies",
            Self::Waves => "Waves",
            Self::Delivery => "Delivery",
        }
    }

    /// One line under the header saying what the section is for. Kept next to
    /// `label` so a new section cannot ship with a name but no explanation.
    pub(crate) const fn description(self) -> &'static str {
        match self {
            Self::Backlog => {
                "Loose tasks that belong to no feature. Capture a bug or chore here and dispatch it without going through discovery."
            }
            Self::Incubation => {
                "Shape the idea with the Feature Agent until the scope stops moving. Answer its questions and the proposed specification fills in on the right."
            }
            Self::Triage => {
                "Decide whether the feature is worth building. Rate impact, confidence and effort, or let the agent judge it and approve the scope to create tasks."
            }
            Self::Dependencies => {
                "Declare what must ship before this feature. Prerequisites block dispatch until they are delivered, so the graph is what keeps waves honest."
            }
            Self::Waves => {
                "Choose what is in flight now. Current-wave capacity limits how much is committed at once; it does not change execution concurrency."
            }
            Self::Delivery => {
                "Track the tasks a feature produced through execution and review, and close the feature when all of them are done."
            }
        }
    }

    /// The core only knows about the five Feature Forge sections; `Backlog` has no equivalent and
    /// never round-trips through `ForgeNavigation`.
    pub(crate) const fn to_core_index(self) -> Option<usize> {
        match self {
            Self::Backlog => None,
            Self::Incubation => Some(0),
            Self::Triage => Some(1),
            Self::Dependencies => Some(2),
            Self::Waves => Some(3),
            Self::Delivery => Some(4),
        }
    }

    pub(crate) const fn from_core_index(index: usize) -> Self {
        match index {
            0 => Self::Incubation,
            1 => Self::Triage,
            2 => Self::Dependencies,
            3 => Self::Waves,
            _ => Self::Delivery,
        }
    }
}

/// Lifecycle order for the grouped feature list, mirroring `STATUS_GROUPS` in
/// `pulsations.rs`. A feature moves down this list as it progresses, so the
/// order is the pipeline itself.
pub(crate) const FEATURE_STATE_GROUPS: [FeatureState; 8] = [
    FeatureState::Incubating,
    FeatureState::InTriage,
    FeatureState::Approved,
    FeatureState::Planned,
    FeatureState::Executing,
    FeatureState::ReadyForReview,
    FeatureState::Done,
    FeatureState::Archived,
];

/// Stable key for expansion state. Deliberately not the serde name: this keys a
/// UI preference and must not move if the wire format ever changes.
pub(crate) const fn feature_state_group_id(state: FeatureState) -> &'static str {
    match state {
        FeatureState::Incubating => "incubating",
        FeatureState::InTriage => "in-triage",
        FeatureState::Approved => "approved",
        FeatureState::Planned => "planned",
        FeatureState::Executing => "executing",
        FeatureState::ReadyForReview => "ready-for-review",
        FeatureState::Done => "done",
        FeatureState::Archived => "archived",
    }
}

// Pulsations still has a polling backend. Only actual task lifecycle changes
// invalidate Forge; repeated snapshots and token/stage updates do not.
pub(crate) fn task_runtime_changed(
    previous: &[ikore_core::persistence_service::Pulsation],
    next: &[ikore_core::persistence_service::Pulsation],
) -> bool {
    let terminal = |p: &ikore_core::persistence_service::Pulsation| {
        matches!(
            p.status,
            ikore_core::persistence_service::PulsationStatus::Done
                | ikore_core::persistence_service::PulsationStatus::Failed
        )
    };
    next.iter().any(|p| {
        terminal(p)
            && !previous.iter().any(|old| {
                old.id == p.id && old.project_id == p.project_id && old.status == p.status
            })
    })
}

pub(crate) struct DraftInputs {
    pub title: Entity<NativeTextInput>,
    pub description: Entity<NativeTextInput>,
    pub criteria: Entity<NativeTextInput>,
    pub kind: TaskKind,
    pub dependencies: Vec<String>,
}
impl DraftInputs {
    fn new(cx: &mut Context<AppModel>) -> Self {
        Self {
            title: cx.new(|cx| NativeTextInput::new("What has to be done", cx).compact()),
            description: cx.new(|cx| {
                NativeTextInput::new("How it is now, and how it should be", cx)
                    .multiline()
                    .enter_inserts_newline()
                    .compact()
                    .max_rows(6)
            }),
            criteria: cx.new(|cx| {
                NativeTextInput::new("How to know that it is done, separated by ;", cx).compact()
            }),
            kind: TaskKind::Bug,
            dependencies: Vec::new(),
        }
    }
    fn draft(&self, cx: &Context<AppModel>) -> TaskDraft {
        TaskDraft {
            title: self.title.read(cx).value().into(),
            description: self.description.read(cx).value().into(),
            kind: self.kind,
            criteria: self
                .criteria
                .read(cx)
                .value()
                .split(';')
                .filter(|s| !s.trim().is_empty())
                .enumerate()
                .map(|(i, s)| AcceptanceCriterion {
                    id: format!("ac-{}", i + 1),
                    description: s.trim().into(),
                })
                .collect(),
            dependencies: self.dependencies.clone(),
            feature_id: None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BacklogKindFilter {
    #[default]
    All,
    Bug,
    Feature,
    Tweaks,
    Foundation,
}

impl BacklogKindFilter {
    pub(crate) fn matches(self, kind: TaskKind) -> bool {
        match self {
            Self::All => true,
            Self::Bug => kind == TaskKind::Bug,
            Self::Feature => kind == TaskKind::Feature,
            Self::Tweaks => matches!(
                kind,
                TaskKind::Adjustment | TaskKind::Improvement | TaskKind::Refactor
            ),
            Self::Foundation => kind == TaskKind::Foundation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BacklogStateFilter {
    #[default]
    All,
    Ready,
    Queued,
    Done,
}

impl BacklogStateFilter {
    pub(crate) fn matches(self, state: &str) -> bool {
        match self {
            Self::All => true,
            Self::Ready => state == "ready",
            Self::Queued => state == "queued" || state == "running",
            Self::Done => state == "done",
        }
    }
}

/// Returns `true` if the feature dependency graph contains a directed cycle.
pub(crate) fn has_dependency_cycle(deps: &[ikore_core::feature_forge::FeatureDependency]) -> bool {
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut nodes: Vec<&str> = Vec::new();
    for edge in deps {
        let from = edge.feature_id.as_str();
        let to = edge.prerequisite_id.as_str();
        adjacency.entry(from).or_default().push(to);
        nodes.push(from);
        nodes.push(to);
    }
    let mut state: HashMap<&str, u8> = HashMap::with_capacity(nodes.len());
    for start in nodes {
        if state.contains_key(start) {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        state.insert(start, 1);
        while let Some((node, idx)) = stack.last_mut() {
            let neighbors = adjacency.get(*node).map(Vec::as_slice).unwrap_or(&[]);
            if *idx < neighbors.len() {
                let next = neighbors[*idx];
                *idx += 1;
                match state.get(next).copied().unwrap_or(0) {
                    1 => return true,
                    0 => {
                        state.insert(next, 1);
                        stack.push((next, 0));
                    }
                    _ => {}
                }
            } else {
                state.insert(*node, 2);
                stack.pop();
            }
        }
    }
    false
}

pub(crate) struct ForgeUi {
    pub snapshot: ForgeSnapshot,
    pub selected_feature: Option<String>,
    pub selected_tasks: HashSet<String>,
    /// One optional path-hint input per selected task, keyed by task id
    /// (ADR-022 clarification loop, P1/A1.3): satisfies the dispatch-time
    /// anchoring gate for a task without persisting the hint to its stored
    /// draft. Created lazily as tasks are selected.
    pub path_hint_inputs: HashMap<String, Entity<NativeTextInput>>,
    pub history: Vec<FeatureTurn>,
    pub drafts: Vec<DraftInputs>,
    pub feature_title: Entity<NativeTextInput>,
    pub idea: Entity<NativeTextInput>,
    pub message: Entity<NativeTextInput>,
    _message_submit: Subscription,
    pub batch_title: Entity<NativeTextInput>,
    pub rationale: Entity<NativeTextInput>,
    pub wave_limit: Entity<NativeTextInput>,
    pub filters: Vec<Entity<NativeTextInput>>,
    pub backlog_search: Entity<NativeTextInput>,
    pub backlog_kind_filter: BacklogKindFilter,
    pub backlog_state_filter: BacklogStateFilter,
    pub expanded_backlog_tasks: HashSet<String>,
    pub collapsed_spec_sections: HashSet<&'static str>,
    pub dependencies_focus_mode: bool,
    pub dependency_search: Entity<NativeTextInput>,
    _search_subscriptions: Vec<Subscription>,
    pub impact: u8,
    pub confidence: u8,
    pub effort: u8,
    pub level: u8,
    pub new_open: bool,
    pub capture_feature: bool,
    pub busy: bool,
    refreshing: bool,
    refresh_pending: bool,
    pending_navigation: Option<ForgeNavigation>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub start_preview: Option<FeatureStartPreview>,
    pub section: ForgeSection,
    generation: u64,
    pub project_id: Option<String>,
    pub editing_task: Option<(String, u64)>,
    pub source_task: Option<(String, u64)>,
    /// Set when analysis was requested but the on-screen triage answers differ
    /// from what is stored, so the developer gets to confirm before the agent
    /// replaces their edits.
    pub pending_triage_overwrite: bool,
    /// A triage analysis was dispatched and its result has not been pulled in
    /// yet. Starting an analysis only queues the turn, so the verdict lands on
    /// a later refresh -- this is what tells that refresh to reload the form.
    pub awaiting_triage_analysis: bool,
    /// Whether the Triage analysis column is showing. The column carries the
    /// agent's verdict, so it opens on request and stays out of the way until
    /// there is something to read.
    pub triage_aside_open: bool,
    /// Width of the dependency graph panel measured by its last paint; the columns follow it.
    pub(crate) graph_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// Collapsed/expanded state per feature-state group in the list, keyed by
    /// [`feature_state_group_id`].
    pub group_expansion: HashMap<&'static str, bool>,
    /// Failed turns whose technical detail is open. Collapsed by default: the
    /// explanation above it is what the developer acts on.
    pub expanded_failures: HashSet<String>,
}

/// Which message a failure card's button sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureFollowUp {
    Retry,
    Ask,
}

/// Sent as the developer's own message, so the exchange reads as a
/// conversation and the agent answers it in the developer's language.
const RETRY_MESSAGE: &str = "Please try that reply again.";
const ASK_AGENT_MESSAGE: &str = "Your last reply could not be applied. Explain in plain language what went wrong and tell me what you need from me to continue.";
/// ADR-034 M6: a blocking conflict is only dismissed with the developer's reason.
pub(crate) const PREFLIGHT_REASON_REQUIRED: &str =
    "Write why the conflict does not apply in the rationale box, then choose Not a conflict.";

impl ForgeUi {
    pub fn new(cx: &mut Context<AppModel>) -> Self {
        let message = cx
            .new(|cx| NativeTextInput::new("Answer questions or refine your idea", cx).multiline());
        let message_submit = cx.subscribe(&message, |model, input, _: &Submit, cx| {
            if input == model.forge.message {
                model.forge_action(ForgeAction::Send, cx);
            }
        });
        let backlog_search =
            cx.new(|cx| NativeTextInput::new("Search tasks...", cx).leading_inset(gpui::px(22.0)));
        let dependency_search = cx.new(|cx| {
            NativeTextInput::new("Filter candidate features...", cx).leading_inset(gpui::px(22.0))
        });
        let search_subscriptions = vec![
            cx.observe(&backlog_search, |_, _, cx| cx.notify()),
            cx.observe(&dependency_search, |_, _, cx| cx.notify()),
        ];
        Self {
            snapshot: ForgeSnapshot::default(),
            selected_feature: None,
            selected_tasks: HashSet::new(),
            path_hint_inputs: HashMap::new(),
            history: Vec::new(),
            drafts: vec![DraftInputs::new(cx)],
            feature_title: cx.new(|cx| NativeTextInput::new("Feature title", cx)),
            idea: cx.new(|cx| NativeTextInput::new("What problem do you want to solve?", cx)),
            message,
            _message_submit: message_submit,
            batch_title: cx.new(|cx| NativeTextInput::new("Pulsation title", cx)),
            rationale: cx.new(|cx| {
                NativeTextInput::new("Dependency or archiving rationale", cx)
                    .multiline()
                    .max_rows(6)
            }),
            wave_limit: cx.new(|cx| NativeTextInput::new("3", cx)),
            filters: [
                "Value and need",
                "Product alignment",
                "Feasibility and risks",
                "Usability and adoption",
            ]
            .into_iter()
            // Multiline, because these hold written answers: a single-line input
            // clips to one row and scrolls sideways, hiding everything the agent
            // wrote past the first line. Shift+Enter inserts a newline here --
            // plain Enter emits Submit, which the Forge only listens for on the
            // chat composer.
            .map(|s| cx.new(|cx| NativeTextInput::new(s, cx).multiline().max_rows(14)))
            .collect(),
            backlog_search,
            backlog_kind_filter: BacklogKindFilter::default(),
            backlog_state_filter: BacklogStateFilter::default(),
            expanded_backlog_tasks: HashSet::new(),
            collapsed_spec_sections: HashSet::from(["sources"]),
            dependencies_focus_mode: false,
            dependency_search,
            _search_subscriptions: search_subscriptions,
            impact: 3,
            confidence: 3,
            effort: 3,
            level: 0,
            new_open: false,
            capture_feature: false,
            busy: false,
            refreshing: false,
            refresh_pending: false,
            pending_navigation: None,
            error: None,
            notice: None,
            start_preview: None,
            section: ForgeSection::Backlog,
            generation: 0,
            project_id: None,
            editing_task: None,
            source_task: None,
            pending_triage_overwrite: false,
            awaiting_triage_analysis: false,
            triage_aside_open: false,
            graph_bounds: Default::default(),
            group_expansion: HashMap::new(),
            expanded_failures: HashSet::new(),
        }
    }

    pub fn clear_batch_composer(&mut self, cx: &mut Context<AppModel>) {
        self.selected_tasks.clear();
        self.path_hint_inputs.clear();
        self.batch_title
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }

    pub(crate) fn question_turn(&self, feature: &Feature) -> Option<&FeatureTurn> {
        self.history
            .iter()
            .rev()
            .find(|turn| turn.kind == TurnKind::Discovery)
            .filter(|turn| {
                turn.status == "completed"
                    && turn.feature_id == feature.id
                    && turn.feature_revision.checked_add(1) == Some(feature.revision)
                    && !turn.questions.is_empty()
            })
    }

    pub fn is_task_selectable(&self, task: &WorkTask, failed_pulsations: &HashSet<String>) -> bool {
        task.state == "ready"
            || (task.state == "queued"
                && task
                    .active_pulsation_id
                    .as_ref()
                    .is_some_and(|id| failed_pulsations.contains(id)))
    }

    pub fn backlog_task_matches(&self, task: &WorkTask, normalized_query: &str) -> bool {
        if normalized_query.is_empty() {
            return true;
        }
        if task
            .draft
            .title
            .to_ascii_lowercase()
            .contains(normalized_query)
            || task
                .draft
                .description
                .to_ascii_lowercase()
                .contains(normalized_query)
            || task.state.to_ascii_lowercase().contains(normalized_query)
            || task.draft.criteria.iter().any(|c| {
                c.description
                    .to_ascii_lowercase()
                    .contains(normalized_query)
            })
        {
            return true;
        }
        match &task.draft.feature_id {
            Some(feature_id) => self
                .snapshot
                .features
                .iter()
                .find(|f| &f.id == feature_id)
                .is_some_and(|f| f.title.to_ascii_lowercase().contains(normalized_query)),
            None => "standalone task".contains(normalized_query),
        }
    }

    pub fn reconcile_selected_tasks(&mut self, failed_pulsations: &HashSet<String>) {
        let eligible: HashSet<String> = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| self.is_task_selectable(t, failed_pulsations))
            .map(|t| t.id.clone())
            .collect();
        self.selected_tasks.retain(|id| eligible.contains(id));
        self.path_hint_inputs.retain(|id, _| eligible.contains(id));
    }

    pub fn apply_snapshot(&mut self, snapshot: ForgeSnapshot, failed_pulsations: &HashSet<String>) {
        self.snapshot = snapshot;
        self.reconcile_selected_tasks(failed_pulsations);
    }

    pub fn feature(&self) -> Option<&Feature> {
        self.selected_feature
            .as_ref()
            .and_then(|id| self.snapshot.features.iter().find(|f| &f.id == id))
    }

    /// The latest pre-flight finding of `f`, of any revision (ADR-034 M6).
    pub(crate) fn preflight_for(
        &self,
        f: &Feature,
    ) -> Option<&ikore_core::feature_forge::preflight::PreflightFinding> {
        self.snapshot
            .preflight
            .iter()
            .find(|finding| finding.feature_id == f.id)
    }

    /// Why approving `f` is refused by its pre-flight finding, if it is; the
    /// host enforces the same rule.
    pub(crate) fn preflight_block(&self, f: &Feature) -> Option<&'static str> {
        let finding = self.preflight_for(f)?;
        if finding.feature_revision != f.revision {
            return (finding.blocking > 0).then_some(
                "A blocking architecture conflict was found on an earlier revision. Run the triage analysis again before approving.",
            );
        }
        (finding.blocking > 0 && !finding.resolution.allows_approval()).then_some(
            "A blocking architecture conflict needs your decision before approval: adjust the feature, break on purpose or explain an agent finding.",
        )
    }

    /// ADR-034 M6: the operation behind a pre-flight decision button, for the
    /// current revision's blocking finding. Adjust also puts the conflicts in
    /// the composer and returns to the discussion; a dismissal without a
    /// reason sets the error instead.
    fn preflight_operation(
        &mut self,
        action: &ForgeAction,
        cx: &mut Context<AppModel>,
    ) -> Option<Operation> {
        use ikore_core::feature_forge::preflight::PreflightAction;
        let f = self.feature()?.clone();
        let finding = self
            .preflight_for(&f)
            .filter(|finding| finding.feature_revision == f.revision && finding.blocking > 0)?
            .clone();
        let decision = match action {
            ForgeAction::PreflightAdjust => {
                let mut draft = String::from(
                    "Adjust the feature so it no longer conflicts with these decisions:",
                );
                for conflict in &finding.conflicts {
                    draft.push_str(&format!(
                        "\n- {}: {}",
                        finding
                            .decision_path(conflict)
                            .unwrap_or(&conflict.decision_ref),
                        conflict.conflict
                    ));
                }
                self.message
                    .update(cx, |input, cx| input.set_value(draft, cx));
                self.section = ForgeSection::Incubation;
                PreflightAction::Adjust
            }
            ForgeAction::PreflightBreakOnPurpose => PreflightAction::BreakOnPurpose,
            ForgeAction::PreflightNotAConflict if finding.can_explain => {
                let reason = self.rationale.read(cx).value().trim().to_owned();
                if reason.is_empty() {
                    self.error = Some(PREFLIGHT_REASON_REQUIRED.into());
                    return None;
                }
                PreflightAction::NotAConflict { reason }
            }
            _ => return None,
        };
        Some(Operation::ResolvePreflight(f.id, finding.id, decision))
    }

    fn message_operation(
        &self,
        project: Option<&str>,
        cx: &Context<AppModel>,
    ) -> Option<Operation> {
        let feature = self.feature()?;
        let message = self.message.read(cx).value();
        if self.busy
            || project != self.project_id.as_deref()
            || project != Some(feature.project_id.as_str())
            || message.trim().is_empty()
            || feature.state == FeatureState::Archived
            || self
                .history
                .iter()
                .any(|turn| turn.feature_id == feature.id && turn.status == "running")
        {
            return None;
        }
        Some(Operation::Send(
            feature.id.clone(),
            feature.revision,
            message.into(),
        ))
    }

    /// The message behind a failure card's button.
    ///
    /// Same gates as the composer, and only while the newest discovery turn is
    /// a failure that allows it: a button for an older failure would resend a
    /// stale request, and one for a running turn would queue a second reply.
    fn failure_operation(
        &self,
        project: Option<&str>,
        follow_up: FailureFollowUp,
    ) -> Option<Operation> {
        let feature = self.feature()?;
        if self.busy
            || project != self.project_id.as_deref()
            || project != Some(feature.project_id.as_str())
            || feature.state == FeatureState::Archived
        {
            return None;
        }
        let history: Vec<FeatureTurn> = self
            .history
            .iter()
            .filter(|turn| turn.feature_id == feature.id)
            .cloned()
            .collect();
        let (_, actions) = failure_actions(&history, TurnKind::Discovery)?;
        let (allowed, message) = match follow_up {
            FailureFollowUp::Retry => (actions.retry, RETRY_MESSAGE),
            FailureFollowUp::Ask => (actions.ask_agent, ASK_AGENT_MESSAGE),
        };
        allowed.then(|| Operation::Send(feature.id.clone(), feature.revision, message.into()))
    }

    fn clear_accepted_message(&self, feature: &str, message: &str, cx: &mut Context<AppModel>) {
        if self.selected_feature.as_deref() == Some(feature)
            && self.message.read(cx).value() == message
        {
            self.message.update(cx, |input, cx| input.clear(cx));
        }
    }

    fn begin_operation(&mut self, operation: &Operation) -> bool {
        let background = matches!(operation, Operation::Refresh);
        if self.busy {
            match operation {
                Operation::Refresh => self.refresh_pending = true,
                Operation::Navigate(navigation) => {
                    self.pending_navigation = Some(navigation.clone())
                }
                _ => {}
            }
            return false;
        }
        if background && self.refreshing {
            self.refresh_pending = true;
            return false;
        }
        self.refreshing = background;
        self.busy = !background;
        self.refresh_pending = false;
        self.generation += 1;
        true
    }

    fn finish_operation(&mut self) -> Option<Operation> {
        self.busy = false;
        self.refreshing = false;
        if let Some(navigation) = self.pending_navigation.take() {
            Some(Operation::Navigate(navigation))
        } else if std::mem::take(&mut self.refresh_pending) {
            Some(Operation::Refresh)
        } else {
            None
        }
    }
}

impl ForgeUi {
    /// Terminal states start collapsed: a finished or abandoned feature is
    /// history, and leaving it expanded buries the work in flight.
    pub fn group_expanded(&self, state: FeatureState) -> bool {
        self.group_expansion
            .get(feature_state_group_id(state))
            .copied()
            .unwrap_or(!matches!(
                state,
                FeatureState::Done | FeatureState::Archived
            ))
    }

    pub fn toggle_group(&mut self, state: FeatureState) {
        self.group_expansion
            .insert(feature_state_group_id(state), !self.group_expanded(state));
    }

    /// Why an agent analysis cannot start right now, or `None` when it can.
    ///
    /// Both tabs go through this so their gates cannot drift apart, and the
    /// reason is a sentence rather than a bool so the disabled button can say
    /// what is missing -- a greyed-out control with no explanation is worse
    /// than no control.
    pub fn analysis_blocked(&self, f: &Feature) -> Option<&'static str> {
        if self.busy {
            return Some("Another Forge operation is still running.");
        }
        if self.history.iter().any(|turn| turn.status == "running") {
            return Some("The Feature Agent is still working on this feature.");
        }
        if !f.brief.pending_decisions.is_empty() {
            return Some("Answer the open incubation questions first.");
        }
        None
    }

    /// Dependencies additionally wait for triage, because the structural level
    /// it assigns is what the agent reasons about when ordering the graph.
    pub fn dependency_analysis_blocked(&self, f: &Feature) -> Option<&'static str> {
        if let Some(reason) = self.analysis_blocked(f) {
            return Some(reason);
        }
        if f.state == FeatureState::Incubating || f.evaluation.score().is_none() {
            return Some("Run the triage analysis first.");
        }
        if matches!(f.state, FeatureState::Executing | FeatureState::Done) {
            return Some("Dependencies are frozen during and after execution.");
        }
        None
    }
}

#[derive(Clone, Copy)]
pub(crate) enum AssumptionInput {
    Flag,
    AnswerFromDraft,
}

#[derive(Clone)]
pub(crate) enum ForgeAction {
    Refresh,
    RetryPublications,
    OpenPulsation(String),
    /// Cross-view entry point (e.g. from Pulsations' "Compose pulsation with tasks"): jumps into the
    /// Forge view's Backlog section. In-view tab clicks use `Section` instead, which never switches
    /// `AppView` and so avoids an extra background refresh.
    OpenBacklog,
    New(bool),
    Close,
    AddDraft,
    RemoveDraft(usize),
    Kind(usize),
    SaveTasks,
    EditTask(String),
    TaskDependency(usize, String),
    CreateFeature,
    SelectFeature(String),
    ToggleTask(String),
    ClearSelectedTasks,
    Dispatch,
    Send,
    CancelTurn(String),
    /// Send the same kind of reply request again after a Feature Agent reply
    /// the host could not apply (Incubation chat).
    RetryTurn,
    /// Tell the Feature Agent its last reply could not be applied and ask what
    /// it needs from the developer to continue.
    AskAgentAboutFailure,
    /// Show or hide a failed turn's raw technical detail.
    ToggleFailureDetail(String),
    Approve,
    ApproveAndStart,
    ChooseQuestionOption(String, usize, usize),
    ReviewAssumption(String, u64, String, AssumptionInput),
    ContinueClarification(String, u64),
    Archive,
    Reopen,
    Complete,
    Section(ForgeSection),
    Move(String, Wave),
    Dependency(String, bool),
    ConfirmSuggestion(String, String),
    SetLimit,
    #[allow(dead_code)]
    Rating(usize),
    #[allow(dead_code)]
    Level,
    Evaluate,
    SelectFeatureTasks(String),
    SuggestFeature(String),
    /// Ask the Feature Agent for the triage judgement. Prompts first if the
    /// on-screen answers would be overwritten; `ConfirmAnalyzeTriage` is the
    /// same request past that prompt.
    AnalyzeTriage,
    ConfirmAnalyzeTriage,
    CancelAnalyzeTriage,
    AnalyzeDependencies,
    ClearAgentDependencies,
    CloseTriageAside,
    ToggleFeatureGroup(FeatureState),
    /// ADR-034 M6: the developer's decision on a blocking pre-flight finding.
    PreflightAdjust,
    PreflightBreakOnPurpose,
    PreflightNotAConflict,
    /// UI-only Backlog filters and bulk selection.
    SetBacklogKindFilter(BacklogKindFilter),
    SetBacklogStateFilter(BacklogStateFilter),
    SelectAllReadyTasks,
    ToggleBacklogTaskDetails(String),
    /// UI-only Incubation message draft clearing and specification section toggle.
    ClearMessageDraft,
    ToggleSpecSection(&'static str),
    /// Direct 1..=5 ICE rating and 0..=3 structural level selectors in Triage.
    SetRating(usize, u8),
    SetLevel(u8),
    OpenTriageAside,
    /// UI-only Dependencies focus mode toggle.
    ToggleDependencyFocusMode,
    /// Adjust the wave capacity input value by a delta before confirming with Update.
    AdjustWaveLimit(i32),
}
enum Operation {
    EditTask(String, u64, TaskDraft),
    ConvertTask(String, u64, String, String),
    Refresh,
    RetryPublications,
    Navigate(ForgeNavigation),
    CreateTasks(Vec<TaskDraft>),
    CreateFeature(String, String),
    Dispatch(String, Vec<TaskSelection>),
    Send(String, u64, String),
    ReviewAssumption(
        String,
        u64,
        String,
        ikore_core::feature_forge::AssumptionReviewAction,
    ),
    Approve(String, u64),
    ApproveAndStart(String, u64),
    Archive(String, String),
    Reopen(String),
    Complete(String, u64),
    Move(String, Wave),
    Dependency(String, String, Option<String>),
    SetLimit(u32),
    Evaluate(String, u64, FeatureEvaluation, u8),
    AnalyzeTriage(String, u64),
    AnalyzeDependencies(String, u64),
    /// Feature id plus the prerequisite ids to drop. The list is resolved from
    /// the snapshot on the UI side so this reuses `set_dependency` rather than
    /// needing a bulk-delete of its own.
    ClearAgentDependencies(String, Vec<String>),
    /// Feature id, finding id and the developer's decision (ADR-034 M6).
    ResolvePreflight(
        String,
        String,
        ikore_core::feature_forge::preflight::PreflightAction,
    ),
}
impl AppModel {
    pub(crate) fn refresh_forge(&mut self, cx: &mut Context<Self>) {
        if self.active_view() == AppView::Forge {
            self.refresh_forge_v4(cx);
        }
        self.refresh_forge_facts(cx);
    }

    /// Only what the rest of the app reads of the Forge: the next steps, the badges, the Companion.
    pub(crate) fn refresh_forge_facts(&mut self, cx: &mut Context<Self>) {
        self.run_forge(Operation::Refresh, cx);
    }
    /// Loads the stored triage verdict into the on-screen controls.
    ///
    /// Called when a feature is selected and again once an agent analysis lands
    /// -- and deliberately nowhere else. A background refresh must not call
    /// this, or it would wipe answers the developer is in the middle of typing.
    pub(crate) fn hydrate_triage_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.forge.feature().cloned() else {
            return;
        };
        for (input, value) in self.forge.filters.iter().zip([
            f.evaluation.value,
            f.evaluation.alignment,
            f.evaluation.feasibility,
            f.evaluation.usability,
        ]) {
            input.update(cx, |input, cx| input.set_value(value, cx));
        }
        self.forge.impact = f.evaluation.impact.unwrap_or(3);
        self.forge.confidence = f.evaluation.confidence.unwrap_or(3);
        self.forge.effort = f.evaluation.effort.unwrap_or(3);
        self.forge.level = f.structural_level;
    }

    /// Whether the on-screen triage answers would lose content if the agent
    /// overwrote them. Only non-empty divergent text counts: an untouched form
    /// or one that merely matches what is stored is not worth a prompt.
    fn triage_inputs_diverge(&self, f: &Feature, cx: &Context<Self>) -> bool {
        let stored = [
            &f.evaluation.value,
            &f.evaluation.alignment,
            &f.evaluation.feasibility,
            &f.evaluation.usability,
        ];
        self.forge
            .filters
            .iter()
            .zip(stored)
            .any(|(input, stored)| {
                let current = input.read(cx).value();
                !current.trim().is_empty() && current.trim() != stored.trim()
            })
    }

    pub(crate) fn forge_action(&mut self, action: ForgeAction, cx: &mut Context<Self>) {
        match action {
            ForgeAction::ChooseQuestionOption(turn_id, question_index, option_index) => {
                let answer = self
                    .forge
                    .feature()
                    .and_then(|feature| self.forge.question_turn(feature))
                    .filter(|turn| turn.id == turn_id)
                    .and_then(|turn| {
                        let question = turn.questions.get(question_index)?;
                        let detail = turn
                            .question_details
                            .iter()
                            .find(|d| d.question_index == question_index)?;
                        let option = detail.options.get(option_index)?;
                        Some(format!("{question}: {}", option.label))
                    });
                if let Some(answer) = answer {
                    let previous = self.forge.message.read(cx).value();
                    let draft = if previous.trim().is_empty() {
                        answer
                    } else {
                        format!("{previous}\n{answer}")
                    };
                    if draft.chars().count() <= 20_000 {
                        self.forge
                            .message
                            .update(cx, |input, cx| input.set_value(draft, cx));
                    }
                }
                cx.notify();
                return;
            }
            ForgeAction::EditTask(id) => {
                if let Some(t) = self
                    .forge
                    .snapshot
                    .tasks
                    .iter()
                    .find(|t| t.id == id)
                    .cloned()
                {
                    let mut input = DraftInputs::new(cx);
                    input
                        .title
                        .update(cx, |i, cx| i.set_value(t.draft.title, cx));
                    input
                        .description
                        .update(cx, |i, cx| i.set_value(t.draft.description, cx));
                    input.criteria.update(cx, |i, cx| {
                        i.set_value(
                            t.draft
                                .criteria
                                .iter()
                                .map(|c| c.description.as_str())
                                .collect::<Vec<_>>()
                                .join("; "),
                            cx,
                        )
                    });
                    input.kind = t.draft.kind;
                    input.dependencies = t.draft.dependencies;
                    self.forge.drafts = vec![input];
                    self.forge.editing_task = Some((id, t.revision));
                    self.forge.capture_feature = false;
                    self.forge.new_open = true;
                }
                cx.notify();
                return;
            }
            ForgeAction::TaskDependency(index, id) => {
                if let Some(d) = self.forge.drafts.get_mut(index) {
                    if d.dependencies.contains(&id) {
                        d.dependencies.retain(|d| d != &id);
                    } else {
                        d.dependencies.push(id);
                    }
                }
                cx.notify();
                return;
            }
            ForgeAction::RetryPublications => {
                self.run_forge(Operation::RetryPublications, cx);
                return;
            }
            ForgeAction::ConfirmSuggestion(pre, rationale) => {
                if let Some(f) = self.forge.feature() {
                    self.run_forge(
                        Operation::Dependency(f.id.clone(), pre, Some(rationale)),
                        cx,
                    );
                }
                return;
            }
            ForgeAction::OpenPulsation(id) => {
                self.select_pulsation(id, cx);
                self.select_view(AppView::Pulsations, cx);
                return;
            }
            ForgeAction::OpenBacklog => {
                self.forge.section = ForgeSection::Backlog;
                self.show_forge_look(crate::forge_v4::Look::Tasks, cx);
                return;
            }
            // A feature begins in the journey, with the first words (`N232`).
            ForgeAction::New(true) => {
                self.forge.new_open = false;
                self.select_view(AppView::Forge, cx);
                self.begin_feature(None, None, cx);
                return;
            }
            ForgeAction::New(feature) => {
                self.forge.new_open = true;
                self.forge.capture_feature = feature;
                self.forge.editing_task = None;
                self.forge.source_task = None;
                cx.notify();
                return;
            }
            ForgeAction::Close => {
                self.forge.new_open = false;
                cx.notify();
                return;
            }
            ForgeAction::AddDraft => {
                self.forge.drafts.push(DraftInputs::new(cx));
                cx.notify();
                return;
            }
            ForgeAction::RemoveDraft(i) => {
                if self.forge.drafts.len() > 1 && i < self.forge.drafts.len() {
                    self.forge.drafts.remove(i);
                }
                cx.notify();
                return;
            }
            ForgeAction::Kind(i) => {
                if let Some(d) = self.forge.drafts.get_mut(i) {
                    d.kind = match d.kind {
                        TaskKind::Bug => TaskKind::Adjustment,
                        TaskKind::Adjustment => TaskKind::Improvement,
                        TaskKind::Improvement => TaskKind::Refactor,
                        _ => TaskKind::Bug,
                    };
                }
                cx.notify();
                return;
            }
            ForgeAction::SelectFeature(id) => {
                self.forge.selected_feature = Some(id);
                self.forge.start_preview = None;
                self.forge.history.clear();
                self.forge.pending_triage_overwrite = false;
                self.forge.triage_aside_open = false;
                self.hydrate_triage_inputs(cx);
                // Selecting a feature from the Backlog section has no core equivalent to land on;
                // Incubation is the natural first stop in a feature's lifecycle.
                if self.forge.section == ForgeSection::Backlog {
                    self.forge.section = ForgeSection::Incubation;
                }
                self.run_forge(
                    Operation::Navigate(ForgeNavigation {
                        selected_feature_id: self.forge.selected_feature.clone(),
                        section: self.forge.section.to_core_index().unwrap_or(0),
                    }),
                    cx,
                );
                return;
            }
            ForgeAction::ToggleTask(id) => {
                if !self.forge.selected_tasks.remove(&id) {
                    let failed_pulsations: HashSet<String> = self
                        .pulsations
                        .read(cx)
                        .pulsations
                        .iter()
                        .filter(|p| {
                            p.status == ikore_core::persistence_service::PulsationStatus::Failed
                        })
                        .map(|p| p.id.clone())
                        .collect();
                    let can_select = self
                        .forge
                        .snapshot
                        .tasks
                        .iter()
                        .find(|t| t.id == id)
                        .is_some_and(|t| self.forge.is_task_selectable(t, &failed_pulsations));
                    if can_select {
                        self.forge
                            .path_hint_inputs
                            .entry(id.clone())
                            .or_insert_with(|| {
                                cx.new(|cx| {
                                    NativeTextInput::new(
                                        "Optional file override, e.g. src/app.js",
                                        cx,
                                    )
                                })
                            });
                        self.forge.selected_tasks.insert(id);
                    }
                } else {
                    self.forge.path_hint_inputs.remove(&id);
                }
                cx.notify();
                return;
            }
            ForgeAction::ClearSelectedTasks => {
                self.forge.selected_tasks.clear();
                self.forge.path_hint_inputs.clear();
                cx.notify();
                return;
            }
            ForgeAction::Section(section) => {
                self.forge.section = section;
                if let Some(core_index) = section.to_core_index() {
                    self.run_forge(
                        Operation::Navigate(ForgeNavigation {
                            selected_feature_id: self.forge.selected_feature.clone(),
                            section: core_index,
                        }),
                        cx,
                    );
                }
                cx.notify();
                return;
            }
            ForgeAction::Rating(index) => {
                let value = match index {
                    0 => &mut self.forge.impact,
                    1 => &mut self.forge.confidence,
                    _ => &mut self.forge.effort,
                };
                *value = *value % 5 + 1;
                cx.notify();
                return;
            }
            ForgeAction::Level => {
                self.forge.level = (self.forge.level + 1) % 4;
                cx.notify();
                return;
            }
            ForgeAction::CancelTurn(id) => {
                if let Some(core) = &self.core {
                    core.feature_agent().cancel(&id);
                }
                self.refresh_forge(cx);
                return;
            }
            ForgeAction::SelectFeatureTasks(id) => {
                let selected_ids: Vec<String> = self
                    .forge
                    .snapshot
                    .tasks
                    .iter()
                    .filter(|t| t.draft.feature_id.as_ref() == Some(&id) && t.state == "ready")
                    .map(|t| t.id.clone())
                    .collect();
                self.forge.selected_tasks = selected_ids.iter().cloned().collect();
                self.forge
                    .path_hint_inputs
                    .retain(|task_id, _| self.forge.selected_tasks.contains(task_id));
                for task_id in selected_ids {
                    self.forge
                        .path_hint_inputs
                        .entry(task_id)
                        .or_insert_with(|| {
                            cx.new(|cx| {
                                NativeTextInput::new("Optional file override, e.g. src/app.js", cx)
                            })
                        });
                }
                self.forge.section = ForgeSection::Backlog;
                cx.notify();
                return;
            }
            ForgeAction::SuggestFeature(id) => {
                if let Some(t) = self.forge.snapshot.tasks.iter().find(|t| t.id == id) {
                    self.forge
                        .feature_title
                        .update(cx, |i, cx| i.set_value(t.draft.title.clone(), cx));
                    self.forge
                        .idea
                        .update(cx, |i, cx| i.set_value(t.draft.description.clone(), cx));
                    self.forge.source_task = Some((t.id.clone(), t.revision));
                    self.forge.new_open = true;
                    self.forge.capture_feature = true;
                }
                cx.notify();
                return;
            }
            ForgeAction::AnalyzeTriage => {
                if self.forge.busy {
                    return;
                }
                let Some(f) = self.forge.feature().cloned() else {
                    return;
                };
                if self.triage_inputs_diverge(&f, cx) {
                    self.forge.pending_triage_overwrite = true;
                    cx.notify();
                    return;
                }
                self.forge.awaiting_triage_analysis = true;
                self.forge.triage_aside_open = true;
                self.run_forge(Operation::AnalyzeTriage(f.id, f.revision), cx);
                return;
            }
            ForgeAction::ConfirmAnalyzeTriage => {
                self.forge.pending_triage_overwrite = false;
                if let Some(f) = self.forge.feature().cloned() {
                    self.forge.awaiting_triage_analysis = true;
                    self.forge.triage_aside_open = true;
                    self.run_forge(Operation::AnalyzeTriage(f.id, f.revision), cx);
                }
                return;
            }
            ForgeAction::CancelAnalyzeTriage => {
                self.forge.pending_triage_overwrite = false;
                cx.notify();
                return;
            }
            ForgeAction::CloseTriageAside => {
                self.forge.triage_aside_open = false;
                cx.notify();
                return;
            }
            ForgeAction::ToggleFailureDetail(id) => {
                if !self.forge.expanded_failures.remove(&id) {
                    self.forge.expanded_failures.insert(id);
                }
                cx.notify();
                return;
            }
            ForgeAction::ToggleFeatureGroup(state) => {
                self.forge.toggle_group(state);
                cx.notify();
                return;
            }
            ForgeAction::AnalyzeDependencies => {
                if let Some(f) = self.forge.feature().cloned() {
                    self.run_forge(Operation::AnalyzeDependencies(f.id, f.revision), cx);
                }
                return;
            }
            ForgeAction::ClearAgentDependencies => {
                let Some(f) = self.forge.feature().cloned() else {
                    return;
                };
                let prerequisites = self
                    .forge
                    .snapshot
                    .dependencies
                    .iter()
                    .filter(|edge| {
                        edge.feature_id == f.id && edge.origin == DependencyOrigin::Agent
                    })
                    .map(|edge| edge.prerequisite_id.clone())
                    .collect::<Vec<_>>();
                if !prerequisites.is_empty() {
                    self.run_forge(Operation::ClearAgentDependencies(f.id, prerequisites), cx);
                }
                return;
            }
            ForgeAction::SetBacklogKindFilter(filter) => {
                self.forge.backlog_kind_filter = filter;
                cx.notify();
                return;
            }
            ForgeAction::SetBacklogStateFilter(filter) => {
                self.forge.backlog_state_filter = filter;
                cx.notify();
                return;
            }
            ForgeAction::SelectAllReadyTasks => {
                let failed_pulsations: HashSet<String> = self
                    .pulsations
                    .read(cx)
                    .pulsations
                    .iter()
                    .filter(|p| {
                        p.status == ikore_core::persistence_service::PulsationStatus::Failed
                    })
                    .map(|p| p.id.clone())
                    .collect();
                let query = self
                    .forge
                    .backlog_search
                    .read(cx)
                    .value()
                    .trim()
                    .to_ascii_lowercase();
                let ids: Vec<String> = self
                    .forge
                    .snapshot
                    .tasks
                    .iter()
                    .filter(|t| {
                        t.state != "superseded"
                            && self.forge.backlog_kind_filter.matches(t.draft.kind)
                            && self.forge.backlog_state_filter.matches(&t.state)
                            && self.forge.backlog_task_matches(t, &query)
                            && self.forge.is_task_selectable(t, &failed_pulsations)
                    })
                    .map(|t| t.id.clone())
                    .collect();
                for id in ids {
                    self.forge
                        .path_hint_inputs
                        .entry(id.clone())
                        .or_insert_with(|| {
                            cx.new(|cx| {
                                NativeTextInput::new("Optional file override, e.g. src/app.js", cx)
                            })
                        });
                    self.forge.selected_tasks.insert(id);
                }
                cx.notify();
                return;
            }
            ForgeAction::ClearMessageDraft => {
                self.forge.message.update(cx, |input, cx| input.clear(cx));
                cx.notify();
                return;
            }
            ForgeAction::ToggleSpecSection(key) => {
                if !self.forge.collapsed_spec_sections.remove(key) {
                    self.forge.collapsed_spec_sections.insert(key);
                }
                cx.notify();
                return;
            }
            ForgeAction::SetRating(index, value) => {
                let clamped = value.clamp(1, 5);
                let target = match index {
                    0 => &mut self.forge.impact,
                    1 => &mut self.forge.confidence,
                    _ => &mut self.forge.effort,
                };
                *target = clamped;
                cx.notify();
                return;
            }
            ForgeAction::SetLevel(level) => {
                self.forge.level = level.min(3);
                cx.notify();
                return;
            }
            ForgeAction::OpenTriageAside => {
                self.forge.triage_aside_open = true;
                cx.notify();
                return;
            }
            ForgeAction::ToggleDependencyFocusMode => {
                self.forge.dependencies_focus_mode = !self.forge.dependencies_focus_mode;
                cx.notify();
                return;
            }
            ForgeAction::AdjustWaveLimit(delta) => {
                let current = self
                    .forge
                    .wave_limit
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|&v| v > 0)
                    .unwrap_or_else(|| self.forge.snapshot.current_wave_limit.max(1) as i32);
                let next = (current + delta).clamp(1, 99);
                self.forge
                    .wave_limit
                    .update(cx, |input, cx| input.set_value(next.to_string(), cx));
                cx.notify();
                return;
            }
            ForgeAction::ToggleBacklogTaskDetails(task_id) => {
                if !self.forge.expanded_backlog_tasks.remove(&task_id) {
                    self.forge.expanded_backlog_tasks.insert(task_id);
                }
                cx.notify();
                return;
            }
            _ => {}
        }
        if self.forge.busy {
            return;
        }
        let f = self.forge.feature().cloned();
        let operation = match action {
            ForgeAction::Refresh => Operation::Refresh,
            ForgeAction::SaveTasks => {
                self.forge.section = ForgeSection::Backlog;
                if let Some((id, revision)) = &self.forge.editing_task {
                    Operation::EditTask(id.clone(), *revision, self.forge.drafts[0].draft(cx))
                } else {
                    Operation::CreateTasks(self.forge.drafts.iter().map(|d| d.draft(cx)).collect())
                }
            }
            ForgeAction::CreateFeature => {
                self.forge.section = ForgeSection::Incubation;
                if let Some((id, revision)) = &self.forge.source_task {
                    Operation::ConvertTask(
                        id.clone(),
                        *revision,
                        self.forge.feature_title.read(cx).value().into(),
                        self.forge.idea.read(cx).value().into(),
                    )
                } else {
                    Operation::CreateFeature(
                        self.forge.feature_title.read(cx).value().into(),
                        self.forge.idea.read(cx).value().into(),
                    )
                }
            }
            ForgeAction::Dispatch => Operation::Dispatch(
                self.forge.batch_title.read(cx).value().into(),
                self.forge
                    .snapshot
                    .tasks
                    .iter()
                    .filter(|t| self.forge.selected_tasks.contains(&t.id))
                    .map(|t| TaskSelection {
                        task_id: t.id.clone(),
                        expected_revision: t.revision,
                        manual_path_hint: self
                            .forge
                            .path_hint_inputs
                            .get(&t.id)
                            .map(|input| input.read(cx).value().to_string())
                            .filter(|value| !value.trim().is_empty()),
                    })
                    .collect(),
            ),
            ForgeAction::Send => {
                let project = self
                    .workspace
                    .read(cx)
                    .project_id
                    .as_ref()
                    .map(ToString::to_string);
                let Some(operation) = self.forge.message_operation(project.as_deref(), cx) else {
                    return;
                };
                operation
            }
            ForgeAction::RetryTurn => {
                let Some(operation) = self.failure_follow_up(FailureFollowUp::Retry, cx) else {
                    return;
                };
                operation
            }
            ForgeAction::AskAgentAboutFailure => {
                let Some(operation) = self.failure_follow_up(FailureFollowUp::Ask, cx) else {
                    return;
                };
                operation
            }
            ForgeAction::Approve => {
                let Some(f) = f else {
                    return;
                };
                Operation::Approve(f.id, f.revision)
            }
            ForgeAction::ContinueClarification(id, revision) => {
                let Some(f) = f.filter(|f| f.id == id && f.revision == revision) else {
                    return;
                };
                Operation::Send(
                    f.id,
                    revision,
                    ikore_core::feature_forge::CONTINUE_CLARIFICATION.into(),
                )
            }
            ForgeAction::ReviewAssumption(id, revision, assumption_id, input) => {
                let Some(f) = f.filter(|f| f.id == id && f.revision == revision) else {
                    return;
                };
                use ikore_core::feature_forge::AssumptionReviewAction;
                let action = match input {
                    AssumptionInput::Flag => AssumptionReviewAction::Flag,
                    AssumptionInput::AnswerFromDraft => {
                        let answer = self.forge.message.read(cx).value().to_owned();
                        if answer.trim().is_empty() {
                            self.forge.error =
                                Some("Write your answer in the Forge message field.".into());
                            cx.notify();
                            return;
                        }
                        AssumptionReviewAction::Answer { text: answer }
                    }
                };
                Operation::ReviewAssumption(f.id, revision, assumption_id, action)
            }
            ForgeAction::ApproveAndStart => {
                let Some(f) = f else {
                    return;
                };
                Operation::ApproveAndStart(f.id, f.revision)
            }
            ForgeAction::PreflightAdjust
            | ForgeAction::PreflightBreakOnPurpose
            | ForgeAction::PreflightNotAConflict => {
                let Some(operation) = self.forge.preflight_operation(&action, cx) else {
                    cx.notify();
                    return;
                };
                operation
            }
            ForgeAction::Archive => {
                let Some(f) = f else {
                    return;
                };
                Operation::Archive(f.id, self.forge.rationale.read(cx).value().into())
            }
            ForgeAction::Reopen => {
                let Some(f) = f else {
                    return;
                };
                Operation::Reopen(f.id)
            }
            ForgeAction::Complete => {
                let Some(f) = f else {
                    return;
                };
                Operation::Complete(f.id, f.revision)
            }
            ForgeAction::Move(id, wave) => Operation::Move(id, wave),
            ForgeAction::Dependency(prerequisite, add) => {
                let Some(f) = f else {
                    return;
                };
                Operation::Dependency(
                    f.id,
                    prerequisite,
                    add.then(|| self.forge.rationale.read(cx).value().into()),
                )
            }
            ForgeAction::SetLimit => {
                let Ok(limit) = self.forge.wave_limit.read(cx).value().parse() else {
                    self.forge.error =
                        Some("Enter a positive whole number for the capacity.".into());
                    cx.notify();
                    return;
                };
                Operation::SetLimit(limit)
            }
            ForgeAction::Evaluate => {
                let Some(f) = f else {
                    return;
                };
                Operation::Evaluate(
                    f.id,
                    f.revision,
                    FeatureEvaluation {
                        value: self.forge.filters[0].read(cx).value().into(),
                        alignment: self.forge.filters[1].read(cx).value().into(),
                        feasibility: self.forge.filters[2].read(cx).value().into(),
                        usability: self.forge.filters[3].read(cx).value().into(),
                        impact: Some(self.forge.impact),
                        confidence: Some(self.forge.confidence),
                        effort: Some(self.forge.effort),
                    },
                    self.forge.level,
                )
            }
            _ => return,
        };
        self.run_forge(operation, cx);
    }
    fn failure_follow_up(
        &self,
        follow_up: FailureFollowUp,
        cx: &Context<Self>,
    ) -> Option<Operation> {
        let project = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        self.forge.failure_operation(project.as_deref(), follow_up)
    }
    fn run_forge(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(project) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        if self.forge.project_id.as_ref() != Some(&project) {
            let generation = self.forge.generation;
            self.forge = ForgeUi::new(cx);
            self.forge.generation = generation;
            self.forge.project_id = Some(project.clone());
        }
        let background = matches!(operation, Operation::Refresh);
        if !self.forge.begin_operation(&operation) {
            return;
        }
        if !background {
            self.forge.error = None;
        }
        let generation = self.forge.generation;
        let selected = self.forge.selected_feature.clone();
        let original_selection = selected.clone();
        let runtime = core.runtime_handle().clone();
        let current_project = project.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || -> Result<_, String> {
                    let forge = FeatureForgeService::new(core.persistence().clone());
                    let tasks = TaskService::new(core.persistence().clone());
                    let key = uuid::Uuid::new_v4().to_string();
                    let mut selected = selected;
                    let mut notice = None;
                    let mut navigate = None;
                    let mut clear_capture = false;
                    let mut accepted_message = None;
                    let mut clear_batch_composer = false;
                    let outcome: Result<
                        (),
                        ikore_core::persistence_service::PersistenceServiceError,
                    > = (|| {
                        match operation {
                            Operation::EditTask(id, revision, draft) => {
                                tasks.revise(&project, &id, revision, draft)?;
                                clear_capture = true;
                                notice = Some("Task updated.".into());
                            }
                            Operation::ConvertTask(id, revision, title, idea) => {
                                let f = tasks.convert_to_feature(
                                    &project, &id, revision, &key, &title, &idea,
                                )?;
                                selected = Some(f.id.clone());
                                clear_capture = true;
                                navigate = Some(AppView::Forge);
                                core.feature_agent().start(
                                    &project,
                                    &f.id,
                                    f.revision,
                                    &format!("initial:{key}"),
                                    &f.original_idea,
                                )?;
                                clear_capture = true;
                                navigate = Some(AppView::Forge);
                            }
                            Operation::Refresh => {}
                            Operation::Navigate(navigation) => {
                                forge.save_navigation(&project, &navigation)?
                            }
                            Operation::RetryPublications => {
                                forge.retry_plan_publications(&project)?;
                            }
                            Operation::CreateTasks(drafts) => {
                                tasks.create(CreateTasksRequest {
                                    project_id: project.clone(),
                                    request_id: key,
                                    tasks: drafts,
                                })?;
                                notice = Some("Tasks added to backlog.".into());
                                clear_capture = true;
                                navigate = Some(AppView::Forge);
                            }
                            Operation::CreateFeature(title, idea) => {
                                let f = forge.create(CreateFeatureRequest {
                                    project_id: project.clone(),
                                    request_id: key.clone(),
                                    title,
                                    idea: idea.clone(),
                                })?;
                                selected = Some(f.id.clone());
                                clear_capture = true;
                                navigate = Some(AppView::Forge);
                                core.feature_agent().start(
                                    &project,
                                    &f.id,
                                    f.revision,
                                    &format!("initial:{key}"),
                                    &idea,
                                )?;
                                clear_capture = true;
                                navigate = Some(AppView::Forge);
                            }
                            Operation::Dispatch(title, selection) => {
                                core.runtime_handle()
                                    .block_on(core.terminals().refresh_stage_discovery(&project))
                                    .map_err(|error| {
                                        ikore_core::persistence_service::PersistenceServiceError::Cli {
                                            code: error.code().into(),
                                            message: error.to_string(),
                                        }
                                    })?;
                                let p = tasks.dispatch(CreatePulsationFromTasksRequest {
                                    project_id: project.clone(),
                                    request_id: key,
                                    title,
                                    tasks: selection,
                                })?;
                                notice = Some(format!(
                                    "Pulsation {} dispatched to queue.",
                                    p.feature_name
                                ));
                                navigate = Some(AppView::Pulsations);
                                clear_batch_composer = true;
                            }
                            Operation::Send(id, revision, message) => {
                                core.feature_agent()
                                    .start(&project, &id, revision, &key, &message)?;
                                accepted_message = Some((id, message));
                            }
                            Operation::ReviewAssumption(id, revision, assumption_id, action) => {
                                let request = ikore_core::feature_forge::ReviewAssumptionRequest {
                                    project_id: project.clone(), feature_id: id, expected_revision: revision, assumption_id, request_id: key, action
                                };
                                forge.review_assumption(&request)?;
                                if let ikore_core::feature_forge::AssumptionReviewAction::Answer { text } = request.action {
                                    accepted_message = Some((request.feature_id, text));
                                }
                                notice = Some("Assumption review saved.".into());
                            }
                            Operation::Approve(id, revision) => {
                                forge.approve(&project, &id, revision)?;
                                notice = Some(
                                    "Scope approved; tasks created. Plan the wave before dispatch."
                                        .into(),
                                );
                            }
                            Operation::ApproveAndStart(id, revision) => {
                                core.runtime_handle().block_on(core.terminals().refresh_stage_discovery(&project))
                                    .map_err(|error| ikore_core::persistence_service::PersistenceServiceError::Cli {code:error.code().into(),message:error.to_string()})?;
                                let result = forge.approve_and_start(ApproveAndStartRequest {
                                    project_id:project.clone(), feature_id:id.clone(), expected_revision:revision,
                                    request_id:format!("approve-start:{id}:{revision}"),
                                })?;
                                notice = Some(if let Some(pulse) = result.pulsation_id {
                                    navigate = Some(AppView::Pulsations);
                                    format!("Feature approved and started. Pulsation {pulse} is queued.")
                                } else {
                                    format!("{}{}",if result.approved {"Scope approved. "} else {""}, result.blockers.iter().map(|b|b.message.as_str()).collect::<Vec<_>>().join("\n"))
                                });
                            }
                            Operation::ResolvePreflight(id, finding, decision) => {
                                use ikore_core::feature_forge::preflight::PreflightAction;
                                notice = Some(
                                    match &decision {
                                        PreflightAction::Adjust => "Back to the discussion: the conflicts are in the composer. Approval stays blocked until a new triage.",
                                        PreflightAction::BreakOnPurpose => "Review the alternative and comparison in this assessment before approving.",
                                        PreflightAction::NotAConflict { .. } => "Your reason was recorded. Review any remaining conflicts before approving.",
                                    }
                                    .into(),
                                );
                                forge.resolve_preflight(&project, &id, &finding, decision)?;
                            }
                            Operation::Archive(id, reason) => {
                                forge.archive(&project, &id, &reason)?
                            }
                            Operation::Reopen(id) => forge.reopen(&project, &id)?,
                            Operation::Complete(id, revision) => {
                                forge.complete(&project, &id, revision)?
                            }
                            Operation::Move(id, wave) => {
                                forge.move_to_wave(&project, &id, wave, 0)?;
                            }
                            Operation::Dependency(id, pre, reason) => {
                                forge.set_dependency(&project, &id, &pre, reason.as_deref())?
                            }
                            Operation::SetLimit(limit) => forge.set_wave_limit(&project, limit)?,
                            Operation::Evaluate(id, revision, evaluation, level) => {
                                forge.evaluate(&project, &id, revision, evaluation, level)?;
                            }
                            Operation::AnalyzeTriage(id, revision) => {
                                core.feature_agent()
                                    .start_triage_analysis(&project, &id, revision, &key)?;
                                notice = Some("Feature Agent is evaluating this feature…".into());
                            }
                            Operation::AnalyzeDependencies(id, revision) => {
                                core.feature_agent()
                                    .start_dependency_analysis(&project, &id, revision, &key)?;
                                notice = Some("Feature Agent is mapping prerequisites…".into());
                            }
                            Operation::ClearAgentDependencies(id, prerequisites) => {
                                let removed = prerequisites.len();
                                for prerequisite in prerequisites {
                                    forge.set_dependency(&project, &id, &prerequisite, None)?;
                                }
                                let relations = crate::widgets::plural(
                                    removed,
                                    "agent-proposed relation",
                                    "agent-proposed relations",
                                );
                                notice = Some(format!("Removed {relations}."));
                            }
                        }
                        Ok(())
                    })();
                    let error = outcome.err().map(|e| e.to_string());
                    forge
                        .reconcile_plan_publications(&project)
                        .map_err(|e| e.to_string())?;
                    let issues = forge
                        .publication_issues(&project)
                        .map_err(|e| e.to_string())?;
                    if !issues.is_empty() {
                        notice = Some(issues.join("\n"));
                    }
                    let ForgeViewSnapshot {
                        snapshot,
                        selected_feature: selected,
                        history,
                    } = forge
                        .view_snapshot(&project, selected.as_deref())
                        .map_err(|e| e.to_string())?;
                    let start_preview = selected.as_ref().and_then(|id|snapshot.features.iter().find(|f|&f.id==id))
                        .and_then(|feature|forge.preview_approve_and_start(&ApproveAndStartRequest {
                            project_id:project.clone(),feature_id:feature.id.clone(),expected_revision:feature.revision,
                            request_id:format!("approve-start:{}:{}",feature.id,feature.revision),
                        }).ok());
                    Ok((
                        snapshot,
                        selected,
                        history,
                        notice,
                        navigate,
                        clear_capture,
                        accepted_message,
                        clear_batch_composer,
                        error,
                        start_preview,
                    ))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |model, cx| {
                if model.forge.generation != generation
                    || model
                        .workspace
                        .read(cx)
                        .project_id
                        .as_ref()
                        .map(ToString::to_string)
                        .as_ref()
                        != Some(&current_project)
                {
                    return;
                }
                match result {
                    Ok((
                        snapshot,
                        selected,
                        history,
                        notice,
                        navigate,
                        clear_capture,
                        accepted_message,
                        clear_batch_composer,
                        error,
                        start_preview,
                    )) => {
                        if clear_batch_composer {
                            model.forge.clear_batch_composer(cx);
                        }
                        // Backlog is UI-only and has no core equivalent, so a background refresh
                        // must never bounce the user out of it into a persisted feature section.
                        if model.forge.selected_feature.is_none()
                            && model.forge.section != ForgeSection::Backlog
                        {
                            model.forge.section =
                                ForgeSection::from_core_index(snapshot.navigation.section);
                        }
                        let failed_pulsations: HashSet<String> = model
                            .pulsations
                            .read(cx)
                            .pulsations
                            .iter()
                            .filter(|p| {
                                p.status == ikore_core::persistence_service::PulsationStatus::Failed
                            })
                            .map(|p| p.id.clone())
                            .collect();
                        model.forge.apply_snapshot(snapshot, &failed_pulsations);
                        if model.forge.selected_feature == original_selection {
                            model.forge.selected_feature = selected;
                            model.forge.history = history;
                            model.forge.start_preview = start_preview;
                        }
                        // Starting an analysis only queues the turn, so the verdict
                        // lands on a later refresh. Reload the form the moment that
                        // turn stops running -- and only then, so an unrelated
                        // refresh never overwrites answers being typed.
                        if model.forge.awaiting_triage_analysis
                            && !model.forge.history.iter().any(|turn| {
                                turn.kind == TurnKind::Triage && turn.status == "running"
                            })
                        {
                            model.forge.awaiting_triage_analysis = false;
                            model.hydrate_triage_inputs(cx);
                        }
                        if !background || notice.is_some() {
                            model.forge.notice = notice;
                        }
                        if !background || error.is_some() {
                            model.forge.error = error;
                        }
                        if clear_capture {
                            model.forge.new_open = false;
                            model.forge.drafts = vec![DraftInputs::new(cx)];
                        }
                        if let Some((feature, message)) = accepted_message {
                            model.forge.clear_accepted_message(&feature, &message, cx);
                        }
                        if let Some(view) = navigate {
                            model.select_view(view, cx);
                            model.refresh_pulsations(cx);
                        }
                    }
                    Err(error) => model.forge.error = Some(error),
                }
                if let Some(operation) = model.forge.finish_operation() {
                    model.run_forge(operation, cx);
                }
                cx.notify();
            });
        })
        .detach();
        if !background {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Focusable, Modifiers, TestAppContext, VisualTestContext, px, size};
    use ikore_core::feature_forge::{TurnFailure, TurnFailureKind};
    use ikore_core::persistence_service::{Pulsation, PulsationStage, PulsationStatus};

    fn feature() -> Feature {
        Feature {
            id: "feature".into(),
            project_id: "project".into(),
            title: "Export".into(),
            original_idea: "Export documents".into(),
            revision: 1,
            approved_revision: None,
            state: FeatureState::Incubating,
            brief: Default::default(),
            evaluation: Default::default(),
            structural_level: 0,
            wave: None,
            position: 0,
            archive_reason: None,
        }
    }

    #[gpui::test]
    fn selecting_a_question_option_only_fills_the_composer_for_the_current_turn(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.forge.snapshot.features = vec![feature()];
            model.forge.snapshot.features[0].revision = 2;
            model.forge.selected_feature = Some("feature".into());
            let mut turn = failed_turn("question-turn", TurnFailureKind::ReplyUnreadable);
            turn.status = "completed".into();
            turn.failure = None;
            turn.questions = vec!["Which format?".into()];
            turn.question_details = vec![ikore_core::feature_forge::FeatureQuestion {
                question_index: 0,
                explanation: "Choose the consumer's format.".into(),
                options: vec![ikore_core::feature_forge::FeatureQuestionOption {
                    label: "JSON".into(),
                    explanation: "Preserves structure.".into(),
                }],
                recommended_option: Some(0),
            }];
            model.forge.history = vec![turn];
            model.forge_action(
                ForgeAction::ChooseQuestionOption("question-turn".into(), 0, 0),
                cx,
            );
            assert_eq!(model.forge.message.read(cx).value(), "Which format?: JSON");
            assert!(!model.forge.busy);
            model.forge.snapshot.features[0].revision += 1;
            model
                .forge
                .message
                .update(cx, |input, cx| input.set_value("Keep this draft", cx));
            model.forge_action(
                ForgeAction::ChooseQuestionOption("question-turn".into(), 0, 0),
                cx,
            );
            assert_eq!(model.forge.message.read(cx).value(), "Keep this draft");
        });
    }

    #[gpui::test]
    fn message_admission_and_acknowledgement_preserve_newer_drafts(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            let forge = &mut model.forge;
            forge.project_id = Some("project".into());
            forge.snapshot.features = vec![feature()];
            forge.selected_feature = Some("feature".into());
            for draft in ["", " \n\t"] {
                forge.message.update(cx, |i, cx| i.set_value(draft, cx));
                assert!(forge.message_operation(Some("project"), cx).is_none());
            }
            let draft = "cafe 👋\nDetails";
            forge.message.update(cx, |i, cx| i.set_value(draft, cx));
            assert!(matches!(forge.message_operation(Some("project"), cx), Some(Operation::Send(id, 1, text)) if id == "feature" && text == draft));
            assert!(forge.message_operation(Some("other-project"), cx).is_none());
            forge.busy = true;
            assert!(forge.message_operation(Some("project"), cx).is_none());
            forge.busy = false;
            forge.history.push(FeatureTurn { id: "turn".into(), feature_id: "feature".into(), feature_revision: 1, status: "running".into(), user_message: "Previous message".into(), assistant_message: None, error: None, suggested_dependencies: vec![], kind: TurnKind::Discovery, failure: None, notices: vec![], questions:vec![], question_details:vec![] });
            assert!(forge.message_operation(Some("project"), cx).is_none());
            forge.history[0].status = "failed".into();
            assert!(forge.message_operation(Some("project"), cx).is_some());
            forge.snapshot.features[0].state = FeatureState::Archived;
            assert!(forge.message_operation(Some("project"), cx).is_none());
            forge.clear_accepted_message("other-feature", draft, cx);
            assert_eq!(forge.message.read(cx).value(), draft);
            forge.clear_accepted_message("feature", "older draft", cx);
            assert_eq!(forge.message.read(cx).value(), draft);
            forge.clear_accepted_message("feature", draft, cx);
            assert_eq!(forge.message.read(cx).value(), "");
        });
    }

    fn failed_turn(id: &str, kind: TurnFailureKind) -> FeatureTurn {
        FeatureTurn {
            id: id.into(),
            feature_id: "feature".into(),
            feature_revision: 1,
            status: "failed".into(),
            user_message: "Answers".into(),
            assistant_message: None,
            error: Some("raw".into()),
            suggested_dependencies: vec![],
            kind: TurnKind::Discovery,
            failure: Some(TurnFailure::new(kind, "raw")),
            notices: vec![],
            questions: vec![],
            question_details: vec![],
        }
    }

    #[gpui::test]
    fn failure_follow_ups_exist_only_for_the_newest_failed_reply(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, _| {
            let forge = &mut model.forge;
            forge.project_id = Some("project".into());
            forge.snapshot.features = vec![feature()];
            forge.selected_feature = Some("feature".into());
            let retry = |forge: &ForgeUi| forge.failure_operation(Some("project"), FailureFollowUp::Retry);
            let ask = |forge: &ForgeUi| forge.failure_operation(Some("project"), FailureFollowUp::Ask);

            assert!(retry(forge).is_none() && ask(forge).is_none(), "nothing failed yet");

            forge.history = vec![failed_turn("t1", TurnFailureKind::ReplyUnreadable)];
            assert!(matches!(retry(forge), Some(Operation::Send(id, 1, text)) if id == "feature" && text == RETRY_MESSAGE));
            assert!(matches!(ask(forge), Some(Operation::Send(id, 1, text)) if id == "feature" && text == ASK_AGENT_MESSAGE));
            assert!(forge.failure_operation(Some("other-project"), FailureFollowUp::Retry).is_none());

            forge.busy = true;
            assert!(retry(forge).is_none(), "the same gate as the composer");
            forge.busy = false;

            let mut running = failed_turn("t2", TurnFailureKind::Unclassified);
            running.status = "running".into();
            running.failure = None;
            forge.history.push(running);
            assert!(retry(forge).is_none(), "a newer running turn owns the conversation");

            forge.history = vec![failed_turn("t1", TurnFailureKind::ProviderSetup)];
            assert!(retry(forge).is_some());
            assert!(ask(forge).is_none(), "the agent is not asked about a route it cannot use");

            forge.history = vec![failed_turn("t1", TurnFailureKind::ContextTooLarge)];
            assert!(retry(forge).is_none() && ask(forge).is_none());

            forge.history = vec![
                failed_turn("t1", TurnFailureKind::ReplyLanguage),
                failed_turn("t2", TurnFailureKind::ReplyLanguage),
            ];
            assert!(retry(forge).is_some());
            assert!(ask(forge).is_none(), "the second identical failure stops the paid follow-up");

            forge.history = vec![failed_turn("t1", TurnFailureKind::ReplyLanguage)];
            forge.snapshot.features[0].state = FeatureState::Archived;
            assert!(retry(forge).is_none(), "an archived feature takes no messages");
        });
    }

    fn finish_request(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            visual.run_until_parked();
            if !model.read_with(visual, |m, _| m.forge.busy) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Forge request timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[gpui::test]
    fn forge_assumptions_native_review_saves_the_draft_without_a_model_turn(
        cx: &mut TestAppContext,
    ) {
        use ikore_core::feature_forge::{
            AssumptionCategory, AssumptionReviewAction, FeatureAssumption,
        };
        use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
        let harness = ikore_test_support::CoreTestHarness::new();
        let core = harness.core();
        let project = core
            .persistence()
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: harness.workspace_dir().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        let forge = FeatureForgeService::new(core.persistence().clone());
        let initial = forge
            .create(CreateFeatureRequest {
                project_id: project.clone(),
                request_id: "review-from-ui".into(),
                title: "Export scope".into(),
                idea: "Export a selection".into(),
            })
            .unwrap();
        let mut brief = initial.brief;
        brief.objective = "Export the selected records.".into();
        brief.assumptions.push(FeatureAssumption {
            id: "S1".into(),
            text: "Use visible records.".into(),
            category: AssumptionCategory::Scope,
            reason: "The list is filtered.".into(),
            review: None,
        });
        let feature = forge
            .revise(&project, &initial.id, initial.revision, brief)
            .unwrap();
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace
                .update(cx, |w, _| w.project_id = Some(project.clone().into()));
            m.select_view(AppView::Forge, cx);
            m.open_first_forge(cx);
            m.core = Some(core.clone());
            m.forge.project_id = Some(project.clone());
            m.forge.selected_feature = Some(feature.id.clone());
            m.forge.snapshot.features = vec![feature.clone()];
            m.forge.section = ForgeSection::Incubation;
            cx.notify();
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("forge-review-assumption-S1").is_some());
        model.update(visual, |m, cx| {
            m.forge_action(
                ForgeAction::ReviewAssumption(
                    feature.id.clone(),
                    feature.revision,
                    "S1".into(),
                    AssumptionInput::Flag,
                ),
                cx,
            )
        });
        finish_request(&model, visual);
        let flagged = forge.get(&project, &feature.id).unwrap();
        assert_eq!(
            flagged.brief.assumptions[0].review,
            Some(AssumptionReviewAction::Flag)
        );
        let answer = "Only my selection 👋";
        model.update(visual, |m, cx| {
            m.forge.message.update(cx, |i, cx| i.set_value(answer, cx));
            m.forge_action(
                ForgeAction::ReviewAssumption(
                    feature.id.clone(),
                    feature.revision,
                    "S1".into(),
                    AssumptionInput::AnswerFromDraft,
                ),
                cx,
            );
            assert!(!m.forge.busy);
            m.forge_action(
                ForgeAction::ReviewAssumption(
                    feature.id.clone(),
                    flagged.revision,
                    "S1".into(),
                    AssumptionInput::AnswerFromDraft,
                ),
                cx,
            );
        });
        finish_request(&model, visual);
        let saved = forge.get(&project, &feature.id).unwrap();
        assert!(model.read_with(visual, |m, cx| m.forge.message.read(cx).value().is_empty()));
        assert_eq!(
            saved.brief.assumptions[0].review,
            Some(AssumptionReviewAction::Answer {
                text: answer.into()
            })
        );
        assert!(saved.brief.pending_decisions.is_empty());
        assert!(
            core.feature_agent()
                .history(&project, &feature.id)
                .unwrap()
                .is_empty()
        );
    }

    #[gpui::test]
    fn forge_enter_and_button_share_admission_and_recreated_subscriptions(cx: &mut TestAppContext) {
        use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
        let harness = ikore_test_support::CoreTestHarness::new();
        let core = harness.core();
        let project = core
            .persistence()
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: harness.workspace_dir().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        let feature = FeatureForgeService::new(core.persistence().clone())
            .create(CreateFeatureRequest {
                project_id: project.clone(),
                request_id: "composer-test".into(),
                title: "Export".into(),
                idea: "Export documents".into(),
            })
            .unwrap();
        cx.update(crate::text_input::register_text_input_keybindings);
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace
                .update(cx, |w, _| w.project_id = Some(project.clone().into()));
            m.select_view(AppView::Forge, cx);
            m.open_first_forge(cx);
            m.core = Some(core.clone());
            m.chat_draft_input
                .update(cx, |i, cx| i.set_value("Companion draft", cx));
        });
        let mut old_input = None;
        for _ in 0..3 {
            let input = model.update(visual, |m, cx| {
                m.forge = ForgeUi::new(cx);
                m.forge.project_id = Some(project.clone());
                m.forge.selected_feature = Some(feature.id.clone());
                m.forge.snapshot.features = vec![feature.clone()];
                // Force local admission failure before any provider can run.
                m.forge.snapshot.features[0].revision += 100;
                m.forge.section = ForgeSection::Incubation;
                m.forge
                    .message
                    .update(cx, |i, cx| i.set_value("cafe 👋", cx));
                cx.notify();
                m.forge.message.clone()
            });
            visual.run_until_parked();
            if let Some(old) = old_input.take() {
                let old: Entity<NativeTextInput> = old;
                old.update(visual, |_, cx| cx.emit(Submit));
                visual.run_until_parked();
                assert_eq!(model.read_with(visual, |m, _| m.forge.generation), 0);
            }
            visual.update(|window, cx| input.read(cx).focus_handle(cx).focus(window));
            visual.simulate_keystrokes("shift-enter");
            assert_eq!(model.read_with(visual, |m, _| m.forge.generation), 0);
            assert_eq!(
                input.read_with(visual, |i, _| i.value().to_owned()),
                "cafe 👋\n"
            );
            visual.simulate_keystrokes("enter enter enter");
            finish_request(&model, visual);
            model.read_with(visual, |m, cx| {
                assert_eq!(
                    m.forge.generation, 1,
                    "repeated Enter must have one admission"
                );
                assert!(m.forge.error.is_some());
                assert_eq!(m.forge.message.read(cx).value(), "cafe 👋\n");
                assert_eq!(m.chat_draft_input.read(cx).value(), "Companion draft");
            });
            model.update(visual, |m, cx| {
                m.forge.snapshot.features[0].revision += 100;
                cx.notify();
            });
            visual.run_until_parked();
            let button = visual.debug_bounds("send-feature-message").unwrap();
            visual.simulate_click(button.center(), Modifiers::default());
            finish_request(&model, visual);
            model.read_with(visual, |m, cx| {
                assert_eq!(m.forge.generation, 2);
                assert!(m.forge.error.is_some());
                assert_eq!(m.forge.message.read(cx).value(), "cafe 👋\n");
            });
            assert!(
                core.feature_agent()
                    .history(&project, &feature.id)
                    .unwrap()
                    .is_empty()
            );
            old_input = Some(input);
        }
    }

    #[gpui::test]
    fn refresh_bursts_coalesce_without_blocking_commands_or_losing_navigation(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, _| {
            let forge = &mut model.forge;
            assert!(forge.begin_operation(&Operation::Refresh));
            assert!(!forge.busy);
            let old_generation = forge.generation;
            for _ in 0..20 { assert!(!forge.begin_operation(&Operation::Refresh)); }
            assert_eq!(forge.generation, old_generation);
            let trailing = forge.finish_operation().expect("one trailing refresh");
            assert!(matches!(trailing, Operation::Refresh));
            assert!(forge.begin_operation(&trailing));
            // A deliberate mutation supersedes a background read immediately.
            assert!(forge.begin_operation(&Operation::SetLimit(4)));
            assert!(forge.busy);
            assert!(forge.generation > old_generation);
            assert!(!forge.begin_operation(&Operation::Refresh));
            for section in 1..=4 {
                assert!(!forge.begin_operation(&Operation::Navigate(ForgeNavigation { section, selected_feature_id: Some(format!("feature-{section}")) })));
            }
            assert!(!forge.begin_operation(&Operation::SetLimit(5)), "mutations must stay serial");
            let next = forge.finish_operation().unwrap();
            assert!(matches!(&next, Operation::Navigate(n) if n.section == 4 && n.selected_feature_id.as_deref() == Some("feature-4")));
            assert!(forge.begin_operation(&next));
            assert!(forge.finish_operation().is_none(), "navigation also loads the latest snapshot");
        });
    }

    #[test]
    fn unchanged_polls_and_stage_updates_do_not_invalidate_forge() {
        let pulse = Pulsation {
            id: "pulse".into(),
            project_id: "project".into(),
            feature_name: "Feature".into(),
            status: PulsationStatus::Running,
            stage: PulsationStage::Code,
            terminal_reason: None,
            created_at: "before".into(),
            updated_at: "before".into(),
        };
        let mut next = pulse.clone();
        next.updated_at = "after".into();
        next.stage = PulsationStage::Test;
        assert!(!task_runtime_changed(
            std::slice::from_ref(&pulse),
            std::slice::from_ref(&next)
        ));
        next.status = PulsationStatus::Done;
        assert!(task_runtime_changed(
            std::slice::from_ref(&pulse),
            std::slice::from_ref(&next)
        ));
        assert!(!task_runtime_changed(
            std::slice::from_ref(&next),
            std::slice::from_ref(&next)
        ));
        next.status = PulsationStatus::Failed;
        assert!(task_runtime_changed(&[pulse], &[next]));
    }

    fn test_task(id: &str, state: &str, active_pulse: Option<&str>) -> WorkTask {
        WorkTask {
            id: id.into(),
            project_id: "project".into(),
            revision: 1,
            draft: TaskDraft {
                title: format!("Task {id}"),
                kind: TaskKind::Feature,
                description: "Test description".into(),
                criteria: vec![],
                dependencies: vec![],
                feature_id: None,
            },
            feature_revision: None,
            state: state.into(),
            active_pulsation_id: active_pulse.map(Into::into),
            completed_pulsation_id: None,
        }
    }

    #[gpui::test]
    fn reconcile_selected_tasks_evicts_done_and_ineligible_tasks(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            let forge = &mut model.forge;
            forge.snapshot.tasks = vec![
                test_task("task-ready", "ready", None),
                test_task("task-done", "done", None),
                test_task("task-queued-failed", "queued", Some("pulse-failed")),
                test_task("task-queued-running", "queued", Some("pulse-running")),
            ];
            for id in [
                "task-ready",
                "task-done",
                "task-queued-failed",
                "task-queued-running",
            ] {
                forge.selected_tasks.insert(id.into());
                forge
                    .path_hint_inputs
                    .insert(id.into(), cx.new(|cx| NativeTextInput::new("hint", cx)));
            }
            let mut failed_pulsations = HashSet::new();
            failed_pulsations.insert("pulse-failed".into());

            forge.reconcile_selected_tasks(&failed_pulsations);

            assert!(forge.selected_tasks.contains("task-ready"));
            assert!(forge.path_hint_inputs.contains_key("task-ready"));

            assert!(forge.selected_tasks.contains("task-queued-failed"));
            assert!(forge.path_hint_inputs.contains_key("task-queued-failed"));

            assert!(!forge.selected_tasks.contains("task-done"));
            assert!(!forge.path_hint_inputs.contains_key("task-done"));

            assert!(!forge.selected_tasks.contains("task-queued-running"));
            assert!(!forge.path_hint_inputs.contains_key("task-queued-running"));
        });
    }

    #[gpui::test]
    fn clear_batch_composer_resets_selection_hints_and_title(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            let forge = &mut model.forge;
            forge.selected_tasks.insert("task-1".into());
            forge.path_hint_inputs.insert(
                "task-1".into(),
                cx.new(|cx| NativeTextInput::new("hint", cx)),
            );
            forge
                .batch_title
                .update(cx, |input, cx| input.set_value("Batch Title", cx));

            forge.clear_batch_composer(cx);

            assert!(forge.selected_tasks.is_empty());
            assert!(forge.path_hint_inputs.is_empty());
            assert_eq!(forge.batch_title.read(cx).value(), "");
        });
    }

    #[gpui::test]
    fn toggle_task_rejects_ineligible_tasks_and_allows_deselection(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.forge.snapshot.tasks = vec![
                test_task("task-ready", "ready", None),
                test_task("task-done", "done", None),
            ];

            // Toggling ready task selects it
            model.forge_action(ForgeAction::ToggleTask("task-ready".into()), cx);
            assert!(model.forge.selected_tasks.contains("task-ready"));

            // Toggling done task does NOT select it
            model.forge_action(ForgeAction::ToggleTask("task-done".into()), cx);
            assert!(!model.forge.selected_tasks.contains("task-done"));

            // If a done task was already selected (e.g. transient state), toggle deselects it
            model.forge.selected_tasks.insert("task-done".into());
            model.forge_action(ForgeAction::ToggleTask("task-done".into()), cx);
            assert!(!model.forge.selected_tasks.contains("task-done"));
        });
    }

    #[gpui::test]
    fn clear_selected_tasks_action_clears_selection_and_hints(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.forge.selected_tasks.insert("task-1".into());
            model.forge.path_hint_inputs.insert(
                "task-1".into(),
                cx.new(|cx| NativeTextInput::new("hint", cx)),
            );
            model.forge_action(ForgeAction::ClearSelectedTasks, cx);
            assert!(model.forge.selected_tasks.is_empty());
            assert!(model.forge.path_hint_inputs.is_empty());
        });
    }

    #[gpui::test]
    fn batch_destinations_are_automatic_and_file_overrides_remain_optional(
        cx: &mut TestAppContext,
    ) {
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        for (feature_owned, description) in [
            (false, "Create the notes application"),
            (true, "Define the product vision and MVP boundaries"),
            (true, "Update src/app.js"),
        ] {
            model.update(visual, |model, cx| {
                model.workspace.update(cx, |workspace, _| {
                    workspace.project_id = Some("project".into())
                });
                model.select_view(AppView::Forge, cx);
                model.open_first_forge(cx);
                model.forge.section = ForgeSection::Backlog;
                model.forge.clear_batch_composer(cx);
                let mut task = test_task("automatic-path", "ready", None);
                task.draft.description = description.into();
                task.draft.feature_id = feature_owned.then(|| "feature".into());
                model.forge.snapshot.tasks = vec![task];
                model.forge_action(ForgeAction::ToggleTask("automatic-path".into()), cx);
            });
            visual.run_until_parked();
            assert!(visual.debug_bounds("forge-destination-guidance").is_some());
            assert!(visual.debug_bounds("request-path-automatic-path").is_none());
            assert!(
                visual
                    .debug_bounds("native-input:Optional file override, e.g. src/app.js")
                    .is_some()
            );
            assert!(visual.debug_bounds("dispatch-batch").is_some());
            model.read_with(visual, |model, cx| {
                assert!(
                    model.forge.path_hint_inputs["automatic-path"]
                        .read(cx)
                        .value()
                        .is_empty()
                );
                assert!(model.forge.selected_tasks.contains("automatic-path"));
            });
        }
    }

    #[gpui::test]
    fn approval_and_wave_changes_refresh_tasks_without_restarting(cx: &mut TestAppContext) {
        use ikore_core::feature_forge::FeatureBrief;
        use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;
        let harness = ikore_test_support::CoreTestHarness::new();
        let core = harness.core();
        let project = core
            .persistence()
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: harness.workspace_dir().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        let forge = FeatureForgeService::new(core.persistence().clone());
        let feature = forge
            .create(CreateFeatureRequest {
                project_id: project.clone(),
                request_id: "approval-refresh".into(),
                title: "Notes foundation".into(),
                idea: "Create a local notes application".into(),
            })
            .unwrap();
        let criterion = AcceptanceCriterion {
            id: "criterion-1".into(),
            description: "Notes remain available after reopening the application".into(),
        };
        let feature = forge
            .revise(
                &project,
                &feature.id,
                feature.revision,
                FeatureBrief {
                    objective: "Create local notes".into(),
                    audience: "Students".into(),
                    behavior: "Create notes and preserve them locally".into(),
                    scope: "Local note storage".into(),
                    criteria: vec![criterion.clone()],
                    tasks: vec![TaskDraft {
                        title: "Create local notes".into(),
                        kind: TaskKind::Foundation,
                        description: "Create the initial application structure".into(),
                        criteria: vec![criterion],
                        dependencies: vec![],
                        feature_id: None,
                    }],
                    coverage: "complete".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |model, cx| {
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(project.clone().into())
            });
            model.select_view(AppView::Forge, cx);
            model.open_first_forge(cx);
            model.core = Some(core.clone());
            model.forge.project_id = Some(project.clone());
            model.forge.selected_feature = Some(feature.id.clone());
            model.forge.snapshot.features = vec![feature.clone()];
            model.forge_action(ForgeAction::Approve, cx);
        });
        finish_request(&model, visual);
        model.read_with(visual, |model, _| {
            assert!(model.forge.error.is_none(), "{:?}", model.forge.error);
            assert_eq!(
                model.forge.feature().unwrap().approved_revision,
                Some(feature.revision)
            );
            assert_eq!(model.forge.snapshot.tasks.len(), 1);
            assert_eq!(model.forge.snapshot.tasks[0].state, "ready");
        });
        model.update(visual, |model, cx| {
            model.forge_action(ForgeAction::Move(feature.id.clone(), Wave::Current), cx);
        });
        finish_request(&model, visual);
        model.update(visual, |model, cx| {
            assert!(model.forge.error.is_none(), "{:?}", model.forge.error);
            assert_eq!(model.forge.feature().unwrap().wave, Some(Wave::Current));
            let task_id = model.forge.snapshot.tasks[0].id.clone();
            model.forge_action(ForgeAction::ToggleTask(task_id.clone()), cx);
            assert!(model.forge.selected_tasks.contains(&task_id));
        });
        assert!(
            TaskService::new(core.persistence().clone())
                .list(&project)
                .unwrap()
                .iter()
                .all(|task| task.state == "ready")
        );
    }

    #[gpui::test]
    fn the_batch_composer_says_when_the_review_policy_needs_composition(cx: &mut TestAppContext) {
        // ADR-034 D1: batches without stage composition do not get the
        // review policy, risk scrutiny or coverage; the composer says so.
        cx.update(crate::text_input::register_text_input_keybindings);
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace
                .update(cx, |w, _| w.project_id = Some("test-project".into()));
            m.forge.project_id = Some("test-project".into());
            m.select_view(AppView::Forge, cx);
            m.open_first_forge(cx);
            m.forge.section = ForgeSection::Backlog;
            m.forge.snapshot.composition_enabled = false;
            cx.notify();
        });
        visual.run_until_parked();
        assert!(
            visual
                .debug_bounds("review-policy-needs-composition")
                .is_some()
        );
        assert!(visual.debug_bounds("dispatch-batch").is_some());

        model.update(visual, |m, cx| {
            m.forge.snapshot.composition_enabled = true;
            cx.notify();
        });
        visual.run_until_parked();
        assert!(
            visual
                .debug_bounds("review-policy-needs-composition")
                .is_none()
        );
        assert!(visual.debug_bounds("dispatch-batch").is_some());
    }

    #[gpui::test]
    fn selected_done_task_retains_deselection_button_and_composer_remove_button(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::text_input::register_text_input_keybindings);
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace
                .update(cx, |w, _| w.project_id = Some("test-project".into()));
            m.forge.project_id = Some("test-project".into());
            m.select_view(AppView::Forge, cx);
            m.open_first_forge(cx);
            m.forge.section = ForgeSection::Backlog;
            m.forge.snapshot.tasks = vec![test_task("task-done-1", "done", None)];
            m.forge.selected_tasks.insert("task-done-1".into());
            cx.notify();
        });
        visual.run_until_parked();

        // The backlog card still displays "select-task-task-done-1" because selected == true
        assert!(visual.debug_bounds("select-task-task-done-1").is_some());
        // The composer card displays "remove-selected-task-task-done-1"
        assert!(
            visual
                .debug_bounds("remove-selected-task-task-done-1")
                .is_some()
        );
        // The composer card displays "clear-selected-tasks"
        assert!(visual.debug_bounds("clear-selected-tasks").is_some());

        // Clicking the ✕ button in composer removes it
        let remove_btn = visual
            .debug_bounds("remove-selected-task-task-done-1")
            .unwrap();
        visual.simulate_click(remove_btn.center(), Modifiers::default());
        visual.run_until_parked();

        model.read_with(visual, |m, _| {
            assert!(m.forge.selected_tasks.is_empty());
        });

        // A non-selected done task in a fresh window renders neither the backlog select button nor composer remove button
        let (model2, visual2) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual2.simulate_resize(size(px(1440.0), px(900.0)));
        model2.update(visual2, |m, cx| {
            m.workspace
                .update(cx, |w, _| w.project_id = Some("test-project".into()));
            m.forge.project_id = Some("test-project".into());
            m.select_view(AppView::Forge, cx);
            m.open_first_forge(cx);
            m.forge.section = ForgeSection::Backlog;
            m.forge.snapshot.tasks = vec![test_task("task-done-2", "done", None)];
            cx.notify();
        });
        visual2.run_until_parked();

        assert!(visual2.debug_bounds("select-task-task-done-2").is_none());
        assert!(
            visual2
                .debug_bounds("remove-selected-task-task-done-2")
                .is_none()
        );
        assert!(visual2.debug_bounds("clear-selected-tasks").is_none());
    }

    use crate::test_support::blocking_finding;

    #[gpui::test]
    fn preflight_decisions_act_on_the_current_blocking_finding_only(cx: &mut TestAppContext) {
        use ikore_core::feature_forge::preflight::{PreflightAction, PreflightResolution};
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            let forge = &mut model.forge;
            forge.project_id = Some("project".into());
            let mut f = feature();
            f.state = FeatureState::InTriage;
            forge.snapshot.features = vec![f.clone()];
            forge.selected_feature = Some("feature".into());

            // No finding: nothing blocks and no decision is offered.
            assert!(forge.preflight_block(&f).is_none());
            assert!(forge.preflight_operation(&ForgeAction::PreflightAdjust, cx).is_none());

            forge.snapshot.preflight = vec![blocking_finding("feature", 1)];
            assert!(forge.preflight_block(&f).unwrap().contains("needs your decision"));

            // A dismissal without a reason is refused before it reaches the host.
            forge.rationale.update(cx, |i, cx| i.set_value("  ", cx));
            assert!(forge.preflight_operation(&ForgeAction::PreflightNotAConflict, cx).is_none());
            assert_eq!(forge.error.as_deref(), Some(PREFLIGHT_REASON_REQUIRED));
            forge.rationale.update(cx, |i, cx| {
                i.set_value("Only the release script uses it.", cx)
            });
            assert!(matches!(
                forge.preflight_operation(&ForgeAction::PreflightNotAConflict, cx),
                Some(Operation::ResolvePreflight(id, finding, PreflightAction::NotAConflict { reason }))
                    if id == "feature" && finding == "finding" && reason == "Only the release script uses it."
            ));
            assert!(matches!(
                forge.preflight_operation(&ForgeAction::PreflightBreakOnPurpose, cx),
                Some(Operation::ResolvePreflight(_, _, PreflightAction::BreakOnPurpose))
            ));

            // The host did not offer an explanation for this rule.
            forge.snapshot.preflight[0].can_explain = false;
            assert!(forge.preflight_operation(&ForgeAction::PreflightNotAConflict, cx).is_none());

            // Adjusting goes back to the discussion with the conflict in the composer.
            forge.section = ForgeSection::Triage;
            assert!(matches!(
                forge.preflight_operation(&ForgeAction::PreflightAdjust, cx),
                Some(Operation::ResolvePreflight(_, _, PreflightAction::Adjust))
            ));
            assert_eq!(forge.section, ForgeSection::Incubation);
            let draft = forge.message.read(cx).value().to_owned();
            assert!(draft.contains("observatory/decisions/a-native.md"));
            assert!(draft.contains("Electron helper process"));

            // A dismissal releases the approval; an advisory finding never held it.
            forge.snapshot.preflight[0].resolution = PreflightResolution::Dismissed;
            assert!(forge.preflight_block(&f).is_none());
            forge.snapshot.preflight[0].resolution = PreflightResolution::None;
            forge.snapshot.preflight[0].blocking = 0;
            assert!(forge.preflight_block(&f).is_none());

            // A finding of an earlier revision blocks until the new one is triaged,
            // and its decisions cannot be applied to the new revision.
            forge.snapshot.features[0].revision = 2;
            forge.snapshot.preflight = vec![blocking_finding("feature", 1)];
            let f = forge.snapshot.features[0].clone();
            assert!(forge.preflight_block(&f).unwrap().contains("earlier revision"));
            assert!(forge.preflight_operation(&ForgeAction::PreflightBreakOnPurpose, cx).is_none());
        });
    }

    #[test]
    fn has_dependency_cycle_detects_direct_and_transitive_cycles() {
        use ikore_core::feature_forge::FeatureDependency;
        let edge = |feature_id: &str, prerequisite_id: &str| FeatureDependency {
            feature_id: feature_id.into(),
            prerequisite_id: prerequisite_id.into(),
            rationale: String::new(),
            origin: DependencyOrigin::Human,
        };
        assert!(!has_dependency_cycle(&[]));
        // Acyclic diamond: a -> b, a -> c, b -> d, c -> d
        assert!(!has_dependency_cycle(&[
            edge("a", "b"),
            edge("a", "c"),
            edge("b", "d"),
            edge("c", "d"),
        ]));
        // Self-cycle
        assert!(has_dependency_cycle(&[edge("a", "a")]));
        // Transitive cycle: a -> b -> c -> a
        assert!(has_dependency_cycle(&[
            edge("a", "b"),
            edge("b", "c"),
            edge("c", "a"),
        ]));
    }

    #[gpui::test]
    fn redesigned_forge_actions_update_filters_ratings_level_and_batch_selection(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            let mut bug = test_task("bug-1", "ready", None);
            bug.draft.kind = TaskKind::Bug;
            bug.draft.title = "Fix expired session".into();
            let mut tweak = test_task("tweak-1", "ready", None);
            tweak.draft.kind = TaskKind::Adjustment;
            tweak.draft.feature_id = Some("feature-1".into());
            let mut done = test_task("done-1", "done", None);
            done.draft.kind = TaskKind::Feature;
            done.draft.feature_id = Some("feature-1".into());

            model.forge.snapshot.tasks = vec![bug, tweak, done];
            model.forge.snapshot.current_wave_limit = 3;

            // Direct ICE ratings and level clamp cleanly
            model.forge_action(ForgeAction::SetRating(0, 9), cx);
            model.forge_action(ForgeAction::SetRating(1, 0), cx);
            model.forge_action(ForgeAction::SetRating(2, 4), cx);
            model.forge_action(ForgeAction::SetLevel(7), cx);
            assert_eq!(model.forge.impact, 5);
            assert_eq!(model.forge.confidence, 1);
            assert_eq!(model.forge.effort, 4);
            assert_eq!(model.forge.level, 3);

            // Section & focus toggles
            assert!(model.forge.collapsed_spec_sections.contains("sources"));
            model.forge_action(ForgeAction::ToggleSpecSection("overview"), cx);
            assert!(model.forge.collapsed_spec_sections.contains("overview"));
            model.forge_action(ForgeAction::ToggleSpecSection("overview"), cx);
            assert!(!model.forge.collapsed_spec_sections.contains("overview"));

            assert!(!model.forge.dependencies_focus_mode);
            model.forge_action(ForgeAction::ToggleDependencyFocusMode, cx);
            assert!(model.forge.dependencies_focus_mode);

            // Wave limit stepper
            model.forge_action(ForgeAction::AdjustWaveLimit(1), cx);
            assert_eq!(model.forge.wave_limit.read(cx).value(), "4");
            model.forge_action(ForgeAction::AdjustWaveLimit(-10), cx);
            assert_eq!(model.forge.wave_limit.read(cx).value(), "1");

            // Backlog filters + SelectAllReadyTasks respects active filters and creates path hints
            model.forge_action(
                ForgeAction::SetBacklogKindFilter(BacklogKindFilter::Bug),
                cx,
            );
            model.forge_action(
                ForgeAction::SetBacklogStateFilter(BacklogStateFilter::Ready),
                cx,
            );
            model.forge_action(ForgeAction::SelectAllReadyTasks, cx);
            assert_eq!(model.forge.selected_tasks.len(), 1);
            assert!(model.forge.selected_tasks.contains("bug-1"));
            assert!(model.forge.path_hint_inputs.contains_key("bug-1"));

            // SelectFeatureTasks populates path_hint_inputs for ready feature tasks only
            model.forge_action(ForgeAction::SelectFeatureTasks("feature-1".into()), cx);
            assert_eq!(model.forge.section, ForgeSection::Backlog);
            assert_eq!(model.forge.selected_tasks.len(), 1);
            assert!(model.forge.selected_tasks.contains("tweak-1"));
            assert!(model.forge.path_hint_inputs.contains_key("tweak-1"));

            // Backlog task details expand/collapse toggle
            model.forge_action(ForgeAction::ToggleBacklogTaskDetails("bug-1".into()), cx);
            assert!(model.forge.expanded_backlog_tasks.contains("bug-1"));
            model.forge_action(ForgeAction::ToggleBacklogTaskDetails("bug-1".into()), cx);
            assert!(!model.forge.expanded_backlog_tasks.contains("bug-1"));
        });
    }
}
