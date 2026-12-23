use super::*;
use crate::persistence_service::EnsureProjectForWorkspaceRequest;

/// Two projects with a pipeline run each, and a conversation in the first.
pub(crate) struct Reach {
    _data: tempfile::TempDir,
    pub workspaces: Vec<tempfile::TempDir>,
    pub service: PersistenceService,
    pub projects: Vec<String>,
}

pub(crate) fn definition(name: &str, agent: &str, display: &str) -> String {
    serde_json::json!({
        "name": name,
        "agents": [{ "id": agent, "displayName": display, "agent": { "backend": "claude" } }],
    })
    .to_string()
}

impl Reach {
    pub(crate) fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let mut workspaces = Vec::new();
        let mut projects = Vec::new();
        for name in ["ikore", "loja-api"] {
            let workspace = tempfile::tempdir().unwrap();
            let id = service
                .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                    workspace_path: workspace.path().to_string_lossy().into_owned(),
                    preferred_name: Some(name.into()),
                })
                .unwrap()
                .project
                .id;
            workspaces.push(workspace);
            projects.push(id);
        }
        Self {
            _data: data,
            workspaces,
            service,
            projects,
        }
    }

    pub(crate) fn execute(&self, sql: &str, values: &[&dyn rusqlite::ToSql]) {
        self.service
            .connection()
            .unwrap()
            .execute(sql, values)
            .unwrap();
    }

    pub(crate) fn conversation(&self, id: &str, project: usize, updated_at: &str) {
        self.execute(
            "INSERT INTO chat_conversations(id,project_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at)
             VALUES(?1,?2,'fixture','fixture',?3,?4,?4)",
            &[&id, &self.projects[project], &format!("Title of {id}"), &updated_at],
        );
    }

    pub(crate) fn message(
        &self,
        id: &str,
        conversation: &str,
        ordinal: i64,
        role: &str,
        text: &str,
    ) {
        self.execute(
            "INSERT INTO chat_messages(id,conversation_id,ordinal,role,content,status,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,'completed','2026-12-20T10:00:00Z','2026-12-20T10:00:00Z')",
            &[&id, &conversation, &ordinal, &role, &text],
        );
    }

    pub(crate) fn run(
        &self,
        id: &str,
        project: usize,
        status: &str,
        name: &str,
        agent: &str,
        display: &str,
    ) {
        self.execute(
            "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,branch,
               content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
             VALUES(?1,?2,'implementation','app','implementation.yaml','main','sha',?3,'manual',
               'developer',?4,'2026-12-20T09:00:00Z','2026-12-20T09:30:00Z')",
            &[&id, &self.projects[project], &definition(name, agent, display), &status],
        );
    }

    pub(crate) fn identity(&self, agent: &str, project: usize, label: &str, former: Option<&str>) {
        self.execute(
            "INSERT INTO agent_identities(agent_id,project_id,pipeline_id,current_label,created_at,updated_at)
             VALUES(?1,?2,'implementation',?3,'2026-12-01','2026-12-01')",
            &[&agent, &self.projects[project], &label],
        );
        if let Some(former) = former {
            self.execute(
                "INSERT INTO agent_label_history(agent_id,previous_label,new_label,renamed_at_unix_ms,created_at)
                 VALUES(?1,?2,?3,1,'2026-12-01')",
                &[&agent, &former, &label],
            );
        }
    }
}

fn attachment(kind: AttachmentKind, subject: &str, project: &str, label: &str) -> Attachment {
    Attachment {
        kind,
        subject_id: subject.into(),
        project_id: project.into(),
        label: label.into(),
        need_id: None,
        attached_at: "2026-12-20T10:00:00Z".into(),
        resolved_at: None,
    }
}

#[test]
fn the_list_holds_every_project_with_what_each_conversation_is_about_and_read() {
    let f = Reach::new();
    f.conversation("old", 0, "2026-12-18T10:00:00Z");
    f.conversation("new", 1, "2026-12-20T10:00:00Z");
    f.message("m1", "new", 0, "user", "Why did Ferro stop?");
    f.message("m2", "new", 1, "assistant", "By quota, at 10:03.");
    f.service
        .attach_to_conversation(
            "new",
            &attachment(
                AttachmentKind::Run,
                "exec-1",
                &f.projects[1],
                "Ferro · Implementation #1",
            ),
        )
        .unwrap();
    f.service
        .record_reply_evidence(
            "m2",
            &[Evidence {
                kind: EvidenceKind::Logs,
                project_id: f.projects[0].clone(),
                subject_id: "exec-2".into(),
                label: "Logs · run #2".into(),
                at: None,
            }],
        )
        .unwrap();
    f.service.set_conversation_unread("new", true).unwrap();
    let listed = f.service.companion_conversations().unwrap();
    assert_eq!(
        listed.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["new", "old"]
    );
    let new = &listed[0];
    assert_eq!(new.project_name, "loja-api");
    assert_eq!(new.attachments.len(), 1);
    assert_eq!(new.read_projects.len(), 2, "{:?}", new.read_projects);
    assert!(new.unread && !listed[1].unread);
    assert_eq!(new.messages, 2);
    assert_eq!(listed[1].read_projects, Vec::<String>::new());
    // The history of the run links back to the conversation (N134).
    assert_eq!(f.service.conversations_about("exec-1").unwrap(), ["new"]);
    f.service.set_conversation_unread("new", false).unwrap();
    assert!(!f.service.companion_conversations().unwrap()[0].unread);
}

#[test]
fn search_reads_every_project_and_points_at_the_message() {
    let f = Reach::new();
    f.conversation("a", 0, "2026-12-18T10:00:00Z");
    f.conversation("b", 1, "2026-12-19T10:00:00Z");
    f.message("m1", "a", 0, "assistant", "Parou às 10:03 por COTA.");
    f.message("m2", "b", 0, "user", "nothing here");
    let matches = f.service.search_companion("cota").unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].conversation_id, "a");
    assert_eq!(matches[0].message_id.as_deref(), Some("m1"));
    assert_eq!(matches[0].project_name, "ikore");
    // A title alone is found too, without a message to point at.
    let by_title = f.service.search_companion("title of b").unwrap();
    assert_eq!(by_title[0].message_id, None);
    assert!(f.service.search_companion("   ").unwrap().is_empty());
}

#[test]
fn asking_again_today_returns_the_same_conversation() {
    let f = Reach::new();
    f.conversation("yesterday", 0, "2026-12-19T23:00:00Z");
    f.conversation("today", 0, "2026-12-20T08:00:00Z");
    for id in ["yesterday", "today"] {
        f.service
            .attach_to_conversation(
                id,
                &attachment(AttachmentKind::Run, "exec-1", &f.projects[0], "Ferro · #1"),
            )
            .unwrap();
    }
    let midnight = "2026-12-20T00:00:00Z".parse().unwrap();
    assert_eq!(
        f.service
            .todays_conversation_about(&["exec-1"], midnight)
            .unwrap()
            .as_deref(),
        Some("today")
    );
    assert_eq!(
        f.service
            .todays_conversation_about(&["exec-9"], midnight)
            .unwrap(),
        None
    );
}

#[test]
fn evidence_keeps_the_reading_order_and_each_place_once() {
    let f = Reach::new();
    f.conversation("a", 0, "2026-12-20T10:00:00Z");
    f.message("m1", "a", 0, "assistant", "Two of five steps are done.");
    let item = |subject: &str, at: &str| Evidence {
        kind: EvidenceKind::Logs,
        project_id: f.projects[0].clone(),
        subject_id: subject.into(),
        label: format!("Logs · {subject} · {at}"),
        at: Some(at.into()),
    };
    f.service
        .record_reply_evidence("m1", &[item("x", "09:58"), item("x", "09:58")])
        .unwrap();
    f.service
        .record_reply_evidence("m1", &[item("y", "10:03"), item("x", "09:58")])
        .unwrap();
    let kept = f.service.conversation_evidence("a").unwrap();
    let labels = kept["m1"]
        .iter()
        .map(|e| e.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(labels, ["Logs · x · 09:58", "Logs · y · 10:03"]);
}

#[test]
fn an_excluded_project_stays_out_of_every_name() {
    let f = Reach::new();
    f.run("exec-1", 0, "running", "Implementation", "code", "Ferro");
    f.run("exec-2", 1, "completed", "Implementation", "code", "Coral");
    f.identity("ferro", 0, "Ferro", Some("Rust Hand"));
    f.identity("coral", 1, "Coral", None);
    f.service
        .save_companion_settings(&CompanionSettings {
            excluded_projects: vec![f.projects[1].clone()],
            ..CompanionSettings::default()
        })
        .unwrap();
    let index = f.service.companion_name_index().unwrap();
    assert_eq!(index.projects.len(), 1);
    assert_eq!(index.excluded.len(), 1);
    assert_eq!(index.agents.len(), 1);
    assert_eq!(index.agents[0].former, ["Rust Hand"]);
    assert_eq!(index.runs.len(), 1);
    assert_eq!(index.runs[0].execution_id, "exec-1");
    assert_eq!(index.branches.len(), 1);
    assert!(
        f.service
            .reach_projects()
            .unwrap()
            .iter()
            .any(|p| p.excluded)
    );
}

/// A conversation of one project may cite another. Deleting either works, and takes with it
/// only what was its own.
#[test]
fn a_project_is_deleted_though_a_conversation_cites_another() {
    let f = Reach::new();
    for workspace in &f.workspaces {
        std::fs::create_dir_all(workspace.path().join(".git")).unwrap();
        std::fs::write(workspace.path().join(".git/config"), "[core]\n").unwrap();
    }
    f.conversation("chat", 0, "2026-12-20T10:00:00Z");
    f.message("reply", "chat", 0, "assistant", "By quota, at 10:03.");
    let elsewhere = f.projects[1].clone();
    f.service
        .attach_to_conversation(
            "chat",
            &attachment(AttachmentKind::Run, "exec-b", &elsewhere, "Coral · Review"),
        )
        .unwrap();
    f.service
        .record_reply_evidence(
            "reply",
            &[Evidence {
                kind: EvidenceKind::Logs,
                project_id: elsewhere.clone(),
                subject_id: "exec-b".into(),
                label: "Logs · loja-api".into(),
                at: None,
            }],
        )
        .unwrap();

    f.service
        .delete_project_permanently(&elsewhere, "loja-api")
        .unwrap();
    assert!(
        f.service
            .conversation_attachments("chat")
            .unwrap()
            .is_empty()
    );
    assert!(f.service.conversation_evidence("chat").unwrap().is_empty());

    let here = f.projects[0].clone();
    f.service
        .record_reply_evidence(
            "reply",
            &[Evidence {
                kind: EvidenceKind::Logs,
                project_id: here.clone(),
                subject_id: "exec-a".into(),
                label: "Logs · ikore".into(),
                at: None,
            }],
        )
        .unwrap();
    f.service
        .delete_project_permanently(&here, "ikore")
        .unwrap();
    assert!(f.service.companion_conversations().unwrap().is_empty());
}
