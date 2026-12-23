//! What waits in the demonstration, as the approved prototypes have it (`N235`, `N243`), and the
//! change of its review. No core stands behind it: an answer only shows how it goes.

use ikore_contracts::component_tree::{
    COMPONENT_TREE_SCHEMA_VERSION, ComponentTreeV1, ComponentV1, CriterionRow, CriterionStatus,
    FileChange, FileEntry, TimelineEntry, Tone, TreeProvenance,
};
use ikore_core::mediated_writes::{Author, ExecutionFile};
use ikore_core::persistence_service::{
    ArchitectureCardView, CardKind, ChangedFile, CheckpointKind, CheckpointNoteView,
    CheckpointQuestion, FeatureAsk, Held, LoopFailure, Need, NeedsYouItem, PipelineCheckpointView,
    QuestionChoice, QuotaWait, ReviewSize, WaitingRun,
};

use crate::checkpoint_review::Loaded;
use crate::checkpoint_review::lines::FileDiff;

fn ago(minutes: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339()
}

fn run(id: &str, pipeline: &str, name: &str, number: u64, branch: &str) -> WaitingRun {
    WaitingRun {
        execution_id: id.into(),
        number,
        pipeline_id: Some(pipeline.into()),
        name: name.into(),
        branch: Some(branch.into()),
    }
}

fn tree(provenance: TreeProvenance, title: &str, children: Vec<ComponentV1>) -> ComponentTreeV1 {
    ComponentTreeV1 {
        schema_version: COMPONENT_TREE_SCHEMA_VERSION,
        provenance,
        root: vec![ComponentV1::CheckpointCard {
            title: title.into(),
            summary: None,
            tone: Tone::Info,
            children,
        }],
    }
}

fn checkpoint(
    id: &str,
    execution: &str,
    kind: CheckpointKind,
    rounds: u32,
    host_tree: ComponentTreeV1,
) -> Box<PipelineCheckpointView> {
    Box::new(PipelineCheckpointView {
        id: id.into(),
        execution_id: execution.into(),
        project_id: String::new(),
        agent_id: String::new(),
        kind,
        state: "pending".into(),
        rounds,
        question: None,
        host_tree,
        agent_tree: None,
        visualizer_state: "none".into(),
        silent: false,
        files_held: Vec::new(),
        created_at: String::new(),
    })
}

fn item(
    id: &str,
    (project_id, project_name): (&str, &str),
    agent: Option<&str>,
    minutes: i64,
    run: Option<WaitingRun>,
    need: Need,
) -> NeedsYouItem {
    NeedsYouItem {
        id: id.into(),
        project_id: project_id.into(),
        project_name: project_name.into(),
        run,
        agent: agent.map(str::to_owned),
        since: Some(ago(minutes)),
        held: Held::default(),
        creation_of: None,
        need,
    }
}

fn changed(path: &str, added: usize, removed: usize) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        added,
        removed,
        uncounted: false,
    }
}

const IKORE: (&str, &str) = (crate::pipelines_v4::demo::PROJECT, "ikore");
const STORE: (&str, &str) = ("proj-store", "loja-api");
const DOCS: (&str, &str) = ("proj-docs", "docs-site");

/// The review the demonstration opens: 14 files in another project, as the prototype has them.
pub(crate) const BIG: &str = "checkpoint:demo-big";
pub(crate) const QUESTION: &str = "checkpoint:demo-ask";
pub(crate) const LOOP: &str = "checkpoint:demo-loop";
pub(crate) const SMALL: &str = "checkpoint:demo-small";

pub(crate) fn items() -> Vec<NeedsYouItem> {
    let login: Vec<ChangedFile> = [
        ("src/auth/login.rs", 142, 31),
        ("src/auth/session.rs", 96, 12),
        ("src/auth/password.rs", 88, 0),
        ("src/auth/token.rs", 71, 18),
        ("src/routes/user.rs", 44, 20),
        ("src/audit/log.rs", 40, 6),
        ("migrations/0014_sessions.sql", 38, 0),
        ("src/store/users.rs", 31, 22),
        ("src/config.rs", 19, 4),
        ("src/errors.rs", 17, 11),
        ("tests/login_flow.rs", 12, 16),
        ("src/auth/mod.rs", 8, 2),
        ("src/main.rs", 4, 6),
        ("Cargo.toml", 2, 0),
    ]
    .into_iter()
    .map(|(path, added, removed)| changed(path, added, removed))
    .collect();
    let size = |files: Vec<ChangedFile>| ReviewSize {
        added: files.iter().map(|file| file.added).sum(),
        removed: files.iter().map(|file| file.removed).sum(),
        files,
    };
    let mut big = checkpoint(
        "demo-big",
        "exec-store-12",
        CheckpointKind::AgentReview,
        2,
        tree(
            TreeProvenance::Host,
            "Review `Breu`",
            vec![
                ComponentV1::Metric {
                    label: "Return rounds".into(),
                    value: "2".into(),
                    unit: None,
                },
                ComponentV1::FileList {
                    files: login
                        .iter()
                        .map(|file| FileEntry {
                            path: file.path.clone(),
                            change: Some(FileChange::Modified),
                            note: None,
                        })
                        .collect(),
                },
            ],
        ),
    );
    big.agent_tree = Some(presentation());
    big.visualizer_state = "ready".into();

    let mut question = checkpoint(
        "demo-ask",
        "exec-17",
        CheckpointKind::Question,
        0,
        tree(TreeProvenance::Host, "`Ambar` asks you", Vec::new()),
    );
    question.question = Some(CheckpointQuestion {
        prompt: "Where should the app keep the preferences of the developer?".into(),
        options: [
            ("In ikore.db, next to the history", true),
            ("In a TOML file of each project", false),
            ("Only in memory, until the app closes", false),
        ]
        .map(|(label, recommended)| QuestionChoice {
            label: label.into(),
            recommended,
        })
        .to_vec(),
    });
    vec![
        NeedsYouItem {
            held: Held {
                files: 14,
                runs: vec![5],
            },
            ..item(
                BIG,
                STORE,
                Some("Breu"),
                26,
                Some(run(
                    "exec-store-12",
                    "implementation",
                    "Implementation",
                    12,
                    "develop",
                )),
                Need::Review {
                    checkpoint: big,
                    size: size(login),
                },
            )
        },
        item(
            SMALL,
            IKORE,
            Some("Seixo"),
            58,
            Some(run(
                "exec-3",
                "self-improvement",
                "Self-improvement",
                3,
                "main",
            )),
            Need::Review {
                checkpoint: checkpoint(
                    "demo-small",
                    "exec-3",
                    CheckpointKind::AgentReview,
                    0,
                    tree(TreeProvenance::Host, "Review `Seixo`", Vec::new()),
                ),
                size: size(vec![
                    changed("crates/ikore-ui/src/projects_sidebar.rs", 31, 5),
                    changed("crates/ikore-ui/src/theme.rs", 7, 1),
                ]),
            },
        ),
        item(
            QUESTION,
            IKORE,
            Some("Ambar"),
            22,
            Some(run(
                "exec-17",
                "create-feature",
                "Create feature",
                17,
                "main",
            )),
            Need::Question {
                checkpoint: question,
                position: 0,
                total: 1,
            },
        ),
        item(
            "quota:demo",
            STORE,
            None,
            19,
            Some(run(
                "exec-store-31",
                "pr-review",
                "PR review",
                31,
                "develop",
            )),
            Need::Quota(QuotaWait {
                account: "work".into(),
                backend: "claude".into(),
                until: Some((chrono::Utc::now() + chrono::Duration::minutes(42)).to_rfc3339()),
                gave_up: false,
                detail: None,
            }),
        ),
        item(
            LOOP,
            DOCS,
            Some("Orvalho"),
            7,
            Some(run("exec-docs-9", "sync-docs", "Sync docs", 9, "main")),
            Need::LoopExhausted {
                checkpoint: checkpoint(
                    "demo-loop",
                    "exec-docs-9",
                    CheckpointKind::LoopExhausted,
                    3,
                    tree(
                        TreeProvenance::Host,
                        "`Orvalho` needs your decision",
                        Vec::new(),
                    ),
                ),
                failure: LoopFailure {
                    reason: Some(
                        "The same 3 checks broke in the three rounds, and the pipeline paused."
                            .into(),
                    ),
                    lines: vec![
                        "FAIL links::every_page_resolves".into(),
                        "  docs/api-v2.md points to #auth, which is gone".into(),
                        "FAIL links::no_orphan_page".into(),
                        "FAIL examples::snippets_compile".into(),
                    ],
                },
                output: "The API pages follow the new names. Three checks still fail.".into(),
            },
        ),
    ]
}

/// The cards of the architecture (`I97`), with the wording of the brownfield round.
pub(crate) fn architecture_items() -> Vec<NeedsYouItem> {
    use ikore_contracts::architecture::{
        ArchitectureLevel, DecisionOrigin, FactCitationV1, ObservedDecisionV1, RuleBand,
        RuleChecker,
    };
    use ikore_core::persistence_service::ProposalView;
    let card = |id: &str, kind, path: &str| ArchitectureCardView {
        id: id.into(),
        kind,
        rule_id: Some("rule".into()),
        path: Some(path.into()),
        part: None,
        detail: serde_json::Value::Null,
        state: "open".into(),
        resolution: None,
    };
    let decision = ObservedDecisionV1 {
        key: "ui-reaches-core".into(),
        title: "The interface talks to the host only through the core".into(),
        statement: "No screen reads the database or runs a CLI by itself.".into(),
        checker: RuleChecker::App,
        origin: DecisionOrigin::Observed,
        citation: FactCitationV1::NoDependency {
            scope: ikore_contracts::architecture::GraphScope::Regions,
            from: "ikore-ui".into(),
            to: "rusqlite".into(),
        },
        cases: 41,
        exceptions: vec!["crates/ikore-ui/src/git_settings_ui.rs".into()],
        document: None,
    };
    let feature = |id: &str, ask, title: &str| {
        item(
            id,
            IKORE,
            None,
            60,
            None,
            Need::Feature {
                ask,
                feature_id: "f".into(),
                title: title.into(),
                subject: "rule".into(),
            },
        )
    };
    vec![
        item(
            "observed:demo",
            IKORE,
            None,
            30,
            None,
            Need::ObservedDecision {
                portrait_id: "portrait".into(),
                proposal: Box::new(ProposalView {
                    id: "proposal".into(),
                    rank: 1,
                    level: ArchitectureLevel::System,
                    band: RuleBand::NearRule,
                    divergence: false,
                    queue: "queue".into(),
                    state: "pending".into(),
                    resolution: None,
                    decision,
                    rule_id: None,
                    commit_sha: None,
                }),
                left: 4,
            },
        ),
        item(
            "architecture:manual",
            STORE,
            None,
            90,
            None,
            Need::Architecture {
                card: Box::new(card("manual", CardKind::ManualException, "api/export.rs")),
                rule: Some("Only the services folder talks to the payment provider.".into()),
            },
        ),
        item(
            "architecture:expired",
            DOCS,
            None,
            120,
            None,
            Need::Architecture {
                card: Box::new(card(
                    "expired",
                    CardKind::ExceptionExpired,
                    "sync/legacy.rs",
                )),
                rule: Some("Every file is written through the journal.".into()),
            },
        ),
        feature(
            "feature:analysis",
            FeatureAsk::FullAnalysis,
            "Search old notes",
        ),
        feature("feature:plan", FeatureAsk::ReviewPlan, "Offline mode"),
    ]
}

/// What an agent without tools wrote about the change.
fn presentation() -> ComponentTreeV1 {
    tree(
        TreeProvenance::AgentWritten,
        "How the login works now",
        vec![
            ComponentV1::Callout {
                tone: Tone::Info,
                text: "Passwords are checked with argon2, and a session lives in the store for 12 hours. The old check compared the text itself.".into(),
            },
            ComponentV1::CriterionTable {
                rows: vec![
                    CriterionRow {
                        criterion: "A wrong password never says which part was wrong".into(),
                        status: CriterionStatus::Pass,
                        note: None,
                    },
                    CriterionRow {
                        criterion: "A session ends after 12 hours".into(),
                        status: CriterionStatus::Pass,
                        note: None,
                    },
                    CriterionRow {
                        criterion: "Old sessions keep working after the update".into(),
                        status: CriterionStatus::Unknown,
                        note: Some("No test covers a session made before it.".into()),
                    },
                ],
            },
            ComponentV1::DiffNote {
                file: "src/auth/login.rs".into(),
                line_start: 10,
                line_end: None,
                note: "The 12 hours are fixed here, not in the configuration.".into(),
                severity: Tone::Warning,
            },
            ComponentV1::Timeline {
                entries: vec![
                    TimelineEntry {
                        label: "First version".into(),
                        detail: Some("The token was issued before the password was checked.".into()),
                        at_unix_ms: None,
                        state: Tone::Danger,
                    },
                    TimelineEntry {
                        label: "Second version".into(),
                        detail: Some("Two logins at once made the same session.".into()),
                        at_unix_ms: None,
                        state: Tone::Danger,
                    },
                    TimelineEntry {
                        label: "Third version passed".into(),
                        detail: None,
                        at_unix_ms: None,
                        state: Tone::Ok,
                    },
                ],
            },
        ],
    )
}

const LOGIN_BEFORE: &str = "\
use crate::errors::AuthError;
use crate::session::Store;

pub fn login(user: &str, pass: &str) -> Result<Token> {
    let hash = users::hash_of(user)?;
    if !check(pass, &hash) {
        return Err(AuthError::WrongPassword);
    }
    Ok(Token::issue(user))
}

pub fn logout(token: &Token, store: &Store) {
    store.forget(token);
}

/// How many logins one address may try in a minute.
pub const TRIES: u32 = 10;

fn check(pass: &str, hash: &str) -> bool {
    hash == pass
}
";

const LOGIN_AGENT: &str = "\
use crate::errors::AuthError;
use crate::session::Store;

/// Checks the password and opens a session of 12 hours.
pub async fn login(req: LoginRequest, store: &Store) -> Result<Token, AuthError> {
    let user = store.find_user(&req.email).await?;
    verify_password(&req.password, &user.hash)?;
    let token = Token::issue(user.id, Duration::hours(12));
    store.save_session(&token).await?;
    Ok(token)
}

pub fn logout(token: &Token, store: &Store) {
    store.forget(token);
}

/// How many logins one address may try in a minute.
pub const TRIES: u32 = 10;

fn verify_password(pass: &str, hash: &str) -> Result<(), AuthError> {
    argon2::verify(pass, hash).map_err(|_| AuthError::Invalid)
}
";

const LOGIN_YOURS: &str = "\
use crate::errors::AuthError;
use crate::session::Store;

/// Checks the password and opens a session of 12 hours.
pub async fn login(req: LoginRequest, store: &Store) -> Result<Token, AuthError> {
    let user = store.find_user(&req.email).await?;
    verify_password(&req.password, &user.hash)?;
    // Who logged in, and from where: support asks for it every week.
    audit::log_login(user.id, &req.origin);
    let token = Token::issue(user.id, Duration::hours(12));
    store.save_session(&token).await?;
    Ok(token)
}

pub fn logout(token: &Token, store: &Store) {
    store.forget(token);
}

/// How many logins one address may try in a minute.
pub const TRIES: u32 = 10;

fn verify_password(pass: &str, hash: &str) -> Result<(), AuthError> {
    argon2::verify(pass, hash).map_err(|_| AuthError::Invalid)
}
";

/// The change behind a review of the demonstration.
pub(crate) fn review(item: &NeedsYouItem) -> Loaded {
    let agent = Author::Agent {
        id: "code".into(),
        // The one who asks for the review only read; another agent wrote the code.
        name: if item.id == BIG {
            "Cobre".into()
        } else {
            item.agent.clone().unwrap_or_else(|| "Agent".into())
        },
        version: "v3".into(),
    };
    let Need::Review { size, .. } = &item.need else {
        return Loaded {
            files: Vec::new(),
            notes: Vec::new(),
            output: String::new(),
        };
    };
    let mut paths: Vec<&ChangedFile> = size.files.iter().collect();
    paths.sort_by(|a, b| a.path.cmp(&b.path));
    // The file worth reading opens first.
    paths.sort_by_key(|file| !file.path.ends_with("login.rs"));
    let files = paths
        .into_iter()
        .map(|file| {
            let source = if file.path.ends_with("login.rs") {
                let mine = ikore_contracts::line_diff::line_authors(
                    LOGIN_BEFORE,
                    LOGIN_AGENT,
                    &vec![Author::Before; LOGIN_BEFORE.lines().count()],
                    agent.clone(),
                )
                .and_then(|authors| {
                    ikore_contracts::line_diff::line_authors(
                        LOGIN_AGENT,
                        LOGIN_YOURS,
                        &authors,
                        Author::Developer,
                    )
                });
                ExecutionFile {
                    path: file.path.clone(),
                    before: Some(LOGIN_BEFORE.into()),
                    after: Some(LOGIN_YOURS.into()),
                    authors: mine,
                }
            } else {
                filler(file, &agent)
            };
            let mut diff = FileDiff::new(source);
            (diff.added, diff.removed) = (file.added, file.removed);
            diff
        })
        .collect();
    let mut notes = Vec::new();
    if item.id == BIG {
        notes.push(CheckpointNoteView {
            id: "demo-note".into(),
            agent_version: "v3".into(),
            path: "src/auth/login.rs".into(),
            line_start: 10,
            line_end: 10,
            excerpt: "    let token = Token::issue(user.id, Duration::hours(12));".into(),
            comment: "Read the 12 hours from the configuration.".into(),
            sent: false,
            batch_id: None,
        });
        notes.push(CheckpointNoteView {
            id: "demo-old".into(),
            agent_version: "v2".into(),
            path: "src/auth/session.rs".into(),
            line_start: 210,
            line_end: 214,
            excerpt: "sessions.insert(token)".into(),
            comment: "Two logins at once must not make the same session.".into(),
            sent: true,
            batch_id: Some("batch".into()),
        });
    }
    Loaded {
        files,
        notes,
        output: "The login checks the password with argon2 and opens a session of 12 hours.".into(),
    }
}

/// A plain change of the size the card says.
fn filler(file: &ChangedFile, agent: &Author) -> ExecutionFile {
    let line = |kind: &str, index: usize| format!("    {kind}(session[{index}]);\n");
    let kept: String = (0..6).map(|index| line("keep", index)).collect();
    let before = format!(
        "{kept}{}",
        (0..file.removed)
            .map(|index| line("restart", index))
            .collect::<String>()
    );
    let after = format!(
        "{kept}{}",
        (0..file.added)
            .map(|index| line("follow", index))
            .collect::<String>()
    );
    let mut authors = vec![Author::Before; 6];
    authors.extend(std::iter::repeat_n(agent.clone(), file.added));
    ExecutionFile {
        path: file.path.clone(),
        before: Some(before),
        after: Some(after),
        authors: Some(authors),
    }
}

/// One of each component of the catalog.
pub(crate) fn every_component() -> ComponentTreeV1 {
    use ikore_contracts::component_tree::QuestionOption;
    let mut tree = presentation();
    let Some(ComponentV1::CheckpointCard {
        children, summary, ..
    }) = tree.root.first_mut()
    else {
        return tree;
    };
    *summary = Some("The new login, in the words of the agent that read it.".into());
    children.splice(
        0..0,
        [
            ComponentV1::Metric {
                label: "Tests".into(),
                value: "48".into(),
                unit: Some("passed".into()),
            },
            ComponentV1::Metric {
                label: "Coverage".into(),
                value: "91".into(),
                unit: Some("%".into()),
            },
            ComponentV1::Metric {
                label: "Rounds".into(),
                value: "2".into(),
                unit: None,
            },
        ],
    );
    children.push(ComponentV1::FileList {
        files: [
            (
                "src/auth/password.rs",
                FileChange::Added,
                Some("New module"),
            ),
            ("src/auth/login.rs", FileChange::Modified, None),
            ("src/auth/legacy_check.rs", FileChange::Deleted, None),
            ("src/auth/token.rs", FileChange::Renamed, Some("Was jwt.rs")),
        ]
        .map(|(path, change, note)| FileEntry {
            path: path.into(),
            change: Some(change),
            note: note.map(str::to_owned),
        })
        .to_vec(),
    });
    children.push(ComponentV1::QuestionCard {
        question_id: "q".into(),
        prompt: "Should old sessions be closed at the update?".into(),
        options: ["Keep them until they end", "Close them all"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| QuestionOption {
                id: format!("o{index}"),
                label: label.into(),
            })
            .collect(),
        allow_free_text: true,
    });
    tree
}

/// The queue of the Home (`4D5a`): what waits in the runs its pulses show, with two cards of the
/// architecture among them (`I97`).
pub(crate) fn home_items() -> Vec<NeedsYouItem> {
    let mut known = items();
    let mut take = |id: &str| {
        let index = known.iter().position(|item| item.id == id)?;
        Some(known.remove(index))
    };
    let small = take(SMALL).map(|item| NeedsYouItem {
        agent: Some("Bruma".into()),
        since: Some(ago(35)),
        run: Some(run(
            crate::pulsations_v4::demo::WAITING,
            "implementation",
            "Implementation",
            42,
            "main",
        )),
        ..item
    });
    let question = take(QUESTION).map(|item| {
        let mut item = NeedsYouItem {
            project_id: DOCS.0.into(),
            project_name: DOCS.1.into(),
            agent: Some("Junco".into()),
            since: Some(ago(120)),
            run: Some(run(
                "exec-docs-18",
                "create-feature",
                "Create feature",
                18,
                "main",
            )),
            ..item
        };
        if let Need::Question { checkpoint, .. } = &mut item.need {
            checkpoint.question = Some(CheckpointQuestion {
                prompt: "Do the archived notes come up in the search?".into(),
                options: [
                    ("Yes, with a filter to show or hide them", true),
                    ("No, only the notes in use", false),
                ]
                .map(|(label, recommended)| QuestionChoice {
                    label: label.into(),
                    recommended,
                })
                .to_vec(),
            });
        }
        item
    });
    let broken = take(LOOP).map(|item| NeedsYouItem {
        since: Some(ago(27)),
        ..item
    });
    let mut cards = architecture_items();
    let mut card = |id: &str| {
        let index = cards.iter().position(|item| item.id == id)?;
        Some(cards.remove(index))
    };
    [
        take(BIG),
        question,
        card("architecture:manual"),
        small,
        card("observed:demo"),
        broken,
        take("quota:demo"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A short question of one project of the large demonstration.
pub(crate) fn small_question(
    project: (&str, &str),
    (agent, asks): (&str, &str),
    index: usize,
) -> NeedsYouItem {
    let mut asked = checkpoint(
        &format!("large-{index}"),
        &format!("large-run-{index}"),
        CheckpointKind::Question,
        0,
        tree(TreeProvenance::Host, "A question", Vec::new()),
    );
    asked.question = Some(CheckpointQuestion {
        prompt: asks.into(),
        options: [("Yes", true), ("No", false)]
            .map(|(label, recommended)| QuestionChoice {
                label: label.into(),
                recommended,
            })
            .to_vec(),
    });
    item(
        &format!("checkpoint:large-{index}"),
        project,
        Some(agent),
        12 + index as i64,
        Some(run(
            &format!("large-run-{index}"),
            "implementation",
            "Implementation",
            20 + index as u64,
            "main",
        )),
        Need::Question {
            checkpoint: asked,
            position: 0,
            total: 1,
        },
    )
}
