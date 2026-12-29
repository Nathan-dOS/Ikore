use super::*;
#[path = "review_disk.rs"]
mod review_disk;
use crate::persistence_service::CreateProjectRequest;
struct Fixture {
    s: PersistenceService,
    p: String,
    workspace: PathBuf,
    _root: tempfile::TempDir,
}
fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let s = PersistenceService::initialize(root.path()).unwrap();
    let p = s
        .create_project(CreateProjectRequest {
            workspace_path: workspace.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    Fixture {
        s,
        p,
        workspace,
        _root: root,
    }
}
impl Fixture {
    fn put(&self, run: &str, path: &str) -> PathBuf {
        let dir = self
            .s
            .data_root()
            .unwrap()
            .join("stage_candidates")
            .join(path);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("owned");
        fs::write(&file, b"file").unwrap();
        self.s
            .record_owned(
                &self.p,
                "pulse",
                run,
                path.starts_with("cache"),
                &dir,
                [file.clone()],
            )
            .unwrap();
        file
    }
    fn recipe(&self) -> Recipe {
        Recipe {
            directory: "target".into(),
            executable: std::env::current_exe().unwrap().canonicalize().unwrap(),
            args: vec!["--version".into()],
        }
    }
}
#[test]
fn retire_previous_owned_temps() {
    let f = fixture();
    let old = f.put("past", "a");
    let changed = f.put("past", "b");
    fs::write(&changed, b"user edit").unwrap();
    let now = f.put("now", "c");
    f.s.retire_outputs(&f.p, "other", "now").unwrap();
    assert!(old.exists());
    f.s.retire_outputs(&f.p, "pulse", "now").unwrap();
    assert!(!old.exists());
    assert!(now.exists());
    assert_eq!(fs::read(changed).unwrap(), b"user edit");
}
#[test]
fn oldest_cache_first() {
    let f = fixture();
    assert_eq!(f.s.host().limits().cache_bytes, 20 * GB);
    let a = f.put("a", "cache/z");
    let b = f.put("b", "cache/a");
    f.s.connection()
        .unwrap()
        .execute(
            "UPDATE host_owned_files SET last_used=1 WHERE execution='a'",
            [],
        )
        .unwrap();
    f.s.update_host_limits(super::super::Limits {
        cache_bytes: 4,
        ..Default::default()
    })
    .unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert!(!a.exists() && b.exists());
}
#[test]
fn protected_cache_survives() {
    let f = fixture();
    let file = f.put("a", "cache/x");
    let handle = f.s.cache_use(file.parent().unwrap());
    let sky = f.s.data_root().unwrap().join("sky");
    fs::create_dir_all(&sky).unwrap();
    fs::write(sky.join("index"), b"mine").unwrap();
    assert!(
        f.s.record_owned(&f.p, "pulse", "a", true, &sky, [sky.join("index")])
            .is_err()
    );
    f.s.update_host_limits(super::super::Limits {
        cache_bytes: 1,
        ..Default::default()
    })
    .unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert!(file.exists());
    assert!(sky.join("index").exists());
    drop(handle);
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert!(!file.exists());
}
#[test]
fn history_is_never_automatic() {
    let f = fixture();
    f.s.connection().unwrap().execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,input_revision,state_version) VALUES('old',?1,'Fixture','SPECIFICATION','done','2020-01-01','2020-01-01',4,1,1)",[&f.p]).unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    let offer = f.s.history_offer().unwrap();
    assert!(offer.bytes > 0);
    assert_eq!((offer.older_than_days, offer.eligible), (90, 1));
}
#[test]
fn old_history_goes_only_when_nothing_else_needs_it() {
    let f = fixture();
    let db = f.s.connection().unwrap();
    let pulsation = |id: &str, status: &str, at: &str| {
        db.execute(
            "INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,input_revision,state_version) VALUES(?1,?2,'Fixture','SPECIFICATION',?3,?4,?4,4,1,1)",
            rusqlite::params![id, f.p, status, at],
        )
        .unwrap();
    };
    pulsation("old-done", "done", "2020-01-01");
    pulsation("old-active", "done", "2020-01-01");
    pulsation("recent", "done", "2999-01-01");
    pulsation("old-running", "running", "2020-01-01");
    db.execute(
        "INSERT OR REPLACE INTO project_pipeline_state(project_id,active_pulsation_id) VALUES(?1,'old-active')",
        [&f.p],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pulsation_description_revisions(pulsation_id,input_revision,description,review_state,created_at) VALUES('old-done',1,'Fixture','confirmed','2020-01-01')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO execution_timeline_events(execution_id,run_id,project_id,agent_id,agent_label_at_event,sequence,event_kind,occurred_at,summary,payload_json) VALUES('old-done','r',?1,'a','Ferro',1,'completed','2020-01-01','done','{}')",
        [&f.p],
    )
    .unwrap();
    drop(db);
    assert_eq!(f.s.history_offer().unwrap().eligible, 1);
    assert_eq!(f.s.delete_old_history().unwrap(), 1);
    let db = f.s.connection().unwrap();
    let left = db
        .prepare("SELECT id FROM pulsations ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(left, ["old-active", "old-running", "recent"]);
    let events: i64 = db
        .query_row("SELECT count(*) FROM execution_timeline_events", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(events, 0);
    drop(db);
    assert_eq!(f.s.history_offer().unwrap().eligible, 0);
    assert_eq!(f.s.delete_old_history().unwrap(), 0);
}
#[test]
fn old_history_keeps_what_the_forge_uses_and_takes_composed_pulsations() {
    let f = fixture();
    {
        let db = f.s.connection().unwrap();
        // Only the references under test are real; the rest of each row is beside the point.
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for id in ["forge-run", "plain-run"] {
            db.execute(
                "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,
                   content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at,
                   finished_at)
                 VALUES(?1,?2,'p','app','p.yaml','sha','{}','manual','developer','completed',
                   '2020-01-01','2020-01-01','2020-01-01')",
                rusqlite::params![id, f.p],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO forge_creations(id,project_id,feature_id,execution_id,seed_kind,seed_text,
               frozen_json,models_json,budget_tokens,budget_ms,step,created_at,updated_at)
             VALUES('creation',?1,'feature','forge-run','text','x','{}','{}',1,1,'ready',
               '2020-01-01','2020-01-01')",
            [&f.p],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,
               pipeline_version,input_revision,state_version)
             VALUES('composed',?1,'Fixture','SPECIFICATION','done','2020-01-01','2020-01-01',4,1,1)",
            [&f.p],
        )
        .unwrap();
        db.execute(
            "INSERT INTO stage_executions(id,pulsation_id,job_id,parent_generation,
               parent_input_revision,parent_state_version,stage,budget_account_id,recipe_version,
               policy_snapshot_id,plan_json,plan_sha256,status,created_at,updated_at)
             VALUES('stage','composed','job',1,1,1,'Code','budget',1,'policy','{}','sha',
               'accepted','2020-01-01','2020-01-01')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO stage_acceptances(job_id,generation,agent_run_id,fence_json,outcome_json,
               handoff_json,accepted_at,stage_execution_id)
             VALUES('job',1,'agent-run','{}','{}','{}','2020-01-01','stage')",
            [],
        )
        .unwrap();
        db.pragma_update(None, "foreign_keys", "ON").unwrap();
    }
    assert_eq!(f.s.delete_old_history().unwrap(), 2);
    let db = f.s.connection().unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM pipeline_executions WHERE id = 'forge-run'"),
        1
    );
    assert_eq!(count("SELECT count(*) FROM pipeline_executions"), 1);
    assert_eq!(count("SELECT count(*) FROM pulsations"), 0);
    assert_eq!(count("SELECT count(*) FROM stage_acceptances"), 0);
}
#[test]
fn project_cleanup_recipe() {
    let f = fixture();
    let recipe = f.recipe();
    f.s.declare_cleanup(&f.p, recipe.clone(), 10).unwrap();
    assert_eq!(f.s.cleanup_recipe(&f.p).unwrap(), Some(recipe));
    assert_eq!(f.s.cleanup_recipe("other").unwrap(), None);
    assert!(Recipe::suggestion("Rust").unwrap().contains("incremental"));
}
#[test]
fn cleanup_command_guard() {
    let f = fixture();
    let mut recipe = f.recipe();
    recipe.args.push("x | y".into());
    assert!(f.s.declare_cleanup(&f.p, recipe, 20).is_err());
    let mut recipe = f.recipe();
    recipe.executable = "git.exe".into();
    assert!(f.s.declare_cleanup(&f.p, recipe, 20).is_err());
}
#[test]
fn cleanup_waits_for_ownership() {
    let f = fixture();
    f.s.fixture_disk_start(&f.p, "run", crate::host::disk::Access::Read)
        .unwrap();
    assert!(f.s.acquire_cleanup(&f.p).is_none());
    f.s.fixture_disk_finish("run").unwrap();
    let lease = f.s.acquire_cleanup(&f.p).unwrap();
    assert!(
        !f.s.fixture_disk_start(&f.p, "run2", crate::host::disk::Access::Write)
            .unwrap()
    );
    drop(lease);
    assert!(
        f.s.fixture_disk_start(&f.p, "run2", crate::host::disk::Access::Write)
            .unwrap()
    );
}
#[tokio::test]
async fn cleanup_authority() {
    let f = fixture();
    let recipe = f.recipe();
    f.s.declare_cleanup(&f.p, recipe.clone(), 20).unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    assert!(f.s.run_cleanup(&f.p, &recipe, None, &stop).await.is_err());
    let mut changed = recipe.clone();
    changed.args.clear();
    assert!(
        f.s.run_cleanup(&f.p, &changed, Some(Authority::Developer), &stop)
            .await
            .is_err()
    );
}
#[test]
fn build_growth_on_demand() {
    let f = fixture();
    f.s.declare_cleanup(&f.p, f.recipe(), 3).unwrap();
    let target = f.workspace.join("target");
    fs::create_dir_all(&target).unwrap();
    assert!(!f.s.measure_build(&f.p, Measure::Panel).unwrap().offer);
    fs::write(target.join("object"), b"1234").unwrap();
    let report = f.s.measure_build(&f.p, Measure::Alert).unwrap();
    assert!(report.offer);
    assert_eq!(report.weekly_growth, Some(4));
}

#[test]
fn dropped_reservation_cannot_block_cleanup() {
    let f = fixture();
    let mut db = f.s.connection().unwrap();
    let tx = db.transaction().unwrap();
    let claim =
        f.s.disk_admission(
            &tx,
            &f.p,
            "pulse",
            "id",
            crate::host::disk::Access::Read,
            "key",
        )
        .unwrap()
        .unwrap();
    assert!(f.s.acquire_cleanup(&f.p).is_none());
    drop(claim);
    tx.rollback().unwrap();
    assert!(f.s.acquire_cleanup(&f.p).is_some());
    assert_eq!(f.s.disk_delta(&f.p, "id").unwrap(), None);
}

#[tokio::test]
async fn approved_command_runs_without_a_shell() {
    let f = fixture();
    let mut recipe = f.recipe();
    recipe.args = vec!["--list".into()];
    f.s.declare_cleanup(&f.p, recipe.clone(), 3).unwrap();
    for authority in [Authority::Developer, Authority::CleanupPipeline] {
        let stop = tokio_util::sync::CancellationToken::new();
        assert!(
            f.s.run_cleanup(&f.p, &recipe, Some(authority), &stop)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn unknown_cache_entries_are_never_adopted() {
    let f = fixture();
    let dir =
        f.s.data_root()
            .unwrap()
            .join("stage_candidates/cache/build");
    fs::create_dir_all(&dir).unwrap();
    let outside = f.s.data_root().unwrap().join("stage_candidates/unmanaged");
    fs::create_dir_all(&outside).unwrap();
    let user = outside.join("existing");
    fs::write(dir.join("existing"), "preexisting cache").unwrap();
    fs::write(&user, "existing file").unwrap();
    let env = vec![(
        "CARGO_TARGET_DIR".into(),
        dir.to_string_lossy().into_owned(),
    )];
    let tracking = f.s.track_cache(&env).await.unwrap();
    let new = dir.join("owned");
    fs::write(&new, "new").unwrap();
    f.s.finish_cache(Some(tracking), &f.p, "run").await;
    let tracking = f.s.track_cache(&env).await.unwrap();
    let added = dir.join("added");
    fs::write(&added, "added").unwrap();
    fs::write(&new, "cargo rewrite").unwrap();
    let edited = outside.join("owned");
    fs::write(&edited, "user edit").unwrap();
    f.s.finish_cache(Some(tracking), &f.p, "next").await;
    f.s.update_host_limits(super::super::Limits {
        cache_bytes: 1,
        ..Default::default()
    })
    .unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert_eq!(fs::read_to_string(user).unwrap(), "existing file");
    assert_eq!(fs::read_to_string(edited).unwrap(), "user edit");
    assert!(!dir.exists() && !new.exists());
    assert!(!added.exists());
}
