//! Host tools share the authenticated Sky pipe, never its search budget.
//! The remote side chooses a declared index. It cannot supply argv or cwd.
use super::{
    approval::{Declaration, Kind},
    queues::Families,
};
use crate::host::permissions::{
    PermissionOverrideKind, REFUSED_OUTSIDE_PERMISSION_REPLY, SuggestedPermissionOverride,
};
use crate::mediated_writes::{Actor, Author, Outcome, Receipt};
use crate::{
    persistence_service::PersistenceService, secret_redactor::redact_secrets,
    sky_host::git_runner::CoreGitRunner,
};
use ikore_contracts::pipeline_file::{AgentPermissionsV1, AllowedCommandV1, PathScopeV1};
use ikore_sky::{git_branch::GitRunner, tools::ExecutionId};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

/// Classifies a declared agent command so formatters never bypass target ownership as
/// `Kind::Command` (`N51` rule 7, Layer 1 carry-over closed in `2C`).
#[must_use]
pub fn classify_command_kind(command: &AllowedCommandV1) -> Kind {
    let exe_name = std::path::Path::new(command.executable.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command.executable.trim())
        .to_ascii_lowercase();
    let stem = exe_name
        .strip_suffix(".exe")
        .or_else(|| exe_name.strip_suffix(".cmd"))
        .or_else(|| exe_name.strip_suffix(".bat"))
        .unwrap_or(&exe_name);
    let first_arg = command
        .args
        .first()
        .map(|arg| arg.trim().to_ascii_lowercase());
    let is_formatter = matches!(
        stem,
        "rustfmt"
            | "prettier"
            | "biome"
            | "black"
            | "gofmt"
            | "goimports"
            | "clang-format"
            | "ktfmt"
            | "scalafmt"
            | "stylua"
            | "shfmt"
            | "taplo"
            | "yamlfmt"
            | "yapf"
            | "autopep8"
            | "isort"
            | "swift-format"
    ) || (stem == "cargo" && first_arg.as_deref() == Some("fmt"))
        || (stem == "ruff" && first_arg.as_deref() == Some("format"))
        || (stem == "dotnet" && first_arg.as_deref() == Some("format"))
        || (stem == "deno" && first_arg.as_deref() == Some("fmt"))
        || (stem == "dart" && first_arg.as_deref() == Some("format"))
        || (stem == "swift" && first_arg.as_deref() == Some("format"))
        || (matches!(stem, "npx" | "pnpm" | "yarn" | "bunx")
            && matches!(first_arg.as_deref(), Some("prettier" | "biome")));
    if is_formatter {
        Kind::Format
    } else {
        Kind::Command
    }
}

#[path = "external.rs"]
mod external;

pub struct Grant {
    external: std::collections::BTreeMap<String, external::Server>,
    service: PersistenceService,
    project: String,
    agent_id: String,
    agent_label: String,
    commands: Vec<Declaration>,
    actor: Option<Actor>,
    read: PathScopeV1,
    write: PathScopeV1,
    receipts: Mutex<HashMap<String, Receipt>>,
    rewrites: HashMap<usize, Vec<Receipt>>,
    git: bool,
    definition: Option<crate::toolbox::approval::CommandSource>,
    /// Check files a return round may not touch (`N216`, `F28 3B`).
    protected: Option<globset::GlobSet>,
    stop: CancellationToken,
}
impl Grant {
    pub fn new(
        service: PersistenceService,
        project: &str,
        permissions: &AgentPermissionsV1,
        definition: Option<PathBuf>,
    ) -> Self {
        Self {
            service,
            project: project.into(),
            external: Default::default(),
            agent_id: "agent".into(),
            agent_label: "Agent".into(),
            actor: None,
            read: permissions.read_files.clone(),
            write: permissions.write_files.clone(),
            receipts: Mutex::default(),
            rewrites: HashMap::new(),
            commands: permissions
                .run_commands
                .iter()
                .cloned()
                .map(|command| {
                    let kind = classify_command_kind(&command);
                    Declaration { command, kind }
                })
                .collect(),
            // An extension or subfolder grant cannot read a repository-wide diff.
            git: permissions
                .read_files
                .folders
                .iter()
                .any(|p| p == "." || p == "**")
                && permissions.read_files.extensions.is_empty(),
            definition: definition.map(|path| {
                crate::toolbox::approval::CommandSource::Definition { path, sha256: None }
            }),
            protected: None,
            stop: CancellationToken::new(),
        }
    }
    /// The full source of the grant's commands, for the developer's trust question (`N100`).
    pub fn with_source(mut self, source: Option<crate::toolbox::approval::CommandSource>) -> Self {
        self.definition = source;
        self
    }
    /// Refuses, for this grant, writes to the files a return round's checks use (`N216`).
    pub fn with_protected(mut self, protected: Option<globset::GlobSet>) -> Self {
        self.protected = protected;
        self
    }
    /// Associates an explicit agent identity and display label with this grant for refusal auditing (`I33`).
    pub fn with_agent(
        mut self,
        agent_id: impl Into<String>,
        agent_label: impl Into<String>,
    ) -> Self {
        self.agent_id = agent_id.into();
        self.agent_label = agent_label.into();
        self
    }
    /// Only a host-created binding can specify the writer and the full command footprint.
    pub fn with_writer(mut self, actor: Actor) -> Self {
        if let Author::Agent { id, name, .. } = &actor.author {
            self.agent_id = id.clone();
            self.agent_label = name.clone();
        }
        self.actor = Some(actor);
        self
    }
    pub fn bind_rewrites(&mut self, index: usize, reads: Vec<Receipt>) -> bool {
        if self.actor.is_none()
            || index >= self.commands.len()
            || reads.is_empty()
            || reads
                .iter()
                .any(|r| !in_scope(&self.write, r.path()) || !in_scope(&self.read, r.path()))
        {
            return false;
        }
        self.rewrites.insert(index, reads);
        true
    }
    pub fn classify(&mut self, index: usize, kind: Kind) -> bool {
        if matches!(kind, Kind::Cleanup) {
            return false;
        }
        let Some(item) = self.commands.get_mut(index) else {
            return false;
        };
        item.kind = kind;
        true
    }
    fn tools(&self) -> Vec<Value> {
        let mut list = self.external_tools();
        if self.actor.is_some() && !self.read.folders.is_empty() {
            list.push(json!({"name":"read_file","description":"Read a project file or confirm its absence and issue a receipt.","inputSchema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}));
            if !self.write.folders.is_empty() {
                list.push(json!({"name":"write_file","description":"Replace the file bound to a read receipt. Null deletes that file.","inputSchema":{"type":"object","properties":{"receipt":{"type":"string"},"content":{"type":["string","null"]}},"required":["receipt","content"],"additionalProperties":false}}));
            }
        }
        if !self.commands.is_empty() {
            let names: Vec<_> = self
                .commands
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    format!(
                        "{i} {}",
                        clean(&item.text()).unwrap_or_else(|_| "[withheld]".into())
                    )
                })
                .collect();
            list.push(json!({"name":"run_command","description":format!("Run one project command. {}",names.join("\n")),
                "inputSchema":{"type":"object","properties":{"index":{"type":"integer","minimum":0,"maximum":names.len()-1}},"required":["index"],"additionalProperties":false}}));
        }
        if self.git {
            for (name, description) in [
                ("git_status", "Read working tree status"),
                ("git_diff", "Read unstaged changes"),
            ] {
                list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
            }
        }
        list
    }
    fn parse(&self, tool: &str, args: &Value) -> Result<Call, &'static str> {
        let obj = args.as_object().ok_or("invalid_arguments")?;
        match tool {
            "read_file" if self.actor.is_some() && obj.len() == 1 => {
                let path = args["path"].as_str().ok_or("invalid_arguments")?;
                if !in_scope(&self.read, path) {
                    return Err("tool_not_granted");
                }
                Ok(Call::Read(path.into()))
            }
            "write_file"
                if self.actor.is_some() && obj.len() == 2 && obj.contains_key("content") =>
            {
                let token = args["receipt"].as_str().ok_or("invalid_arguments")?;
                let content = if args["content"].is_null() {
                    None
                } else {
                    Some(
                        args["content"]
                            .as_str()
                            .ok_or("invalid_arguments")?
                            .to_owned(),
                    )
                };
                Ok(Call::Write(token.into(), content))
            }
            "run_command" if obj.len() == 1 => {
                let i = args["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid_arguments")?;
                self.commands
                    .get(i)
                    .cloned()
                    .map(|cmd| Call::Command(i, cmd))
                    .ok_or("tool_not_granted")
            }
            "git_status" | "git_diff" if obj.is_empty() && self.git => {
                Ok(Call::Git(tool == "git_diff"))
            }
            _ => Err("tool_not_granted"),
        }
    }
}
fn in_scope(scope: &PathScopeV1, path: &str) -> bool {
    let Ok(relative) = crate::orchestration::RelativeSourcePath::new(path) else {
        return false;
    };
    let path = relative.as_str();
    !ikore_sky::observatory::is_root_observatory_path(path)
        && scope.folders.iter().any(|f| {
            f == "."
                || f == "**"
                || path
                    .strip_prefix(f.trim_end_matches('/'))
                    .is_some_and(|s| s.starts_with('/'))
        })
        && (scope.extensions.is_empty()
            || std::path::Path::new(path)
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| {
                    scope
                        .extensions
                        .iter()
                        .any(|e| ext.eq_ignore_ascii_case(e.trim_start_matches('.')))
                }))
}
enum Call {
    Command(usize, Declaration),
    Read(String),
    Write(String, Option<String>),
    Git(bool),
}
#[derive(Default)]
pub struct Bridge {
    external: external::Host,
    grants: Mutex<HashMap<ExecutionId, Arc<Grant>>>,
    pub queues: Families,
}
impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge").finish_non_exhaustive()
    }
}
impl Bridge {
    pub(crate) fn install(&self, execution: &ExecutionId, project: &str, grant: Grant) -> bool {
        if grant.project != project {
            return false;
        }
        let mut grants = self.grants.lock().unwrap_or_else(PoisonError::into_inner);
        if grants.contains_key(execution) {
            return false;
        }
        grants.insert(execution.clone(), Arc::new(grant));
        true
    }
    pub(crate) fn clear(&self, execution: &ExecutionId) {
        if let Some(grant) = self
            .grants
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(execution)
        {
            grant.stop.cancel();
            grant
                .service
                .clear_execution_permission_alerts(&execution.0);
        }
    }
    /// Records a permission refusal for a non-toolbox tool (e.g. ungranted Sky tool) when the
    /// execution holds an installed toolbox grant (`I33`).
    pub(crate) fn record_external_refusal(&self, execution: &ExecutionId, action: &str) {
        if let Some(grant) = self.grant(execution) {
            let _ = grant.service.record_permission_refusal(
                &execution.0,
                &grant.project,
                &grant.agent_id,
                &grant.agent_label,
                action,
                None,
            );
        }
    }
    fn grant(&self, id: &ExecutionId) -> Option<Arc<Grant>> {
        self.grants
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }
    pub(crate) fn list(&self, id: &ExecutionId) -> Vec<Value> {
        self.grant(id).map(|g| g.tools()).unwrap_or_default()
    }
    pub(crate) fn recognizes(name: &str) -> bool {
        matches!(
            name,
            "read_file"
                | "write_file"
                | "run_command"
                | "git_status"
                | "git_diff"
                | "external_mcp_list"
                | "external_mcp_call"
        )
    }
    pub(crate) async fn dispatch(
        &self,
        id: &ExecutionId,
        tool: &str,
        args: &Value,
        live: impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let started = Instant::now();
        let grant = self.grant(id).ok_or(REFUSED_OUTSIDE_PERMISSION_REPLY)?;
        if matches!(tool, "external_mcp_list" | "external_mcp_call") {
            let result = self.external.dispatch(&grant, tool, args, live).await;
            if matches!(&result,Err(reason) if *reason==REFUSED_OUTSIDE_PERMISSION_REPLY) {
                self.record_external_refusal(id, "external MCP request");
            }
            return result;
        }
        let call = match grant.parse(tool, args) {
            Ok(call) => call,
            Err("tool_not_granted") => {
                let (action_desc, suggested) = describe_refused_call(tool, args);
                let _ = grant.service.record_permission_refusal(
                    &id.0,
                    &grant.project,
                    &grant.agent_id,
                    &grant.agent_label,
                    &action_desc,
                    suggested.as_ref(),
                );
                return Err(REFUSED_OUTSIDE_PERMISSION_REPLY);
            }
            Err(other) => return Err(other),
        };
        if !live() || grant.stop.is_cancelled() {
            return Err("invalid_execution");
        }
        // A human decision is unbounded. Resolve it before joining the
        // bounded command queue and consume a one-time grant exactly once.
        let approved = if let Call::Command(index, command) = &call {
            if matches!(command.kind, Kind::Build | Kind::Format)
                && !grant.rewrites.contains_key(index)
            {
                return Err("command_failed");
            }
            Some(
                grant
                    .service
                    .authorize_command_from(
                        &grant.project,
                        command,
                        grant.definition.as_ref(),
                        &grant.stop,
                    )
                    .await
                    .map_err(command_error)?,
            )
        } else {
            None
        };
        let waiting = Instant::now();
        let queue = match call {
            Call::Command(..) => &self.queues.commands,
            Call::Read(_) => &self.queues.queries,
            Call::Write(..) => &self.queues.writes,
            Call::Git(_) => &self.queues.queries,
        };
        let _permit = queue.enter().await.map_err(|_| "toolbox_busy")?;
        if !live() || grant.stop.is_cancelled() {
            return Err("invalid_execution");
        }
        let wait = waiting.elapsed().as_micros();
        let result = match call {
            Call::Read(path) => {
                let actor = grant.actor.as_ref().ok_or("invalid_execution")?;
                let receipt = grant
                    .service
                    .read_for_write(&grant.project, actor, &path)
                    .map_err(|_| "file_unavailable")?;
                if let Some(text) = receipt.content()
                    && clean(text)? != text
                {
                    return Err("redaction_required");
                }
                let key = uuid::Uuid::new_v4().to_string();
                let response = json!({"receipt":key,"content":receipt.content()});
                let mut reads = grant
                    .receipts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if reads.len() >= 32 {
                    reads.clear();
                }
                reads.insert(key, receipt);
                response
            }
            Call::Write(key, content) => {
                let shared = grant.clone();
                tokio::task::spawn_blocking(move || {
                    let actor = shared.actor.as_ref().ok_or("invalid_execution")?;
                    let receipt = shared
                        .receipts
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&key)
                        .ok_or("read_first")?;
                    // The literal path and the path as the file system spells it (8.3 short
                    // names, case) are both checked against the protected set (`N216`).
                    let protected = shared.protected.as_ref().is_some_and(|set| {
                        let literal = receipt.path().replace('\\', "/");
                        set.is_match(literal.as_str())
                            || shared
                                .service
                                .project_workspace_root(&shared.project)
                                .and_then(|root| {
                                    crate::pipeline_files::canonical_relative(&root, &literal)
                                })
                                .is_some_and(|resolved| set.is_match(resolved.as_str()))
                    });
                    if protected {
                        let _ = shared.service.record_permission_refusal(
                            &actor.execution,
                            &shared.project,
                            &shared.agent_id,
                            &shared.agent_label,
                            &format!("write_file({}) to a protected check file", receipt.path()),
                            None,
                        );
                        return Err(REFUSED_OUTSIDE_PERMISSION_REPLY);
                    }
                    if !in_scope(&shared.write, receipt.path()) || shared.stop.is_cancelled() {
                        if !shared.stop.is_cancelled() {
                            let path = receipt.path().to_owned();
                            let folder = parent_folder_for_override(&path);
                            let suggested = SuggestedPermissionOverride {
                                kind: PermissionOverrideKind::WriteFolder,
                                value: folder,
                            };
                            let _ = shared.service.record_permission_refusal(
                                &shared
                                    .actor
                                    .as_ref()
                                    .map_or_else(|| "unknown".to_owned(), |a| a.execution.clone()),
                                &shared.project,
                                &shared.agent_id,
                                &shared.agent_label,
                                &format!("write_file({path})"),
                                Some(&suggested),
                            );
                        }
                        return Err(REFUSED_OUTSIDE_PERMISSION_REPLY);
                    }
                    match shared.service.write_read_version(
                        &shared.project,
                        actor,
                        &receipt,
                        content.as_deref(),
                    ) {
                        Ok(Outcome::Applied) => Ok(json!({"written":true})),
                        Ok(Outcome::Waiting(owners)) => Ok(json!({"waiting":owners})),
                        Ok(Outcome::Paused(owners)) => {
                            Ok(json!({"paused":owners,"reason":"Developer intervention required"}))
                        }
                        Err(crate::persistence_service::PersistenceServiceError::Validation(
                            msg,
                        )) => Ok(json!({"written":false,"error":clean(&msg)?})),
                        Err(_) => Err("write_failed"),
                    }
                })
                .await
                .map_err(|_| "write_failed")??
            }
            Call::Command(index, command) => {
                let resolved = approved.ok_or("command_refused")?;
                let out = if let Some(reads) = grant.rewrites.get(&index) {
                    grant
                        .service
                        .execute_rewriter(
                            &grant.project,
                            grant.actor.as_ref().ok_or("invalid_execution")?,
                            &command,
                            reads,
                            &grant.stop,
                            resolved,
                        )
                        .await
                } else {
                    grant
                        .service
                        .execute_command(&grant.project, &command, resolved, &grant.stop)
                        .await
                }
                .map_err(command_error)?;
                json!({"success":out.success,"stdout":clean(&out.stdout)?,"stderr":clean(&out.stderr)?})
            }
            Call::Git(diff) => {
                let root = grant
                    .service
                    .build_root(&grant.project)
                    .map_err(|_| "invalid_execution")?;
                tokio::task::spawn_blocking(move || {
                    let git = CoreGitRunner::from_system_path().map_err(|_| "git_unavailable")?;
                    let mut args = vec![
                        "--no-pager",
                        "-c",
                        "core.fsmonitor=false",
                        "-c",
                        "diff.renames=false",
                    ];
                    if diff {
                        args.extend(["diff", "--no-textconv", "--no-ext-diff", "--no-renames"]);
                    } else {
                        args.extend(["status", "--porcelain=v1", "--no-renames"]);
                    }
                    args.extend([
                        "--",
                        ".",
                        ":(exclude,icase)observatory",
                        ":(exclude,icase)**/.env*",
                        ":(exclude,icase)**/*.pem",
                    ]);
                    let out = git
                        .run(&root, &args, None, true)
                        .map_err(|_| "git_failed")?;
                    if !out.success {
                        return Err("git_failed");
                    }
                    Ok(json!({"stdout":clean(&String::from_utf8_lossy(&out.stdout))?}))
                })
                .await
                .map_err(|_| "git_failed")??
            }
        };
        if !live() || grant.stop.is_cancelled() {
            return Err("invalid_execution");
        }
        Ok(json!({"result":result,"queue_wait_us":wait,"elapsed_us":started.elapsed().as_micros()}))
    }
}
fn parent_folder_for_override(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    match trimmed.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => parent.to_owned(),
        _ => ".".to_owned(),
    }
}

fn describe_refused_call(
    tool: &str,
    args: &Value,
) -> (String, Option<SuggestedPermissionOverride>) {
    match tool {
        "read_file" => {
            if let Some(path) = args.get("path").and_then(Value::as_str) {
                let folder = parent_folder_for_override(path);
                let suggested = (folder == "."
                    || crate::orchestration::RelativeSourcePath::new(&folder).is_ok())
                .then_some(SuggestedPermissionOverride {
                    kind: PermissionOverrideKind::ReadFolder,
                    value: folder,
                });
                (format!("read_file({path})"), suggested)
            } else {
                ("read_file".to_owned(), None)
            }
        }
        "write_file" => ("write_file".to_owned(), None),
        "run_command" => {
            if let Some(cmd) = args.get("command").and_then(Value::as_str) {
                (
                    cmd.to_owned(),
                    Some(SuggestedPermissionOverride {
                        kind: PermissionOverrideKind::RunCommand,
                        value: cmd.to_owned(),
                    }),
                )
            } else if let Some(index) = args.get("index").and_then(Value::as_u64) {
                (format!("run_command(index={index})"), None)
            } else {
                ("run_command".to_owned(), None)
            }
        }
        "git_status" | "git_diff" => (
            tool.to_owned(),
            Some(SuggestedPermissionOverride {
                kind: PermissionOverrideKind::ReadFolder,
                value: ".".to_owned(),
            }),
        ),
        other => (other.to_owned(), None),
    }
}

fn command_error(e: crate::persistence_service::PersistenceServiceError) -> &'static str {
    use crate::persistence_service::PersistenceServiceError as Error;
    match e {
        Error::Cli { code, .. } if code == "cli_certificate" => "cli_certificate",
        Error::Cli { code, .. } if code == "cli_process_growth" => "cli_process_growth",
        Error::Cancelled(_) => "command_refused",
        _ => "command_failed",
    }
}
fn clean(text: &str) -> Result<String, &'static str> {
    let safe = redact_secrets(text).map_err(|_| "redaction_failed")?;
    Ok(safe.text.chars().take(128 * 1024).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence_service::CreateProjectRequest;
    use ikore_contracts::pipeline_file::AllowedCommandV1;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn f9_approval_does_not_hold_command_permits() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: None,
            })
            .unwrap()
            .project
            .id;
        let mut permissions = AgentPermissionsV1::default();
        for arg in ["waiting-one", "waiting-two", "approved"] {
            permissions.run_commands.push(AllowedCommandV1 {
                executable: std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                args: vec!["--list".into(), arg.into()],
            });
        }
        let grant = Grant::new(service.clone(), &project, &permissions, None);
        service
            .save_local_command(&project, &grant.commands[2])
            .unwrap();
        let bridge = Arc::new(Bridge::default());
        let id = ExecutionId("waiting".into());
        assert!(bridge.install(&id, &project, grant));
        let tasks = [0, 1].map(|index| {
            let bridge = bridge.clone();
            let id = id.clone();
            tokio::spawn(async move {
                bridge
                    .dispatch(&id, "run_command", &json!({"index":index}), || true)
                    .await
            })
        });
        let questions = &service.host().commands;
        tokio::time::timeout(std::time::Duration::from_secs(60), async {
            while questions.pending_count() != 2 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("two concurrent approval requests");
        let result = bridge
            .dispatch(&id, "run_command", &json!({"index":2}), || true)
            .await;
        assert_eq!(questions.pending_count(), 2);
        assert_eq!(
            result.expect("approved command must execute during approval")["result"]["success"],
            true
        );
        for _ in 0..2 {
            assert!(questions.dismiss(questions.current().unwrap().id));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap(), Err("command_refused"));
        }
    }
    #[tokio::test]
    async fn toolbox_dispatch_checks_grants() {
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
        let mut permissions = AgentPermissionsV1::default();
        permissions.run_commands.push(AllowedCommandV1 {
            executable: std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            args: vec!["--list".into()],
        });
        let grant = Grant::new(service.clone(), &project, &permissions, None);
        service
            .save_local_command(&project, &grant.commands[0])
            .unwrap();
        let bridge = Bridge::default();
        let id = ExecutionId("one".into());
        assert!(bridge.install(&id, &project, grant));
        assert_eq!(bridge.list(&id).len(), 1);
        assert!(
            bridge
                .dispatch(&id, "git_diff", &json!({}), || true)
                .await
                .is_err()
        );
        assert!(
            bridge
                .dispatch(
                    &id,
                    "run_command",
                    &json!({"index":0,"args":["override"]}),
                    || true
                )
                .await
                .is_err()
        );
        assert!(
            bridge
                .dispatch(&id, "run_command", &json!({"index":0}), || false)
                .await
                .is_err()
        );
        let value = bridge
            .dispatch(&id, "run_command", &json!({"index":0}), || true)
            .await
            .unwrap();
        assert_eq!(value["result"]["success"], true);
        bridge.clear(&id);
        assert!(bridge.list(&id).is_empty());
    }
}

#[cfg(test)]
#[tokio::test]
async fn bridge_read_write() {
    use crate::persistence_service::CreateProjectRequest;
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
    let mut perms = AgentPermissionsV1::default();
    perms.read_files.folders.push("src".into());
    perms.read_files.extensions.push("rs".into());
    perms.write_files = perms.read_files.clone();
    let id = ExecutionId("writer".into());
    let grant = Grant::new(service.clone(), &project, &perms, None)
        .with_writer(Actor::agent("exec", "id", "Tester", "1"));
    let b = Bridge::default();
    assert!(b.install(&id, &project, grant));
    assert_eq!(b.list(&id).len(), 2);
    for path in [
        "other.rs",
        "src/../../outside.rs",
        "src/password.txt",
        "src/.git/config.rs",
    ] {
        assert!(
            b.dispatch(&id, "read_file", &json!({"path":path}), || true)
                .await
                .is_err()
        );
    }
    let path = "src/login.rs";
    let read = b
        .dispatch(&id, "read_file", &json!({"path":path}), || true)
        .await
        .unwrap();
    let args = json!({"receipt":read["result"]["receipt"],"content":"edited"});
    assert!(
        b.dispatch(&id, "write_file", &args, || false)
            .await
            .is_err()
    );
    b.dispatch(&id, "write_file", &args, || true).await.unwrap();
    assert!(b.dispatch(&id, "write_file", &args, || true).await.is_err());
    assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), "edited");
    assert_eq!(service.write_history(&project, "exec").unwrap().len(), 1);
    b.clear(&id);
    assert!(
        b.dispatch(&id, "read_file", &json!({"path":path}), || true)
            .await
            .is_err()
    );
}
