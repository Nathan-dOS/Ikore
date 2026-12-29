use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gpui::SharedString;
use ikore_core::AppCore;
use ikore_core::chat_service::{
    CancelChatTurnRequest, ChatCommandError, ChatConversation, ChatEventDetail, ChatEventEnvelope,
    ChatEventKind, ChatExecutionTargetRequest, ChatMessage, ChatToolCall, ChatTransportKind,
    ConversationMark, ConversationMarks, CreateChatConversationRequest,
    DeleteChatConversationRequest, ForkChatConversationRequest, GetChatConversationRequest,
    GetChatConversationResponse, GetChatTurnSnapshotRequest, GetChatTurnSnapshotResponse,
    ListChatConversationsRequest, MarkChatConversationRequest, SendChatMessageRequest,
    SendChatMessageResponse, UpdateChatConversationTargetRequest,
};
use ikore_core::llm::ProviderConnection;
use ikore_core::terminals::{
    CliAvailability, CliAvailabilityState, CliBackend, CliModelSelectionSource,
};

use crate::errors::UiCommandError;

fn terminal_error_for_chat(error: ikore_core::terminals::TerminalError) -> UiCommandError {
    UiCommandError::from_chat_parts("chat_cli", error.to_string())
}

pub(crate) type ChatFuture<T> =
    Pin<Box<dyn Future<Output = Result<T, UiCommandError>> + Send + 'static>>;

#[derive(Debug, Clone)]
pub(crate) struct ChatHydration {
    pub(crate) project_id: String,
    pub(crate) connections: Vec<ProviderConnection>,
    pub(crate) cli_availability: Vec<CliAvailability>,
    pub(crate) conversations: Vec<ChatConversation>,
    pub(crate) selected: Option<GetChatConversationResponse>,
    /// The project's last chosen Companion target, restored into the panel
    /// when no conversation is open.
    pub(crate) default_target: Option<ChatExecutionTargetRequest>,
}

pub(crate) trait ChatBackend: Send + Sync {
    fn hydrate(
        &self,
        project_id: String,
        restored_conversation_id: Option<String>,
    ) -> ChatFuture<ChatHydration>;
    fn load_conversation(&self, conversation_id: String)
    -> ChatFuture<GetChatConversationResponse>;
    fn create_conversation(
        &self,
        project_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<GetChatConversationResponse>;
    fn delete_conversation(&self, conversation_id: String) -> ChatFuture<bool>;
    fn send_message(
        &self,
        conversation_id: String,
        content: String,
        expected_target: Option<ChatExecutionTargetRequest>,
    ) -> ChatFuture<(SendChatMessageResponse, GetChatConversationResponse)>;
    fn cancel_turn(&self, execution_id: String) -> ChatFuture<bool>;
    fn turn_snapshot(&self, generation_id: String) -> ChatFuture<GetChatTurnSnapshotResponse>;
    /// Applies the panel's target to an open conversation (and remembers it).
    fn update_conversation_target(
        &self,
        conversation_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<GetChatConversationResponse>;
    /// Remembers the panel's target for the project when no conversation is open.
    fn save_default_target(
        &self,
        project_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<()>;
    /// A new conversation with the history up to `through_message_id` (PD11).
    fn fork_conversation(
        &self,
        _conversation_id: String,
        _through_message_id: String,
    ) -> ChatFuture<GetChatConversationResponse> {
        Box::pin(async { Err(UiCommandError::worker("Branching is not available here.")) })
    }
    /// The project's pinned and archived conversations.
    fn conversation_marks(&self, _project_id: String) -> ChatFuture<ConversationMarks> {
        Box::pin(async { Ok(ConversationMarks::default()) })
    }
    /// Pins, unpins, archives or restores a conversation; answers with the project's marks.
    fn mark_conversation(
        &self,
        _conversation_id: String,
        _mark: ConversationMark,
        _on: bool,
    ) -> ChatFuture<ConversationMarks> {
        Box::pin(async { Err(UiCommandError::worker("Marks are not available here.")) })
    }
}

pub(crate) struct CoreChatBackend {
    core: Arc<AppCore>,
}

impl CoreChatBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }
}

impl ChatBackend for CoreChatBackend {
    fn hydrate(
        &self,
        project_id: String,
        restored_conversation_id: Option<String>,
    ) -> ChatFuture<ChatHydration> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            let terminal_service = core.terminals();
            let terminal_project_id = project_id.clone();
            let cli_availability = terminal_service
                .snapshot(&terminal_project_id)
                .await
                .map_err(terminal_error_for_chat)?
                .discovery;
            runtime
                .spawn_blocking(move || {
                    let connections = core
                        .persistence()
                        .list_provider_connections()
                        .map_err(|error| {
                            UiCommandError::from_chat_parts("chat_persistence", error.to_string())
                        })?
                        .connections;
                    let chat = core.chat();
                    let conversations = chat
                        .list_conversations(ListChatConversationsRequest {
                            project_id: project_id.clone(),
                        })
                        .map_err(UiCommandError::from)?
                        .conversations;
                    let selected_id = restored_conversation_id
                        .filter(|id| {
                            conversations
                                .iter()
                                .any(|conversation| &conversation.id == id)
                        })
                        .or_else(|| {
                            conversations
                                .first()
                                .map(|conversation| conversation.id.clone())
                        });
                    let selected = selected_id
                        .map(|conversation_id| {
                            chat.get_conversation(GetChatConversationRequest { conversation_id })
                        })
                        .transpose()
                        .map_err(UiCommandError::from)?;
                    let default_target = chat.default_target(&project_id).ok().flatten();
                    Ok(ChatHydration {
                        project_id,
                        connections,
                        cli_availability,
                        conversations,
                        selected,
                        default_target,
                    })
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat hydration worker interrupted: {error}"))
                })?
        })
    }

    fn load_conversation(
        &self,
        conversation_id: String,
    ) -> ChatFuture<GetChatConversationResponse> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .get_conversation(GetChatConversationRequest { conversation_id })
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("worker de conversa interrompido: {error}"))
                })?
        })
    }

    fn create_conversation(
        &self,
        project_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<GetChatConversationResponse> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    let chat = core.chat();
                    let conversation = chat
                        .create_conversation(CreateChatConversationRequest { project_id, target })
                        .map_err(UiCommandError::from)?
                        .conversation;
                    chat.get_conversation(GetChatConversationRequest {
                        conversation_id: conversation.id,
                    })
                    .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat creation worker interrupted: {error}"))
                })?
        })
    }

    fn delete_conversation(&self, conversation_id: String) -> ChatFuture<bool> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .delete_conversation(DeleteChatConversationRequest { conversation_id })
                        .map(|response| response.deleted)
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat deletion worker interrupted: {error}"))
                })?
        })
    }

    fn send_message(
        &self,
        conversation_id: String,
        content: String,
        expected_target: Option<ChatExecutionTargetRequest>,
    ) -> ChatFuture<(SendChatMessageResponse, GetChatConversationResponse)> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    // A conversation reads its own project, which need not be the one open.
                    let open = core.workspace_root().ok();
                    let (root, current) = core
                        .persistence()
                        .companion_turn_place(&conversation_id, open.as_deref())
                        .map_err(|error| {
                            UiCommandError::from_chat_parts("chat_persistence", error.to_string())
                        })?;
                    let chat = core.chat();
                    let started = chat
                        .start_turn_in(
                            SendChatMessageRequest {
                                conversation_id: conversation_id.clone(),
                                content,
                                expected_target,
                            },
                            &root,
                            current.as_deref(),
                        )
                        .map_err(UiCommandError::from)?;
                    let snapshot = chat
                        .get_conversation(GetChatConversationRequest { conversation_id })
                        .map_err(UiCommandError::from)?;
                    Ok((started, snapshot))
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("worker de envio do Chat interrompido: {error}"))
                })?
        })
    }

    fn cancel_turn(&self, execution_id: String) -> ChatFuture<bool> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .cancel_turn(CancelChatTurnRequest { execution_id })
                        .map(|response| response.cancelled)
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!(
                        "worker de cancelamento do Chat interrompido: {error}"
                    ))
                })?
        })
    }

    fn turn_snapshot(&self, generation_id: String) -> ChatFuture<GetChatTurnSnapshotResponse> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .get_turn_snapshot(GetChatTurnSnapshotRequest { generation_id })
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat resync worker interrupted: {error}"))
                })?
        })
    }

    fn update_conversation_target(
        &self,
        conversation_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<GetChatConversationResponse> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .update_conversation_target(UpdateChatConversationTargetRequest {
                            conversation_id,
                            target,
                        })
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat target worker interrupted: {error}"))
                })?
        })
    }

    fn save_default_target(
        &self,
        project_id: String,
        target: ChatExecutionTargetRequest,
    ) -> ChatFuture<()> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.chat()
                        .save_default_target(&project_id, target)
                        .map_err(UiCommandError::from)
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat target worker interrupted: {error}"))
                })?
        })
    }

    fn fork_conversation(
        &self,
        conversation_id: String,
        through_message_id: String,
    ) -> ChatFuture<GetChatConversationResponse> {
        self.blocking("branch", move |core| {
            core.chat()
                .fork_conversation(ForkChatConversationRequest {
                    conversation_id,
                    through_message_id,
                })
                .map_err(UiCommandError::from)
        })
    }

    fn conversation_marks(&self, project_id: String) -> ChatFuture<ConversationMarks> {
        self.blocking("marks", move |core| {
            core.chat()
                .conversation_marks(&project_id)
                .map_err(UiCommandError::from)
        })
    }

    fn mark_conversation(
        &self,
        conversation_id: String,
        mark: ConversationMark,
        on: bool,
    ) -> ChatFuture<ConversationMarks> {
        self.blocking("marks", move |core| {
            core.chat()
                .mark_conversation(MarkChatConversationRequest {
                    conversation_id,
                    mark,
                    on,
                })
                .map_err(UiCommandError::from)
        })
    }
}

impl CoreChatBackend {
    /// Runs a short read or write of the Companion's store off the UI thread.
    fn blocking<T: Send + 'static>(
        &self,
        what: &'static str,
        work: impl FnOnce(Arc<AppCore>) -> Result<T, UiCommandError> + Send + 'static,
    ) -> ChatFuture<T> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || work(core))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("Chat {what} worker interrupted: {error}"))
                })?
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatSequenceClassification {
    Next,
    Stale,
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatEventOutcome {
    Ignored,
    Applied,
    Reconcile {
        generation_id: String,
        conversation_id: String,
    },
}

/// Messages of the open conversation rendered by default.
pub(crate) const CHAT_RENDER_WINDOW: usize = 40;

/// Models offered as recent when the developer picks a CLI model.
pub(crate) const RECENT_CLI_MODELS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ChatOperation {
    Create,
    Load,
    Send,
    Delete,
    Cancel,
    /// A target change made outside the panel, as the floating window does.
    Retarget,
}

/// One change to a conversation's target, made from that conversation's own composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatTargetEdit {
    RouteApi(String),
    RouteCli(CliBackend),
    Profile(Option<String>),
    Model(Option<String>, CliModelSelectionSource),
}

impl ChatTargetEdit {
    /// Reads a menu value: `route:api:<connection>`, `route:cli:<backend>`, `effort:<profile>`,
    /// `model:<id>` or `manual:<id>`. An empty profile or model id means the CLI default.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let (kind, rest) = value.split_once(':')?;
        match kind {
            "route" => match rest.split_once(':')? {
                ("api", connection_id) if !connection_id.is_empty() => {
                    Some(Self::RouteApi(connection_id.into()))
                }
                ("cli", backend) => CliBackend::parse(backend).map(Self::RouteCli),
                _ => None,
            },
            "effort" => Some(Self::Profile((!rest.is_empty()).then(|| rest.into()))),
            "model" if rest.is_empty() => Some(Self::Model(None, CliModelSelectionSource::Default)),
            "model" => Some(Self::Model(
                Some(rest.into()),
                CliModelSelectionSource::Catalog,
            )),
            "manual" if !rest.is_empty() => Some(Self::Model(
                Some(rest.into()),
                CliModelSelectionSource::Manual,
            )),
            _ => None,
        }
    }

    /// The target this change turns `current` into. `None` when it does not apply: effort and
    /// model belong to a CLI target.
    pub(crate) fn apply_to(
        &self,
        current: &ChatExecutionTargetRequest,
    ) -> Option<ChatExecutionTargetRequest> {
        match (self, current) {
            (Self::RouteApi(connection_id), _) => Some(ChatExecutionTargetRequest::Api {
                connection_id: connection_id.clone(),
            }),
            (Self::RouteCli(backend), ChatExecutionTargetRequest::Cli { backend: same, .. })
                if backend == same =>
            {
                Some(current.clone())
            }
            // A different backend starts from its own default model.
            (Self::RouteCli(backend), _) => Some(ChatExecutionTargetRequest::Cli {
                backend: *backend,
                model: None,
                model_profile: None,
            }),
            (Self::Profile(profile), ChatExecutionTargetRequest::Cli { backend, model, .. }) => {
                Some(ChatExecutionTargetRequest::Cli {
                    backend: *backend,
                    model: model.clone(),
                    model_profile: profile.clone(),
                })
            }
            (Self::Model(model, _), ChatExecutionTargetRequest::Cli { backend, .. }) => {
                Some(ChatExecutionTargetRequest::Cli {
                    backend: *backend,
                    model: model.clone(),
                    model_profile: None,
                })
            }
            (Self::Profile(_) | Self::Model(..), ChatExecutionTargetRequest::Api { .. }) => None,
        }
    }
}

#[derive(Debug, Default)]
struct ConversationState {
    operations: HashMap<ChatOperation, u64>,
    error: Option<UiCommandError>,
}

#[derive(Debug, Default)]
pub struct ChatModel {
    pub(crate) tool_activity_open: bool,
    /// The conversation whose full history the developer asked to see; every other
    /// conversation renders only its last `CHAT_RENDER_WINDOW` messages.
    pub(crate) history_expanded: Option<SharedString>,
    pub(crate) project_id: Option<SharedString>,
    pub(crate) connections: Vec<ProviderConnection>,
    pub(crate) cli_availability: Vec<CliAvailability>,
    pub(crate) conversations: Vec<ChatConversation>,
    pub active_conversation: Option<SharedString>,
    pub(crate) messages_by_conversation: HashMap<String, Vec<ChatMessage>>,
    pub(crate) tool_calls_by_conversation: HashMap<String, Vec<ChatToolCall>>,
    pub(crate) selected_connection_id: Option<SharedString>,
    pub(crate) selected_transport: ChatTransportKind,
    pub(crate) selected_cli_backend: CliBackend,
    pub(crate) selected_cli_model: Option<String>,
    pub(crate) selected_cli_model_profile: Option<String>,
    pub(crate) selected_cli_model_source: CliModelSelectionSource,
    pub(crate) target_change_pending: bool,
    pub(crate) target_change_generation: u64,
    /// A target was chosen while the open conversation was replying. It stays
    /// in the panel and is applied when that reply ends.
    pub(crate) target_change_deferred: bool,
    /// The same wait for every other conversation, whose target the panel
    /// does not hold: the floating window changes them in place.
    pub(crate) deferred_targets: HashMap<String, ChatExecutionTargetRequest>,
    pub streaming: bool,
    pub(crate) loading: bool,
    pub(crate) busy: bool,
    pub(crate) error: Option<UiCommandError>,
    pub(crate) pending_delete_conversation_id: Option<SharedString>,
    acknowledged_disclosures: HashSet<String>,
    last_sequences: HashMap<String, u64>,
    hydration_generation: u64,
    hydration_conversation_ids: HashSet<String>,
    conversation_states: HashMap<String, ConversationState>,
    operation_generation: u64,
    project_loading: bool,
    project_error: Option<UiCommandError>,
    creating: bool,
    /// The project's pinned and archived conversations (PD11).
    pub(crate) marks: ConversationMarks,
    /// Messages written while their conversation was replying. They leave in order, one per
    /// turn, when it is free again. In memory only: a restart drops them.
    queues: HashMap<String, Vec<String>>,
    /// Conversations of other projects the Companion shows, in the tab or floating (4E).
    pub(crate) elsewhere: HashMap<String, ChatConversation>,
    /// Conversations kept loaded through a project switch, because the Companion shows them.
    pub(crate) kept: HashSet<String>,
}

/// Messages a conversation keeps waiting while it replies.
pub(crate) const MAX_QUEUED_MESSAGES: usize = 8;

impl ChatModel {
    pub(crate) fn classify_sequence(
        previous_sequence: u64,
        next_sequence: u64,
    ) -> ChatSequenceClassification {
        if next_sequence <= previous_sequence {
            ChatSequenceClassification::Stale
        } else if next_sequence > previous_sequence.saturating_add(1) {
            ChatSequenceClassification::Gap
        } else {
            ChatSequenceClassification::Next
        }
    }

    pub(crate) fn begin_hydration(
        &mut self,
        project_id: String,
        restored_conversation_id: Option<String>,
    ) -> u64 {
        self.hydration_generation = self.hydration_generation.saturating_add(1);
        if self.project_id.as_ref().map(AsRef::as_ref) != Some(project_id.as_str()) {
            self.project_id = Some(project_id.into());
            self.connections.clear();
            self.cli_availability.clear();
            // What the Companion shows stays readable while its project is closed.
            let kept = self.kept.clone();
            for conversation in self.conversations.drain(..) {
                if kept.contains(&conversation.id) {
                    self.elsewhere.insert(conversation.id.clone(), conversation);
                }
            }
            self.messages_by_conversation
                .retain(|id, _| kept.contains(id));
            self.tool_calls_by_conversation
                .retain(|id, _| kept.contains(id));
            self.conversation_states.retain(|id, _| kept.contains(id));
            // The task that would finish a change of target goes with the project.
            for state in self.conversation_states.values_mut() {
                state.operations.remove(&ChatOperation::Retarget);
            }
            self.acknowledged_disclosures.retain(|id| kept.contains(id));
            let sequences = self
                .messages_by_conversation
                .values()
                .flatten()
                .filter_map(|message| message.generation_id.clone())
                .collect::<HashSet<_>>();
            self.last_sequences.retain(|id, _| sequences.contains(id));
            self.active_conversation = restored_conversation_id.map(Into::into);
            self.selected_connection_id = None;
            self.selected_transport = ChatTransportKind::Api;
            self.selected_cli_backend = CliBackend::Codex;
            self.selected_cli_model = None;
            self.selected_cli_model_profile = None;
            self.selected_cli_model_source = CliModelSelectionSource::Default;
            self.target_change_pending = false;
            self.target_change_deferred = false;
            self.deferred_targets.clear();
            self.target_change_generation = self.target_change_generation.saturating_add(1);
            self.pending_delete_conversation_id = None;
            self.creating = false;
            self.marks = ConversationMarks::default();
            self.queues.retain(|id, _| kept.contains(id));
        }
        self.project_loading = true;
        self.project_error = None;
        self.hydration_conversation_ids = self
            .conversations
            .iter()
            .map(|conversation| conversation.id.clone())
            .collect();
        self.recompute_streaming();
        self.hydration_generation
    }

    pub(crate) fn apply_hydration(&mut self, generation: u64, hydration: ChatHydration) -> bool {
        if generation != self.hydration_generation
            || self.project_id.as_ref().map(AsRef::as_ref) != Some(hydration.project_id.as_str())
        {
            return false;
        }
        // The refresh below rewrites the panel. A choice that waits for the
        // open conversation's reply is put back afterwards.
        let waiting = self
            .target_change_deferred
            .then(|| self.active_conversation.clone().zip(self.panel_target()))
            .flatten();
        self.target_change_deferred = false;
        self.connections = hydration.connections;
        self.cli_availability = hydration.cli_availability;
        let mut conversations = hydration.conversations;
        for existing in &self.conversations {
            if !conversations
                .iter()
                .any(|conversation| conversation.id == existing.id)
                && (!self.hydration_conversation_ids.contains(&existing.id)
                    || self.is_busy(&existing.id))
            {
                conversations.push(existing.clone());
            }
        }
        self.conversations = conversations;
        self.elsewhere
            .retain(|id, _| !self.conversations.iter().any(|c| &c.id == id));
        let selected_connection_id = self
            .eligible_connections()
            .next()
            .map(|connection| SharedString::from(connection.id.clone()));
        self.selected_connection_id = selected_connection_id;
        if !self.active_conversation.as_ref().is_some_and(|active| {
            self.conversations
                .iter()
                .any(|conversation| conversation.id == active.as_ref())
        }) {
            self.active_conversation = hydration
                .selected
                .as_ref()
                .map(|snapshot| SharedString::from(snapshot.conversation.id.clone()));
        }
        if let Some(target) = &hydration.default_target {
            self.apply_target_to_panel(target);
        }
        if let Some(snapshot) = hydration.selected {
            self.store_conversation_snapshot(snapshot);
        }
        self.sync_panel_with_active_conversation();
        if let Some((conversation_id, target)) = waiting
            && self.active_conversation.as_ref() == Some(&conversation_id)
        {
            self.apply_target_to_panel(&target);
            self.target_change_deferred = true;
        }
        self.deferred_targets.retain(|conversation_id, _| {
            self.conversations
                .iter()
                .any(|conversation| &conversation.id == conversation_id)
        });
        self.project_loading = false;
        self.project_error = None;
        self.recompute_streaming();
        true
    }

    pub(crate) fn fail_hydration(&mut self, generation: u64, error: UiCommandError) -> bool {
        if generation != self.hydration_generation {
            return false;
        }
        self.project_loading = false;
        self.project_error = Some(error);
        self.recompute_streaming();
        true
    }

    pub(crate) fn finish_hydration_without_backend(&mut self) {
        self.project_loading = false;
        self.recompute_streaming();
    }

    pub(crate) fn eligible_connections(&self) -> impl Iterator<Item = &ProviderConnection> {
        self.connections
            .iter()
            .filter(|connection| connection.chat_eligible)
    }

    pub(crate) fn selected_cli_availability(&self) -> Option<&CliAvailability> {
        self.cli_availability
            .iter()
            .find(|item| item.backend == self.selected_cli_backend)
    }

    pub(crate) fn new_conversation_target_available(&self) -> bool {
        match self.selected_transport {
            ChatTransportKind::Api => self.selected_connection_id.is_some(),
            ChatTransportKind::Cli => self.selected_cli_availability().is_some_and(|item| {
                item.state == CliAvailabilityState::Available
                    && self.selected_cli_backend != CliBackend::Custom
            }),
        }
    }

    /// The conversation by id, of the open project or one the Companion shows.
    pub(crate) fn record(&self, conversation_id: &str) -> Option<&ChatConversation> {
        self.conversations
            .iter()
            .find(|conversation| conversation.id == conversation_id)
            .or_else(|| self.elsewhere.get(conversation_id))
    }

    pub(crate) fn active_conversation_record(&self) -> Option<&ChatConversation> {
        self.record(self.active_conversation.as_ref()?)
    }

    pub(crate) fn conversation_target(
        &self,
        conversation_id: &str,
    ) -> Option<ChatExecutionTargetRequest> {
        let conversation = self.record(conversation_id)?;
        match conversation.transport {
            ChatTransportKind::Api => Some(ChatExecutionTargetRequest::Api {
                connection_id: conversation.connection_id.clone()?,
            }),
            ChatTransportKind::Cli => Some(ChatExecutionTargetRequest::Cli {
                backend: conversation.cli_backend?,
                model: (conversation.model_id != "default").then(|| conversation.model_id.clone()),
                model_profile: conversation.model_profile.clone(),
            }),
        }
    }

    fn is_active(&self, conversation_id: &str) -> bool {
        self.active_conversation.as_ref().map(AsRef::as_ref) == Some(conversation_id)
    }

    /// A target chosen for this conversation waits for its reply to end.
    pub(crate) fn target_deferred_for(&self, conversation_id: &str) -> bool {
        if self.is_active(conversation_id) {
            self.target_change_deferred
        } else {
            self.deferred_targets.contains_key(conversation_id)
        }
    }

    /// The target the composer of this conversation shows: the choice that
    /// waits for the running reply, or else the stored one.
    pub(crate) fn shown_target(&self, conversation_id: &str) -> Option<ChatExecutionTargetRequest> {
        if self.is_active(conversation_id) {
            if self.target_change_deferred {
                return self.panel_target();
            }
        } else if let Some(target) = self.deferred_targets.get(conversation_id) {
            return Some(target.clone());
        }
        self.conversation_target(conversation_id)
    }

    /// A target change made outside the panel is in flight for this conversation.
    pub(crate) fn is_retargeting(&self, conversation_id: &str) -> bool {
        self.conversation_states
            .get(conversation_id)
            .is_some_and(|state| state.operations.contains_key(&ChatOperation::Retarget))
    }

    /// The CLI models this project's conversations last used on `backend`,
    /// newest first. It reads what is already loaded; nothing is stored for it.
    pub(crate) fn recent_cli_models(&self, backend: CliBackend) -> Vec<String> {
        let mut used: Vec<&ChatConversation> = self
            .conversations
            .iter()
            .filter(|conversation| {
                conversation.transport == ChatTransportKind::Cli
                    && conversation.cli_backend == Some(backend)
                    && conversation.model_id != "default"
            })
            .collect();
        // RFC 3339 timestamps in UTC sort as text. The sort is stable, so ties keep list order.
        used.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        let mut recent: Vec<String> = Vec::new();
        for conversation in used {
            if !recent.contains(&conversation.model_id) {
                recent.push(conversation.model_id.clone());
                if recent.len() == RECENT_CLI_MODELS {
                    break;
                }
            }
        }
        recent
    }

    pub(crate) fn composer_available_for(&self, conversation_id: &str) -> bool {
        self.project_id.is_some()
            && self
                .record(conversation_id)
                .is_some_and(|conversation| conversation.connection_available)
            && !(self.active_conversation.as_ref().map(AsRef::as_ref) == Some(conversation_id)
                && self.target_change_pending)
    }

    pub(crate) fn streaming_count(&self) -> usize {
        self.conversations
            .iter()
            .filter(|conversation| self.is_streaming(&conversation.id))
            .count()
    }

    /// The tail of the active conversation that is rendered, and how many earlier messages it
    /// hides. Every frame re-parses each rendered message (markdown, diffs), and streaming
    /// notifies on every token batch, so a long conversation renders a bounded window.
    pub(crate) fn rendered_messages(&self) -> (&[ChatMessage], usize) {
        self.active_conversation
            .as_ref()
            .map(AsRef::as_ref)
            .map(|id| self.rendered_messages_for(id))
            .unwrap_or_default()
    }

    pub(crate) fn rendered_messages_for(&self, conversation_id: &str) -> (&[ChatMessage], usize) {
        let messages = self.messages_for(conversation_id);
        let expanded = self.history_expanded.as_ref().map(AsRef::as_ref) == Some(conversation_id);
        let hidden = if expanded {
            0
        } else {
            messages.len().saturating_sub(CHAT_RENDER_WINDOW)
        };
        (&messages[hidden..], hidden)
    }

    pub(crate) fn active_messages(&self) -> &[ChatMessage] {
        self.active_conversation
            .as_ref()
            .map(|id| self.messages_for(id))
            .unwrap_or_default()
    }

    pub(crate) fn messages_for(&self, conversation_id: &str) -> &[ChatMessage] {
        self.messages_by_conversation
            .get(conversation_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn is_streaming(&self, conversation_id: &str) -> bool {
        self.messages_for(conversation_id).iter().any(|message| {
            message.role == "assistant"
                && matches!(message.status.as_str(), "pending" | "streaming")
        })
    }

    pub(crate) fn is_loading(&self, conversation_id: &str) -> bool {
        self.conversation_states
            .get(conversation_id)
            .is_some_and(|state| state.operations.contains_key(&ChatOperation::Load))
    }

    pub(crate) fn is_busy(&self, conversation_id: &str) -> bool {
        self.conversation_states
            .get(conversation_id)
            .is_some_and(|state| {
                state
                    .operations
                    .keys()
                    .any(|operation| *operation != ChatOperation::Load)
            })
    }

    pub(crate) fn error_for(&self, conversation_id: &str) -> Option<&UiCommandError> {
        self.conversation_states
            .get(conversation_id)
            .and_then(|state| state.error.as_ref())
    }

    pub(crate) fn begin_operation(
        &mut self,
        conversation_id: &str,
        operation: ChatOperation,
    ) -> Option<u64> {
        let state = self
            .conversation_states
            .entry(conversation_id.into())
            .or_default();
        // A send, a delete and a target change exclude each other: a message
        // never leaves for a target that is changing under it.
        let exclusive = |operation: &ChatOperation| {
            matches!(
                operation,
                ChatOperation::Send | ChatOperation::Delete | ChatOperation::Retarget
            )
        };
        if state.operations.contains_key(&operation)
            || (exclusive(&operation) && state.operations.keys().any(exclusive))
        {
            return None;
        }
        self.operation_generation = self.operation_generation.saturating_add(1);
        let generation = self.operation_generation;
        state.operations.insert(operation, generation);
        state.error = None;
        self.recompute_streaming();
        Some(generation)
    }

    /// Whether work started under `project_id` still has where to land: that project is open,
    /// or the Companion keeps the conversation through the switch.
    fn still_holds(&self, project_id: &str, conversation_id: &str) -> bool {
        self.project_id.as_ref().map(AsRef::as_ref) == Some(project_id)
            || self.kept.contains(conversation_id)
    }

    /// Whether a message of the conversation is still leaving.
    #[cfg(test)]
    pub(crate) fn send_in_flight(&self, conversation_id: &str) -> bool {
        self.conversation_states
            .get(conversation_id)
            .is_some_and(|state| state.operations.contains_key(&ChatOperation::Send))
    }

    pub(crate) fn finish_operation(
        &mut self,
        project_id: &str,
        conversation_id: &str,
        operation: ChatOperation,
        generation: u64,
    ) -> bool {
        if !self.still_holds(project_id, conversation_id) {
            return false;
        }
        let Some(state) = self.conversation_states.get_mut(conversation_id) else {
            return false;
        };
        if state.operations.get(&operation) != Some(&generation) {
            return false;
        }
        state.operations.remove(&operation);
        self.recompute_streaming();
        true
    }

    pub(crate) fn set_conversation_error(&mut self, conversation_id: &str, error: UiCommandError) {
        self.conversation_states
            .entry(conversation_id.into())
            .or_default()
            .error = Some(error);
        self.recompute_streaming();
    }

    pub(crate) fn disclosure_accepted_for(&self, conversation_id: &str) -> bool {
        !self.messages_for(conversation_id).is_empty()
            || self.acknowledged_disclosures.contains(conversation_id)
    }

    pub(crate) fn acknowledge_disclosure_for(&mut self, conversation_id: &str) {
        self.acknowledged_disclosures.insert(conversation_id.into());
    }

    pub(crate) fn execution_id_for(&self, conversation_id: &str) -> Option<String> {
        self.messages_for(conversation_id)
            .iter()
            .rev()
            .find(|message| {
                message.role == "assistant"
                    && matches!(message.status.as_str(), "pending" | "streaming")
            })
            .and_then(|message| message.execution_id.clone())
    }

    pub(crate) fn select_conversation_locally(&mut self, conversation_id: &str) -> bool {
        if self.record(conversation_id).is_none() {
            return false;
        }
        // A choice that waits for a reply follows its conversation: it leaves
        // the panel with the conversation that is closing and returns to it
        // with the one that opens.
        if self.target_change_deferred
            && let Some(leaving) = self.active_conversation.as_ref().map(ToString::to_string)
            && let Some(target) = self.panel_target()
        {
            self.deferred_targets.insert(leaving, target);
        }
        self.active_conversation = Some(conversation_id.to_string().into());
        self.target_change_generation = self.target_change_generation.saturating_add(1);
        self.target_change_pending = false;
        self.target_change_deferred = false;
        if let Some(target) = self.deferred_targets.remove(conversation_id) {
            self.sync_panel_with_active_conversation();
            self.apply_target_to_panel(&target);
            self.target_change_deferred = true;
        }
        self.pending_delete_conversation_id = None;
        self.recompute_streaming();
        true
    }

    pub(crate) fn apply_selected_conversation(
        &mut self,
        project_id: &str,
        conversation_id: &str,
        snapshot: GetChatConversationResponse,
    ) -> bool {
        if !self.still_holds(project_id, conversation_id)
            || snapshot.conversation.id != conversation_id
            || (snapshot.conversation.project_id != project_id
                && !self.kept.contains(conversation_id))
        {
            return false;
        }
        self.store_conversation_snapshot(snapshot);
        self.sync_panel_with_active_conversation();
        self.recompute_streaming();
        true
    }

    /// The panel's current selection as a target, when it names one.
    pub(crate) fn panel_target(&self) -> Option<ChatExecutionTargetRequest> {
        match self.selected_transport {
            ChatTransportKind::Api => self.selected_connection_id.as_ref().map(|connection_id| {
                ChatExecutionTargetRequest::Api {
                    connection_id: connection_id.to_string(),
                }
            }),
            ChatTransportKind::Cli => Some(ChatExecutionTargetRequest::Cli {
                backend: self.selected_cli_backend,
                model: self.selected_cli_model.clone(),
                model_profile: self.selected_cli_model_profile.clone(),
            }),
        }
    }

    pub(crate) fn apply_target_to_panel(&mut self, target: &ChatExecutionTargetRequest) {
        match target {
            ChatExecutionTargetRequest::Api { connection_id } => {
                self.selected_transport = ChatTransportKind::Api;
                if self
                    .eligible_connections()
                    .any(|connection| &connection.id == connection_id)
                {
                    self.selected_connection_id = Some(connection_id.clone().into());
                }
            }
            ChatExecutionTargetRequest::Cli {
                backend,
                model,
                model_profile,
            } => {
                self.selected_transport = ChatTransportKind::Cli;
                self.selected_cli_backend = *backend;
                self.selected_cli_model = model.clone();
                self.selected_cli_model_profile = model_profile.clone();
                self.selected_cli_model_source = if model.is_some() {
                    CliModelSelectionSource::Catalog
                } else {
                    CliModelSelectionSource::Default
                };
            }
        }
    }

    /// The panel always shows the open conversation's real target: before,
    /// it reset to API/Codex on every visit while the conversation kept
    /// sending to its own stored backend (`ToDoListWebView`, 2026-09-22).
    /// A choice that waits for the running reply stays in the panel.
    pub(crate) fn sync_panel_with_active_conversation(&mut self) {
        if self.target_change_deferred {
            return;
        }
        let Some(conversation) = self.active_conversation_record().cloned() else {
            return;
        };
        match conversation.transport {
            ChatTransportKind::Api => {
                self.selected_transport = ChatTransportKind::Api;
                if let Some(connection_id) = conversation.connection_id {
                    self.selected_connection_id = Some(connection_id.into());
                }
            }
            ChatTransportKind::Cli => {
                let Some(backend) = conversation.cli_backend else {
                    return;
                };
                self.selected_transport = ChatTransportKind::Cli;
                self.selected_cli_backend = backend;
                self.selected_cli_model =
                    (conversation.model_id != "default").then_some(conversation.model_id);
                self.selected_cli_model_profile = conversation.model_profile;
                self.selected_cli_model_source = conversation.model_source;
            }
        }
    }

    /// Stores a retargeted conversation; the panel already shows its target.
    pub(crate) fn apply_retargeted(&mut self, snapshot: GetChatConversationResponse) {
        let conversation_id = snapshot.conversation.id.clone();
        self.store_conversation_snapshot(snapshot);
        self.sync_panel_with_active_conversation();
        self.conversation_states
            .entry(conversation_id)
            .or_default()
            .error = None;
        self.recompute_streaming();
    }

    pub(crate) fn begin_busy(&mut self) -> bool {
        if self.creating {
            return false;
        }
        self.creating = true;
        self.project_error = None;
        self.recompute_streaming();
        true
    }

    pub(crate) fn finish_busy(&mut self) {
        self.creating = false;
        self.recompute_streaming();
    }

    /// The conversation is replying or has a request in flight: a message waits in its queue.
    pub(crate) fn replying(&self, conversation_id: &str) -> bool {
        self.is_streaming(conversation_id) || self.is_busy(conversation_id)
    }

    pub(crate) fn queued(&self, conversation_id: &str) -> &[String] {
        self.queues
            .get(conversation_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Adds a message to the end of the queue. `false` when the queue is full.
    pub(crate) fn enqueue(&mut self, conversation_id: &str, content: String) -> bool {
        let queue = self.queues.entry(conversation_id.into()).or_default();
        if queue.len() >= MAX_QUEUED_MESSAGES {
            return false;
        }
        queue.push(content);
        true
    }

    /// Moves a queued message one place towards the front.
    pub(crate) fn move_queued_up(&mut self, conversation_id: &str, index: usize) {
        if let Some(queue) = self.queues.get_mut(conversation_id)
            && index > 0
            && index < queue.len()
        {
            queue.swap(index, index - 1);
        }
    }

    pub(crate) fn remove_queued(&mut self, conversation_id: &str, index: usize) -> Option<String> {
        let queue = self.queues.get_mut(conversation_id)?;
        let removed = (index < queue.len()).then(|| queue.remove(index));
        if queue.is_empty() {
            self.queues.remove(conversation_id);
        }
        removed
    }

    /// The conversations whose next queued message can leave now. A conversation with an error
    /// waits for the developer: the next message would most likely fail the same way.
    pub(crate) fn queues_ready(&self) -> Vec<String> {
        let mut ready: Vec<String> = self
            .queues
            .iter()
            .filter(|(id, queue)| {
                !queue.is_empty()
                    && !self.replying(id)
                    && self.composer_available_for(id)
                    && self.disclosure_accepted_for(id)
                    && !self.target_deferred_for(id)
                    && self.error_for(id).is_none()
            })
            .map(|(id, _)| id.clone())
            .collect();
        ready.sort();
        ready
    }

    pub(crate) fn apply_created(&mut self, snapshot: GetChatConversationResponse) {
        self.conversations
            .retain(|conversation| conversation.id != snapshot.conversation.id);
        self.conversations.insert(0, snapshot.conversation.clone());
        self.active_conversation = Some(snapshot.conversation.id.clone().into());
        self.store_conversation_snapshot(snapshot);
        self.pending_delete_conversation_id = None;
        self.error = None;
        self.recompute_streaming();
    }

    pub(crate) fn apply_deleted(&mut self, conversation_id: &str) -> Option<String> {
        self.conversations
            .retain(|conversation| conversation.id != conversation_id);
        self.elsewhere.remove(conversation_id);
        self.kept.remove(conversation_id);
        self.messages_by_conversation.remove(conversation_id);
        self.tool_calls_by_conversation.remove(conversation_id);
        self.conversation_states.remove(conversation_id);
        self.acknowledged_disclosures.remove(conversation_id);
        self.deferred_targets.remove(conversation_id);
        self.queues.remove(conversation_id);
        self.marks.pinned.retain(|id| id != conversation_id);
        self.marks.archived.retain(|id| id != conversation_id);
        self.pending_delete_conversation_id = None;
        if self.active_conversation.as_ref().map(AsRef::as_ref) == Some(conversation_id) {
            // The choice that waited for this conversation's reply goes with it.
            self.target_change_deferred = false;
            self.active_conversation = self
                .conversations
                .first()
                .map(|conversation| SharedString::from(conversation.id.clone()));
        }
        self.recompute_streaming();
        self.active_conversation.as_ref().map(ToString::to_string)
    }

    pub(crate) fn store_conversation_snapshot(&mut self, snapshot: GetChatConversationResponse) {
        let here = self.project_id.as_ref().map(AsRef::as_ref)
            == Some(snapshot.conversation.project_id.as_str());
        let conversation_id = snapshot.conversation.id.clone();
        if !here && !self.kept.contains(&conversation_id) {
            return;
        }
        if !here {
            self.elsewhere
                .insert(conversation_id.clone(), snapshot.conversation);
        } else if let Some(existing) = self
            .conversations
            .iter_mut()
            .find(|conversation| conversation.id == conversation_id)
        {
            *existing = snapshot.conversation;
        } else {
            self.conversations.insert(0, snapshot.conversation);
        }
        let mut messages = snapshot.messages;
        // A load or send acknowledgement may race token events or another load. Never
        // discard a newer generation, message or sequence already observed in the UI.
        let mut keep_existing_tools = false;
        if let Some(existing) = self.messages_by_conversation.get(&conversation_id) {
            for current in existing {
                match messages.iter_mut().find(|message| message.id == current.id) {
                    Some(message)
                        if message.last_sequence < current.last_sequence
                            || (message.last_sequence == current.last_sequence
                                && matches!(message.status.as_str(), "pending" | "streaming")
                                && !matches!(current.status.as_str(), "pending" | "streaming")) =>
                    {
                        *message = current.clone();
                        keep_existing_tools = true;
                    }
                    Some(_) => {}
                    None => {
                        messages.push(current.clone());
                        keep_existing_tools = true;
                    }
                }
            }
        }
        messages.sort_by_key(|message| message.ordinal);
        for message in &messages {
            if let Some(generation_id) = &message.generation_id {
                self.last_sequences
                    .entry(generation_id.clone())
                    .and_modify(|sequence| *sequence = (*sequence).max(message.last_sequence))
                    .or_insert(message.last_sequence);
            }
        }
        self.messages_by_conversation
            .insert(conversation_id.clone(), messages);
        if !keep_existing_tools
            || !self
                .tool_calls_by_conversation
                .contains_key(&conversation_id)
        {
            self.tool_calls_by_conversation
                .insert(conversation_id, snapshot.tool_calls);
        }
        self.recompute_streaming();
    }

    pub(crate) fn apply_started_snapshot(
        &mut self,
        conversation_id: &str,
        generation_id: &str,
        snapshot: GetChatConversationResponse,
    ) -> bool {
        if snapshot.conversation.id != conversation_id
            || (self.project_id.as_ref().map(AsRef::as_ref)
                != Some(snapshot.conversation.project_id.as_str())
                && !self.kept.contains(conversation_id))
            || !snapshot
                .messages
                .iter()
                .any(|message| message.generation_id.as_deref() == Some(generation_id))
        {
            return false;
        }
        self.last_sequences
            .entry(generation_id.to_string())
            .or_insert(0);
        self.store_conversation_snapshot(snapshot);
        true
    }

    pub(crate) fn consume_event(&mut self, envelope: ChatEventEnvelope) -> ChatEventOutcome {
        if !self
            .conversations
            .iter()
            .any(|conversation| conversation.id == envelope.conversation_id)
            && !self
                .messages_by_conversation
                .contains_key(&envelope.conversation_id)
        {
            return ChatEventOutcome::Ignored;
        }
        let previous = self
            .last_sequences
            .get(&envelope.generation_id)
            .copied()
            .unwrap_or_default();
        match Self::classify_sequence(previous, envelope.sequence) {
            ChatSequenceClassification::Stale => return ChatEventOutcome::Ignored,
            ChatSequenceClassification::Gap => {
                return ChatEventOutcome::Reconcile {
                    generation_id: envelope.generation_id,
                    conversation_id: envelope.conversation_id,
                };
            }
            ChatSequenceClassification::Next => {}
        }
        self.last_sequences
            .insert(envelope.generation_id.clone(), envelope.sequence);

        let message = self
            .messages_by_conversation
            .get_mut(&envelope.conversation_id)
            .and_then(|messages| {
                messages.iter_mut().find(|message| {
                    message.id == envelope.assistant_message_id
                        && message.generation_id.as_deref() == Some(envelope.generation_id.as_str())
                })
            });
        let requires_snapshot = match (&envelope.kind, &envelope.detail, message) {
            (ChatEventKind::TokenDelta, ChatEventDetail::TokenDelta { delta }, Some(message)) => {
                message.content.push_str(delta);
                message.status = "streaming".into();
                message.last_sequence = envelope.sequence;
                false
            }
            (ChatEventKind::ContentReset, ChatEventDetail::ContentReset { .. }, Some(message)) => {
                message.content.clear();
                message.status = "streaming".into();
                message.last_sequence = envelope.sequence;
                false
            }
            (ChatEventKind::TurnStarted, _, Some(message)) => {
                message.status = "streaming".into();
                message.last_sequence = envelope.sequence;
                false
            }
            _ => true,
        };
        self.recompute_streaming();
        if requires_snapshot {
            ChatEventOutcome::Reconcile {
                generation_id: envelope.generation_id,
                conversation_id: envelope.conversation_id,
            }
        } else {
            ChatEventOutcome::Applied
        }
    }

    pub(crate) fn apply_turn_snapshot(
        &mut self,
        project_id: &str,
        generation_id: &str,
        conversation_id: &str,
        snapshot: GetChatTurnSnapshotResponse,
    ) -> bool {
        if !self.still_holds(project_id, conversation_id)
            || snapshot.message.conversation_id != conversation_id
            || snapshot.message.generation_id.as_deref() != Some(generation_id)
        {
            return false;
        }
        let previous = self
            .last_sequences
            .get(generation_id)
            .copied()
            .unwrap_or_default();
        if snapshot.message.last_sequence < previous {
            return false;
        }
        let messages = self
            .messages_by_conversation
            .entry(conversation_id.to_string())
            .or_default();
        messages.retain(|message| message.id != snapshot.message.id);
        messages.push(snapshot.message);
        messages.sort_by_key(|message| message.ordinal);
        self.tool_calls_by_conversation
            .insert(conversation_id.to_string(), snapshot.tool_calls);
        self.last_sequences.insert(
            generation_id.to_string(),
            messages
                .iter()
                .find(|message| message.generation_id.as_deref() == Some(generation_id))
                .map(|message| message.last_sequence)
                .unwrap_or(previous),
        );
        self.conversation_states
            .entry(conversation_id.into())
            .or_default()
            .error = None;
        self.recompute_streaming();
        true
    }

    pub(crate) fn set_error(&mut self, error: UiCommandError) {
        if let Some(id) = self.active_conversation.clone() {
            self.set_conversation_error(&id, error);
        } else {
            self.project_loading = false;
            self.creating = false;
            self.project_error = Some(error);
            self.recompute_streaming();
        }
    }

    fn recompute_streaming(&mut self) {
        let active = self.active_conversation.as_ref().map(AsRef::as_ref);
        self.streaming = active.is_some_and(|id| self.is_streaming(id));
        self.loading = self.project_loading || active.is_some_and(|id| self.is_loading(id));
        self.busy = self.creating || active.is_some_and(|id| self.is_busy(id));
        self.error = active
            .and_then(|id| self.error_for(id))
            .cloned()
            .or_else(|| self.project_error.clone());
    }
}

impl From<ChatCommandError> for UiCommandError {
    fn from(error: ChatCommandError) -> Self {
        Self::from_chat_parts(error.code, error.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use ikore_core::chat_service::{ChatEventDetail, ChatEventError};
    use std::path::PathBuf;
    use std::sync::Mutex;

    use crate::AppModel;

    fn connection(id: &str, eligible: bool) -> ProviderConnection {
        ProviderConnection {
            id: id.into(),
            provider_id: "openai".into(),
            display_name: id.into(),
            endpoint_url: None,
            default_model: "gpt-4.1-mini".into(),
            enabled: true,
            state: "active".into(),
            blocked_reason: None,
            cooldown_until: None,
            max_concurrency: 1,
            version: 1,
            has_api_key: true,
            chat_eligible: eligible,
            created_at: "now".into(),
            updated_at: "now".into(),
        }
    }

    fn conversation(id: &str, project_id: &str) -> ChatConversation {
        ChatConversation {
            id: id.into(),
            project_id: project_id.into(),
            connection_id: Some("eligible".into()),
            provider_id: "openai".into(),
            model_id: "gpt-4.1-mini".into(),
            transport: ikore_core::chat_service::ChatTransportKind::Api,
            cli_backend: None,
            model_profile: None,
            model_source: ikore_core::terminals::CliModelSelectionSource::Default,
            title: id.into(),
            connection_available: true,
            created_at: "now".into(),
            updated_at: "now".into(),
        }
    }

    fn message(content: &str, sequence: u64) -> ChatMessage {
        ChatMessage {
            id: "assistant-1".into(),
            conversation_id: "conversation-1".into(),
            ordinal: 1,
            role: "assistant".into(),
            content: content.into(),
            status: "streaming".into(),
            execution_id: Some("execution-1".into()),
            generation_id: Some("generation-1".into()),
            last_sequence: sequence,
            input_tokens: None,
            output_tokens: None,
            estimated_cost_usd: None,
            error_code: None,
            error_message: None,
            target_label: None,
            model_evidence: None,
            created_at: "now".into(),
            updated_at: "now".into(),
        }
    }

    fn snapshot(project_id: &str, content: &str, sequence: u64) -> ChatHydration {
        ChatHydration {
            project_id: project_id.into(),
            connections: vec![connection("eligible", true), connection("blocked", false)],
            cli_availability: Vec::new(),
            conversations: vec![conversation("conversation-1", project_id)],
            selected: Some(GetChatConversationResponse {
                conversation: conversation("conversation-1", project_id),
                messages: vec![message(content, sequence)],
                tool_calls: Vec::new(),
            }),
            default_target: None,
        }
    }

    #[test]
    fn a_long_conversation_renders_its_tail_until_the_history_is_expanded() {
        let mut model = ChatModel {
            active_conversation: Some("conversation-1".into()),
            ..Default::default()
        };
        let messages: Vec<_> = (0..CHAT_RENDER_WINDOW as u64 + 25)
            .map(|index| message(&format!("m{index}"), index))
            .collect();
        model
            .messages_by_conversation
            .insert("conversation-1".into(), messages);

        let (rendered, hidden) = model.rendered_messages();
        assert_eq!(hidden, 25);
        assert_eq!(rendered.len(), CHAT_RENDER_WINDOW);
        assert_eq!(
            rendered.last().unwrap().content,
            format!("m{}", CHAT_RENDER_WINDOW + 24)
        );

        model.history_expanded = Some("conversation-1".into());
        assert_eq!(model.rendered_messages().1, 0);
        // Expanding one conversation does not expand another.
        model.active_conversation = Some("conversation-2".into());
        model.messages_by_conversation.insert(
            "conversation-2".into(),
            (0..60).map(|i| message("x", i)).collect(),
        );
        assert_eq!(model.rendered_messages().1, 60 - CHAT_RENDER_WINDOW);
    }

    #[test]
    fn conversation_operations_and_errors_are_independent() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "first", 0));
        model
            .conversations
            .push(conversation("conversation-2", "project-1"));
        let first = model
            .begin_operation("conversation-1", ChatOperation::Send)
            .unwrap();
        let second = model
            .begin_operation("conversation-2", ChatOperation::Send)
            .unwrap();
        assert!(model.is_busy("conversation-1"));
        assert!(model.is_busy("conversation-2"));
        assert!(model.finish_operation("project-1", "conversation-2", ChatOperation::Send, second));
        model.set_conversation_error("conversation-2", UiCommandError::worker("second failed"));
        assert!(model.is_busy("conversation-1"));
        assert!(!model.is_busy("conversation-2"));
        assert!(model.error_for("conversation-1").is_none());
        assert!(model.error_for("conversation-2").is_some());
        assert!(model.finish_operation("project-1", "conversation-1", ChatOperation::Send, first));
    }

    #[test]
    fn a_started_turn_is_stored_after_selecting_another_conversation() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "first", 0));
        model
            .conversations
            .push(conversation("conversation-2", "project-1"));
        model.select_conversation_locally("conversation-2");
        assert!(model.apply_started_snapshot(
            "conversation-1",
            "generation-1",
            snapshot("project-1", "continued", 1).selected.unwrap()
        ));
        assert_eq!(model.messages_for("conversation-1")[0].content, "continued");
        assert_eq!(
            model.active_conversation.as_ref().map(AsRef::as_ref),
            Some("conversation-2")
        );
        assert!(model.is_streaming("conversation-1"));
        assert!(!model.is_streaming("conversation-2"));
    }

    #[test]
    fn project_refresh_preserves_other_conversations_and_active_work() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "first", 0));
        model
            .conversations
            .push(conversation("conversation-2", "project-1"));
        let mut second = message("second", 2);
        second.conversation_id = "conversation-2".into();
        model
            .messages_by_conversation
            .insert("conversation-2".into(), vec![second]);
        let pending = model
            .begin_operation("conversation-2", ChatOperation::Send)
            .unwrap();
        let generation = model.begin_hydration("project-1".into(), None);
        assert_eq!(model.messages_for("conversation-2")[0].content, "second");
        assert!(model.is_busy("conversation-2"));
        let mut refresh = snapshot("project-1", "first", 0);
        refresh
            .conversations
            .push(conversation("conversation-2", "project-1"));
        model.apply_hydration(generation, refresh);
        assert_eq!(model.messages_for("conversation-2")[0].content, "second");
        assert!(model.finish_operation(
            "project-1",
            "conversation-2",
            ChatOperation::Send,
            pending
        ));
    }

    #[test]
    fn conversation_operations_reject_stale_generation_and_project() {
        let mut model = ChatModel::default();
        model.begin_hydration("project-a".into(), None);
        let first = model
            .begin_operation("conversation-1", ChatOperation::Load)
            .unwrap();
        assert!(!model.finish_operation("project-b", "conversation-1", ChatOperation::Load, first));
        assert!(model.finish_operation("project-a", "conversation-1", ChatOperation::Load, first));
        let next = model
            .begin_operation("conversation-1", ChatOperation::Load)
            .unwrap();
        assert!(!model.finish_operation("project-a", "conversation-1", ChatOperation::Load, first));
        assert!(model.is_loading("conversation-1"));
        model.begin_hydration("project-b".into(), None);
        model.begin_hydration("project-a".into(), None);
        let newest = model
            .begin_operation("conversation-1", ChatOperation::Load)
            .unwrap();
        assert!(newest > next);
        assert!(!model.finish_operation("project-a", "conversation-1", ChatOperation::Load, next));
    }

    #[test]
    fn cancel_operation_does_not_displace_a_load_or_another_conversation() {
        let mut model = ChatModel::default();
        model.begin_hydration("project-1".into(), None);
        let load = model
            .begin_operation("conversation-1", ChatOperation::Load)
            .unwrap();
        let cancel = model
            .begin_operation("conversation-1", ChatOperation::Cancel)
            .unwrap();
        let send = model
            .begin_operation("conversation-2", ChatOperation::Send)
            .unwrap();
        assert!(model.finish_operation(
            "project-1",
            "conversation-1",
            ChatOperation::Cancel,
            cancel
        ));
        assert!(model.is_loading("conversation-1"));
        assert!(model.is_busy("conversation-2"));
        assert!(model.finish_operation("project-1", "conversation-1", ChatOperation::Load, load));
        assert!(model.finish_operation("project-1", "conversation-2", ChatOperation::Send, send));
    }

    #[test]
    fn a_stale_snapshot_cannot_rewind_streamed_content() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "current", 4));
        model.store_conversation_snapshot(snapshot("project-1", "old", 1).selected.unwrap());
        assert_eq!(model.messages_for("conversation-1")[0].content, "current");
        assert_eq!(model.messages_for("conversation-1")[0].last_sequence, 4);
    }

    /// `ToDoListWebView`, 2026-09-22: the panel showed "Codex" after every visit
    /// while the open conversation kept sending to Claude. The panel now shows
    /// the open conversation's target, and the remembered project target
    /// when none is open.
    #[test]
    fn a_refresh_preserves_a_conversation_created_after_its_list_read_started() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "original", 1));
        let refresh = model.begin_hydration("project-1".into(), None);
        model.apply_created(GetChatConversationResponse {
            conversation: conversation("conversation-2", "project-1"),
            messages: Vec::new(),
            tool_calls: Vec::new(),
        });
        assert!(model.apply_hydration(refresh, snapshot("project-1", "original", 1)));
        assert_eq!(
            model.active_conversation.as_ref().map(AsRef::as_ref),
            Some("conversation-2")
        );
        assert!(
            model
                .conversations
                .iter()
                .any(|conversation| conversation.id == "conversation-2")
        );
        assert_eq!(model.messages_for("conversation-1")[0].content, "original");
    }

    #[test]
    fn the_panel_mirrors_the_open_conversation_and_restores_the_saved_target() {
        let mut claude = conversation("conversation-1", "project-1");
        claude.transport = ChatTransportKind::Cli;
        claude.connection_id = None;
        claude.cli_backend = Some(CliBackend::Claude);
        claude.provider_id = "claude".into();
        claude.model_id = "haiku".into();
        claude.model_source = CliModelSelectionSource::Catalog;
        let mut hydration = snapshot("project-1", "", 0);
        hydration.conversations = vec![claude.clone()];
        hydration.selected.as_mut().unwrap().conversation = claude.clone();
        hydration.default_target = Some(ChatExecutionTargetRequest::Cli {
            backend: CliBackend::Codex,
            model: None,
            model_profile: None,
        });
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, hydration));
        assert_eq!(model.selected_transport, ChatTransportKind::Cli);
        assert_eq!(model.selected_cli_backend, CliBackend::Claude);
        assert_eq!(model.selected_cli_model.as_deref(), Some("haiku"));
        assert_eq!(
            model.panel_target(),
            Some(ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Claude,
                model: Some("haiku".into()),
                model_profile: None,
            })
        );

        // No conversation open: the remembered target, not the API/Codex default.
        let mut empty = snapshot("project-1", "", 0);
        empty.conversations.clear();
        empty.selected = None;
        empty.default_target = Some(ChatExecutionTargetRequest::Cli {
            backend: CliBackend::Codex,
            model: Some("gpt-5.6-terra".into()),
            model_profile: None,
        });
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, empty));
        assert_eq!(model.selected_transport, ChatTransportKind::Cli);
        assert_eq!(model.selected_cli_backend, CliBackend::Codex);
        assert_eq!(model.selected_cli_model.as_deref(), Some("gpt-5.6-terra"));
        assert_eq!(
            model.streaming_count(),
            0,
            "removed conversations cannot retain a streaming badge"
        );

        // A retargeted snapshot updates the list row and the panel together.
        let generation = model.begin_hydration("project-1".into(), None);
        let mut hydration = snapshot("project-1", "", 0);
        hydration.conversations = vec![claude.clone()];
        hydration.selected.as_mut().unwrap().conversation = claude.clone();
        assert!(model.apply_hydration(generation, hydration));
        let mut codex = claude;
        codex.cli_backend = Some(CliBackend::Codex);
        codex.provider_id = "codex".into();
        codex.model_id = "default".into();
        codex.model_source = CliModelSelectionSource::Default;
        model.apply_retargeted(GetChatConversationResponse {
            conversation: codex,
            messages: Vec::new(),
            tool_calls: Vec::new(),
        });
        assert_eq!(model.selected_cli_backend, CliBackend::Codex);
        assert_eq!(model.selected_cli_model, None);
        assert_eq!(
            model.active_conversation_record().unwrap().cli_backend,
            Some(CliBackend::Codex)
        );
    }

    fn delta(sequence: u64, text: &str) -> ChatEventEnvelope {
        ChatEventEnvelope {
            kind: ChatEventKind::TokenDelta,
            schema_version: 1,
            sequence,
            occurred_at: "now".into(),
            conversation_id: "conversation-1".into(),
            assistant_message_id: "assistant-1".into(),
            execution_id: "execution-1".into(),
            generation_id: "generation-1".into(),
            detail: ChatEventDetail::TokenDelta { delta: text.into() },
        }
    }

    #[test]
    fn filters_connections_by_chat_tool_capability() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, snapshot("project-1", "", 0)));
        assert_eq!(
            model
                .eligible_connections()
                .map(|connection| connection.id.as_str())
                .collect::<Vec<_>>(),
            vec!["eligible"]
        );
    }

    #[test]
    fn requires_active_project_before_composer() {
        let mut model = ChatModel::default();
        assert!(!model.composer_available_for("conversation-1"));
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, snapshot("project-1", "", 0)));
        assert!(model.composer_available_for("conversation-1"));
        model.target_change_pending = true;
        assert!(!model.composer_available_for("conversation-1"));
        model.target_change_pending = false;
        assert!(model.composer_available_for("conversation-1"));
    }

    #[test]
    fn cli_target_requires_a_supported_available_backend() {
        let mut model = ChatModel {
            selected_transport: ChatTransportKind::Cli,
            selected_cli_backend: CliBackend::Claude,
            cli_availability: vec![CliAvailability {
                backend: CliBackend::Claude,
                state: CliAvailabilityState::AuthRequired,
                executable_path: Some(PathBuf::from(r"C:\Tools\claude.exe")),
                version: Some("2.1.81".into()),
                diagnostic: Some("Authentication required".into()),
                install_url: "https://example.invalid/claude",
                install_command: "install claude",
                quota: Vec::new(),
                capabilities: ikore_core::terminals::CliCapabilities {
                    output_format: ikore_core::terminals::CliOutputFormat::JsonLines,
                    structured_output: true,
                    native_resume: true,
                    thinking_levels: vec![],
                    auth_probe: true,
                    read_only: true,
                    model_catalog: false,
                    action_frames: false,
                    reasoning_blocks: false,
                },
            }],
            ..ChatModel::default()
        };
        assert!(!model.new_conversation_target_available());
        model.cli_availability[0].state = CliAvailabilityState::Available;
        assert!(model.new_conversation_target_available());
        model.selected_cli_backend = CliBackend::Custom;
        assert!(!model.new_conversation_target_available());
    }

    #[test]
    fn classifies_duplicate_next_and_gap_sequences() {
        assert_eq!(
            ChatModel::classify_sequence(3, 3),
            ChatSequenceClassification::Stale
        );
        assert_eq!(
            ChatModel::classify_sequence(3, 4),
            ChatSequenceClassification::Next
        );
        assert_eq!(
            ChatModel::classify_sequence(3, 6),
            ChatSequenceClassification::Gap
        );
        assert_eq!(
            ChatModel::classify_sequence(0, 2),
            ChatSequenceClassification::Gap
        );
    }

    #[test]
    fn deduplicates_deltas_and_reconciles_gap_snapshot() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "", 0));
        assert_eq!(
            model.consume_event(delta(1, "hello")),
            ChatEventOutcome::Applied
        );
        assert_eq!(
            model.consume_event(delta(1, " duplicate")),
            ChatEventOutcome::Ignored
        );
        assert_eq!(model.active_messages()[0].content, "hello");
        assert!(matches!(
            model.consume_event(delta(3, " lost")),
            ChatEventOutcome::Reconcile { .. }
        ));
        assert!(model.apply_turn_snapshot(
            "project-1",
            "generation-1",
            "conversation-1",
            GetChatTurnSnapshotResponse {
                message: message("hello world", 3),
                tool_calls: Vec::new(),
            }
        ));
        assert_eq!(model.active_messages()[0].content, "hello world");
    }

    #[test]
    fn discards_late_response_after_project_switch() {
        let mut model = ChatModel::default();
        let old_generation = model.begin_hydration("project-a".into(), None);
        let new_generation = model.begin_hydration("project-b".into(), None);
        assert!(!model.apply_hydration(old_generation, snapshot("project-a", "late", 0)));
        assert!(model.apply_hydration(new_generation, snapshot("project-b", "current", 0)));
        assert_eq!(
            model.project_id.as_ref().map(|value| value.as_ref()),
            Some("project-b")
        );
        assert_eq!(model.active_messages()[0].content, "current");
    }

    #[test]
    fn falls_back_to_newest_existing_conversation() {
        let mut model = ChatModel::default();
        let generation =
            model.begin_hydration("project-1".into(), Some("conversation-deleted".into()));
        assert!(model.apply_hydration(generation, snapshot("project-1", "", 0)));
        assert_eq!(
            model
                .active_conversation
                .as_ref()
                .map(|value| value.as_ref()),
            Some("conversation-1")
        );
    }

    #[test]
    fn terminal_failure_event_requests_persisted_snapshot() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        model.apply_hydration(generation, snapshot("project-1", "", 0));
        let mut event = delta(1, "");
        event.kind = ChatEventKind::TurnFailed;
        event.detail = ChatEventDetail::Failed {
            error: ChatEventError {
                code: "provider_timeout".into(),
                message: "timeout".into(),
            },
        };
        assert!(matches!(
            model.consume_event(event),
            ChatEventOutcome::Reconcile { .. }
        ));
    }

    #[derive(Default)]
    struct RecordingChatBackend {
        created: Mutex<Vec<(String, ChatExecutionTargetRequest)>>,
        sent: Mutex<Vec<(String, String)>>,
        sent_targets: Mutex<Vec<Option<ChatExecutionTargetRequest>>>,
        cancelled: Mutex<Vec<String>>,
        retargeted: Mutex<Vec<(String, ChatExecutionTargetRequest)>>,
        send_barriers: Mutex<HashMap<String, tokio::sync::oneshot::Receiver<()>>>,
        failed_sends: Mutex<HashSet<String>>,
        forked: Mutex<Vec<(String, String)>>,
        marks: Mutex<ConversationMarks>,
    }

    impl RecordingChatBackend {
        fn unavailable<T: Send + 'static>() -> ChatFuture<T> {
            Box::pin(async { Err(UiCommandError::worker("operation not configured")) })
        }
    }

    impl ChatBackend for RecordingChatBackend {
        fn hydrate(&self, _: String, _: Option<String>) -> ChatFuture<ChatHydration> {
            Self::unavailable()
        }

        fn load_conversation(&self, _: String) -> ChatFuture<GetChatConversationResponse> {
            Self::unavailable()
        }

        fn create_conversation(
            &self,
            project: String,
            target: ChatExecutionTargetRequest,
        ) -> ChatFuture<GetChatConversationResponse> {
            self.created
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((project, target));
            Self::unavailable()
        }

        fn delete_conversation(&self, _: String) -> ChatFuture<bool> {
            Self::unavailable()
        }

        fn send_message(
            &self,
            conversation_id: String,
            content: String,
            expected_target: Option<ChatExecutionTargetRequest>,
        ) -> ChatFuture<(SendChatMessageResponse, GetChatConversationResponse)> {
            self.sent_targets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(expected_target);
            // Each turn of a conversation gets its own reply, as the store gives it: the
            // first keeps the plain ids the older tests read.
            let turn = {
                let mut sent = self
                    .sent
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                sent.push((conversation_id.clone(), content));
                sent.iter().filter(|(id, _)| *id == conversation_id).count()
            };
            let turn = if turn > 1 {
                format!("-turn-{turn}")
            } else {
                String::new()
            };
            let mut assistant = message("", 0);
            assistant.id = format!("assistant-started-{conversation_id}{turn}");
            assistant.conversation_id = conversation_id.clone();
            assistant.ordinal = 3;
            assistant.status = "pending".into();
            let suffix = if conversation_id == "conversation-1" {
                turn
            } else {
                format!("-{conversation_id}{turn}")
            };
            let execution_id = format!("execution-started{suffix}");
            let generation_id = format!("generation-started{suffix}");
            assistant.execution_id = Some(execution_id.clone());
            assistant.generation_id = Some(generation_id.clone());
            let barrier = self.send_barriers.lock().unwrap().remove(&conversation_id);
            let failed = self.failed_sends.lock().unwrap().contains(&conversation_id);
            Box::pin(async move {
                if let Some(barrier) = barrier {
                    let _ = barrier.await;
                }
                if failed {
                    return Err(UiCommandError::worker("fixture send failure"));
                }
                Ok((
                    SendChatMessageResponse {
                        execution_id,
                        generation_id,
                        user_message_id: "user-started".into(),
                        assistant_message_id: assistant.id.clone(),
                    },
                    GetChatConversationResponse {
                        conversation: conversation(&conversation_id, "project-1"),
                        messages: vec![assistant],
                        tool_calls: Vec::new(),
                    },
                ))
            })
        }

        fn cancel_turn(&self, execution_id: String) -> ChatFuture<bool> {
            self.cancelled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(execution_id);
            Box::pin(async { Ok(true) })
        }

        fn turn_snapshot(&self, _: String) -> ChatFuture<GetChatTurnSnapshotResponse> {
            Self::unavailable()
        }

        fn update_conversation_target(
            &self,
            conversation_id: String,
            target: ChatExecutionTargetRequest,
        ) -> ChatFuture<GetChatConversationResponse> {
            self.retargeted
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((conversation_id.clone(), target.clone()));
            let mut retargeted = conversation(&conversation_id, "project-1");
            if let ChatExecutionTargetRequest::Cli { backend, model, .. } = target {
                retargeted.transport = ChatTransportKind::Cli;
                retargeted.connection_id = None;
                retargeted.cli_backend = Some(backend);
                retargeted.provider_id = backend.as_str().into();
                retargeted.model_id = model.unwrap_or_else(|| "default".into());
            }
            Box::pin(async move {
                Ok(GetChatConversationResponse {
                    conversation: retargeted,
                    messages: Vec::new(),
                    tool_calls: Vec::new(),
                })
            })
        }

        fn save_default_target(&self, _: String, _: ChatExecutionTargetRequest) -> ChatFuture<()> {
            Self::unavailable()
        }

        fn fork_conversation(
            &self,
            conversation_id: String,
            through_message_id: String,
        ) -> ChatFuture<GetChatConversationResponse> {
            self.forked
                .lock()
                .unwrap()
                .push((conversation_id, through_message_id));
            Box::pin(async {
                Ok(GetChatConversationResponse {
                    conversation: conversation("branch-1", "project-1"),
                    messages: vec![message("kept history", 1)],
                    tool_calls: Vec::new(),
                })
            })
        }

        fn conversation_marks(&self, _: String) -> ChatFuture<ConversationMarks> {
            let marks = self.marks.lock().unwrap().clone();
            Box::pin(async move { Ok(marks) })
        }

        fn mark_conversation(
            &self,
            conversation_id: String,
            mark: ConversationMark,
            on: bool,
        ) -> ChatFuture<ConversationMarks> {
            let marks = {
                let mut marks = self.marks.lock().unwrap();
                marks.pinned.retain(|id| *id != conversation_id);
                marks.archived.retain(|id| *id != conversation_id);
                if on {
                    match mark {
                        ConversationMark::Pinned => marks.pinned.insert(0, conversation_id),
                        ConversationMark::Archived => marks.archived.push(conversation_id),
                    }
                }
                marks.clone()
            };
            Box::pin(async move { Ok(marks) })
        }
    }

    /// A model with one finished conversation, `conversation-1`, open and acknowledged.
    fn queue_fixture(
        backend: Arc<RecordingChatBackend>,
        cx: &mut TestAppContext,
    ) -> gpui::Entity<AppModel> {
        let model_backend: Arc<dyn ChatBackend> = backend;
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                let mut hydration = snapshot("project-1", "history", 1);
                hydration.selected.as_mut().unwrap().messages[0].status = "completed".into();
                chat.apply_hydration(generation, hydration);
            });
            model.ensure_chat_composer("conversation-1", cx);
        });
        model
    }

    /// The three questions of the start page are answered by the model the developer chose for
    /// the Companion, not by the one the panel is on (`N136`).
    #[gpui::test]
    fn a_question_of_the_moment_goes_to_the_companions_own_model(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = queue_fixture(backend.clone(), cx);
        let own = ChatExecutionTargetRequest::Cli {
            backend: CliBackend::Gemini,
            model: Some("own-model".into()),
            model_profile: None,
        };
        model.update(cx, |model, cx| {
            assert_ne!(model.chat.read(cx).panel_target().as_ref(), Some(&own));
            model.companion.settings.model = Some(own.clone());
            model.ask_question_of_the_moment("What is running now?".into(), cx);
        });
        cx.run_until_parked();
        let created = backend.created.lock().unwrap();
        assert_eq!(created.as_slice(), [("project-1".to_owned(), own)]);
    }

    /// What was written comes back after another project was open, whether its field was kept
    /// or made again.
    #[gpui::test]
    fn a_project_switch_keeps_what_was_written(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = queue_fixture(backend, cx);
        model.update(cx, |model, cx| {
            let input = model.chat_composer_for("conversation-1").unwrap();
            input.update(cx, |input, cx| input.set_value("half a question", cx));
        });
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.hydrate_chat_project("project-2".into(), None, cx);
        });
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            assert!(model.chat_composer_for("conversation-1").is_none());
            assert_eq!(
                model.companion_dock.draft_text("conversation-1").as_deref(),
                Some("half a question")
            );
            model.hydrate_chat_project("project-1".into(), Some("conversation-1".into()), cx);
            let input = model.ensure_chat_composer("conversation-1", cx);
            assert_eq!(input.read(cx).value(), "half a question");
        });
    }

    /// A conversation the Companion shows keeps its field and finishes what it started while
    /// another project opens.
    #[gpui::test]
    fn a_shown_conversation_finishes_its_send_after_a_project_switch(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let (release, barrier) = tokio::sync::oneshot::channel();
        backend
            .send_barriers
            .lock()
            .unwrap()
            .insert("conversation-1".into(), barrier);
        let model = queue_fixture(backend, cx);
        let field = model.update(cx, |model, cx| {
            model.chat.update(cx, |chat, _| {
                chat.kept.insert("conversation-1".into());
            });
            assert!(model.send_chat_message_to("conversation-1".into(), "first".into(), cx));
            model.hydrate_chat_project("project-2".into(), None, cx);
            model
                .chat_composer_for("conversation-1")
                .unwrap()
                .entity_id()
        });
        cx.run_until_parked();
        release.send(()).unwrap();
        cx.run_until_parked();
        model.read_with(cx, |model, cx| {
            assert_eq!(
                model
                    .chat_composer_for("conversation-1")
                    .unwrap()
                    .entity_id(),
                field
            );
            assert!(
                !model.chat.read(cx).send_in_flight("conversation-1"),
                "the send finished"
            );
        });
    }

    #[gpui::test]
    fn queued_messages_wait_for_the_reply_and_leave_in_order(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = queue_fixture(backend.clone(), cx);
        model.update(cx, |model, cx| {
            assert!(model.send_chat_message_to("conversation-1".into(), "first".into(), cx));
        });
        cx.run_until_parked();
        // The reply is under way: Enter keeps the message and empties the composer.
        model.update(cx, |model, cx| {
            assert!(model.chat.read(cx).is_streaming("conversation-1"));
            let input = model.chat_composer_for("conversation-1").unwrap();
            for text in ["second", "third"] {
                input.update(cx, |input, cx| input.set_value(text, cx));
                model.queue_chat_message(
                    "conversation-1".into(),
                    text.into(),
                    Some(input.clone()),
                    cx,
                );
                assert!(input.read(cx).value().is_empty());
            }
            model.move_queued_chat_message("conversation-1".into(), 1, cx);
            assert_eq!(
                model.chat.read(cx).queued("conversation-1"),
                ["third", "second"]
            );
            // Nothing leaves while the conversation replies.
            model.flush_chat_queue(cx);
        });
        cx.run_until_parked();
        assert_eq!(backend.sent.lock().unwrap().len(), 1);

        // The reply ends: the head of the queue leaves, and only it.
        model.update(cx, |model, cx| {
            model.chat.update(cx, |chat, _| {
                for message in chat
                    .messages_by_conversation
                    .get_mut("conversation-1")
                    .unwrap()
                {
                    message.status = "completed".into();
                }
                chat.recompute_streaming();
            });
            model.flush_chat_queue(cx);
            model.flush_chat_queue(cx);
        });
        cx.run_until_parked();
        let sent: Vec<String> = backend
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, content)| content.clone())
            .collect();
        assert_eq!(sent, ["first", "third"]);
        model.read_with(cx, |model, cx| {
            assert_eq!(model.chat.read(cx).queued("conversation-1"), ["second"]);
        });

        // A conversation with an error keeps its queue until the developer sends by hand.
        model.update(cx, |model, cx| {
            model.chat.update(cx, |chat, _| {
                for message in chat
                    .messages_by_conversation
                    .get_mut("conversation-1")
                    .unwrap()
                {
                    message.status = "completed".into();
                }
                chat.recompute_streaming();
                chat.set_conversation_error("conversation-1", UiCommandError::worker("boom"));
            });
            assert!(model.chat.read(cx).queues_ready().is_empty());
            model.send_queued_chat_message_now("conversation-1".into(), 0, cx);
        });
        cx.run_until_parked();
        assert_eq!(backend.sent.lock().unwrap().len(), 3);
        model.read_with(cx, |model, cx| {
            assert!(model.chat.read(cx).queued("conversation-1").is_empty());
        });
    }

    #[gpui::test]
    fn a_full_queue_refuses_the_next_message_and_keeps_the_draft(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = queue_fixture(backend, cx);
        model.update(cx, |model, cx| {
            for index in 0..MAX_QUEUED_MESSAGES {
                model.queue_chat_message("conversation-1".into(), format!("m{index}"), None, cx);
            }
            let input = model.chat_composer_for("conversation-1").unwrap();
            input.update(cx, |input, cx| input.set_value("one too many", cx));
            model.queue_chat_message(
                "conversation-1".into(),
                "one too many".into(),
                Some(input.clone()),
                cx,
            );
            assert_eq!(
                model.chat.read(cx).queued("conversation-1").len(),
                MAX_QUEUED_MESSAGES
            );
            assert_eq!(input.read(cx).value(), "one too many");
            assert!(
                model
                    .current_notice()
                    .is_some_and(|notice| notice.message.contains("already has 8"))
            );
            model.remove_queued_chat_message("conversation-1".into(), 0, cx);
            assert_eq!(model.chat.read(cx).queued("conversation-1")[0], "m1");
        });
    }

    #[gpui::test]
    fn branching_and_marking_go_through_the_store(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = queue_fixture(backend.clone(), cx);
        model.update(cx, |model, cx| {
            model.fork_chat_conversation("conversation-1".into(), "message-1".into(), cx);
            model.mark_chat_conversation(
                "conversation-1".into(),
                ConversationMark::Pinned,
                true,
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            *backend.forked.lock().unwrap(),
            [("conversation-1".to_string(), "message-1".to_string())]
        );
        model.update(cx, |model, cx| {
            let chat = model.chat.read(cx);
            // The branch opens, first in the list.
            assert_eq!(
                chat.active_conversation.as_ref().map(AsRef::as_ref),
                Some("branch-1")
            );
            assert_eq!(chat.conversations[0].id, "branch-1");
            assert!(chat.marks.has(ConversationMark::Pinned, "conversation-1"));
            // A conversation that goes away leaves the marks.
            model.chat.update(cx, |chat, _| {
                chat.apply_deleted("conversation-1");
            });
            assert!(model.chat.read(cx).marks.pinned.is_empty());
        });
    }

    #[gpui::test]
    fn concurrent_sends_keep_composers_and_cancellation_independent(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let (first_release, first_barrier) = tokio::sync::oneshot::channel();
        let (second_release, second_barrier) = tokio::sync::oneshot::channel();
        backend
            .send_barriers
            .lock()
            .unwrap()
            .insert("conversation-1".into(), first_barrier);
        backend
            .send_barriers
            .lock()
            .unwrap()
            .insert("conversation-2".into(), second_barrier);
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                let mut hydration = snapshot("project-1", "history", 1);
                hydration.selected.as_mut().unwrap().messages[0].status = "completed".into();
                chat.apply_hydration(generation, hydration);
                chat.conversations
                    .push(conversation("conversation-2", "project-1"));
                chat.acknowledge_disclosure_for("conversation-2");
            });
            for id in ["conversation-1", "conversation-2"] {
                let input = model.ensure_chat_composer(id, cx);
                input.update(cx, |input, cx| {
                    input.set_value(format!("question-{id}"), cx)
                });
                model.send_chat_message_to(id.into(), format!("question-{id}"), cx);
            }
        });
        cx.run_until_parked();
        assert_eq!(backend.sent.lock().unwrap().len(), 2);
        model.update(cx, |model, cx| {
            assert!(model.chat.read(cx).is_busy("conversation-1"));
            assert!(model.chat.read(cx).is_busy("conversation-2"));
            let first = model.chat_composer_for("conversation-1").unwrap();
            first.update(cx, |input, cx| input.set_value("a newer draft", cx));
            model.chat.update(cx, |chat, _| {
                chat.select_conversation_locally("conversation-2");
            });
            model.ensure_chat_composer("conversation-2", cx);
        });
        second_release.send(()).unwrap();
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            assert!(model.chat.read(cx).is_busy("conversation-1"));
            assert!(model.chat.read(cx).is_streaming("conversation-2"));
            assert!(
                model
                    .chat_composer_for("conversation-2")
                    .unwrap()
                    .read(cx)
                    .value()
                    .is_empty()
            );
            model.cancel_chat_turn_for("conversation-2".into(), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.cancelled.lock().unwrap().as_slice(),
            &["execution-started-conversation-2"]
        );
        first_release.send(()).unwrap();
        cx.run_until_parked();
        model.read_with(cx, |model, cx| {
            assert!(model.chat.read(cx).is_streaming("conversation-1"));
            assert_eq!(
                model
                    .chat
                    .read(cx)
                    .active_conversation
                    .as_ref()
                    .map(AsRef::as_ref),
                Some("conversation-2")
            );
            assert_eq!(
                model
                    .chat_composer_for("conversation-1")
                    .unwrap()
                    .read(cx)
                    .value(),
                "a newer draft"
            );
            assert_eq!(
                model.chat_draft_input.entity_id(),
                model
                    .chat_composer_for("conversation-2")
                    .unwrap()
                    .entity_id()
            );
        });
    }

    #[gpui::test]
    fn shared_composer_restores_a_saved_draft_without_replacing_new_edits(cx: &mut TestAppContext) {
        let backend: Arc<dyn ChatBackend> = Arc::new(RecordingChatBackend::default());
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, snapshot("project-1", "history", 1));
            });
            model
                .companion_dock
                .restored_drafts
                .insert("conversation-1".into(), "saved draft 🦀".into());
            let input = model.ensure_chat_composer("conversation-1", cx);
            assert_eq!(input.read(cx).value(), "saved draft 🦀");
            assert_eq!(input.entity_id(), model.chat_draft_input.entity_id());
            assert!(
                !model
                    .companion_dock
                    .restored_drafts
                    .contains_key("conversation-1")
            );
            input.update(cx, |input, cx| input.set_value("a newer draft", cx));
            model
                .companion_dock
                .restored_drafts
                .insert("conversation-1".into(), "stale load".into());
            let same = model.ensure_chat_composer("conversation-1", cx);
            assert_eq!(input.entity_id(), same.entity_id());
            assert_eq!(same.read(cx).value(), "a newer draft");
        });
    }

    #[gpui::test]
    fn rejected_send_preserves_draft_and_does_not_set_another_conversations_error(
        cx: &mut TestAppContext,
    ) {
        let backend = Arc::new(RecordingChatBackend::default());
        backend
            .failed_sends
            .lock()
            .unwrap()
            .insert("conversation-1".into());
        let (release, barrier) = tokio::sync::oneshot::channel();
        backend
            .send_barriers
            .lock()
            .unwrap()
            .insert("conversation-1".into(), barrier);
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                let mut hydration = snapshot("project-1", "history", 1);
                hydration.selected.as_mut().unwrap().messages[0].status = "completed".into();
                chat.apply_hydration(generation, hydration);
                chat.conversations
                    .push(conversation("conversation-2", "project-1"));
            });
            model
                .chat_draft_input
                .update(cx, |input, cx| input.set_value("keep this question", cx));
            model.send_chat_message(cx);
            model.chat.update(cx, |chat, _| {
                chat.select_conversation_locally("conversation-2");
            });
            model.ensure_chat_composer("conversation-2", cx);
        });
        cx.run_until_parked();
        release.send(()).unwrap();
        cx.run_until_parked();
        model.read_with(cx, |model, cx| {
            assert_eq!(
                model
                    .chat_composer_for("conversation-1")
                    .unwrap()
                    .read(cx)
                    .value(),
                "keep this question"
            );
            assert!(model.chat.read(cx).error_for("conversation-1").is_some());
            assert!(model.chat.read(cx).error_for("conversation-2").is_none());
            assert!(model.chat.read(cx).error.is_none());
        });
    }

    /// Changing the composer with a conversation open retargets that
    /// conversation, so its next message uses what the composer shows. A
    /// second change waits for the first to land.
    #[gpui::test]
    fn changing_the_panel_retargets_the_open_conversation(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, settled_snapshot());
            });
            model.apply_choice("chat-composer-route", "cli:codex", cx);
            assert!(model.chat.read(cx).target_change_pending);
            model.apply_choice("chat-composer-route", "cli:claude", cx);
            assert_eq!(model.chat.read(cx).selected_cli_backend, CliBackend::Codex);
        });
        cx.run_until_parked();
        model.update(cx, |model, cx| {
            model.apply_choice("chat-composer-route", "cli:claude", cx)
        });
        cx.run_until_parked();
        let calls = backend
            .retargeted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            calls.last(),
            Some(&(
                "conversation-1".to_string(),
                ChatExecutionTargetRequest::Cli {
                    backend: CliBackend::Claude,
                    model: None,
                    model_profile: None,
                }
            ))
        );
        model.update(cx, |model, cx| {
            let chat = model.chat.read(cx);
            let active = chat.active_conversation_record().unwrap();
            assert_eq!(active.cli_backend, Some(CliBackend::Claude));
            assert_eq!(chat.selected_cli_backend, CliBackend::Claude);
            assert_eq!(chat.selected_transport, ChatTransportKind::Cli);
        });
    }

    /// A hydration whose only reply has ended.
    fn settled_snapshot() -> ChatHydration {
        let mut hydration = snapshot("project-1", "history", 1);
        let reply = &mut hydration.selected.as_mut().unwrap().messages[0];
        reply.status = "completed".into();
        reply.execution_id = None;
        hydration
    }

    fn retargets(backend: &RecordingChatBackend) -> Vec<(String, ChatExecutionTargetRequest)> {
        backend
            .retargeted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[gpui::test]
    fn the_composer_route_picks_transport_and_endpoint_in_one_step(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, settled_snapshot());
            });
            let options = model.choice_options("chat-composer-route", cx);
            assert!(
                options
                    .iter()
                    .any(|choice| choice.value == "api:eligible" && choice.selected)
            );
            assert!(options.iter().all(|choice| choice.value != "api:blocked"));
            assert!(options.iter().all(|choice| choice.value != "cli:custom"));
            assert!(
                options
                    .iter()
                    .any(|choice| choice.value == "cli:claude" && choice.label == "Claude CLI")
            );
            model.apply_choice("chat-composer-route", "cli:claude", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend),
            [(
                "conversation-1".to_string(),
                ChatExecutionTargetRequest::Cli {
                    backend: CliBackend::Claude,
                    model: None,
                    model_profile: None,
                }
            )]
        );
        model.update(cx, |model, cx| {
            let options = model.choice_options("chat-composer-route", cx);
            assert!(
                options
                    .iter()
                    .any(|choice| choice.value == "cli:claude" && choice.selected)
            );
            assert!(options.iter().filter(|choice| choice.selected).count() == 1);
        });
    }

    #[gpui::test]
    fn a_target_chosen_during_a_reply_is_applied_when_the_reply_ends(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, snapshot("project-1", "history", 1));
            });
            assert!(model.chat.read(cx).streaming);
            model.apply_choice("chat-composer-route", "cli:claude", cx);
            let chat = model.chat.read(cx);
            assert!(chat.target_change_deferred);
            assert!(!chat.target_change_pending);
            // The composer already shows the choice; the conversation keeps its target.
            assert_eq!(chat.selected_cli_backend, CliBackend::Claude);
            assert_eq!(
                chat.active_conversation_record().unwrap().transport,
                ChatTransportKind::Api
            );
        });
        cx.run_until_parked();
        assert!(retargets(&backend).is_empty());

        model.update(cx, |model, cx| {
            model.chat.update(cx, |chat, _| {
                let mut reply = message("history", 2);
                reply.status = "completed".into();
                assert!(chat.apply_turn_snapshot(
                    "project-1",
                    "generation-1",
                    "conversation-1",
                    GetChatTurnSnapshotResponse {
                        message: reply,
                        tool_calls: Vec::new(),
                    },
                ));
            });
            model.flush_deferred_chat_target(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend),
            [(
                "conversation-1".to_string(),
                ChatExecutionTargetRequest::Cli {
                    backend: CliBackend::Claude,
                    model: None,
                    model_profile: None,
                }
            )]
        );
        model.update(cx, |model, cx| {
            let chat = model.chat.read(cx);
            assert!(!chat.target_change_deferred);
            assert_eq!(
                chat.active_conversation_record().unwrap().cli_backend,
                Some(CliBackend::Claude)
            );
        });
    }

    fn claude(model: Option<&str>, profile: Option<&str>) -> ChatExecutionTargetRequest {
        ChatExecutionTargetRequest::Cli {
            backend: CliBackend::Claude,
            model: model.map(Into::into),
            model_profile: profile.map(Into::into),
        }
    }

    #[test]
    fn a_target_edit_reads_a_menu_value_and_changes_one_dimension() {
        let cli = claude(Some("sonnet"), Some("high"));
        let api = ChatExecutionTargetRequest::Api {
            connection_id: "eligible".into(),
        };
        let edit = |value: &str| ChatTargetEdit::parse(value).unwrap();
        assert_eq!(
            edit("effort:low").apply_to(&cli),
            Some(claude(Some("sonnet"), Some("low")))
        );
        assert_eq!(
            edit("effort:").apply_to(&cli),
            Some(claude(Some("sonnet"), None))
        );
        // Another model starts from its own default effort.
        assert_eq!(
            edit("model:opus").apply_to(&cli),
            Some(claude(Some("opus"), None))
        );
        assert_eq!(edit("model:").apply_to(&cli), Some(claude(None, None)));
        assert_eq!(
            edit("manual:vendor/model:tag"),
            ChatTargetEdit::Model(
                Some("vendor/model:tag".into()),
                CliModelSelectionSource::Manual
            )
        );
        // The same backend keeps model and effort; another one starts from its default.
        assert_eq!(edit("route:cli:claude").apply_to(&cli), Some(cli.clone()));
        assert_eq!(
            edit("route:cli:codex").apply_to(&cli),
            Some(ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Codex,
                model: None,
                model_profile: None,
            })
        );
        assert_eq!(
            edit("route:cli:claude").apply_to(&api),
            Some(claude(None, None))
        );
        assert_eq!(edit("route:api:eligible").apply_to(&cli), Some(api.clone()));
        // Effort and model belong to a CLI target.
        assert_eq!(edit("effort:low").apply_to(&api), None);
        assert_eq!(edit("model:opus").apply_to(&api), None);
        for unknown in [
            "",
            "effort",
            "route:cli:nope",
            "route:api:",
            "manual:",
            "model-more",
        ] {
            assert_eq!(ChatTargetEdit::parse(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn recent_cli_models_are_the_last_used_on_a_backend_newest_first() {
        let used = |id: &str, backend: CliBackend, model: &str, day: u8| {
            let mut conversation = conversation(id, "project-1");
            conversation.transport = ChatTransportKind::Cli;
            conversation.cli_backend = Some(backend);
            conversation.model_id = model.into();
            conversation.updated_at = format!("2026-11-{day:02}T10:00:00+00:00");
            conversation
        };
        let model = ChatModel {
            conversations: vec![
                used("a", CliBackend::Claude, "sonnet", 10),
                used("b", CliBackend::Claude, "opus", 12),
                used("c", CliBackend::Claude, "sonnet", 13),
                // The CLI default names no model, and another backend has its own list.
                used("d", CliBackend::Claude, "default", 14),
                used("e", CliBackend::Codex, "gpt-5", 15),
                conversation("f", "project-1"),
                used("g", CliBackend::Claude, "haiku", 9),
                used("h", CliBackend::Claude, "older", 8),
            ],
            ..Default::default()
        };
        assert_eq!(
            model.recent_cli_models(CliBackend::Claude),
            ["sonnet", "opus", "haiku"]
        );
        assert_eq!(model.recent_cli_models(CliBackend::Codex), ["gpt-5"]);
        assert!(model.recent_cli_models(CliBackend::Gemini).is_empty());
    }

    #[test]
    fn a_waiting_target_follows_its_conversation_in_and_out_of_the_panel() {
        let mut model = ChatModel::default();
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, snapshot("project-1", "partial", 1)));
        model
            .conversations
            .push(conversation("conversation-2", "project-1"));
        // Chosen in the panel while `conversation-1` replies.
        let waiting = claude(None, None);
        model.apply_target_to_panel(&waiting);
        model.target_change_deferred = true;

        assert!(model.select_conversation_locally("conversation-2"));
        assert!(!model.target_change_deferred);
        assert!(model.target_deferred_for("conversation-1"));
        assert_eq!(model.shown_target("conversation-1"), Some(waiting.clone()));
        assert!(!model.target_deferred_for("conversation-2"));

        assert!(model.select_conversation_locally("conversation-1"));
        assert!(model.target_change_deferred);
        assert!(model.deferred_targets.is_empty());
        assert_eq!(model.panel_target(), Some(waiting.clone()));
        // A load that ends afterwards does not put the stored target back over it.
        model.sync_panel_with_active_conversation();
        assert_eq!(model.shown_target("conversation-1"), Some(waiting.clone()));
        // Neither does a refresh of the project.
        let generation = model.begin_hydration("project-1".into(), None);
        assert!(model.apply_hydration(generation, snapshot("project-1", "partial", 1)));
        assert!(model.target_change_deferred);
        assert_eq!(model.panel_target(), Some(waiting));

        // The choice goes with a deleted conversation.
        model.apply_deleted("conversation-1");
        assert!(!model.target_change_deferred);
        assert!(model.deferred_targets.is_empty());
    }

    /// `conversation-1` is open in the panel; `conversation-2` is only in a floating window.
    fn floating_fixture(
        backend: &Arc<RecordingChatBackend>,
        second_reply: Option<&str>,
        cx: &mut TestAppContext,
    ) -> gpui::Entity<AppModel> {
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, settled_snapshot());
                chat.conversations
                    .push(conversation("conversation-2", "project-1"));
                if let Some(status) = second_reply {
                    chat.messages_by_conversation
                        .insert("conversation-2".into(), vec![second_message(status, 1)]);
                }
            });
        });
        model
    }

    fn second_message(status: &str, sequence: u64) -> ChatMessage {
        let mut reply = message("reply", sequence);
        reply.id = "assistant-2".into();
        reply.conversation_id = "conversation-2".into();
        reply.execution_id = Some("execution-2".into());
        reply.generation_id = Some("generation-2".into());
        reply.status = status.into();
        reply
    }

    #[gpui::test]
    fn the_floating_window_changes_its_own_conversation_and_leaves_the_panel(
        cx: &mut TestAppContext,
    ) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = floating_fixture(&backend, None, cx);
        model.update(cx, |model, cx| {
            let options = model.choice_options("chat-dock-target:conversation-2", cx);
            assert!(
                options
                    .iter()
                    .any(|choice| choice.value == "route:api:eligible"
                        && choice.label == "Route · API · eligible"
                        && choice.selected)
            );
            assert!(
                options
                    .iter()
                    .all(|choice| choice.value != "route:api:blocked"
                        && choice.value != "route:cli:custom")
            );
            // Effort and model belong to a CLI target; this conversation is on an API.
            assert!(options.iter().all(|choice| {
                !choice.value.starts_with("effort:") && !choice.value.starts_with("model")
            }));
            model.apply_choice("chat-dock-target:conversation-2", "route:cli:claude", cx);
            assert!(model.chat.read(cx).is_retargeting("conversation-2"));
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend),
            [("conversation-2".to_string(), claude(None, None))]
        );
        model.update(cx, |model, cx| {
            {
                let chat = model.chat.read(cx);
                // The panel still mirrors the open conversation, which did not move.
                assert_eq!(chat.selected_transport, ChatTransportKind::Api);
                assert_eq!(
                    chat.active_conversation_record().unwrap().transport,
                    ChatTransportKind::Api
                );
                assert_eq!(
                    chat.conversation_target("conversation-2"),
                    Some(claude(None, None))
                );
                assert!(!chat.is_busy("conversation-2"));
                assert!(!chat.target_deferred_for("conversation-2"));
            }
            let options = model.choice_options("chat-dock-target:conversation-2", cx);
            assert!(
                options
                    .iter()
                    .any(|choice| choice.value == "route:cli:claude" && choice.selected)
            );
            assert!(options.iter().any(|choice| choice.value == "model:"
                && choice.label == "Model · CLI default"
                && choice.selected));
        });
    }

    #[gpui::test]
    fn a_floating_target_chosen_during_a_reply_waits_for_that_reply(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model = floating_fixture(&backend, Some("streaming"), cx);
        model.update(cx, |model, cx| {
            assert!(model.chat.read(cx).is_streaming("conversation-2"));
            model.apply_choice("chat-dock-target:conversation-2", "route:cli:claude", cx);
            {
                let chat = model.chat.read(cx);
                assert!(chat.target_deferred_for("conversation-2"));
                assert!(!chat.is_retargeting("conversation-2"));
                // The window already shows the choice; the conversation keeps its target.
                assert_eq!(
                    chat.shown_target("conversation-2"),
                    Some(claude(None, None))
                );
                assert_eq!(
                    chat.conversation_target("conversation-2"),
                    Some(ChatExecutionTargetRequest::Api {
                        connection_id: "eligible".into()
                    })
                );
                // The open conversation is not replying and has nothing waiting.
                assert!(!chat.target_change_deferred);
            }
            // Going back to the stored route before the reply ends leaves nothing waiting.
            model.apply_choice("chat-dock-target:conversation-2", "route:api:eligible", cx);
            assert!(!model.chat.read(cx).target_deferred_for("conversation-2"));
            model.apply_choice("chat-dock-target:conversation-2", "route:cli:claude", cx);
            assert!(model.chat.read(cx).target_deferred_for("conversation-2"));
            // A reply that is still running does not release it.
            model.flush_deferred_chat_target(cx);
        });
        cx.run_until_parked();
        assert!(retargets(&backend).is_empty());

        model.update(cx, |model, cx| {
            model.chat.update(cx, |chat, _| {
                assert!(chat.apply_turn_snapshot(
                    "project-1",
                    "generation-2",
                    "conversation-2",
                    GetChatTurnSnapshotResponse {
                        message: second_message("completed", 2),
                        tool_calls: Vec::new(),
                    },
                ));
            });
            // Until the change lands, a message is not sent to the old target.
            model.send_chat_message_to("conversation-2".into(), "next question".into(), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend),
            [("conversation-2".to_string(), claude(None, None))]
        );
        assert!(backend.sent.lock().unwrap().is_empty());
        model.update(cx, |model, cx| {
            let chat = model.chat.read(cx);
            assert!(!chat.target_deferred_for("conversation-2"));
            assert_eq!(
                chat.conversation_target("conversation-2"),
                Some(claude(None, None))
            );
            assert_eq!(chat.selected_transport, ChatTransportKind::Api);
        });
    }

    fn cli_catalog(
        backend: CliBackend,
        models: &[&str],
    ) -> ikore_core::terminals::CliModelCatalogSnapshot {
        use ikore_core::terminals::{
            CliModelCatalogEntry, CliModelCatalogSnapshot, CliModelCatalogSource,
            CliModelCatalogState,
        };
        CliModelCatalogSnapshot {
            project_id: "project-1".into(),
            backend,
            adapter_contract_version: 2,
            state: CliModelCatalogState::Ready,
            source: CliModelCatalogSource::Cli,
            cli_version: None,
            diagnostic: None,
            refreshed_at: "now".into(),
            models: models
                .iter()
                .map(|id| CliModelCatalogEntry {
                    provider_id: None,
                    model_id: Some((*id).into()),
                    display_name: (*id).into(),
                    context_window: None,
                    input_cost_usd_per_million: None,
                    output_cost_usd_per_million: None,
                    capabilities: Vec::new(),
                    profiles: Vec::new(),
                    raw_metadata: Default::default(),
                })
                .collect(),
        }
    }

    #[gpui::test]
    fn choosing_a_model_keeps_the_route_in_use_and_a_new_route_keeps_the_model(
        cx: &mut TestAppContext,
    ) {
        use ikore_core::llm::{ModelIdentity, ModelVendor};
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        let named = |vendor, name: &str| ModelIdentity {
            vendor,
            model: name.into(),
        };
        let cli = |backend, model: &str| ChatExecutionTargetRequest::Cli {
            backend,
            model: Some(model.into()),
            model_profile: None,
        };
        // The open conversation is on the OpenAI key, whose default model is `gpt-4.1-mini`.
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, settled_snapshot());
            });
            model.agents.update(cx, |agents, _| {
                for catalog in [
                    cli_catalog(CliBackend::Codex, &["gpt-4.1-mini", "gpt-5"]),
                    cli_catalog(CliBackend::Claude, &["claude-sonnet-4-5"]),
                    cli_catalog(CliBackend::Opencode, &["anthropic/claude-sonnet-4-5"]),
                ] {
                    agents.model_catalogs.insert(catalog.backend, catalog);
                }
            });
            // The key and the Codex CLI both serve this model: the route in use stays.
            model.select_companion_model(&named(ModelVendor::OpenAi, "gpt-4.1-mini"), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend).last().map(|(_, target)| target.clone()),
            Some(ChatExecutionTargetRequest::Api {
                connection_id: "eligible".into()
            })
        );
        // Only the Codex CLI serves this one: the host moves the route to it.
        model.update(cx, |model, cx| {
            model.select_companion_model(&named(ModelVendor::OpenAi, "gpt-5"), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend).last().map(|(_, target)| target.clone()),
            Some(cli(CliBackend::Codex, "gpt-5"))
        );
        // A model no route lists changes nothing.
        let before = retargets(&backend).len();
        model.update(cx, |model, cx| {
            model.select_companion_model(&named(ModelVendor::Google, "gemini-2.5-pro"), cx);
        });
        cx.run_until_parked();
        assert_eq!(retargets(&backend).len(), before);

        model.update(cx, |model, cx| {
            model.select_companion_model(&named(ModelVendor::Anthropic, "claude-sonnet-4-5"), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend).last().map(|(_, target)| target.clone()),
            Some(cli(CliBackend::Claude, "claude-sonnet-4-5"))
        );
        // Another CLI that lists the same model under its own id keeps the model.
        model.update(cx, |model, cx| {
            model.apply_choice("chat-composer-route", "cli:opencode", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend).last().map(|(_, target)| target.clone()),
            Some(cli(CliBackend::Opencode, "anthropic/claude-sonnet-4-5"))
        );
        // One that does not list it starts from its own default.
        model.update(cx, |model, cx| {
            model.apply_choice("chat-composer-route", "cli:codex", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            retargets(&backend).last().map(|(_, target)| target.clone()),
            Some(ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Codex,
                model: None,
                model_profile: None,
            })
        );
    }

    #[gpui::test]
    fn starts_and_cancels_chat_turns_without_ipc(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                let mut hydration = snapshot("project-1", "history", 1);
                hydration.selected.as_mut().unwrap().messages[0].status = "completed".into();
                hydration.selected.as_mut().unwrap().messages[0].execution_id = None;
                chat.apply_hydration(generation, hydration);
            });
            model.chat_draft_input.update(cx, |input, cx| {
                input.set_value("Explain the architecture", cx)
            });
            model.send_chat_message(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend
                .sent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            &[("conversation-1".into(), "Explain the architecture".into())]
        );
        assert_eq!(
            backend.sent_targets.lock().unwrap().as_slice(),
            &[Some(ChatExecutionTargetRequest::Api {
                connection_id: "eligible".into(),
            })]
        );

        model.update(cx, |model, cx| model.cancel_chat_turn(cx));
        cx.run_until_parked();
        assert_eq!(
            backend
                .cancelled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            &["execution-started"]
        );
    }

    #[gpui::test]
    fn enter_sends_multiline_draft_once_and_queues_the_next_while_streaming(
        cx: &mut TestAppContext,
    ) {
        use gpui::{Focusable, px, size};
        cx.update(crate::text_input::register_text_input_keybindings);
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let (model, visual) = cx.add_window_view(|window, cx| {
            let mut model = AppModel::new_for_test_with_chat_backend(model_backend, cx);
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some("project-1".into())
            });
            model.select_view(crate::AppView::Chat, cx);
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                let mut hydration = snapshot("project-1", "history", 1);
                hydration.selected.as_mut().unwrap().messages[0].status = "completed".into();
                hydration.selected.as_mut().unwrap().messages[0].execution_id = None;
                chat.apply_hydration(generation, hydration);
            });
            model
                .chat_draft_input
                .read(cx)
                .focus_handle(cx)
                .focus(window);
            model
        });
        visual.simulate_resize(size(px(960.0), px(640.0)));
        visual.simulate_input("First line 👋");
        visual.simulate_keystrokes("shift-enter");
        visual.simulate_input("Second line");
        visual.run_until_parked();
        assert!(backend.sent.lock().unwrap().is_empty());
        visual.simulate_keystrokes("enter enter");
        visual.run_until_parked();
        assert_eq!(
            *backend.sent.lock().unwrap(),
            vec![("conversation-1".into(), "First line 👋\nSecond line".into())]
        );
        // The second Enter of the pair neither sent nor queued the message that was leaving.
        model.read_with(visual, |m, cx| {
            assert!(m.chat.read(cx).queued("conversation-1").is_empty());
        });
        // While the reply streams, Enter does not send: the draft waits in the queue (PD11).
        visual.simulate_input("Next draft");
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        model.read_with(visual, |m, cx| {
            assert_eq!(m.chat_draft_input.read(cx).value(), "");
            assert_eq!(m.chat.read(cx).queued("conversation-1"), ["Next draft"]);
        });
    }

    #[gpui::test]
    fn cancels_active_turn_without_mutating_provider_state(cx: &mut TestAppContext) {
        let backend = Arc::new(RecordingChatBackend::default());
        let model_backend: Arc<dyn ChatBackend> = backend.clone();
        let model = cx.new(|cx| AppModel::new_for_test_with_chat_backend(model_backend, cx));
        model.update(cx, |model, cx| {
            let generation = model
                .chat
                .update(cx, |chat, _| chat.begin_hydration("project-1".into(), None));
            model.chat.update(cx, |chat, _| {
                chat.apply_hydration(generation, snapshot("project-1", "", 0));
            });
            model.cancel_chat_turn(cx);
        });
        cx.run_until_parked();

        cx.read(|cx| {
            let chat = model.read(cx).chat.read(cx);
            assert_eq!(chat.connections.len(), 2);
            assert!(chat.connections[0].chat_eligible);
            assert!(!chat.connections[1].chat_eligible);
        });
        assert_eq!(
            backend
                .cancelled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            &["execution-1"]
        );
    }
}
