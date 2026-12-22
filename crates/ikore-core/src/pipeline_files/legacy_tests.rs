#![allow(
    clippy::unwrap_used,
    reason = "Conversion tests drive a temporary project and assert exact outcomes."
)]

use super::*;
use crate::custom_pipelines::{
    AgentStep, CustomPipelineView, GateStep, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
    StepAgent, StepTransport,
};
use crate::persistence_service::CreateProjectRequest;
use crate::pipeline_files::registry::ActivationState;

struct Fixture {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    service: PersistenceService,
    project: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let service = PersistenceService::initialize(dir.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    Fixture {
        _dir: dir,
        root,
        service,
        project,
    }
}

fn agent(id: &str, instructions: &str) -> PipelineStep {
    PipelineStep::Agent(AgentStep {
        id: id.into(),
        label: format!("Step {id}"),
        agent: StepAgent {
            transport: StepTransport::Cli,
            backend: Some("codex".into()),
            model: Some("gpt-5".into()),
            model_profile: None,
            thinking_level: "default".into(),
            api_route_id: None,
        },
        instructions: instructions.into(),
        output: StepOutput::Text,
        sky: None,
    })
}

impl Fixture {
    fn legacy(&self, name: &str, steps: Vec<PipelineStep>) -> CustomPipelineView {
        match self
            .service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: None,
                expected_version: None,
                name: name.into(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::DomainEvent {
                        event: crate::custom_pipelines::DomainEvent::NoteCaptured,
                        stage: None,
                    },
                    steps,
                },
                scope: None,
                parent_pipeline_id: None,
            })
            .unwrap()
        {
            SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
            SaveCustomPipelineOutcome::Invalid { errors } => panic!("{errors:?}"),
        }
    }

    fn legacy_state(&self, id: &str) -> String {
        self.service
            .connection()
            .unwrap()
            .query_row(
                "SELECT state FROM custom_pipeline_activations WHERE project_id=?1 AND pipeline_id=?2",
                params![self.project, id],
                |row| row.get(0),
            )
            .unwrap()
    }
}

#[test]
fn a_preview_changes_nothing_and_the_conversion_writes_exactly_it_with_one_source() {
    let f = fixture();
    let box_ = f.legacy(
        "Tidy notes",
        vec![
            agent("tidy", "Tidy the note."),
            agent(
                "tag",
                "Tag it. token=ghp_0123456789abcdefghijklmnopqrstuvwxyzAB",
            ),
        ],
    );
    let preview = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    assert_eq!(preview.pipeline_id, "tidy-notes");
    assert!(
        preview.unrepresentable.is_empty(),
        "{:?}",
        preview.unrepresentable
    );
    assert!(preview.redactions >= 1);
    assert!(
        !preview.yaml.contains("ghp_0123456789"),
        "the preview is sanitized"
    );
    assert!(
        preview
            .reaches
            .iter()
            .any(|line| line.contains("codex gpt-5"))
    );
    assert!(!f.root.join(".ikore").exists(), "a preview writes nothing");
    assert_eq!(f.legacy_state(&box_.id), "ready");

    let LegacyExportOutcome::Exported { definition } = f
        .service
        .export_legacy_pipeline(&f.project, &preview)
        .unwrap()
    else {
        panic!("the conversion succeeds");
    };
    let written = std::fs::read_to_string(f.root.join(".ikore/pipelines/tidy-notes.yaml")).unwrap();
    assert_eq!(written, preview.yaml);
    assert_eq!(definition.activation, ActivationState::Active);
    assert_eq!(definition.file.as_ref().unwrap().links.len(), 1);
    // The database box keeps its history but no longer answers the trigger here.
    assert_eq!(f.legacy_state(&box_.id), "needs_edit");
    assert_eq!(
        f.service
            .export_legacy_pipeline(&f.project, &preview)
            .unwrap(),
        LegacyExportOutcome::AlreadyExported {
            pipeline_id: "tidy-notes".into()
        }
    );

    // Undoing brings the box back and stops the file from starting on its own.
    f.service
        .restore_legacy_pipeline(&f.project, &box_.id)
        .unwrap();
    assert_eq!(f.legacy_state(&box_.id), "ready");
    assert_eq!(
        f.service
            .pipeline_definition(&f.project, "tidy-notes")
            .unwrap()
            .unwrap()
            .activation,
        ActivationState::Disabled
    );
}

#[test]
fn steps_without_a_safe_file_form_refuse_the_conversion() {
    let f = fixture();
    let box_ = f.legacy(
        "Gated",
        vec![
            agent("draft", "Draft."),
            PipelineStep::Gate(GateStep {
                id: "approve".into(),
                label: "Approve".into(),
                prompt: "Approve the draft.".into(),
            }),
        ],
    );
    let preview = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    assert_eq!(preview.unrepresentable.len(), 1);
    let LegacyExportOutcome::Refused { reasons } = f
        .service
        .export_legacy_pipeline(&f.project, &preview)
        .unwrap()
    else {
        panic!("a gate has no file form yet");
    };
    assert!(reasons[0].contains("Gate `approve`"));
    assert!(!f.root.join(".ikore").exists());
    assert_eq!(f.legacy_state(&box_.id), "ready");
}

#[test]
fn a_changed_pipeline_or_an_existing_file_is_never_overwritten() {
    let f = fixture();
    let box_ = f.legacy("Tidy notes", vec![agent("tidy", "Tidy the note.")]);
    let preview = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    // The developer edits the database pipeline after looking at the preview.
    let mut stale = preview.clone();
    stale.yaml_sha256 = "0".repeat(64);
    assert!(matches!(
        f.service
            .export_legacy_pipeline(&f.project, &stale)
            .unwrap(),
        LegacyExportOutcome::Refused { .. }
    ));
    // Someone writes the target file between the preview and the conversion.
    let path = f.root.join(".ikore/pipelines/tidy-notes.yaml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "mine").unwrap();
    let preview_now = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    assert_eq!(
        preview_now.pipeline_id, "tidy-notes-2",
        "the preview avoids a taken name"
    );
    std::fs::write(
        f.root.join(".ikore/pipelines/tidy-notes-2.yaml"),
        "also mine",
    )
    .unwrap();
    let LegacyExportOutcome::Refused { .. } = f
        .service
        .export_legacy_pipeline(&f.project, &preview_now)
        .unwrap()
    else {
        panic!("an existing file is never replaced");
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
    assert_eq!(f.legacy_state(&box_.id), "ready");
}

#[test]
fn a_crash_after_writing_the_file_is_finished_and_one_before_it_is_undone() {
    let f = fixture();
    let box_ = f.legacy("Tidy notes", vec![agent("tidy", "Tidy the note.")]);
    let preview = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    let record = |state: &str| {
        f.service
            .connection()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO legacy_pipeline_exports(project_id, legacy_pipeline_id,
                     pipeline_id, legacy_version, legacy_definition_json, yaml_sha256, state,
                     created_at, updated_at)
                 VALUES(?1, ?2, ?3, 1, '{}', ?4, ?5, 'x', 'x')",
                params![
                    f.project,
                    box_.id,
                    preview.pipeline_id,
                    preview.yaml_sha256,
                    state
                ],
            )
            .unwrap();
    };
    // The app died before the file landed: the box keeps running.
    record("planned");
    f.service.reconcile_legacy_exports().unwrap();
    assert_eq!(
        f.service
            .legacy_export_state(&f.project, &box_.id)
            .unwrap()
            .unwrap()
            .1,
        "abandoned"
    );
    assert_eq!(f.legacy_state(&box_.id), "ready");

    // The app died after writing the file: the switch is finished once.
    record("planned");
    let path = f.root.join(".ikore/pipelines/tidy-notes.yaml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &preview.yaml).unwrap();
    f.service.reconcile_legacy_exports().unwrap();
    f.service.reconcile_legacy_exports().unwrap();
    assert_eq!(
        f.service
            .legacy_export_state(&f.project, &box_.id)
            .unwrap()
            .unwrap()
            .1,
        "switched"
    );
    assert_eq!(f.legacy_state(&box_.id), "needs_edit");
    let listeners = crate::persistence_service::pipeline_engine::file_listeners(
        &f.service.connection().unwrap(),
        &f.project,
    )
    .unwrap();
    assert_eq!(listeners.len(), 1, "one source answers the trigger");
}

#[test]
fn the_box_gets_its_own_state_back_and_a_removed_box_is_not_restored() {
    let f = fixture();
    let box_ = f.legacy("Tidy notes", vec![agent("tidy", "Tidy the note.")]);
    let db = || f.service.connection().unwrap();
    // A box already waiting for an edit before the conversion.
    db().execute(
        "UPDATE custom_pipeline_activations SET state='needs_edit', needs_edit_reason='Model retired'
          WHERE project_id=?1 AND pipeline_id=?2",
        params![f.project, box_.id],
    )
    .unwrap();
    let preview = f
        .service
        .preview_legacy_export(&f.project, &box_.id)
        .unwrap();
    assert!(matches!(
        f.service
            .export_legacy_pipeline(&f.project, &preview)
            .unwrap(),
        LegacyExportOutcome::Exported { .. }
    ));
    f.service
        .restore_legacy_pipeline(&f.project, &box_.id)
        .unwrap();
    let reason: Option<String> = db()
        .query_row(
            "SELECT needs_edit_reason FROM custom_pipeline_activations
              WHERE project_id=?1 AND pipeline_id=?2",
            params![f.project, box_.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(f.legacy_state(&box_.id), "needs_edit");
    assert_eq!(
        reason.as_deref(),
        Some("Model retired"),
        "not made runnable"
    );

    // The app died between retiring the box and activating the file, and the file is gone:
    // the box answers again as before.
    let other = f.legacy("Other notes", vec![agent("tidy", "Tidy the note.")]);
    let preview = f
        .service
        .preview_legacy_export(&f.project, &other.id)
        .unwrap();
    db().execute(
        "INSERT INTO legacy_pipeline_exports(project_id, legacy_pipeline_id, pipeline_id,
             legacy_version, legacy_definition_json, yaml_sha256, state, created_at, updated_at)
         VALUES(?1, ?2, ?3, 1, '{}', ?4, 'planned', 'x', 'x')",
        params![
            f.project,
            other.id,
            preview.pipeline_id,
            preview.yaml_sha256
        ],
    )
    .unwrap();
    db().execute(
        "UPDATE custom_pipeline_activations SET state='needs_edit', needs_edit_reason=?3
          WHERE project_id=?1 AND pipeline_id=?2",
        params![
            f.project,
            other.id,
            format!("Converted to .ikore/pipelines/{}.yaml", preview.pipeline_id)
        ],
    )
    .unwrap();
    f.service.reconcile_legacy_exports().unwrap();
    assert_eq!(f.legacy_state(&other.id), "ready");

    // A box archived after its conversion cannot answer again: the file stays active.
    let third = f.legacy("Third notes", vec![agent("tidy", "Tidy the note.")]);
    let preview = f
        .service
        .preview_legacy_export(&f.project, &third.id)
        .unwrap();
    assert!(matches!(
        f.service
            .export_legacy_pipeline(&f.project, &preview)
            .unwrap(),
        LegacyExportOutcome::Exported { .. }
    ));
    db().execute(
        "UPDATE custom_pipelines SET archived=1 WHERE id=?1",
        [&third.id],
    )
    .unwrap();
    let refused = f
        .service
        .restore_legacy_pipeline(&f.project, &third.id)
        .unwrap_err();
    assert!(refused.to_string().contains("archived"), "{refused}");
    assert_eq!(
        f.service
            .pipeline_definition(&f.project, &preview.pipeline_id)
            .unwrap()
            .unwrap()
            .activation,
        ActivationState::Active
    );
}
