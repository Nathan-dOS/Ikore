//! Feature 28 3E (`I57`, `N227`): the default `Notes` pipeline is the Notes runtime. One Scribe
//! call per structuring, recorded as a silent execution with no checkpoint, `NoteReady` once on
//! the first success and only to a listener, the developer's text kept before any model call,
//! one more answer for an invalid schema, and nothing called twice after a restart or a
//! redelivered event.

#![allow(
    clippy::unwrap_used,
    reason = "Notes pipeline tests drive the runtime with a scripted gateway."
)]

use super::*;
use crate::AppEventBus;
use crate::custom_pipelines::{
    AgentStep, CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, DomainEvent,
    PipelineStep, PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest, StepAgent,
    StepOutput, StepTransport,
};
use crate::llm::{
    ConnectionId, GatewayFuture, LlmGateway, LlmRequest, LlmResponse, LlmUsage, ProviderId, RouteId,
};
use crate::persistence_service::pipeline_defaults::NOTES;
use crate::persistence_service::{EnsureProjectForWorkspaceRequest, PersistenceService};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

const PORTUGUESE: &str = "O bot\u{e3}o de salvar some no modo escuro, precisa de mais contraste.";

fn reply() -> String {
    json!({
        "outputLanguage": "pt",
        "message": "Wrote the note.",
        "note": {
            "title": "Contraste do salvar",
            "summary": "One line that states the point.",
            "contentMarkdown": "- Key point\n- Expected impact",
            "tags": ["ui_ux"],
        }
    })
    .to_string()
}

/// Answers each call with the next reply (the last repeats), or waits forever when `hold`.
struct Gateway {
    replies: Mutex<Vec<String>>,
    calls: AtomicUsize,
    hold: bool,
}

impl Gateway {
    fn new(replies: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies),
            calls: AtomicUsize::new(0),
            hold: false,
        })
    }

    fn holding() -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            hold: true,
        })
    }
}

impl LlmGateway for Gateway {
    fn execute<'a>(
        &'a self,
        request: &'a LlmRequest,
        cancellation: &'a CancellationToken,
    ) -> GatewayFuture<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.hold {
                cancellation.cancelled().await;
                return Err(crate::llm::LlmError::new(
                    crate::llm::LlmErrorKind::Cancelled,
                    "closed",
                ));
            }
            let content = {
                let mut replies = self.replies.lock().unwrap();
                if replies.len() > 1 {
                    replies.remove(0)
                } else {
                    replies.first().cloned().unwrap_or_default()
                }
            };
            Ok(LlmResponse {
                execution_id: request.execution_id.clone(),
                generation_id: request.generation_id.clone(),
                route_id: RouteId::new("fixture"),
                connection_id: ConnectionId::new("fixture"),
                provider_id: ProviderId::new("fixture"),
                model: "fixture".into(),
                request_payload: json!({}),
                response_payload: json!({}),
                content,
                usage: LlmUsage::default(),
                finish_reason: None,
                estimated_cost_usd: None,
            })
        })
    }
}

struct Fixture {
    persistence: PersistenceService,
    project: String,
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
}

/// A repository pipeline of the project that starts when a note is ready.
const AFTER_NOTE: &str = "\
schemaVersion: 1
name: After note
agents:
  - {id: reader, instructions: Read the note., agent: {transport: cli, backend: codex, model: gpt-5}}
input: {delivery: [reader], trigger: {kind: domain_event, event: note_ready}}
";

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let persistence = PersistenceService::initialize(data.path()).unwrap();
        let project = persistence
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: workspace.path().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        Self {
            _data: data,
            workspace,
            persistence,
            project,
        }
    }

    fn runtime(&self, gateway: Arc<dyn LlmGateway>) -> Arc<NoteScribeRuntime> {
        let mut runtime = NoteScribeRuntime::new(
            self.persistence.clone(),
            Arc::new(AppEventBus::default()),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        runtime.gateway_override = Some(gateway);
        Arc::new(runtime)
    }

    fn capture(&self, runtime: &Arc<NoteScribeRuntime>) -> CompanionNote {
        runtime
            .capture(CaptureNoteRequest {
                project_id: self.project.clone(),
                request_id: "capture-1".into(),
                raw_input: PORTUGUESE.into(),
                source_type: NoteSource::Text,
            })
            .unwrap()
    }

    fn note(&self, id: &str) -> CompanionNote {
        CompanionNotesService::new(self.persistence.clone())
            .get(&self.project, id)
            .unwrap()
    }

    fn count(&self, sql: &str) -> i64 {
        self.persistence
            .connection()
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    /// The Notes executions: status and the silent flag of the pinned definition.
    fn executions(&self) -> Vec<(String, bool)> {
        self.persistence
            .connection()
            .unwrap()
            .prepare(
                "SELECT status, json_extract(definition_json, '$.silent') FROM pipeline_executions
                  WHERE pipeline_id=?1 ORDER BY created_at",
            )
            .unwrap()
            .query_map([NOTES], |row| {
                Ok((row.get(0)?, row.get::<_, Option<bool>>(1)?.unwrap_or(false)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Activates `after-note`, which listens to `NoteReady` (`N227`).
    fn listen_to_ready_notes(&self) {
        let path =
            self.workspace
                .path()
                .join(crate::pipeline_files::registry::definition_relative_path(
                    "after-note",
                ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, AFTER_NOTE).unwrap();
        let sha = self
            .persistence
            .pipeline_definition(&self.project, "after-note")
            .unwrap()
            .unwrap()
            .content_sha256
            .unwrap();
        self.persistence
            .activate_pipeline(&self.project, "after-note", &sha)
            .unwrap();
    }

    fn ready_listener_runs(&self) -> i64 {
        self.count("SELECT count(*) FROM pipeline_executions WHERE pipeline_id='after-note'")
    }

    fn listen(&self, event: DomainEvent) {
        let saved = self
            .persistence
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: None,
                expected_version: None,
                name: format!("Listens to {}", event.as_str()),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                    trigger: PipelineTrigger::DomainEvent { event, stage: None },
                    steps: vec![PipelineStep::Agent(AgentStep {
                        id: "listen".into(),
                        label: "Listen".into(),
                        agent: StepAgent {
                            transport: StepTransport::Cli,
                            backend: Some("claude".into()),
                            model: Some("haiku".into()),
                            model_profile: None,
                            thinking_level: "default".into(),
                            api_route_id: None,
                        },
                        instructions: "Read the note.".into(),
                        output: StepOutput::Text,
                        sky: None,
                    })],
                },
                scope: Some("project".into()),
                parent_pipeline_id: None,
            })
            .unwrap();
        assert!(matches!(saved, SaveCustomPipelineOutcome::Saved { .. }));
    }
}

#[tokio::test]
async fn a_note_calls_the_scribe_once_and_sends_note_ready_once_to_a_listener() {
    let f = Fixture::new();
    f.listen_to_ready_notes();
    let gateway = Gateway::new(vec![reply()]);
    let runtime = f.runtime(gateway.clone());
    let note = f.capture(&runtime);
    // The developer's text is the note before the Scribe answers (ADR-029 I1).
    assert_eq!(note.raw_input, PORTUGUESE);
    runtime.wait_for_idle().await;
    let note = f.note(&note.id);
    assert_eq!(note.status, NoteStatus::Ready);
    assert_eq!(note.output_language.as_deref(), Some("pt"));
    // No Feature 27 template structures it a second time (`N230`).
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.ready_listener_runs(),
        1,
        "NoteReady reached its listener once"
    );
    assert_eq!(f.persistence.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 1);
    assert_eq!(f.executions(), [("completed".to_owned(), true)]);
    // Silent, without a checkpoint or anything that calls the developer (`N227`).
    assert_eq!(f.count("SELECT count(*) FROM pipeline_checkpoints"), 0);
    assert_eq!(f.count("SELECT count(*) FROM pipeline_notifications"), 0);
    assert_eq!(f.count("SELECT count(*) FROM domain_trigger_outbox"), 0);

    // A refinement keeps the note ready: no second NoteReady.
    let turn = runtime
        .refine(
            &f.project,
            &note.id,
            note.revision,
            "refine-1",
            "Mais curto.",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    assert!(!turn.is_empty());
    assert_eq!(f.ready_listener_runs(), 1);
    assert_eq!(f.executions().len(), 2, "each Scribe turn is one execution");
}

#[tokio::test]
async fn without_a_listener_note_ready_is_not_even_queued() {
    let f = Fixture::new();
    let runtime = f.runtime(Gateway::new(vec![reply()]));
    f.capture(&runtime);
    runtime.wait_for_idle().await;
    assert_eq!(f.count("SELECT count(*) FROM domain_trigger_outbox"), 0);
    assert_eq!(
        f.count("SELECT count(*) FROM pipeline_executions WHERE pipeline_id <> 'builtin:notes'"),
        0
    );
}

#[tokio::test]
async fn an_invalid_schema_gets_one_more_answer_then_keeps_the_text_as_a_recoverable_failure() {
    let f = Fixture::new();
    f.listen_to_ready_notes();
    let gateway = Gateway::new(vec!["not json".into()]);
    let runtime = f.runtime(gateway.clone());
    let note = f.capture(&runtime);
    runtime.wait_for_idle().await;
    assert_eq!(
        gateway.calls.load(Ordering::SeqCst),
        2,
        "one more answer (`N214`)"
    );
    let note = f.note(&note.id);
    assert_eq!(note.status, NoteStatus::Failed);
    assert_eq!(note.raw_input, PORTUGUESE, "the text is kept for a retry");
    assert_eq!(f.executions(), [("failed".to_owned(), true)]);
    // Never a pipeline checkpoint, never a NoteReady.
    assert_eq!(f.count("SELECT count(*) FROM pipeline_checkpoints"), 0);
    assert_eq!(f.ready_listener_runs(), 0);

    // The retry structures it, and that first success sends NoteReady.
    let retried = f.runtime(Gateway::new(vec![reply()]));
    retried
        .retry_structure(&f.project, &note.id, note.revision, "retry-1")
        .unwrap();
    retried.wait_for_idle().await;
    assert_eq!(f.note(&note.id).status, NoteStatus::Ready);
    assert_eq!(f.ready_listener_runs(), 1);
}

#[tokio::test]
async fn a_restart_ends_the_turn_once_and_a_redelivered_event_calls_nothing() {
    let f = Fixture::new();
    f.listen(DomainEvent::NoteCaptured);
    let gateway = Gateway::holding();
    let runtime = f.runtime(gateway.clone());
    let note = f.capture(&runtime);
    for _ in 0..200 {
        if gateway.calls.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // The app closes without settling the turn; it opens again, twice.
    std::mem::forget(runtime);
    let _reopened = f.runtime(Gateway::new(vec![reply()]));
    let _again = f.runtime(Gateway::new(vec![reply()]));
    let stored = f.note(&note.id);
    assert_eq!(stored.status, NoteStatus::Failed);
    assert_eq!(stored.raw_input, PORTUGUESE);
    assert_eq!(f.executions(), [("failed".to_owned(), true)]);

    // The note's event is delivered twice: the listener runs once and the Scribe is not called.
    assert_eq!(f.persistence.dispatch_domain_triggers().unwrap(), 1);
    f.persistence
        .connection()
        .unwrap()
        .execute("UPDATE domain_trigger_outbox SET state='pending'", [])
        .unwrap();
    assert_eq!(f.persistence.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn notes_cannot_be_turned_off_and_needs_no_sky() {
    let f = Fixture::new();
    assert!(
        f.persistence
            .set_default_pipeline_enabled(&f.project, NOTES, false)
            .is_err()
    );
    let notes = f
        .persistence
        .default_pipelines(&f.project)
        .unwrap()
        .into_iter()
        .find(|view| view.pipeline_id == NOTES)
        .unwrap();
    assert!(notes.enabled);
    assert!(notes.file.agents[0].permissions.sky.is_none());
}

#[test]
fn a_feature_27_box_cannot_listen_to_note_ready() {
    let f = Fixture::new();
    let outcome = f
        .persistence
        .save_custom_pipeline(SaveCustomPipelineRequest {
            project_id: f.project.clone(),
            pipeline_id: None,
            expected_version: None,
            name: "Never starts".into(),
            description: String::new(),
            definition: CustomPipelineDefinitionV1 {
                schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                trigger: PipelineTrigger::DomainEvent {
                    event: DomainEvent::NoteReady,
                    stage: None,
                },
                steps: Vec::new(),
            },
            scope: Some("project".into()),
            parent_pipeline_id: None,
        })
        .unwrap();
    let SaveCustomPipelineOutcome::Invalid { errors } = outcome else {
        panic!("a box listening to NoteReady would never start");
    };
    assert!(errors.iter().any(|error| error.code == "trigger_file_only"));
}

#[tokio::test]
async fn a_first_invalid_answer_gets_the_one_more_answer_and_the_note_becomes_ready() {
    let f = Fixture::new();
    f.listen_to_ready_notes();
    let gateway = Gateway::new(vec!["{\"not\": \"a note\"}".into(), reply()]);
    let runtime = f.runtime(gateway.clone());
    let note = f.capture(&runtime);
    runtime.wait_for_idle().await;
    assert_eq!(gateway.calls.load(Ordering::SeqCst), 2);
    let note = f.note(&note.id);
    assert_eq!(note.status, NoteStatus::Ready);
    assert_eq!(note.raw_input, PORTUGUESE);
    assert_eq!(f.executions(), [("completed".to_owned(), true)]);
    assert_eq!(f.ready_listener_runs(), 1);
}
