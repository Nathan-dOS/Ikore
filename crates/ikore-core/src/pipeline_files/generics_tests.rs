#![allow(
    clippy::unwrap_used,
    reason = "Generic agent tests drive temporary projects and assert exact outcomes."
)]

use super::*;
use crate::host::policy::JobOrigin;
use crate::persistence_service::CreateProjectRequest;
use crate::pipeline_files::execution::{
    ExecutionTrigger, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::{ActivationState, ProjectAccessCeiling};

const BASE: &str = "\
schemaVersion: 1
name: Docs
agents:
  - {id: lead, instructions: Lead., agent: {transport: cli, backend: codex, model: gpt-5}}
input: {delivery: [lead], trigger: {kind: manual}}
";

struct Project {
    root: std::path::PathBuf,
    id: String,
}

struct Fixture {
    service: PersistenceService,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(dir.path()).unwrap();
        Self { _dir: dir, service }
    }

    fn project(&self, name: &str) -> Project {
        let root = self._dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let id = self
            .service
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some(name.into()),
            })
            .unwrap()
            .project
            .id;
        let saved = self
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: id.clone(),
                pipeline_id: "docs".into(),
                yaml: BASE.into(),
                expected_sha256: None,
            })
            .unwrap();
        let SavePipelineDefinitionOutcome::Saved { definition } = saved else {
            panic!("{saved:?}");
        };
        self.service
            .activate_pipeline(&id, "docs", definition.content_sha256.as_deref().unwrap())
            .unwrap();
        Project { root, id }
    }

    fn sha(&self, project: &Project) -> Option<String> {
        self.service
            .pipeline_definition(&project.id, "docs")
            .unwrap()
            .unwrap()
            .content_sha256
    }

    fn block(&self, project: &Project, agent: &str) -> AgentBlockV1 {
        self.service
            .pipeline_definition(&project.id, "docs")
            .unwrap()
            .unwrap()
            .file
            .unwrap()
            .agents
            .into_iter()
            .find(|block| block.id.as_str() == agent)
            .unwrap()
    }

    fn add(&self, project: &Project, generic: &str) -> AddGenericOutcome {
        self.service
            .add_generic_agent_to_pipeline(AddGenericRequest {
                project_id: project.id.clone(),
                pipeline_id: "docs".into(),
                generic_id: generic.into(),
                agent_id: "reviewer".into(),
                expected_sha256: self.sha(project),
                allow_reformat: true,
            })
            .unwrap()
    }
}

fn reviewer() -> AgentBlockV1 {
    serde_json::from_value(serde_json::json!({
        "id": "reviewer",
        "instructions": "Review the docs.",
        "agent": {"transport": "cli", "backend": "codex", "model": "gpt-5"},
        "permissions": {"readFiles": {"folders": ["docs"]}, "writeFiles": {"folders": ["notes"]}}
    }))
    .unwrap()
}

#[test]
fn a_generic_agent_belongs_to_the_app_and_enters_a_stricter_project_reduced() {
    let f = Fixture::new();
    let generic = f
        .service
        .create_generic_agent("Reviewer", reviewer())
        .unwrap()
        .unwrap();
    let open = f.project("open");
    let strict = f.project("strict");
    f.service
        .set_project_access_ceiling(
            &strict.id,
            ProjectAccessCeiling {
                repository_edit: true,
                run_commands: true,
                internet: true,
                external_mcp: true,
            },
        )
        .unwrap();
    // The same generic serves both projects (N32).
    assert!(matches!(
        f.add(&open, &generic.id),
        AddGenericOutcome::Added { .. }
    ));
    f.service
        .set_project_access_ceiling(
            &strict.id,
            ProjectAccessCeiling {
                repository_edit: true,
                run_commands: false,
                internet: false,
                external_mcp: false,
            },
        )
        .unwrap();
    let mut with_command = reviewer();
    with_command.permissions.run_commands =
        vec![ikore_contracts::pipeline_file::AllowedCommandV1 {
            executable: "cargo".into(),
            args: vec!["test".into()],
        }];
    let commanding = f
        .service
        .create_generic_agent("Tester", with_command)
        .unwrap()
        .unwrap();
    let AddGenericOutcome::Added { reduced, .. } = f.add(&strict, &commanding.id) else {
        panic!("the generic enters with reduced permissions");
    };
    assert_eq!(
        reduced,
        ["running commands"],
        "N40 warns about what was removed"
    );
    assert!(
        f.block(&strict, "reviewer")
            .permissions
            .run_commands
            .is_empty()
    );
    assert!(
        std::fs::read_to_string(strict.root.join(".ikore/pipelines/docs.yaml"))
            .unwrap()
            .contains("reviewer")
    );
    // An invalid block never becomes a generic.
    let mut broken = reviewer();
    broken.instructions = " ".into();
    assert!(
        f.service
            .create_generic_agent("Broken", broken)
            .unwrap()
            .is_err()
    );
}

#[test]
fn editing_the_generic_reaches_linked_pipelines_and_spares_the_one_edited_locally() {
    let f = Fixture::new();
    let generic = f
        .service
        .create_generic_agent("Reviewer", reviewer())
        .unwrap()
        .unwrap();
    let first = f.project("first");
    let second = f.project("second");
    f.add(&first, &generic.id);
    f.add(&second, &generic.id);
    // The second project edits its block: it is that pipeline's agent now (N12).
    let mut own = f.block(&second, "reviewer");
    own.instructions = "Review only the API docs.".into();
    let mut file = f
        .service
        .pipeline_definition(&second.id, "docs")
        .unwrap()
        .unwrap()
        .file
        .unwrap();
    file.agents[1] = own;
    let SavePipelineDefinitionOutcome::Saved { .. } = f
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: second.id.clone(),
            pipeline_id: "docs".into(),
            yaml: serde_yaml::to_string(&file).unwrap(),
            expected_sha256: f.sha(&second),
        })
        .unwrap()
    else {
        panic!("local edit saves");
    };

    // Before saving, the app lists who the edit reaches (N68).
    let uses = f.service.generic_agent_uses(&generic.id).unwrap();
    let linked: Vec<(bool, &str)> = uses
        .iter()
        .map(|usage| {
            (
                usage.linked,
                if usage.project_id == first.id {
                    "first"
                } else {
                    "second"
                },
            )
        })
        .collect();
    assert!(
        linked.contains(&(true, "first")) && linked.contains(&(false, "second")),
        "{linked:?}"
    );

    // The edit adds the internet: the first pipeline gets it, and waits for confirmation.
    let mut wider = reviewer();
    wider.instructions = "Review the docs and their links.".into();
    wider.permissions.internet = true;
    let GenericAgentSaved::Saved {
        updated,
        kept,
        generic: saved,
    } = f
        .service
        .update_generic_agent(&generic.id, 1, wider)
        .unwrap()
    else {
        panic!("the generic saves");
    };
    assert_eq!(saved.version, 2);
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].project_id, first.id);
    assert_eq!(kept.len(), 1);
    assert_eq!(
        f.block(&first, "reviewer").instructions,
        "Review the docs and their links."
    );
    assert_eq!(
        f.block(&second, "reviewer").instructions,
        "Review only the API docs."
    );
    let view = f
        .service
        .pipeline_definition(&first.id, "docs")
        .unwrap()
        .unwrap();
    assert_eq!(
        view.activation,
        ActivationState::NeedsConfirmation,
        "F28-Q47"
    );
    // A stale editor of the generic is refused.
    assert!(matches!(
        f.service
            .update_generic_agent(&generic.id, 1, reviewer())
            .unwrap(),
        GenericAgentSaved::Conflict { actual_version: 2 }
    ));
}

#[test]
fn a_forbidden_model_waits_for_a_permitted_choice_with_a_suggestion() {
    let f = Fixture::new();
    let project = f.project("models");
    f.service
        .set_project_allowed_models(&project.id, &[(CliBackend::Codex, "gpt-5.6-luna".into())])
        .unwrap();
    let generic = f
        .service
        .create_generic_agent("Reviewer", reviewer())
        .unwrap()
        .unwrap();
    let AddGenericOutcome::Added { model, .. } = f.add(&project, &generic.id) else {
        panic!("a forbidden model still enters");
    };
    assert_eq!(
        model,
        ModelGate::NeedsChoice {
            backend: Some("codex".into()),
            model: Some("gpt-5".into()),
            suggested: Some(("codex".into(), "gpt-5.6-luna".into())),
        }
    );
    // The lead also uses a forbidden model; choose for it so only the reviewer waits.
    f.service
        .choose_agent_model(&project.id, "docs", "lead", "codex", "gpt-5.6-luna")
        .unwrap();
    let mut file = f
        .service
        .pipeline_definition(&project.id, "docs")
        .unwrap()
        .unwrap()
        .file
        .unwrap();
    file.links
        .push(ikore_contracts::pipeline_file::AgentLinkV1 {
            from: file.agents[0].id.clone(),
            to: file.agents[1].id.clone(),
            kind: ikore_contracts::pipeline_file::LinkKind::Forward,
            artifact: None,
        });
    f.service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project.id.clone(),
            pipeline_id: "docs".into(),
            yaml: serde_yaml::to_string(&file).unwrap(),
            expected_sha256: f.sha(&project),
        })
        .unwrap();
    let StartPipelineOutcome::Started { execution_id, .. } = f
        .service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: project.id.clone(),
            pipeline_id: "docs".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: None,
        })
        .unwrap()
    else {
        panic!("the pipeline starts");
    };
    let lead = f.service.claim_next_pipeline_node().unwrap().unwrap();
    assert_eq!(
        lead.agent.agent.model.as_deref(),
        Some("gpt-5.6-luna"),
        "the chosen model runs"
    );
    f.service
        .finish_pipeline_node(
            &lead,
            super::super::pipeline_engine::NodeAnswer::Answered {
                raw: "Led.".into(),
                terminal_run_id: None,
            },
            false,
        )
        .unwrap();
    f.service.disk_finished(&lead.slot_token).unwrap();
    assert!(
        f.service.claim_next_pipeline_node().unwrap().is_none(),
        "the reviewer waits for a permitted model"
    );
    assert!(
        f.service
            .choose_agent_model(&project.id, "docs", "reviewer", "codex", "gpt-5")
            .is_err()
    );
    f.service
        .choose_agent_model(&project.id, "docs", "reviewer", "codex", "gpt-5.6-luna")
        .unwrap();
    let reviewer = f.service.claim_next_pipeline_node().unwrap().unwrap();
    assert_eq!(reviewer.execution_id, execution_id);
    assert_eq!(reviewer.agent.agent.model.as_deref(), Some("gpt-5.6-luna"));
    // The file keeps the written model: the choice is local.
    assert_eq!(
        f.block(&project, "reviewer").agent.model.as_deref(),
        Some("gpt-5")
    );
}

#[test]
fn a_commented_file_is_never_rewritten_without_the_developer_accepting_it() {
    let f = Fixture::new();
    let generic = f
        .service
        .create_generic_agent("Reviewer", reviewer())
        .unwrap()
        .unwrap();
    let project = f.project("commented");
    let path = project.root.join(".ikore/pipelines/docs.yaml");
    let commented = format!("# Keep the lead first: it plans for the others.\n{BASE}");
    std::fs::write(&path, &commented).unwrap();
    // The registry sees the new text; its access did not change, so it stays active.
    let sha = f.sha(&project);
    let add = |allow_reformat: bool| {
        f.service
            .add_generic_agent_to_pipeline(AddGenericRequest {
                project_id: project.id.clone(),
                pipeline_id: "docs".into(),
                generic_id: generic.id.clone(),
                agent_id: "reviewer".into(),
                expected_sha256: f.sha(&project),
                allow_reformat,
            })
            .unwrap()
    };
    let AddGenericOutcome::WouldReformat { yaml } = add(false) else {
        panic!("the comment would be lost");
    };
    assert!(!yaml.contains("Keep the lead first"));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        commented,
        "nothing written"
    );
    assert_eq!(f.sha(&project), sha);

    // Once added (accepted), the file is in the app's layout; a comment written afterwards
    // keeps an automatic update of the generic from rewriting it.
    assert!(matches!(add(true), AddGenericOutcome::Added { .. }));
    let laid_out = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("# Reviewed by hand.\n{laid_out}")).unwrap();
    f.sha(&project);
    let mut wider = reviewer();
    wider.instructions = "Review the docs and the notes.".into();
    let GenericAgentSaved::Saved { updated, kept, .. } = f
        .service
        .update_generic_agent(&generic.id, 1, wider)
        .unwrap()
    else {
        panic!("the generic saves");
    };
    assert!(updated.is_empty());
    assert_eq!(kept.len(), 1);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# Reviewed by hand.")
    );
}
