#![allow(
    clippy::unwrap_used,
    reason = "The tests write rows by hand and fail at once when a fixture is wrong"
)]

use rusqlite::params;

use super::*;
use crate::persistence_service::EnsureProjectForWorkspaceRequest;

struct Fixture {
    _data: tempfile::TempDir,
    folders: Vec<tempfile::TempDir>,
    service: PersistenceService,
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        Self {
            _data: data,
            folders: Vec::new(),
            service,
        }
    }

    fn project(&mut self, name: &str) -> String {
        let folder = tempfile::tempdir().unwrap();
        let id = self
            .service
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: folder.path().to_string_lossy().into_owned(),
                preferred_name: Some(name.into()),
            })
            .unwrap()
            .project
            .id;
        self.folders.push(folder);
        id
    }

    fn sql(&self, sql: &str, params: impl rusqlite::Params) {
        self.service
            .connection()
            .unwrap()
            .execute(sql, params)
            .unwrap();
    }

    fn run(&self, project: &str, id: &str, ended: &str) {
        self.sql(
            "INSERT INTO pipeline_executions(id, project_id, pipeline_id, storage, relative_path,
                 branch, content_sha256, definition_json, trigger_kind, origin, status, created_at,
                 updated_at, finished_at)
             VALUES(?1, ?2, 'docs', 'repository', 'x', 'main', 'sha', '{\"name\":\"Docs\",
                    \"agents\":[]}', 'manual', 'developer', 'completed', '2026-12-22T10:00:00Z',
                    ?3, ?3)",
            params![id, project, ended],
        );
    }

    fn write(&self, project: &str, run: &str, path: &str, change: (&str, &str), author: &str) {
        self.sql(
            "INSERT INTO write_history(project, execution, author_kind, path, before_hash,
                 after_hash, state, written_at)
             VALUES(?1, ?2, ?5, ?3, ?4, ?6, 'applied', '2026-12-22T10:01:00Z')",
            params![project, run, path, change.0, author, change.1],
        );
    }

    fn tokens(&self, project: Option<&str>, unit: &str, at: &str, input: i64, output: i64) {
        self.sql(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id,
                 transport, provider_id, requested_model, input_tokens, output_tokens, quality,
                 started_at, updated_at)
             VALUES('chat', 's', ?1, ?2, 'api', 'p', 'sonnet 5.5', ?4, ?5, 'complete', ?3, ?3)",
            params![unit, project, at, input, output],
        );
    }

    fn read(&self) -> HomeReading {
        self.service
            .home_reading(&HomeQuery {
                runs_since: "2026-12-10T00:00:00Z".into(),
                files_since_ms: chrono::DateTime::parse_from_rfc3339("2026-12-22T12:00:00Z")
                    .unwrap()
                    .timestamp_millis(),
                usage_days: (17..24)
                    .map(|day| (format!("2026-12-{day}"), format!("2026-12-{day}T03:00:00Z")))
                    .collect(),
                most_runs: 100,
            })
            .unwrap()
    }
}

#[test]
fn every_project_is_read_at_once_with_its_runs_and_its_branch() {
    let mut fixture = Fixture::new();
    let shop = fixture.project("shop");
    let app = fixture.project("App");
    let archived = fixture.project("old");
    fixture.sql(
        "UPDATE projects SET is_archived = 1 WHERE id = ?1",
        [&archived],
    );
    fixture.run(&shop, "run-1", "2026-12-22T13:00:00Z");

    // One folder is on a branch with a slash, the other is a worktree at a commit.
    let git = fixture.folders[0].path().join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/feat/zoom\n").unwrap();
    let linked = fixture.folders[1].path().join("kept/worktrees/app");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(linked.join("HEAD"), format!("{}\n", "ab12".repeat(10))).unwrap();
    std::fs::write(
        fixture.folders[1].path().join(".git"),
        "gitdir: kept/worktrees/app\n",
    )
    .unwrap();

    let read = fixture.read();
    let names: Vec<_> = read.projects.iter().map(|found| &*found.name).collect();
    assert_eq!(names, ["App", "shop"], "by name, without the archived one");
    assert_eq!(read.projects[0].id, app);
    assert_eq!(read.projects[0].branch.as_deref(), Some("ab12ab1"));
    assert!(read.projects[0].history.runs.is_empty());
    assert_eq!(read.projects[1].branch.as_deref(), Some("feat/zoom"));
    assert_eq!(read.projects[1].history.runs[0].id, "run-1");
    assert!(read.unread.is_empty());
}

#[test]
fn a_folder_outside_git_has_no_branch() {
    let mut fixture = Fixture::new();
    fixture.project("notes");
    assert_eq!(fixture.read().projects[0].branch, None);
}

#[test]
fn only_what_a_run_really_changed_since_then_is_named() {
    let mut fixture = Fixture::new();
    let project = fixture.project("shop");
    fixture.run(&project, "late", "2026-12-22T13:00:00Z");
    fixture.run(&project, "early", "2026-12-22T11:00:00Z");
    fixture.run(&project, "undone", "2026-12-22T14:00:00Z");
    let write = |run: &str, path: &str, change, author| {
        fixture.write(&project, run, path, change, author);
    };
    write("late", r"docs\api.md", ("a", "b"), "agent");
    write("late", "docs/api.md", ("b", "c"), "agent");
    write("late", "README.md", ("a", "b"), "agent");
    write("late", "mine.md", ("a", "b"), "developer");
    write("early", "docs/old.md", ("a", "b"), "agent");
    write("undone", "docs/api.md", ("a", "b"), "agent");
    write("undone", "docs/api.md", ("b", "a"), "agent");

    let read = fixture.read();
    let files = &read.projects[0].files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files["late"].paths, ["docs/api.md", "README.md"]);
    assert_eq!(files["late"].count, 2);
}

#[test]
fn a_long_list_of_files_is_counted_whole() {
    let mut fixture = Fixture::new();
    let project = fixture.project("shop");
    fixture.run(&project, "wide", "2026-12-22T13:00:00Z");
    for file in 0..FILES_NAMED + 5 {
        let path = format!("src/{file}.rs");
        fixture.write(&project, "wide", &path, ("a", "b"), "agent");
    }
    let read = fixture.read();
    let wide = &read.projects[0].files["wide"];
    assert_eq!(
        (wide.paths.len(), wide.count),
        (FILES_NAMED, FILES_NAMED + 5)
    );
}

/// Half past one in the morning of UTC is still the day before for who is three hours behind.
#[test]
fn a_day_of_tokens_ends_at_the_midnight_of_the_developer() {
    let mut fixture = Fixture::new();
    let project = fixture.project("shop");
    fixture.tokens(Some(&project), "a", "2026-12-22T01:30:00Z", 100, 20);
    fixture.tokens(Some(&project), "b", "2026-12-21T15:00:00Z", 10, 2);
    fixture.tokens(Some(&project), "c", "2026-12-22T12:00:00Z", 1, 1);
    fixture.tokens(None, "d", "2026-12-22T12:00:00Z", 7, 0);
    fixture.tokens(Some(&project), "old", "2026-12-16T12:00:00Z", 900, 0);

    let usage = fixture.read().usage;
    let seen: Vec<_> = usage
        .iter()
        .map(|day| (&*day.day, day.project_id.is_some(), day.input, day.total))
        .collect();
    assert_eq!(
        seen,
        [
            ("2026-12-21", true, 110, 132),
            ("2026-12-22", false, 7, 7),
            ("2026-12-22", true, 1, 2),
        ]
    );
    assert_eq!(usage[0].model, "sonnet 5.5");
}

/// On the night the clocks change a day has 25 hours: the first one is not the day before.
#[test]
fn a_day_of_tokens_follows_the_clocks_that_change() {
    let fixture = Fixture::new();
    fixture.tokens(None, "a", "2026-11-01T04:30:00Z", 5, 0);
    fixture.tokens(None, "b", "2026-11-02T04:30:00Z", 7, 0);
    fixture.tokens(None, "c", "2026-11-02T05:30:00Z", 9, 0);
    let days = [
        ("2026-11-01", "2026-11-01T04:00:00Z"),
        ("2026-11-02", "2026-11-02T05:00:00Z"),
    ];
    let read = fixture.service.home_reading(&HomeQuery {
        runs_since: "2026-11-01T00:00:00Z".into(),
        files_since_ms: 0,
        usage_days: days.map(|(day, from)| (day.into(), from.into())).into(),
        most_runs: 1,
    });
    let usage = read.unwrap().usage;
    let seen: Vec<_> = usage.iter().map(|day| (&*day.day, day.input)).collect();
    assert_eq!(seen, [("2026-11-01", 12), ("2026-11-02", 9)]);
}
