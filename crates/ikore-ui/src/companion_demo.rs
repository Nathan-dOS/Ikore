//! The demonstration of the Companion (`N246`): the data of `Prototipo-v4-Companion.html`, in
//! English, on the projects the other demonstrations use. It fills the app's state directly; no
//! core, model or database is involved.

use chrono::{Duration, Local, Utc};
use gpui::Context;
use ikore_core::chat_service::{
    ChatConversation, ChatMessage, ChatMessageModelEvidence, ChatModelVerification,
    ChatTransportKind,
};
use ikore_core::companion_dock::CompanionFrame;
use ikore_core::companion_reach::{
    Attachment, AttachmentKind, CompanionSettings, ConversationSummary, Evidence, EvidenceKind,
    ReachProject,
};
use ikore_core::host::Limits;
use ikore_core::persistence_service::{Held, Need, NeedsYouItem, QuotaWait, WaitingRun};
use ikore_core::terminals::{
    CliAvailability, CliAvailabilityState, CliBackend, CliCapabilities, CliModelSelectionSource,
    CliOutputFormat,
};

use crate::app_model::AppModel;

const IKORE: &str = crate::pipelines_v4::demo::PROJECT;
const STORE: &str = "proj-store";
const DOCS: &str = "proj-docs";
const FINANCE: &str = "proj-finance";

pub(crate) const FERRO: &str = "companion-ferro";
const RUNNING: &str = "companion-running";
const CORAL: &str = "companion-coral";

fn name(project: &str) -> &'static str {
    match project {
        STORE => "loja-api",
        DOCS => "docs-site",
        FINANCE => "finance",
        _ => "ikore",
    }
}

/// A moment `days` ago at `hour:minute`, where the developer is.
fn at(days: i64, hour: u32, minute: u32) -> String {
    let day = Local::now().date_naive() - Duration::days(days);
    day.and_hms_opt(hour, minute, 0)
        .and_then(|time| time.and_local_timezone(Local).earliest())
        .map_or_else(|| Utc::now().to_rfc3339(), |time| time.to_rfc3339())
}

struct Row {
    id: &'static str,
    project: &'static str,
    title: &'static str,
    updated: String,
    attached: Option<(AttachmentKind, &'static str, &'static str)>,
    read: &'static [&'static str],
}

fn rows() -> Vec<Row> {
    let row = |id, project, title, updated, attached, read| Row {
        id,
        project,
        title,
        updated,
        attached,
        read,
    };
    vec![
        row(
            "companion-admission",
            IKORE,
            "Explain the admission queue",
            at(4, 11, 0),
            None,
            &["ikore"],
        ),
        row(
            FERRO,
            IKORE,
            "Why did Ferro stop?",
            at(0, 10, 12),
            Some((
                AttachmentKind::Run,
                "exec-store-31",
                "Ferro \u{b7} Implementation #31",
            )),
            &["ikore", "loja-api", "docs-site"],
        ),
        row(
            RUNNING,
            IKORE,
            "What is running now?",
            at(0, 9, 30),
            None,
            &["docs-site", "ikore", "loja-api"],
        ),
        row(
            "companion-sky",
            DOCS,
            "What changed in the Sky of docs-site?",
            at(1, 18, 2),
            Some((AttachmentKind::Agent, "nuvem", "Nuvem \u{b7} Sync docs")),
            &["docs-site"],
        ),
        row(
            "companion-rounds",
            IKORE,
            "Why did Implementation #29 take 2 rounds?",
            at(1, 16, 40),
            Some((AttachmentKind::Run, "exec-29", "Implementation #29")),
            &["ikore"],
        ),
        row(
            "companion-lume",
            IKORE,
            "How much did Lume spend on Self-improvement #3?",
            at(1, 9, 15),
            Some((
                AttachmentKind::Agent,
                "lume",
                "Lume \u{b7} Self-improvement",
            )),
            &["ikore"],
        ),
        row(
            "companion-tests",
            IKORE,
            "Which tests did Ferro break on Tuesday?",
            at(2, 17, 5),
            Some((
                AttachmentKind::Agent,
                "ferro",
                "Ferro \u{b7} Implementation",
            )),
            &["ikore"],
        ),
        row(
            CORAL,
            STORE,
            "Compare Coral and Tordo",
            at(3, 12, 20),
            Some((
                AttachmentKind::Question,
                "exec-store-14",
                "Coral \u{b7} Implementation #14",
            )),
            &["loja-api"],
        ),
        row(
            "companion-binder",
            IKORE,
            "How does the Sky choose what the Binder reads?",
            at(9, 15, 0),
            None,
            &["ikore"],
        ),
        row(
            "companion-review",
            IKORE,
            "Why did PR review #31 stop?",
            at(12, 10, 0),
            Some((AttachmentKind::Run, "exec-31", "PR review #31")),
            &["ikore"],
        ),
        row(
            "companion-onix",
            IKORE,
            "Can \u{d4}nix commit by itself?",
            at(15, 14, 0),
            Some((
                AttachmentKind::Agent,
                "onix",
                "\u{d4}nix \u{b7} Implementation",
            )),
            &["ikore"],
        ),
    ]
}

fn attachment(
    project: &str,
    kind: AttachmentKind,
    subject: &str,
    label: &str,
    need: Option<&str>,
) -> Attachment {
    Attachment {
        kind,
        subject_id: subject.into(),
        project_id: project.into(),
        label: label.into(),
        need_id: need.map(str::to_owned),
        attached_at: at(0, 10, 5),
        resolved_at: None,
    }
}

fn summaries(scale: usize) -> Vec<ConversationSummary> {
    let mut out = rows()
        .into_iter()
        .map(|row| {
            let need = (row.id == FERRO).then_some("quota:ferro");
            ConversationSummary {
                id: row.id.into(),
                project_id: row.project.into(),
                project_name: name(row.project).into(),
                title: row.title.into(),
                created_at: row.updated.clone(),
                updated_at: row.updated,
                pinned: row.id == "companion-admission",
                archived: false,
                attachments: row
                    .attached
                    .map(|(kind, subject, label)| {
                        attachment(row.project, kind, subject, label, need)
                    })
                    .into_iter()
                    .collect(),
                read_projects: row.read.iter().map(|name| (*name).into()).collect(),
                unread: row.id == RUNNING,
                replying: false,
                messages: if row.id == FERRO { 6 } else { 4 },
            }
        })
        .collect::<Vec<_>>();
    for index in 0..3 {
        out.push(ConversationSummary {
            id: format!("companion-archived-{index}"),
            project_id: IKORE.into(),
            project_name: "ikore".into(),
            title: format!("Old question {}", index + 1),
            created_at: at(30, 9, 0),
            updated_at: at(30 + index, 9, 0),
            pinned: false,
            archived: true,
            attachments: Vec::new(),
            read_projects: Vec::new(),
            unread: false,
            replying: false,
            messages: 2,
        });
    }
    // The volume of the latency gate: 12 projects and 118 conversations.
    for index in out.len()..scale {
        let project = format!("proj-{}", index % 12);
        out.push(ConversationSummary {
            id: format!("companion-scale-{index}"),
            project_id: project.clone(),
            project_name: format!("project-{:02}", index % 12),
            title: format!("Why did execution #{index} wait for its files?"),
            created_at: at(2 + (index as i64 % 40), 8, 0),
            updated_at: at(2 + (index as i64 % 40), 8, (index % 59) as u32),
            pinned: false,
            archived: false,
            attachments: vec![attachment(
                &project,
                AttachmentKind::Run,
                &format!("run-{index}"),
                &format!("Ferro \u{b7} Implementation #{index}"),
                None,
            )],
            read_projects: vec![format!("project-{:02}", index % 12)],
            unread: index % 17 == 0,
            replying: false,
            messages: 4,
        });
    }
    out
}

fn record(id: &str, project: &str, title: &str, updated: &str) -> ChatConversation {
    ChatConversation {
        id: id.into(),
        project_id: project.into(),
        connection_id: None,
        provider_id: "claude".into(),
        model_id: "sonnet-5.5".into(),
        transport: ChatTransportKind::Cli,
        cli_backend: Some(CliBackend::Claude),
        model_profile: Some("medium".into()),
        model_source: CliModelSelectionSource::Catalog,
        title: title.into(),
        connection_available: true,
        created_at: at(0, 10, 5),
        updated_at: updated.into(),
    }
}

fn message(
    conversation: &str,
    ordinal: i64,
    role: &str,
    hour: u32,
    minute: u32,
    text: &str,
) -> ChatMessage {
    ChatMessage {
        id: format!("{conversation}:{ordinal}"),
        conversation_id: conversation.into(),
        ordinal,
        role: role.into(),
        content: text.into(),
        status: "completed".into(),
        execution_id: None,
        generation_id: None,
        last_sequence: 0,
        input_tokens: None,
        output_tokens: None,
        estimated_cost_usd: None,
        error_code: None,
        error_message: None,
        target_label: None,
        model_evidence: (role == "assistant").then(|| ChatMessageModelEvidence {
            transport: ChatTransportKind::Cli,
            provider_id: "claude".into(),
            requested_model: "sonnet-5.5".into(),
            model_profile: Some("medium".into()),
            observed_model: Some("sonnet-5.5".into()),
            verification: ChatModelVerification::Verified,
        }),
        created_at: at(0, hour, minute),
        updated_at: at(0, hour, minute),
    }
}

fn evidence(kind: EvidenceKind, project: &str, subject: &str, label: &str) -> Evidence {
    Evidence {
        kind,
        project_id: project.into(),
        subject_id: subject.into(),
        label: label.into(),
        at: None,
    }
}

fn ferro_messages() -> Vec<ChatMessage> {
    vec![
        message(FERRO, 0, "user", 10, 5, "Why did Ferro stop?"),
        message(
            FERRO,
            1,
            "assistant",
            10,
            5,
            "Ferro stopped at 10:03 by quota: the company's Claude account reached **100%** in the middle of step 3 of 5 (Code). It comes back at 15:00, when the window renews, and holds 4 files until then, among them `src/auth/login.rs`.",
        ),
        message(FERRO, 2, "user", 10, 9, "Who else is stopped by quota?"),
        message(
            FERRO,
            3,
            "assistant",
            10,
            9,
            "Only Ferro is stopped by quota now. Coral, in loja-api, uses the Codex account, at 41%; Quartzo, in docs-site, runs on the local model. If the reserve takes over, Ferro goes on from where it stopped, on haiku 5.5.",
        ),
        message(
            FERRO,
            4,
            "user",
            10,
            12,
            "What had Ferro done before stopping?",
        ),
        message(
            FERRO,
            5,
            "assistant",
            10,
            12,
            "Two of five steps are done: Lince closed the specification at 09:41, and Ferro wrote 3 of the 4 login files. The `token_refresh` test is missing; it was starting it when the quota ran out.",
        ),
    ]
}

/// The wait the Ferro conversation is about.
fn ferro_wait() -> NeedsYouItem {
    NeedsYouItem {
        id: "quota:ferro".into(),
        project_id: IKORE.into(),
        project_name: "ikore".into(),
        run: Some(WaitingRun {
            execution_id: "exec-store-31".into(),
            number: 31,
            pipeline_id: Some("implementation".into()),
            name: "Implementation".into(),
            branch: Some("main".into()),
        }),
        agent: Some("Ferro".into()),
        since: Some((Utc::now() - Duration::minutes(21)).to_rfc3339()),
        held: Held {
            files: 4,
            runs: vec![45, 46],
        },
        creation_of: None,
        need: Need::Quota(QuotaWait {
            account: "company".into(),
            backend: "claude".into(),
            until: Some((Utc::now() + Duration::minutes(280)).to_rfc3339()),
            gave_up: false,
            detail: None,
        }),
    }
}

pub(crate) fn claude_found() -> CliAvailability {
    CliAvailability {
        backend: CliBackend::Claude,
        state: CliAvailabilityState::Available,
        executable_path: None,
        version: None,
        diagnostic: None,
        install_url: "",
        install_command: "",
        capabilities: CliCapabilities {
            output_format: CliOutputFormat::JsonLines,
            structured_output: true,
            native_resume: true,
            thinking_levels: Vec::new(),
            auth_probe: true,
            read_only: true,
            model_catalog: true,
            action_frames: true,
            reasoning_blocks: false,
        },
        quota: Vec::new(),
    }
}

/// Fills the Companion with the prototype's conversations, `scale` of them at least.
pub(crate) fn seed(model: &mut AppModel, scale: usize, cx: &mut Context<AppModel>) {
    model.chat.update(cx, |chat, _| {
        chat.project_id = Some(IKORE.into());
        chat.selected_transport = ChatTransportKind::Cli;
        chat.selected_cli_backend = CliBackend::Claude;
        chat.selected_cli_model = Some("sonnet-5.5".into());
        chat.selected_cli_model_profile = Some("medium".into());
        chat.selected_cli_model_source = CliModelSelectionSource::Catalog;
        // The demonstration's machine has the CLI, so a conversation can be started.
        chat.cli_availability = vec![claude_found()];
        chat.conversations = rows()
            .iter()
            .filter(|row| row.project == IKORE)
            .map(|row| record(row.id, row.project, row.title, &row.updated))
            .collect();
        chat.elsewhere = rows()
            .iter()
            .filter(|row| row.project != IKORE)
            .map(|row| (row.id.to_owned(), record(row.id, row.project, row.title, &row.updated)))
            .collect();
        chat.kept = chat.elsewhere.keys().cloned().collect();
        chat.messages_by_conversation
            .insert(FERRO.into(), ferro_messages());
        chat.messages_by_conversation.insert(
            RUNNING.into(),
            vec![
                message(RUNNING, 0, "user", 9, 30, "What is running now?"),
                message(RUNNING, 1, "assistant", 9, 30, "Two executions run: **Implementation #43** in ikore, at Code with Cobre, and **PR review #32** in loja-api. Ferro waits for the quota of the company account."),
            ],
        );
        chat.messages_by_conversation.insert(
            CORAL.into(),
            vec![
                message(CORAL, 0, "user", 12, 20, "Compare Coral and Tordo"),
                message(CORAL, 1, "assistant", 12, 20, "Coral writes the contract and asks before changing it; Tordo only reviews. Coral uses Codex, Tordo uses Claude."),
            ],
        );
    });
    let mut needs = vec![ferro_wait()];
    needs.extend(crate::needs_you::demo::items());
    model.needs_you.seed(needs);
    let hub = &mut model.companion;
    hub.frozen = true;
    hub.loaded = true;
    hub.settings = CompanionSettings {
        excluded_projects: vec![FINANCE.into()],
        disclosed: true,
        ..CompanionSettings::default()
    };
    hub.projects = [IKORE, STORE, DOCS, FINANCE]
        .into_iter()
        .map(|id| ReachProject {
            id: id.into(),
            name: name(id).into(),
            excluded: id == FINANCE,
        })
        .collect();
    hub.conversations = summaries(scale);
    hub.evidence.insert(
        FERRO.into(),
        [
            (
                format!("{FERRO}:1"),
                vec![
                    evidence(
                        EvidenceKind::Logs,
                        IKORE,
                        "exec-store-31",
                        "Logs \u{b7} run #4 of Ferro \u{b7} 10:03",
                    ),
                    evidence(
                        EvidenceKind::Pulsation,
                        IKORE,
                        "exec-store-31",
                        "Pulsations \u{b7} Implementation #31",
                    ),
                    evidence(
                        EvidenceKind::File,
                        IKORE,
                        "src/auth/login.rs",
                        "Workspace \u{b7} src/auth/login.rs",
                    ),
                ],
            ),
            (
                format!("{FERRO}:3"),
                vec![
                    evidence(
                        EvidenceKind::Pulsation,
                        STORE,
                        "exec-store-14",
                        "Pulsations \u{b7} loja-api \u{b7} Implementation #14",
                    ),
                    evidence(
                        EvidenceKind::Pipeline,
                        IKORE,
                        "implementation",
                        "Pipelines \u{b7} Implementation \u{b7} Ferro's reserve",
                    ),
                ],
            ),
            (
                format!("{FERRO}:5"),
                vec![
                    evidence(
                        EvidenceKind::Logs,
                        IKORE,
                        "exec-store-31",
                        "Logs \u{b7} run #4 of Ferro \u{b7} 09:58",
                    ),
                    evidence(
                        EvidenceKind::File,
                        IKORE,
                        "src/auth/token.rs",
                        "Workspace \u{b7} src/auth/token.rs",
                    ),
                ],
            ),
        ]
        .into_iter()
        .collect(),
    );
    hub.selected = Some(FERRO.into());
    hub.lay_out();
    model.companion_dock.project_id = Some(IKORE.into());
    model
        .chat
        .update(cx, |chat, _| chat.active_conversation = Some(FERRO.into()));
    model.ensure_chat_composer(FERRO, cx);
    model.ensure_companion_search(cx);
}

/// Floats conversations for the demonstration: the first in front, the others as bubbles.
pub(crate) fn float(model: &mut AppModel, ids: &[&str], cx: &mut Context<AppModel>) {
    for id in ids.iter().rev() {
        model
            .companion_dock
            .open_topic(format!("chat:{id}"), Some((*id).into()), None);
        model.ensure_chat_composer(id, cx);
    }
}

pub(crate) fn pull_out(model: &mut AppModel, id: &str) {
    model.companion_dock.pull_out(
        &format!("chat:{id}"),
        CompanionFrame {
            right: 410,
            bottom: 76,
            width: 384,
            height: 440,
        },
    );
}

pub(crate) const FIRST: &str = FERRO;
pub(crate) const SECOND: &str = CORAL;
pub(crate) const THIRD: &str = RUNNING;

/// The host's settings as the demonstration shows them on the `S13` pages.
pub(crate) fn seed_settings(model: &mut AppModel, cx: &mut Context<AppModel>) {
    model.ensure_host_forms(cx);
    let state = &mut model.host_settings;
    state.project = Some(IKORE.into());
    state.limits = Some(Limits::default());
    state.history = Some(ikore_core::host::cleanup::HistoryOffer {
        bytes: 812_000_000,
        older_than_days: 90,
        eligible: 14,
    });
    state.recipe = Some(ikore_core::host::cleanup::Recipe {
        directory: "target".into(),
        executable: "C:\\Users\\dev\\.cargo\\bin\\cargo.exe".into(),
        args: vec!["clean".into(), "--profile".into(), "dev".into()],
    });
    state.cleanup_threshold_gb = 50;
    state.report = Some(ikore_core::host::cleanup::BuildReport {
        directory: "target".into(),
        bytes: 597_000_000_000,
        weekly_growth: Some(40_000_000_000),
        offer: true,
    });
    if let Some(forms) = &state.forms {
        forms
            .cleanup_directory
            .update(cx, |input, cx| input.set_value("target", cx));
        forms.cleanup_executable.update(cx, |input, cx| {
            input.set_value("C:\\Users\\dev\\.cargo\\bin\\cargo.exe", cx)
        });
        forms
            .cleanup_args
            .update(cx, |input, cx| input.set_value("clean --profile dev", cx));
    }
    state.process_limits = [
        (CliBackend::Claude, 4),
        (CliBackend::Codex, 4),
        (CliBackend::Gemini, 2),
    ]
    .into_iter()
    .collect();
    state.accounts = vec![ikore_core::host::accounts::CliAccountRecord {
        id: "account-work".into(),
        backend: CliBackend::Claude,
        label: "Company".into(),
        is_primary: false,
        created_at: at(3, 9, 0),
    }];
    state.project_accounts = [
        (CliBackend::Claude, "account-work".to_owned()),
        (CliBackend::Codex, "primary".to_owned()),
        (CliBackend::Gemini, "primary".to_owned()),
    ]
    .into_iter()
    .collect();
    state.servers = vec![ikore_core::mcp::pool::ExternalMcpServerConfig {
        id: "docs-search".into(),
        name: "docs-search".into(),
        command: "npx".into(),
        args: vec!["-y".into(), "@acme/docs-mcp".into()],
        env_var_refs: vec!["DOCS_TOKEN".into()],
        active_by_default: true,
    }];
    state.overrides = vec![
        ikore_core::host::permissions::PermissionOverrideRow {
            agent_id: "code".into(),
            agent_label: "Ferro".into(),
            kind: ikore_core::host::permissions::PermissionOverrideKind::WriteFolder,
            value: "crates/ikore-ui".into(),
        },
        ikore_core::host::permissions::PermissionOverrideRow {
            agent_id: "test".into(),
            agent_label: "Coral".into(),
            kind: ikore_core::host::permissions::PermissionOverrideKind::RunCommand,
            value: "cargo nextest run".into(),
        },
    ];
}
