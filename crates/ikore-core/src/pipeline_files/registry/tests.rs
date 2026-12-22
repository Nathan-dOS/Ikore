#![allow(
    clippy::unwrap_used,
    reason = "Registry tests drive a temporary project and assert exact states."
)]

use super::*;
use crate::mediated_writes::Actor;
use crate::persistence_service::CreateProjectRequest;

const DOCS: &str = "\
schemaVersion: 1
name: Docs
agents:
  - id: writer
    instructions: Write the docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
    permissions:
      readFiles: {folders: [docs]}
      writeFiles: {folders: [docs], extensions: [md]}
input: {delivery: [writer], trigger: {kind: manual}}
";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    service: PersistenceService,
    project: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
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

impl Fixture {
    /// An edit made outside the app (a pull, another editor).
    fn write_externally(&self, id: &str, text: &str) {
        let path = self.root.join(definition_relative_path(id));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn resolve(&self, id: &str) -> Result<RunnableDefinition, NotRunnable> {
        self.service
            .resolve_runnable_pipeline(&self.project, id)
            .unwrap()
    }

    fn view(&self, id: &str) -> PipelineDefinitionView {
        self.service
            .pipeline_definition(&self.project, id)
            .unwrap()
            .unwrap()
    }

    fn activate(&self, id: &str) {
        let sha = self.view(id).content_sha256.unwrap();
        assert_eq!(
            self.service
                .activate_pipeline(&self.project, id, &sha)
                .unwrap(),
            DefinitionChangeOutcome::Applied
        );
    }
}

#[test]
fn pipeline_ids_are_stable_file_stems() {
    assert!(validate_pipeline_id("review-docs-2").is_ok());
    for bad in [
        "",
        "Review",
        "a_b",
        "-a",
        "a-",
        "a.b",
        "con",
        "com1",
        "lpt9",
        &"a".repeat(65),
    ] {
        assert!(validate_pipeline_id(bad).is_err(), "{bad}");
    }
    assert!(validate_pipeline_id("com10").is_ok());
}

#[test]
fn discovery_shows_a_definition_that_only_runs_after_local_activation() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    let views = f.service.scan_pipeline_definitions(&f.project).unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].state, DefinitionState::Valid);
    assert_eq!(views[0].activation, ActivationState::Inactive);
    assert_eq!(f.resolve("docs").unwrap_err(), NotRunnable::NotActivated);

    f.activate("docs");
    let runnable = f.resolve("docs").unwrap();
    assert_eq!(runnable.file.name, "Docs");
    assert_eq!(runnable.relative_path, ".ikore/pipelines/docs.yaml");
    assert_eq!(
        runnable.absolute_path.unwrap(),
        f.root.join(".ikore/pipelines/docs.yaml")
    );
}

#[test]
fn an_invalid_revision_never_runs_even_after_a_valid_one() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    f.activate("docs");
    let broken = DOCS.replacen(
        "      writeFiles:",
        "    permissions:\n      internet: true\n      writeFiles:",
        1,
    );
    f.write_externally("docs", &broken);
    let Err(NotRunnable::Invalid { problems }) = f.resolve("docs") else {
        panic!("an invalid revision must not run");
    };
    assert_eq!(problems[0].code, "pipeline_file.duplicate_key");
    assert_eq!(problems[0].line, Some(9));
    let view = f.view("docs");
    assert_eq!(view.state, DefinitionState::Invalid);
    assert!(view.file.is_none(), "no cached valid revision is offered");

    // Restoring the approved bytes makes it runnable again without a new confirmation.
    f.write_externally("docs", DOCS);
    assert!(f.resolve("docs").is_ok());
}

#[test]
fn a_widening_edit_waits_for_confirmation_and_a_narrowing_does_not() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    f.activate("docs");

    let narrower = DOCS.replacen(
        "writeFiles: {folders: [docs]",
        "writeFiles: {folders: [docs/api]",
        1,
    );
    f.write_externally("docs", &narrower);
    assert!(
        f.resolve("docs").is_ok(),
        "a narrowing needs no confirmation"
    );

    // A pull widens the trigger and a permission at once.
    let wider = narrower
        .replacen(
            "trigger: {kind: manual}",
            "trigger: {kind: default_event, event: pulsation_done}",
            1,
        )
        .replacen(
            "readFiles: {folders: [docs]}",
            "readFiles: {folders: [docs]}\n      internet: true",
            1,
        );
    f.write_externally("docs", &wider);
    let Err(NotRunnable::NeedsConfirmation { changes }) = f.resolve("docs") else {
        panic!("a widening must wait for the developer");
    };
    let widened: Vec<&str> = changes
        .iter()
        .filter(|change| change.widening)
        .map(|change| change.what.as_str())
        .collect();
    assert_eq!(widened, vec!["trigger", "internet"]);
    assert_eq!(
        f.view("docs").activation,
        ActivationState::NeedsConfirmation
    );

    // Confirming a revision the developer did not look at is refused.
    assert!(matches!(
        f.service
            .activate_pipeline(&f.project, "docs", &f.view("docs").approved_sha256.unwrap())
            .unwrap(),
        DefinitionChangeOutcome::Conflict { .. }
    ));
    f.activate("docs");
    assert!(f.resolve("docs").is_ok());

    // Going back to the narrower revision is a narrowing again.
    f.write_externally("docs", &narrower);
    assert!(f.resolve("docs").is_ok());
}

#[test]
fn saving_writes_atomically_over_the_opened_revision_and_never_writes_invalid_text() {
    let f = fixture();
    let save = |yaml: &str, expected: Option<String>| {
        f.service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: f.project.clone(),
                pipeline_id: "docs".into(),
                yaml: yaml.into(),
                expected_sha256: expected,
            })
            .unwrap()
    };
    let SavePipelineDefinitionOutcome::Saved { definition } = save(DOCS, None) else {
        panic!("a new definition saves");
    };
    let path = f.root.join(".ikore/pipelines/docs.yaml");
    assert_eq!(fs::read_to_string(&path).unwrap(), DOCS);
    assert_eq!(
        definition.activation,
        ActivationState::Inactive,
        "saving does not activate"
    );
    let first = definition.content_sha256.unwrap();

    // A second "new" save, or a save over a stale revision, is a conflict.
    assert!(matches!(
        save(DOCS, None),
        SavePipelineDefinitionOutcome::Conflict { .. }
    ));
    f.write_externally("docs", &DOCS.replacen("Write the docs.", "Write docs.", 1));
    let SavePipelineDefinitionOutcome::Conflict { actual_sha256 } = save(DOCS, Some(first.clone()))
    else {
        panic!("an external edit must be reconciled first");
    };
    assert_ne!(actual_sha256.as_deref(), Some(first.as_str()));

    // An invalid definition is refused whole and nothing is written.
    let on_disk = fs::read_to_string(&path).unwrap();
    let invalid = DOCS.replacen("schemaVersion: 1", "schemaVersion: 1\nschemaVersion: 1", 1);
    let SavePipelineDefinitionOutcome::Invalid { problems } = save(&invalid, actual_sha256.clone())
    else {
        panic!("invalid text must not be saved");
    };
    assert_eq!(problems[0].line, Some(2));
    assert_eq!(fs::read_to_string(&path).unwrap(), on_disk);

    // Saving an active pipeline approves the access the developer just wrote (F28-Q53).
    f.activate("docs");
    let wider = DOCS.replacen(
        "readFiles: {folders: [docs]}",
        "readFiles: {folders: [docs, src]}",
        1,
    );
    assert!(matches!(
        save(&wider, f.view("docs").content_sha256),
        SavePipelineDefinitionOutcome::Saved { .. }
    ));
    assert!(f.resolve("docs").is_ok());

    // A widening that arrived from outside (a pull) waits for its diff; an unrelated save made
    // afterwards in the app does not approve it.
    let pulled = wider.replacen(
        "readFiles: {folders: [docs, src]}",
        "readFiles: {folders: [docs, src, secrets]}",
        1,
    );
    f.write_externally("docs", &pulled);
    assert!(
        f.resolve("docs").is_err(),
        "a widening waits for confirmation"
    );
    assert_eq!(
        f.view("docs").activation,
        ActivationState::NeedsConfirmation
    );
    let typo = pulled.replacen("Write the docs.", "Write the documentation.", 1);
    assert!(matches!(
        save(&typo, f.view("docs").content_sha256),
        SavePipelineDefinitionOutcome::Saved { .. }
    ));
    assert_eq!(
        f.view("docs").activation,
        ActivationState::NeedsConfirmation
    );
    assert!(f.resolve("docs").is_err());
}

#[test]
fn removal_keeps_the_history_and_a_returning_file_needs_activation_again() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    f.activate("docs");
    f.service
        .rename_pipeline(&f.project, "docs", "My docs")
        .unwrap();
    let sha = f.view("docs").content_sha256.unwrap();
    assert!(matches!(
        f.service
            .remove_pipeline_definition(&f.project, "docs", "stale")
            .unwrap(),
        DefinitionChangeOutcome::Conflict { .. }
    ));
    assert_eq!(
        f.service
            .remove_pipeline_definition(&f.project, "docs", &sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
    assert!(!f.root.join(".ikore/pipelines/docs.yaml").exists());
    assert!(
        f.service
            .scan_pipeline_definitions(&f.project)
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.resolve("docs").unwrap_err(), NotRunnable::Missing);
    // The label history outlives the file.
    assert_eq!(
        f.service
            .search_pipelines_by_label(&f.project, "my docs")
            .unwrap()
            .len(),
        1
    );

    // The same bytes coming back (a pull, a restart) are a new discovery, not a resurrection.
    f.write_externally("docs", DOCS);
    assert_eq!(f.resolve("docs").unwrap_err(), NotRunnable::NotActivated);
    assert_eq!(f.view("docs").activation, ActivationState::Inactive);
}

#[test]
fn an_external_delete_leaves_the_definition_missing_until_it_returns() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    f.activate("docs");
    fs::remove_file(f.root.join(".ikore/pipelines/docs.yaml")).unwrap();
    let views = f.service.scan_pipeline_definitions(&f.project).unwrap();
    assert_eq!(views[0].state, DefinitionState::Missing);
    assert_eq!(f.resolve("docs").unwrap_err(), NotRunnable::Missing);
    // Another branch brought it back unchanged: the developer's activation still holds.
    f.write_externally("docs", DOCS);
    assert!(f.resolve("docs").is_ok());
}

#[test]
fn personal_labels_stay_in_the_app_and_old_names_stay_searchable() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    f.service.scan_pipeline_definitions(&f.project).unwrap();
    f.service
        .rename_pipeline(&f.project, "docs", "Night docs")
        .unwrap();
    f.service
        .rename_pipeline(&f.project, "docs", "Docs bot")
        .unwrap();
    assert_eq!(
        fs::read_to_string(f.root.join(".ikore/pipelines/docs.yaml")).unwrap(),
        DOCS
    );
    assert_eq!(f.view("docs").label.as_deref(), Some("Docs bot"));
    let found = f
        .service
        .search_pipelines_by_label(&f.project, "night")
        .unwrap();
    assert_eq!(
        found,
        vec![PipelineLabelMatch {
            pipeline_id: "docs".into(),
            label: "Docs bot".into(),
            previous: true,
        }]
    );
    assert!(f.service.rename_pipeline(&f.project, "ghost", "x").is_err());
    assert!(f.service.rename_pipeline(&f.project, "docs", " ").is_err());
}

#[test]
fn a_project_without_edit_permission_keeps_its_definitions_in_the_app() {
    let f = fixture();
    f.service
        .set_project_access_ceiling(
            &f.project,
            ProjectAccessCeiling {
                repository_edit: false,
                ..ProjectAccessCeiling::default()
            },
        )
        .unwrap();
    let outcome = f
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: f.project.clone(),
            pipeline_id: "docs".into(),
            yaml: DOCS.into(),
            expected_sha256: None,
        })
        .unwrap();
    let SavePipelineDefinitionOutcome::Saved { definition } = outcome else {
        panic!("the app keeps the definition");
    };
    assert_eq!(definition.storage, DefinitionStorage::App);
    assert!(
        !f.root.join(".ikore").exists(),
        "nothing is written to the repository"
    );
    f.activate("docs");
    let runnable = f.resolve("docs").unwrap();
    assert_eq!(runnable.storage, DefinitionStorage::App);
    assert!(runnable.absolute_path.is_none());
}

#[test]
fn an_agent_never_writes_a_pipeline_definition() {
    let f = fixture();
    let agent = Actor::agent("exec-1", "writer", "Writer", "1");
    for path in [".ikore/pipelines/docs.yaml", ".IKORE/Pipelines/docs.yaml"] {
        let error = f
            .service
            .read_for_write(&f.project, &agent, path)
            .err()
            .unwrap();
        assert!(error.to_string().contains("developer policy"), "{error}");
    }
}

#[test]
fn misnamed_files_and_ids_are_listed_as_invalid() {
    let f = fixture();
    f.write_externally("docs", DOCS);
    let dir = f.root.join(PIPELINES_DIR);
    fs::write(dir.join("Upper.yaml"), DOCS).unwrap();
    fs::write(dir.join("short.yml"), DOCS).unwrap();
    fs::write(dir.join("README.md"), "notes").unwrap();
    let views = f.service.scan_pipeline_definitions(&f.project).unwrap();
    let states: Vec<(&str, DefinitionState)> = views
        .iter()
        .map(|view| (view.pipeline_id.as_str(), view.state))
        .collect();
    assert_eq!(
        states,
        vec![
            ("Upper", DefinitionState::Invalid),
            ("docs", DefinitionState::Valid),
            ("short", DefinitionState::Invalid),
        ]
    );
}

fn git(root: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn another_branch_is_listed_read_only_and_never_runs() {
    let f = fixture();
    git(&f.root, &["init", "-q", "-b", "main"]);
    git(&f.root, &["config", "user.email", "test@example.invalid"]);
    git(&f.root, &["config", "user.name", "Test"]);
    fs::write(f.root.join("README.md"), "repo").unwrap();
    git(&f.root, &["add", "."]);
    git(&f.root, &["commit", "-q", "-m", "init"]);
    git(&f.root, &["checkout", "-q", "-b", "other"]);
    f.write_externally("docs", DOCS);
    git(&f.root, &["add", "."]);
    git(&f.root, &["commit", "-q", "-m", "pipeline"]);
    git(&f.root, &["checkout", "-q", "main"]);

    assert!(
        f.service
            .scan_pipeline_definitions(&f.project)
            .unwrap()
            .is_empty()
    );
    let other = f
        .service
        .branch_pipeline_definitions(&f.project, "other")
        .unwrap();
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].pipeline_id, "docs");
    assert!(other[0].problems.is_empty());
    assert_eq!(other[0].file.as_ref().unwrap().name, "Docs");
    // The active branch does not have it, so nothing can start it.
    assert_eq!(f.resolve("docs").unwrap_err(), NotRunnable::Missing);
    assert!(
        f.service
            .branch_pipeline_definitions(&f.project, "--upload-pack=x")
            .is_err()
    );
    // The branch name is recorded with what the active branch holds.
    f.write_externally("docs", DOCS);
    assert_eq!(f.view("docs").branch.as_deref(), Some("main"));
}

#[test]
fn a_command_approval_shows_the_commit_of_the_definition_never_an_unrelated_head() {
    let f = fixture();
    git(&f.root, &["init", "-q", "-b", "main"]);
    git(&f.root, &["config", "user.email", "test@example.invalid"]);
    git(&f.root, &["config", "user.name", "Test"]);
    f.write_externally("docs", DOCS);
    git(&f.root, &["add", "."]);
    git(&f.root, &["commit", "-q", "-m", "pipeline"]);
    let definition_commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&f.root)
        .output()
        .unwrap();
    let definition_commit = String::from_utf8(definition_commit.stdout)
        .unwrap()
        .trim()
        .to_owned();
    // A later commit that does not touch the definition.
    fs::write(f.root.join("README.md"), "later").unwrap();
    git(&f.root, &["add", "."]);
    git(&f.root, &["commit", "-q", "-m", "unrelated"]);
    let path = Path::new(".ikore/pipelines/docs.yaml");
    assert_eq!(
        crate::toolbox::approval::origin_commit(&f.root, Some(path)).as_deref(),
        Some(definition_commit.as_str())
    );
    // Pinned to the revision it runs: the committed file holds it, so the commit is shown.
    let committed = crate::orchestration::ContentSha256::of(&fs::read(f.root.join(path)).unwrap());
    assert_eq!(
        crate::toolbox::approval::origin_commit_pinned(&f.root, path, Some(committed.as_str()))
            .as_deref(),
        Some(definition_commit.as_str())
    );
    // An execution pinned to another revision (a local one the developer has since reverted)
    // shows no commit: none of them granted its commands.
    let other = crate::orchestration::ContentSha256::of(b"a revision never committed");
    assert_eq!(
        crate::toolbox::approval::origin_commit_pinned(&f.root, path, Some(other.as_str())),
        None
    );
    // A local, uncommitted edit of the definition has no commit to show.
    f.write_externally(
        "docs",
        &DOCS.replacen("Write the docs.", "Write more docs.", 1),
    );
    assert_eq!(
        crate::toolbox::approval::origin_commit(&f.root, Some(path)),
        None
    );
    // Nor does a definition that was never committed.
    f.write_externally("fresh", DOCS);
    assert_eq!(
        crate::toolbox::approval::origin_commit(
            &f.root,
            Some(Path::new(".ikore/pipelines/fresh.yaml"))
        ),
        None
    );
}
