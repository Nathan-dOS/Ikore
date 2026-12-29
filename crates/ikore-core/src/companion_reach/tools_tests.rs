use serde_json::{Value, json};

use super::*;
use crate::companion_reach::CompanionSettings;
use crate::companion_reach::tests::Reach;

/// Every row of every table, so a write anywhere shows.
fn database_state(reach: &Reach) -> Vec<(String, Vec<String>)> {
    let db = reach.service.connection().unwrap();
    let tables = db
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let columns = statement.column_count();
            let mut rows = statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|index| row.get::<_, rusqlite::types::Value>(index))
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map(|values| format!("{values:?}"))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            rows.sort();
            (table, rows)
        })
        .collect()
}

fn files(reach: &Reach) -> Vec<(String, u64)> {
    let mut all = Vec::new();
    for workspace in &reach.workspaces {
        for entry in walkdir::WalkDir::new(workspace.path())
            .into_iter()
            .flatten()
        {
            if entry.file_type().is_file() {
                all.push((
                    entry.path().to_string_lossy().into_owned(),
                    entry.metadata().unwrap().len(),
                ));
            }
        }
    }
    all.sort();
    all
}

fn seeded() -> Reach {
    let reach = Reach::new();
    reach.run("exec-1", 0, "running", "Implementation", "code", "Ferro");
    reach.run("exec-2", 1, "completed", "Review", "review", "Coral");
    reach.identity("code", 0, "Ferro", Some("Rust Hand"));
    reach.execute(
        "INSERT INTO pipeline_node_runs(id,execution_id,agent_id,run_index,agent_version,agent_json,
           status,output_text,created_at,started_at)
         VALUES('n1','exec-1','code',1,'v','{}','running','wrote login.rs','2026-12-20T09:00:00Z',
           '2026-12-20T09:00:00Z')",
        &[],
    );
    reach.execute(
        "INSERT INTO pipeline_definitions(project_id,pipeline_id,storage,relative_path,state,name,
           definition_json,discovered_at,updated_at)
         VALUES(?1,'implementation','app','implementation.yaml','valid','Implementation',?2,
           '2026-12-01','2026-12-01')",
        &[
            &reach.projects[0],
            &crate::companion_reach::tests::definition("Implementation", "code", "Ferro"),
        ],
    );
    std::fs::write(
        reach.workspaces[0].path().join("login.rs"),
        "fn login() {}\n",
    )
    .unwrap();
    reach
}

fn call(reach: &Reach, name: &str, arguments: Value) -> (Value, Vec<Evidence>) {
    let answer = run_reach_tool(&reach.service, name, arguments).unwrap();
    (
        serde_json::from_str(&answer.content).unwrap(),
        answer.evidence,
    )
}

#[test]
fn no_tool_changes_the_database_or_a_file() {
    let reach = seeded();
    let (database, workspace) = (database_state(&reach), files(&reach));
    for (name, arguments) in [
        (LIST_RUNS, json!({})),
        (INSPECT_RUN, json!({ "runId": "exec-1" })),
        (INSPECT_RUN, json!({ "runId": "exec-1", "step": 9 })),
        (READ_RUN_OUTPUT, json!({ "runId": "exec-1" })),
        (READ_RUN_CHANGES, json!({ "runId": "exec-1" })),
        (READ_AGENT_SETUP, json!({ "agent": "Ferro" })),
        (READ_APP_STATE, json!({})),
    ] {
        run_reach_tool(&reach.service, name, arguments).unwrap();
    }
    assert_eq!(database_state(&reach), database);
    assert_eq!(files(&reach), workspace);
    assert!(run_reach_tool(&reach.service, "delete_run", json!({})).is_err());
}

#[test]
fn a_step_the_history_does_not_have_is_not_recorded() {
    let reach = seeded();
    for (name, arguments) in [
        (INSPECT_RUN, json!({ "runId": "exec-1", "step": 9 })),
        (INSPECT_RUN, json!({ "runId": "exec-nope" })),
        (READ_RUN_OUTPUT, json!({ "runId": "exec-1", "step": 4 })),
        (READ_RUN_CHANGES, json!({ "runId": "exec-2" })),
        (READ_AGENT_SETUP, json!({ "agent": "Nobody" })),
    ] {
        let (value, evidence) = call(&reach, name, arguments.clone());
        assert_eq!(value["status"], "not_recorded", "{name} {arguments}");
        assert!(evidence.is_empty(), "{name} {arguments}");
    }
}

#[test]
fn a_run_is_found_by_the_former_name_of_its_agent_and_cites_its_place() {
    let reach = seeded();
    let (value, evidence) = call(&reach, LIST_RUNS, json!({ "agent": "rust hand" }));
    assert_eq!(value["total"], 1);
    let run = &value["runs"][0];
    assert_eq!(run["runId"], "exec-1");
    assert_eq!(run["agents"][0], "Ferro");
    assert_eq!(run["project"], "ikore");
    assert!(run["summary"].as_str().unwrap().contains("holds 0 files"));
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].subject_id, "exec-1");
    assert!(
        evidence[0]
            .label
            .starts_with("Pulsations · ikore · Implementation #")
    );
    let (inspected, links) = call(&reach, INSPECT_RUN, json!({ "runId": "exec-1" }));
    assert_eq!(inspected["steps"][0]["agent"], "Ferro");
    assert_eq!(inspected["steps"][0]["model"], "claude");
    assert_eq!(links.len(), 2);
    let (output, _) = call(&reach, READ_RUN_OUTPUT, json!({ "runId": "exec-1" }));
    assert_eq!(output["output"], "wrote login.rs");
    let (setup, _) = call(&reach, READ_AGENT_SETUP, json!({ "agent": "Rust Hand" }));
    assert_eq!(setup["agents"][0]["agent"], "Ferro");
    assert_eq!(setup["agents"][0]["formerNames"], json!(["rust hand"]));
}

#[test]
fn an_excluded_project_is_refused_and_left_out_of_every_list() {
    let reach = seeded();
    reach
        .service
        .save_companion_settings(&CompanionSettings {
            excluded_projects: vec![reach.projects[1].clone()],
            ..CompanionSettings::default()
        })
        .unwrap();
    let (value, _) = call(&reach, LIST_RUNS, json!({}));
    assert_eq!(value["total"], 1);
    assert_eq!(value["excludedProjects"], json!(["loja-api"]));
    let refused =
        run_reach_tool(&reach.service, INSPECT_RUN, json!({ "runId": "exec-2" })).unwrap_err();
    assert!(refused.contains("loja-api"), "{refused}");
    let refused =
        run_reach_tool(&reach.service, LIST_RUNS, json!({ "project": "loja-api" })).unwrap_err();
    assert!(refused.contains("outside"), "{refused}");
}

#[test]
fn the_app_state_names_no_secret_and_no_companion_conversation() {
    let reach = seeded();
    reach.conversation("chat-a", 0, "2026-12-20T10:00:00Z");
    reach.message("m1", "chat-a", 0, "user", "SECRET-WORD from another chat");
    for (name, arguments) in [
        (LIST_RUNS, json!({})),
        (INSPECT_RUN, json!({ "runId": "exec-1" })),
        (READ_APP_STATE, json!({})),
    ] {
        let answer = run_reach_tool(&reach.service, name, arguments).unwrap();
        assert!(!answer.content.contains("SECRET-WORD"), "{name}");
    }
}

#[test]
fn a_key_that_crosses_a_page_is_on_neither_side_of_it() {
    let reach = seeded();
    let filler = "a line of ordinary output\n".repeat(153);
    let key = format!(
        "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n",
        ["MIIEowIBAAKCAQEA7Zb9f0p1q2r3s4t5u6v7w8x9y0"; 8].join("\n")
    );
    reach.execute(
        "UPDATE pipeline_node_runs SET output_text = ?1 WHERE id = 'n1'",
        &[&format!("{filler}{key}done")],
    );
    for page in 1..=2 {
        let (output, _) = call(
            &reach,
            READ_RUN_OUTPUT,
            json!({ "runId": "exec-1", "page": page }),
        );
        assert!(!output.to_string().contains("MIIEowIBAAKCAQEA"), "{output}");
    }
}

#[test]
fn files_that_hold_secrets_are_known_by_their_name() {
    for path in [
        ".env",
        "config\\.env.local",
        "keys/server.pem",
        ".aws/config",
    ] {
        assert!(holds_secrets(path), "{path}");
    }
    assert!(!holds_secrets("src/login.rs"));
}
